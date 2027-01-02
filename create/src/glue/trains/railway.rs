//! The railway's tick and the trains' save: trains move over the graph (`Train.tick`,
//! `Navigation.tick`, `ScheduleRuntime.tick`), signals follow them (`SignalBoundary.tickState`),
//! track observers light (`TrackObserverBlockEntity.tick`), and clients hear of each train as
//! it starts, stops, arrives, runs a curve or passes onto another edge. A track observer's
//! cargo filter is set on its filter slot (`Observer`); it is saved with the contraptions'
//! `create_glue`.

use super::super::net;
use super::super::server::{ServerLevel, update_all};
use super::super::subsystem::Subsystem;
use super::super::world::{level_id, level_index, with_world};
use super::super::{kinetics, persist, states};
use super::{assembly, railway_data, riding, saved, tracks};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockClick, BlockPart, BlockSignalEvent, BlockState, ClientHost, Compound, EntityRef, Flow,
    Host, InteractionResult, IsSignalSourceEvent, LevelHost, PlayerRef, Registrar,
    RegistrationContext, ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView, ServerHost, Tag, UseItemOnEvent, UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::network::Place;
use create_engine::trains::{Crash, Event, Motion, SignalState, WAY_TICKS, Way};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet, VecDeque};

/// Create's channel for a train's motion (`create_engine::trains::Motion`).
pub const TRAIN_CHANNEL: &str = create_engine::trains::CHANNEL;

/// The states a train's blocks name that are not Create's, before the train's blocks reach a
/// client: each id, then its state as `/setblock` writes it.
pub const STATES_CHANNEL: &str = "create:train_states";

/// The channel blocks of a carriage that changed go to clients on ([`Changed`]).
pub const BLOCKS_CHANNEL: &str = "create:train_blocks";

/// The track ahead of a train (`create_engine::trains::Way`), behind the motion it goes on from.
pub const WAY_CHANNEL: &str = create_engine::trains::WAY_CHANNEL;

/// States are numbered from 1 as they are first met on a train (`super::car_id`), so this is also the
/// most a client keeps: vanilla has 35,723 states in all.
const MAX_STATES: u32 = 1 << 16;

const CONNECTIONS: &str = "Connections";
const BOUND_LOCATION: &str = "BoundLocation";
const BOUND_DIMENSION: &str = "BoundDimension";

pub struct Trains;

thread_local! {
    /// Scratch for a tick's train events, kept to not allocate.
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    /// The levels each train was last sent to, to tell the clients of a level it left and send
    /// a level it entered the whole train.
    static SENT: RefCell<std::collections::HashMap<u32, Vec<usize>>> =
        RefCell::new(std::collections::HashMap::new());
    static CHANGES: RefCell<Changes> = RefCell::default();
    /// The trains each player who came into a level is still to be sent whole, by level and player.
    static COMING: RefCell<BTreeMap<(usize, u128), VecDeque<u32>>> =
        const { RefCell::new(BTreeMap::new()) };
    /// The levels whose trains were found to be more than a client keeps.
    static OVER: RefCell<HashSet<usize>> = RefCell::default();
    /// The tick the trains last moved in.
    static MOVED: Cell<u64> = const { Cell::new(0) };
}

/// What the railway's tick changed in the levels' blocks, until each level's own tick writes it:
/// only the level the game ticks can be written. The last change of a block stands.
#[derive(Default)]
struct Changes {
    observers: Vec<(Place, bool)>,
    lights: Vec<(Place, Option<SignalState>)>,
    signal_types: Vec<Place>,
    /// Of this tick only.
    crashes: Vec<Crash>,
}

fn keep_last<T: Copy>(kept: &mut Vec<T>, new: Vec<T>, place: impl Fn(&T) -> Place) {
    for n in new {
        kept.retain(|k| place(k) != place(&n));
        kept.push(n);
    }
}

fn take_here<T: Copy>(all: &mut Vec<T>, here: impl Fn(&T) -> bool) -> Vec<T> {
    let mine = all.iter().copied().filter(&here).collect();
    all.retain(|t| !here(t));
    mine
}

impl Subsystem for Trains {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        tracks::register(r);
        railway_data::register(r);
        super::schedule_screen::register(r);
        super::conductor::register(r);
        super::structure_renderer::register(r);
        super::bogey::register(r);
        super::aloud::register(r);
        super::portal_cubes::register(r);
        states::block_part(r, Block::TrackStation, assembly::Station);
        states::block_part(r, Block::Track, assembly::TrackClick);
        states::block_part(r, Block::TrackObserver, Observer);
        kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, tracks::TrackEntity) {
                crate::create_log!("[create] the track block entity's part was refused: {e:?}");
            }
            if let Err(e) = r.block_entity_part(kind, super::station_draw::StationFlag) {
                crate::create_log!("[create] the station flag's part was refused: {e:?}");
            }
        });
    }

    /// Checks registered track materials now that the game's registries and block states are
    /// known: which are active here, and which of their curve model blocks can be drawn.
    fn world_opened(&self, host: &mut dyn ServerHost) {
        let _ = super::track_materials::check(&*host);
        super::track_materials::tell_railway();
    }

    fn particle_providers(&self, providers: &mut dyn crate::platform::ParticleProviders) {
        super::portal_cubes::particle_providers(providers);
    }

    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        super::structure_renderer::renderers(renderers);
    }

    fn draw_carried(
        &self,
        host: &dyn ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if super::bogey::is_bogey(block) {
            super::bogey::draw(host, event);
        } else if block == Block::Track {
            // A ghost's: no structure takes a track along (`BlockMovementChecksImpl`).
            let curves = saved::curves_of(event.entity.nbt().get(&tracks::CURVES.into()));
            if !curves.is_empty() {
                let (track, girders) = tracks::curve_models(host);
                tracks::draw_curves(event.draw, [0; 3], &curves, track, girders);
            }
        } else if block == Block::TrackStation {
            super::station_draw::draw_ghost_flag(host, event);
        } else if block == Block::TrackSignal {
            if !tracks::draw_light(host, event) {
                tracks::draw_dark_light(host, event);
            }
            let light = event.entity.nbt().get(&tracks::LIGHT.into());
            return light == Some(&Tag::Byte(create_engine::trains::LIGHT_BLINK as i8));
        }
        false
    }

    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], b: Block, out: &mut Compound) {
        if matches!(b, Block::TrackSignal | Block::TrackObserver) {
            tracks::carry_pick(lv.dim, pos, out);
        }
    }

    fn world_closed(&self) {
        tracks::forget();
        railway_data::forget();
        super::changes::forget();
        super::portal::forget();
        super::cargo::forget();
        assembly::forget();
        super::conductor::forget();
        super::station_screen::forget();
        super::schedule_screen::forget();
        super::station_draw::forget();
        super::tracking::forget();
        super::structure_renderer::forget();
        super::actors::forget();
        super::arrival::forget();
        riding::forget();
        SENT.with_borrow_mut(std::collections::HashMap::clear);
        CHANGES.take();
        COMING.take();
        OVER.take();
    }

    fn entity_gone(&self, dim: usize, pos: [i32; 3]) {
        super::station_draw::forget_at(dim, pos);
    }

    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: create_engine::kinetics::Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        let taken = block == Block::TrackSignal && !sneaking;
        if taken {
            super::signal::wrenched(lv, player, pos);
        }
        taken
    }

    /// A rider getting off a carriage's seat is let off where Create lets them off.
    fn entity_mount(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityMountEvent<'_>,
    ) -> crate::platform::Flow {
        if !event.mounting && event.vehicle_kind == "minecraft:item_display" {
            riding::dismounted(host, event.vehicle, event.entity);
            crate::glue::contraptions::moving_seats::dismounted(host, event.vehicle);
        }
        crate::platform::Flow::Continue
    }

    /// A seat stand-in of ours came back with its chunk or its rider's file: one no seat holds is
    /// let off at the level's next tick.
    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityJoinLevelEvent<'_>,
    ) -> crate::platform::Flow {
        use crate::glue::contraptions::moving_seats;
        if event.kind == "minecraft:item_display"
            && event.loaded_from_disk
            && let Some(dim) = level_index(event.dimension)
            && let Some(tags) = event.subject.tags(&*host)
        {
            if tags.contains(riding::TAG) {
                riding::joined(dim, event.subject);
            } else if tags.contains(moving_seats::TAG) {
                moving_seats::joined(dim, event.subject);
            }
        }
        // A chunk written before its mob went with a train (`removeAndSaveEntity`).
        if event.loaded_from_disk && event.subject.uuid(host).is_some_and(riding::holds) {
            return crate::platform::Flow::Cancel;
        }
        crate::platform::Flow::Continue
    }

    /// A column saved before the railway was kept with the level (`trains`, `station_names`,
    /// `track_curves`): moved into it once, the column then written without them.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        tracks::validate_column(lv, chunk);
        super::track_materials::column_loaded(lv, chunk);
        let dim = lv.dim;
        let trains = saved::trains_from_nbt(&*lv.host, dim, data);
        let names = saved::stations_of(data.get(&"station_names".into()));
        let curves = saved::curves_of(data.get(&"track_curves".into()));
        if trains.is_empty() && names.is_empty() && curves.is_empty() {
            return;
        }
        let key_salt = super::fresh_train_key_salt();
        let held = with_world(|w| {
            let held = railway_data::put_trains(w, trains, key_salt);
            w.railway.load_stations(dim, names);
            for c in curves {
                w.dims[dim].track_curves.add(c);
            }
            held
        })
        .unwrap_or_default();
        for (id, c) in held {
            super::cargo::from_nbt(lv, id, c.as_ref());
        }
        railway_data::mark_unsaved();
    }

    /// `TrackBlockEntity.write`'s `Connections`: the curves whose primary end is the track, and
    /// a portal track's `BoundLocation` and `BoundDimension`.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        let dim = lv.dim;
        let curves =
            with_world(|w| w.dims[dim].track_curves.column(chunk[0], chunk[1])).unwrap_or_default();
        let mut by_track: std::collections::BTreeMap<[i32; 3], Vec<_>> = Default::default();
        for c in curves {
            by_track.entry(c.from).or_default().push(c);
        }
        for (p, list) in by_track {
            out.entry(p)
                .or_default()
                .insert(CONNECTIONS.into(), saved::curves_to_nbt(&list));
        }
        let bound = with_world(|w| {
            w.railway
                .portals
                .iter()
                .filter(|(p, _)| {
                    p.dim == dim && (p.pos[0] >> 4, p.pos[2] >> 4) == (chunk[0], chunk[1])
                })
                .map(|(p, b)| (p.pos, *b))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        for (pos, to) in bound {
            // A level the server no longer names has nowhere to keep the binding.
            let Some(id) = level_id(to.dim) else {
                continue;
            };
            let entry = out.entry(pos).or_default();
            entry.insert(BOUND_LOCATION.into(), Tag::IntArray(to.pos.to_vec()));
            entry.insert(BOUND_DIMENSION.into(), Tag::String(id.as_str().into()));
        }
    }

    fn forget_held(&self, dim: usize, pos: [i32; 3], block: create_engine::Block) {
        if block == create_engine::Block::Track {
            with_world(|w| w.dims[dim].track_curves.forget_at(pos));
        }
    }

    /// The engine drops them with their track (`removeInboundConnections`): those that would have
    /// stayed had the data been read ([`curve_fate`](create_engine::track_curves::curve_fate)).
    fn read_leaving(&self, dim: usize, pos: [i32; 3], block: create_engine::Block, tag: &Compound) {
        if block != create_engine::Block::Track {
            return;
        }
        use create_engine::track_curves::{CurveEnd, CurveFate, curve_fate};
        with_world(|w| {
            for c in saved::curves_of(tag.get(&CONNECTIONS.into())) {
                let c = c.read_at(pos);
                let ends = [
                    if w.state_at(dim, pos).is_some() {
                        w.curve_end(dim, pos, c.axes[0])
                    } else {
                        CurveEnd::Holds
                    },
                    if crate::glue::column_told(dim, [c.to[0] >> 4, c.to[2] >> 4]) {
                        w.curve_end(dim, c.to, c.axes[1])
                    } else {
                        CurveEnd::Away
                    },
                ];
                if curve_fate(ends, Some(true)) != CurveFate::Goes {
                    w.dims[dim].track_curves.add(c);
                }
            }
        });
    }

    /// `TrackBlockEntity.read`.
    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        load_track(lv, pos, block, tag, false);
    }

    fn load_placed(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        load_track(lv, pos, block, tag, true);
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        if block == create_engine::Block::Track {
            &[CONNECTIONS, BOUND_LOCATION, BOUND_DIMENSION]
        } else {
            &[]
        }
    }

    /// `Create.RAILWAYS.tick` runs from `LevelTickEvent.Post`, frozen or not.
    fn runs_frozen(&self) -> bool {
        true
    }

    fn world_save_start(&self, overworld: &mut ServerLevel<'_>) {
        railway_data::open(overworld);
        // Track and curves changed since the graph was last built (`markTracksDirty` as
        // `TrackPropagator` adds or removes a rail): built now, which marks the railway.
        if railway_data::loaded() {
            railway_ready();
        }
        super::changes::players_save(&*overworld.host, None);
        super::trades::players_save(&mut *overworld.host, None);
        railway_data::flush(overworld);
    }

    fn level_turn_begins(&self, lv: &mut ServerLevel<'_>) {
        super::changes::put_right(lv);
    }

    fn world_saved(&self, overworld: &mut ServerLevel<'_>, flushed: bool) {
        super::changes::world_saved(overworld, flushed);
        super::left_over::world_saved(overworld.host);
    }

    fn player_saved(&self, host: &mut dyn ServerHost, player: u128) {
        super::changes::player_saved(host, player);
        super::left_over::player_saved(host, player);
        super::trades::player_saved(player);
    }

    fn entities_unloaded(&self, dim: usize, chunk: [i32; 2]) {
        super::changes::entities_unloaded(dim, chunk);
        super::left_over::entities_unloaded(dim, chunk);
    }

    fn item_picked_up(&self, host: &mut dyn ServerHost, player: u128, item: EntityRef) {
        super::changes::picked_up(host, player, item);
        super::left_over::picked_up(host, player, item);
    }

    fn chunk_left_ticking(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
        riding::chunk_left_ticking(lv, chunk);
    }

    fn idle_tick(&self, lv: &mut ServerLevel<'_>) {
        super::changes::idle_tick(lv);
        super::left_over::tick(lv);
        super::trades::tick(lv);
        run_trains(lv);
        riding::idle_tick(lv);
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        super::conductor::drop_schedules(lv) | tracks::drop_curves(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        super::changes::land_left(lv);
        super::left_over::tick(lv);
        run_trains(lv);
        apply_changes(lv);
        super::actors::tick(lv);
        super::arrival::tick(lv);
        super::cargo::tick_interfaces(lv);
        if lv.game_time() % 4 == 0 {
            super::doors::tick(lv);
        }
        if lv.game_time() % 100 == 0 {
            super::cargo::prune(lv);
        }
        if lv.game_time() % 10 == 0 {
            super::station_draw::refresh(lv);
            super::station_draw::refresh_marks(lv);
            super::station_map::refresh(lv);
        }
        riding::tick(lv);
        super::controls::after_trains(lv);
        tracks::sync(lv);
        super::portal::tick(lv);
        super::conductor::tick(lv);
        super::station_screen::tick(lv);
        super::relocate::preview(lv);
        super::section_view::refresh(lv);
    }

    fn right_click_block(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> crate::platform::Flow {
        if let crate::platform::HostSide::Client(host) = host {
            tracks::extend_click(host, event);
        }
        crate::platform::Flow::Continue
    }

    fn entity_interact(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return None;
        };
        super::conductor::interact(host, event)
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        match channel {
            super::station_screen::CHANNEL => {
                super::station_screen::client_message(host, player, data);
            }
            tracks::CURVE_PICK => tracks::curve_pick_message(host, player, data),
            tracks::CURVE_TURN_START => tracks::turn_start_message(host, player, data),
            tracks::EXTEND => tracks::extend_message(&*host, player, data),
            tracks::CURVE_DESTROY => tracks::curve_destroy_message(host, player, data),
            tracks::CURVE_DIG => tracks::curve_dig_message(host, player, data),
            tracks::TARGET_CHECK => tracks::target_check_message(host, player, data),
            super::schedule_screen::CHANNEL => {
                super::schedule_screen::client_message(host, player, data);
            }
            super::relocate::CHANNEL => super::relocate::client_message(host, player, data),
            _ => return false,
        }
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        match channel {
            TRAIN_CHANNEL => super::client::trains_from_server(data),
            STATES_CHANNEL => super::client::states_from_server(&*host, data),
            BLOCKS_CHANNEL => super::client::blocks_from_server(data),
            WAY_CHANNEL => super::client::way_from_server(data),
            super::station_screen::CHANNEL => super::station_screen::server_message(host, data),
            super::schedule_screen::CHANNEL => super::schedule_screen::server_message(data),
            super::relocate::CHANNEL => super::relocate::server_message(data),
            super::station_map::CHANNEL => super::station_map::from_server(data),
            super::section_view::CHANNEL => super::section_view::from_server(data),
            tracks::CURVE_DIG => super::curve_pick::dig_answered(data),
            tracks::CURVE_PARTICLES => super::curve_pick::destroy_particles(host, data),
            tracks::TARGET_CHECK => super::curve_pick::hover_answered(data),
            _ => return false,
        }
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        super::station_screen::tick_client(host);
        super::schedule_screen::tick_client(host);
        super::relocate::client_tick(host);
        super::client::tick(host);
        super::structure_renderer::client_tick(host);
        super::curve_pick::tick(host);
        super::curve_sections::client_tick(host);
        super::section_view::client_tick(&*host);
        super::track_preview::tick(host);
    }

    fn map_decorations(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::MapDecorationsEvent<'_>,
    ) {
        super::station_map::decorations(event.map, event.decorations);
    }

    fn client_chunk_unload(&self, chunk: [i32; 2]) {
        super::station_draw::chunk_unloaded(chunk);
        super::curve_pick::chunk_unloaded(chunk);
        super::curve_sections::chunk_unloaded(chunk);
    }

    fn interaction_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> crate::platform::Flow {
        super::curve_pick::interaction_key(host, event)
    }

    /// `TrackBlock.RenderProperties.getExtraPositions`: `TrackBlockEntity.connections`' keys.
    fn crack_parts(
        &self,
        host: &dyn ClientHost,
        level: crate::platform::LevelRef,
        block: Block,
        pos: [i32; 3],
        _info: &create_engine::parts::StateInfo,
    ) -> Option<Vec<[i32; 3]>> {
        if block != Block::Track {
            return None;
        }
        let data = host.block_entity(level, pos).and_then(|e| e.data(host))?;
        Some(tracks::connected_of(&data))
    }

    fn input_handled(&self, host: &mut dyn ClientHost) {
        super::station_screen::tick_client(host);
        super::schedule_screen::flush(host);
    }

    /// A station's flag, marker and assembly track, a track's curves and the tracks it is
    /// connected to, and a signal's light and state (its indicator, and a nixie tube on it), for
    /// its clients.
    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            super::station_draw::KEY,
            super::station_draw::MARK,
            super::tracks::CURVES,
            super::tracks::CONNECTED,
            super::tracks::TILTED,
            super::tracks::LIGHT,
            super::tracks::SIGNAL_STATE,
        ]
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(super::station_draw::MODELS.iter().map(|m| (*m).to_owned()));
        models.extend(super::carriage_draw::MODELS.iter().map(|m| (*m).to_owned()));
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        super::carriage_draw::models_baked(&*host);
        super::curve_sections::models_baked(&*host);
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        super::carriage_draw::submit_custom_geometry(host, event);
        super::structure_renderer::submit_carried_boards(host, event);
        super::curve_pick::submit_custom_geometry(host, event);
        super::section_view::submit_custom_geometry(host, event);
        super::track_preview::submit_custom_geometry(host, event);
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        super::relocate::prepare_render_buffers(event);
        super::curve_pick::prepare_render_buffers(host, event);
    }

    fn render_gui_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        super::track_preview::render_gui_post(host, event.draw);
    }

    /// A station's flag moving and an invalid signal's blink (`SignalRenderer`) are drawn every
    /// frame.
    fn animated(
        &self,
        block: create_engine::Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        (block == create_engine::Block::TrackStation
            && super::station_draw::animating(pos, entity.nbt()))
            || (block == create_engine::Block::TrackSignal && super::tracks::blinking(entity.nbt()))
    }

    fn client_reset(&self) {
        super::curve_pick::reset();
        super::curve_sections::reset();
        super::track_preview::reset();
        super::station_draw::client_reset();
        super::station_map::client_reset();
        super::relocate::client_reset();
        super::section_view::client_reset();
        super::client::reset();
        super::structure_renderer::reset();
        super::station_screen::reset();
        super::schedule_screen::reset();
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        super::station_screen::screen_render_post(host, event);
        super::schedule_screen::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_mouse_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_mouse_pressed(host, event)
    }

    fn text_boxes(&self, each: &mut dyn FnMut(&mut super::super::text_box::TextBox)) {
        super::station_screen::text_boxes(each);
        super::schedule_screen::text_boxes(each);
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_mouse_scrolled(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_mouse_scrolled(host, event)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_key_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_key_pressed(host, event)
    }

    fn screen_char_typed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_char_typed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_char_typed(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, screen: &ScreenView<'_>) {
        super::station_screen::screen_closing(host, screen);
        super::schedule_screen::screen_closing(host, screen);
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        super::trades::player_joined(host, player);
        send_level_trains(host, player);
        super::station_map::send_all(host, player);
    }

    fn player_entered_level(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        send_level_trains(host, player);
        super::station_map::send_all(host, player);
    }

    fn player_start_tracking(&self, host: &mut dyn ServerHost, player: u128, entity: u32) {
        super::tracking::started(host, player, entity);
    }

    fn player_stop_tracking(&self, host: &mut dyn ServerHost, player: u128, entity: u32) {
        super::tracking::stopped(host, player, entity);
    }
}

/// The trains of the level `player` is in, sent whole (`GlobalRailwayManager.playerLogin` sends
/// every train to a client, which then knows them in any level; here a client knows the trains
/// of its level, so a player who comes into one is sent them).
fn send_level_trains(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(dimension) = player
        .level(&*host)
        .and_then(|l| l.dimension().id(&*host).map(str::to_owned))
    else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let ids = present(lv.dim);
    let key = (lv.dim, player.uuid());
    COMING.with_borrow_mut(|c| c.insert(key, ids.into()));
    send_coming_to(&mut lv, player);
}

/// The trains in level `dim`. Logs once when they are more than its clients keep.
fn present(dim: usize) -> Vec<u32> {
    let (ids, blocks) = with_world(|w| {
        let here = || w.railway.present_in(dim);
        let blocks = here().flat_map(|t| &t.cars).map(Vec::len).sum::<usize>();
        (here().map(|t| t.id).collect::<Vec<_>>(), blocks)
    })
    .unwrap_or_default();
    if !create_engine::trains::keeps(ids.len(), blocks) && OVER.with_borrow_mut(|o| o.insert(dim)) {
        log::warn!(
            "create: {} trains of {blocks} blocks in {}: more than a client keeps, so players won't see all of them",
            ids.len(),
            level_id(dim).unwrap_or_default()
        );
    }
    ids
}

/// The most trains and blocks of trains a player who came into a level is sent in a tick. A client
/// takes only so much at once: 32 trains of 40,000 blocks in one tick disconnected it.
const TRAINS_A_TICK: usize = 64;
const BLOCKS_A_TICK: usize = 1 << 15;

/// How many of the trains in `sizes` go in one tick: always one, whatever its size.
fn in_one_tick(sizes: impl IntoIterator<Item = usize>) -> usize {
    let mut blocks = 0;
    let fits = |&(i, size): &(usize, usize)| {
        blocks += size;
        i == 0 || (i < TRAINS_A_TICK && blocks <= BLOCKS_A_TICK)
    };
    sizes.into_iter().enumerate().take_while(fits).count()
}

/// How many of `ids`, from the first, go in one tick.
fn first_of(ids: &VecDeque<u32>) -> usize {
    with_world(|w| {
        let size = |id: &u32| {
            let t = w.railway.trains.iter().find(|t| t.id == *id);
            t.map_or(0, |t| t.cars.iter().map(Vec::len).sum())
        };
        in_one_tick(ids.iter().map(size))
    })
    .unwrap_or_default()
}

/// Sends `player` the next of the trains still to come.
fn send_coming_to(lv: &mut ServerLevel<'_>, player: PlayerRef) {
    let key = (lv.dim, player.uuid());
    let Some(mut ids) = COMING.with_borrow_mut(|c| c.remove(&key)) else {
        return;
    };
    let now: Vec<u32> = ids.drain(..first_of(&ids)).collect();
    send_trains_to(lv, &[player], &now, true, false);
    if !ids.is_empty() {
        COMING.with_borrow_mut(|c| c.insert(key, ids));
    }
}

/// The level's tick ends: who is still to be sent trains of it gets the next ones.
pub(crate) fn send_coming(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let waiting: Vec<u128> = COMING.with_borrow(|c| {
        let here = c.range((dim, 0)..=(dim, u128::MAX));
        here.map(|((_, player), _)| *player).collect()
    });
    if waiting.is_empty() {
        return;
    }
    let players = lv.players();
    for uuid in waiting {
        match players.iter().find(|p| p.uuid() == uuid) {
            Some(&player) => send_coming_to(lv, player),
            None => COMING.with_borrow_mut(|c| {
                c.remove(&(dim, uuid));
            }),
        }
    }
}

/// Sends every train in the players' level, for a load that put trains back after a player
/// joined.
pub fn send_all_trains(lv: &mut ServerLevel<'_>) {
    let ids = present(lv.dim);
    send_trains(lv, &ids, true);
}

/// Tells `player`, who came to track train `id`, where it is and how it moves.
pub fn send_motion(lv: &mut ServerLevel<'_>, player: PlayerRef, id: u32) {
    let key = (lv.dim, player.uuid());
    let coming = COMING.with_borrow_mut(|c| {
        let ids = c.get_mut(&key)?;
        ids.remove(ids.iter().position(|i| *i == id)?)
    });
    send_trains_to(lv, &[player], &[id], coming.is_some(), false);
}

/// Tells `player`, who no longer tracks train `id`, that it is nowhere they see.
pub fn send_unseen(lv: &mut ServerLevel<'_>, player: PlayerRef, id: u32) {
    let (dim, tick) = (lv.dim, MOVED.get());
    let motion = with_world(|w| {
        let r = &w.railway;
        let t = r.trains.iter().find(|t| t.id == id)?;
        Some(t.motion(&r.net, tick, false, dim).unseen())
    });
    if let Some(m) = motion.flatten() {
        send_where(lv, &[player], &m);
    }
}

/// `m`'s motion, in place of one still waiting to go.
fn send_where(lv: &mut ServerLevel<'_>, players: &[PlayerRef], m: &Motion) {
    let id = m.id.to_le_bytes();
    net::send_latest_to_players(lv.host, players, TRAIN_CHANNEL, &id, &m.encode());
}

/// Sends trains `ids` as they are: with their blocks when `full`, to every player in `lv`, for
/// clients that don't know them yet; else to the players who track one of their carriages.
pub fn send_trains(lv: &mut ServerLevel<'_>, ids: &[u32], full: bool) {
    let players = lv.players();
    let all: VecDeque<u32> = ids.iter().copied().collect();
    if !full || first_of(&all) == ids.len() {
        return send_trains_to(lv, &players, ids, full, true);
    }
    // Too many for one tick.
    send_trains_to(lv, &[], ids, true, true);
    for player in players {
        let key = (lv.dim, player.uuid());
        COMING.with_borrow_mut(|c| {
            let coming = c.entry(key).or_default();
            coming.retain(|id| !ids.contains(id));
            coming.extend(ids);
        });
    }
}

fn send_trains_to(
    lv: &mut ServerLevel<'_>,
    players: &[PlayerRef],
    ids: &[u32],
    full: bool,
    to_all: bool,
) {
    if ids.is_empty() {
        return;
    }
    let tick = MOVED.get();
    let dim = lv.dim;
    let motions = with_world(|w| {
        let r = &mut w.railway;
        let mut out = Vec::new();
        for t in r.trains.iter_mut().filter(|t| ids.contains(&t.id)) {
            if !t.train.in_levels().any(|d| d == dim) {
                continue;
            }
            let full = full || t.fresh;
            if to_all && full {
                // With nobody in the level too: who comes into it is sent its trains.
                t.fresh = false;
                SENT.with_borrow_mut(|sent| {
                    let levels = sent.entry(t.id).or_default();
                    if !levels.contains(&dim) {
                        levels.push(dim);
                    }
                });
            }
            if players.is_empty() {
                continue;
            }
            let (tracking, others) = super::tracking::split(dim, t.id, players);
            if tracking.is_empty() && !full {
                continue;
            }
            let mut m = t.motion(&r.net, tick, full, dim);
            for (c, car) in m.cars.iter_mut().enumerate() {
                if let Some(car) = car {
                    car.stalled = super::actors::stalled(dim, t.id, c);
                }
            }
            if to_all {
                t.sent(tick, &m);
            }
            // Who hears of every move is told of the way as it changes.
            let way = (full || !to_all).then(|| t.way_told(&r.net, dim));
            out.push((m, way, tracking, others));
        }
        out
    })
    .unwrap_or_default();
    for (m, way, tracking, others) in motions {
        if let Some(cars) = &m.blocks {
            let names = state_names(&*lv.host, cars, &m.kinds);
            if !names.is_empty() {
                net::send_to_players(lv.host, players, STATES_CHANNEL, &names);
            }
            net::send_to_players(lv.host, &tracking, TRAIN_CHANNEL, &m.encode());
            if !others.is_empty() {
                net::send_to_players(lv.host, &others, TRAIN_CHANNEL, &m.unseen().encode());
            }
        } else {
            send_where(lv, &tracking, &m);
        }
        if let Some(way) = way {
            net::send_to_players(lv.host, &tracking, WAY_CHANNEL, &way.encode());
        }
    }
}

/// Sends the trains' ways in the level to the players who track them.
fn send_ways<'a>(lv: &mut ServerLevel<'_>, ways: impl Iterator<Item = &'a Way>) {
    let players = lv.players();
    for way in ways {
        let (tracking, _) = super::tracking::split(lv.dim, way.id, &players);
        net::send_to_players(lv.host, &tracking, WAY_CHANNEL, &way.encode());
    }
}

/// Blocks of a carriage that changed (`ContraptionBlockChangedPacket`): offsets and states, numbered
/// as the server has them.
#[derive(Debug, PartialEq)]
pub struct Changed {
    pub train: u32,
    pub car: u16,
    pub blocks: Vec<([i32; 3], u32)>,
}

impl Changed {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.train.to_le_bytes().to_vec();
        out.extend(self.car.to_le_bytes());
        for (at, state) in &self.blocks {
            out.extend(at.iter().flat_map(|v| v.to_le_bytes()));
            out.extend(state.to_le_bytes());
        }
        out
    }

    pub fn decode(d: &[u8]) -> Option<Changed> {
        let (train, rest) = d.split_first_chunk::<4>()?;
        let (car, rest) = rest.split_first_chunk::<2>()?;
        let (rows, []) = rest.as_chunks::<16>() else {
            return None;
        };
        let blocks = rows.iter().map(|row| {
            let v: [[u8; 4]; 4] = std::array::from_fn(|i| std::array::from_fn(|k| row[4 * i + k]));
            let at = [v[0], v[1], v[2]].map(i32::from_le_bytes);
            (at, u32::from_le_bytes(v[3]))
        });
        Some(Changed {
            train: u32::from_le_bytes(*train),
            car: u16::from_le_bytes(*car),
            blocks: blocks.collect(),
        })
    }
}

/// The blocks at these offsets of the carriage kept under `key` are now these states
/// (`CarriageContraptionEntity.setBlock`, in every level it is in): saved with the train, and told
/// the clients there. Its stand-ins get their new blocks and boxes in the next tick.
pub(crate) fn set_carriage_states(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    changed: &[([i32; 3], BlockState)],
) {
    let Some((train, car)) = super::carriage_of(key) else {
        return;
    };
    let blocks: Vec<([i32; 3], u32)> = changed
        .iter()
        .map(|(o, s)| (*o, super::car_id(*s)))
        .collect();
    let levels = with_world(|w| {
        let t = w.railway.trains.iter_mut().find(|t| t.id == train)?;
        let cells = t.cars.get_mut(car)?;
        for (at, state) in &blocks {
            if let Some(b) = cells.iter_mut().find(|(o, _)| o == at) {
                b.1 = *state;
            }
        }
        let mut levels: Vec<usize> = t.train.in_levels().collect();
        levels.sort_unstable();
        levels.dedup();
        Some(levels)
    });
    let (Some(levels), Ok(car)) = (levels.flatten(), u16::try_from(car)) else {
        return;
    };
    railway_data::mark_unsaved();
    let m = Changed { train, car, blocks };
    let names = state_names(&*lv.host, std::slice::from_ref(&m.blocks), &[]);
    let m = m.encode();
    for dim in levels {
        let Some(id) = level_id(dim) else { continue };
        let Some(at) = ServerLevel::new(&mut *lv.host, &id) else {
            continue;
        };
        let players = at.players();
        if !names.is_empty() {
            net::send_to_players(at.host, &players, STATES_CHANNEL, &names);
        }
        net::send_to_players(at.host, &players, BLOCKS_CHANNEL, &m);
    }
}

/// The states of `cars` and the bogeys' carried blocks (`kinds`) that are not Create's, for
/// `STATES_CHANNEL`.
fn state_names(
    host: &dyn Host,
    cars: &[Vec<([i32; 3], u32)>],
    kinds: &[create_engine::trains::BogeyKind],
) -> Vec<u8> {
    let mut seen: Vec<u32> = cars
        .iter()
        .flatten()
        .map(|(_, s)| *s)
        .chain(kinds.iter().filter_map(|k| k.block))
        .filter(|&s| s < MAX_STATES)
        .collect();
    seen.sort_unstable();
    seen.dedup();
    let mut out = Vec::new();
    for id in seen {
        let Some(text) = super::car_text(host, id) else {
            continue;
        };
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(text.len() as u16).to_le_bytes());
        out.extend_from_slice(text.as_bytes());
    }
    out
}

/// `STATES_CHANNEL`'s entries.
pub fn decode_state_names(mut d: &[u8]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    while d.len() >= 6 {
        let id = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        let n = usize::from(u16::from_le_bytes([d[4], d[5]]));
        let Some(text) = d.get(6..6 + n) else {
            break;
        };
        if id < MAX_STATES {
            out.push((id, String::from_utf8_lossy(text).into_owned()));
        }
        d = &d[6 + n..];
    }
    out
}

/// Clients forget train `id`.
pub fn send_train_clear(lv: &mut ServerLevel<'_>, id: u32) {
    let players = lv.players();
    net::send_to_players(lv.host, &players, TRAIN_CHANNEL, &id.to_le_bytes());
}

/// `/create train remove` (`Train.invalid`): train `id` goes with its carriages, their cargo and its
/// schedule. Whoever rides it gets off, its signals and its station are free at the next tick, and
/// the clients of each level it was in forget it.
pub fn remove_train(host: &mut dyn ServerHost, id: u32) {
    riding::train_removed(host, id);
    let Some(train) = with_world(|w| w.railway.remove_train(id)).flatten() else {
        return;
    };
    railway_data::mark_unsaved();
    super::actors::removed(host, id);
    let mut levels = SENT.with_borrow_mut(|sent| sent.remove(&id).unwrap_or_default());
    levels.extend(train.train.in_levels());
    levels.sort_unstable();
    levels.dedup();
    for dim in levels {
        let Some(level) = level_id(dim) else { continue };
        let Some(mut lv) = ServerLevel::new(&mut *host, &level) else {
            continue;
        };
        super::controls::disassembled(&mut lv, id);
        send_train_clear(&mut lv, id);
        super::cargo::prune(&lv);
    }
}

/// The graph as the world has it now (built again only if track changed, and then saved, as
/// the trains' tick does).
pub fn railway_ready() {
    if with_world(|w| w.ensure_railway()) == Some(true) {
        railway_data::mark_unsaved();
    }
}

/// `ControlsServerHandler.tick`, then `GlobalRailwayManager.tick`.
pub(super) fn run_trains(lv: &mut ServerLevel<'_>) {
    let loaded = railway_data::open(lv);
    let removed =
        with_world(|w| std::mem::take(&mut w.railway.removed_stations)).unwrap_or_default();
    super::station_map::stations_removed(lv, &removed);
    for station in &removed {
        super::assembly::clear_failure(station.dim, station.pos);
    }
    // A player who joined before the first overworld tick was sent an empty table and no
    // trains; tell everyone what the load put back.
    if loaded {
        super::station_map::broadcast(lv);
        send_all_trains(lv);
    }
    // The controls drive before the trains move; their HUD hears of the move after.
    super::controls::before_trains(lv);
    if !super::javas_trains::settle(lv) {
        return;
    }
    tick_trains(lv);
}

/// The trains and signals: nothing without trains unless track or a signal changed; the graph
/// is built again first if track changed. Clients are told of a train as it needs
/// (`TrainOnTrack::due`); trains found on the graph again (loaded) are sent whole; signal
/// lights only when one turns red or back.
pub(super) fn tick_trains(lv: &mut ServerLevel<'_>) {
    // `GlobalRailwayManager.tick`: the one railway ticks once, from the overworld.
    if lv.dimension != "minecraft:overworld" || with_world(|w| w.railway_idle()) != Some(false) {
        return;
    }
    // Before the schedules are asked: a train that is on the track again, or off it, in this tick.
    railway_ready();
    super::status::tell(lv.host);
    let tick = lv.game_time().max(0) as u64;
    MOVED.set(tick);
    super::tracking::trains_move();
    // What the schedules' conditions read: the day time, the stations trains stand at with a
    // redstone signal, each train's seated players.
    let day_time = lv.level.day_time(&*lv.host).unwrap_or(0);
    let standing: Vec<Place> = with_world(|w| {
        w.railway
            .trains
            .iter()
            .filter(|t| t.schedule.is_some())
            .filter_map(|t| t.train.at_station)
            .collect()
    })
    .unwrap_or_default();
    let mut powered = std::collections::HashSet::new();
    for p in standing {
        if let Some(id) = level_id(p.dim)
            && let Some(at) = ServerLevel::new(&mut *lv.host, &id)
            && at.is_loaded(p.pos)
            && at.has_neighbor_signal(p.pos)
        {
            powered.insert(p);
        }
    }
    let seated = riding::passengers(&*lv.host);
    let waiting = riding::waiting_for_chunks(lv.host);
    super::conductor::refresh(lv.host);
    let levels = with_world(|w| w.dims.len()).unwrap_or(0);
    let mut probes = Vec::new();
    for dim in 0..levels {
        if let Some(id) = level_id(dim)
            && let Some(mut at) = ServerLevel::new(&mut *lv.host, &id)
        {
            probes.extend(probe_schedules(&mut at, day_time));
        }
    }
    with_world(|w| {
        let r = &mut w.railway;
        r.day_time = day_time;
        r.powered = powered;
        for t in &mut r.trains {
            t.players = seated.get(&t.id).copied().unwrap_or(0);
            t.train.waiting = waiting.contains(&t.id);
        }
        for (id, p) in probes {
            if let Some(t) = r.trains.iter_mut().find(|t| t.id == id) {
                t.probes = p;
            }
        }
    });
    look_through_filters(lv);
    let offers = super::fuel::offer(lv);
    let mut events = EVENTS.take();
    let mut observed = Vec::new();
    let mut crashes = Vec::new();
    let mut signal_types = Vec::new();
    let mut ways: Vec<(usize, Way)> = Vec::new();
    let (due, fresh, left, lights) = with_world(|w| {
        if w.ensure_railway() || !w.railway.trains.is_empty() {
            railway_data::mark_unsaved();
        }
        w.railway
            .tick_with(&mut events, crate::api::trains::schedule::KNOWN);
        // A station's comparators read `trainPresent`.
        for p in w.railway.present_changes() {
            check_analog(w, p);
        }
        crashes = std::mem::take(&mut w.railway.crashes);
        let lights = std::mem::take(&mut w.railway.lights_changed);
        for (p, _) in lights.iter().filter(|l| l.1.is_some()) {
            check_analog(w, *p);
        }
        observed.append(&mut w.railway.observer_changes);
        signal_types = std::mem::take(&mut w.railway.signal_types_changed);
        let r = &w.railway;
        // Each train goes to the players of every level it is in.
        let mut due: Vec<(usize, u32)> = Vec::new();
        for e in events.iter() {
            if let Some(t) = r.trains.iter().find(|t| t.id == e.id)
                && t.due(&r.net, tick, e)
            {
                due.extend(t.train.in_levels().map(|d| (d, e.id)));
            }
        }
        let mut fresh: Vec<(usize, u32)> = Vec::new();
        for t in r.trains.iter().filter(|t| t.fresh) {
            fresh.extend(t.train.in_levels().map(|d| (d, t.id)));
        }
        // A level a train came into gets it whole, a level it left is told to forget it.
        let mut left: Vec<(usize, u32)> = Vec::new();
        SENT.with_borrow_mut(|sent| {
            for t in &r.trains {
                let known = sent.get(&t.id);
                if known.is_some_and(|k| {
                    t.train.in_levels().all(|d| k.contains(&d))
                        && k.iter().all(|d| t.train.in_levels().any(|x| x == *d))
                }) {
                    continue;
                }
                let mut now: Vec<usize> = t.train.in_levels().collect();
                now.sort_unstable();
                now.dedup();
                if let Some(k) = known {
                    left.extend(k.iter().filter(|d| !now.contains(d)).map(|d| (*d, t.id)));
                    fresh.extend(now.iter().filter(|d| !k.contains(d)).map(|d| (*d, t.id)));
                } else if !t.fresh {
                    fresh.extend(now.iter().map(|d| (*d, t.id)));
                }
                sent.insert(t.id, now);
            }
            if sent.len() > r.trains.len() {
                sent.retain(|id, _| r.trains.iter().any(|t| t.id == *id));
            }
        });
        for list in [&mut due, &mut fresh] {
            list.sort_unstable();
            list.dedup();
        }
        if tick.is_multiple_of(WAY_TICKS) {
            let r = &mut w.railway;
            ways.extend(r.trains.iter_mut().filter_map(|t| t.way_due(&r.net)));
        }
        (due, fresh, left, lights)
    })
    .unwrap_or_default();
    super::fuel::burn(lv, offers);
    events.clear();
    EVENTS.set(events);
    for c in &crashes {
        award_crash(lv.host, c);
    }
    CHANGES.with_borrow_mut(|c| {
        keep_last(&mut c.observers, observed, |o| o.0);
        keep_last(&mut c.lights, lights, |l| l.0);
        keep_last(&mut c.signal_types, signal_types, |p| *p);
        c.crashes.clone_from(&crashes);
    });
    let quiet = fresh.is_empty() && due.is_empty() && left.is_empty() && crashes.is_empty();
    if quiet && ways.is_empty() {
        return;
    }
    for dim in 0..levels {
        let Some(id) = level_id(dim) else {
            continue;
        };
        let Some(mut at) = ServerLevel::new(&mut *lv.host, &id) else {
            continue;
        };
        for (list, full) in [(&fresh, true), (&due, false)] {
            let ids: Vec<u32> = list.iter().filter(|t| t.0 == dim).map(|t| t.1).collect();
            if !ids.is_empty() {
                send_trains(&mut at, &ids, full);
            }
        }
        send_ways(&mut at, ways.iter().filter(|w| w.0 == dim).map(|(_, w)| w));
        for &(_, id) in left.iter().filter(|l| l.0 == dim) {
            send_train_clear(&mut at, id);
        }
        for c in crashes.iter().filter(|c| c.dim == dim) {
            send_trains(&mut at, &c.trains, false);
        }
    }
}

/// The station or signal at `p` is looked at by its comparators in its level's next tick.
fn check_analog(w: &mut create_engine::world::CreateWorld, p: Place) {
    let checks = &mut w.dims[p.dim].analog_checks;
    if !checks.contains(&p.pos) {
        checks.push(p.pos);
    }
}

/// What the railway's ticks changed in this level's blocks since its last tick.
fn apply_changes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let c = CHANGES.with_borrow_mut(|c| Changes {
        observers: take_here(&mut c.observers, |o| o.0.dim == dim),
        lights: take_here(&mut c.lights, |l| l.0.dim == dim),
        signal_types: take_here(&mut c.signal_types, |p| p.dim == dim),
        crashes: take_here(&mut c.crashes, |c| c.dim == dim),
    });
    // `TrackObserverBlockEntity.tick`: the block's `powered` follows its observer
    // (`setBlock(..., UPDATE_ALL)`).
    for (place, lit) in c.observers {
        if observer_powered(lv.block(place.pos)).is_some_and(|p| p != lit) {
            let value = if lit { "true" } else { "false" };
            lv.set_property(place.pos, "powered", value, update_all());
        }
    }
    tracks::lights_changed(lv, &c.lights);
    super::signal::set_types(lv, &c.signal_types);
    for c in &c.crashes {
        explode(lv, c);
    }
}

/// `Train.collideWithOtherTrains` after two trains met: a blast that breaks nothing where they
/// met when they came together faster than 0.2 blocks a tick (`explode`, `NONE`,
/// `min(3 × speed, 5)`).
fn explode(lv: &mut ServerLevel<'_>, c: &Crash) {
    if c.combined_speed > 0.2 {
        let radius = (3.0 * c.combined_speed).min(5.0) as f32;
        let _ = lv.level.explode(
            &mut *lv.host,
            None,
            c.at,
            radius,
            false,
            crate::platform::ExplosionInteraction::None,
            crate::platform::ExplosionSettings::default(),
        );
    }
}

/// `Train.crash`: each train's seated players but its drivers get `TRAIN_CRASH`, a driver
/// driving backwards `TRAIN_CRASH_BACKWARDS`.
fn award_crash(host: &mut dyn ServerHost, c: &Crash) {
    for (k, &train) in c.trains.iter().enumerate() {
        let drivers = super::controls::drivers(train);
        for (_, _, rider, _) in riding::riders_of(train) {
            if drivers.contains(&rider) {
                continue;
            }
            if let Some(p) = host.player(rider) {
                crate::glue::advancements::award(&mut *host, p, "train_crash");
            }
        }
        if c.backwards[k] {
            for d in drivers {
                if let Some(p) = host.player(d) {
                    crate::glue::advancements::award(&mut *host, p, "train_crash_backwards");
                }
            }
        }
    }
}

/// Whether a station's position ticks entities (`isPositionEntityTicking`), asked of the
/// station's own level (`Train.getCurrentStation` is in its dimension); a level that can't tell
/// (not the level in place) answers whether its dimension ticks and the chunk is loaded. No
/// chunk is loaded to answer, and a level that isn't there doesn't tick.
fn station_ticking(lv: &ServerLevel<'_>, s: Place) -> bool {
    let level = level_id(s.dim).and_then(|id| lv.host.level(&id));
    level.is_some_and(|l| {
        l.entity_ticking(&*lv.host, s.pos)
            .unwrap_or_else(|| crate::glue::world::ticking(s.dim) && l.is_loaded(&*lv.host, s.pos))
    })
}

/// What a train's schedule reads of the world this tick.
struct Wanted {
    id: u32,
    key: crate::api::trains::TrainKey,
    cars: usize,
    entry: usize,
    station: Option<Place>,
    station_name: String,
    conditions: Vec<((usize, usize), create_engine::schedule::Condition, u32)>,
    start: Option<create_engine::schedule::Instruction>,
    on_the_way: bool,
}

/// Asks the mod whose instruction `part` is what it does now.
fn ask_start(
    lv: &mut ServerLevel<'_>,
    want: &Wanted,
    part: &create_engine::schedule::Part,
    stations: &[crate::api::trains::Station],
    day_time: i64,
) -> Option<create_engine::schedule::Start> {
    use crate::api::trains::schedule::{Cargo, Lent, Start, StartContext, instruction_fn};
    use create_engine::schedule::Start as Does;
    let callback = instruction_fn(&part.id)?;
    let station = want
        .station
        .and_then(|s| crate::api::trains::station(s, &want.station_name));
    let data = super::saved::compound_from_bytes(&part.data);
    let server = RefCell::new(&mut *lv.host);
    let host = |f: Lent<'_>| f(&mut **server.borrow_mut());
    let ctx = StartContext {
        train_id: want.id,
        key: want.key,
        entry: want.entry,
        station: station.as_ref(),
        stations,
        day_time,
        on_the_way: want.on_the_way,
        cargo: Cargo {
            host: &host,
            cars: want.cars,
        },
    };
    // Asked with the railway hidden, as conditions are.
    let ask = || Role::Instruction.call(&*part.id, "start", || callback(&ctx, &data));
    Some(match crate::glue::world::hidden(ask)? {
        Start::Next => Does::Next,
        Start::Retry => Does::Retry,
        Start::Travel(filter) => Does::Named(filter),
        Start::TravelTo(to) => Does::To(
            // A level without a station has none to go to, whatever its name.
            (to.iter())
                .filter(|s| stations.iter().any(|known| known.dimension == s.dimension))
                .filter_map(|s| {
                    let dim = crate::glue::world::level_index(&s.dimension)?;
                    Some(Place { dim, pos: s.pos })
                })
                .collect(),
        ),
    })
}

/// `Train.tickOccupiedObservers`: the trains over a filtered observer with something in their cargo
/// its filter lets through.
fn look_through_filters(lv: &mut ServerLevel<'_>) {
    use crate::glue::items::filters;
    let asking = with_world(|w| {
        let r = &w.railway;
        let home = |id| {
            r.trains
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.level(&r.net))
        };
        let asking = r.observers_asking().into_iter();
        let asked = asking.filter_map(|(id, cars, at)| {
            let filter = w.dims.get(at.dim)?.observer_filters.get(&at.pos)?;
            Some((id, cars, home(id)?, at, filter.clone()))
        });
        asked.collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let mut passed = HashSet::new();
    for (id, cars, dim, at, filter) in asking {
        let stacks = super::cargo::stacks(&mut *lv.host, dim, id, cars);
        for s in &stacks {
            filters::ask_about(&mut *lv.host, s);
        }
        filters::ask_items(&mut *lv.host);
        let fluids = super::cargo::fluids(dim, id, cars);
        if (stacks.iter()).any(|s| filters::passes(&*lv.host, Some(&filter), s))
            || (fluids.iter()).any(|(f, _)| filters::passes_fluid(&*lv.host, Some(&filter), *f))
        {
            passed.insert((id, at));
        }
    }
    with_world(|w| w.railway.observers_passed = passed);
}

/// What the schedules' conditions about to be looked at read of the world (`Probes`): the
/// items or fluid the train carries matching a threshold's item, whether a link network is
/// powered (`hasAnyLoadedPower`), whether the station's chunk is unloaded, what a registered
/// addon condition answers (`tickCompletion`, asked with the overworld's `day_time`); and the
/// stations a package instruction may go to (none: no postbox is linked to a station here).
fn probe_schedules(
    lv: &mut ServerLevel<'_>,
    day_time: i64,
) -> Vec<(u32, create_engine::schedule::Probes)> {
    use crate::api::trains::schedule::KNOWN;
    use create_engine::schedule::{Condition, Probes};
    let dim = lv.dim;
    // What each train wants measured: its conditions (with the ticks an addon condition has
    // waited before this look) and the instruction it comes to, if that is asked first.
    let wanted: Vec<Wanted> = with_world(|w| {
        let r = &w.railway;
        r.homed_in(dim)
            .filter_map(|t| {
                let s = t.schedule.as_ref()?;
                let at = t.runtime.probes_wanted_with(s, KNOWN);
                let start = t.start_wanted(KNOWN);
                if at.is_empty() && !start {
                    return None;
                }
                let entry = s.entries.get(t.runtime.current)?;
                let fresh = t.runtime.progress.len() != entry.conditions.len();
                let conditions = at
                    .into_iter()
                    .filter_map(|(g, row)| {
                        // `probes_wanted` reads a fresh entry's groups from zero, as its tick does.
                        let time = if fresh { 0 } else { t.runtime.progress[g].1 };
                        let c = entry.conditions.get(g)?.get(row)?.clone();
                        Some(((g, row), c, time.max(0) as u32))
                    })
                    .collect();
                Some(Wanted {
                    id: t.id,
                    key: crate::api::trains::TrainKey::from_bytes(t.key.to_be_bytes()),
                    cars: t.cars.len(),
                    entry: t.runtime.current,
                    station: t.train.at_station,
                    station_name: t
                        .train
                        .at_station
                        .and_then(|p| r.stations.get(&p).cloned())
                        .unwrap_or_default(),
                    conditions,
                    start: start.then(|| entry.instruction.clone()),
                    on_the_way: t.train.nav.is_some(),
                })
            })
            .collect()
    })
    .unwrap_or_default();
    let mut out = Vec::new();
    // Listed once, for all the instructions asked.
    let stations = std::cell::OnceCell::new();
    for want in wanted {
        let Wanted {
            id,
            cars,
            station,
            ref conditions,
            ..
        } = want;
        let mut p = Probes::default();
        let needs_items = want.start.as_ref().is_some_and(|i| i.packages())
            || conditions
                .iter()
                .any(|(_, c, _)| matches!(c, Condition::ItemThreshold { .. }));
        let stacks = if needs_items {
            super::cargo::stacks(&mut *lv.host, dim, id, cars)
        } else {
            Vec::new()
        };
        for &(at, ref c, elapsed) in conditions {
            let v = match c {
                Condition::ItemThreshold {
                    stacks: full, item, ..
                } => {
                    let filter = (!item.is_empty())
                        .then(|| crate::glue::items::filter_screen::stack_of(&*lv.host, item))
                        .flatten()
                        .map(|s| crate::glue::items::filters::filter_of(&*lv.host, &s));
                    // Tested at once: "less than" would pass before the items are asked.
                    for s in &stacks {
                        crate::glue::items::filters::ask_about(&mut *lv.host, s);
                    }
                    stacks
                        .iter()
                        .filter(|s| {
                            crate::glue::items::filters::passes(&*lv.host, filter.as_ref(), s)
                        })
                        .map(|s| {
                            if *full {
                                let max = crate::glue::logistics::items::max_stack(&*lv.host, s);
                                i32::from(s.count() == max)
                            } else {
                                s.count() as i32
                            }
                        })
                        .sum()
                }
                Condition::FluidThreshold { item, .. } => {
                    let filter = (!item.is_empty())
                        .then(|| crate::glue::items::filter_screen::stack_of(&*lv.host, item))
                        .flatten()
                        .map(|s| crate::glue::items::filters::filter_of(&*lv.host, &s));
                    // Tested at once: "less than" would pass before the item is asked.
                    crate::glue::items::filters::ask_items(&mut *lv.host);
                    super::cargo::fluids(dim, id, cars)
                        .into_iter()
                        .filter(|(f, _)| {
                            crate::glue::items::filters::passes_fluid(
                                &*lv.host,
                                filter.as_ref(),
                                *f,
                            )
                        })
                        .fold(0i32, |n, (_, amount)| n.wrapping_add(amount as i32))
                }
                Condition::RedstoneLink { freq, .. } => {
                    let name = |b: &Vec<u8>| {
                        if b.is_empty() {
                            return String::new();
                        }
                        let s = crate::glue::items::filter_screen::stack_of(&*lv.host, b);
                        crate::glue::redstone::frequency_key(&*lv.host, s.as_ref())
                    };
                    let key = (name(&freq[0]), name(&freq[1]));
                    with_world(|w| w.dims[dim].links.any_power(&key)).map_or(0, i32::from)
                }
                Condition::Unloaded => station.map_or(0, |s| i32::from(!station_ticking(lv, s))),
                Condition::Addon(part) => {
                    let Some(callback) = crate::api::trains::schedule::condition_fn(&part.id)
                    else {
                        // Not registered: the tick pauses the train before it waits.
                        continue;
                    };
                    // As `Unloaded` reads it: an answer whenever the train is at a station.
                    let ticking = station.map(|s| station_ticking(lv, s));
                    let station_view =
                        station.and_then(|s| crate::api::trains::station(s, &want.station_name));
                    let data = super::saved::compound_from_bytes(&part.data);
                    let server = RefCell::new(&mut *lv.host);
                    let host = |f: crate::api::trains::schedule::Lent<'_>| {
                        f(&mut **server.borrow_mut());
                    };
                    let ctx = crate::api::trains::schedule::ConditionContext {
                        train_id: id,
                        key: want.key,
                        entry: want.entry,
                        station: station_view.as_ref(),
                        day_time,
                        elapsed_ticks: elapsed,
                        station_entity_ticking: ticking,
                        cargo: crate::api::trains::schedule::Cargo { host: &host, cars },
                    };
                    // Asked with the railway hidden: a read of `create::api::trains` from the
                    // callback answers `None`, never this tick's half-measured state. What it asks
                    // of the cargo may call another mod's storage, which must find Create free.
                    let asked = crate::glue::world::hidden(|| {
                        Role::Condition.call(&*part.id, "condition", || callback(&ctx, &data))
                    });
                    let Some(wait) = asked else {
                        continue;
                    };
                    match wait {
                        crate::api::trains::schedule::Wait::Pending => {
                            create_engine::schedule::WAIT_PENDING
                        }
                        crate::api::trains::schedule::Wait::Complete => {
                            create_engine::schedule::WAIT_COMPLETE
                        }
                    }
                }
                _ => 0,
            };
            p.measures.push((at, v));
        }
        if let Some(create_engine::schedule::Instruction::Addon(part)) = &want.start {
            let stations =
                stations.get_or_init(|| crate::api::trains::stations().unwrap_or_default());
            p.start = ask_start(lv, &want, part, stations, day_time);
        } else if let Some(instruction) = &want.start {
            // The stations whose postboxes (`GlobalPackagePort`) take the packages aboard, or
            // hold packages to fetch; the first package aboard decides what a delivery with none
            // does.
            let first = stacks.iter().find(|s| {
                create_engine::package::is_package(&crate::glue::packages::body::item_id(
                    &*lv.host, s,
                ))
            });
            let first = first.map(crate::glue::packages::body::address);
            let fetch = match &instruction {
                create_engine::schedule::Instruction::FetchPackages(f) => Some(f.as_str()),
                _ => None,
            };
            let stations = crate::glue::packages::package_stations(lv, fetch, &stacks);
            let stations = with_world(|w| w.railway.stations_of(id, stations)).unwrap_or_default();
            p.packages = Some((stations, first));
        }
        out.push((id, p));
    }
    out
}

/// A track observer's `powered`, None for any other block.
fn observer_powered(state: u32) -> Option<bool> {
    with_world(|w| {
        let (b, info) = w.table.get(state)?;
        (b == Block::TrackObserver).then_some(info.powered)
    })
    .flatten()
}

/// `click` on a track observer's filter slot (`ValueSettingsInputHandler.onBlockActivated`),
/// which any face reaches.
fn on_filter_slot(
    host: &dyn Host,
    player: PlayerRef,
    click: &BlockClick<'_>,
) -> create_engine::board::FilterClick {
    use create_engine::board::{FilterClick, filter_click};
    let at = crate::glue::aim(host, player, click);
    if at.is_some() && click.hit.face != [0, 1, 0]
        || !crate::glue::interaction::values::may_use_value_box(host, player)
    {
        return FilterClick::Miss;
    }
    let held = click.stack.map(|s| s.item().name(host));
    filter_click(
        Some([0.5, 15.5 / 16.0, 0.5]),
        at,
        crate::glue::items::wrench::engine_held(held.as_deref()),
    )
}

/// A track observer's part: the click on its filter slot.
struct Observer;

#[crate::platform::sunrise_part]
impl BlockPart for Observer {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => use_observer(host, event.click),
            crate::platform::HostSide::Client(_) => None,
        }
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => use_observer(host, event.click),
            crate::platform::HostSide::Client(_) => None,
        }
    }

    /// `TrackObserverBlock.isSignalSource`: always.
    fn is_signal_source(&self, _level: &dyn LevelHost, event: &mut IsSignalSourceEvent) {
        event.source = true;
    }

    /// `TrackObserverBlock.getSignal`: 15 while powered, to every side (no direct signal).
    fn block_signal(&self, level: &dyn LevelHost, event: &mut BlockSignalEvent) {
        let powered = level
            .state_string(event.state)
            .is_some_and(|s| s.contains("powered=true"));
        if !event.direct && powered {
            event.signal = 15;
        }
    }
}

/// A click on a track observer: on its filter slot
/// (`TrackObserverBlockEntity.createFilter`: on top, 15.5 px up; `FilteringBehaviour
/// .onShortInteract` through `ValueSettingsInputHandler`) the held stack becomes its cargo filter
/// (a filter item taken from the hand, the one it held given back), an empty hand clears it
/// (`onFilterChanged` → `setFilterAndNotify`).
pub(in crate::glue) fn use_observer(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    use crate::glue::items::filters;
    use create_engine::board::FilterClick;
    let player = crate::glue::clicker(&*host, click)?;
    match on_filter_slot(&*host, player, click) {
        FilterClick::Miss => return None,
        FilterClick::Keep => return Some(InteractionResult::Success),
        FilterClick::Set => {}
    }
    let pos = click.pos;
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let set = filters::swap_filter(&mut lv, player, click.hand, pos, |lv, filter| {
        let dim = lv.dim;
        let old = with_world(|w| {
            let d = &mut w.dims[dim];
            w.railway
                .set_observer_filtered(Place { dim, pos }, filter.is_some());
            match filter {
                Some(f) => d.observer_filters.insert(pos, f),
                None => d.observer_filters.remove(&pos),
            }
        })
        .flatten();
        crate::glue::logistics::show_held_filter(lv, pos);
        persist::mark_pos_unsaved(dim, pos);
        old
    });
    Some(if set {
        InteractionResult::Success
    } else {
        InteractionResult::Fail
    })
}

/// `TrackBlockEntity.read`, then `validateConnections`: the curves its data lists are kept by the
/// one rule for them ([`tracks::keep_curve`]). A track loaded with its chunk, or changed by
/// `/data`, draws those and no others; one that isn't kept, or one the railway had and it no
/// longer lists, goes and its column is written again. A track that was `placed` adds them.
/// A printed track's copy of a curve drawn from the other end (`Primary` false) joins it there.
fn load_track(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: create_engine::Block,
    tag: &Compound,
    placed: bool,
) {
    if block != create_engine::Block::Track {
        return;
    }
    let dim = lv.dim;
    let listed = tag.get(&CONNECTIONS.into());
    let mut left = Vec::new();
    let mut curves = Vec::new();
    let mut joined = Vec::new();
    let lists: Vec<_> = saved::curves_of(listed)
        .into_iter()
        .map(|c| c.read_at(pos))
        .collect();
    let unsure = if placed {
        Vec::new()
    } else {
        tracks::drawn_unlisted(lv, pos, &lists)
    };
    let ends = |c: &create_engine::track_curves::Saved| [(c.from, c.axes[0]), (c.to, c.axes[1])];
    for c in lists {
        if tracks::keep_curve(lv, ends(&c), Some(true), placed) {
            curves.push(c);
        } else {
            left.push(c.to);
        }
    }
    let ask: Vec<_> = unsure.iter().map(|c| (c.from, c.to)).collect();
    curves.extend(unsure);
    // A curve printed from its other end: that track holds it once both are there.
    for c in saved::secondaries_of(listed)
        .into_iter()
        .map(|c| c.read_at(pos))
    {
        if tracks::keep_curve(lv, ends(&c), Some(true), placed) {
            joined.push(c.to);
            curves.push(c.secondary());
        }
    }
    let bound = match (
        tag.get(&BOUND_LOCATION.into()),
        tag.get(&BOUND_DIMENSION.into()),
    ) {
        (Some(Tag::IntArray(at)), Some(Tag::String(id))) => at
            .as_chunks::<3>()
            .0
            .first()
            .and_then(|at_pos| Some((*at_pos, level_index(&id.to_string_lossy())?))),
        _ => None,
    };
    with_world(|w| {
        let have = &mut w.dims[dim].track_curves;
        if placed {
            for c in curves {
                have.add(c);
            }
        } else {
            left.extend(have.load(pos, curves));
            have.unsure.extend(ask.iter().copied());
        }
        for from in joined {
            w.mark_unsaved(dim, from);
        }
        if !placed && !left.is_empty() {
            w.mark_unsaved(dim, pos);
            for to in left {
                w.mark_unsaved(dim, to);
            }
        }
        if let Some((to_pos, to)) = bound {
            w.railway.set_portal(
                Place { dim, pos },
                Some(Place {
                    dim: to,
                    pos: to_pos,
                }),
            );
        }
    });
    if !ask.is_empty() {
        tracks::validate(lv, vec![pos]);
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_STATES, decode_state_names};

    #[test]
    fn state_names_read_back() {
        let mut d = Vec::new();
        for (id, text) in [(3u32, "minecraft:oak_planks"), (7, "minecraft:stone")] {
            d.extend_from_slice(&id.to_le_bytes());
            d.extend_from_slice(&(text.len() as u16).to_le_bytes());
            d.extend_from_slice(text.as_bytes());
        }
        assert_eq!(
            decode_state_names(&d),
            vec![
                (3, "minecraft:oak_planks".to_owned()),
                (7, "minecraft:stone".to_owned())
            ]
        );
    }

    #[test]
    fn states_numbered_over_the_limit_are_not_kept() {
        let mut d = Vec::new();
        for id in (0..3 * MAX_STATES).chain([u32::MAX]) {
            d.extend_from_slice(&id.to_le_bytes());
            d.extend_from_slice(&1u16.to_le_bytes());
            d.push(b's');
        }
        let ids: Vec<u32> = decode_state_names(&d).into_iter().map(|s| s.0).collect();
        assert!(ids == (0..MAX_STATES).collect::<Vec<_>>());
    }

    #[test]
    fn a_fluid_condition_reads_every_tank_of_the_train() {
        use super::super::cargo;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::glue::contraptions::actors;
        use crate::glue::fluids::item_tanks::tests::{CANISTER, filled, know, register};
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::{Compound, Identifier, ItemStack, Tag};
        use create_engine::network::Place;
        use create_engine::schedule::{Condition, Entry, Op, Schedule, State};
        use create_engine::tank::{Codes, Fluid};
        use create_engine::track::TrackShape;
        use create_engine::trains::{Train, TrainOnTrack};

        isolated_assembly(
            "glue::trains::railway::tests::a_fluid_condition_reads_every_tank_of_the_train",
            || {
                let (mut s, mut world) = TestServer::with_extra_states_and_items(
                    &[],
                    &[CANISTER, "create:attribute_filter"],
                    register,
                );
                know(&mut s);
                let buckets = ["minecraft:water_bucket", "minecraft:lava_bucket"]
                    .map(|b| Identifier::parse(b).unwrap());
                let held = |id: &Identifier| {
                    let key = (&s as &dyn crate::platform::Host).item_key(id).unwrap();
                    Tag::Compound(ItemStack::of(key).to_nbt(&s).unwrap())
                        .to_network_bytes()
                        .unwrap()
                };
                let of_lava = |n, amount| {
                    let stack = filled(&s, CANISTER, n, "minecraft:lava", amount);
                    Tag::Compound(stack.to_nbt(&s).unwrap())
                };
                let canister = of_lava(1, 1000).to_network_bytes().unwrap();
                let items = [
                    Vec::new(),
                    held(&buckets[0]),
                    held(&buckets[1]),
                    canister.clone(),
                ];
                let attribute = crate::glue::items::filters::tests::holding(&s, "minecraft:lava");
                let attribute = Tag::Compound(attribute.to_nbt(&s).unwrap());
                let attribute = attribute.to_network_bytes().unwrap();
                let Tag::Compound(mut cargo_slot) = of_lava(3, 2000) else {
                    unreachable!()
                };
                cargo_slot.insert("Slot".into(), Tag::Int(0));
                for x in 0..9 {
                    let pos = [x, 64, 0];
                    world
                        .railway
                        .set_track(Place { dim: 0, pos }, TrackShape::Xo);
                }
                world.ensure_railway();
                let on = [4, 64, 0];
                let train = Train::on_bogeys(
                    &world.railway.net,
                    &[Place { dim: 0, pos: on }],
                    [1.0, 0.0, 0.0],
                )
                .unwrap();
                let mut train = TrainOnTrack::new(3, train);
                train.cars = vec![Vec::new(); 2];
                train.schedule = Some(Schedule {
                    entries: vec![Entry::station(
                        "A",
                        items
                            .into_iter()
                            .map(|item| {
                                vec![Condition::FluidThreshold {
                                    op: Op::Greater,
                                    threshold: 4,
                                    item,
                                }]
                            })
                            .chain([vec![Condition::ItemThreshold {
                                op: Op::Greater,
                                threshold: 4,
                                item: attribute,
                                stacks: false,
                            }]])
                            .collect(),
                    )],
                    cyclic: true,
                    saved_progress: 0,
                });
                train.runtime.state = State::PostTransit;
                train.runtime.progress = vec![(0, 0); 5];
                world.railway.trains.push(train);
                with_test_world(world, || {
                    let mut lv = s.level();
                    let carried = [
                        (0, Fluid::Water, 3000),
                        (1, Fluid::Water, 1500),
                        (1, Fluid::Lava, 250),
                    ];
                    for car in 0..2 {
                        let mut tanks: Vec<Tag> = carried
                            .iter()
                            .filter(|c| c.0 == car)
                            .enumerate()
                            .map(|(i, &(_, fluid, amount))| {
                                let code = Codes::default().code(Some(fluid));
                                let tank = Tag::IntArray(vec![1, 1, 1, code, amount]);
                                let held = Compound::from([("tank".into(), tank)]);
                                Tag::Compound(Compound::from([
                                    ("pos".into(), Tag::IntArray(vec![0, i as i32, 0])),
                                    ("items".into(), Tag::List(Vec::new())),
                                    ("held".into(), Tag::Compound(held)),
                                ]))
                            })
                            .collect();
                        if car == 1 {
                            tanks.push(Tag::Compound(Compound::from([
                                ("pos".into(), Tag::IntArray(vec![0, 5, 0])),
                                (
                                    "items".into(),
                                    Tag::List(vec![Tag::Compound(cargo_slot.clone())]),
                                ),
                            ])));
                        }
                        actors::storage_from_nbt(&lv, cargo::key(3, car), Some(&Tag::List(tanks)));
                    }
                    let probes = probe_schedules(&mut lv, 0);
                    assert_eq!(
                        probes[0].1.measures,
                        [
                            ((0, 0), 4750),
                            ((1, 0), 4500),
                            ((2, 0), 250),
                            ((3, 0), 250),
                            ((4, 0), 3),
                        ],
                        "any fluid, water, lava, what a canister holds, canisters of lava"
                    );
                    with_world(|w| w.railway.trains.clear());
                });
            },
        );
    }

    const OVERWORLD: &str = "minecraft:overworld";
    const NETHER: &str = "minecraft:the_nether";

    /// `Level.tick` of the overworld runs the railway in every tick of vanilla's server; the
    /// game leaves a level with nobody in it and nothing force-loaded out.
    #[test]
    fn trains_move_once_in_every_server_tick_whatever_levels_tick() {
        use super::super::railway_data::tests::{front, straight};
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        isolated_assembly(
            "glue::trains::railway::tests::trains_move_once_in_every_server_tick_whatever_levels_tick",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.nether = true;
                s.unloaded.extend((-3..3).map(|x| [x, 0]));
                with_test_world(world, || {
                    straight(0.5);
                    let x = || with_world(|w| front(w)[0]).unwrap();
                    let mut move_in = |running, levels: &[&str]| {
                        let at = x();
                        s.server_tick(running, levels);
                        x() - at
                    };
                    let first = move_in(true, &[OVERWORLD]);
                    let mut last = move_in(true, &[OVERWORLD]);
                    let slower = first - last;
                    assert!(last > 0.4 && slower > 0.0, "{first}, {last}");
                    for (running, levels) in [
                        (true, &[OVERWORLD, NETHER][..]),
                        (true, &[NETHER]),
                        (true, &[NETHER]),
                        (true, &[]),
                        (false, &[OVERWORLD]),
                        (false, &[NETHER]),
                        (false, &[]),
                        (true, &[OVERWORLD]),
                    ] {
                        let moved = move_in(running, levels);
                        assert!(
                            (moved - (last - slower)).abs() < 1e-5,
                            "{moved} after {last}: running {running}, {levels:?}"
                        );
                        last = moved;
                    }
                });
            },
        );
    }

    #[test]
    fn who_comes_to_a_train_with_no_way_is_told_it_has_none() {
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::super::tracking;
        use super::WAY_CHANNEL;
        use crate::glue::world::with_test_world;
        use create_engine::network::Place;
        use create_engine::track::TrackShape;
        use create_engine::trains::{Train, TrainOnTrack, Way};
        isolated_assembly(
            "glue::trains::railway::tests::who_comes_to_a_train_with_no_way_is_told_it_has_none",
            || {
                let (mut s, mut world) = TestServer::with_create(&[], &[]);
                let at = |x| Place {
                    dim: 0,
                    pos: [x, 64, 0],
                };
                (0..9).for_each(|x| world.railway.set_track(at(x), TrackShape::Xo));
                world.ensure_railway();
                let train = Train::on_bogeys(&world.railway.net, &[at(4)], [1.0, 0.0, 0.0]);
                (world.railway.trains).push(TrainOnTrack::new(3, train.unwrap()));
                s.join(1);
                with_test_world(world, || {
                    s.online = vec![1];
                    s.server_tick(true, &[OVERWORLD]);
                    s.sent.clear();
                    tracking::came(&mut s, 1, (0, 3), 10);
                });
                let ways: Vec<_> = (s.sent.iter().filter(|m| m.1 == WAY_CHANNEL))
                    .map(|m| Way::decode(&m.2).unwrap())
                    .collect();
                assert_eq!(ways.len(), 1);
                assert!(ways[0].is_none() && ways[0].id == 3);
            },
        );
    }

    /// How often player 1 is sent a train whole, in a world that runs a few ticks before and after `act`.
    fn times_sent_whole(
        test: &str,
        online_before: bool,
        act: fn(&mut super::super::test_server::TestServer),
    ) {
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::trains::Motion;
        isolated_assembly(&format!("glue::trains::railway::tests::{test}"), || {
            let (mut s, world) = TestServer::with_create(&[], &[]);
            with_test_world(world, || {
                s.join(1);
                s.online = if online_before { vec![1] } else { vec![] };
                s.unloaded.extend((-3..3).map(|x| [x, 0]));
                let ticks = |s: &mut TestServer| {
                    for _ in 0..3 {
                        s.server_tick(true, &[OVERWORLD]);
                    }
                };
                ticks(&mut s);
                act(&mut s);
                ticks(&mut s);
                let whole = (s.sent.iter().filter(|m| m.1 == super::TRAIN_CHANNEL))
                    .filter(|m| Motion::decode(&m.2).unwrap().blocks.is_some())
                    .count();
                assert_eq!(whole, 1);
            });
        });
    }

    #[test]
    fn the_first_player_after_a_start_is_sent_a_train_once() {
        times_sent_whole(
            "the_first_player_after_a_start_is_sent_a_train_once",
            false,
            |s| {
                use crate::glue::subsystem::Subsystem as _;
                use crate::platform::prelude::PlayersHost as _;
                super::super::railway_data::tests::straight(0.5);
                for _ in 0..3 {
                    s.server_tick(true, &[OVERWORLD]);
                }
                s.online = vec![1];
                let player = s.player(1).unwrap();
                super::Trains.player_joined(s, player);
            },
        );
    }

    #[test]
    fn a_tick_s_trains_are_bounded_and_never_none() {
        use super::{BLOCKS_A_TICK, TRAINS_A_TICK, in_one_tick};
        assert_eq!(in_one_tick([]), 0);
        assert_eq!(in_one_tick([10; 3]), 3);
        assert_eq!(in_one_tick([1; 200]), TRAINS_A_TICK);
        assert_eq!(in_one_tick([BLOCKS_A_TICK * 3, 1]), 1);
        assert_eq!(in_one_tick([BLOCKS_A_TICK / 2; 5]), 2);
    }

    /// A player who comes into a level of many trains is sent each once, over several ticks, and
    /// one they come to track at once.
    #[test]
    fn many_trains_come_over_several_ticks() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::{TRAINS_A_TICK, send_coming, send_level_trains, send_motion};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::trains::Motion;
        isolated_assembly(
            "glue::trains::railway::tests::many_trains_come_over_several_ticks",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.join(1);
                s.online = vec![1];
                with_test_world(world, || {
                    const TRAINS: usize = 2 * TRAINS_A_TICK + 5;
                    let ids: Vec<u32> = (0..TRAINS).map(|_| straight(0.0)).collect();
                    let present = with_world(|w| w.railway.present_in(0).count());
                    assert_eq!(present, Some(TRAINS));
                    let whole = |s: &mut TestServer| -> Vec<u32> {
                        std::mem::take(&mut s.sent)
                            .iter()
                            .filter(|m| m.1 == super::TRAIN_CHANNEL)
                            .map(|m| Motion::decode(&m.2).unwrap())
                            .filter(|m| m.blocks.is_some())
                            .map(|m| m.id)
                            .collect()
                    };
                    let player = crate::glue::player_of(&s, 1).unwrap();
                    send_level_trains(&mut s, player);
                    let mut all = whole(&mut s);
                    assert_eq!(all.len(), TRAINS_A_TICK);
                    send_motion(&mut s.level(), player, ids[TRAINS - 1]);
                    let tracked = whole(&mut s);
                    assert_eq!(tracked, [ids[TRAINS - 1]]);
                    all.extend(tracked);
                    send_coming(&mut s.level());
                    let next = whole(&mut s);
                    assert_eq!(next.len(), TRAINS_A_TICK);
                    all.extend(next);
                    send_coming(&mut s.level());
                    all.extend(whole(&mut s));
                    send_coming(&mut s.level());
                    assert!(whole(&mut s).is_empty());
                    let mut want = ids.clone();
                    want.sort_unstable();
                    all.sort_unstable();
                    assert_eq!(all, want);
                });
            },
        );
    }

    #[test]
    fn a_train_assembled_is_sent_once() {
        times_sent_whole("a_train_assembled_is_sent_once", true, |s| {
            let id = super::super::railway_data::tests::straight(0.0);
            super::send_trains(&mut s.level(), &[id], true);
        });
    }

    #[test]
    fn a_train_found_on_the_track_is_sent_once() {
        times_sent_whole("a_train_found_on_the_track_is_sent_once", true, |_| {
            super::super::railway_data::tests::straight(0.0);
        });
    }

    #[test]
    fn only_players_who_track_a_carriage_hear_how_the_train_moves() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::super::tracking;
        use super::{TRAIN_CHANNEL, Trains};
        use crate::glue::subsystem::Subsystem as _;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::trains::{MOTION_UPDATE_TICKS, Motion};
        isolated_assembly(
            "glue::trains::railway::tests::only_players_who_track_a_carriage_hear_how_the_train_moves",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.join(1);
                s.join(2);
                s.online = vec![1, 2];
                s.unloaded.extend((-3..3).map(|x| [x, 0]));
                with_test_world(world, || {
                    straight(0.5);
                    let id = with_world(|w| w.railway.trains[0].id).unwrap();
                    let told = |s: &mut TestServer| -> Vec<(u128, bool, bool)> {
                        std::mem::take(&mut s.sent)
                            .into_iter()
                            .filter(|m| m.1 == TRAIN_CHANNEL)
                            .map(|(player, _, data)| {
                                let m = Motion::decode(&data).unwrap();
                                (player, m.blocks.is_some(), m.cars[0].is_some())
                            })
                            .collect()
                    };
                    s.server_tick(true, &[OVERWORLD]);
                    let first = told(&mut s);
                    assert!(
                        first.iter().all(|m| (m.1, m.2) == (true, false)),
                        "{first:?}"
                    );
                    assert!([1, 2].iter().all(|p| first.iter().any(|m| m.0 == *p)));
                    for _ in 0..4 {
                        s.server_tick(true, &[OVERWORLD]);
                    }
                    assert_eq!(told(&mut s), [], "nobody has a carriage");
                    tracking::came(&mut s, 1, (0, id), 10);
                    tracking::came(&mut s, 1, (0, id), 11);
                    assert_eq!(told(&mut s), [(1, false, true)], "at once, and once");
                    let ticks = 4 * MOTION_UPDATE_TICKS as usize;
                    for _ in 0..ticks {
                        s.server_tick(true, &[OVERWORLD]);
                    }
                    let heard = told(&mut s);
                    assert!((3..=6).contains(&heard.len()), "{}", heard.len());
                    assert!(heard.iter().all(|m| *m == (1, false, true)), "{heard:?}");
                    Trains.player_stop_tracking(&mut s, 1, 10);
                    assert_eq!(told(&mut s), [], "the other carriage is still there");
                    Trains.player_stop_tracking(&mut s, 1, 11);
                    assert_eq!(told(&mut s), [(1, false, false)]);
                    s.server_tick(true, &[OVERWORLD]);
                    assert_eq!(told(&mut s), []);
                });
            },
        );
    }

    /// The block is written in its own level's tick: only the level in place takes writes.
    #[test]
    fn an_observer_of_a_level_that_does_not_tick_lights_when_it_does() {
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::network::Place;
        const DARK: &str = "create:track_observer[powered=false,waterlogged=false]";
        const LIT: &str = "create:track_observer[powered=true,waterlogged=false]";
        isolated_assembly(
            "glue::trains::railway::tests::an_observer_of_a_level_that_does_not_tick_lights_when_it_does",
            || {
                let (mut s, world) = TestServer::with_create(&[(DARK, 0), (LIT, 1)], &[]);
                s.nether = true;
                let pos = [3, 64, 1];
                s.place(pos, DARK);
                let lit = s.state(LIT);
                with_test_world(world, || {
                    for (dim, idle, own) in [(0, NETHER, OVERWORLD), (1, OVERWORLD, NETHER)] {
                        s.place(pos, DARK);
                        with_world(|w| w.railway.observer_changes.push((Place { dim, pos }, true)));
                        s.server_tick(true, &[idle]);
                        assert_ne!(s.blocks[&pos], lit, "{idle} ticks");
                        s.server_tick(true, &[own]);
                        assert_eq!(s.blocks[&pos], lit, "{own} ticks");
                    }
                });
            },
        );
    }

    #[test]
    fn a_filtered_observer_looks_through_a_train_s_cargo() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::contraptions::actors::lend_storage;
        use crate::glue::items::filters::filter_of;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::network::Place;
        isolated_assembly(
            "glue::trains::railway::tests::a_filtered_observer_looks_through_a_train_s_cargo",
            || {
                let (mut s, world) =
                    TestServer::with_create(&[], &["minecraft:coal", "minecraft:stick"]);
                with_test_world(world, || {
                    let at = Place {
                        dim: 0,
                        pos: [-20, 64, 1],
                    };
                    let filter = filter_of(&s, &s.stack("minecraft:coal", 1));
                    with_world(|w| {
                        w.railway.add_observer(at, false);
                        w.railway.set_observer_filtered(at, true);
                        w.dims[0].observer_filters.insert(at.pos, filter);
                    });
                    let id = straight(0.1);
                    with_world(|w| w.railway.tick(&mut Vec::new()));
                    let mut sees = |item| {
                        let held = vec![Some(s.stack(item, 3))].into();
                        let key = crate::glue::trains::cargo_key(id, 0);
                        lend_storage(0, key, vec![([0, 1, 0], held)]);
                        super::tick_trains(&mut s.level());
                        with_world(|w| w.railway.observers_passed.contains(&(id, at))).unwrap()
                    };
                    assert!(sees("minecraft:coal"));
                    assert!(!sees("minecraft:stick"));
                });
            },
        );
    }

    #[test]
    fn a_station_of_a_level_that_does_not_tick_is_unloaded() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::network::Place;
        use create_engine::schedule::{Condition, Entry, Schedule, State};
        isolated_assembly(
            "glue::trains::railway::tests::a_station_of_a_level_that_does_not_tick_is_unloaded",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.nether = true;
                with_test_world(world, || {
                    straight(0.0);
                    with_world(|w| {
                        let pos = [0, 64, 1];
                        let t = &mut w.railway.trains[0];
                        t.train.at_station = Some(Place { dim: 0, pos });
                        t.schedule = Some(Schedule {
                            entries: vec![Entry::station("A", vec![vec![Condition::Unloaded]])],
                            cyclic: true,
                            saved_progress: 0,
                        });
                        t.runtime.state = State::PostTransit;
                        t.runtime.progress = vec![(0, 0)];
                    });
                    let mut unloaded = |parked| {
                        s.parked = parked;
                        probe_schedules(&mut s.level(), 0)[0].1.measures[0].1
                    };
                    crate::glue::world::begin_tick();
                    crate::glue::world::note_ticked(0);
                    assert_eq!(unloaded(false), 0);
                    assert_eq!(unloaded(true), 0, "parked after its tick");
                    crate::glue::world::begin_tick();
                    crate::glue::world::begin_tick();
                    assert_eq!(unloaded(true), 1, "no tick for two");
                });
            },
        );
    }

    /// What a registered schedule condition of these tests was asked, and how it answers: a
    /// `Data` compound's `Answer` of 1 completes, else it answers [`ANSWER`].
    mod watched {
        use crate::api::trains::schedule::{ConditionContext, Wait};
        use crate::api::trains::{Station, TrainKey};
        use crate::platform::{Compound, Tag};
        use std::cell::{Cell, RefCell};

        #[derive(Clone, Debug, PartialEq)]
        pub(super) struct Seen {
            pub train_id: u32,
            pub key: TrainKey,
            pub entry: usize,
            pub station: Option<Station>,
            pub day_time: i64,
            pub elapsed: u32,
            pub ticking: Option<bool>,
            pub data: Compound,
            /// `create::api::trains` answered the callback.
            pub read_railway: bool,
        }

        thread_local! {
            pub(super) static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
            pub(super) static ANSWER: Cell<Wait> = const { Cell::new(Wait::Pending) };
        }

        pub(super) fn watch(ctx: &ConditionContext<'_>, data: &Compound) -> Wait {
            let read_railway = crate::api::trains::trains().is_some()
                || crate::api::trains::stations().is_some()
                || crate::api::trains::schedule::entries(ctx.train_id).is_some();
            SEEN.with_borrow_mut(|s| {
                s.push(Seen {
                    train_id: ctx.train_id,
                    key: ctx.key,
                    entry: ctx.entry,
                    station: ctx.station.cloned(),
                    day_time: ctx.day_time,
                    elapsed: ctx.elapsed_ticks,
                    ticking: ctx.station_entity_ticking,
                    data: data.clone(),
                    read_railway,
                });
            });
            match data.get(&"Answer".into()) {
                Some(Tag::Int(1)) => Wait::Complete,
                _ => ANSWER.get(),
            }
        }

        pub(super) fn data(answer: i32) -> Vec<u8> {
            let data = Compound::from([
                ("Answer".into(), Tag::Int(answer)),
                ("Label".into(), Tag::String("platform 2".into())),
            ]);
            crate::glue::trains::saved::compound_to_bytes(&data)
        }

        pub(super) fn seen() -> Vec<Seen> {
            SEEN.with_borrow(Vec::clone)
        }
    }

    /// `ScheduleWaitCondition.tickCompletion` of a registered addon condition: it is asked with
    /// the train, its durable key, the entry, the station it stands at, the day time, the ticks
    /// it has waited and whether the station ticks, and its own `Data`; its answers are the
    /// measures the tick reads. An unregistered condition is asked nothing.
    #[test]
    fn a_registered_schedule_condition_is_asked_with_its_train_station_and_data() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::api::trains::schedule::register_condition;
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::Tag;
        use create_engine::network::Place;
        use create_engine::schedule::{
            Condition, Entry, Instruction, Part, Schedule, State, WAIT_COMPLETE, WAIT_PENDING,
        };
        isolated_assembly(
            "glue::trains::railway::tests::a_registered_schedule_condition_is_asked_with_its_train_station_and_data",
            || {
                register_condition("probe_test:watch", watched::watch).unwrap();
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    let pos = [0, 64, 1];
                    let station = Place { dim: 0, pos };
                    let watch = |answer| {
                        Condition::Addon(Part::new("probe_test:watch", watched::data(answer)))
                    };
                    let key = with_world(|w| {
                        w.railway.stations.insert(station, "Alpha".into());
                        let t = &mut w.railway.trains[0];
                        t.train.at_station = Some(station);
                        t.schedule = Some(Schedule {
                            entries: vec![
                                Entry {
                                    instruction: Instruction::Rename("Express".into()),
                                    conditions: Vec::new(),
                                },
                                Entry::station(
                                    "Alpha",
                                    vec![vec![watch(0)], vec![watch(1)], vec![watch(0)]],
                                ),
                            ],
                            cyclic: true,
                            saved_progress: 0,
                        });
                        t.runtime.current = 1;
                        t.runtime.state = State::PostTransit;
                        t.runtime.progress = vec![(0, 12), (0, 0), (0, 3)];
                        t.key
                    })
                    .unwrap();
                    // Outside the callback the railway reads, so a read inside one that answers
                    // `None` shows the railway held.
                    crate::glue::trains::mark_railway_loaded();
                    assert!(crate::api::trains::trains().is_some());
                    assert!(crate::api::trains::stations().is_some());
                    assert!(crate::api::trains::schedule::entries(id).is_some());
                    let probes = probe_schedules(&mut s.level(), 13_000);
                    assert_eq!(probes.len(), 1);
                    assert_eq!(probes[0].0, id);
                    assert_eq!(
                        probes[0].1.measures,
                        [
                            ((0, 0), WAIT_PENDING),
                            ((1, 0), WAIT_COMPLETE),
                            ((2, 0), WAIT_PENDING)
                        ]
                    );
                    let seen = watched::seen();
                    assert_eq!(seen.len(), 3);
                    let first = &seen[0];
                    assert_eq!(first.train_id, id);
                    assert_eq!(first.key.as_u128(), key);
                    assert_eq!(first.entry, 1);
                    let alpha = crate::api::trains::station(station, "Alpha");
                    assert_eq!(first.station, alpha);
                    assert_eq!(
                        first
                            .station
                            .as_ref()
                            .map(|s| (s.dimension.as_str(), s.pos)),
                        Some(("minecraft:overworld", pos))
                    );
                    assert_eq!(first.day_time, 13_000);
                    assert_eq!(first.ticking, Some(true));
                    assert_eq!(
                        first.data.get(&"Label".into()),
                        Some(&Tag::String("platform 2".into()))
                    );
                    assert_eq!(first.data.get(&"Answer".into()), Some(&Tag::Int(0)));
                    assert!(!first.read_railway, "the railway is held while it is asked");
                    // Each group's own timer, before this look.
                    assert_eq!(
                        seen.iter().map(|s| s.elapsed).collect::<Vec<_>>(),
                        [12, 0, 3]
                    );

                    // A station chunk that does not tick entities, one unloaded (and left so),
                    // and one whose level is not in place and has not ticked: each `false`.
                    let ticking = |s: &mut TestServer| {
                        watched::SEEN.with_borrow_mut(Vec::clear);
                        probe_schedules(&mut s.level(), 0);
                        watched::seen()[0].ticking
                    };
                    s.not_ticking.insert([0, 0]);
                    assert_eq!(ticking(&mut s), Some(false));
                    s.not_ticking.clear();
                    s.unloaded.insert([0, 0]);
                    assert_eq!(ticking(&mut s), Some(false), "unloaded");
                    assert!(s.unloaded.contains(&[0, 0]), "left unloaded");
                    s.unloaded.clear();
                    s.parked = true;
                    assert_eq!(ticking(&mut s), Some(false), "not in place, not ticked");
                    s.parked = false;

                    // Away from a station: no station view, no ticking answer.
                    with_world(|w| w.railway.trains[0].train.at_station = None);
                    watched::SEEN.with_borrow_mut(Vec::clear);
                    probe_schedules(&mut s.level(), 0);
                    let seen = watched::seen();
                    assert_eq!((seen[0].station.clone(), seen[0].ticking), (None, None));

                    // An unregistered condition in any group: nothing is asked or measured.
                    with_world(|w| {
                        let sc = w.railway.trains[0].schedule.as_mut().unwrap();
                        sc.entries[1].conditions[2] = vec![Condition::Addon(Part::new(
                            "probe_test:missing",
                            watched::data(1),
                        ))];
                    });
                    watched::SEEN.with_borrow_mut(Vec::clear);
                    assert!(probe_schedules(&mut s.level(), 0).is_empty());
                    assert!(watched::seen().is_empty());
                });
            },
        );
    }

    /// A train back on its track goes on with its schedule in that tick: what its instruction does is
    /// found out on the graph as it is then, for packages and for another mod's.
    #[test]
    fn a_train_back_on_its_track_goes_on_with_its_schedule_in_that_tick() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::api::trains::schedule::{Start, register_instruction};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::network::Place;
        use create_engine::schedule::{Entry, Instruction, Part, Schedule};
        use create_engine::track::TrackShape;
        isolated_assembly(
            "glue::trains::railway::tests::a_train_back_on_its_track_goes_on_with_its_schedule_in_that_tick",
            || {
                register_instruction("back_test:next", false, |_, _| Start::Next).unwrap();
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    straight(0.0);
                    let under = Place {
                        dim: 0,
                        pos: [-20, 64, 0],
                    };
                    let next = Instruction::Addon(Part::new("back_test:next", Vec::new()));
                    // No packages aboard: on to the next entry (`DeliverPackagesInstruction.start`).
                    for instruction in [Instruction::DeliverPackages, next] {
                        with_world(|w| {
                            let t = &mut w.railway.trains[0];
                            t.conductors = vec![[true, true]];
                            t.block_conductors = vec![[true, true]];
                            let entry = Entry {
                                instruction: instruction.clone(),
                                conditions: Vec::new(),
                            };
                            t.set_schedule(
                                Schedule {
                                    entries: vec![entry, Entry::station("A", Vec::new())],
                                    ..Schedule::default()
                                },
                                false,
                            );
                            w.railway.remove(under);
                        });
                        let mut tick = || {
                            super::tick_trains(&mut s.level());
                            with_world(|w| {
                                let t = &w.railway.trains[0];
                                (t.train.bound, t.runtime.current)
                            })
                            .unwrap()
                        };
                        assert_eq!(tick(), (false, 0));
                        assert_eq!(tick(), (false, 0));
                        with_world(|w| w.railway.set_track(under, TrackShape::Xo));
                        assert_eq!(tick(), (true, 1), "{instruction:?}");
                    }
                });
            },
        );
    }

    /// `ScheduleInstruction.start` of a registered addon instruction: it is asked with the train,
    /// its key, the entry, the station it stands at, every station, the day time and its own
    /// `Data`; what it answers is what the tick does. One that isn't registered is asked nothing.
    #[test]
    fn a_registered_schedule_instruction_is_asked_with_its_train_and_stations() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::api::trains::schedule::{Start, StartContext, register_instruction};
        use crate::api::trains::{Station, TrainKey};
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::{Compound, Tag};
        use create_engine::network::Place;
        use create_engine::schedule::{Entry, Instruction, Part, Schedule, Start as Does, State};
        use std::cell::{Cell, RefCell};
        type Seen = (
            u32,
            TrainKey,
            usize,
            Option<Station>,
            Vec<Station>,
            i64,
            bool,
        );
        thread_local! {
            static SEEN: RefCell<Vec<(Seen, Compound, bool)>> = const { RefCell::new(Vec::new()) };
            static ANSWER: Cell<u8> = const { Cell::new(0) };
        }
        fn go(ctx: &StartContext<'_>, data: &Compound) -> Start {
            let read = crate::api::trains::stations().is_some();
            let seen = (
                ctx.train_id,
                ctx.key,
                ctx.entry,
                ctx.station.cloned(),
                ctx.stations.to_vec(),
                ctx.day_time,
                ctx.on_the_way,
            );
            SEEN.with_borrow_mut(|s| s.push((seen, data.clone(), read)));
            let unknown = Station {
                dimension: "test:nowhere".into(),
                ..ctx.stations[0].clone()
            };
            match ANSWER.get() {
                0 => Start::Next,
                1 => Start::Retry,
                2 => Start::Travel("B*".into()),
                3 => Start::TravelTo(vec![unknown, ctx.stations[1].clone()]),
                _ => panic!("the addon's own mistake"),
            }
        }
        isolated_assembly(
            "glue::trains::railway::tests::a_registered_schedule_instruction_is_asked_with_its_train_and_stations",
            || {
                register_instruction("probe_test:go", true, go).unwrap();
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    let place = |pos| Place { dim: 0, pos };
                    let (a, b) = (place([0, 64, 1]), place([8, 64, 1]));
                    let data = Compound::from([("Line".into(), Tag::Int(7))]);
                    let entry = |part: &str| Entry {
                        instruction: Instruction::Addon(Part::new(
                            part,
                            crate::glue::trains::saved::compound_to_bytes(&data),
                        )),
                        conditions: Vec::new(),
                    };
                    let key = with_world(|w| {
                        for (station, name) in [(a, "Alpha"), (b, "Beta")] {
                            w.railway.add_station(station);
                            w.railway.stations.insert(station, name.into());
                        }
                        w.ensure_railway();
                        let t = &mut w.railway.trains[0];
                        t.train.at_station = Some(a);
                        t.schedule = Some(Schedule {
                            entries: vec![entry("probe_test:gone"), entry("probe_test:go")],
                            ..Schedule::default()
                        });
                        t.runtime.current = 1;
                        t.key
                    })
                    .unwrap();
                    crate::glue::trains::mark_railway_loaded();
                    let all = crate::api::trains::stations().unwrap();
                    assert_eq!(all.len(), 2);
                    assert_eq!(
                        crate::api::trains::schedule::entries(id)
                            .unwrap()
                            .iter()
                            .map(|e| e.instruction.available)
                            .collect::<Vec<_>>(),
                        [false, true]
                    );
                    let mut ask = |answer| {
                        ANSWER.set(answer);
                        let probes = probe_schedules(&mut s.level(), 13_000);
                        probes.into_iter().next().map(|(_, p)| p.start)
                    };
                    assert_eq!(ask(0), Some(Some(Does::Next)));
                    let (seen, told, read) = SEEN.take().pop().unwrap();
                    let alpha = crate::api::trains::station(a, "Alpha");
                    assert_eq!((seen.0, seen.1.as_u128(), seen.2), (id, key, 1));
                    assert!(alpha.is_some());
                    assert_eq!(
                        (seen.3, seen.4, seen.5, seen.6),
                        (alpha, all, 13_000, false)
                    );
                    assert_eq!(told, data);
                    assert!(!read, "the railway is held while it is asked");
                    assert_eq!(ask(1), Some(Some(Does::Retry)));
                    assert_eq!(ask(2), Some(Some(Does::Named("B*".into()))));
                    // A station of a level that isn't there is none.
                    let there = crate::api::trains::stations().unwrap()[1].pos;
                    assert_eq!(ask(3), Some(Some(Does::To(vec![place(there)]))));

                    // Asked only when it is due.
                    SEEN.take();
                    let with = |change: fn(&mut create_engine::schedule::Runtime)| {
                        with_world(|w| {
                            let r = &mut w.railway.trains[0].runtime;
                            *r = create_engine::schedule::Runtime {
                                current: 1,
                                ..Default::default()
                            };
                            change(r);
                        });
                    };
                    with(|r| r.paused = true);
                    assert_eq!(ask(0), None);
                    with(|r| r.cooldown = 3);
                    assert_eq!(ask(0), None);
                    with(|r| r.state = State::InTransit);
                    assert_eq!(ask(0), None);
                    with(|r| r.current = 0);
                    assert_eq!(ask(0), None, "not registered");
                    assert!(SEEN.take().is_empty());
                    // On its way it is asked again as it looks for the way anew, and told so.
                    with(|r| r.state = State::InTransit);
                    with_world(|w| {
                        let r = &mut w.railway;
                        let to = r.net.stations.iter().position(|s| s.0 == b).unwrap();
                        r.trains[0].conductors = vec![[true, true]];
                        assert!(r.navigate(0, &[to]));
                        let nav = r.trains[0].train.nav.as_mut().unwrap();
                        (nav.cross, nav.ticks_waiting) = (true, 49);
                    });
                    assert_eq!(ask(0), Some(Some(Does::Next)));
                    assert!(SEEN.take().iter().all(|(seen, ..)| seen.6));
                    with_world(|w| w.railway.trains[0].train.nav = None);

                    // It panics: it is dropped, so its train pauses as at an unknown one.
                    with(|_| ());
                    assert_eq!(ask(9), Some(None));
                    assert_eq!(ask(0), None);
                    assert_eq!(SEEN.take().len(), 1);
                    let entries = crate::api::trains::schedule::entries(id).unwrap();
                    assert!(!entries[1].instruction.available);
                });
            },
        );
    }

    /// A condition and an instruction read what their train's carriages carry, front to back: a
    /// mod's blocks by name with what their block entities hold, the stacks and the fluids, and
    /// nothing of another train.
    #[test]
    fn registered_schedule_parts_look_into_their_train_s_carriages() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::api::trains::schedule::{
            CarriedBlock, ConditionContext, Start, StartContext, Wait, register_condition,
            register_instruction,
        };
        use crate::glue::contraptions::actors;
        use crate::glue::world::{with_test_world, with_world};
        use crate::platform::{
            Compound, ItemResource, Overanswered, ResourceHandler, ServerHost, Tag,
            TransactionContext, TransactionError,
        };
        use create_engine::network::Place;
        use create_engine::schedule::{Condition, Entry, Instruction, Part, Schedule, State};
        use std::cell::RefCell;
        type Seen = (Vec<CarriedBlock>, usize, Vec<(String, u32)>, Vec<u32>);
        thread_local! {
            static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
        }
        macro_rules! look {
            ($ctx:expr) => {{
                use crate::glue::names::Named as _;
                let items = $ctx.items();
                let named = |s: &crate::platform::ItemStack| {
                    $ctx.cargo.read(|host| (s.item().name(&*host), s.count()))
                };
                let fluids = $ctx.fluids().iter().map(|f| f.amount).collect();
                let missing = $ctx.blocks("test:missing").len();
                assert!(crate::glue::world::is_busy());
                SEEN.with_borrow_mut(|s| {
                    s.push((
                        $ctx.blocks("test:cell"),
                        missing,
                        items.iter().map(named).collect(),
                        fluids,
                    ));
                });
            }};
        }
        fn look(ctx: &ConditionContext<'_>, _: &Compound) -> Wait {
            look!(ctx);
            Wait::Pending
        }
        fn go(ctx: &StartContext<'_>, _: &Compound) -> Start {
            look!(ctx);
            Start::Retry
        }
        /// Another mod's items, which it finds through Create.
        struct Linked(ItemResource);
        impl ResourceHandler<ItemResource> for Linked {
            fn size(&self, _: &mut dyn ServerHost) -> usize {
                assert!(!crate::glue::world::is_busy());
                with_world(|w| w.railway.trains.len()).unwrap()
            }
            fn resource(&self, _: &mut dyn ServerHost, _: usize) -> Option<ItemResource> {
                Some(self.0.clone())
            }
            fn amount(&self, _: &mut dyn ServerHost, _: usize) -> u32 {
                5
            }
            fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&ItemResource>) -> u32 {
                64
            }
            fn is_valid(&self, _: &mut dyn ServerHost, _: usize, _: &ItemResource) -> bool {
                true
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
                _: u32,
            ) -> Result<u32, TransactionError<Overanswered>> {
                Ok(0)
            }
        }
        thread_local! {
            static LINKED: RefCell<Option<ItemResource>> = const { RefCell::new(None) };
        }
        isolated_assembly(
            "glue::trains::railway::tests::registered_schedule_parts_look_into_their_train_s_carriages",
            || {
                register_condition("look_test:look", look).unwrap();
                register_instruction("look_test:go", false, go).unwrap();
                let states = [
                    ("test:cell[lit=false]", 0),
                    ("test:cell[lit=true]", 1),
                    ("test:other", 0),
                ];
                let items = ["minecraft:coal"];
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&states, &items, |r| {
                        r.block_key("test:cell");
                        r.block_key("test:other");
                        crate::api::contraptions::register_mounted_items(r, "test:other", |_| {
                            Some(Box::new(Linked(LINKED.with_borrow(Clone::clone)?)))
                        })
                        .unwrap();
                    });
                s.resolve_fluids(&["minecraft:water"]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    assert_eq!(straight(0.0), id + 1, "another train");
                    let [dark, lit, other] = states.map(|(name, _)| s.state(name));
                    let station = Place {
                        dim: 0,
                        pos: [0, 64, 1],
                    };
                    with_world(|w| {
                        w.railway.stations.insert(station, "Alpha".into());
                        let cell = super::super::car_id(dark);
                        w.railway.trains[1].cars = vec![vec![([0, 5, 0], cell)]];
                        let t = &mut w.railway.trains[0];
                        t.cars = vec![
                            vec![
                                ([0, 1, 0], super::super::car_id(other)),
                                ([0, 2, 0], super::super::car_id(lit)),
                            ],
                            vec![([1, 1, 0], super::super::car_id(dark))],
                        ];
                        t.train.at_station = Some(station);
                        let look = Condition::Addon(Part::new("look_test:look", Vec::new()));
                        t.schedule = Some(Schedule {
                            entries: vec![
                                Entry::station("Alpha", vec![vec![look]]),
                                Entry {
                                    instruction: Instruction::Addon(Part::new(
                                        "look_test:go",
                                        Vec::new(),
                                    )),
                                    conditions: Vec::new(),
                                },
                            ],
                            ..Schedule::default()
                        });
                        t.runtime.state = State::PostTransit;
                    });
                    let key = |train, car| super::super::cargo_key(train, car);
                    actors::set_carried_data(key(id, 0), Tag::Int(900));
                    let energy = Compound::from([("data".into(), Tag::Int(900))]);
                    let coal = |n| vec![Some(s.stack("minecraft:coal", n))];
                    actors::set_carried_storage(0, key(id, 1), vec![([2, 1, 0], coal(3).into())]);
                    actors::set_carried_storage(
                        0,
                        key(id + 1, 0),
                        vec![([2, 1, 0], coal(9).into())],
                    );
                    let tank = |amount| create_engine::tank::Multi {
                        tank: create_engine::tank::Tank {
                            fluid: Some(create_engine::tank::Fluid::Water),
                            amount,
                        },
                        ..Default::default()
                    };
                    actors::set_carried_tank(key(id, 1), tank(750));
                    actors::set_carried_tank(key(id + 1, 0), tank(250));
                    let linked = ItemResource::of(&s.stack("minecraft:coal", 1));
                    let mut ask = |start: bool| {
                        with_world(|w| {
                            let r = &mut w.railway.trains[0].runtime;
                            (r.current, r.state) = match start {
                                true => (1, State::PreTransit),
                                false => (0, State::PostTransit),
                            };
                        });
                        assert_eq!(probe_schedules(&mut s.level(), 0).len(), 1);
                        SEEN.take().pop().unwrap()
                    };
                    for start in [false, true] {
                        let (cells, missing, items, fluids) = ask(start);
                        let cell = |carriage, local, state, data| CarriedBlock {
                            carriage,
                            local,
                            state,
                            data,
                        };
                        assert_eq!(
                            cells,
                            [
                                cell(0, [0, 2, 0], lit, Some(energy.clone())),
                                cell(1, [1, 1, 0], dark, None),
                            ]
                        );
                        assert_eq!(missing, 0);
                        assert_eq!(items, [("minecraft:coal".to_owned(), 3)]);
                        assert_eq!(fluids, [750], "its own, not another train's");
                    }
                    // Items a mod keeps itself are asked for with Create's world free to it, though
                    // the condition doesn't see the railway.
                    LINKED.set(Some(linked));
                    actors::set_carried_items(key(id, 0), "test:other");
                    let coal = |n| ("minecraft:coal".to_owned(), n);
                    for start in [false, true] {
                        assert_eq!(ask(start).2, [coal(5), coal(5), coal(3)]);
                    }
                    assert!(!crate::glue::world::is_busy());
                });
            },
        );
    }

    /// A condition counts what Create's own item and fluid conditions count, and isn't shown what
    /// Create's own blocks keep. A panic, its own or another mod's inside it, drops that
    /// registration alone and leaves the world free.
    #[test]
    fn a_schedule_condition_that_looks_at_the_cargo_gives_the_world_back() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::api::trains::schedule::{ConditionContext, Wait, register_condition};
        use crate::glue::addon_calls::Role;
        use crate::glue::contraptions::actors;
        use crate::glue::world::{is_busy, try_with_world_mut, with_test_world, with_world};
        use crate::platform::Compound;
        use create_engine::network::Place;
        use create_engine::schedule::{Condition, Entry, Op, Part, Schedule, State};
        use std::cell::RefCell;
        type Read = (u32, u32, [bool; 4], bool);
        thread_local! {
            static SEEN: RefCell<Vec<Read>> = const { RefCell::new(Vec::new()) };
        }
        fn look(ctx: &ConditionContext<'_>, _: &Compound) -> Wait {
            let closed = || {
                crate::api::trains::trains().is_none()
                    && crate::api::trains::stations().is_none()
                    && crate::api::trains::schedule::entries(ctx.train_id).is_none()
                    && try_with_world_mut(|_| ()).is_none()
            };
            let before = closed();
            let items = ctx.items().iter().map(|s| s.count()).sum();
            let between = closed();
            let fluids = ctx.fluids().iter().map(|f| f.amount).sum();
            let last = closed();
            let casing = ctx.blocks("create:andesite_casing");
            assert_eq!(casing.len(), 1);
            let kept = casing[0].data.is_some();
            SEEN.with_borrow_mut(|s| {
                s.push((items, fluids, [before, between, last, closed()], kept));
            });
            Wait::Pending
        }
        isolated_assembly(
            "glue::trains::railway::tests::a_schedule_condition_that_looks_at_the_cargo_gives_the_world_back",
            || {
                register_condition("back_test:look", look).unwrap();
                register_condition("back_test:bad", |ctx, _| {
                    ctx.items();
                    panic!("boom")
                })
                .unwrap();
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[("test:bomb", 0), ("create:andesite_casing", 0)],
                    &["minecraft:coal"],
                    |r| {
                        r.block_key("test:bomb");
                        crate::api::contraptions::register_mounted_items(r, "test:bomb", |_| {
                            panic!("bomb")
                        })
                        .unwrap();
                    },
                );
                s.resolve_fluids(&["minecraft:water"]);
                with_test_world(world, || {
                    let id = straight(0.0);
                    crate::glue::trains::mark_railway_loaded();
                    let station = Place {
                        dim: 0,
                        pos: [0, 64, 1],
                    };
                    let addon = |id: &str| Condition::Addon(Part::new(id, Vec::new()));
                    let casing = super::super::car_id(s.state("create:andesite_casing"));
                    let wait_on = |columns: Vec<Condition>| {
                        with_world(|w| {
                            w.railway.stations.insert(station, "Alpha".into());
                            let t = &mut w.railway.trains[0];
                            t.cars = vec![Vec::new(), Vec::new(), vec![([0, 2, 0], casing)]];
                            t.train.at_station = Some(station);
                            let columns = columns.into_iter().map(|c| vec![c]).collect();
                            t.schedule = Some(Schedule {
                                entries: vec![Entry::station("Alpha", columns)],
                                ..Schedule::default()
                            });
                            t.runtime.state = State::PostTransit;
                        });
                    };
                    let key = |car| super::super::cargo_key(id, car);
                    let coal = |n| vec![Some(s.stack("minecraft:coal", n))];
                    actors::set_carried_storage(0, key(0), vec![([2, 1, 0], coal(3).into())]);
                    actors::set_carried_storage(0, key(1), vec![([2, 1, 0], coal(9).into())]);
                    actors::set_carried_items(key(1), "test:bomb");
                    actors::set_carried_data(key(2), crate::platform::Tag::Int(900));
                    actors::set_carried_tank(
                        key(0),
                        create_engine::tank::Multi {
                            tank: create_engine::tank::Tank {
                                fluid: Some(create_engine::tank::Fluid::Water),
                                amount: 750,
                            },
                            ..Default::default()
                        },
                    );
                    let ask = |s: &mut TestServer, columns| {
                        wait_on(columns);
                        let mut probes = probe_schedules(&mut s.level(), 0);
                        probes.remove(0).1.measures
                    };
                    // The one that panicked has no answer, and those beside it are asked.
                    let looks = ["back_test:look", "back_test:bad", "back_test:look"];
                    let answers = ask(&mut s, looks.map(addon).into());
                    assert_eq!(answers.iter().map(|a| a.0.0).collect::<Vec<_>>(), [0, 2]);
                    assert_eq!(SEEN.take(), [(12, 750, [true; 4], false); 2]);
                    let own = vec![
                        Condition::ItemThreshold {
                            op: Op::Greater,
                            threshold: 0,
                            stacks: false,
                            item: Vec::new(),
                        },
                        Condition::FluidThreshold {
                            op: Op::Greater,
                            threshold: 0,
                            item: Vec::new(),
                        },
                    ];
                    assert_eq!(ask(&mut s, own), [((0, 0), 12), ((1, 0), 750)]);
                    assert!(Role::Condition.dropped("back_test:bad"));
                    assert!(!Role::Condition.dropped("back_test:look"));
                    assert!(Role::MountedItems.dropped("test:bomb"));
                    assert!(!is_busy());
                    assert!(crate::api::trains::trains().is_some());
                });
            },
        );
    }

    /// A train waits on a registered addon condition through the railway's tick: pending, it
    /// holds the train and the timer counts the ticks it waited; paused by its driver, the
    /// condition isn't asked and its progress is kept; completed, the train goes on to its next
    /// entry and the condition isn't asked again. An unregistered condition pauses the train,
    /// its progress kept.
    #[test]
    fn a_train_waits_on_a_registered_schedule_condition_through_the_railway_tick() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::api::trains::schedule::{Wait, register_condition};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::schedule::{Condition, Entry, Instruction, Part, Schedule, State};
        isolated_assembly(
            "glue::trains::railway::tests::a_train_waits_on_a_registered_schedule_condition_through_the_railway_tick",
            || {
                register_condition("tick_test:watch", watched::watch).unwrap();
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.day_time = 6000;
                with_test_world(world, || {
                    straight(0.0);
                    let wait_on = |id: &str, progress| {
                        with_world(|w| {
                            let t = &mut w.railway.trains[0];
                            // No carriage blocks to collide with: the fake spawns one entity.
                            t.cars.clear();
                            t.schedule = Some(Schedule {
                                entries: vec![
                                    Entry::station(
                                        "Alpha",
                                        vec![vec![Condition::Addon(Part::new(
                                            id,
                                            watched::data(0),
                                        ))]],
                                    ),
                                    Entry {
                                        instruction: Instruction::Rename("Done".into()),
                                        conditions: Vec::new(),
                                    },
                                ],
                                cyclic: false,
                                saved_progress: 0,
                            });
                            t.runtime.current = 0;
                            t.runtime.state = State::PostTransit;
                            t.runtime.paused = false;
                            t.runtime.progress = vec![progress];
                        });
                    };
                    let runtime = || {
                        with_world(|w| {
                            let r = &w.railway.trains[0].runtime;
                            (r.current, r.paused, r.progress.clone())
                        })
                        .unwrap()
                    };
                    let asked = || watched::seen().len();
                    let tick = |s: &mut TestServer| s.server_tick(true, &["minecraft:overworld"]);
                    wait_on("tick_test:watch", (0, 0));

                    watched::ANSWER.set(Wait::Pending);
                    for _ in 0..3 {
                        tick(&mut s);
                    }
                    assert_eq!(runtime(), (0, false, vec![(0, 3)]));
                    let seen = watched::seen();
                    assert_eq!(
                        seen.iter().map(|s| s.elapsed).collect::<Vec<_>>(),
                        [0, 1, 2]
                    );
                    assert!(seen.iter().all(|s| s.day_time == 6000 && s.entry == 0));

                    // Paused by its driver: not asked while paused, its progress kept.
                    with_world(|w| w.railway.trains[0].runtime.paused = true);
                    tick(&mut s);
                    tick(&mut s);
                    assert_eq!((asked(), runtime()), (3, (0, true, vec![(0, 3)])));

                    // Run on (the driver's `run_on`): asked with the ticks it had waited.
                    with_world(|w| w.railway.trains[0].runtime.paused = false);
                    watched::ANSWER.set(Wait::Complete);
                    tick(&mut s);
                    assert_eq!(watched::seen()[3].elapsed, 3);
                    assert_eq!(runtime(), (0, false, vec![(1, 0)]));
                    // Its group done, the train goes on; the condition isn't asked again.
                    for _ in 0..3 {
                        tick(&mut s);
                    }
                    assert_eq!(asked(), 4);
                    let (current, state, completed) = with_world(|w| {
                        let r = &w.railway.trains[0].runtime;
                        (r.current, r.state, r.completed)
                    })
                    .unwrap();
                    // Past the title entry, the schedule's end (`checkEndOfScheduleReached`).
                    assert!(completed, "{current} {state:?}");

                    // In transit: not asked.
                    wait_on("tick_test:watch", (0, 9));
                    with_world(|w| w.railway.trains[0].runtime.state = State::InTransit);
                    tick(&mut s);
                    assert_eq!(asked(), 4);

                    // Unregistered: paused before waiting, progress kept, nothing asked.
                    wait_on("tick_test:missing", (0, 40));
                    tick(&mut s);
                    assert_eq!(runtime(), (0, true, vec![(0, 40)]));
                    assert_eq!(asked(), 4);
                });
            },
        );
    }

    /// A condition that panics pauses its train as an unregistered one does, its progress kept;
    /// the railway goes on, and a train waiting on another condition with it.
    #[test]
    fn a_panicking_schedule_condition_pauses_its_train_only() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::api::trains::schedule::{Wait, register_condition};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::schedule::{Condition, Entry, Part, Schedule, State};
        isolated_assembly(
            "glue::trains::railway::tests::a_panicking_schedule_condition_pauses_its_train_only",
            || {
                register_condition("tick_test:bad", |ctx, _| {
                    assert!(ctx.elapsed_ticks < 2, "boom");
                    Wait::Pending
                })
                .unwrap();
                register_condition("tick_test:watch", watched::watch).unwrap();
                watched::ANSWER.set(Wait::Pending);
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    straight(0.0);
                    let wait_on = |id: &str| {
                        with_world(|w| {
                            let t = &mut w.railway.trains[0];
                            t.cars.clear();
                            let wait = Condition::Addon(Part::new(id, watched::data(0)));
                            t.schedule = Some(Schedule {
                                entries: vec![Entry::station("Alpha", vec![vec![wait]])],
                                cyclic: false,
                                saved_progress: 0,
                            });
                            t.runtime.current = 0;
                            t.runtime.state = State::PostTransit;
                            t.runtime.paused = false;
                            t.runtime.progress = vec![(0, 0)];
                        });
                    };
                    let runtime = || {
                        with_world(|w| {
                            let r = &w.railway.trains[0].runtime;
                            (r.paused, r.progress.clone())
                        })
                        .unwrap()
                    };
                    let run = |s: &mut TestServer| {
                        for _ in 0..5 {
                            s.server_tick(true, &["minecraft:overworld"]);
                        }
                    };
                    wait_on("tick_test:bad");
                    run(&mut s);
                    let (paused, progress) = runtime();
                    assert!(paused);
                    assert_eq!(progress[0].0, 0, "not taken as complete");
                    assert!(progress[0].1 >= 2);
                    wait_on("tick_test:watch");
                    run(&mut s);
                    assert_eq!(runtime(), (false, vec![(0, 5)]));
                });
            },
        );
    }

    /// A registered condition's `station_entity_ticking` reads the station as `Unloaded` does:
    /// an answer for any station, its level in place or not, in the train's dimension or
    /// another, and no chunk is loaded for it.
    #[test]
    fn a_registered_condition_reads_its_station_ticking_as_unloaded_does() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use super::probe_schedules;
        use crate::api::trains::schedule::register_condition;
        use crate::glue::world::{
            begin_tick, level_index, note_ticked, with_test_world, with_world,
        };
        use create_engine::network::Place;
        use create_engine::schedule::{Condition, Entry, Part, Schedule, State};
        isolated_assembly(
            "glue::trains::railway::tests::a_registered_condition_reads_its_station_ticking_as_unloaded_does",
            || {
                register_condition("ticking_test:watch", watched::watch).unwrap();
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.nether = true;
                with_test_world(world, || {
                    straight(0.0);
                    let pos = [0, 64, 1];
                    let nether = level_index("minecraft:the_nether").unwrap();
                    let end = level_index("minecraft:the_end").unwrap();
                    let at = |dim| {
                        with_world(|w| {
                            let watch = Part::new("ticking_test:watch", watched::data(0));
                            let t = &mut w.railway.trains[0];
                            t.train.at_station = Some(Place { dim, pos });
                            t.schedule = Some(Schedule {
                                entries: vec![Entry::station(
                                    "A",
                                    vec![vec![Condition::Addon(watch)], vec![Condition::Unloaded]],
                                )],
                                cyclic: true,
                                saved_progress: 0,
                            });
                            t.runtime.state = State::PostTransit;
                            t.runtime.progress = vec![(0, 0), (0, 0)];
                        });
                    };
                    // The callback's answer and `Unloaded`'s, each from the same look.
                    let agrees = |s: &mut TestServer, ticking: bool, why: &str| {
                        watched::SEEN.with_borrow_mut(Vec::clear);
                        let probes = probe_schedules(&mut s.level(), 0);
                        let unloaded = probes[0].1.measures.iter().find(|(k, _)| *k == (1, 0));
                        assert_eq!(
                            (watched::seen()[0].ticking, unloaded.map(|(_, v)| *v)),
                            (Some(ticking), Some(i32::from(!ticking))),
                            "{why}"
                        );
                    };
                    at(0);
                    begin_tick();
                    note_ticked(0);
                    agrees(&mut s, true, "in place");
                    s.parked = true;
                    agrees(&mut s, true, "parked after its tick");
                    begin_tick();
                    begin_tick();
                    agrees(&mut s, false, "parked, no tick for two");
                    s.parked = false;
                    s.not_ticking.insert([0, 0]);
                    agrees(&mut s, false, "not ticking entities");
                    s.not_ticking.clear();
                    s.unloaded.insert([0, 0]);
                    agrees(&mut s, false, "unloaded");
                    assert!(s.unloaded.contains(&[0, 0]), "left unloaded");
                    s.unloaded.clear();

                    // Another dimension's station: its own level answers when in place, else
                    // whether that level ticks with the chunk loaded.
                    at(nether);
                    agrees(&mut s, false, "the Nether, not in place or ticked");
                    note_ticked(nether);
                    agrees(&mut s, true, "the Nether, not in place but ticked");
                    s.parked = true;
                    agrees(&mut s, true, "the Nether in place");
                    s.not_ticking.insert([0, 0]);
                    agrees(&mut s, false, "the Nether in place, not ticking entities");
                    s.not_ticking.clear();
                    s.parked = false;

                    // A level the server doesn't have doesn't tick.
                    at(end);
                    agrees(&mut s, false, "no such level");
                });
            },
        );
    }
}
