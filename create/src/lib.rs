//! Create 6.0.11 for Sunrise, as a native mod on the mod SDK.
//!
//! Create's rules are the `create-engine` crate (`src/engine`): plain Rust with no game types,
//! unit-tested on their own. `glue` drives them through the mod API: each hook below is written
//! once and handed to every subsystem (`glue::SUBSYSTEMS`); per-block moments are Parts.

pub mod api;
mod glue;
mod platform;

use crate::platform::{
    AttackEntityEvent, BlockChangedEvent, BlockPart, BreakBlockEvent, BreakProgressPositionsEvent,
    ChunkLoadEvent, ChunkSentEvent, ChunkUnloadEvent, ChunkUnwatchEvent, ClientChunkUnloadEvent,
    ClientHost, ClientLevelLoadEvent, ClientLevelUnloadEvent, ClientPlayerLoggingOutEvent,
    ClientTickPostEvent, EnchantedEntityLootEvent, EntityInteractEvent, EntityJoinLevelEvent,
    EntityMountEvent, EntityPlaceEvent, Flow, Hooks, HostSide, InputKeyEvent,
    InteractionKeyMappingTriggeredEvent, InteractionResult, LeftClickBlockEvent, LevelHost,
    LevelLoadEvent, LevelSaveEvent, LevelTickPostEvent, LevelWriteHost, LivingDropsEvent,
    MapDecorationsEvent, ModContainerViewersEvent, ModMismatchEvent, MouseScrollingEvent,
    NeighborChangedEvent, PlayerChangedDimensionEvent, PlayerLoggedInEvent, PlayerLoggedOutEvent,
    PlayerRespawnedEvent, PlayerStartTrackingEvent, PlayerStopTrackingEvent, PlayerTickPostEvent,
    RegisterCommandsEvent, Registrar, RegistrationContext, RenderGuiPostEvent,
    RightClickBlockEvent, RightClickItemEvent, ScreenCharTypedPreEvent, ScreenClosingEvent,
    ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, SectionVisibility, SectionVisibilityEvent,
    ServerHost, ServerStoppedEvent, ServerStoppingEvent, ShouldCheckWeakPowerEvent,
    StandaloneModelsEvent, TagsUpdatedEvent, WorldSaveStartEvent, WorldSavedEvent,
};
use glue::server::ServerLevel;
use glue::{SUBSYSTEMS, persist, states, world};

#[derive(Default)]
struct Create;

/// Each subsystem is told a player joined.
fn joined(host: &mut dyn ServerHost, player: u128) {
    glue::net::joined(player);
    glue::clients::joined(&*host, player);
    glue::schematics::player_logged_in(player);
    if !world::is_open() {
        return;
    }
    let Some(player) = host.player(player) else {
        return;
    };
    for s in SUBSYSTEMS {
        s.player_joined(host, player);
    }
}

/// Each subsystem is told a player came into a level.
fn entered_level(host: &mut dyn ServerHost, player: u128) {
    glue::clients::entered_level(&*host, player);
    if !world::is_open() {
        return;
    }
    let Some(player) = host.player(player) else {
        return;
    };
    for s in SUBSYSTEMS {
        s.player_entered_level(host, player);
    }
}

/// The index of `chunk`'s level.
fn level_of(host: &dyn ServerHost, chunk: crate::platform::ChunkRef) -> Option<usize> {
    world::level_index(chunk.level().dimension().id(host)?)
}

#[crate::platform::sunrise_mod]
impl Hooks for Create {
    fn register(&self, r: &mut dyn Registrar, cx: &RegistrationContext) {
        glue::log::register(cx);
        states::register(r);
        glue::contraptions::actors::reset_controlled();
        api::arms::reset();
        api::contraptions::reset();
        api::mounted_menus::reset();
        persist::register(r);
        glue::trains::portal::register(r);
        glue::packages::riding::register(r);

        for &block in create_engine::Block::ALL.iter() {
            states::block_part(r, block, CreateBlock);
        }
        for &block in create_engine::Block::ALL
            .iter()
            .filter(|&&b| create_engine::weak_power::refuses(b))
        {
            states::block_part(r, block, NoWeakPower);
        }
        for &block in create_engine::Block::ALL.iter() {
            if let Some(way) = create_engine::mob_paths::way(block) {
                states::block_part(r, block, MobsWay(way));
            }
            if create_engine::mob_paths::closed(block) {
                states::block_part(r, block, NoWayThrough);
            }
        }
        glue::drops::register(r);
        glue::net::register(r, SUBSYSTEMS);
        for s in SUBSYSTEMS {
            s.register(r, cx);
        }
    }

    fn block_entity_type_add_blocks(
        &self,
        _cx: &RegistrationContext,
        event: &mut crate::platform::BlockEntityTypeAddBlocksEvent<'_>,
    ) {
        glue::kinetics::add_blocks(event);
    }

    fn build_creative_mode_tab_contents(
        &self,
        host: HostSide,
        event: &mut crate::platform::BuildCreativeModeTabContentsEvent<'_>,
    ) {
        glue::creative::build(host, event);
    }

    fn standalone_models(&self, _cx: &RegistrationContext, event: &mut StandaloneModelsEvent<'_>) {
        let mut models = Vec::new();
        for s in SUBSYSTEMS {
            s.standalone_models(&mut models);
        }
        for model in models {
            event.register_model(model);
        }
    }

    fn add_section_geometry(
        &self,
        _cx: &RegistrationContext,
        event: &mut crate::platform::AddSectionGeometryEvent<'_>,
    ) {
        (event.renderers).register(std::sync::Arc::new(glue::decor::GirderFinder));
        (event.renderers).register(std::sync::Arc::new(glue::trains::curve_sections::Curves));
    }

    /// `AllBlocks.CONTROLLER_RAIL.color(..)`: the controller rail's middle in the redstone
    /// colour of its `power` (`RedStoneWireBlock.getColorForPower`).
    fn register_block_tint_sources(
        &self,
        _cx: &RegistrationContext,
        event: &mut crate::platform::RegisterBlockTintSourcesEvent<'_>,
    ) {
        event.sources.register(
            vec![crate::platform::TintLayer::Vanilla(
                crate::platform::VanillaTint::Redstone,
            )],
            vec!["create:controller_rail".to_owned()],
        );
    }

    /// The server is going down: its levels' carts will leave without being removed.
    fn server_stopping(&self, host: &mut dyn ServerHost, _event: &mut ServerStoppingEvent) {
        glue::drop_carried(host);
        // The last save loads no column any more.
        glue::contraptions::save_moving(host);
        glue::drop_before_save(host);
        for s in SUBSYSTEMS {
            s.server_stopping();
        }
    }

    fn mod_mismatch(&self, _: HostSide, event: &mut ModMismatchEvent<'_>) {
        glue::contraptions::lost_hands::mod_mismatch(event);
    }

    /// The server is gone, after a failed start too: Create's world closes.
    fn server_stopped(&self, _host: &mut dyn ServerHost, _event: &mut ServerStoppedEvent) {
        for s in SUBSYSTEMS {
            s.world_closed();
        }
        world::close();
        persist::clear();
        glue::entity_data::clear();
        glue::net::clear();
        glue::clients::clear();
        glue::forget_columns();
        glue::forget_carried();
    }

    /// A level opened, before any of its chunks: the first opens Create's world.
    fn level_load(&self, host: &mut dyn ServerHost, event: &mut LevelLoadEvent<'_>) {
        if !world::is_open() && world::open(&*host) {
            for s in SUBSYSTEMS {
                s.world_opened(host);
            }
        }
        if let (Some(dim), Some(level)) = (
            world::level_index(event.dimension),
            host.level(event.dimension),
        ) {
            world::note_level(level, dim);
        }
    }

    fn server_tick(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ServerTickEvent<'_>,
    ) {
        match event.phase {
            crate::platform::ServerTickPhase::ServerTickStart { world_running } => {
                world::set_running(world_running);
                world::begin_tick();
                if world::is_open() {
                    glue::items::refresh_item_groups(host);
                    glue::entity_data::arrive(host);
                    glue::interaction::begin_tick();
                    glue::net::begin_tick(host, SUBSYSTEMS);
                }
            }
            crate::platform::ServerTickPhase::ServerTickEnd { .. } if world::is_open() => {
                glue::contraptions::container_tick_ended();
                glue::processing::toolbelt::inventories_sent(host);
                glue::trains::portal::resolve(host);
                glue::packages::riding::server_tick(host);
                glue::packages::drop_spilled(host);
                glue::drop_carried(host);
                for dim in 0..world::with_world(|w| w.dims.len()).unwrap_or(0) {
                    glue::idle_tick(host, dim);
                }
            }
            _ => {}
        }
    }

    fn tags_updated(&self, cx: &dyn crate::platform::ReloadContext, event: &mut TagsUpdatedEvent) {
        if !matches!(
            event.cause,
            crate::platform::TagsUpdateCause::ServerDataLoad { .. }
        ) {
            return;
        }
        for s in SUBSYSTEMS {
            s.tags_updated(cx);
        }
    }

    /// A Java client has every recipe of its server. Here it is sent those it shows: the
    /// sequenced assemblies, for the lines of an item part way through one.
    fn datapack_sync(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::DatapackSyncEvent<'_>,
    ) {
        let kind = "create:sequenced_assembly";
        if !event.recipe_types.iter().any(|t| t == kind) {
            event.recipe_types.push(kind.to_owned());
        }
    }

    fn chunk_data_save(
        &self,
        host: &dyn crate::platform::ChunkDiskHost,
        event: &mut crate::platform::ChunkDataSaveEvent<'_>,
    ) {
        if let Some(dim) = world::level_index(&host.job().dimension.to_string()) {
            persist::written(dim, host.job().pos, event.data);
            glue::trains::left_over::column_written(dim, host.job().pos);
        }
    }

    fn player_command(
        &self,
        host: &mut dyn ServerHost,
        _event: &mut crate::platform::PlayerCommandEvent<'_, '_>,
    ) -> Flow {
        glue::entity_data::arrive(host);
        Flow::Continue
    }

    fn chunk_data_load(
        &self,
        context: &dyn crate::platform::ChunkDiskHost,
        _event: &mut crate::platform::ChunkDataLoadEvent<'_>,
    ) {
        let job = context.job();
        if job.kind == crate::platform::ChunkDiskKind::Full {
            glue::entity_data::coming(job.dimension.as_str(), job.pos);
        }
    }

    fn chunk_load(&self, host: &mut dyn ServerHost, event: &mut ChunkLoadEvent<'_>) {
        glue::ensure_column(host, event.dimension, event.chunk);
        if let Some(dim) = world::level_index(event.dimension) {
            glue::entityless::column_came(dim, event.chunk);
            if !event.new {
                glue::items::column_came(&*host, dim, event.chunk);
            }
        }
    }

    fn chunk_unload(&self, host: &mut dyn ServerHost, event: &mut ChunkUnloadEvent<'_>) {
        let Some(dim) = world::level_index(event.dimension) else {
            return;
        };
        if let Some(level) = host.level(event.dimension) {
            glue::entity_data::column_unloaded(level, event.chunk);
        }
        glue::forget_column(dim, event.chunk);
        glue::entityless::column_left(dim, event.chunk);
        glue::items::column_left(dim, event.chunk);
        glue::told::column_unloaded(event.chunk);
        for s in SUBSYSTEMS {
            s.chunk_unload(dim, event.chunk);
        }
    }

    /// Every committed server block change: vanilla changes notify adjacent
    /// fluid pipes; Create changes also reach the other subsystems.
    fn block_changed(&self, level: &dyn LevelHost, event: &mut BlockChangedEvent) {
        let (old, new) = (states::id_or_none(event.old), states::id_or_none(event.new));
        let Some(dim) = world::level_index(event.dimension.key().id()) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if glue::contraptions::log::was_put_right(dim, pos, event.new) {
            return;
        }
        glue::addon_parts::removed(level, dim, pos, event.old, event.new, event.flags);
        glue::contraptions::hinge::block_changed(level, dim, pos, event.old, event.new);
        glue::redstone::addon_links::removed(level, dim, pos, event.old, event.new, event.flags);
        glue::trains::points::removed(level, dim, pos, event.old, event.new, event.flags);
        glue::processing::air_source_removed(level, dim, pos, event.old, event.new);
        glue::contraptions::ropes::changed(level, dim, pos, event.old, event.new, event.flags);
        glue::contraptions::poles::changed(level, dim, pos, event.new);
        glue::display::target_changed(dim, pos, event.old, event.new);
        glue::trains::light_changed(level, dim, pos, event.old, event.new);
        world::with_world(|w| w.removed_anchor_written(dim, pos));
        if old == 0 && new == 0 {
            world::with_world(|w| {
                w.fluid_neighbour_changed(dim, pos);
                if event.old != event.new {
                    w.funnel_neighbour_changed(dim, pos);
                }
            });
        } else {
            glue::block_changed(dim, pos, old, new, event.flags);
            glue::contraptions::kept::note_removed(level, dim);
        }
        glue::addon_parts::placed(level, dim, pos, event.old, event.new, event.flags);
        glue::own_speed::placed(level, dim, pos, event.new);
        glue::redstone::addon_links::placed(level, dim, pos, event.old, event.new, event.flags);
        glue::trains::points::placed(level, dim, pos, event.old, event.new, event.flags);
        glue::processing::air_source_placed(level, dim, pos, event.old, event.new);
    }

    fn fluid_tick(
        &self,
        level: &dyn LevelHost,
        event: &mut crate::platform::FluidTickEvent<'_>,
    ) -> Flow {
        for s in SUBSYSTEMS {
            s.fluid_tick(level, event);
        }
        if event.cancelled {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn fluid_passage(
        &self,
        level: &dyn LevelHost,
        event: &mut crate::platform::FluidPassageEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.fluid_passage(level, event);
        }
    }

    fn level_tick_pre(&self, host: HostSide, event: &mut crate::platform::LevelTickPreEvent) {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                glue::contraptions::contacts::client_tick_begins(host);
                return;
            }
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(dim) = world::level_index(&dimension) else {
            return;
        };
        // The overworld ticks first: what Create runs from its tick comes before this level's.
        if dim != 0 {
            glue::idle_tick(host, 0);
        }
        world::note_ticked(dim);
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        glue::entityless::give_entities(&mut lv);
        glue::items::read_columns(&mut lv);
        glue::load_entities(&mut lv);
        for s in SUBSYSTEMS {
            s.level_turn_begins(&mut lv);
        }
        glue::drop_gone(&mut lv);
        glue::trains::hold_stalled(lv.host, lv.dim);
        if !world::running() {
            return;
        }
        glue::fluids::tick_pipe_shapes(&mut lv);
        world::with_world(|w| w.dims[lv.dim].fluid_transport.begin_tick());
        glue::kinetics::block_ticks(&mut lv);
    }

    fn level_tick_post(&self, host: HostSide, event: &mut LevelTickPostEvent) {
        let HostSide::Server(host) = host else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        glue::net::flush(host);
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        glue::contraptions::log::tick_begins();
        // Data a placement or a command gave a block entity during the tick is read before the
        // entity's first tick, as `loadWithComponents` reads it at once.
        glue::load_entities(&mut lv);
        // A frozen server ticks no block entity, so only what Create runs from its own level
        // tick goes on (`CommonEvents.onServerWorldTick`: the railways).
        let running = world::running();
        glue::kinetics::show_freeze(&mut lv);
        glue::settle_unheard(&mut lv);
        glue::contraptions::ropes::break_due(&mut lv);
        glue::contraptions::put_back_removed(&mut lv);
        for s in SUBSYSTEMS {
            if running || s.runs_frozen() {
                s.level_tick(&mut lv);
            }
        }
        persist::publish(&mut lv);
        glue::contraptions::log::tick_ended(&mut lv);
        glue::told::level_tick(&mut lv);
        glue::nearby::level_tick(&mut lv, SUBSYSTEMS);
        glue::trains::send_coming(&mut lv);
    }

    fn player_inventory_changed(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerInventoryChangedEvent<'_>,
    ) {
        glue::items::inventory_changed(&*host, event.player, event.stacks);
    }

    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        joined(host, event.player);
    }

    /// `PlayerChangedDimensionEvent`: a portal or a teleport landed the player in another level.
    fn player_changed_dimension(
        &self,
        host: &mut dyn ServerHost,
        event: &mut PlayerChangedDimensionEvent<'_>,
    ) {
        entered_level(host, event.player);
    }

    /// `PlayerRespawnEvent`: the player's new body is in the world, perhaps in another level.
    fn player_respawned(&self, host: &mut dyn ServerHost, event: &mut PlayerRespawnedEvent<'_>) {
        entered_level(host, event.player);
    }

    fn player_client_loaded_world(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerClientLoadedWorldEvent<'_>,
    ) {
        glue::contraptions::rejoin::client_loaded(event.player);
    }

    fn player_start_tracking(
        &self,
        host: &mut dyn ServerHost,
        event: &mut PlayerStartTrackingEvent<'_>,
    ) {
        if world::is_open() {
            for s in SUBSYSTEMS {
                s.player_start_tracking(host, event.player, event.entity);
            }
        }
    }

    fn player_stop_tracking(
        &self,
        host: &mut dyn ServerHost,
        event: &mut PlayerStopTrackingEvent<'_>,
    ) {
        if world::is_open() {
            for s in SUBSYSTEMS {
                s.player_stop_tracking(host, event.player, event.entity);
            }
        }
    }

    fn player_logged_out(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedOutEvent<'_>) {
        glue::equipment::player_logged_out(event.player);
        glue::cardboard::player_logged_out(event.player);
        glue::schematics::player_logged_out(event.player);
        glue::trains::player_logged_out(host, event.player);
        glue::trains::rider_logged_out(host, event.player);
        glue::contraptions::rejoin::logged_out(host, event.player);
        glue::trains::riding::logged_out(host, event.player);
        glue::clients::left(event.player);
    }

    fn chunk_sent(&self, host: &mut dyn ServerHost, event: &mut ChunkSentEvent) {
        if let Some(dim) = level_of(&*host, event.chunk) {
            glue::schematics::chunk_sent(event.player.uuid(), dim, event.chunk.pos());
            glue::nearby::chunk_sent(event.player.uuid(), dim, event.chunk.pos());
        }
    }

    fn chunk_unwatch(&self, host: &mut dyn ServerHost, event: &mut ChunkUnwatchEvent) {
        if let Some(dim) = level_of(&*host, event.chunk) {
            glue::schematics::chunk_unwatched(event.player.uuid(), dim, event.chunk.pos());
        }
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPostEvent) {
        glue::lang::install(host);
        glue::keys::client_tick(host);
        glue::decor::ladders::client_tick(host);
        glue::kinetics::set_client_frozen(host.tick_rate().is_some_and(|t| t.frozen));
        // The level's time still moves once after the game paused.
        let level = (!host.is_paused()).then(|| host.level(host.dimension()));
        glue::kinetics::set_client_time(level.flatten().and_then(|l| l.game_time(&*host)));
        glue::forget_gone(&*host);
        for s in SUBSYSTEMS {
            s.client_tick(host);
        }
    }

    fn client_attack_target(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::ClientAttackTargetEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.client_attack_target(host, event.targets))
    }

    fn client_pick(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::ClientPickEvent<'_>,
    ) {
        glue::equipment::grip_pick(host, event);
        glue::trains::curve_pick::pick_outlines(host, event);
        glue::trains::curve_pick::pick(host, event);
        glue::items::blueprint::pick(host, event);
    }

    fn section_visibility(
        &self,
        host: &dyn ClientHost,
        event: &mut SectionVisibilityEvent<'_>,
    ) -> Option<SectionVisibility> {
        glue::decor::ladders::section_visibility(host, event.input)
    }

    fn map_decorations(&self, host: &dyn ClientHost, event: &mut MapDecorationsEvent<'_>) {
        for s in SUBSYSTEMS {
            s.map_decorations(host, event);
        }
    }

    fn client_chunk_unload(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut ClientChunkUnloadEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.client_chunk_unload(event.chunk);
        }
        glue::nearby::client_forgets(SUBSYSTEMS, &[event.chunk].into());
    }

    fn model_baking_completed(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut crate::platform::ModelBakingCompletedEvent,
    ) {
        for s in SUBSYSTEMS {
            s.models_baked(host);
        }
    }

    fn entity_place(&self, host: &mut dyn ServerHost, event: &mut EntityPlaceEvent) -> Flow {
        let mut placed = glue::subsystem::Placed {
            placer: event.placer,
            pos: event.pos,
            state: event.state,
            cancelled: event.cancelled,
        };
        let image = glue::items::placing_image();
        let flow = until_cancel(|s| {
            if image {
                s.image_place(host, &mut placed)
            } else {
                s.entity_place(host, &mut placed)
            }
        });
        event.cancelled = placed.cancelled;
        flow
    }

    fn register_particle_providers(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterParticleProvidersEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.particle_providers(&mut *event.providers);
        }
    }

    fn register_entity_renderers(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterEntityRenderersEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.entity_renderers(event.renderers);
        }
    }

    /// The glue's textured world pipelines (`glue::pipelines`, the placement ghosts').
    fn register_render_pipelines(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterRenderPipelinesEvent<'_>,
    ) {
        glue::pipelines::register(event);
        glue::interaction::register_pipelines(event);
    }

    fn register_render_state_modifiers(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterRenderStateModifiersEvent<'_>,
    ) {
        glue::cardboard::render_state_modifiers(event.modifiers);
    }

    fn register_entity_layers(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterEntityLayersEvent<'_>,
    ) {
        glue::worn::layers(event.layers);
        glue::hats::layers(event.layers);
    }

    fn register_client_item_extensions(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterClientItemExtensionsEvent<'_>,
    ) {
        glue::worn::register(event.extensions);
    }

    fn register_item_models(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterItemModelsEvent<'_>,
    ) {
        glue::equipment::register_grip_pose(event);
    }

    fn render_frame_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::RenderFramePreEvent,
    ) {
        glue::equipment::grip_frame();
        for s in SUBSYSTEMS {
            s.render_frame(host, event.world_partial_tick);
        }
    }

    fn camera_distance(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::CameraDistanceEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.camera_distance(event);
        }
    }

    fn register_client_commands(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut crate::platform::RegisterClientCommandsEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.register_client_commands(event.commands);
        }
    }

    fn render_hand(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderHandEvent<'_, '_>,
    ) -> Flow {
        glue::equipment::grip_hand(event.render);
        glue::items::gadgets::render_hand(host, event)
    }

    fn render_arm(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderArmEvent<'_>,
    ) -> Flow {
        glue::worn::render_arm(host, event.left, event.draw)
    }

    fn left_click_empty(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut crate::platform::LeftClickEmptyEvent,
    ) {
        glue::items::client_left_click_empty(host);
    }

    fn register_special_model_renderer(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterSpecialModelRendererEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.special_model_renderers(&mut *event.renderers);
        }
    }

    fn right_click_block(&self, mut host: HostSide, event: &mut RightClickBlockEvent<'_>) -> Flow {
        // `EventPriority.HIGH`.
        if glue::items::wrench_click(&mut host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        until_cancel(|s| s.right_click_block(reborrow(&mut host), event))
    }

    fn right_click_item(&self, mut host: HostSide, event: &mut RightClickItemEvent<'_>) -> Flow {
        until_cancel(|s| s.right_click_item(reborrow(&mut host), event))
    }

    fn left_click_block(&self, host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
        until_cancel(|s| s.left_click_block(host, event))
    }

    fn hopper_pickup_item(
        &self,
        _level: &dyn LevelHost,
        event: &mut crate::platform::HopperPickupItemEvent<'_>,
    ) -> Flow {
        glue::processing::hopper_takes(event)
    }

    /// The controller between two crushing wheels is air in Create: nothing is drawn round it.
    /// A chain looked at is outlined in place of the block (`hideVanillaBlockSelection`), and a
    /// track by its own lines (`TrackBlockOutline`).
    fn block_highlight(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockHighlightEvent,
    ) -> Flow {
        if glue::processing::crusher_client::is_controller(event.state)
            || glue::packages::frog_target::hides_highlight()
            || glue::trains::curve_pick::block_highlight(host, event)
        {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn player_pick_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerPickItemEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.player_pick_item(host, event))
    }

    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        let nothing = (host.players().acting_player())
            .is_some_and(|p| glue::items::gadgets::server_mines_nothing(host, p, event.pos));
        if nothing {
            return Flow::Cancel;
        }
        until_cancel(|s| s.break_block(host, event))
    }

    /// Nor does it crack for who can't break it.
    fn player_break_speed(
        &self,
        host: HostSide,
        event: &mut crate::platform::PlayerBreakSpeedEvent,
    ) -> Flow {
        use glue::items::gadgets;
        let nothing = match host {
            HostSide::Server(host) => {
                let entity = host.entity(event.player);
                let player = entity.and_then(|e| host.living(e)?.player(&*host));
                player.is_some_and(|p| gadgets::server_mines_nothing(host, p, event.pos))
            }
            HostSide::Client(host) => host
                .local_player()
                .filter(|p| p.entity().id() == event.player)
                .is_some_and(|p| gadgets::client_mines_nothing(&*host, p, event.pos)),
        };
        if nothing {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn block_drops(
        &self,
        level: &dyn LevelHost,
        event: &mut crate::platform::BlockDropsEvent<'_>,
    ) -> Flow {
        glue::drops::block_drops(level, event)
    }

    fn loot_table_load(
        &self,
        _context: &dyn crate::platform::DataLoadContext,
        event: &mut crate::platform::LootTableLoadEvent<'_>,
    ) {
        glue::drops::loot_table_load(event);
    }

    fn loot_drops(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::LootDropsEvent<'_, '_>,
    ) {
        glue::drops::loot_drops(host, event);
    }

    fn entity_interact(
        &self,
        mut host: HostSide,
        event: &mut EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        SUBSYSTEMS
            .iter()
            .find_map(|s| s.entity_interact(reborrow(&mut host), event))
    }

    fn entity_interact_specific(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityInteractSpecificEvent<'_>,
    ) -> Flow {
        glue::items::blueprint::interact_at(host, event)
    }

    fn attack_entity(&self, host: &mut dyn ServerHost, event: &mut AttackEntityEvent<'_>) -> Flow {
        until_cancel(|s| s.attack_entity(host, event))
    }

    fn projectile_impact(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ProjectileImpactEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.projectile_impact(host, event))
    }

    fn entity_mount(&self, host: &mut dyn ServerHost, event: &mut EntityMountEvent<'_>) -> Flow {
        until_cancel(|s| s.entity_mount(host, event))
    }

    fn entity_travel_to_dimension(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityTravelToDimensionEvent<'_>,
    ) -> Flow {
        for s in SUBSYSTEMS {
            s.entity_travels(host, event);
        }
        Flow::Continue
    }

    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EntityJoinLevelEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.entity_join_level(host, event))
    }

    fn entity_leave_level(
        &self,
        host: HostSide,
        event: &mut crate::platform::EntityLeaveLevelEvent<'_>,
    ) {
        if let HostSide::Server(host) = host {
            for s in SUBSYSTEMS {
                s.entity_leave_level(&mut *host, event);
            }
        }
    }

    fn living_death_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::LivingDeathPostEvent<'_>,
    ) {
        if let Some(player) = event.player.and_then(|uuid| host.player(uuid)) {
            glue::close_dead_players_menu(host, player);
        }
    }

    fn living_drops(&self, host: &mut dyn ServerHost, event: &mut LivingDropsEvent<'_>) -> Flow {
        until_cancel(|s| s.living_drops(host, event))
    }

    fn enchanted_entity_loot(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EnchantedEntityLootEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.enchanted_entity_loot(host, event);
        }
    }

    fn player_container_open(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerContainerOpenEvent<'_>,
    ) {
        glue::contraptions::container_opened(host, event);
    }

    fn player_container_close(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerContainerCloseEvent<'_>,
    ) {
        glue::contraptions::container_closed(host, event);
    }

    fn player_tick_pre(&self, mut host: HostSide, event: &mut crate::platform::PlayerTickPreEvent) {
        for s in SUBSYSTEMS {
            s.player_tick_pre(reborrow(&mut host), event.player);
        }
    }

    fn player_tick_post(&self, mut host: HostSide, event: &mut PlayerTickPostEvent) {
        for s in SUBSYSTEMS {
            s.player_tick(reborrow(&mut host), event);
        }
    }

    fn living_equipment_change(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::LivingEquipmentChangeEvent<'_>,
    ) {
        glue::equipment::feet_changed(&*host, event);
    }

    /// `HeavyBootsOnPlayerMixin`: diving boots keep their wearer from starting to swim.
    fn can_start_swimming(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut crate::platform::CanStartSwimmingEvent,
    ) -> Option<bool> {
        glue::equipment::can_start_swimming(host, event)
    }

    fn entity_tick_post(
        &self,
        host: HostSide,
        event: &mut crate::platform::EntityTickPostEvent<'_>,
    ) {
        if let HostSide::Server(host) = host {
            glue::equipment::entity_ticked(&*host, event.entity);
            glue::cardboard::entity_ticked(host, event.entity);
            glue::processing::stacks::take_landed(host, event.dimension, event.entity);
        }
    }

    fn entity_move(
        &self,
        context: &dyn crate::platform::LoopContext,
        event: &mut crate::platform::EntityMoveEvent<'_>,
    ) -> Flow {
        if glue::trains::held_move(context.side(), event) == Flow::Cancel {
            return Flow::Cancel;
        }
        glue::processing::moving(context.side(), event);
        glue::contraptions::contacts::moved(context.side(), event);
        Flow::Continue
    }

    fn teleport_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::TeleportCommandEvent<'_>,
    ) -> Flow {
        if !event.cancelled {
            glue::contraptions::contacts::teleporting(host, event.entity);
        }
        Flow::Continue
    }

    fn living_fall(
        &self,
        context: &dyn crate::platform::LoopContext,
        event: &mut crate::platform::LivingFallEvent<'_>,
    ) -> Flow {
        glue::contraptions::contacts::fall(context.side(), event.entity, &mut event.distance);
        Flow::Continue
    }

    fn living_model_posed(
        &self,
        _context: &dyn crate::platform::LoopContext,
        event: &mut crate::platform::LivingModelPosedEvent<'_>,
    ) {
        glue::packages::riding::living_model_posed(event);
    }

    fn humanoid_setup_anim(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::HumanoidSetupAnimEvent<'_>,
    ) {
        glue::packages::riding::humanoid_setup_anim(host, event);
    }

    fn get_arm_pose(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::GetArmPoseEvent<'_>,
    ) -> Option<crate::platform::ArmPose> {
        glue::packages::riding::get_arm_pose(host, event)
            .or_else(|| glue::items::gadgets::get_arm_pose(event))
    }

    fn arm_pose_transform(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::ArmPoseTransformEvent<'_>,
    ) {
        glue::packages::riding::arm_pose_transform(event);
    }

    fn entity_size(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut crate::platform::EntitySizeEvent<'_>,
    ) {
        glue::cardboard::entity_size(host, event);
    }

    fn living_visibility(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut crate::platform::LivingVisibilityEvent,
    ) {
        glue::cardboard::living_visibility(host, event);
    }

    fn living_change_target(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut crate::platform::LivingChangeTargetEvent<'_>,
    ) -> Flow {
        glue::cardboard::change_target(host, event)
    }

    fn render_player_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderPlayerPreEvent<'_>,
    ) -> Flow {
        glue::cardboard::render_player(host, event)
    }

    fn register_gui_layers(
        &self,
        _context: &RegistrationContext,
        event: &mut crate::platform::RegisterGuiLayersEvent<'_>,
    ) {
        glue::cardboard::gui_layers(event.layers);
        event.layers.register(
            "create:remaining_air".into(),
            crate::platform::GuiLayerPlacement::Above("minecraft:air_level".into()),
            Box::new(glue::equipment::air_layer),
        );
    }

    fn living_travel_moved(
        &self,
        context: &dyn crate::platform::LoopContext,
        event: &mut crate::platform::LivingTravelMovedEvent<'_>,
    ) {
        glue::equipment::lava_travel(context, event);
    }

    fn living_breathe(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::LivingBreatheEvent,
    ) {
        glue::equipment::living_breathe(event);
    }

    fn living_incoming_damage(
        &self,
        level: &mut dyn crate::platform::HitHost,
        event: &mut crate::platform::LivingIncomingDamageEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.living_incoming_damage(level, event))
    }

    fn living_knockback(
        &self,
        level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut crate::platform::LivingKnockbackEvent<'_>,
    ) -> Flow {
        for s in SUBSYSTEMS {
            s.living_knockback(level, event);
        }
        Flow::Continue
    }

    fn render_fog(&self, host: &dyn ClientHost, event: &mut crate::platform::RenderFogEvent<'_>) {
        for s in SUBSYSTEMS {
            s.render_fog(host, event);
        }
    }

    /// Each subsystem's usages, run by that subsystem.
    fn register_commands(&self, host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        for (i, s) in SUBSYSTEMS.iter().enumerate() {
            let mut usages = Vec::new();
            s.register_commands(host, &mut usages);
            for usage in usages {
                event
                    .commands
                    .push(usage.executes(move |host, source, command| {
                        let mut call = glue::subsystem::CommandCall {
                            source,
                            command,
                            answer: Ok(1),
                        };
                        match SUBSYSTEMS[i].run_mod_command(host, &mut call) {
                            Flow::Cancel => call.answer,
                            _ => Err(Box::new(crate::platform::Text::literal(
                                "create_debug: unknown arguments",
                            ))),
                        }
                    }));
            }
        }
    }

    /// A column whose ticket level leaves entity ticking (`ChunkLevel` above 31, or unloaded).
    fn chunk_ticket_level_updated(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ChunkTicketLevelUpdatedEvent,
    ) {
        if event.new.level().is_some_and(|l| l <= 31) {
            return;
        }
        let Some(dimension) = event
            .chunk
            .level()
            .dimension()
            .id(&*host)
            .map(|d| d.to_string())
        else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let chunk = event.chunk.pos();
        for s in SUBSYSTEMS {
            s.chunk_left_ticking(&mut lv, chunk);
        }
    }

    fn world_save_start(&self, host: &mut dyn ServerHost, _event: &mut WorldSaveStartEvent) {
        glue::drop_carried(host);
        glue::contraptions::save_moving(host);
        glue::drop_before_save(host);
        glue::contraptions::rejoin::save_starts(host);
        let Some(mut lv) = ServerLevel::new(host, "minecraft:overworld") else {
            return;
        };
        for s in SUBSYSTEMS {
            s.world_save_start(&mut lv);
        }
    }

    fn player_save_to_file(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerSaveToFileEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.player_saved(host, event.player);
        }
    }

    fn entities_load(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::EntitiesLoadEvent<'_>,
    ) {
        if let Some(dim) = world::level_index(event.dimension) {
            for s in SUBSYSTEMS {
                s.entities_loaded(dim, event.chunk);
            }
        }
    }

    fn entities_unload(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::EntitiesUnloadEvent<'_>,
    ) {
        if let Some(dim) = world::known_level_index(event.dimension) {
            for s in SUBSYSTEMS {
                s.entities_unloaded(dim, event.chunk);
            }
        }
    }

    fn item_picked_up_post(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ItemPickedUpPostEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.item_picked_up(host, event.player, event.item.entity());
        }
    }

    fn world_saved(&self, host: &mut dyn ServerHost, event: &mut WorldSavedEvent) {
        let Some(mut lv) = ServerLevel::new(host, "minecraft:overworld") else {
            return;
        };
        for s in SUBSYSTEMS {
            s.world_saved(&mut lv, event.wait);
        }
    }

    fn level_save(&self, host: &mut dyn ServerHost, event: &mut LevelSaveEvent<'_>) {
        for s in SUBSYSTEMS {
            s.level_save(host, event);
        }
    }

    fn input_key(&self, host: &mut dyn ClientHost, event: &mut InputKeyEvent<'_>) {
        for s in SUBSYSTEMS {
            s.input_key(host, event);
        }
        for s in SUBSYSTEMS {
            s.input_handled(host);
        }
    }

    fn mouse_button_post(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut crate::platform::MouseButtonPostEvent,
    ) {
        for s in SUBSYSTEMS {
            s.input_handled(host);
        }
    }

    fn compute_camera_angles(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ComputeCameraAnglesEvent,
    ) {
        for s in SUBSYSTEMS {
            s.compute_camera_angles(host, event);
        }
    }

    fn mouse_scrolling(&self, host: &mut dyn ClientHost, event: &mut MouseScrollingEvent) -> Flow {
        until_cancel(|s| s.mouse_scrolling(host, event))
    }

    fn client_mining_predict(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ClientMiningPredictEvent,
    ) -> Flow {
        until_cancel(|s| s.client_mining_predict(host, event))
    }

    fn interaction_key_mapping_triggered(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        until_cancel(|s| s.interaction_key(host, event))
    }

    fn movement_input_update(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::MovementInputUpdateEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.movement_input_update(host, event.input);
        }
        glue::equipment::sample_movement(event.input);
    }

    fn data_pack_files(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::DataPackFilesEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.data_pack_files(event.files);
        }
    }

    fn client_information_updated(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::ClientInformationUpdatedEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.client_info(event.player, event.new);
        }
    }

    fn living_entity_use_item_tick(
        &self,
        host: HostSide,
        event: &mut crate::platform::LivingEntityUseItemTickEvent<'_>,
    ) -> Flow {
        if let HostSide::Server(host) = host {
            for s in SUBSYSTEMS {
                s.use_item_tick(&mut *host, event);
            }
        }
        Flow::Continue
    }

    fn living_entity_use_item_finish(
        &self,
        host: HostSide,
        event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
    ) {
        if let HostSide::Server(host) = host {
            for s in SUBSYSTEMS {
                s.use_item_finished(&mut *host, event);
            }
        }
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.submit_custom_geometry(host, event);
        }
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        crate::glue::subsystem::clear_prepared_overlays();
        for s in SUBSYSTEMS {
            s.prepare_render_buffers(host, event);
        }
    }

    fn render_level_stage(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderLevelStageEvent<'_>,
    ) {
        crate::glue::subsystem::draw_prepared_overlays(event);
        for s in SUBSYSTEMS {
            s.render_level_stage(host, event);
        }
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        for s in SUBSYSTEMS {
            s.render_gui_post(host, event);
        }
    }

    fn mod_container_viewers(
        &self,
        host: &mut dyn ServerHost,
        event: &mut ModContainerViewersEvent<'_>,
    ) {
        for s in SUBSYSTEMS {
            s.mod_container_viewers(host, event);
        }
    }

    fn add_server_reload_listeners(
        &self,
        _cx: &dyn crate::platform::ReloadContext,
        event: &mut crate::platform::AddServerReloadListenersEvent<'_>,
    ) {
        glue::items::add_reload_listeners(event.listeners);
    }

    fn player_item_smithed(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerItemSmithedEvent<'_>,
    ) {
        glue::advancements::item_smithed(host, event);
    }

    fn item_tooltip(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ItemTooltipEvent<'_>,
    ) {
        glue::items::item_tooltip(host, event);
        glue::ponder::item_tooltip(host, event);
    }

    fn render_tooltip_texture(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderTooltipTextureEvent<'_>,
    ) {
        glue::ponder::tooltip_texture(host, event);
    }

    fn client_pause_change_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::ClientPauseChangePreEvent,
    ) -> Flow {
        glue::settings_screen::pause_change(&*host, event)
    }

    fn screen_init_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenInitPostEvent<'_>,
    ) {
        glue::trains::gui::mouse_button(None);
        glue::settings_screen::screen_init(host, event);
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        glue::closing::drawn(event.screen.menu);
        for s in SUBSYSTEMS {
            s.screen_render_post(host, event);
        }
    }

    fn screen_mouse_button_pressed_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        glue::trains::gui::mouse_button(Some(event.button));
        event.double_click |= glue::text_box::double_click(event.button);
        let flow = until_cancel(|s| s.screen_mouse_pressed(&*host, event));
        glue::text_box::pressed(event.button, flow == Flow::Cancel);
        flow
    }

    fn screen_mouse_button_released_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        glue::trains::gui::mouse_button(None);
        until_cancel(|s| s.screen_mouse_released(&*host, event))
    }

    fn screen_mouse_dragged_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::ScreenMouseDraggedPreEvent<'_>,
    ) -> Flow {
        glue::text_box::dragged(&*host, event.button, event.screen.mouse)
    }

    fn screen_mouse_scrolled_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.screen_mouse_scrolled(&*host, event))
    }

    fn screen_key_pressed_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        match until_cancel(|s| s.screen_key_pressed(&*host, event)) {
            Flow::Continue => glue::keys::inventory_closes(&*host, event.key),
            taken => taken,
        }
    }

    fn screen_key_released_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::ScreenKeyReleasedPreEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.screen_key_released(&*host, event))
    }

    fn screen_char_typed_pre(
        &self,
        host: &mut dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        until_cancel(|s| s.screen_char_typed(&*host, event))
    }

    fn screen_closing(&self, host: &dyn ClientHost, event: &mut ScreenClosingEvent<'_>) {
        glue::closing::closing(host, event.screen);
    }

    fn client_level_load(&self, host: &mut dyn ClientHost, _event: &mut ClientLevelLoadEvent<'_>) {
        // Build the client's block-state table (and alias mappings) with its level, so aliases
        // read as Create's blocks in every draw and pick from the first frame, and decide which
        // registered track materials the game's registries have and which curve model blocks
        // their curves draw.
        let _ = glue::client_table(&*host, |_| ());
        let _ = glue::trains::track_materials::check(&*host);
        glue::decor::ladders::level_loaded();
    }

    fn client_level_unload(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut ClientLevelUnloadEvent<'_>,
    ) {
        glue::client_reset(host);
    }

    fn client_player_logging_out(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut ClientPlayerLoggingOutEvent,
    ) {
        for s in SUBSYSTEMS {
            s.client_logging_out();
        }
    }

    fn client_setup(
        &self,
        cx: &mut dyn crate::platform::ClientSetupContext,
        _event: &mut crate::platform::ClientSetupEvent,
    ) {
        glue::pipelines::bind_steam_jets(cx.render_assets());
        glue::logistics::shadow::bind(cx.render_assets());
    }

    /// Refresh handles and models after a new resource generation is published.
    fn client_resources_reloaded(
        &self,
        cx: &dyn crate::platform::ClientReloadHost,
        _event: &mut crate::platform::ClientResourcesReloadedEvent,
    ) {
        glue::models::forget();
        glue::contraptions::joined::forget();
        glue::stock::shop::resources_reloaded();
        glue::processing::client::resources_reloaded();
        glue::schematics::forget_models();
        glue::pipelines::bind_steam_jets(cx.render_assets());
        glue::logistics::shadow::bind(cx.render_assets());
    }
}

/// Asks each subsystem in order until one cancels.
fn until_cancel(mut f: impl FnMut(&dyn glue::subsystem::Subsystem) -> Flow) -> Flow {
    for s in SUBSYSTEMS {
        if let Flow::Cancel = f(*s) {
            return Flow::Cancel;
        }
    }
    Flow::Continue
}

/// The same host again, for the next subsystem.
fn reborrow<'a>(host: &'a mut HostSide<'_>) -> HostSide<'a> {
    match host {
        HostSide::Server(h) => HostSide::Server(&mut **h),
        HostSide::Client(h) => HostSide::Client(&mut **h),
    }
}

/// Every Create block's part: the engine's per-block moments. Subsystems attach their own
/// parts to their own blocks for the rest.
struct CreateBlock;

#[crate::platform::sunrise_part]
impl BlockPart for CreateBlock {
    /// A neighbour of a Create block changed (`neighborChanged`). Runs inside the write: a
    /// clutch or gearshift follows its signal at once; the subsystems note it and act in the
    /// level tick.
    fn neighbor_changed(&self, level: &mut dyn LevelWriteHost, event: &mut NeighborChangedEvent) {
        let Some(state) = states::id(event.state) else {
            return;
        };
        let Some(dim) = world::level_index(event.dimension.key().id()) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        glue::kinetics::transmission_neighbor_changed(level, dim, pos, state);
        for s in SUBSYSTEMS {
            s.neighbor_changed(dim, pos, state);
        }
    }

    /// `LevelRendererMixin`: a crack on one part of a multiblock shows on its other parts.
    fn break_progress_positions(
        &self,
        host: &mut dyn ClientHost,
        event: &mut BreakProgressPositionsEvent<'_>,
    ) {
        glue::cracks::positions(&*host, event);
    }
}

/// The blocks whose `shouldCheckWeakPower` returns false in Create
/// (`create_engine::weak_power`): the power they receive is read through them by nothing beside
/// them, so a lever on a sequenced gearshift powers no clutch next to it.
struct NoWeakPower;

#[crate::platform::sunrise_part]
impl BlockPart for NoWeakPower {
    fn should_check_weak_power(
        &self,
        _host: &dyn LevelHost,
        event: &mut ShouldCheckWeakPowerEvent,
    ) {
        event.check = false;
    }
}

/// `getBlockPathType` of the blocks that have their own (`create_engine::mob_paths::way`).
struct MobsWay(create_engine::mob_paths::Way);

#[crate::platform::sunrise_part]
impl BlockPart for MobsWay {
    fn block_path_type(
        &self,
        _level: &dyn LevelHost,
        _event: &mut crate::platform::BlockPathTypeEvent,
    ) -> Option<crate::platform::PathType> {
        use create_engine::mob_paths::Way;
        Some(match self.0 {
            Way::Rail => crate::platform::PathType::Rail,
            Way::Damage => crate::platform::PathType::Damaging,
        })
    }
}

/// The blocks whose `isPathfindable` is false (`create_engine::mob_paths::closed`).
struct NoWayThrough;

#[crate::platform::sunrise_part]
impl BlockPart for NoWayThrough {
    fn is_pathfindable(
        &self,
        _host: &dyn crate::platform::Host,
        event: &mut crate::platform::IsPathfindableEvent,
    ) {
        event.pathfindable = false;
    }
}
