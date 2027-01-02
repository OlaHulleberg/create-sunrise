//! Create's display links, display boards and nixie tubes (and the clipboard): links read the
//! block they are attached to and write its text to nixie tubes, signs, lecterns' books and
//! display boards; the boards' flaps turn toward their text and the tubes glow on clients
//! (`client`). A nixie tube on a train signal shows the signal's panel and lights instead of
//! text (`NixieTubeRenderer.renderAsSignal`, from the signal's state in its block entity data),
//! the lights and their glows added to the frame through the glue's world pipelines. A board's
//! lines also take dyes, glow ink, name tags and clipboards by hand.
//!
//! The sources: speedometers and stressometers, target blocks' redstone power, cuckoo clocks'
//! time and stopwatch, item names along depots, belts and ejectors, nixie tubes' text, a smart
//! observer's item and fluid counts and lists and its package's address, a threshold switch's
//! fill level, who sits on a seat, a tunnel's accumulated items and throughput (told by the
//! belt, `items_through_tunnel`), an enchanting table's max cost, a fluid tank's boiler, an
//! elevator contact's floor (its names and screen are `contact_screen`), a station's summary of
//! the trains coming (`summary`: Create's `GlobalTrainDisplayData`, every train's arrival
//! predictions, by station name filter, with its platform and column settings) and its train's
//! schedule status (refreshed when that train asks, `displayLinkUpdateRequested`), a track
//! observer's train's name, a command block's objective's scores and the players' death counts
//! (`ScoreboardDisplaySource`, `DeathCounterDisplaySource`), and the status of the factory gauges
//! joined to the link
//! (`FactoryGaugeDisplaySource`; a link joined to gauges reads them wherever it is attached,
//! `getSourcePosition`). A display board in hand clicked on a board goes beside it (its placement
//! helper). Every source Create registers is here but the computer's (no computers).
//!
//! The sources' colours (the boiler's bars, the gauges' marks) ride their text as coloured runs
//! (`display::coloured`): signs and lecterns' books show them, boards and nixie tubes take the
//! plain text, as Create's `getString()`. Display translations use the process's game language.

pub(in crate::glue) mod bulb;
pub(crate) mod carried;
pub mod client;
pub(crate) mod clipboard;
pub(crate) mod contact_screen;
mod link_item;
mod link_screen;
mod saved_board;
mod summary;

use super::items::filters;
use super::persist;
use super::redstone::{block_at, info};
use super::server::{ServerLevel, UPDATE_CLIENTS};
use super::states;
use super::subsystem::Subsystem;
use super::world::with_world;
use super::{nearby, net};
use crate::glue::addon_calls::{Id, Role};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::subsystem::CommandCall;
use crate::platform::text::TextContent;
use crate::platform::{
    BlockClick, BlockPart, BlockState, ClientHost, Command, CommandArgumentValue, Compound, Flow,
    Host, HostSide, InteractionResult, ItemStack, PlayerRef, Registrar, RegistrationContext,
    ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent,
    ScreenMouseButtonReleasedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView, ServerHost, StateForPlacementEvent, Tag, Text, UseItemOnEvent, UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::block_use;
use create_engine::display::{
    self, Board, BoardState, Config, Face, Lang, Link, NixieState, Part, Reading, Shown, Source,
    Stats, Target, Throughput,
};
use create_engine::kinetics::Dir;
use create_engine::tank::Fluid;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub struct Display;

impl Subsystem for Display {
    fn register(&self, r: &mut dyn Registrar, cx: &RegistrationContext) {
        for &block in Block::ALL.iter() {
            if matches!(block, Block::DisplayLink | Block::DisplayBoard) {
                states::block_part(r, block, DisplayBlock);
            }
        }
        for block in create_engine::dye::NIXIE_TUBES {
            states::block_part(r, block, NixieBlock);
        }
        client::register(r);
        clipboard::register(r, cx);
        link_item::register(r);
        super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, bulb::BulbDraw) {
                crate::create_log!("[create] the display link's bulb part was refused: {e:?}");
            }
        });
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[bulb::PULSE]
    }

    fn world_closed(&self) {
        link_item::forget();
        summary::forget();
        ADDON_CHANGED.with_borrow_mut(HashSet::clear);
    }

    /// Drawn every frame: a display board's flaps turning (`client`), a display or stock link's tube
    /// while it flashes (`bulb`), and nixie tubes as Create's renderer does: one on a train signal shows
    /// its lights (and an invalid one's blink) as the signal changes (`NixieTubeBlockEntity.tick`
    /// looks at it each tick).
    fn animated(
        &self,
        block: Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        display::is_nixie(block)
            || (block == Block::DisplayBoard && client::animated(pos, entity))
            || (matches!(block, Block::DisplayLink | Block::StockLink)
                && bulb::animated(pos, entity))
    }

    fn right_click_block(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> Flow {
        link_item::right_click_block(&host, event);
        Flow::Continue
    }

    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], b: Block, out: &mut Compound) {
        carried::carry_out(lv, pos, b, out);
    }

    fn draw_carried(
        &self,
        host: &dyn ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        client::draw_carried(host, block, event);
        false
    }

    fn carry_saved(
        &self,
        host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        carried::carry_saved(host, block, own, out);
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        b: Block,
        data: &Compound,
        turn: create_engine::contraption::Transform,
    ) {
        carried::carry_in(lv, pos, b, data, turn);
    }

    /// The `create_display` an older version kept in the column.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        if let Some(Tag::Compound(c)) = data.get(&"create_display".into()) {
            displays_from_nbt(lv.dim, c);
        }
        if let Some(Tag::IntArray(v)) = data.get(&RESERVED.into()) {
            with_world(|w| {
                let reserved = &mut w.dims[lv.dim].displays.reserved;
                for r in v.as_chunks::<7>().0 {
                    reserved.insert(([r[0], r[1], r[2]], r[3]), [r[4], r[5], r[6]]);
                }
            });
        }
    }

    /// The lines reserved at the column's targets, which Java keeps in the target's data.
    fn chunk_data_save(&self, lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
        let lines = with_world(|w| w.dims[lv.dim].displays.reserved_in(chunk[0], chunk[1]));
        let lines: Vec<i32> = (lines.into_iter().flatten())
            // The data of a target that went is gone with it.
            .filter(|(target, ..)| !lv.is_air(*target))
            .flat_map(|(t, line, link)| [t[0], t[1], t[2], line, link[0], link[1], link[2]])
            .collect();
        if !lines.is_empty() {
            data.insert(RESERVED.into(), Tag::IntArray(lines));
        }
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        save_entities(lv.dim, chunk, out);
    }

    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        let own = tag.contains_key(&BOARD.into());
        if block == create_engine::Block::DisplayBoard && !own {
            if let Some(board) = saved_board(&*lv.host, tag) {
                with_world(|w| w.dims[lv.dim].displays.boards.insert(pos, board));
            }
            return;
        }
        load_entity(lv.dim, pos, block, tag);
    }

    /// The lines a link holds at its target are its own.
    fn copied(&self, _block: create_engine::Block, fields: &mut Compound) {
        if let Some(Tag::Compound(c)) = fields.get_mut(&LINK.into()) {
            c.remove(&"Reserved".into());
        }
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        match block {
            create_engine::Block::DisplayLink => &[LINK],
            create_engine::Block::DisplayBoard => saved_board::keys(),
            b if display::is_nixie(b) => &[NIXIE],
            _ => &[],
        }
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick_displays(lv);
    }

    fn show_columns(&self, lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
        show_displays(lv, player, columns);
    }

    fn forget_columns(&self, columns: &nearby::Columns) {
        client::forget_columns(columns);
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == link_screen::CHANNEL {
            configure_from_client(host, player, data);
            return true;
        }
        if channel == contact_screen::CHANNEL {
            contact_screen::client_message(host, player, data);
            return true;
        }
        clipboard::client_message(host, player, channel, data)
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        client::server_message(host, channel, data)
            || contact_screen::server_message(host, channel, data)
            || clipboard::server_message(host, channel, data)
            || link_screen::server_message(host, channel, data)
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        client::tick(host);
        contact_screen::tick(host);
        clipboard::tick(host);
        link_screen::tick(host);
        link_item::client_tick(host);
    }

    fn prepare_render_buffers(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        link_item::prepare_render_buffers(event);
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        clipboard::screen_render_post(host, event);
        contact_screen::screen_render_post(host, event);
        link_screen::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if link_screen::screen_mouse_pressed(host, event) == Flow::Cancel
            || contact_screen::screen_mouse_pressed(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        clipboard::screen_mouse_pressed(host, event)
    }

    /// The display link bulbs' and the nixie signals' glows (additive world quads), and the
    /// boards' text.
    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        bulb::submit_custom_geometry(host, event);
        client::render_signal_glows(host, event);
        client::submit_boards(host, event);
    }

    fn input_handled(&self, host: &mut dyn ClientHost) {
        contact_screen::tick(host);
        clipboard::tick(host);
        link_screen::tick(host);
    }

    fn screen_mouse_released(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        clipboard::screen_mouse_released(host, event)
    }

    fn text_boxes(&self, each: &mut dyn FnMut(&mut super::text_box::TextBox)) {
        link_screen::text_boxes(each);
        contact_screen::text_boxes(each);
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if link_screen::screen_mouse_scrolled(host, event) == Flow::Cancel
            || contact_screen::screen_mouse_scrolled(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        clipboard::screen_mouse_scrolled(host, event)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if link_screen::screen_key_pressed(host, event) == Flow::Cancel
            || contact_screen::screen_key_pressed(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        clipboard::screen_key_pressed(host, event)
    }

    fn screen_char_typed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if link_screen::screen_char_typed(host, event) == Flow::Cancel
            || contact_screen::screen_char_typed(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        clipboard::screen_char_typed(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, screen: &ScreenView<'_>) {
        clipboard::screen_closing(host, screen);
        contact_screen::screen_closing(host, screen);
        link_screen::screen_closing(host, screen);
    }

    fn client_reset(&self) {
        client::reset();
        link_item::client_forget();
        bulb::forget();
        clipboard::reset();
        contact_screen::reset();
        link_screen::reset();
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        // A display link's target (the display link item's selection) and its screen's source
        // and settings, and what a link, nixie tube or display board holds, for tests.
        commands.push(Command::op(
            "create_debug display_link <pos:block_pos> <target:text>",
            2,
        ));
        commands.push(Command::op("create_debug display_state <pos:block_pos>", 2));
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        display_command(host, event)
    }
}

/// Use the game's component formatter rather than substituting placeholders in resolved text.
pub(crate) fn with_language<T>(host: &dyn Host, f: impl FnOnce(&Lang<'_>) -> T) -> T {
    f(&Lang {
        resolve: &|key, args| {
            host.text_string(&Text::translate(
                key,
                args.iter().map(|&s| Text::literal(s)).collect(),
            ))
        },
    })
}

/// [`with_language`] for what a display shows: each phrase as a name, for each client to read.
pub(crate) fn with_names<T>(host: &dyn Host, f: impl FnOnce(&Lang<'_>) -> T) -> T {
    with_language(host, |lang| {
        f(&Lang {
            resolve: &|key, args| {
                let plain: Vec<String> = args.iter().map(|a| display::plain(a)).collect();
                let plain: Vec<&str> = plain.iter().map(String::as_str).collect();
                display::name_with(key, args, &lang.format(key, &plain))
            },
        })
    })
}

/// An item id as its English name (`oak_planks` as `Oak Planks`), for the sorts that hold only
/// the id.
pub(crate) fn item_name(id: &str) -> String {
    let (_, path) = id.split_once(':').unwrap_or(("minecraft", id));
    path.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The value of property `key` of the block at `pos`.
fn property(lv: &ServerLevel<'_>, pos: [i32; 3], key: &str) -> Option<String> {
    lv.level
        .block_property(&*lv.host, pos, key)
        .map(str::to_owned)
}

/// The block's name at `pos` (`minecraft:target`).
fn block_name(lv: &ServerLevel<'_>, pos: [i32; 3]) -> String {
    lv.block_state(pos)
        .and_then(|s| lv.state_name(s))
        .unwrap_or_else(|| "minecraft:air".to_owned())
}

/// A display link's facing and `powered`; None for any other block.
fn link_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Dir, bool)> {
    match block_at(lv, pos)? {
        (Block::DisplayLink, i) => Some((i.facing?, i.powered)),
        _ => None,
    }
}

fn nixie_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<NixieState> {
    let (b, info) = block_at(lv, pos)?;
    if !display::is_nixie(b) {
        return None;
    }
    Some(NixieState {
        facing: info.facing?,
        face: Face::read(&property(lv, pos, "double_face")?)?,
        waterlogged: info.waterlogged,
    })
}

fn board_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<BoardState> {
    let (b, info) = block_at(lv, pos)?;
    if b != Block::DisplayBoard {
        return None;
    }
    Some(BoardState {
        facing: info.facing?,
        up: property(lv, pos, "up").as_deref() == Some("true"),
        down: property(lv, pos, "down").as_deref() == Some("true"),
        waterlogged: info.waterlogged,
    })
}

/// A vanilla sign's (`SignBlockEntity`) kind and lines: whether it hangs, its front and back.
fn sign_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(bool, [String; 4], [String; 4])> {
    let name = block_name(lv, pos);
    if !name.ends_with("_sign") {
        return None;
    }
    let data = lv.host.block_entity(lv.level, pos)?.data(&*lv.host)?;
    let side = |key: &str| -> [String; 4] {
        let mut lines: [String; 4] = Default::default();
        if let Some(Tag::Compound(t)) = data.get(&key.into())
            && let Some(Tag::List(messages)) = t.get(&"messages".into())
        {
            for (line, m) in lines.iter_mut().zip(messages) {
                *line = message_text(m);
            }
        }
        lines
    };
    Some((
        name.ends_with("hanging_sign"),
        side("front_text"),
        side("back_text"),
    ))
}

/// A sign line's plain text, as its component is saved.
fn message_text(tag: &Tag) -> String {
    display::plain(&marked_text(tag))
}

/// The marked text ([`display::parts`]) of a saved component: a string, or a compound with
/// `text` or `translate` (and `extra`).
fn marked_text(tag: &Tag) -> String {
    let string = |c: &Compound, key: &str| match c.get(&key.into()) {
        Some(Tag::String(s)) => Some(display::unmarked(&s.to_string_lossy())),
        _ => None,
    };
    match tag {
        Tag::String(s) => display::unmarked(&s.to_string_lossy()),
        Tag::Compound(c) => {
            let mut out = match string(c, "translate") {
                Some(of) => {
                    let args: Vec<String> = match c.get(&"with".into()) {
                        Some(Tag::List(l)) => l.iter().map(marked_text).collect(),
                        _ => Vec::new(),
                    };
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    let text = string(c, "fallback").unwrap_or_else(|| of.clone());
                    display::name_with(&of, &args, &text)
                }
                None => string(c, "text").unwrap_or_default(),
            };
            let colour =
                string(c, "color").and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok());
            if let Some(rgb) = colour {
                out = display::coloured(&out, rgb);
            }
            if let Some(Tag::List(extra)) = c.get(&"extra".into()) {
                for e in extra {
                    out.push_str(&marked_text(e));
                }
            }
            out
        }
        Tag::List(parts) => parts.iter().map(marked_text).collect(),
        _ => String::new(),
    }
}

/// The built-in sources of the block a link is attached to (`DisplaySource.getAll`).
fn builtin_sources_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> &'static [Source] {
    match block_at(lv, pos).map(|(b, _)| b) {
        Some(Block::Speedometer) => &[Source::KineticSpeed],
        Some(Block::Stressometer) => &[Source::KineticStress],
        Some(Block::Depot | Block::Belt | Block::WeightedEjector) => &[Source::ItemNames],
        Some(Block::CuckooClock) => &[Source::TimeOfDay, Source::StopWatch],
        Some(b) if display::is_nixie(b) => &[Source::NixieTube],
        Some(Block::ContentObserver) => &[
            Source::CountItems,
            Source::ListItems,
            Source::CountFluids,
            Source::ListFluids,
            Source::PackageAddress,
        ],
        Some(Block::FluidTank) => &[Source::Boiler],
        Some(Block::ElevatorContact) => &[Source::CurrentFloor],
        Some(Block::TrackStation) => &[Source::StationSummary, Source::TrainStatus],
        Some(Block::FactoryGauge) => &[Source::GaugeStatus],
        Some(Block::TrackObserver) => &[Source::ObservedTrainName],
        Some(Block::StockpileSwitch) => &[Source::FillLevel],
        Some(Block::AndesiteTunnel | Block::BrassTunnel) => {
            &[Source::AccumulateItems, Source::ItemThroughput]
        }
        Some(b) if create_engine::dye::is_seat(b) => &[Source::EntityName],
        // AllDisplaySources.ENCHANT_POWER `associate(BlockEntityType.ENCHANTING_TABLE)`.
        None if block_name(lv, pos) == "minecraft:enchanting_table" => &[Source::EnchantPower],
        // AllDisplaySources.REDSTONE_POWER `associate(Blocks.TARGET)`.
        None if block_name(lv, pos) == "minecraft:target" => &[Source::RedstonePower],
        // AllDisplaySources.SCOREBOARD `associate(BlockEntityType.COMMAND_BLOCK)`.
        None if matches!(
            block_name(lv, pos).as_str(),
            "minecraft:command_block"
                | "minecraft:chain_command_block"
                | "minecraft:repeating_command_block"
        ) =>
        {
            &[Source::Scoreboard]
        }
        // AllDisplaySources.DEATH_COUNT `associate(Blocks.RESPAWN_ANCHOR)`.
        None if block_name(lv, pos) == "minecraft:respawn_anchor" => &[Source::DeathCount],
        _ => &[],
    }
}

/// One source a link at `pos` may choose: a built-in source or a registered addon source.
#[derive(Clone, Copy)]
struct AvailableSource {
    source: Source,
    addon: Option<crate::api::display::DisplaySource>,
}

impl AvailableSource {
    fn matches(self, source: Source, addon_source: Option<&str>) -> bool {
        self.source == source
            && match self.addon {
                Some(a) => source == Source::Addon && addon_source == Some(a.id),
                None => source != Source::Addon,
            }
    }

    /// The source as the link's screen knows it.
    fn offered(self, target: Option<Target>) -> link_screen::Offered {
        let labels = match self.addon {
            Some(src) => src.labels(),
            None => target.is_some_and(|t| self.source.allows_labeling(t)),
        };
        link_screen::Offered {
            source: self.source,
            addon: (self.addon).map(|a| (a.id.to_owned(), a.label.to_owned())),
            labels,
            modes: self.addon.and_then(|a| a.modes).map(Into::into),
        }
    }
}

/// `DisplaySource.getAll`: the built-in sources of the block followed by sources addons
/// registered for it, in registration order.
fn available_sources(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<AvailableSource> {
    let mut out: Vec<AvailableSource> = builtin_sources_at(lv, pos)
        .iter()
        .map(|&source| AvailableSource {
            source,
            addon: None,
        })
        .collect();
    out.extend(
        crate::api::display::sources_of(&block_name(lv, pos))
            .into_iter()
            .map(|addon| AvailableSource {
                source: Source::Addon,
                addon: Some(addon),
            }),
    );
    out
}

/// `FactoryPanelSupportBehaviour.getLinkedPanels` of the link at `pos`.
pub(crate) fn link_panels(dim: usize, pos: [i32; 3]) -> Vec<([i32; 3], u8)> {
    with_world(|w| {
        w.dims[dim]
            .displays
            .links
            .get(&pos)
            .map(|l| l.panels.clone())
    })
    .flatten()
    .unwrap_or_default()
}

/// `FactoryPanelSupportBehaviour.connect`: the panel joins the link, which refreshes
/// (`changed` → `notifyLink`).
pub(crate) fn panel_connected(dim: usize, link: [i32; 3], panel: ([i32; 3], u8)) {
    let changed = with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let l = d.links.entry(link).or_default();
        if l.panels.contains(&panel) {
            return false;
        }
        l.panels.push(panel);
        l.last = None;
        d.pulses.push(link);
        true
    })
    .unwrap_or(false);
    if changed {
        persist::mark_pos_unsaved(dim, link);
    }
}

/// `FactoryPanelSupportBehaviour.disconnect`: the panel lets go of the link, which refreshes.
pub(crate) fn panel_disconnected(dim: usize, link: [i32; 3], panel: ([i32; 3], u8)) {
    let changed = with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let Some(l) = d.links.get_mut(&link) else {
            return false;
        };
        let before = l.panels.len();
        l.panels.retain(|p| *p != panel);
        if l.panels.len() == before {
            return false;
        }
        l.last = None;
        d.pulses.push(link);
        true
    })
    .unwrap_or(false);
    if changed {
        persist::mark_pos_unsaved(dim, link);
    }
}

/// `FactoryPanelSupportBehaviour.notifyLink` (`updateGatheredData`): the link refreshes in the
/// level's tick.
pub(crate) fn notify_link(dim: usize, link: [i32; 3]) {
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        if let Some(l) = d.links.get_mut(&link) {
            l.last = None;
            d.pulses.push(link);
        }
    });
}

/// The facing of the display link at `pos` (`WrenchableDirectionalBlock.FACING`), if one is.
pub(crate) fn display_link_facing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Dir> {
    link_at(lv, pos).map(|(f, _)| f)
}

/// `DisplayLinkBlockEntity.getSourcePosition`: the first factory gauge joined to it, else the
/// block it is attached to.
fn source_of(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> [i32; 3] {
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim]
            .displays
            .links
            .get(&pos)
            .and_then(|l| l.panels.first().map(|p| p.0))
    })
    .flatten()
    .unwrap_or_else(|| display::source_pos(pos, facing))
}

thread_local! {
    /// The addon source blocks that changed, by level, until its next `tick_displays`.
    static ADDON_CHANGED: RefCell<HashSet<(String, [i32; 3])>> = RefCell::default();
}

/// `DisplayLinkBlock.notifyGatherers` for an addon source block at `pos`, in the level's next
/// tick: an addon may call this from a hook that runs inside one of Create's own writes.
pub(crate) fn notify_addon_source(
    host: &dyn ServerHost,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
) {
    if let Some(dimension) = level.dimension().id(host) {
        ADDON_CHANGED.with_borrow_mut(|c| c.insert((dimension.to_owned(), pos)));
    }
}

fn take_addon_changed(dimension: &str) -> Vec<[i32; 3]> {
    ADDON_CHANGED.with_borrow_mut(|c| {
        c.extract_if(|(d, _)| d == dimension)
            .map(|(_, p)| p)
            .collect()
    })
}

/// `DisplayTarget.get`: an addon target by block first (its ids cannot collide with Create's),
/// then Create's display board, nixie tube, lectern and sign targets.
fn target_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Target> {
    let name = block_name(lv, pos);
    if crate::api::display::target_of(&name).is_some() {
        return Some(Target::Addon);
    }
    match block_at(lv, pos).map(|(b, _)| b) {
        Some(Block::DisplayBoard) => return Some(Target::Board),
        Some(b) if display::is_nixie(b) => return Some(Target::Nixie),
        Some(_) => return None,
        None => {}
    }
    if name == "minecraft:lectern" {
        return Some(Target::Lectern);
    }
    if let Some(sign) = sign_at(lv, pos).map(|(hanging, _, _)| Target::Sign { hanging }) {
        return Some(sign);
    }
    None
}

/// The board controlling the board at `pos` (`getController`).
fn controller_of(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<[i32; 3]> {
    let dim = lv.dim;
    let facing = board_at(lv, pos)?.facing;
    let at = display::controller_pos(pos, facing, |p| board_at(lv, p))?;
    let is = with_world(|w| w.dims[dim].displays.boards.get(&at).map(|b| b.controller)).flatten();
    (is == Some(true)).then_some(at)
}

/// Another block at `pos`: the lines reserved there were the old one's.
pub(crate) fn target_changed(
    dim: usize,
    pos: [i32; 3],
    old: crate::platform::BlockState,
    new: crate::platform::BlockState,
) {
    if old.block() != new.block()
        && with_world(|w| w.dims[dim].displays.target_gone(pos)) == Some(true)
    {
        persist::mark_pos_unsaved(dim, pos);
    }
}

/// `DisplayTarget.reserve`, saved with the target.
fn reserve_line(dim: usize, target: [i32; 3], line: i32, link: [i32; 3]) {
    if with_world(|w| w.dims[dim].displays.reserve(target, line, link)) == Some(true) {
        persist::mark_pos_unsaved(dim, target);
    }
}

/// `DisplayTarget.isReserved`, for one of Create's own targets.
fn is_reserved(lv: &ServerLevel<'_>, target: [i32; 3], line: i32, link: [i32; 3]) -> bool {
    reserved_in(&*lv.host, lv.level, lv.dim, target, line, link)
}

/// `DisplayTarget.isReserved`; a line that is free again is no longer saved with the target.
fn reserved_in(
    host: &dyn ServerHost,
    level: crate::platform::LevelRef,
    dim: usize,
    target: [i32; 3],
    line: i32,
    link: [i32; 3],
) -> bool {
    let (reserved, freed) = with_world(|w| {
        let table = &w.table;
        let d = &mut w.dims[dim].displays;
        let before = d.reserved.len();
        let reserved = d.is_reserved(target, line, link, |p| is_link(table, host, level, p));
        (reserved, d.reserved.len() < before)
    })
    .unwrap_or_default();
    if freed {
        persist::mark_pos_unsaved(dim, target);
    }
    reserved
}

/// `AllBlocks.DISPLAY_LINK.has(level.getBlockState(p))`, from the state table alone (callable
/// while the world is borrowed). Java loads the chunk to ask; here a link in one that isn't loaded
/// still stands, as it did when it reserved the line.
fn is_link(
    table: &create_engine::world::StateTable,
    host: &dyn ServerHost,
    level: crate::platform::LevelRef,
    p: [i32; 3],
) -> bool {
    if !level.is_loaded(host, p) {
        return true;
    }
    let state = level.block_state(host, p).map(super::states::id_or_none);
    let block = state.and_then(|id| table.get(id));
    block.is_some_and(|(b, _)| b == Block::DisplayLink)
}

/// `DisplayTarget.reserve` of an addon's target.
pub(crate) fn reserve_addon_line(
    level: crate::platform::LevelRef,
    on: [i32; 3],
    line: i32,
    link: [i32; 3],
) {
    if let Some(dim) = super::world::level_of(level) {
        reserve_line(dim, on, line, link);
    }
}

/// `DisplayTarget.isReserved` of an addon's target.
pub(crate) fn line_reserved(
    host: &dyn ServerHost,
    level: crate::platform::LevelRef,
    on: [i32; 3],
    line: i32,
    link: [i32; 3],
) -> bool {
    super::world::level_of(level).is_some_and(|dim| reserved_in(host, level, dim, on, line, link))
}

/// `DisplayTargetStats` of a target; an addon target's rows and columns are clamped to
/// `1..=MAX_ROWS` and `1..=MAX_COLUMNS`.
fn stats_of(lv: &ServerLevel<'_>, link: [i32; 3], pos: [i32; 3], target: Target) -> Stats {
    let dim = lv.dim;
    match target {
        // SignDisplayTarget.provideStats.
        Target::Sign { .. } => Stats {
            rows: 4,
            columns: 15,
        },
        // LecternDisplayTarget.provideStats.
        Target::Lectern => Stats {
            rows: 50,
            columns: 256,
        },
        // NixieTubeDisplayTarget.getWidth: two characters a tube.
        Target::Nixie => Stats {
            rows: 1,
            columns: 2 * display::walk_nixies(pos, |p| nixie_at(lv, p)).len() as i32,
        },
        Target::Board => controller_of(lv, pos)
            .and_then(|c| with_world(|w| w.dims[dim].displays.boards.get(&c).map(Board::stats)))
            .flatten()
            .unwrap_or(Stats {
                rows: 1,
                columns: 1,
            }),
        Target::Addon => {
            let name = block_name(lv, pos);
            let Some(target) = crate::api::display::target_of(&name) else {
                return Stats {
                    rows: 1,
                    columns: 1,
                };
            };
            let Some(state) = lv.block_state(pos) else {
                return Stats {
                    rows: 1,
                    columns: 1,
                };
            };
            let query = crate::api::display::TargetQuery {
                host: &*lv.host,
                level: lv.level,
                pos,
                link,
                state,
            };
            let Some(s) = Role::DisplayTarget.call(&*name, "stats", || (target.stats)(&query))
            else {
                return Stats {
                    rows: 1,
                    columns: 1,
                };
            };
            Stats {
                rows: s.rows.clamp(1, crate::api::display::MAX_ROWS),
                columns: s.columns.clamp(1, crate::api::display::MAX_COLUMNS),
            }
        }
    }
}

/// `text` with what the game translates as a [`display::name`].
fn names_in(host: &dyn Host, text: &Text) -> String {
    let mut own = text.clone();
    own.children = Vec::new();
    let shown = display::unmarked(&host.text_string(&own));
    let mut out = match &text.content {
        TextContent::Translatable { key, arguments, .. } => {
            let args: Vec<String> = arguments.iter().map(|a| names_in(host, a)).collect();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            display::name_with(key, &args, &shown)
        }
        _ => shown,
    };
    for child in &text.children {
        out += &names_in(host, child);
    }
    out
}

/// `ItemStack.getHoverName` as a source gives it.
fn item_text(host: &dyn Host, stack: &ItemStack) -> String {
    host.hover_name(stack)
        .map(|name| names_in(host, &name))
        .unwrap_or_default()
}

/// `ItemStack.getHoverName().plainCopy()`: the name without what is appended to it.
pub(crate) fn plain_item_text(host: &dyn Host, stack: &ItemStack) -> String {
    let own = |mut name: Text| {
        name.children = Vec::new();
        names_in(host, &name)
    };
    host.hover_name(stack).map(own).unwrap_or_default()
}

/// `FluidStack.getHoverName` as a source gives it.
fn fluid_text(fluid: Fluid) -> String {
    match fluid {
        Fluid::Potion(p) => display::name(&p.name_key(), &p.name()),
        f => display::name(&format!("#{}", f.id()), &f.name()),
    }
}

/// `CountedItemStackList`: equal item and components, independent of the rendered label.
fn count_stacks(items: Vec<(ItemStack, u32)>) -> Vec<(ItemStack, i64)> {
    let mut entries: Vec<(ItemStack, i64)> = Vec::new();
    for (stack, count) in items {
        match entries
            .iter_mut()
            .find(|(item, _)| item.is_stackable_with(&stack))
        {
            Some((_, total)) => *total += i64::from(count),
            None => entries.push((stack, i64::from(count))),
        }
    }
    entries
}

/// What a source reads from the world now.
fn read_source(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    source: Source,
    config: &Config,
    addon_source: Option<&str>,
    target: Target,
    stats: Stats,
) -> Reading {
    let dim = lv.dim;
    let (link_facing, _) = link_at(lv, pos).unwrap_or((Dir::Up, false));
    let at = source_of(lv, pos, link_facing);
    match source {
        Source::KineticSpeed | Source::KineticStress => {
            let shown = with_world(|w| {
                let g = w.dims[dim].gauges.get(&at)?;
                Some((g.kind, g.shown))
            })
            .flatten();
            use create_engine::gauge::Kind;
            match (source, shown) {
                // KineticBlockEntity.getSpeed: 0 while overstressed.
                (Source::KineticSpeed, Some((Kind::Speed, s))) => {
                    Reading::Speed(Some(if s.overstressed { 0.0 } else { s.speed }))
                }
                (Source::KineticSpeed, _) => Reading::Speed(None),
                (_, Some((Kind::Stress, s))) => Reading::Stress(Some((s.stress, s.capacity))),
                _ => Reading::Stress(None),
            }
        }
        Source::RedstonePower => {
            // `RedstonePowerDisplaySource`: the target block's POWER, or the direct signal into
            // it (`getDirectSignalTo`) when stronger.
            let own = property(lv, at, "power")
                .and_then(|p| p.parse::<i32>().ok())
                .unwrap_or(0);
            let direct = lv.level.direct_signal_to(&*lv.host, at).unwrap_or(0);
            Reading::Power(own.max(direct))
        }
        Source::TimeOfDay | Source::StopWatch => {
            let running = block_at(lv, at).is_some_and(|(b, _)| b == Block::CuckooClock)
                && with_world(|w| w.speed(dim, at))
                    .flatten()
                    .is_some_and(|s| s != 0.0);
            let now = lv.game_time();
            if source == Source::StopWatch {
                return Reading::Watch { now, running };
            }
            let mut rng = create_engine::processing::Rng::new(now as u64);
            let mut next = |n: i32| (rng.next_float() * n as f32) as i32;
            Reading::Time {
                day_time: lv.level.day_time(&*lv.host).unwrap_or(0),
                // Only the overworld's dimension type is `natural`.
                natural: dim == 0,
                running,
                random: [next(70), next(40)],
            }
        }
        Source::ItemNames => {
            // ItemNameDisplaySource: along the link's direction from its source, 32 blocks of
            // depots, ejectors and belts, the stack at each one's centre.
            let mut names = Vec::new();
            let mut p = at;
            let step = link_facing.opposite().offset();
            for _ in 0..32 {
                let Some((b, _)) = block_at(lv, p) else {
                    break;
                };
                let stack = match b {
                    Block::Depot | Block::WeightedEjector => {
                        let held =
                            with_world(|w| w.dims[dim].depots.get(&p).copied().flatten()).flatten();
                        // The ejector uses the same DepotBehaviour. With no transport motion,
                        // the held slot is at the centre.
                        if held.is_none_or(|item| (0.5 - item.position).abs() < 0.25) {
                            super::redstone::slot_stack(lv, p, 0)
                        } else {
                            None
                        }
                    }
                    // BeltBlockEntity.applyToAllItems(.25): the last item within a quarter of
                    // the segment's centre.
                    Block::Belt => with_world(|w| {
                        let d = &w.dims[dim];
                        let c = d.belt_of.get(&p)?;
                        let belt = d.belts.get(c)?;
                        let index = belt.chain.iter().position(|q| *q == p)? as f32;
                        belt.items
                            .items
                            .iter()
                            .rfind(|i| (index + 0.5 - i.position).abs() < 0.25)
                            .cloned()
                    })
                    .flatten()
                    .and_then(|i| super::logistics::belt_stack(lv, &i)),
                    _ => break,
                };
                if let Some(stack) = stack {
                    names.push(item_text(&*lv.host, &stack));
                }
                p = [p[0] + step[0], p[1] + step[1], p[2] + step[2]];
            }
            Reading::Names(names)
        }
        Source::NixieTube => Reading::Nixie(if nixie_at(lv, at).is_some() {
            with_world(|w| w.dims[dim].displays.nixies.get(&at).map(|n| n.full_text())).flatten()
        } else {
            None
        }),
        // `CountedItemStackList`: count equal items with equal components, not equal labels.
        Source::CountItems | Source::ListItems => {
            let items = super::redstone::observed_items(lv, at);
            if source == Source::CountItems {
                return Reading::Count(items.map(|i| i.iter().map(|(_, n)| i64::from(*n)).sum()));
            }
            Reading::Entries(
                count_stacks(items.unwrap_or_default())
                    .into_iter()
                    .map(|(stack, count)| (count, item_text(&*lv.host, &stack)))
                    .collect(),
            )
        }
        // FluidAmountDisplaySource and FluidListDisplaySource.
        Source::CountFluids | Source::ListFluids => {
            let fluids = super::redstone::observed_fluids(lv, at);
            if source == Source::CountFluids {
                return Reading::Fluid(fluids.map(|f| f.iter().map(|(_, n)| i64::from(*n)).sum()));
            }
            Reading::Entries(
                fluids
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(f, n)| (i64::from(n), fluid_text(f)))
                    .collect(),
            )
        }
        // FillLevelDisplaySource.getProgress.
        Source::FillLevel => Reading::Fill(
            with_world(|w| {
                let s = w.dims[dim].detectors.switches.get(&at)?;
                Some(s.progress())
            })
            .flatten(),
        ),
        Source::EntityName => Reading::Text(super::contraptions::seats::rider_name(lv, at)),
        Source::Addon => {
            let name = block_name(lv, at);
            let read = addon_source
                .and_then(|id| crate::api::display::source_for(&name, id))
                .and_then(|src| {
                    let state = lv.block_state(at)?;
                    let stats = crate::api::display::DisplayStats::new(
                        stats.rows.max(1),
                        stats.columns.max(1),
                    );
                    let last = src.modes.map_or(0, |m| m.options.len() - 1);
                    let query = crate::api::display::SourceQuery {
                        host: lv.host,
                        level: lv.level,
                        pos: at,
                        link: pos,
                        state,
                        stats,
                        mode: usize::try_from(config.mode).unwrap_or(0).min(last),
                        label: if src.labels() { &config.label } else { "" },
                        target,
                    };
                    let id = Id::on(src.id, &name);
                    let lines = Role::DisplaySource
                        .call(id, "provide_text", || (src.provide_text)(&query))?;
                    let lines = display::addon_lines(
                        lines,
                        crate::api::display::MAX_ROWS as usize,
                        crate::api::display::MAX_COLUMNS as usize,
                    );
                    let Some(single) = src.single else {
                        return Some(Reading::Addon(lines));
                    };
                    let bar = match single.bar {
                        Some(active) => {
                            Role::DisplaySource.call(id, "progress_bar", || active(&query))?
                        }
                        None => false,
                    };
                    let line = display::AddonLine {
                        labels: single.labels,
                        section: match (bar, single.number) {
                            (true, _) => display::AddonSection::Bar,
                            (_, true) => display::AddonSection::Number,
                            _ => display::AddonSection::Text,
                        },
                    };
                    Some(Reading::AddonLine(lines.into_iter().next(), line))
                });
            read.unwrap_or(Reading::Addon(Vec::new()))
        }
        // EnchantPowerDisplaySource: each valid bookshelf (`isValidBookShelf`: a power provider
        // with a transmitter between it and the table) gives one (`getEnchantPowerBonus`).
        Source::EnchantPower => {
            if block_name(lv, at) != "minecraft:enchanting_table" {
                return Reading::Count(None);
            }
            let tagged = |p: [i32; 3], tag: &str| {
                lv.block_state(p).is_some_and(|s| {
                    crate::glue::block_in_tag(lv.host.tags(), s.block(), tag) == Some(true)
                })
            };
            let power = display::bookshelf_offsets()
                .into_iter()
                .filter(|o| {
                    tagged(
                        [at[0] + o[0], at[1] + o[1], at[2] + o[2]],
                        "minecraft:enchantment_power_provider",
                    ) && tagged(
                        [at[0] + o[0] / 2, at[1] + o[1], at[2] + o[2] / 2],
                        "minecraft:enchantment_power_transmitter",
                    )
                })
                .count() as i32;
            let mut rng = create_engine::processing::Rng::new(lv.game_time() as u64);
            let a = (rng.next_float() * 8.0) as i32;
            let b = (rng.next_float() * (power.min(15) + 1) as f32) as i32;
            Reading::Count(Some(i64::from(display::enchant_cost(power, a, b))))
        }
        // The tunnels' counts are the link's own (`itemReceived`).
        Source::AccumulateItems | Source::ItemThroughput => Reading::Now(lv.game_time()),
        Source::Boiler => Reading::Boiler(boiler_view(lv, at)),
        Source::CurrentFloor => Reading::Text(super::contraptions::contact_floor(lv, at)),
        Source::TrainStatus => Reading::Text(super::trains::waiting_status(lv, at)),
        Source::ObservedTrainName => Reading::Text(super::trains::observed_train_name(lv, at)),
        Source::PackageAddress => Reading::Text(package_address(lv, at)),
        Source::StationSummary => {
            let filter = with_world(|w| {
                w.dims[dim]
                    .displays
                    .links
                    .get(&pos)
                    .and_then(|l| l.config.filter.clone())
            })
            .flatten()
            .unwrap_or_default();
            Reading::Summary(summary::arrivals(&filter))
        }
        Source::GaugeStatus => Reading::Entries(super::stock::gauge_status(lv, pos)),
        // `ScoreboardDisplaySource.showScoreboard`: the objective's stored scores, smallest
        // first (sorted when drawn); a missing objective shows its name with 404.
        Source::Scoreboard => {
            let name = config.objective.clone().unwrap_or_default();
            let Some(objective) = lv.host.objective(&name) else {
                let text = with_names(&*lv.host, |lang| {
                    lang.format(
                        "create.display_source.scoreboard.objective_not_found",
                        &[&name],
                    )
                });
                return Reading::Scores(vec![(404, text)]);
            };
            let mut scores = Vec::new();
            let _ = objective.visit_scores(&*lv.host, &mut |entry| {
                scores.push((i64::from(entry.value), entry.holder.to_owned()));
                std::ops::ControlFlow::Continue(())
            });
            Reading::Scores(scores)
        }
        // `StatTrackingDisplaySource`: the synthetic objective's scores kept in step with the
        // players' death counters.
        Source::DeathCount => {
            const OBJECTIVE: &str = "create_auto_deaths";
            let objective = match lv.host.objective(OBJECTIVE) {
                Some(o) => Some(o),
                None => lv
                    .host
                    .add_objective(
                        OBJECTIVE,
                        "dummy",
                        Text::translate(
                            "create.display_source.scoreboard.objective.deaths",
                            Vec::new(),
                        ),
                        crate::platform::ObjectiveRenderType::Integer,
                    )
                    .ok(),
            };
            let Some(objective) = objective else {
                return Reading::Scores(Vec::new());
            };
            for player in lv.host.players().server_players() {
                let deaths = player
                    .stat(
                        &*lv.host,
                        crate::platform::StatType::Custom,
                        "minecraft:deaths",
                    )
                    .unwrap_or(0);
                let _ = objective.set_score(
                    &mut *lv.host,
                    crate::platform::ScoreHolder::Player(player),
                    deaths,
                );
            }
            let mut scores = Vec::new();
            let _ = objective.visit_scores(&*lv.host, &mut |entry| {
                scores.push((i64::from(entry.value), entry.holder.to_owned()));
                std::ops::ControlFlow::Continue(())
            });
            Reading::Scores(scores)
        }
    }
}

/// `DisplayLinkBlock.sendToGatherers(.., itemReceived, AccumulatedItemCountDisplaySource)`:
/// `amount` items went into the tunnel at `tunnel`; the links attached to it counting them (not
/// powered) count them and refresh.
/// `BoilerDisplaySource.getComponents`: the boiler of the tank at `pos` (its controller's), as
/// `calcMinMaxForSize` leaves it; a tank with no engine or whistle has the empty boiler data.
fn boiler_view(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<display::BoilerView> {
    use create_engine::steam;
    let dim = lv.dim;
    with_world(|w| {
        let d = &w.dims[dim];
        let (controller, multi) = d.tanks.get(pos)?;
        let size = multi.blocks();
        let empty = steam::Boiler::default();
        let b = d.boilers.get(&controller).map_or(&empty, |b| &b.data);
        Some(display::BoilerView {
            passive: b.passive_heat,
            active_heat: b.active_heat,
            for_size: steam::max_heat_for_size(size),
            for_water: b.max_heat_for_water(),
        })
    })
    .flatten()
}

/// `PackageAddressDisplaySource.provideLine`: the address of the first package passing the
/// smart observer's filter in the inventory it looks at, else on the chain conveyor there.
fn package_address(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    let Some((Block::ContentObserver, info)) = block_at(lv, pos) else {
        return None;
    };
    let target = create_engine::observe::target_pos(pos, info.target?, info.facing?);
    let dim = lv.dim;
    let filter = with_world(|w| w.dims[dim].detectors.filter(pos).cloned()).flatten();
    let passes = |lv: &ServerLevel<'_>, stack: &ItemStack| {
        use create_engine::filter::Passes;
        let id = stack.item().name(&*lv.host);
        create_engine::package::is_package(&id)
            && filters::Detector {
                host: &*lv.host,
                filter: filter.as_ref(),
            }
            .item(&id)
    };
    match lv
        .level
        .capability(&mut *lv.host, &crate::platform::ITEMS, target, None)
    {
        Some(handler) => {
            let size = handler.size(&mut *lv.host);
            for i in 0..size {
                if handler.amount(&mut *lv.host, i) == 0 {
                    continue;
                }
                let Some(stack) = handler
                    .resource(&mut *lv.host, i)
                    .and_then(|r| r.to_stack(1))
                else {
                    continue;
                };
                if passes(lv, &stack) {
                    return Some(filters::address(&stack));
                }
            }
            None
        }
        None => super::packages::looping_packages(dim, target)
            .into_iter()
            .find(|s| passes(lv, s))
            .map(|s| filters::address(&s)),
    }
}

pub(crate) fn items_through_tunnel(lv: &mut ServerLevel<'_>, tunnel: [i32; 3], amount: i32) {
    let dim = lv.dim;
    let now = lv.game_time();
    for d in Dir::ALL {
        let p = super::redstone::offset(tunnel, d);
        let Some((facing, powered)) = link_at(lv, p) else {
            continue;
        };
        if powered || display::source_pos(p, facing) != tunnel {
            continue;
        }
        let counted = with_world(|w| {
            let l = w.dims[dim].displays.links.get_mut(&p)?;
            match l.source? {
                Source::AccumulateItems => {
                    l.config.collected = l.config.collected.wrapping_add(amount);
                }
                Source::ItemThroughput => l.config.throughput.received(amount, now),
                _ => return None,
            }
            l.last = None;
            Some(())
        })
        .flatten();
        if counted.is_some() {
            mark(lv, p);
            update(lv, p);
        }
    }
}

/// `DisplayLinkBlock.shouldBePowered`: a signal from any side but the one it is attached to.
fn link_powered(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> bool {
    Dir::ALL
        .into_iter()
        .filter(|&d| d != facing.opposite())
        .any(|d| {
            lv.signal(
                super::redstone::offset(pos, d),
                super::redstone::direction(d),
            ) != 0
        })
}

fn mark(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    persist::mark_pos_unsaved(lv.dim, pos);
}

/// SNBT string literal.
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// A line as a text component in SNBT: plain text as a string, a styled one (`display::spans`)
/// as an empty text with each run in its colour.
fn text_snbt(s: &str) -> String {
    let spans = display::spans(s);
    if spans.iter().all(|(_, c)| c.is_none()) {
        return quoted(&display::plain(s));
    }
    let extra: Vec<String> = spans
        .iter()
        .map(|(t, c)| match c {
            Some(rgb) => format!("{{text:{},color:\"#{rgb:06X}\"}}", quoted(t)),
            None => format!("{{text:{}}}", quoted(t)),
        })
        .collect();
    format!("{{text:\"\",extra:[{}]}}", extra.join(","))
}

/// A page as a text component in SNBT, its names left for each reader's game.
fn page_snbt(page: &str) -> String {
    let own = |part: &Part| {
        let (body, colour) = match part {
            Part::Text { text, colour } => (format!("text:{}", quoted(text)), colour),
            Part::Name {
                of,
                args,
                text,
                colour,
            } => {
                let args: Vec<String> = args.iter().map(|a| page_snbt(a)).collect();
                let with = match args.is_empty() {
                    true => String::new(),
                    false => format!(",with:[{}]", args.join(",")),
                };
                let (of, text) = (quoted(of), quoted(text));
                (format!("translate:{of}{with},fallback:{text}"), colour)
            }
        };
        let colour = colour.map_or_else(String::new, |rgb| format!(",color:\"#{rgb:06X}\""));
        format!("{{{body}{colour}}}")
    };
    match &display::parts(page)[..] {
        [] => "{text:\"\"}".to_owned(),
        [one] => own(one),
        parts => {
            let parts: Vec<String> = parts.iter().map(own).collect();
            format!("{{text:\"\",extra:[{}]}}", parts.join(","))
        }
    }
}

/// `text` with its fluids named by their key (`FluidType.getDescriptionId`), as a book's
/// component needs it: the first the game has words for.
fn fluids_by_key(host: &dyn Host, text: &str) -> String {
    let key = |id: &str| {
        let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
        ["fluid_type", "fluid", "block"]
            .map(|kind| format!("{kind}.{ns}.{path}"))
            .into_iter()
            .find(|key| host.text_string(&Text::translate(key.as_str(), Vec::new())) != *key)
    };
    let mut pieces = text.split(display::NAME);
    let mut out = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        out.push(display::NAME);
        let fluid = piece.strip_prefix('#').and_then(|p| {
            let (id, rest) = p.split_once(display::NAMED)?;
            Some((key(id)?, rest))
        });
        match fluid {
            Some((key, rest)) => {
                out.push_str(&key);
                out.push(display::NAMED);
                out.push_str(rest);
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// `SignDisplayTarget.acceptText`: from `line` down both sides, each cut to the sign's line
/// width (`getString(getMaxTextLineWidth)`: 90, a hanging sign's 60); only lines that differ
/// are written, through `/data`, which redraws the sign.
fn write_sign(
    lv: &mut ServerLevel<'_>,
    link: [i32; 3],
    target: [i32; 3],
    line: i32,
    text: &[String],
) {
    let dim = lv.dim;
    let Some((hanging, front, back)) = sign_at(lv, target) else {
        return;
    };
    let width = if hanging { 60 } else { 90 };
    let current: Vec<(String, String)> = front.into_iter().zip(back).collect();
    let mut commands = Vec::new();
    for (i, t) in text.iter().enumerate() {
        let at = i as i32 + line;
        if !(0..4).contains(&at) {
            break;
        }
        if i == 0 {
            reserve_line(dim, target, at, link);
        } else if is_reserved(lv, target, at, link) {
            break;
        }
        let content = display::truncate(t, width);
        let styled = display::spans(&content).iter().any(|(_, c)| c.is_some());
        let (front, back) = &current[at as usize];
        for (side, now) in [("front_text", front), ("back_text", back)] {
            // A styled line is written again: its colours may change under the same text.
            if *now != display::plain(&content) || styled {
                commands.push(format!(
                    "data modify block {} {} {} {side}.messages[{at}] set value {}",
                    target[0],
                    target[1],
                    target[2],
                    text_snbt(&content)
                ));
            }
        }
    }
    for c in commands {
        lv.run_command(&c);
    }
}

/// `LecternDisplayTarget.acceptText`: the lectern's book takes the text a page a line from
/// page `line` (blank pages before it, at most 50); a book and quill is signed first
/// ("Printed Book" by "Data Gatherer"). Through `/data`, which updates the lectern.
fn write_lectern(
    lv: &mut ServerLevel<'_>,
    link: [i32; 3],
    target: [i32; 3],
    line: i32,
    text: &[String],
) {
    let dim = lv.dim;
    let text: Vec<String> = (text.iter()).map(|t| fluids_by_key(&*lv.host, t)).collect();
    let Some(data) = lv
        .host
        .block_entity(lv.level, target)
        .and_then(|e| e.data(&*lv.host))
    else {
        return;
    };
    let Some(Tag::Compound(book)) = data.get(&"Book".into()) else {
        return;
    };
    let id = match book.get(&"id".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => return,
    };
    let components = match book.get(&"components".into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    // A page's text, whether it is filtered or not.
    let page_text = |t: &Tag| -> String {
        match t {
            Tag::Compound(c) if c.get(&"raw".into()).is_some() => {
                c.get(&"raw".into()).map(marked_text).unwrap_or_default()
            }
            other => marked_text(other),
        }
    };
    let pages_of = |key: &str| -> Vec<String> {
        match components.get(&key.into()) {
            Some(Tag::Compound(c)) => match c.get(&"pages".into()) {
                Some(Tag::List(l)) => l.iter().map(page_text).collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    };
    let (written, mut pages) = match id.as_str() {
        "minecraft:written_book" => (true, pages_of("minecraft:written_book_content")),
        "minecraft:writable_book" => (false, pages_of("minecraft:writable_book_content")),
        _ => return,
    };
    let before = pages.clone();
    let mut i = 0i32;
    while i - line < text.len() as i32 && i < 50 {
        let at = i as usize;
        if pages.len() <= at {
            pages.push(if i < line {
                String::new()
            } else {
                text[(i - line) as usize].clone()
            });
        } else if i >= line {
            if i == line {
                reserve_line(dim, target, i, link);
            // `isReserved(i - line, ..)`, as Create asks it.
            } else if is_reserved(lv, target, i - line, link) {
                break;
            }
            pages[at] = text[(i - line) as usize].clone();
        }
        i += 1;
    }
    if written && pages == before {
        return;
    }
    let list = pages
        .iter()
        .map(|p| format!("{{raw:{}}}", page_snbt(p)))
        .collect::<Vec<_>>()
        .join(",");
    let command = if written {
        format!(
            "data modify block {} {} {} Book.components.\"minecraft:written_book_content\".pages \
             set value [{list}]",
            target[0], target[1], target[2]
        )
    } else {
        format!(
            "data modify block {} {} {} Book set value {{id:\"minecraft:written_book\",count:1,\
             components:{{\"minecraft:written_book_content\":{{title:{{raw:\"Printed Book\"}},\
             author:\"Data Gatherer\",generation:0,resolved:1b,pages:[{list}]}}}}}}",
            target[0], target[1], target[2]
        )
    };
    lv.run_command(&command);
}

/// `DisplayLinkBlockEntity.updateGatheredData`: the source's text written to the target.
fn update(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((facing, _)) = link_at(lv, pos) else {
        return;
    };
    let Some(link) = with_world(|w| w.dims[dim].displays.links.get(&pos).cloned()).flatten() else {
        return;
    };
    let source_pos = source_of(lv, pos, facing);
    let target_pos = link.target(pos);
    if !lv.is_loaded(target_pos) || !lv.is_loaded(source_pos) {
        return;
    }
    let target = target_at(lv, target_pos);
    // The link's source panicked: the link keeps it, and its target what it shows.
    let source_dropped = |lv: &ServerLevel<'_>| {
        link.addon_source
            .as_deref()
            .is_some_and(|id| Role::DisplaySource.dropped(Id::on(id, &block_name(lv, source_pos))))
    };
    if source_dropped(lv) {
        return;
    }
    // The source is gone from the block it reads: forgotten with its settings.
    if let Some(s) = link.source
        && !available_sources(lv, source_pos)
            .iter()
            .any(|a| a.matches(s, link.addon_source.as_deref()))
    {
        with_world(|w| {
            if let Some(l) = w.dims[dim].displays.links.get_mut(&pos) {
                l.source = None;
                l.addon_source = None;
                l.config = Config::default();
                l.due = None;
                l.last = None;
            }
        });
        mark(lv, pos);
        return;
    }
    let (Some(source), Some(target)) = (link.source, target) else {
        return;
    };
    let stats = stats_of(lv, pos, target_pos, target);
    let reading = read_source(
        lv,
        pos,
        source,
        &link.config,
        link.addon_source.as_deref(),
        target,
        stats,
    );
    if source_dropped(lv) || target == Target::Addon && target_at(lv, target_pos).is_none() {
        return;
    }
    // `StationSummaryDisplaySource.provideFlapDisplayText`: departures shown on a board.
    if let Reading::Summary(a) = &reading
        && !a.is_empty()
        && target == Target::Board
        && stats.rows > 0
    {
        crate::glue::advancements::award_placer(lv, pos, "display_board_0");
    }
    let Some((line, config, started)) = with_world(|w| {
        let l = w.dims[dim].displays.links.get_mut(&pos)?;
        let had = l.config.start_time;
        let line = with_names(&*lv.host, |lang| l.line(reading, target, stats, lang));
        Some((line, l.config.clone(), had != l.config.start_time))
    })
    .flatten() else {
        return;
    };
    if started {
        mark(lv, pos);
    }
    // `sendPulseNextSync` after the transfer.
    bulb::pulse(lv, pos);
    crate::glue::advancements::award_placer(lv, pos, "display_link");
    match target {
        Target::Nixie => {
            let text = with_names(&*lv.host, |lang| {
                display::provide_text(source, &config, &line, target, lang)
            });
            let first = display::uncoloured(&text.into_iter().next().unwrap_or_default());
            let row = display::walk_nixies(target_pos, |p| nixie_at(lv, p));
            let facings: HashMap<[i32; 3], Dir> = row
                .iter()
                .flat_map(|p| Dir::ALL.map(|d| super::redstone::offset(*p, d)))
                .filter_map(|p| link_at(lv, p).map(|(f, _)| (p, f)))
                .collect();
            let changed: Vec<[i32; 3]> = with_world(|w| {
                let d = &mut w.dims[dim].displays;
                let mut changed = Vec::new();
                for (i, p) in row.iter().enumerate() {
                    if d.nixies
                        .entry(*p)
                        .or_default()
                        .display_custom_text(&first, i as i32)
                    {
                        changed.push(*p);
                        d.shown.push(*p);
                        d.notify_gatherers(*p, |q| facings.get(&q).copied());
                    }
                }
                changed
            })
            .unwrap_or_default();
            for p in changed {
                mark(lv, p);
            }
        }
        Target::Sign { .. } | Target::Lectern => {
            let text = with_names(&*lv.host, |lang| {
                display::provide_text(source, &config, &line, target, lang)
            });
            if target == Target::Lectern {
                write_lectern(lv, pos, target_pos, link.target_line, &text);
            } else {
                write_sign(lv, pos, target_pos, link.target_line, &text);
            }
        }
        Target::Addon => {
            let name = block_name(lv, target_pos);
            if let Some(addon_target) = crate::api::display::target_of(&name) {
                let mut text: Vec<String> = with_names(&*lv.host, |lang| {
                    display::provide_text(source, &config, &line, target, lang)
                })
                .into_iter()
                .map(|t| display::plain(&t))
                .collect();
                if text.is_empty() {
                    text.push(String::new());
                }
                let mut query = crate::api::display::TargetText {
                    host: &mut *lv.host,
                    level: lv.level,
                    pos: target_pos,
                    link: pos,
                    line: link.target_line,
                    text: &text,
                };
                Role::DisplayTarget.call(&*name, "accept_text", || {
                    (addon_target.accept_text)(&mut query);
                });
            }
        }
        Target::Board => {
            let Some(controller) = controller_of(lv, target_pos) else {
                return;
            };
            // `isSpeedRequirementFulfilled`: SpeedLevel.MEDIUM.
            let speed = with_world(|w| w.speed(dim, controller))
                .flatten()
                .unwrap_or(0.0);
            if speed.abs() < config::rules().medium_speed {
                return;
            }
            // `FlapDisplaySection.refresh`: each client's `getString()`.
            let text: Vec<Vec<String>> = with_names(&*lv.host, |lang| {
                display::provide_flap_text(source, &config, &line, lang)
                    .into_iter()
                    .map(|l| l.iter().map(|t| display::uncoloured(t)).collect())
                    .collect()
            });
            // `flapDisplayContext`: a list's largest amount.
            let highest = line
                .entries
                .as_ref()
                .map_or(0, |e| e.iter().map(|x| x.0).max().unwrap_or(0));
            let line_at = link.target_line;
            reserve_line(dim, controller, line_at, pos);
            let rows = with_world(|w| {
                let boards = &w.dims[dim].displays.boards;
                boards.get(&controller).map_or(0, |b| b.y_size * 2)
            });
            let reserved: Vec<bool> = (0..rows.unwrap_or(0))
                .map(|l| l > line_at && is_reserved(lv, controller, l, pos))
                .collect();
            let changed = {
                let lv = &*lv;
                with_world(|w| {
                    let d = &mut w.dims[dim].displays;
                    let b = d.boards.get_mut(&controller)?;
                    let changed = with_language(&*lv.host, |lang| {
                        display::accept_flap_text(
                            b,
                            line_at.max(0) as usize,
                            &text,
                            source,
                            &config,
                            line.kind,
                            highest,
                            lang,
                            |l| reserved.get(l).copied().unwrap_or(false),
                        )
                    });
                    if changed {
                        d.shown.push(controller);
                    }
                    Some(changed)
                })
                .flatten()
            };
            if changed == Some(true) {
                mark(lv, controller);
            }
        }
    }
}

/// `tickSource`: due again in the source's interval; nothing while powered.
fn tick_source(lv: &mut ServerLevel<'_>, pos: [i32; 3], now: i64) {
    let dim = lv.dim;
    with_world(|w| w.dims[dim].displays.schedule(pos, now));
    let Some((_, powered)) = link_at(lv, pos) else {
        return;
    };
    if !powered {
        update(lv, pos);
    }
}

/// Boards placed or removed: the rows around them join again (`updateColumn`, `updateShape`),
/// then each board looks for its place (`updateControllerStatus`).
fn tick_boards(lv: &mut ServerLevel<'_>, checks: Vec<[i32; 3]>) {
    let dim = lv.dim;
    let mut todo: Vec<[i32; 3]> = Vec::new();
    for pos in checks {
        todo.push(pos);
        for d in Dir::ALL {
            todo.push(super::redstone::offset(pos, d));
        }
    }
    // Every board joined to those, in the plane of each one's face (at most a 64 by 64 wall).
    let mut seen: Vec<[i32; 3]> = Vec::new();
    let mut known: HashSet<[i32; 3]> = HashSet::new();
    while let Some(p) = todo.pop() {
        if seen.len() >= 4096 || !known.insert(p) {
            continue;
        }
        let Some(s) = board_at(lv, p) else {
            continue;
        };
        seen.push(p);
        let across = display::clockwise(s.facing);
        for d in [Dir::Up, Dir::Down, across, across.opposite()] {
            let q = super::redstone::offset(p, d);
            if board_at(lv, q).is_some_and(|t| t.facing == s.facing) {
                todo.push(q);
            }
        }
    }
    for &p in &seen {
        let Some(s) = board_at(lv, p) else {
            continue;
        };
        let (down, up) = display::column_connections(p, s.facing, |q| {
            if !lv.is_loaded(q) {
                return None;
            }
            board_at(lv, q).map(|b| b.facing)
        });
        for (key, now, want) in [("down", s.down, down), ("up", s.up, up)] {
            if now != want {
                let _ = crate::glue::items::wrench::switch_property(
                    lv,
                    p,
                    key,
                    if want { "true" } else { "false" },
                );
            }
        }
    }
    for &p in &seen {
        let Some(s) = board_at(lv, p) else {
            continue;
        };
        let (c, x, y) = display::controller_status(p, s, |q| board_at(lv, q));
        let changed = with_world(|w| {
            let d = &mut w.dims[dim].displays;
            let b = d.boards.entry(p).or_default();
            let changed = b.set_status(c, x, y);
            if changed {
                d.shown.push(p);
            }
            changed
        })
        .unwrap_or(false);
        if changed {
            mark(lv, p);
        }
    }
}

/// After a level's tick: links whose neighbours changed follow their signal, boards join, links
/// due or told by their source refresh, and clients hear of tubes and boards that changed.
/// Nothing runs when nothing is due.
pub(in crate::glue) fn tick_displays(lv: &mut ServerLevel<'_>) {
    link_item::take_placed(lv);
    summary::tick(lv);
    let dim = lv.dim;
    for station in summary::stations_to_tell(dim) {
        notify_gatherers(lv, station);
    }
    for source in take_addon_changed(lv.dimension) {
        notify_gatherers(lv, source);
    }
    let now = lv.game_time();
    if with_world(|w| w.dims[dim].displays.idle(now)).unwrap_or(true) {
        return;
    }
    let Some((mut checks, boards, mut nixies)) = with_world(|w| {
        let d = &mut w.dims[dim].displays;
        (
            std::mem::take(&mut d.checks),
            std::mem::take(&mut d.board_checks),
            std::mem::take(&mut d.nixie_checks),
        )
    }) else {
        return;
    };
    nixies.sort_unstable();
    nixies.dedup();
    for pos in nixies {
        update_nixie_power(lv, pos);
    }
    checks.sort_unstable();
    checks.dedup();
    for pos in checks {
        // DisplayLinkBlock.neighborChanged: `powered` follows; a link no longer powered
        // refreshes now (`onNoLongerPowered`), the stopwatch starting again.
        let Some((facing, was)) = link_at(lv, pos) else {
            continue;
        };
        // A neighbour of a link reading redstone power may be its source (`sendToGatherers`).
        let reads_power = with_world(|w| {
            w.dims[dim]
                .displays
                .links
                .get(&pos)
                .is_some_and(|l| l.source == Some(Source::RedstonePower))
        })
        .unwrap_or(false);
        let powered = link_powered(lv, pos, facing);
        if powered != was {
            lv.set_property(
                pos,
                "powered",
                if powered { "true" } else { "false" },
                UPDATE_CLIENTS,
            );
            if !powered {
                let had = with_world(|w| {
                    let d = &mut w.dims[dim].displays;
                    let l = d.links.get_mut(&pos)?;
                    l.source?;
                    // `onSignalReset`: the stopwatch starts again; a tunnel's count goes.
                    if l.source == Some(Source::StopWatch) {
                        l.config.start_time = Some(now);
                        l.last = None;
                    }
                    if matches!(
                        l.source,
                        Some(Source::AccumulateItems | Source::ItemThroughput)
                    ) {
                        l.config.collected = 0;
                        l.last = None;
                    }
                    d.schedule(pos, now);
                    Some(())
                })
                .flatten();
                if had.is_some() {
                    mark(lv, pos);
                    update(lv, pos);
                }
                continue;
            }
        }
        if reads_power {
            tick_source(lv, pos, now);
        }
    }
    if !boards.is_empty() {
        tick_boards(lv, boards);
    }
    let mut due = with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let mut due = std::mem::take(&mut d.pulses);
        due.extend(d.take_due(now));
        due
    })
    .unwrap_or_default();
    due.sort_unstable();
    due.dedup();
    for pos in due {
        tick_source(lv, pos, now);
    }
    // Tubes changed by this tick's links may have told links reading them: next tick.
    send_changed(lv);
}

/// The tubes and boards changed since they were last sent, to the players watching them.
pub(super) fn send_changed(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let (mut shown, mut forgotten) = with_world(|w| {
        let d = &mut w.dims[dim].displays;
        (
            std::mem::take(&mut d.shown),
            std::mem::take(&mut d.forgotten),
        )
    })
    .unwrap_or_default();
    if shown.is_empty() && forgotten.is_empty() {
        return;
    }
    for list in [&mut shown, &mut forgotten] {
        list.sort_unstable();
        list.dedup();
    }
    let all: Vec<Shown> = shown_at(dim, &shown)
        .into_iter()
        .chain(forgotten.iter().map(|&pos| Shown::Forget { pos }))
        .collect();
    sent_transitions(dim, &shown);
    let changed: Vec<[i32; 3]> = all.iter().map(place).collect();
    for (players, seen) in nearby::by_watchers(lv, &changed) {
        let seen: HashSet<[i32; 3]> = seen.into_iter().collect();
        let theirs = all.iter().filter(|s| seen.contains(&place(s)));
        send_displays(lv, &players, &theirs.cloned().collect::<Vec<_>>());
    }
    for contents in &all {
        let now = display::encode(std::slice::from_ref(contents));
        super::drawn::publish(lv, place(contents), super::drawn::snapshot([now]));
    }
}

fn place(shown: &Shown) -> [i32; 3] {
    match shown {
        Shown::Nixie { pos, .. } | Shown::Board { pos, .. } | Shown::Forget { pos } => *pos,
    }
}

/// `write` clears `sendTransition` once sent.
fn sent_transitions(dim: usize, boards: &[[i32; 3]]) {
    with_world(|w| {
        for pos in boards {
            let board = w.dims[dim].displays.boards.get_mut(pos);
            for line in board
                .filter(|b| b.controller)
                .iter_mut()
                .flat_map(|b| b.lines())
            {
                for s in &mut line.sections {
                    s.transition = false;
                }
            }
        }
    });
}

/// What clients are told of the tubes and boards `list`.
fn shown_at(dim: usize, list: &[[i32; 3]]) -> Vec<Shown> {
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let mut all = Vec::new();
        for &pos in list {
            if let Some(n) = d.nixies.get(&pos) {
                all.push(Shown::Nixie {
                    pos,
                    text: n.custom.clone(),
                    index: n.index,
                    redstone: n.redstone,
                });
            } else if let Some(b) = d.boards.get_mut(&pos) {
                all.push(if b.controller {
                    Shown::Board {
                        pos,
                        x_size: b.x_size,
                        y_size: b.y_size,
                        lines: b.lines().clone(),
                        colour: b.colour.clone(),
                        glowing: b.glowing.clone(),
                    }
                } else {
                    Shown::Board {
                        pos,
                        x_size: 1,
                        y_size: 1,
                        lines: Vec::new(),
                        colour: Vec::new(),
                        glowing: Vec::new(),
                    }
                });
            }
        }
        all
    })
    .unwrap_or_default()
}

fn send_displays(lv: &mut ServerLevel<'_>, players: &[PlayerRef], all: &[Shown]) {
    // Well under the message size limit: 16 at a time.
    for chunk in all.chunks(16) {
        let m = display::encode(chunk);
        net::send_to_players(&mut *lv.host, players, display::CHANNEL, &m);
    }
}

/// The tubes and boards in `columns`, to `player` who came to see them.
fn show_displays(lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
    let dim = lv.dim;
    let list = with_world(|w| {
        let d = &w.dims[dim].displays;
        let boards = d.boards.iter().filter(|(_, b)| b.controller);
        nearby::within(columns, d.nixies.keys().chain(boards.map(|(p, _)| p)))
    })
    .unwrap_or_default();
    send_displays(lv, &[player], &shown_at(dim, &list));
}

/// `NixieTubeBlock.getPower`: the strongest signal into the tube from any side, and the
/// strongest signal upward from the blocks beside it but the one behind it.
fn nixie_power(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> i32 {
    let mut power = 0;
    for d in Dir::ALL {
        let at = super::redstone::offset(pos, d);
        power = power.max(lv.signal(at, super::redstone::direction(d)));
        if facing.opposite() != d {
            power = power.max(lv.signal(at, crate::platform::Direction::Up));
        }
    }
    power
}

/// The links beside `pos`, by their facing (for `notifyGatherers`).
/// `DisplayLinkBlock.notifyGatherers`: the links attached to `pos` refresh now.
pub(crate) fn notify_gatherers(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let links = links_beside(lv, pos);
    if links.is_empty() {
        return;
    }
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim]
            .displays
            .notify_gatherers(pos, |q| links.get(&q).copied())
    });
}

fn links_beside(lv: &ServerLevel<'_>, pos: [i32; 3]) -> HashMap<[i32; 3], Dir> {
    Dir::ALL
        .into_iter()
        .map(|d| super::redstone::offset(pos, d))
        .filter_map(|p| link_at(lv, p).map(|(f, _)| (p, f)))
        .collect()
}

/// `NixieTubeBlock.updateDisplayedRedstoneValue`: a tube without custom text shows the power
/// it gets (`updateRedstoneStrength`), telling the links reading it (`notifyGatherers`).
fn update_nixie_power(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(state) = nixie_at(lv, pos) else {
        return;
    };
    let dim = lv.dim;
    let reacts = with_world(|w| {
        w.dims[dim]
            .displays
            .nixies
            .get(&pos)
            .is_some_and(|n| n.custom.is_none())
    })
    .unwrap_or(false);
    if !reacts {
        return;
    }
    let power = nixie_power(lv, pos, state.facing);
    let links = links_beside(lv, pos);
    let changed = with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let changed = d
            .nixies
            .entry(pos)
            .or_default()
            .update_redstone_strength(power);
        if changed {
            d.shown.push(pos);
            d.notify_gatherers(pos, |q| links.get(&q).copied());
        }
        changed
    })
    .unwrap_or(false);
    if changed {
        mark(lv, pos);
    }
}

/// The nixie tubes' clicks (`NixieTubeBlock.useItemOn`).
struct NixieBlock;

#[crate::platform::sunrise_part]
impl BlockPart for NixieBlock {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let Some(stack) = event.click.stack else {
            return Some(InteractionResult::TryWithEmptyHand);
        };
        match host {
            HostSide::Server(host) => {
                let stack = stack.clone();
                use_nixie(host, event.click, Some(&stack))
            }
            HostSide::Client(host) => {
                let player = host.player(event.click.player)?;
                if super::items::sneaking(&*host, player) {
                    return None;
                }
                let held = stack.item().name(&*host);
                let named =
                    filters::plain_name(filters::component(&*host, stack, "minecraft:custom_name"))
                        .is_some();
                block_use::nixie(&held, named).map(crate::glue::click_result)
            }
        }
    }

    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        use_nixie(host, event.click, None)
    }
}

/// `NixieTubeBlock.useItemOn`: not while sneaking. An empty hand clears a tube's custom text
/// (back to its redstone strength); a named name tag, or a clipboard (the first entry of the
/// page last viewed), writes its text across the tube's row, each tube its two characters; a
/// dye recolours the row.
pub(super) fn use_nixie(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
    stack: Option<&ItemStack>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(&*host, click)?;
    if player.entity().is_shift_key_down(&*host) == Some(true) {
        return None;
    }
    let item = stack.map(|s| s.item().name(&*host));
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let pos = click.pos;
    let dim = lv.dim;
    let Some(stack) = stack else {
        // `reactsToRedstone`: nothing to clear.
        let cleared = with_world(|w| {
            let d = &mut w.dims[dim].displays;
            let cleared = d
                .nixies
                .get_mut(&pos)
                .is_some_and(|n| n.clear_custom_text());
            if cleared {
                d.shown.push(pos);
            }
            cleared
        })
        .unwrap_or(false);
        if !cleared {
            return None;
        }
        mark(&lv, pos);
        update_nixie_power(&mut lv, pos);
        return Some(InteractionResult::Success);
    };
    let item = item.unwrap_or_default();
    let clipboard = item == "create:clipboard";
    let name = if clipboard || item == "minecraft:name_tag" {
        filters::plain_name(filters::component(
            &*lv.host,
            stack,
            "minecraft:custom_name",
        ))
    } else {
        None
    };
    block_use::nixie(&item, name.is_some())?;
    let display = clipboard || name.is_some();
    let dye = create_engine::dye::DyeColor::of_item(&item);
    // `ClipboardEntry.getLastViewedEntries`: the page last opened.
    let text = if clipboard {
        let content = clipboard::content(stack);
        let page = usize::try_from(content.previously_opened_page)
            .unwrap_or(0)
            .min(content.pages.len().saturating_sub(1));
        content
            .pages
            .get(page)
            .and_then(|p| p.first())
            .map(|e| e.text.clone())
            .or(name)
            .unwrap_or_default()
    } else {
        name.unwrap_or_default()
    };
    let row = display::walk_nixies(pos, |p| nixie_at(&lv, p));
    for (i, p) in row.into_iter().enumerate() {
        if display {
            let links = links_beside(&lv, p);
            let changed = with_world(|w| {
                let d = &mut w.dims[dim].displays;
                let changed = d
                    .nixies
                    .entry(p)
                    .or_default()
                    .display_custom_text(&text, i as i32);
                if changed {
                    d.shown.push(p);
                    d.notify_gatherers(p, |q| links.get(&q).copied());
                }
                changed
            })
            .unwrap_or(false);
            if changed {
                mark(&lv, p);
            }
        }
        if let Some(colour) = dye {
            let to = create_engine::dye::NIXIE_TUBES[colour as usize];
            if let Some(now) = lv.block_state(p)
                && let Some(next) = super::blocks::recoloured_state(&*lv.host, now, to)
                && next != now
            {
                lv.set_state(p, next, super::server::update_all());
            }
        }
    }
    Some(InteractionResult::Success)
}

// ---------------------------------------------------------------------------------------------
// Placement

/// `DisplayLinkBlock.getStateForPlacement` (on the clicked face) and `FlapDisplayBlock`'s
/// (facing the player, or as the board it was placed against unless sneaking).
struct DisplayBlock;

#[crate::platform::sunrise_part]
impl BlockPart for DisplayBlock {
    /// `DisplayLinkBlock.useWithoutItem` takes any hand (the item's own use passes to it); a
    /// display board takes a click on one of its lines (`FlapDisplayBlock.useItemOn`).
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => {
                let (block, _) = states::id(event.state).and_then(info)?;
                match block {
                    Block::DisplayLink => Some(InteractionResult::TryWithEmptyHand),
                    Block::DisplayBoard => use_board(host, event.click),
                    _ => None,
                }
            }
            HostSide::Client(host) => {
                let (block, _) = crate::glue::client_state(&*host, event.state)?;
                match block {
                    Block::DisplayLink => Some(InteractionResult::TryWithEmptyHand),
                    Block::DisplayBoard => predict_board(host, event),
                    _ => None,
                }
            }
        }
    }

    /// `DisplayLinkBlock.useWithoutItem`: not sneaking, its screen opens (`displayScreen`), or
    /// the player is told it has no target.
    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let (Block::DisplayLink, _) = crate::glue::client_state(&*host, event.state)?
                else {
                    return None;
                };
                let player = host.player(event.click.player)?;
                return (!super::items::sneaking(&*host, player))
                    .then_some(InteractionResult::Success);
            }
        };
        let (block, _) = states::id(event.state).and_then(info)?;
        if block != Block::DisplayLink {
            return None;
        }
        let player = crate::glue::clicker(&*host, event.click)?;
        if super::items::sneaking(&*host, player) {
            return None;
        }
        let dimension = event.click.dimension.key().id().to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        open_screen(&mut lv, player, event.click.pos);
        Some(InteractionResult::SuccessServer)
    }

    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        let block = states::level_block(level, event.state)?;
        let c = event.context;
        let clicked = Dir::ALL[c.face as usize];
        let facing = match block {
            Block::DisplayLink => clicked,
            Block::DisplayBoard => {
                let on = super::redstone::offset([c.pos.x, c.pos.y, c.pos.z], clicked.opposite());
                let against = level
                    .block_state(on)
                    .and_then(|state| states::level_info(level, state))
                    .filter(|(b, _)| *b == Block::DisplayBoard)
                    .and_then(|(_, i)| i.facing);
                let (yaw, _, sneaking) = states::placement_view(c.source);
                match against {
                    Some(f) if !sneaking => f,
                    _ => create_engine::place::horizontal_direction(yaw).opposite(),
                }
            }
            _ => return None,
        };
        let mut props = vec![("facing", super::kinetics::dir_name(facing))];
        // FlapDisplayBlock: `WATERLOGGED` from the fluid where it goes.
        if block == Block::DisplayBoard {
            let water = super::logistics::placement::in_water(level, event);
            props.push(("waterlogged", if water { "true" } else { "false" }));
        }
        let state = super::redstone::with_properties(level, event.state, &props)?;
        Some(Some(state))
    }
}

// ---------------------------------------------------------------------------------------------
// The link's screen

/// `FlapDisplayBlock.useItemOn` on the client: the click is the board's where the server would
/// take it. A display board in hand is the placement helper's (Catnip), which stays with the
/// server.
fn predict_board(
    host: &mut dyn ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let click = event.click;
    let player = host.player(click.player)?;
    let held = click.stack.map(|s| s.item().name(&*host));
    if super::items::sneaking(&*host, player) || held.as_deref() == Some("create:display_board") {
        return None;
    }
    let level = host.level(host.dimension())?;
    let board_state = |state: BlockState| {
        let (block, info) = crate::glue::client_state(&*host, state)?;
        if block != Block::DisplayBoard {
            return None;
        }
        let (_, props) = super::contraptions::state_name_props(&*host, state)?;
        let set = |k: &str| props.iter().any(|(n, v)| n == k && v == "true");
        Some(BoardState {
            facing: info.facing?,
            up: set("up"),
            down: set("down"),
            waterlogged: info.waterlogged,
        })
    };
    let facing = board_state(event.state)?.facing;
    let controller = display::controller_pos(click.pos, facing, |p| {
        board_state(level.block_state(&*host, p)?)
    })?;
    host.block_entity(level, controller)?;
    let running = super::kinetics::shown_speeds(&*host, level, controller)[0].abs()
        >= config::told().medium_speed;
    let named = click.stack.is_some_and(|s| {
        filters::plain_name(filters::component(&*host, s, "minecraft:custom_name")).is_some()
    });
    // The client can't read the board's lines, so a click that depends on them is not answered
    // (`None`); the server's answer stands, and repeating that click only clears a line again.
    block_use::board(held.as_deref(), named, running).map(crate::glue::click_result)
}

/// What the screen opens with: the link's sources, settings, target and line.
/// `FlapDisplayBlock.useItemOn` on the controller's line under the click (an eighth into the
/// board): an empty hand takes back a line's own text, glow ink lights it, a named name tag or
/// a clipboard's last viewed entries write it by hand, a dye colours it; the text ones only
/// while the board turns fast enough; a display board goes beside it (`place_board`). Not while
/// sneaking.
pub(super) fn use_board(
    host: &mut dyn ServerHost,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(&*host, click)?;
    if super::items::sneaking(&*host, player) {
        return None;
    }
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let dim = lv.dim;
    let pos = click.pos;
    if let Some(stack) = click.stack
        && stack.item().name(&*lv.host) == "create:display_board"
    {
        return Some(place_board(&mut lv, player, click));
    }
    let controller = controller_of(&lv, pos)?;
    let y = click.hit.point[1] - f64::from(click.hit.face[1]) * 0.125;
    let line = with_world(|w| {
        w.dims[dim]
            .displays
            .boards
            .get(&controller)
            .map(|b| b.line_index_at(controller[1], y))
    })
    .flatten()?;
    let running = with_world(|w| w.speed(dim, controller))
        .flatten()
        .is_some_and(|s| s.abs() >= config::rules().medium_speed);
    let stack = click.stack;
    let item = stack.map(|s| s.item().name(&*lv.host));
    let named = stack.is_some_and(|s| {
        filters::plain_name(filters::component(&*lv.host, s, "minecraft:custom_name")).is_some()
    });
    block_use::board(item.as_deref(), named, running)?;
    let sound = |lv: &mut ServerLevel<'_>, s: &str| lv.play_block_sound(s, pos, 1.0, 1.0);
    let changed = match item.as_deref() {
        None => board_edit(dim, controller, |b| {
            b.apply_text_manually(line, None);
        }),
        Some("minecraft:glow_ink_sac") => {
            sound(&mut lv, "minecraft:item.glow_ink_sac.use");
            board_edit(dim, controller, |b| b.set_glowing(line))
        }
        Some(id) => {
            let stack = stack?;
            let name = if id == "minecraft:name_tag" {
                filters::plain_name(filters::component(
                    &*lv.host,
                    stack,
                    "minecraft:custom_name",
                ))
            } else {
                None
            };
            let clipboard = id == "create:clipboard";
            let dye = create_engine::dye::DyeColor::of_item(id);
            if clipboard {
                // `ClipboardEntry.getLastViewedEntries`: each line of each entry of the page
                // last opened, from the clicked line down.
                let content = clipboard::content(stack);
                let page = usize::try_from(content.previously_opened_page)
                    .unwrap_or(0)
                    .min(content.pages.len().saturating_sub(1));
                let lines: Vec<String> = content
                    .pages
                    .get(page)
                    .map(|p| {
                        p.iter()
                            .flat_map(|e| e.text.split('\n').map(str::to_owned).collect::<Vec<_>>())
                            .collect()
                    })
                    .unwrap_or_default();
                board_edit(dim, controller, |b| {
                    for (i, text) in lines.iter().enumerate() {
                        b.apply_text_manually(line + i, Some(text));
                    }
                })
            } else {
                if let Some(name) = &name {
                    board_edit(dim, controller, |b| {
                        b.apply_text_manually(line, Some(name));
                    });
                }
                if let Some(dye) = dye {
                    sound(&mut lv, "minecraft:item.dye.use");
                    board_edit(dim, controller, |b| b.set_colour(line, dye));
                }
                true
            }
        }
    };
    if changed {
        mark(&lv, controller);
        send_changed(&mut lv);
    }
    Some(InteractionResult::Success)
}

fn board_placement(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    facing: Dir,
    point: [f64; 3],
) -> Option<([i32; 3], BlockState)> {
    let at = board_target(lv, pos, point, facing)?;
    let facts = crate::platform::HostBlockStates::block_states(&*lv.host);
    let props = [("up", "false"), ("down", "false")];
    let state = lv
        .block_state(pos)
        .and_then(states::as_create)
        .and_then(|s| {
            props
                .iter()
                .try_fold(s, |s, (k, v)| s.with(&facts, k, v).ok())
        })?;
    Some((at, state))
}

/// `FlapDisplayBlock.PlacementHelper`: a display board clicked on one goes on its nearest free
/// side across its facing (`orderedByDistanceExceptAxis`), facing the same way; none free, the
/// click is taken and nothing is placed (`PlacementOffset.fail`). Its column's connections
/// follow from the placement, as any board's.
fn place_board(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &crate::platform::BlockClick<'_>,
) -> InteractionResult {
    let pos = click.pos;
    let Some(facing) = board_at(lv, pos).map(|b| b.facing) else {
        return InteractionResult::Pass;
    };
    if player.may_build(&*lv.host) != Some(true) {
        return InteractionResult::Pass;
    }
    let Some((at, state)) = board_placement(lv, pos, facing, click.hit.point) else {
        return InteractionResult::Pass;
    };
    crate::glue::interaction::helpers::place_in_world(lv, player, click, at, state)
}

/// `FlapDisplayBlock.PlacementHelper.getOffset`: the free side nearest the hit `point` of the
/// board at `pos` facing `facing`, across its facing.
fn board_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    point: [f64; 3],
    facing: Dir,
) -> Option<[i32; 3]> {
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    create_engine::place::ordered_by_distance(hit, |d| d.axis() != facing.axis())
        .into_iter()
        .map(|d| super::redstone::offset(pos, d))
        .find(|p| lv.free(*p))
}

/// The display board helper's target for the indicator: a display board item on a board.
pub(crate) fn helper_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    point: [f64; 3],
    item: &str,
) -> Option<crate::glue::interaction::HelperTarget> {
    if item != "create:display_board" {
        return None;
    }
    let facing = board_at(lv, pos)?.facing;
    let name = lv.block_state(pos).and_then(|s| {
        let facts = crate::platform::HostBlockStates::block_states(&*lv.host);
        s.property(&facts, "facing")
            .ok()
            .flatten()
            .map(str::to_owned)
    })?;
    board_target(lv, pos, point, facing).map(|at| (at, vec![("facing", name)]))
}

/// A change to the board controller at `pos`, shown to its clients.
fn board_edit(dim: usize, pos: [i32; 3], f: impl FnOnce(&mut Board)) -> bool {
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let b = d.boards.get_mut(&pos)?;
        f(b);
        d.shown.push(pos);
        Some(())
    })
    .flatten()
    .is_some()
}

fn open_screen(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((facing, _)) = link_at(lv, pos) else {
        return;
    };
    let link = with_world(|w| w.dims[dim].displays.links.get(&pos).cloned())
        .flatten()
        .unwrap_or_default();
    if link.target_offset == [0, 0, 0] {
        super::items::action_bar(&mut *lv.host, player, "create.display_link.invalid");
        return;
    }
    let target_pos = link.target(pos);
    let target = target_at(lv, target_pos);
    let available = available_sources(lv, source_of(lv, pos, facing));
    let source = link
        .source
        .and_then(|s| {
            available
                .iter()
                .position(|a| a.matches(s, link.addon_source.as_deref()))
        })
        .unwrap_or(0);
    let rows = target.map_or(0, |t| stats_of(lv, pos, target_pos, t).rows);
    let sources = available.iter().map(|a| a.offered(target)).collect();
    // `getSourceConfig`, whichever source the link had.
    let mut config = link.config.clone();
    if let (Some(old), Some(now)) = (link.source, available.get(source))
        && !now.matches(old, link.addon_source.as_deref())
        && (old == Source::Addon || now.addon.is_some())
    {
        // An addon's modes have a key of their own.
        config.mode = 0;
    }
    let source_pos = source_of(lv, pos, facing);
    let station = summary::station_name(lv, source_pos);
    if available
        .get(source)
        .is_some_and(|a| a.addon.is_none() && a.source == Source::StationSummary)
    {
        summary::populate(&mut config, station.as_deref());
    }
    let settings = link_screen::Settings {
        pos,
        sources,
        source,
        config,
        saved: Default::default(),
        target: match target {
            None => 0,
            Some(Target::Nixie) => 1,
            Some(Target::Lectern) => 3,
            Some(_) => 2,
        },
        rows,
        line: link.target_line.min(rows.max(1) - 1).max(0),
        source_pos,
        target_pos,
        station: station.unwrap_or_default(),
    };
    net::send_to_player(
        &mut *lv.host,
        player,
        link_screen::CHANNEL,
        &settings.encode(),
    );
}

/// `DisplayLinkConfigurationPacket.applySettings`: a link given another source starts from what
/// that source has inputs for, the same source has it written over what it has; then the line, and the link refreshes
/// (`updateGatheredData`). Only for a player near the link (`BlockEntityConfigurationPacket`).
fn configure_from_client(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(s) = link_screen::Settings::decode(data) else {
        return;
    };
    let Some(dimension) = net::configurable(&*host, player, s.pos, 20.0) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let pos = s.pos;
    let Some((facing, _)) = link_at(&lv, pos) else {
        return;
    };
    let available = available_sources(&lv, source_of(&lv, pos, facing));
    let target = with_world(|w| {
        w.dims[lv.dim]
            .displays
            .links
            .get(&pos)
            .map(|l| l.target(pos))
    })
    .flatten()
    .and_then(|at| target_at(&lv, at));
    let source = s
        .chosen()
        .and_then(|c| c.among(&available))
        .map(|a| (a, a.offered(target)));
    let dim = lv.dim;
    let now = lv.game_time();
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let Some(l) = d.links.get_mut(&pos) else {
            return;
        };
        l.target_line = s.line.max(0);
        let same = l.source.is_some_and(|old| {
            (source.as_ref()).is_some_and(|(a, _)| a.matches(old, l.addon_source.as_deref()))
        });
        if let Some((a, offered)) = source {
            if !same {
                l.source = Some(a.source);
                l.addon_source = a.addon.map(|src| src.id.to_owned());
                l.config = Config::default();
            }
            link_screen::save_values(&offered, &s.config, &mut l.config);
        }
        l.last = None;
        d.schedule(pos, now);
    });
    mark(&lv, pos);
    update(&mut lv, pos);
    send_changed(&mut lv);
}

// ---------------------------------------------------------------------------------------------
// Commands

const LINK_USAGE: &str =
    "usage: create_debug display_link <x y z> <x y z> [source|addon] [Key=value...]";

/// `/create_debug display_link <link> <target> [source] [Key=value...]`: the display link item's
/// selection (`ClickToLinkBlockItem`, within `displayLinkRange` 64) and its screen's settings
/// (`DisplayLinkConfigurationPacket`). A source is Create's or an addon's id, or `addon` for the
/// first an addon offers there; `/create_debug display_state <pos>`: what a link, tube or
/// board holds.
fn display_command(host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
    let c = event.command;
    let literals: Vec<&str> = c.literals.iter().map(String::as_str).collect();
    let bind_link = match literals.as_slice() {
        ["create_debug", "display_link"] => true,
        ["create_debug", "display_state"] => false,
        _ => return Flow::Continue,
    };
    let arg = |name: &str| {
        c.arguments
            .iter()
            .find(|a| a.name == name)
            .map(|a| &a.value)
    };
    let Some(CommandArgumentValue::BlockPos(pos)) = arg("pos").cloned() else {
        return Flow::Continue;
    };
    let rest = match arg("target") {
        Some(CommandArgumentValue::String(s)) => s.clone(),
        _ => String::new(),
    };
    let here = c.position;
    let Some(dimension) = c
        .dimension
        .id(&*host)
        .map(str::to_owned)
        .map(|d| d.to_string())
    else {
        return Flow::Cancel;
    };
    let line = match ServerLevel::new(host, &dimension) {
        None => "no Create world here".to_owned(),
        Some(mut lv) if bind_link => {
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let coord = |n: usize| -> Option<i32> {
                let t = tokens.get(n)?;
                match t.strip_prefix('~') {
                    Some(off) => Some(here[n % 3].floor() as i32 + off.parse::<i32>().unwrap_or(0)),
                    None => t.parse().ok(),
                }
            };
            match (coord(0), coord(1), coord(2)) {
                (Some(x), Some(y), Some(z)) => {
                    bind(&mut lv, pos, [x, y, z], tokens.get(3..).unwrap_or(&[]))
                }
                _ => LINK_USAGE.into(),
            }
        }
        Some(lv) => display_state(&lv, pos),
    };
    let _ = host.commands().feedback(Text::literal(line), false);
    Flow::Cancel
}

fn bind(lv: &mut ServerLevel<'_>, pos: [i32; 3], target: [i32; 3], words: &[&str]) -> String {
    let dim = lv.dim;
    let lang = |k: &str| with_language(&*lv.host, |lang| lang.get(k));
    let Some((facing, _)) = link_at(lv, pos) else {
        return format!("not a display link at {} {} {}", pos[0], pos[1], pos[2]);
    };
    if target_at(lv, target).is_none() {
        return lang("create.display_link.invalid");
    }
    // `closerThan(placedPos, 64)`.
    let d: i64 = (0..3).map(|i| i64::from(target[i] - pos[i]).pow(2)).sum();
    if d >= 64 * 64 {
        return lang("create.display_link.too_far");
    }
    let available = available_sources(lv, source_of(lv, pos, facing));
    let mut source = None;
    let mut config = Config::default();
    let mut line = 0;
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        match w.split_once('=') {
            // A label is the rest of the line.
            Some(("Label", v)) => {
                let rest: Vec<&str> = std::iter::once(v)
                    .chain(words[i + 1..].iter().copied())
                    .collect();
                config.set("Label", &rest.join(" "));
                break;
            }
            Some(("Line", v)) => line = v.parse().unwrap_or(0),
            Some((k, v)) => {
                if !config.set(k, v) {
                    return format!("unknown setting {k}");
                }
            }
            None => {
                let found = available
                    .iter()
                    .copied()
                    .find(|a| match a.addon {
                        Some(src) => src.id == w,
                        None => a.source != Source::Addon && Source::from_id(w) == Some(a.source),
                    })
                    .or_else(|| {
                        (w == "addon")
                            .then(|| available.iter().copied().find(|a| a.addon.is_some()))
                            .flatten()
                    });
                match found {
                    Some(slot) => source = Some(slot),
                    None => return lang("create.display_link.no_source"),
                }
            }
        }
        i += 1;
    }
    // The screen offers the attached block's sources, the first by default.
    let slot = match source {
        Some(slot) => slot,
        None => match available.first() {
            Some(&slot) => slot,
            None => return lang("create.display_link.no_source"),
        },
    };
    if slot.addon.is_none() && slot.source == Source::StationSummary {
        let station = summary::station_name(lv, source_of(lv, pos, facing));
        summary::populate(&mut config, station.as_deref());
    }
    let name = match slot.addon {
        Some(src) => src.label.to_owned(),
        None => with_language(&*lv.host, |lang| lang.get(slot.source.name_key())),
    };
    let now = lv.game_time();
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        let l = d.links.entry(pos).or_insert_with(Link::default);
        l.target_offset = [target[0] - pos[0], target[1] - pos[1], target[2] - pos[2]];
        l.target_line = line;
        let same = l
            .source
            .is_some_and(|s| slot.matches(s, l.addon_source.as_deref()));
        if !same {
            l.source = Some(slot.source);
            l.addon_source = slot.addon.map(|src| src.id.to_owned());
            l.config = config;
        } else {
            // The same source: the settings merge.
            if !config.label.is_empty() {
                l.config.label = config.label;
            }
            l.config.directional = config.directional;
            l.config.mode = config.mode;
            l.config.cycle = config.cycle;
            l.config.format = config.format;
            l.config.interval = config.interval;
            if config.filter.is_some() {
                l.config.filter = config.filter;
            }
            if config.objective.is_some() {
                l.config.objective = config.objective;
            }
            l.config.name_column = config.name_column.or(l.config.name_column);
            l.config.platform_column = config.platform_column.or(l.config.platform_column);
        }
        l.last = None;
        d.schedule(pos, now);
    });
    mark(lv, pos);
    update(lv, pos);
    send_changed(lv);
    with_language(&*lv.host, |lang| {
        format!("{}: {}", lang.get("create.display_link.success"), name)
    })
}

fn display_state(lv: &ServerLevel<'_>, pos: [i32; 3]) -> String {
    let dim = lv.dim;
    let [x, y, z] = pos;
    if let Some((facing, powered)) = link_at(lv, pos) {
        let link = with_world(|w| w.dims[dim].displays.links.get(&pos).cloned()).flatten();
        let Some(l) = link else {
            return format!("display link at {x} {y} {z}: no state");
        };
        let t = l.target(pos);
        let last = l
            .last
            .as_ref()
            .and_then(|(_, _, _, line)| line.text.as_deref().map(display::plain))
            .unwrap_or_default();
        let source = match (l.source, l.addon_source.as_deref()) {
            (Some(Source::Addon), Some(id)) => id.to_owned(),
            (Some(s), _) => s.id().to_owned(),
            _ => "none".to_owned(),
        };
        return format!(
            "display link at {x} {y} {z}: facing {}, powered {powered}, target {} {} {} line {}, \
             source {}, label {:?}, due {:?}, last {:?}",
            super::kinetics::dir_name(facing),
            t[0],
            t[1],
            t[2],
            l.target_line,
            source,
            l.config.label,
            l.due,
            last
        );
    }
    if nixie_at(lv, pos).is_some() {
        let n = with_world(|w| w.dims[dim].displays.nixies.get(&pos).cloned())
            .flatten()
            .unwrap_or_default();
        let (a, b) = n.displayed();
        return format!(
            "nixie tube at {x} {y} {z}: text {:?}, index {}, shows {a:?} {b:?}",
            display::plain(&n.full_text()),
            n.index
        );
    }
    if board_at(lv, pos).is_some() {
        let Some(c) = controller_of(lv, pos) else {
            return format!("display board at {x} {y} {z}: no controller");
        };
        let b = with_world(|w| w.dims[dim].displays.boards.get(&c).cloned()).flatten();
        let Some(mut b) = b else {
            return format!("display board at {x} {y} {z}: no controller");
        };
        let lines: Vec<String> = b
            .lines()
            .iter()
            .map(|l| {
                let texts: Vec<String> = l
                    .sections
                    .iter()
                    .map(|s| display::plain(s.text.as_deref().unwrap_or_default()))
                    .collect();
                format!("{}{:?}", l.key, texts)
            })
            .collect();
        return format!(
            "display board at {x} {y} {z}: controller {} {} {}, {}x{}, {} chars, lines {}",
            c[0],
            c[1],
            c[2],
            b.x_size,
            b.y_size,
            b.max_chars(),
            lines.join(" | ")
        );
    }
    match sign_at(lv, pos) {
        Some((_, front, _)) => format!("sign at {x} {y} {z}: {front:?}"),
        None => format!("no display at {x} {y} {z}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Saving

/// The column's own, see `chunk_data_save`.
const RESERVED: &str = "create_reserved_lines";
const LINK: &str = "DisplayLink";
const NIXIE: &str = "NixieText";
const BOARD: &str = "FlapDisplay";

/// `DisplayLinkBlockEntity.write` (with the lines it holds on its targets),
/// `NixieTubeBlockEntity.write`'s custom text and a controlling `FlapDisplayBlockEntity.write`
/// of column `chunk`.
fn save_entities(dim: usize, chunk: [i32; 2], out: &mut crate::glue::entity_data::Entities) {
    let inside = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (chunk[0], chunk[1]);
    let s = |v: &str| Tag::String(v.into());
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        for (p, l) in d.links.iter().filter(|(p, _)| inside(p)) {
            let config = &l.config;
            let mut c = Compound::from([
                (
                    "TargetOffset".into(),
                    Tag::IntArray(l.target_offset.to_vec()),
                ),
                ("TargetLine".into(), Tag::Int(l.target_line)),
                ("Directional".into(), Tag::Int(config.directional)),
                ("Mode".into(), Tag::Int(config.mode)),
                ("Cycle".into(), Tag::Int(config.cycle)),
                ("Source".into(), s(saved_source(l))),
                ("Label".into(), s(&config.label)),
                ("Format".into(), Tag::Int(config.format)),
                ("Collected".into(), Tag::Int(config.collected)),
                ("Interval".into(), Tag::Int(config.interval)),
            ]);
            if let Some(t) = config.start_time {
                c.insert("StartTime".into(), Tag::Long(t));
            }
            if let Some(f) = &config.filter {
                c.insert("Filter".into(), s(f));
            }
            if let Some(o) = &config.objective {
                c.insert("Objective".into(), s(o));
            }
            if let Some(n) = config.name_column {
                c.insert("NameColumn".into(), Tag::Int(n));
            }
            keep_throughput(&mut c, &config.throughput);
            if let Some(n) = config.platform_column {
                c.insert("PlatformColumn".into(), Tag::Int(n));
            }
            if !l.panels.is_empty() {
                let gauges = l
                    .panels
                    .iter()
                    .flat_map(|(q, slot)| [q[0], q[1], q[2], i32::from(*slot)])
                    .collect();
                c.insert("LinkedGauges".into(), Tag::IntArray(gauges));
            }
            out.entry(*p)
                .or_default()
                .insert(LINK.into(), Tag::Compound(c));
        }
        for (p, n) in d
            .nixies
            .iter()
            .filter(|(p, n)| inside(p) && n.custom.is_some())
        {
            let c = Compound::from([
                ("Index".into(), Tag::Int(n.index)),
                ("Text".into(), s(n.custom.as_deref().unwrap_or(""))),
            ]);
            out.entry(*p)
                .or_default()
                .insert(NIXIE.into(), Tag::Compound(c));
        }
        let boards: Vec<[i32; 3]> = d
            .boards
            .iter()
            .filter(|(p, b)| inside(p) && b.controller)
            .map(|(p, _)| *p)
            .collect();
        for p in boards {
            let Some(b) = d.boards.get_mut(&p) else {
                continue;
            };
            let (mut nums, mut texts) = (Vec::new(), Vec::new());
            board_to_nums(b, &mut nums, &mut texts);
            let c = Compound::from([
                ("nums".into(), Tag::IntArray(nums)),
                ("texts".into(), Tag::List(texts)),
            ]);
            out.entry(p)
                .or_default()
                .insert(BOARD.into(), Tag::Compound(c));
        }
    });
}

/// The `read`s of the fields [`save_entities`] writes.
fn load_entity(dim: usize, pos: [i32; 3], block: create_engine::Block, tag: &Compound) {
    match block {
        create_engine::Block::DisplayLink => {
            let Some(link) = saved_link(tag) else { return };
            let Some(Tag::Compound(c)) = tag.get(&LINK.into()) else {
                return;
            };
            with_world(|w| {
                let d = &mut w.dims[dim].displays;
                d.link_read(pos, link);
                // Saved with the link by an older version: the target's own come first.
                for r in ints_in(c, "Reserved").as_chunks::<4>().0 {
                    let target = [r[0], r[1], r[2]];
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        d.reserved.entry((target, r[3]))
                    {
                        e.insert(pos);
                        persist::mark_pos_unsaved(dim, target);
                    }
                }
            });
        }
        create_engine::Block::DisplayBoard => {
            if let Some(b) = kept_board(tag) {
                with_world(|w| w.dims[dim].displays.boards.insert(pos, b));
            }
        }
        _ => {
            if let Some(saved) = saved_nixie(tag) {
                with_world(|w| {
                    let n = w.dims[dim].displays.nixies.entry(pos).or_default();
                    n.custom = saved.custom;
                    n.index = saved.index;
                });
            }
        }
    }
}

fn int_in(c: &Compound, k: &str) -> i32 {
    match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

fn text_in(c: &Compound, k: &str) -> Option<String> {
    match c.get(&k.into()) {
        Some(Tag::String(v)) => Some(v.to_string_lossy()),
        _ => None,
    }
}

fn ints_in(c: &Compound, k: &str) -> Vec<i32> {
    match c.get(&k.into()) {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    }
}

/// The link a display link saved in `tag`.
fn saved_link(tag: &Compound) -> Option<display::Link> {
    let Some(Tag::Compound(c)) = tag.get(&LINK.into()) else {
        return None;
    };
    let int = |k: &str| int_in(c, k);
    let text = |k: &str| text_in(c, k);
    let offset = ints_in(c, "TargetOffset");
    let (source, addon_source) = match text("Source") {
        Some(s) => read_saved_source(&s),
        None => (None, None),
    };
    Some(link_of(
        [0, 1, 2].map(|i| offset.get(i).copied().unwrap_or(0)),
        int("TargetLine"),
        source,
        addon_source,
        Config {
            label: text("Label").unwrap_or_default(),
            directional: int("Directional"),
            mode: int("Mode"),
            cycle: int("Cycle"),
            start_time: match c.get(&"StartTime".into()) {
                Some(Tag::Long(t)) => Some(*t),
                _ => None,
            },
            format: int("Format"),
            collected: int("Collected"),
            interval: int("Interval"),
            filter: text("Filter"),
            objective: text("Objective"),
            name_column: c.get(&"NameColumn".into()).map(|_| int("NameColumn")),
            platform_column: c
                .get(&"PlatformColumn".into())
                .map(|_| int("PlatformColumn")),
            throughput: throughput_of(c),
        },
        panels_of(&ints_in(c, "LinkedGauges")),
    ))
}

/// The controlling board saved in `tag`, by the port or by Create.
fn saved_board(host: &dyn crate::platform::Host, tag: &Compound) -> Option<display::Board> {
    if tag.contains_key(&BOARD.into()) {
        kept_board(tag)
    } else {
        saved_board::read(host, tag)
    }
}

fn kept_board(tag: &Compound) -> Option<display::Board> {
    let Some(Tag::Compound(c)) = tag.get(&BOARD.into()) else {
        return None;
    };
    let mut nums = ints_in(c, "nums").into_iter();
    let texts = match c.get(&"texts".into()) {
        Some(Tag::List(l)) => &l[..],
        _ => &[],
    };
    let mut texts = texts.iter().map(|t| match t {
        Tag::String(s) => s.to_string_lossy(),
        _ => String::new(),
    });
    board_from_nums(&mut || nums.next(), &mut || texts.next())
}

/// The text a nixie tube saved in `tag`.
fn saved_nixie(tag: &Compound) -> Option<display::Nixie> {
    let Some(Tag::Compound(c)) = tag.get(&NIXIE.into()) else {
        return None;
    };
    Some(display::Nixie {
        custom: text_in(c, "Text"),
        index: int_in(c, "Index"),
        ..display::Nixie::default()
    })
}

/// What a print turned by `turn` keeps of what a display link saved
/// (`DisplayLinkBlockEntity.writeSafe`, `transform`), if it could have been aimed there.
pub(crate) fn printed_link(
    saved: &Compound,
    turn: create_engine::printed::Turn,
) -> Option<Compound> {
    let Some(Tag::IntArray(target)) = saved.get(&"TargetOffset".into()) else {
        return None;
    };
    let target = <[i32; 3]>::try_from(target.as_slice()).ok()?;
    link_item::reaches(target).then_some(())?;
    let mut kept = Compound::from([(
        "TargetOffset".into(),
        Tag::IntArray(turn.offset(target).to_vec()),
    )]);
    for (key, value) in saved {
        let known = match value {
            Tag::Int(_) => &PRINTED_INTS[..],
            Tag::String(_) => &["Source", "Label", "Filter", "Objective"],
            Tag::Long(_) => &["StartTime"],
            _ => &[],
        };
        if known.contains(&&*key.to_string_lossy()) {
            kept.insert(key.clone(), value.clone());
        }
    }
    keep_throughput(&mut kept, &throughput_of(saved));
    Some(kept)
}

const PRINTED_INTS: [&str; 9] = [
    "TargetLine",
    "Directional",
    "Mode",
    "Cycle",
    "Format",
    "Collected",
    "Interval",
    "NameColumn",
    "PlatformColumn",
];

/// `ItemThroughputDisplaySource`'s part of a link's settings (`Throughput`) as saved, carried and
/// printed, put into `link`: its running rate goes on from there. Nothing before any item came.
fn keep_throughput(link: &mut Compound, t: &Throughput) {
    let Some(last) = t.last_received else {
        return;
    };
    let rates = t.rates.iter().map(|r| Tag::Float(r.to_bits())).collect();
    let mut c = Compound::from([
        ("LastReceived".into(), Tag::Long(last)),
        ("LastReceivedAmount".into(), Tag::Int(t.last_amount)),
        ("PrevRates".into(), Tag::List(rates)),
        ("Index".into(), Tag::Int(t.index)),
        ("Inactive".into(), Tag::Byte(i8::from(t.inactive))),
    ]);
    if let Some(rate) = t.rate {
        c.insert("Rate".into(), Tag::Float(rate.to_bits()));
    }
    link.insert(THROUGHPUT.into(), Tag::Compound(c));
}

const THROUGHPUT: &str = "Throughput";

/// What [`keep_throughput`] put into `c`; none when it has none or its numbers are no rate's.
fn throughput_of(c: &Compound) -> Throughput {
    let Some(Tag::Compound(c)) = c.get(&THROUGHPUT.into()) else {
        return Throughput::default();
    };
    let Some(Tag::Long(last)) = c.get(&"LastReceived".into()) else {
        return Throughput::default();
    };
    let int = |k: &str| match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    let float = |t: &Tag| match t {
        Tag::Float(bits) => Some(f32::from_bits(*bits)).filter(|f| f.is_finite()),
        _ => None,
    };
    let rates: Option<Vec<f32>> = match c.get(&"PrevRates".into()) {
        Some(Tag::List(l)) if l.len() == display::POOL_SIZE => l.iter().map(float).collect(),
        _ => None,
    };
    Throughput {
        last_received: Some(*last),
        last_amount: int("LastReceivedAmount"),
        rates: rates.unwrap_or_default(),
        index: int("Index"),
        rate: c.get(&"Rate".into()).and_then(float),
        inactive: matches!(c.get(&"Inactive".into()), Some(Tag::Byte(1))),
    }
}

/// A display link's joined gauges as saved and carried (`LinkedGauges`): each a position and a
/// slot, 0 to 3.
fn panels_of(gauges: &[i32]) -> Vec<([i32; 3], u8)> {
    gauges
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| ([v[0], v[1], v[2]], v[3].clamp(0, 3) as u8))
        .collect()
}

/// The display link every path reads (the save loader, the carry path and the older column): a
/// link not yet due and that has shown nothing.
fn link_of(
    target_offset: [i32; 3],
    target_line: i32,
    source: Option<Source>,
    addon_source: Option<String>,
    config: Config,
    panels: Vec<([i32; 3], u8)>,
) -> Link {
    Link {
        target_offset,
        target_line,
        source,
        addon_source,
        config,
        due: None,
        last: None,
        panels,
    }
}

/// How a source is written in saved link data: a built-in source's id, or the selected addon
/// source's id (`DisplaySource.getId`).
pub(super) fn saved_source(l: &Link) -> &str {
    if l.source == Some(Source::Addon) {
        l.addon_source.as_deref().unwrap_or("")
    } else {
        l.source.map_or("", Source::id)
    }
}

/// Reads a source id from saved link data: a built-in id or legacy alias, or a registered addon
/// source id (the latter is kept beside `Source::Addon`).
pub(super) fn read_saved_source(saved: &str) -> (Option<Source>, Option<String>) {
    if saved.is_empty() {
        return (None, None);
    }
    if crate::api::display::is_source_id(saved) {
        return (Some(Source::Addon), Some(saved.to_owned()));
    }
    if let Some(source) = Source::from_id(saved)
        && source != Source::Addon
    {
        return (Some(source), None);
    }
    (None, None)
}

/// A controlling board as its block entity saves it: size, line count, then per line its dye (-1 none),
/// glow, manual and section count, per section its width's bits, cycle and flags; the texts:
/// each line's key and each section's text.
pub(super) fn board_to_nums(b: &mut Board, nums: &mut Vec<i32>, texts: &mut Vec<Tag>) {
    let s = |v: &str| Tag::String(v.into());
    nums.extend([b.x_size, b.y_size]);
    let colour = b.colour.clone();
    let glowing = b.glowing.clone();
    let manual = b.manual.clone();
    let lines = b.lines();
    nums.push(lines.len() as i32);
    for (i, l) in lines.iter().enumerate() {
        nums.extend([
            colour.get(i).copied().flatten().map_or(-1, i32::from),
            i32::from(glowing.get(i).copied().unwrap_or(false)),
            i32::from(manual.get(i).copied().unwrap_or(false)),
            l.sections.len() as i32,
        ]);
        texts.push(s(&l.key));
        for sec in &l.sections {
            nums.extend([
                sec.size.to_bits() as i32,
                sec.cycle as i32,
                i32::from(sec.single_flap)
                    | i32::from(sec.has_gap) << 1
                    | i32::from(sec.right_aligned) << 2
                    | i32::from(sec.wide) << 3
                    | i32::from(sec.text.is_some()) << 5,
            ]);
            texts.push(s(sec.text.as_deref().unwrap_or("")));
        }
    }
}

/// What [`board_to_nums`] wrote: a controlling board, its lines kept when they fit its size.
pub(super) fn board_from_nums(
    next: &mut dyn FnMut() -> Option<i32>,
    texts: &mut dyn FnMut() -> Option<String>,
) -> Option<Board> {
    let (xs, ys, n) = (next()?, next()?, next()?);
    let mut b = Board::default();
    b.set_status(true, xs.clamp(1, 32), ys.clamp(1, 32));
    let mut lines = Vec::new();
    for i in 0..n.max(0) as usize {
        let (Some(colour), Some(glow), Some(manual), Some(m)) = (next(), next(), next(), next())
        else {
            break;
        };
        if let Some(c) = b.colour.get_mut(i) {
            *c = u8::try_from(colour).ok();
        }
        if let Some(g) = b.glowing.get_mut(i) {
            *g = glow != 0;
        }
        if let Some(g) = b.manual.get_mut(i) {
            *g = manual != 0;
        }
        let key = texts().unwrap_or_default();
        let mut sections = Vec::new();
        for _ in 0..m.max(0) {
            let (Some(size), Some(cycle), Some(f)) = (next(), next(), next()) else {
                break;
            };
            let text = texts().unwrap_or_default();
            let cycle = display::Cycle::ALL
                .get(cycle.clamp(0, display::Cycle::ALL.len() as i32 - 1) as usize)
                .copied()
                .unwrap_or(display::Cycle::Alphabet);
            let mut sec = display::Section::new(
                crate::glue::f32_from_int_bits(size),
                cycle,
                f & 1 != 0,
                f & 2 != 0,
            );
            sec.right_aligned = f & 4 != 0;
            sec.wide = f & 8 != 0;
            sec.text = (f & 32 != 0).then_some(text);
            sections.push(sec);
        }
        lines.push(display::Layout { key, sections });
    }
    if lines.len() == (b.y_size * 2) as usize {
        b.lines = Some(lines);
    }
    Some(b)
}

/// The `create_display` an older version saved with the column, before its blocks are found.
fn displays_from_nbt(dim: usize, data: &Compound) {
    let part = |key: &str| -> Option<(Vec<i32>, Vec<String>)> {
        let Some(Tag::Compound(c)) = data.get(&key.into()) else {
            return None;
        };
        let nums = match c.get(&"nums".into()) {
            Some(Tag::IntArray(v)) => v.clone(),
            _ => return None,
        };
        let texts = match c.get(&"texts".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .map(|t| match t {
                    Tag::String(s) => s.to_string_lossy(),
                    _ => String::new(),
                })
                .collect(),
            _ => Vec::new(),
        };
        Some((nums, texts))
    };
    with_world(|w| {
        let d = &mut w.dims[dim].displays;
        if let Some((nums, texts)) = part("links") {
            for (i, v) in nums.as_chunks::<13>().0.iter().enumerate() {
                let start = (i64::from(v[11]) << 32) | i64::from(v[12] as u32);
                let (source, addon_source) = texts
                    .get(2 * i)
                    .map_or((None, None), |s| read_saved_source(s));
                let link = link_of(
                    [v[3], v[4], v[5]],
                    v[6],
                    source,
                    addon_source,
                    Config {
                        label: texts.get(2 * i + 1).cloned().unwrap_or_default(),
                        directional: v[7],
                        mode: v[8],
                        cycle: v[9],
                        start_time: (v[10] != 0).then_some(start),
                        ..Config::default()
                    },
                    Vec::new(),
                );
                d.links.insert([v[0], v[1], v[2]], link);
            }
        }
        if let Some(Tag::IntArray(v)) = data.get(&"link_extra".into()) {
            for f in v.as_chunks::<6>().0 {
                if let Some(l) = d.links.get_mut(&[f[0], f[1], f[2]]) {
                    l.config.format = f[3];
                    l.config.collected = f[4];
                    l.config.interval = f[5];
                }
            }
        }
        if let Some(Tag::List(list)) = data.get(&"link_more".into()) {
            for c in list {
                let Tag::Compound(c) = c else { continue };
                let Some(Tag::IntArray(p)) = c.get(&"Pos".into()) else {
                    continue;
                };
                let Some(l) = p
                    .get(..3)
                    .and_then(|p| d.links.get_mut(&[p[0], p[1], p[2]]))
                else {
                    continue;
                };
                if let Some(Tag::String(f)) = c.get(&"Filter".into()) {
                    l.config.filter = Some(f.to_string_lossy());
                }
                if let Some(Tag::String(o)) = c.get(&"Objective".into()) {
                    l.config.objective = Some(o.to_string_lossy());
                }
                if let Some(Tag::Int(n)) = c.get(&"NameColumn".into()) {
                    l.config.name_column = Some(*n);
                }
                if let Some(Tag::Int(n)) = c.get(&"PlatformColumn".into()) {
                    l.config.platform_column = Some(*n);
                }
                if let Some(Tag::IntArray(g)) = c.get(&"LinkedGauges".into()) {
                    l.panels = panels_of(g);
                }
            }
        }
        if let Some((nums, texts)) = part("nixies") {
            for (i, v) in nums.as_chunks::<4>().0.iter().enumerate() {
                let n = d.nixies.entry([v[0], v[1], v[2]]).or_default();
                n.custom = texts.get(i).cloned();
                n.index = v[3];
            }
        }
        if let Some((nums, texts)) = part("boards") {
            let mut nums = nums.into_iter();
            let mut texts = texts.into_iter();
            let mut next = || nums.next();
            while let (Some(x), Some(y), Some(z)) = (next(), next(), next()) {
                let Some(b) = board_from_nums(&mut next, &mut || texts.next()) else {
                    break;
                };
                d.boards.insert([x, y, z], b);
            }
        }
        if let Some(Tag::IntArray(v)) = data.get(&"reserved".into()) {
            for r in v.as_chunks::<7>().0 {
                d.reserved
                    .insert(([r[0], r[1], r[2]], r[3]), [r[4], r[5], r[6]]);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        Dir, ItemStack, Tag, board_placement, count_stacks, display, marked_text, message_text,
        page_snbt, panels_of,
    };
    use crate::platform::{Identifier, prelude::ItemsHost, testing::FakeHost};

    /// A reserved line is saved with its target, so it holds whichever of the chunks of the target
    /// and the link loads first, and while the link's isn't loaded.
    #[test]
    fn a_reserved_line_is_saved_with_its_target() {
        use super::*;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        const LINK_UP: &str = "create:display_link[facing=up,powered=false]";
        isolated_assembly(
            "glue::display::tests::a_reserved_line_is_saved_with_its_target",
            || {
                let states = [(LINK_UP, 0), ("mymod:board", 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |r| {
                    r.block_key("create:display_link");
                    r.block_key("mymod:board");
                });
                // The links in the chunk next to the targets'.
                let (board, gone, by, other) = ([3, 64, 0], [5, 64, 0], [20, 64, 0], [1, 64, 0]);
                s.place(board, "mymod:board");
                s.place(by, LINK_UP);
                with_test_world(world, || {
                    let reserved = |s: &mut TestServer, target, line| {
                        is_reserved(&s.level(), target, line, other)
                    };
                    let column = |s: &mut TestServer| {
                        let mut data = Compound::new();
                        Display.chunk_data_save(&s.level(), [0, 0], &mut data);
                        data
                    };
                    let forget = || with_world(|w| w.dims[0].displays.reserved.clear());

                    reserve_line(0, board, 0, by);
                    assert!(!persist::marked(0, board), "line 0 is never kept");
                    reserve_line(0, board, 2, by);
                    reserve_line(0, gone, 1, by);
                    assert!(persist::marked(0, board));
                    let saved = column(&mut s);

                    // The test's level answers for a chunk that isn't loaded, the game's doesn't.
                    s.place(by, "minecraft:air");
                    s.unloaded.insert([1, 0]);
                    with_world(|w| w.dims[0].displays.column_unloaded(0, 0));
                    assert!(!reserved(&mut s, board, 2));
                    Display.chunk_load(&mut s.level(), [0, 0], &saved);
                    assert!(reserved(&mut s, board, 2), "the link's chunk isn't loaded");
                    assert!(!reserved(&mut s, board, 1));
                    assert!(!reserved(&mut s, gone, 1), "no block stands there");
                    s.unloaded.clear();
                    s.place(by, LINK_UP);
                    assert!(reserved(&mut s, board, 2));

                    // An older version kept them with the link; the target's own come first.
                    forget();
                    let mut old = Compound::new();
                    old.insert(
                        "Reserved".into(),
                        Tag::IntArray(vec![board[0], board[1], board[2], 1, 3, 64, 0, 3]),
                    );
                    let old = Compound::from([("DisplayLink".into(), Tag::Compound(old))]);
                    with_world(|w| w.dims[0].displays.reserve(board, 3, other));
                    load_entity(0, by, Block::DisplayLink, &old);
                    let waits = with_world(|w| w.dims[0].displays.fresh.contains(&by));
                    assert_eq!(waits, Some(true), "read with it, and looked at from now on");
                    assert!(reserved(&mut s, board, 1));
                    let at = |line| {
                        with_world(|w| w.dims[0].displays.reserved.get(&(board, line)).copied())
                    };
                    assert_eq!(at(3), Some(Some(other)));
                    let saved = column(&mut s);
                    forget();
                    Display.chunk_load(&mut s.level(), [0, 0], &saved);
                    assert_eq!((at(1), at(3)), (Some(Some(by)), Some(Some(other))));

                    let [stood, other_block, air] =
                        ["mymod:board", LINK_UP, "minecraft:air"].map(|b| s.state(b));
                    target_changed(0, board, stood, stood);
                    target_changed(0, by, stood, air);
                    assert_eq!((at(1), at(3)), (Some(Some(by)), Some(Some(other))));
                    for new in [other_block, air] {
                        persist::clear();
                        target_changed(0, board, stood, new);
                        assert_eq!((at(1), at(3)), (Some(None), Some(None)), "another block");
                        assert!(persist::marked(0, board));
                        with_world(|w| w.dims[0].displays.reserve(board, 1, by));
                    }

                    s.place(by, "minecraft:air");
                    persist::clear();
                    assert!(!reserved(&mut s, board, 1), "the link is gone");
                    assert!(persist::marked(0, board), "and its line with it");
                });
            },
        );
    }

    /// The game tells the mod of another block at a target: its lines are free again.
    #[test]
    fn a_replaced_target_gives_its_lines_back() {
        use super::*;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::{BlockPos, LevelDimension, dispatch_block_changed};
        const SIGN: &str = "minecraft:stone";
        isolated_assembly(
            "glue::display::tests::a_replaced_target_gives_its_lines_back",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let (target, by) = ([3, 64, 0], [20, 64, 0]);
                    reserve_line(0, target, 1, by);
                    let [stood, air] = [SIGN, "minecraft:air"].map(|b| s.state(b));
                    s.place(target, "minecraft:air");
                    let told = |now| {
                        let at = BlockPos::new(target[0], target[1], target[2]);
                        let flags = crate::glue::server::update_all();
                        let level = LevelDimension::Overworld;
                        dispatch_block_changed(&s.level_view(), level, at, stood, now, flags);
                        with_world(|w| w.dims[0].displays.reserved.contains_key(&(target, 1)))
                    };
                    assert_eq!(told(stood), Some(true));
                    assert_eq!(told(air), Some(false));
                });
            },
        );
    }

    #[test]
    fn a_page_keeps_its_names_for_the_reader() {
        let head = display::name("block.head", "Head");
        let whose = display::name_with("head.named", &["Notch", &head], "Notch's \"Head\"");
        let page = format!("1 {}", display::coloured(&whose, display::GREEN));
        let snbt = page_snbt(&page);
        assert_eq!(
            snbt,
            "{text:\"\",extra:[{text:\"1 \"},{translate:\"head.named\",\
             with:[{text:\"Notch\"},{translate:\"block.head\",fallback:\"Head\"}],\
             fallback:\"Notch's \\\"Head\\\"\",color:\"#55FF55\"}]}"
        );
        // Read back it is the same page, so that a book is not written again for nothing.
        let text = |t: &str| Tag::String(t.into());
        let entry = |c: Vec<(&str, Tag)>| {
            Tag::Compound(c.into_iter().map(|(k, v)| (k.into(), v)).collect())
        };
        let inner = entry(vec![
            ("translate", text("block.head")),
            ("fallback", text("Head")),
        ]);
        let named = entry(vec![
            ("translate", text("head.named")),
            ("with", Tag::List(vec![text("Notch"), inner])),
            ("fallback", text("Notch's \"Head\"")),
            ("color", text("#55FF55")),
        ]);
        let saved = entry(vec![
            ("text", text("")),
            ("extra", Tag::List(vec![text("1 "), named])),
        ]);
        assert_eq!(marked_text(&saved), page);
        assert_eq!(message_text(&saved), "1 Notch's \"Head\"");
        assert_eq!(page_snbt(""), "{text:\"\"}");
    }

    /// What `FlapDisplayBlockEntity.write` gives for a board two wide with a dyed, glowing line set
    /// by hand and one a display link laid out.
    #[test]
    fn a_board_saved_by_create_keeps_its_text() {
        use super::Display;
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::{Compound, Tag};
        use create_engine::display::Cycle;
        isolated_assembly(
            "glue::display::tests::a_board_saved_by_create_keeps_its_text",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], |_| {});
                with_test_world(world, || {
                    let string = |v: &str| Tag::String(v.into());
                    let line = |key: &str, sections: Vec<Tag>| {
                        Tag::Compound(Compound::from([
                            ("Key".into(), string(key)),
                            ("Sections".into(), Tag::List(sections)),
                        ]))
                    };
                    let section = |width: f32, cycle: &str, text: &str, marks: &[&str]| {
                        let mut c = Compound::from([
                            ("Width".into(), Tag::Float(width.to_bits())),
                            ("Cycle".into(), string(cycle)),
                            ("Text".into(), string(text)),
                        ]);
                        for m in marks {
                            c.insert((*m).into(), Tag::Byte(1));
                        }
                        Tag::Compound(c)
                    };
                    let plain = section(56.0, "alphabet", r#""Hello""#, &[]);
                    let number =
                        section(21.0, "number", r#"{"text":"12"}"#, &["RightAligned", "Gap"]);
                    let saved = Compound::from([
                        ("Controller".into(), Tag::Byte(1)),
                        ("XSize".into(), Tag::Int(2)),
                        ("YSize".into(), Tag::Int(1)),
                        ("CustomLine0".into(), Tag::Byte(1)),
                        ("GlowingLine0".into(), Tag::Byte(1)),
                        ("Dye0".into(), string("LIGHT_BLUE")),
                        ("Display0".into(), line("Default", vec![plain])),
                        ("Display1".into(), line("Number", vec![number])),
                    ]);
                    let at = [0, 64, 0];
                    let block = create_engine::Block::DisplayBoard;
                    let keys = Display.saved_keys(block);
                    assert!(
                        saved
                            .keys()
                            .all(|k| keys.contains(&k.to_string_lossy().as_ref()))
                    );
                    Display.load_entity(&mut s.level(), at, block, &saved);
                    let board =
                        || with_world(|w| w.dims[0].displays.boards.get(&at).cloned()).flatten();
                    let b = board().unwrap();
                    assert_eq!((b.controller, b.x_size, b.y_size), (true, 2, 1));
                    assert_eq!(b.colour, [Some(3), None]);
                    assert_eq!(
                        (b.glowing.clone(), b.manual.clone()),
                        (vec![true, false], vec![true, false])
                    );
                    let lines = b.lines.as_ref().unwrap();
                    assert_eq!(lines[0].sections[0].text.as_deref(), Some("Hello"));
                    let n = &lines[1].sections[0];
                    assert_eq!(
                        (n.text.as_deref(), n.cycle, n.size),
                        (Some("12"), Cycle::Number, 21.0)
                    );
                    assert!(n.right_aligned && n.has_gap && !n.single_flap && !n.wide);
                    // The port's own data goes first, and a part of a board brings none.
                    let mut out = crate::glue::entity_data::Entities::new();
                    super::save_entities(0, [0, 0], &mut out);
                    Display.load_entity(&mut s.level(), at, block, &out[&at]);
                    assert_eq!(board().unwrap(), b);
                    let part = Compound::from([("Controller".into(), Tag::Byte(0))]);
                    Display.load_entity(&mut s.level(), [1, 64, 0], block, &part);
                    assert!(
                        with_world(|w| !w.dims[0].displays.boards.contains_key(&[1, 64, 0]))
                            .unwrap()
                    );
                });
            },
        );
    }

    #[test]
    fn beside_an_addon_board_the_item_places_creates_with_the_same_facing() {
        use crate::glue::states;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::display::tests::beside_an_addon_board_the_item_places_creates_with_the_same_facing",
            || {
                let extra = [
                    (
                        "create:display_board[down=false,facing=north,up=false,waterlogged=false]",
                        0,
                    ),
                    (
                        "create:display_board[down=false,facing=east,up=false,waterlogged=false]",
                        1,
                    ),
                    (
                        "create:display_board[down=true,facing=east,up=false,waterlogged=false]",
                        2,
                    ),
                    (
                        "create:display_board[down=true,facing=east,up=true,waterlogged=false]",
                        3,
                    ),
                    (
                        "addon:display_board[down=false,facing=north,up=false,waterlogged=false,finish=bare]",
                        0,
                    ),
                    (
                        "addon:display_board[down=false,facing=east,up=false,waterlogged=false,finish=bare]",
                        1,
                    ),
                    (
                        "addon:display_board[down=true,facing=east,up=false,waterlogged=false,finish=bare]",
                        2,
                    ),
                    (
                        "addon:display_board[down=true,facing=east,up=true,waterlogged=false,finish=bare]",
                        3,
                    ),
                ];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(
                        registrar,
                        "addon:display_board",
                        create_engine::Block::DisplayBoard,
                    )
                    .unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    for (clicked, placed, facing, hit, at) in [
                        (
                            extra[7].0,
                            extra[1].0,
                            Dir::East,
                            [0.5, 64.5, 1.0],
                            [0, 64, 1],
                        ),
                        (
                            extra[4].0,
                            extra[0].0,
                            Dir::North,
                            [1.0, 64.5, 0.5],
                            [1, 64, 0],
                        ),
                        (
                            extra[3].0,
                            extra[1].0,
                            Dir::East,
                            [0.5, 64.5, 1.0],
                            [0, 64, 1],
                        ),
                        (
                            extra[0].0,
                            extra[0].0,
                            Dir::North,
                            [1.0, 64.5, 0.5],
                            [1, 64, 0],
                        ),
                    ] {
                        server.place(pos, clicked);
                        assert_eq!(
                            board_placement(&server.level(), pos, facing, hit),
                            Some((at, server.state(placed)))
                        );
                    }
                });
            },
        );
    }

    /// A carried link's gauges and a saved one's (and the older column's) share one slot bound.
    #[test]
    fn linked_gauge_slots_are_bounded_and_a_partial_record_is_dropped() {
        let panels = panels_of(&[1, 2, 3, i32::MIN, 4, 5, 6, i32::MAX, 7, 8, 9, 2, 1, 1]);
        assert_eq!(panels, vec![([1, 2, 3], 0), ([4, 5, 6], 3), ([7, 8, 9], 2)]);
    }

    #[test]
    fn an_item_list_counts_components_not_just_the_item_key() {
        let mut host = FakeHost::new();
        let id = Identifier::parse("minecraft:diamond").unwrap();
        host.registries.resolve_items([id.clone()]).unwrap();
        let plain = ItemStack::of(host.item_key(&id).unwrap());
        let mut named = plain.clone();
        named
            .apply_components(&crate::platform::Compound::from([(
                "minecraft:custom_name".into(),
                crate::platform::Tag::String("Sample".into()),
            )]))
            .unwrap();
        let mut two = plain.clone();
        two.set_count(2).unwrap();
        let entries = count_stacks(vec![
            (plain.clone(), 1),
            (named.clone(), 1),
            (two.clone(), two.count()),
        ]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], (plain, 3));
        assert_eq!(entries[1], (named, 1));
    }

    /// `saved` with `len` previous rates of `rate`.
    fn broken(
        saved: &crate::platform::Compound,
        rate: f32,
        len: usize,
    ) -> crate::platform::Compound {
        use super::*;
        let mut saved = saved.clone();
        let Some(Tag::Compound(t)) = saved.get_mut(&THROUGHPUT.into()) else {
            panic!("{saved:?}");
        };
        t.insert(
            "PrevRates".into(),
            Tag::List(vec![Tag::Float(rate.to_bits()); len]),
        );
        saved
    }

    fn rates_less(config: &create_engine::display::Config) -> create_engine::display::Throughput {
        create_engine::display::Throughput {
            rates: Vec::new(),
            ..config.throughput.clone()
        }
    }

    /// `reserve` and `isReserved` from an addon's `accept_text`: the second link stops at the
    /// line the first keeps, until the first is gone.
    #[test]
    fn an_addon_target_reserves_lines_for_a_link() {
        use super::*;
        use crate::api::display::{
            DisplaySource, DisplayStats, DisplayTarget, TargetText, register_source,
            register_target,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use std::sync::Mutex;

        static WRITTEN: Mutex<Vec<([i32; 3], i32)>> = Mutex::new(Vec::new());
        const LINK: &str = "create:display_link[facing=east,powered=false]";

        /// `DisplayBoardTarget.acceptFlapText`'s loop.
        fn accept(q: &mut TargetText<'_>) {
            for i in 0..q.text.len() as i32 {
                let line = q.line + i;
                if i == 0 {
                    q.reserve(q.pos, line);
                } else if q.is_reserved(q.pos, line) {
                    break;
                }
                WRITTEN.lock().unwrap().push((q.link, line));
            }
        }

        isolated_assembly(
            "glue::display::tests::an_addon_target_reserves_lines_for_a_link",
            || {
                let target = DisplayTarget::new(|_| DisplayStats::new(4, 24), accept);
                register_target("mymod:reserving_board", target).unwrap();
                let source = DisplaySource::new("mymod:three", "Three", |_| {
                    vec!["a".into(), "b".into(), "c".into()]
                });
                register_source("mymod:three_lines", source).unwrap();
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[
                        ("mymod:three_lines", 0),
                        ("mymod:reserving_board", 0),
                        (LINK, 0),
                    ],
                    |r| {
                        r.block_key("create:display_link");
                        r.block_key("mymod:three_lines");
                        r.block_key("mymod:reserving_board");
                    },
                );
                let board = [3, 64, 0];
                // The second in the next chunk.
                let (first, second) = ([1, 64, 0], [17, 64, 2]);
                s.place(board, "mymod:reserving_board");
                for link in [first, second] {
                    s.place([link[0] - 1, 64, link[2]], "mymod:three_lines");
                    s.place(link, LINK);
                }
                with_test_world(world, || {
                    let level = s.level().level;
                    crate::glue::world::note_level(level, 0);
                    for (link, line) in [(first, 0), (second, 1)] {
                        with_world(|w| {
                            let to = create_engine::display::Link {
                                target_offset: [board[0] - link[0], 0, -link[2]],
                                target_line: line,
                                source: Some(Source::Addon),
                                addon_source: Some("mymod:three".into()),
                                ..Default::default()
                            };
                            w.dims[0].displays.links.insert(link, to);
                        });
                    }
                    let wrote = |s: &mut TestServer, link| {
                        WRITTEN.lock().unwrap().clear();
                        update(&mut s.level(), link);
                        std::mem::take(&mut *WRITTEN.lock().unwrap())
                    };
                    let all = |link, from: i32| -> Vec<_> {
                        (from..from + 3).map(|line| (link, line)).collect()
                    };
                    assert_eq!(wrote(&mut s, first), all(first, 0));
                    assert_eq!(
                        wrote(&mut s, second),
                        all(second, 1),
                        "line 0 is never kept"
                    );
                    assert_eq!(wrote(&mut s, first), [(first, 0)], "line 1 is the second's");
                    assert_eq!(wrote(&mut s, second), all(second, 1), "not from itself");
                    s.unloaded.insert([1, 0]);
                    assert_eq!(wrote(&mut s, first), [(first, 0)], "it still stands there");
                    s.unloaded.clear();
                    s.place(second, "minecraft:air");
                    persist::clear();
                    assert_eq!(wrote(&mut s, first), all(first, 0));
                    assert!(persist::marked(0, board), "saved as freed");
                    // Moved down a line and back up, over the line it kept itself.
                    let aim = |line| {
                        with_world(|w| {
                            let links = &mut w.dims[0].displays.links;
                            links.get_mut(&first).unwrap().target_line = line;
                        });
                    };
                    aim(1);
                    assert_eq!(wrote(&mut s, first), all(first, 1));
                    aim(0);
                    assert_eq!(wrote(&mut s, first), all(first, 0), "its own");
                });
            },
        );
    }

    /// `getMultiblockBounds`: a link item outlines the whole nixie row or display board its target
    /// is in, any other block by its own shape.
    #[test]
    fn a_link_item_outlines_the_whole_row_or_board() {
        use super::client::{server_message, target_bounds};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use create_engine::display::{CHANNEL, Shown, encode};

        const TUBE: &str = "create:nixie_tube[double_face=floor,facing=north,waterlogged=false]";
        const TURNED: &str = "create:nixie_tube[double_face=floor,facing=east,waterlogged=false]";
        const UPPER: &str =
            "create:display_board[down=true,facing=north,up=false,waterlogged=false]";
        const LOWER: &str =
            "create:display_board[down=false,facing=north,up=true,waterlogged=false]";
        isolated_assembly(
            "glue::display::tests::a_link_item_outlines_the_whole_row_or_board",
            || {
                let (mut s, _world) = TestServer::with_extra_states(
                    &[],
                    &[
                        (TUBE, 0),
                        (TURNED, 1),
                        (UPPER, 0),
                        (LOWER, 1),
                        ("mymod:other", 0),
                    ],
                    |r| {
                        r.block_key("create:nixie_tube");
                        r.block_key("create:display_board");
                        r.block_key("mymod:other");
                    },
                );
                let shape = |s: &TestServer, pos| crate::glue::outline::block_bounds(s, pos);
                for z in 0..3 {
                    s.place([0, 64, z], TUBE);
                }
                s.place([0, 64, 3], TURNED);
                s.place([5, 64, 0], "mymod:other");
                // Of another facing, or no target of Create's.
                for pos in [[0, 64, 3], [5, 64, 0]] {
                    let own = shape(&s, pos);
                    assert!(own.is_some());
                    assert_eq!(target_bounds(&s, pos), own.map(|b| (b, true)));
                }
                let (from, to) = (
                    shape(&s, [0, 64, 0]).unwrap(),
                    shape(&s, [0, 64, 2]).unwrap(),
                );
                for z in 0..3 {
                    let whole = target_bounds(&s, [0, 64, z]);
                    assert_eq!(whole, Some(((from.0, to.1), true)), "{z}");
                }

                for x in 0..3 {
                    s.place([x, 71, 8], UPPER);
                    s.place([x, 70, 8], LOWER);
                }
                let at = [1, 70, 8];
                let own = shape(&s, at).map(|b| (b, false));
                assert_eq!(target_bounds(&s, at), own, "not told of yet");
                let told = [Shown::Board {
                    pos: [2, 71, 8],
                    x_size: 3,
                    y_size: 2,
                    lines: Vec::new(),
                    colour: Vec::new(),
                    glowing: Vec::new(),
                }];
                assert!(server_message(&mut s, CHANNEL, &encode(&told)));
                let (low, high) = (
                    shape(&s, [0, 70, 8]).unwrap(),
                    shape(&s, [2, 71, 8]).unwrap(),
                );
                for pos in [[0, 71, 8], [1, 71, 8], [2, 71, 8], at, [2, 70, 8]] {
                    let whole = Some(((low.0, high.1), true));
                    assert_eq!(target_bounds(&s, pos), whole, "{pos:?}");
                }
            },
        );
    }

    /// `getMultiblockBounds` and `getLineOptionText` of an addon's target, and Create's own where
    /// it gives none or panicked.
    #[test]
    fn an_addon_target_gives_its_outline_and_line_names() {
        use super::client::target_bounds;
        use super::link_screen::addon_line_name;
        use crate::api::display::{
            DisplayStats, DisplayTarget, TargetBounds, TargetText, register_target,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::Text;

        fn bounds(
            _: &dyn crate::platform::ClientHost,
            [x, y, z]: [i32; 3],
        ) -> Option<TargetBounds> {
            let [x, y, z] = [x, y, z].map(f64::from);
            match x as i32 {
                0 => Some(TargetBounds::new(
                    [x + 1.0, y, z + 1.0],
                    [x - 2.0, y + 2.0, z],
                )),
                1 => Some(TargetBounds::new([x, f64::NAN, z], [x, y, z])),
                2 => None,
                4 => Some(TargetBounds::new([x, y, z], [x, f64::NAN, z])),
                6 => Some(TargetBounds::new([x, y, z], [x, y, f64::INFINITY])),
                _ => panic!("no bounds"),
            }
        }

        isolated_assembly(
            "glue::display::tests::an_addon_target_gives_its_outline_and_line_names",
            || {
                const BOARD: &str = "mymod:wide_board";
                let plain =
                    DisplayTarget::new(|_| DisplayStats::new(4, 24), |_: &mut TargetText<'_>| ());
                let named = plain
                    .with_bounds(bounds)
                    .with_line_name(|line| Text::literal(format!("Platform {}", line + 1)));
                register_target(BOARD, named).unwrap();
                let (mut s, _world) =
                    TestServer::with_extra_states(&[], &[(BOARD, 0), ("mymod:other", 0)], |r| {
                        r.block_key(BOARD);
                        r.block_key("mymod:other");
                    });
                for x in [0, 1, 2, 3, 4, 6] {
                    s.place([x, 64, 0], BOARD);
                }
                s.place([5, 64, 0], "mymod:other");
                let shape = |s: &TestServer, x| {
                    let shape = crate::glue::outline::block_bounds(s, [x, 64, 0]);
                    assert!(shape.is_some());
                    shape
                };
                let own = |s: &TestServer, x, known| shape(s, x).map(|b| (b, known));
                let whole = Some((([-2.0, 64.0, 0.0], [1.0, 66.0, 1.0]), true));
                assert_eq!(target_bounds(&s, [0, 64, 0]), whole);
                // None yet is asked again, a block without bounds of its own isn't.
                for (x, known) in [(1, false), (2, false), (4, false), (6, false), (5, true)] {
                    let own = shape(&s, x).map(|b| (b, known));
                    assert_eq!(target_bounds(&s, [x, 64, 0]), own, "{x}");
                }
                let name = |s: &TestServer, x, line| addon_line_name(s, [x, 64, 0], line);
                assert_eq!(name(&s, 0, 2).as_deref(), Some("Platform 3"));
                assert_eq!(name(&s, 5, 2), None, "not a target");

                // A panic drops the target: the block's own shape and Create's line names.
                assert_eq!(target_bounds(&s, [3, 64, 0]), own(&s, 3, false));
                assert_eq!(target_bounds(&s, [0, 64, 0]), own(&s, 0, true));
                assert_eq!(name(&s, 0, 2), None);
                register_target(BOARD, named).unwrap();
                assert_eq!(target_bounds(&s, [0, 64, 0]), whole);
                assert_eq!(name(&s, 0, 0).as_deref(), Some("Platform 1"));
                register_target(BOARD, plain).unwrap();
                assert_eq!(target_bounds(&s, [0, 64, 0]), own(&s, 0, true));
                assert_eq!(name(&s, 0, 0), None);
            },
        );
    }

    #[test]
    fn addon_display_source_and_target_exchange_lines() {
        use super::*;
        use crate::api::display::{
            DisplaySource, DisplayStats, DisplayTarget, SourceQuery, TargetQuery, TargetText,
            notify_source_changed, register_source, register_target,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use std::sync::Mutex;

        isolated_assembly(
            "glue::display::tests::addon_display_source_and_target_exchange_lines",
            || {
                #[derive(Clone, Debug, PartialEq, Eq)]
                struct Received {
                    line: i32,
                    pos: [i32; 3],
                    link: [i32; 3],
                    text: Vec<String>,
                }

                static RECEIVED: Mutex<Vec<Received>> = Mutex::new(Vec::new());
                static SEEN_STATS: Mutex<Vec<(i32, i32)>> = Mutex::new(Vec::new());
                static TARGET_QUERIES: Mutex<Vec<([i32; 3], [i32; 3])>> = Mutex::new(Vec::new());

                fn board_stats(q: &TargetQuery<'_>) -> DisplayStats {
                    TARGET_QUERIES.lock().unwrap().push((q.pos, q.link));
                    DisplayStats::new(4, 24)
                }

                fn accept(q: &mut TargetText<'_>) {
                    RECEIVED.lock().unwrap().push(Received {
                        line: q.line,
                        pos: q.pos,
                        link: q.link,
                        text: q.text.to_vec(),
                    });
                }

                fn read_meter(q: &SourceQuery<'_>) -> Vec<String> {
                    SEEN_STATS
                        .lock()
                        .unwrap()
                        .push((q.stats.rows, q.stats.columns));
                    vec!["420 FE/t".into(), "Online".into()]
                }

                fn read_status(q: &SourceQuery<'_>) -> Vec<String> {
                    SEEN_STATS
                        .lock()
                        .unwrap()
                        .push((q.stats.rows, q.stats.columns));
                    vec!["Running".into()]
                }

                RECEIVED.lock().unwrap().clear();
                SEEN_STATS.lock().unwrap().clear();
                TARGET_QUERIES.lock().unwrap().clear();
                register_target(
                    "mymod:station_board",
                    DisplayTarget::new(board_stats, accept),
                )
                .unwrap();
                register_source(
                    "mymod:energy_meter",
                    DisplaySource::new("mymod:energy_out", "Energy", read_meter),
                )
                .unwrap();
                register_source(
                    "mymod:energy_meter",
                    DisplaySource::new("mymod:status", "Status", read_status),
                )
                .unwrap();
                // An addon id that looks like a legacy built-in suffix is still an addon id.
                register_source(
                    "mymod:alias_meter",
                    DisplaySource::new("mymod:test_seat_source_entity_name", "Alias", read_status),
                )
                .unwrap();

                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[
                        ("mymod:energy_meter", 0),
                        ("mymod:station_board", 0),
                        ("create:display_link[facing=east,powered=false]", 0),
                    ],
                    |r| {
                        r.block_key("create:display_link");
                        r.block_key("mymod:energy_meter");
                        r.block_key("mymod:station_board");
                    },
                );
                let src_pos = [0, 64, 0];
                let link_pos = [1, 64, 0];
                let dst_pos = [3, 64, 0];
                s.place(src_pos, "mymod:energy_meter");
                s.place(link_pos, "create:display_link[facing=east,powered=false]");
                s.place(dst_pos, "mymod:station_board");
                with_test_world(world, || {
                    assert_eq!(link_at(&s.level(), link_pos), Some((Dir::East, false)));
                    let available = available_sources(&s.level(), src_pos);
                    assert_eq!(
                        available
                            .iter()
                            .map(|a| a.addon.map(|src| (src.id, src.label)))
                            .collect::<Vec<_>>(),
                        [
                            Some(("mymod:energy_out", "Energy")),
                            Some(("mymod:status", "Status"))
                        ]
                    );
                    assert_eq!(target_at(&s.level(), dst_pos), Some(Target::Addon));
                    assert_eq!(
                        stats_of(&s.level(), link_pos, dst_pos, Target::Addon),
                        Stats {
                            rows: 4,
                            columns: 24,
                        }
                    );
                    with_world(|w| {
                        let link = create_engine::display::Link {
                            target_offset: [2, 0, 0],
                            target_line: 1,
                            source: Some(Source::Addon),
                            addon_source: Some("mymod:energy_out".into()),
                            config: Config {
                                label: "Ignored".into(),
                                ..Config::default()
                            },
                            ..Default::default()
                        };
                        w.dims[0].displays.links.insert(link_pos, link);
                    });
                    update(&mut s.level(), link_pos);
                    assert_eq!(
                        RECEIVED.lock().unwrap().clone(),
                        vec![Received {
                            line: 1,
                            pos: dst_pos,
                            link: link_pos,
                            text: vec!["420 FE/t".into(), "Online".into()],
                        }]
                    );
                    assert_eq!(*SEEN_STATS.lock().unwrap(), vec![(4, 24)]);
                    assert!(!TARGET_QUERIES.lock().unwrap().is_empty());
                    assert!(
                        TARGET_QUERIES
                            .lock()
                            .unwrap()
                            .iter()
                            .all(|&(pos, link)| pos == dst_pos && link == link_pos)
                    );

                    // Notifying the source, also inside one of Create's own writes, refreshes the
                    // link in the next tick, and once.
                    RECEIVED.lock().unwrap().clear();
                    SEEN_STATS.lock().unwrap().clear();
                    let level = s.level().level;
                    with_world(|_| notify_source_changed(&mut s, level, src_pos));
                    assert!(RECEIVED.lock().unwrap().is_empty());
                    tick_displays(&mut s.level());
                    tick_displays(&mut s.level());
                    assert_eq!(
                        RECEIVED.lock().unwrap().clone(),
                        vec![Received {
                            line: 1,
                            pos: dst_pos,
                            link: link_pos,
                            text: vec!["420 FE/t".into(), "Online".into()],
                        }]
                    );
                    assert_eq!(*SEEN_STATS.lock().unwrap(), vec![(4, 24)]);

                    assert_eq!(
                        read_saved_source("mymod:test_seat_source_entity_name"),
                        (
                            Some(Source::Addon),
                            Some("mymod:test_seat_source_entity_name".into())
                        )
                    );
                    assert_eq!(
                        read_saved_source("speedometer_source_kinetic_speed"),
                        (Some(Source::KineticSpeed), None)
                    );

                    // The link command selects the second source on the same block.
                    RECEIVED.lock().unwrap().clear();
                    SEEN_STATS.lock().unwrap().clear();
                    let bound = bind(
                        &mut s.level(),
                        link_pos,
                        dst_pos,
                        &["mymod:status", "Line=0"],
                    );
                    assert!(bound.contains("Status"), "{bound}");
                    assert_eq!(
                        RECEIVED.lock().unwrap().clone(),
                        vec![Received {
                            line: 0,
                            pos: dst_pos,
                            link: link_pos,
                            text: vec!["Running".into()],
                        }]
                    );
                    assert_eq!(*SEEN_STATS.lock().unwrap(), vec![(4, 24)]);
                    let link = with_world(|w| w.dims[0].displays.links.get(&link_pos).cloned())
                        .flatten()
                        .unwrap();
                    assert_eq!(link.source, Some(Source::Addon));
                    assert_eq!(link.addon_source.as_deref(), Some("mymod:status"));
                    assert_eq!(link.target_line, 0);
                    assert_eq!(link.config, Config::default());
                    let state = display_state(&s.level(), link_pos);
                    assert!(state.contains("source mymod:status"), "{state}");
                    let saved = saved_source(&link);
                    assert_eq!(saved, "mymod:status");
                    assert_eq!(
                        read_saved_source(saved),
                        (Some(Source::Addon), Some("mymod:status".into()))
                    );

                    // Saving and loading the link keeps the addon source id.
                    let mut out = crate::glue::entity_data::Entities::new();
                    save_entities(0, [0, 0], &mut out);
                    let tag = out.get(&link_pos).cloned().unwrap();
                    with_world(|w| {
                        w.dims[0].displays.links.remove(&link_pos);
                    });
                    load_entity(0, link_pos, create_engine::Block::DisplayLink, &tag);
                    let link = with_world(|w| w.dims[0].displays.links.get(&link_pos).cloned())
                        .flatten()
                        .unwrap();
                    assert_eq!(link.source, Some(Source::Addon));
                    assert_eq!(link.addon_source.as_deref(), Some("mymod:status"));
                    assert_eq!(link.target_offset, [2, 0, 0]);

                    // A carried link keeps the addon source id too, and every setting.
                    let settings = Config {
                        label: "label".into(),
                        directional: 1,
                        mode: 2,
                        cycle: 3,
                        start_time: Some(4),
                        format: 5,
                        collected: 6,
                        interval: 7,
                        filter: Some("filter".into()),
                        objective: Some("deaths".into()),
                        name_column: Some(8),
                        platform_column: Some(9),
                        throughput: Throughput {
                            last_received: Some(10),
                            last_amount: 11,
                            rates: (0..10).map(|i| i as f32 - 1.0).collect(),
                            index: 12,
                            rate: Some(13.5),
                            inactive: true,
                        },
                    };
                    with_world(|w| {
                        let l = w.dims[0].displays.links.get_mut(&link_pos).unwrap();
                        l.config = settings.clone();
                    });
                    let mut carried = crate::platform::Compound::new();
                    carried::carry_out(
                        &s.level(),
                        link_pos,
                        create_engine::Block::DisplayLink,
                        &mut carried,
                    );
                    with_world(|w| {
                        w.dims[0].displays.links.remove(&link_pos);
                    });
                    carried::carry_in(
                        &s.level(),
                        link_pos,
                        create_engine::Block::DisplayLink,
                        &carried,
                        create_engine::contraption::Transform::NONE,
                    );
                    let link = with_world(|w| w.dims[0].displays.links.get(&link_pos).cloned())
                        .flatten()
                        .unwrap();
                    assert_eq!(link.source, Some(Source::Addon));
                    assert_eq!(link.addon_source.as_deref(), Some("mymod:status"));
                    assert_eq!(link.target_offset, [2, 0, 0]);
                    assert_eq!(link.config, settings);

                    // As saved and as printed.
                    let mut out = crate::glue::entity_data::Entities::new();
                    save_entities(0, [0, 0], &mut out);
                    let mut tag = out.remove(&link_pos).unwrap();
                    let Some(Tag::Compound(saved)) = tag.get(&LINK.into()).cloned() else {
                        panic!("{tag:?}");
                    };
                    let turn = create_engine::printed::Turn::default();
                    let printed = printed_link(&saved, turn).unwrap();
                    for (link, want) in [
                        (saved.clone(), settings.throughput.clone()),
                        (printed, settings.throughput.clone()),
                        // Rates that are no numbers are left out, with fewer than there are.
                        (broken(&saved, f32::NAN, 10), rates_less(&settings)),
                        (broken(&saved, 1.0, 9), rates_less(&settings)),
                    ] {
                        tag.insert(LINK.into(), Tag::Compound(link));
                        load_entity(0, link_pos, create_engine::Block::DisplayLink, &tag);
                        let now =
                            with_world(|w| w.dims[0].displays.links[&link_pos].config.clone());
                        let want = Config {
                            throughput: want,
                            ..settings.clone()
                        };
                        assert_eq!(now, Some(want));
                    }

                    // A no-longer-registered source id is dropped with its settings.
                    with_world(|w| {
                        let l = w.dims[0].displays.links.get_mut(&link_pos).unwrap();
                        l.addon_source = Some("mymod:missing".into());
                    });
                    update(&mut s.level(), link_pos);
                    let link = with_world(|w| w.dims[0].displays.links.get(&link_pos).cloned())
                        .flatten()
                        .unwrap();
                    assert_eq!(link.source, None, "a missing addon source is forgotten");
                    assert_eq!(link.addon_source, None);
                    assert_eq!(link.config, Config::default());
                });
            },
        );
    }

    /// A source with modes, a label and a progress bar reads what its link's screen set, which is
    /// saved with the link.
    #[test]
    fn an_addon_source_reads_its_link_s_settings() {
        use super::*;
        use crate::api::display::{
            DisplaySource, DisplayStats, DisplayTarget, SourceModes, SourceQuery, register_source,
            register_target,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::GameMode;
        use std::sync::Mutex;

        static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        const LINK_STATE: &str = "create:display_link[facing=east,powered=false]";

        isolated_assembly(
            "glue::display::tests::an_addon_source_reads_its_link_s_settings",
            || {
                fn battery(q: &SourceQuery<'_>) -> Vec<String> {
                    match q.mode {
                        0 => q.progress_bar(0.5),
                        1 => vec!["50%".into(), "never shown".into()],
                        _ => Vec::new(),
                    }
                }
                let modes = SourceModes::new("Display", &["Bar", "Percent", "Nothing"]);
                let source = DisplaySource::new("mymod:battery", "Battery", battery)
                    .with_modes(modes)
                    .with_label()
                    .with_progress_bar(|q| q.mode == 0);
                register_source("mymod:battery", source).unwrap();
                let plain = DisplaySource::new("mymod:plain", "Plain", |q| {
                    vec![format!("{}{}", q.mode, q.label), "second".into()]
                });
                register_source("mymod:battery", plain).unwrap();
                let target = DisplayTarget::new(
                    |_| DisplayStats::new(4, 10),
                    |t| *SHOWN.lock().unwrap() = t.text.to_vec(),
                );
                register_target("mymod:board", target).unwrap();

                let blocks = [("mymod:battery", 0), ("mymod:board", 0), (LINK_STATE, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &blocks, |r| {
                    for block in ["create:display_link", "mymod:battery", "mymod:board"] {
                        r.block_key(block);
                    }
                });
                let (link, board) = ([1, 64, 0], [3, 64, 0]);
                s.place([0, 64, 0], "mymod:battery");
                s.place(link, LINK_STATE);
                s.place(board, "mymod:board");
                with_test_world(world, || {
                    let mut shown = |words: &[&str]| {
                        SHOWN.lock().unwrap().clear();
                        bind(&mut s.level(), link, board, words);
                        SHOWN.lock().unwrap().clone()
                    };
                    let half = |n| "\u{2588}".repeat(n) + &"\u{2592}".repeat(n);
                    assert_eq!(shown(&["mymod:battery"]), [half(5)]);
                    // The label takes its room from the bar.
                    let label = "Label=Mix";
                    assert_eq!(shown(&["Mode=0", label]), [format!("Mix {}", half(3))]);
                    assert_eq!(shown(&["Mode=1", label]), ["Mix 50%"]);
                    // No line has no label; a mode past the last is the last, one below the first.
                    assert_eq!(shown(&["Mode=2", label]), [""]);
                    assert_eq!(shown(&["Mode=9", label]), [""]);
                    assert_eq!(shown(&["Mode=-1", label]), [format!("Mix {}", half(3))]);
                    // A source of several lines without modes or a label is told of neither.
                    let plain = ["mymod:plain", "Mode=1", label];
                    assert_eq!(shown(&plain), ["0", "second"]);

                    // A board is told which flaps the line is on.
                    let config = |mode| Config {
                        mode,
                        ..Config::default()
                    };
                    let stats = Stats {
                        rows: 1,
                        columns: 26,
                    };
                    for (mode, section) in [
                        (0, display::AddonSection::Bar),
                        (1, display::AddonSection::Number),
                    ] {
                        let id = Some("mymod:battery");
                        let mut lv = s.level();
                        let config = config(mode);
                        let source = Source::Addon;
                        let read =
                            read_source(&mut lv, link, source, &config, id, Target::Board, stats);
                        let Reading::AddonLine(Some(text), line) = read else {
                            panic!("{read:?}");
                        };
                        assert_eq!((line.labels, line.section), (true, section));
                        // `sizeForWideChars`.
                        assert_eq!(text.chars().count(), if mode == 0 { 20 } else { 3 });
                    }

                    let bound = ["mymod:battery", "Mode=1", label];
                    bind(&mut s.level(), link, board, &bound);

                    // The screen gets the modes and the label of the source chosen.
                    s.join(7);
                    s.sent.clear();
                    {
                        let mut lv = s.level();
                        let player = lv.host.player(7).unwrap();
                        open_screen(&mut lv, player, link);
                    }
                    let opened = s.sent.iter().find(|(_, c, _)| c == link_screen::CHANNEL);
                    let opened = link_screen::Settings::decode(&opened.unwrap().2).unwrap();
                    assert_eq!(
                        opened
                            .sources
                            .iter()
                            .map(|s| s.addon.as_ref().map(|(_, label)| label.as_str()))
                            .collect::<Vec<_>>(),
                        [Some("Battery"), Some("Plain")]
                    );
                    assert_eq!(
                        opened.sources.iter().map(|s| s.labels).collect::<Vec<_>>(),
                        [true, false]
                    );
                    assert_eq!(opened.sources[0].modes, Some(modes.into()));
                    assert_eq!(opened.sources[1].modes, None);
                    assert_eq!((opened.source, opened.config.mode), (0, 1));
                    assert_eq!(opened.config.label, "Mix");

                    // Who can't build can't set it, though the screen was open before.
                    s.standing.push((7, [1.5, 64.0, 1.5]));
                    let player = s.level().host.player(7).unwrap();
                    let mut answer = opened;
                    answer.config.mode = 2;
                    let mode = || with_world(|w| w.dims[0].displays.links[&link].config.mode);
                    s.set_game_mode(7, GameMode::Adventure);
                    configure_from_client(&mut s, player, &answer.encode());
                    s.set_game_mode(7, GameMode::Survival);
                    s.spectators.push(player.entity());
                    configure_from_client(&mut s, player, &answer.encode());
                    assert_eq!(mode(), Some(1));
                    s.spectators.clear();
                    configure_from_client(&mut s, player, &answer.encode());
                    assert_eq!(mode(), Some(2));
                    // Another source starts with what it has inputs for alone, and the first
                    // starts over in turn.
                    let config = || with_world(|w| w.dims[0].displays.links[&link].config.clone());
                    for (source, label, mode) in [(1, "", 0), (0, "Mix", 2)] {
                        answer.source = source;
                        configure_from_client(&mut s, player, &answer.encode());
                        let config = config().unwrap();
                        assert_eq!((&*config.label, config.mode), (label, mode));
                    }
                    bind(&mut s.level(), link, board, &bound);

                    let mut out = crate::glue::entity_data::Entities::new();
                    save_entities(0, [0, 0], &mut out);
                    let tag = out.remove(&link).unwrap();
                    with_world(|w| w.dims[0].displays.links.clear());
                    load_entity(0, link, create_engine::Block::DisplayLink, &tag);
                    SHOWN.lock().unwrap().clear();
                    update(&mut s.level(), link);
                    assert_eq!(*SHOWN.lock().unwrap(), ["Mix 50%"]);
                });
            },
        );
    }

    #[test]
    fn addon_target_stats_are_bounded() {
        use super::*;
        use crate::api::display::{
            DisplayStats, DisplayTarget, TargetQuery, TargetText, register_target,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::display::tests::addon_target_stats_are_bounded",
            || {
                fn huge(_: &TargetQuery<'_>) -> DisplayStats {
                    DisplayStats::new(i32::MAX, i32::MAX)
                }
                fn smallest(_: &TargetQuery<'_>) -> DisplayStats {
                    DisplayStats::new(-4, 0)
                }
                fn accept(_: &mut TargetText<'_>) {}

                register_target("mymod:huge_board", DisplayTarget::new(huge, accept)).unwrap();
                register_target("mymod:small_board", DisplayTarget::new(smallest, accept)).unwrap();
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[("mymod:huge_board", 0), ("mymod:small_board", 0)],
                    |r| {
                        r.block_key("mymod:huge_board");
                        r.block_key("mymod:small_board");
                    },
                );
                let link_pos = [0, 64, 0];
                let huge_pos = [2, 64, 0];
                let small_pos = [4, 64, 0];
                s.place(huge_pos, "mymod:huge_board");
                s.place(small_pos, "mymod:small_board");
                with_test_world(world, || {
                    assert_eq!(target_at(&s.level(), huge_pos), Some(Target::Addon));
                    assert_eq!(
                        stats_of(&s.level(), link_pos, huge_pos, Target::Addon),
                        Stats {
                            rows: crate::api::display::MAX_ROWS,
                            columns: crate::api::display::MAX_COLUMNS,
                        }
                    );
                    assert_eq!(
                        stats_of(&s.level(), link_pos, small_pos, Target::Addon),
                        Stats {
                            rows: 1,
                            columns: 1,
                        }
                    );
                });
            },
        );
    }

    #[test]
    fn addon_targets_precede_aliases_and_sign_like_blocks() {
        use super::*;
        use crate::api::display::{
            DisplayStats, DisplayTarget, TargetQuery, TargetText, register_target,
        };
        use crate::glue::states::add_alias;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::display::tests::addon_targets_precede_aliases_and_sign_like_blocks",
            || {
                fn stats(_: &TargetQuery<'_>) -> DisplayStats {
                    DisplayStats::new(2, 12)
                }
                fn accept(_: &mut TargetText<'_>) {}

                register_target("mymod:aliased_board", DisplayTarget::new(stats, accept)).unwrap();
                register_target("mymod:chart_sign", DisplayTarget::new(stats, accept)).unwrap();
                const ALIAS: &str =
                    "mymod:aliased_board[down=false,facing=north,up=false,waterlogged=false]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(ALIAS, 0), ("mymod:chart_sign", 0)],
                    |r| {
                        add_alias(r, "mymod:aliased_board", create_engine::Block::DisplayBoard)
                            .unwrap();
                        r.block_key("mymod:chart_sign");
                    },
                );
                let alias_pos = [0, 64, 0];
                let sign_pos = [2, 64, 0];
                s.place(alias_pos, ALIAS);
                s.place(sign_pos, "mymod:chart_sign");
                s.stand_entity(sign_pos);
                s.entity_data
                    .insert(sign_pos, crate::platform::Compound::new());
                with_test_world(world, || {
                    assert_eq!(target_at(&s.level(), alias_pos), Some(Target::Addon));
                    assert_eq!(target_at(&s.level(), sign_pos), Some(Target::Addon));
                });
            },
        );
    }

    #[test]
    fn the_screens_answer_names_a_source_wherever_it_stands_in_the_list() {
        use super::*;
        use crate::api::display::DisplaySource;
        let slot = |id| AvailableSource {
            source: Source::Addon,
            addon: Some(DisplaySource::new(id, "Meter", |_| Vec::new())),
        };
        let now = [slot("mymod:new"), slot("mymod:a"), slot("mymod:b")];
        let id = |o: link_screen::Offered| o.among(&now).and_then(|a| a.addon).map(|a| a.id);
        assert_eq!(id(slot("mymod:b").offered(None)), Some("mymod:b"));
        assert_eq!(id(slot("mymod:gone").offered(None)), None);
    }

    #[test]
    fn a_panicking_source_or_target_leaves_the_link_and_what_is_shown() {
        use super::*;
        use crate::api::display::{
            DisplaySource, DisplayStats, DisplayTarget, register_source, register_target,
        };
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use std::sync::Mutex;

        isolated_assembly(
            "glue::display::tests::a_panicking_source_or_target_leaves_the_link_and_what_is_shown",
            || {
                static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
                static PANICS: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                let boom = || PANICS.load(std::sync::atomic::Ordering::Relaxed);
                let set = |on| PANICS.store(on, std::sync::atomic::Ordering::Relaxed);
                assert!(!boom());
                let target = DisplayTarget::new(
                    |_| DisplayStats::new(2, 20),
                    |q| *SHOWN.lock().unwrap() = q.text.to_vec(),
                );
                register_target("mymod:board", target).unwrap();
                register_target(
                    "mymod:bad_stats",
                    DisplayTarget::new(|_| panic!("boom"), |_| panic!("asked again")),
                )
                .unwrap();
                register_target(
                    "mymod:bad_text",
                    DisplayTarget::new(|_| DisplayStats::new(2, 20), |_| panic!("boom")),
                )
                .unwrap();
                register_source(
                    "mymod:meter",
                    DisplaySource::new("mymod:bad", "Bad", |_| {
                        assert!(!PANICS.load(std::sync::atomic::Ordering::Relaxed), "boom");
                        vec!["shown".into()]
                    }),
                )
                .unwrap();
                register_source(
                    "mymod:meter",
                    DisplaySource::new("mymod:good", "Good", |_| vec!["good".into()]),
                )
                .unwrap();
                const LINK: &str = "create:display_link[facing=east,powered=false]";
                const BLOCKS: [&str; 4] = [
                    "mymod:meter",
                    "mymod:board",
                    "mymod:bad_stats",
                    "mymod:bad_text",
                ];
                let mut states = BLOCKS.map(|block| (block, 0)).to_vec();
                states.push((LINK, 0));
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |r| {
                    r.block_key("create:display_link");
                    for block in BLOCKS {
                        r.block_key(block);
                    }
                });
                let (source, link, to) = ([0, 64, 0], [1, 64, 0], [3, 64, 0]);
                s.place(source, "mymod:meter");
                s.place(link, LINK);
                s.place(to, "mymod:board");
                with_test_world(world, || {
                    let choose = |id: &str| {
                        with_world(|w| {
                            let made = create_engine::display::Link {
                                target_offset: [2, 0, 0],
                                source: Some(Source::Addon),
                                addon_source: Some(id.into()),
                                ..Default::default()
                            };
                            w.dims[0].displays.links.insert(link, made);
                        });
                    };
                    let chosen = || {
                        with_world(|w| w.dims[0].displays.links[&link].addon_source.clone())
                            .flatten()
                    };
                    let shown = || SHOWN.lock().unwrap().clone();
                    choose("mymod:bad");
                    update(&mut s.level(), link);
                    assert_eq!(shown(), ["shown"]);
                    set(true);
                    for _ in 0..2 {
                        update(&mut s.level(), link);
                        assert_eq!(shown(), ["shown"], "not blanked");
                        assert_eq!(chosen().as_deref(), Some("mymod:bad"));
                    }
                    let offered = available_sources(&s.level(), source);
                    let offered: Vec<_> = offered.iter().filter_map(|a| a.addon).collect();
                    assert_eq!(
                        offered.iter().map(|a| a.id).collect::<Vec<_>>(),
                        ["mymod:good"]
                    );
                    choose("mymod:good");
                    update(&mut s.level(), link);
                    assert_eq!(shown(), ["good"]);
                    for bad in ["mymod:bad_stats", "mymod:bad_text"] {
                        s.place(to, bad);
                        for _ in 0..2 {
                            update(&mut s.level(), link);
                            assert_eq!(target_at(&s.level(), to), None, "{bad}");
                        }
                        assert_eq!(chosen().as_deref(), Some("mymod:good"));
                    }
                });
            },
        );
    }
}
