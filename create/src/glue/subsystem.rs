//! What each part of the glue (kinetics, logistics, processing...) takes part in.
//!
//! `lib.rs` implements each hook once and hands it to every subsystem in `SUBSYSTEMS` order,
//! which is also the order their level ticks run in (Create's own: block entities in the order
//! of the systems that hold them). A subsystem implements only what it needs; the rest are the
//! default no-ops. Adding a moment means adding a method here and its one call in `lib.rs`.
//!
//! The global hooks several subsystems share take the hook's own host and event, so a
//! subsystem reads them as the API documents them: `lib.rs` calls each subsystem in order and
//! stops at the first `Flow::Cancel` (or the first `Some` for a replacement). A moment that
//! belongs to one block, item or block entity is not here: the subsystem attaches its own Part
//! to its own blocks in `register` (a block may carry several Parts).

use super::server::ServerLevel;
use crate::platform::{
    AttackEntityEvent, BreakBlockEvent, ClientHost, Compound, EntityInteractEvent,
    EntityJoinLevelEvent, EntityMountEvent, EntityRef, Flow, HostSide, InputKeyEvent,
    InteractionKeyMappingTriggeredEvent, InteractionResult, LeftClickBlockEvent, LevelSaveEvent,
    ModContainerViewersEvent, MouseScrollingEvent, PlayerRef, PlayerTickPostEvent, Registrar,
    RegistrationContext, RenderGuiPostEvent, RightClickBlockEvent, RightClickItemEvent,
    ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent,
    ScreenMouseButtonReleasedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ScreenView, ServerHost,
};
use std::cell::RefCell;

thread_local! {
    /// The frame's overlay batches, prepared in `prepare_render_buffers` for `render_level_stage`
    /// (classic `AfterTranslucentBlocks` or the three `OitTranslucent` sub-passes under improved
    /// transparency).
    static PREPARED: RefCell<Vec<(crate::platform::RenderLevelStage, crate::platform::PreparedWorldDraw)>> =
        const { RefCell::new(Vec::new()) };
}

/// Which render-level stages carry translucent overlays for `view`: `AfterTranslucentBlocks` in
/// classic transparency, or all three `OitTranslucent` sub-passes when improved transparency
/// (OIT) is active.
fn overlay_stages(
    view: &crate::platform::WorldRenderView<'_>,
) -> &'static [crate::platform::RenderLevelStage] {
    use crate::platform::{OitStage, RenderLevelStage};
    const CLASSIC: &[RenderLevelStage] = &[RenderLevelStage::AfterTranslucentBlocks];
    const OIT: &[RenderLevelStage] = &[
        RenderLevelStage::OitTranslucent(OitStage::DepthBounds),
        RenderLevelStage::OitTranslucent(OitStage::Transmittance),
        RenderLevelStage::OitTranslucent(OitStage::Accumulate),
    ];
    if view.improved_transparency {
        OIT
    } else {
        CLASSIC
    }
}

/// Drops last frame's prepared overlays (`Hooks::prepare_render_buffers`, before any subsystem
/// prepares).
pub(crate) fn clear_prepared_overlays() {
    PREPARED.with_borrow_mut(Vec::clear);
}

/// Prepares `lines` for each overlay stage of this frame.
pub(crate) fn prepare_lines(
    event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    lines: &[crate::platform::WorldLine],
) {
    if lines.is_empty() {
        return;
    }
    for &stage in overlay_stages(event.view) {
        if let Ok(batch) = event.context.lines(stage, lines) {
            PREPARED.with_borrow_mut(|p| p.push((stage, batch)));
        }
    }
}

/// Prepares `quads` for each overlay stage of this frame.
pub(crate) fn prepare_quads(
    event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    quads: &[crate::platform::WorldQuad],
) {
    if quads.is_empty() {
        return;
    }
    for &stage in overlay_stages(event.view) {
        if let Ok(batch) = event.context.quads(stage, quads) {
            PREPARED.with_borrow_mut(|p| p.push((stage, batch)));
        }
    }
}

/// Draws the overlays prepared for `event.stage` (`Hooks::render_level_stage`, before any
/// subsystem's own stage work).
pub(crate) fn draw_prepared_overlays(event: &mut crate::platform::RenderLevelStageEvent<'_>) {
    let mut batches = Vec::new();
    PREPARED.with_borrow_mut(|prepared| {
        let mut i = 0;
        while i < prepared.len() {
            if prepared[i].0 == event.stage {
                batches.push(prepared.remove(i).1);
            } else {
                i += 1;
            }
        }
    });
    if batches.is_empty() {
        return;
    }
    match event.context.pass() {
        crate::platform::StagePass::World(pass) => {
            for batch in batches {
                let _ = pass.draw(batch);
            }
        }
        crate::platform::StagePass::Oit(_, pass) => {
            for batch in batches {
                let _ = pass.draw(batch);
            }
        }
        crate::platform::StagePass::None => {}
    }
}

/// A block about to be placed (`Hooks::entity_place`, or a placement the glue makes itself).
pub struct Placed {
    pub placer: Option<crate::platform::EntityRef>,
    pub pos: crate::platform::BlockPos,
    pub state: crate::platform::BlockState,
    pub cancelled: bool,
}

/// A command a subsystem registered, as its executor is given it.
pub struct CommandCall<'a> {
    pub source: &'a crate::platform::CommandSource,
    pub command: &'a crate::platform::CommandInvocation,
    /// What a handled command answers: its result, or the error it failed with. 1 unless set.
    pub answer: Result<i32, Box<crate::platform::Text>>,
}

pub trait Subsystem: Sync {
    /// Its registrations: parts, block entity types, payloads, commands. Once per game.
    fn register(&self, _r: &mut dyn Registrar, _cx: &RegistrationContext) {}

    /// Create's world opened on this server thread (the engine's world exists).
    fn world_opened(&self, _host: &mut dyn ServerHost) {}

    /// The world closed: drop everything kept for it.
    fn world_closed(&self) {}

    /// The server is stopping (`Hooks::server_stopping`), before its levels close and their
    /// entities leave: they are not removed, and what they hold must survive.
    fn server_stopping(&self) {}

    /// `Hooks::tags_updated` for the server's data load: its recipes and tags are published (first open and
    /// each data reload). Caches of recipes are rebuilt here.
    fn tags_updated(&self, _cx: &dyn crate::platform::ReloadContext) {}

    /// A committed block change in level `dim`, in engine ids (0 for any block not Create's).
    /// At least one of `old` and `new` is Create's. Runs inside the write: change the world from
    /// the level tick, not here.
    fn block_changed(
        &self,
        _dim: usize,
        _pos: [i32; 3],
        _old: u32,
        _new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
    }

    /// A moving structure broke the Create block `old` at `pos` to land there. True when what
    /// this subsystem kept for it is gone now, so that what lands can be given back its own:
    /// [`block_changed`](Self::block_changed), which comes later, then tells only of the landing
    /// block.
    fn broken_for_landing(&self, _lv: &mut ServerLevel<'_>, _pos: [i32; 3], _old: u32) -> bool {
        false
    }

    /// The Create block at `pos` went and its block entity with it, for another block or for one
    /// that lands there: what its clients were last shown says nothing of what stands there next.
    fn entity_gone(&self, _dim: usize, _pos: [i32; 3]) {}

    /// A neighbour of the Create block `state` at `pos` changed. Inside the write, as above.
    fn neighbor_changed(&self, _dim: usize, _pos: [i32; 3], _state: u32) {}

    /// A column came into level `lv` with what was saved for it (`chunk_data_save`), before
    /// its blocks are found and their block entities' data is read (`load_entity`).
    fn chunk_load(&self, _lv: &mut ServerLevel<'_>, _chunk: [i32; 2], _data: &Compound) {}

    /// What to keep for column `chunk` of level `dim`: written into the column's attachment.
    fn chunk_data_save(&self, _lv: &ServerLevel<'_>, _chunk: [i32; 2], _data: &mut Compound) {}

    /// A column left level `dim`.
    fn chunk_unload(&self, _dim: usize, _chunk: [i32; 2]) {}

    /// Column `chunk` of level `lv` stopped ticking entities (`Hooks::chunk_ticket_level_updated`
    /// to a level above 31), before the game unloads its entities.
    fn chunk_left_ticking(&self, _lv: &mut ServerLevel<'_>, _chunk: [i32; 2]) {}

    /// The entities saved with `chunk` came into level `dim`, or there were none. Not told of the
    /// chunks that load as the server prepares its levels (`Hooks::entities_load`).
    fn entities_loaded(&self, _dim: usize, _chunk: [i32; 2]) {}

    /// The entities of `chunk` in level `dim` left the world and are queued to be written, outside
    /// a world save (`Hooks::entities_unload`).
    fn entities_unloaded(&self, _dim: usize, _chunk: [i32; 2]) {}

    /// The file of `player`'s own data was written (`Hooks::player_save_to_file`).
    fn player_saved(&self, _host: &mut dyn ServerHost, _player: u128) {}

    /// `player` picked up the item entity `item`, all of it or a part
    /// (`Hooks::item_picked_up_post`).
    fn item_picked_up(&self, _host: &mut dyn ServerHost, _player: u128, _item: EntityRef) {}

    /// `SmartBlockEntity.write`: the fields of this subsystem's block entities in column `chunk`,
    /// each under its own position in `out` (see `entity_data`).
    fn save_entities(
        &self,
        _lv: &ServerLevel<'_>,
        _chunk: [i32; 2],
        _out: &mut super::entity_data::Entities,
    ) {
    }

    /// `SmartBlockEntity.read`: the block entity of `block` at `pos` loaded `tag` (its
    /// [`saved_keys`](Self::saved_keys) only), from a save, `/data` or an item's data.
    fn load_entity(
        &self,
        _lv: &mut ServerLevel<'_>,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _tag: &Compound,
    ) {
    }

    /// As [`load_entity`](Self::load_entity), for one that came with its column.
    fn load_saved(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        self.load_entity(lv, pos, block, tag);
    }

    /// As [`load_entity`](Self::load_entity), for one placed since: the data may be another's, of
    /// the same place in another level too.
    fn load_placed(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        self.load_entity(lv, pos, block, tag);
    }

    /// The `block` at `pos` goes with data it loaded not read yet, which says what it holds: what
    /// this subsystem has of that goes, and doesn't drop. What [`read_leaving`](Self::read_leaving)
    /// replaces can stay.
    fn forget_held(&self, _dim: usize, _pos: [i32; 3], _block: create_engine::Block) {}

    /// The `block` at `pos` goes, its data not read yet: what it holds by `tag` is read now, to go
    /// with it as it would a tick later. There is no level at hand: what takes one to read waits
    /// for [`drop_unread`](Self::drop_unread).
    fn read_leaving(
        &self,
        _dim: usize,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _tag: &Compound,
    ) {
    }

    /// The rest of what such a `block` held by `tag` drops. It went from `pos` since the last
    /// pass, where another block may stand by now. `cleared`: a command emptied it first
    /// (`Clearable.tryClear`).
    fn drop_unread(
        &self,
        _lv: &mut ServerLevel<'_>,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _tag: &Compound,
        _cleared: bool,
    ) {
    }

    /// Whether [`load_entity`](Self::load_entity) itself sees to a block gone before its data
    /// was read.
    fn reads_gone(&self) -> bool {
        false
    }

    /// `SmartBlockEntity.write` as the block entity's data is saved (`saveAdditional`): the
    /// fields of `block` at `pos` in level `dim` that count down without a change of their own
    /// (a cooldown, a timer) are written over `fields` from the live state at game time `now`,
    /// as the record [`save_entities`](Self::save_entities) made may be older. Numbers only: the
    /// save hook reaches no registry, and it only reads the engine (the host is read-only).
    fn live_fields(
        &self,
        _dim: usize,
        _now: i64,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _fields: &mut Compound,
    ) {
    }

    /// The keys [`save_entities`](Self::save_entities) writes for a block entity of `block`.
    fn saved_keys(&self, _block: create_engine::Block) -> &'static [&'static str] {
        &[]
    }

    /// Leaves in `fields`, saved by a `block`, what a copy of it elsewhere has: not what belongs
    /// to the place it was at or to what it was running there (`KineticBlockEntity.read` with
    /// `wasMoved`).
    fn copied(&self, _block: create_engine::Block, _fields: &mut Compound) {}

    /// Takes out of `fields`, saved by a `block`, how far along it is, which changes every tick as
    /// it works: where nothing else changed, what copies of it have isn't written again.
    fn steady(&self, _block: create_engine::Block, _fields: &mut Compound) {}

    /// A moving structure is about to take the blocks at `positions` away, each then through
    /// [`carry_out`](Self::carry_out): what this subsystem keeps for one may depend on which of
    /// its neighbours ride with it.
    fn carry_begin(
        &self,
        _lv: &mut ServerLevel<'_>,
        _positions: &std::collections::HashSet<[i32; 3]>,
    ) {
    }

    /// A moving structure takes Create block `block` at `pos` away (`Contraption.addBlock`
    /// keeps its block entity's NBT in `StructureBlockInfo.nbt`): what this subsystem keeps for
    /// it goes into `out` under the subsystem's own keys and leaves its tables, so the block's
    /// removal drops nothing. Called before the block leaves the world.
    fn carry_out(
        &self,
        _lv: &mut ServerLevel<'_>,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _out: &mut Compound,
    ) {
    }

    /// What [`carry_out`](Self::carry_out) would write for a `block` of `state` whose block entity has the
    /// fields `own` ([`save_entities`](Self::save_entities)): one that rides without having stood
    /// in this world.
    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        _block: create_engine::Block,
        _own: &Compound,
        _out: &mut Compound,
    ) {
    }

    /// Draws what a block entity riding a moving structure holds, under the structure's pose
    /// at the block (`BlockEntityRenderHelper.renderBlockEntities` with the contraption's update
    /// tags): `event.entity.nbt` is the block entity's data as the structure took it (its synced
    /// keys, its stacks under `Items`, and what [`carry_out`](Self::carry_out) wrote under
    /// `Carried`); `event.pos` keys nothing in the world (it stands for the block in the
    /// subsystem's own client tables), and `keep` is the structure's to call. Whether what it
    /// drew is still moving, and so is drawn again.
    fn draw_carried(
        &self,
        _host: &dyn ClientHost,
        _block: create_engine::Block,
        _event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        false
    }

    /// The synced keys that tell of a movement under way (a bell ringing, a flap swinging): a
    /// riding block entity doesn't tick, so it is drawn without them.
    fn passing_keys(&self) -> &'static [&'static str] {
        &[]
    }

    /// The blocks [`draw_carried`](Self::draw_carried) drew at `positions` are no longer drawn.
    fn forget_carried(&self, _positions: &[[i32; 3]]) {}

    /// The block [`carry_out`](Self::carry_out) took goes back at `pos`, turned by `turn`
    /// (`addBlocksToWorld` loads the NBT into the block entity placed there, and
    /// `TransformableBlockEntity.transform` turns what points somewhere): what it wrote, in
    /// `data`. Called just before the block is placed, as a column's saved data is read before
    /// its blocks are found, so the block takes it as it would from a save (a moving structure
    /// saved with the world keeps `data`).
    fn carry_in(
        &self,
        _lv: &mut ServerLevel<'_>,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
    }

    /// The stacks in what [`carry_out`](Self::carry_out) wrote, for a block that could not go back:
    /// they drop where it would have stood.
    fn carry_drops(
        &self,
        _lv: &ServerLevel<'_>,
        _data: &Compound,
    ) -> Vec<crate::platform::ItemStack> {
        Vec::new()
    }

    /// A block that could not go back is gone, with what [`carry_out`](Self::carry_out) wrote.
    fn carry_lost(&self, _data: &Compound) {}

    /// The part at `pos` of `lv` turns at a new speed (`KineticBlockEntity.onSpeedChanged`), in
    /// this tick's solve.
    fn speed_changed(&self, _lv: &mut ServerLevel<'_>, _pos: [i32; 3], _speed: f32) {}

    /// The keys of a `create:kinetic` block entity's data this subsystem keeps for clients
    /// (sent with the parts' speeds in its update tag).
    fn synced_keys(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether this subsystem draws part `part` of `block` itself, so the kinetic renderer
    /// leaves it out (a gauge's dial, a flywheel's easing wheel).
    fn draws_itself(
        &self,
        _block: create_engine::Block,
        _part: &create_engine::client::Draw,
    ) -> bool {
        false
    }

    /// Whether this subsystem animates the `create:kinetic` block entity at `pos` this frame
    /// (a moving arm, a sliding structure): its drawing is then not kept, and every part on it is
    /// drawn again next frame.
    fn animated(
        &self,
        _block: create_engine::Block,
        _pos: [i32; 3],
        _entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        false
    }

    /// `Hooks::map_decorations`: the icons a mod puts on a map as it is drawn.
    fn map_decorations(
        &self,
        _host: &dyn crate::platform::ClientHost,
        _event: &mut crate::platform::MapDecorationsEvent<'_>,
    ) {
    }

    /// `Hooks::client_chunk_unload`: a client chunk left the view.
    fn client_chunk_unload(&self, _chunk: [i32; 2]) {}

    /// `columns` came into `player`'s view: they are told what this subsystem keeps for clients of
    /// the blocks there, which later changes tell only those watching (`nearby::by_watchers`).
    fn show_columns(
        &self,
        _lv: &mut ServerLevel<'_>,
        _player: PlayerRef,
        _columns: &super::nearby::Columns,
    ) {
    }

    /// The other side of [`show_columns`](Self::show_columns): this client drops what it was told
    /// of the blocks in `columns`.
    fn forget_columns(&self, _columns: &super::nearby::Columns) {}

    /// After a server level's tick.
    fn level_tick(&self, _lv: &mut ServerLevel<'_>) {}

    /// As a server level's turn begins, once the data of its columns come in is read, before
    /// anything of it ticks: what the files say happened since the columns were written is made
    /// so.
    fn level_turn_begins(&self, _lv: &mut ServerLevel<'_>) {}

    /// Drops what blocks gone since held, whether there was any. It runs before the level's tick
    /// and before a save, either of which can write the column without the block, and maybe again
    /// for what that breaks.
    fn drop_gone(&self, _lv: &mut ServerLevel<'_>) -> bool {
        false
    }

    /// Instead of `level_tick` in a server tick in which the game doesn't tick the level (nobody
    /// is there and nothing is force-loaded): what Create runs from `LevelTickEvent.Post`, which
    /// vanilla posts for every level all the same. The level can be read, not written.
    fn idle_tick(&self, _lv: &mut ServerLevel<'_>) {}

    /// `Hooks::world_save_start`, with the overworld: `SavedData` written in this save.
    fn world_save_start(&self, _overworld: &mut ServerLevel<'_>) {}

    /// `Hooks::world_saved`, with the overworld: the save ended, `flushed` when all of it is on
    /// the disk.
    fn world_saved(&self, _overworld: &mut ServerLevel<'_>, _flushed: bool) {}

    /// Publish live entity state after every subsystem has finished mutating the level.
    /// Like Create's BlockEntity.write, this must observe the final state, including
    /// transfers from subsystems that run later than the entity's own tick.
    fn write_entities(&self, _lv: &mut ServerLevel<'_>) {}

    /// Whether `level_tick` runs while the server is frozen (`/tick freeze`): only for what
    /// Create ticks from `LevelTickEvent` rather than from block entities.
    fn runs_frozen(&self) -> bool {
        false
    }

    /// A world fluid's scheduled tick is about to run (`FlowingFluid.tick`): set `cancelled` to
    /// skip it. Read-only: what changes is done from the next `level_tick`.
    fn fluid_tick(
        &self,
        _level: &dyn crate::platform::LevelHost,
        _event: &mut crate::platform::FluidTickEvent<'_>,
    ) {
    }

    /// A world fluid is asked whether it may flow one step sideways (`FlowingFluid.canPassThrough`):
    /// set `passes` to false to close that side. Read-only, and asked often: answer from reads.
    fn fluid_passage(
        &self,
        _level: &dyn crate::platform::LevelHost,
        _event: &mut crate::platform::FluidPassageEvent<'_>,
    ) {
    }

    /// An item on the belt segment at `segment` reaches its middle (`locked` false:
    /// `BeltProcessingBehaviour.handleReceivedItem`) or is held there (`handleHeldItem`): what
    /// a machine above it does. The first subsystem to answer acts; None when it has none there.
    fn belt_process(
        &self,
        _lv: &mut ServerLevel<'_>,
        _segment: [i32; 3],
        _item: &mut create_engine::belt::Item,
        _locked: bool,
    ) -> Option<create_engine::belt::Process> {
        None
    }

    /// A player joined the server.
    fn player_joined(&self, _host: &mut dyn ServerHost, _player: PlayerRef) {}

    /// A player came into another level (a portal, a teleport) or a new body in the world (a
    /// respawn): what a client keeps for the level it is in is sent again.
    fn player_entered_level(&self, _host: &mut dyn ServerHost, _player: PlayerRef) {}

    /// `player`'s client was given `entity`. The game is walking its tracker: send, but change no
    /// entity.
    fn player_start_tracking(&self, _host: &mut dyn ServerHost, _player: u128, _entity: u32) {}

    /// `player`'s client was told to forget `entity`; either may be gone. As above.
    fn player_stop_tracking(&self, _host: &mut dyn ServerHost, _player: u128, _entity: u32) {}

    /// Bytes on one of Create's channels from a player's client. True when this subsystem owns
    /// `channel` (the others are not asked).
    fn client_message(
        &self,
        _host: &mut dyn ServerHost,
        _player: PlayerRef,
        _channel: &str,
        _data: &[u8],
    ) -> bool {
        false
    }

    /// Bytes on one of Create's channels from the server, on the client. True when this
    /// subsystem owns `channel`.
    fn server_message(&self, _host: &mut dyn ClientHost, _channel: &str, _data: &[u8]) -> bool {
        false
    }

    /// Each tick of a client's level.
    fn client_tick(&self, _host: &mut dyn ClientHost) {}

    /// The model files (no block state names them) this subsystem's renderers draw through
    /// `RenderAssets::model`, baked on every resource load (`standalone_models`).
    fn standalone_models(&self, _models: &mut Vec<String>) {}

    /// The client left its world: drop what it kept.
    fn client_reset(&self) {}

    /// `Hooks::client_player_logging_out`: the client leaves its server, not only its level.
    fn client_logging_out(&self) {}

    /// `MultiPosDestructionHandler.getExtraPositions`: the other parts of the multiblock the
    /// Create block `block` in state `info` at `pos` of a client's level `level` belongs to,
    /// which a crack on it is drawn on too (`glue::cracks`); `None` for a block that is no part
    /// of one. Read-only.
    fn crack_parts(
        &self,
        _host: &dyn ClientHost,
        _level: crate::platform::LevelRef,
        _block: create_engine::Block,
        _pos: [i32; 3],
        _info: &create_engine::parts::StateInfo,
    ) -> Option<Vec<[i32; 3]>> {
        None
    }

    /// `Hooks::register_particle_providers`: the mod's particle types moved by code.
    fn particle_providers(&self, _providers: &mut dyn crate::platform::ParticleProviders) {}

    /// `Hooks::register_entity_renderers`: the mod's own entity models.
    fn entity_renderers(&self, _renderers: &mut dyn crate::platform::EntityRenderers) {}

    /// `Hooks::register_special_model_renderer`: the special item models the mod draws.
    fn special_model_renderers(&self, _renderers: &mut dyn crate::platform::SpecialModelRenderers) {
    }

    /// `Hooks::model_baking_completed`: resolve the standalone models drawn from now on.
    fn models_baked(&self, _host: &mut dyn ClientHost) {}

    /// `Hooks::entity_place`: a block is about to be placed.
    fn entity_place(&self, _host: &mut dyn ServerHost, _event: &mut Placed) -> Flow {
        Flow::Continue
    }

    /// A wand of symmetry is about to put down a mirror image of a block its player placed, or a
    /// deployer a block of its schematic.
    fn image_place(&self, _host: &mut dyn ServerHost, _event: &mut Placed) -> Flow {
        Flow::Continue
    }

    /// `Hooks::right_click_block`, on either side.
    fn right_click_block(&self, _host: HostSide, _event: &mut RightClickBlockEvent<'_>) -> Flow {
        Flow::Continue
    }

    /// `Hooks::right_click_item`, on either side.
    fn right_click_item(&self, _host: HostSide, _event: &mut RightClickItemEvent<'_>) -> Flow {
        Flow::Continue
    }

    /// `Hooks::left_click_block`.
    fn left_click_block(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut LeftClickBlockEvent,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::player_pick_item`: a server player picks an item from a block or an entity.
    fn player_pick_item(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::PlayerPickItemEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::break_block`: a player breaks a block.
    fn break_block(&self, _host: &mut dyn ServerHost, _event: &mut BreakBlockEvent<'_>) -> Flow {
        Flow::Continue
    }

    /// `Hooks::entity_interact`: a player right-clicks an entity. The first `Some` wins.
    fn entity_interact(
        &self,
        _host: HostSide,
        _event: &mut EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        None
    }

    /// `Hooks::projectile_impact`: a projectile hit something; cancel to take the hit.
    fn projectile_impact(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::ProjectileImpactEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::attack_entity`.
    fn attack_entity(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut AttackEntityEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// A dying entity's whole drop list, after its loot tables and extra drops.
    fn living_drops(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::LivingDropsEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// An entity's loot table reads an enchantment's level.
    fn enchanted_entity_loot(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::EnchantedEntityLootEvent<'_>,
    ) {
    }

    /// `Hooks::entity_mount`: an entity mounts or dismounts.
    fn entity_mount(&self, _host: &mut dyn ServerHost, _event: &mut EntityMountEvent<'_>) -> Flow {
        Flow::Continue
    }

    /// `Hooks::entity_travel_to_dimension`: an entity is about to go through a portal or to another
    /// level by command.
    fn entity_travels(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::EntityTravelToDimensionEvent<'_>,
    ) {
    }

    /// `Hooks::player_tick_pre`, on either side.
    fn player_tick_pre(&self, _host: HostSide, _player: crate::platform::PlayerRef) {}

    /// `Hooks::player_tick_post`, on either side.
    fn player_tick(&self, _host: HostSide, _event: &mut PlayerTickPostEvent) {}

    /// `Hooks::living_incoming_damage`: a living entity is about to be hurt; the first
    /// subsystem to answer `Flow::Cancel` spares it.
    fn living_incoming_damage(
        &self,
        _level: &mut dyn crate::platform::HitHost,
        _event: &mut crate::platform::LivingIncomingDamageEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::render_fog`: the world's fog on a client, before it is drawn.
    fn render_fog(&self, _host: &dyn ClientHost, _event: &mut crate::platform::RenderFogEvent<'_>) {
    }

    /// `LivingKnockBackEvent`: a living entity is about to be pushed.
    fn living_knockback(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        _event: &mut crate::platform::LivingKnockbackEvent<'_>,
    ) {
    }

    /// `Hooks::register_commands`: this subsystem's usages, each run by its
    /// [`run_mod_command`](Self::run_mod_command).
    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        _commands: &mut Vec<crate::platform::Command>,
    ) {
    }

    /// One of this subsystem's commands ran: `Flow::Cancel` when it handled it.
    fn run_mod_command(&self, _host: &mut dyn ServerHost, _event: &mut CommandCall<'_>) -> Flow {
        Flow::Continue
    }

    /// `Hooks::level_save`.
    fn level_save(&self, _host: &mut dyn ServerHost, _event: &mut LevelSaveEvent<'_>) {}

    /// `Hooks::input_key`, on the client.
    fn input_key(&self, _host: &mut dyn ClientHost, _event: &mut InputKeyEvent<'_>) {}

    /// `Hooks::render_frame_pre`: a frame is about to be drawn, `partial` of the way from the
    /// world's last tick to its next.
    fn render_frame(&self, _host: &mut dyn ClientHost, _partial: f32) {}

    /// `Hooks::camera_distance`: how far off the third-person camera stands.
    fn camera_distance(&self, _event: &mut crate::platform::CameraDistanceEvent<'_>) {}

    /// `Hooks::register_client_commands`: the client's own commands.
    fn register_client_commands(
        &self,
        _commands: &mut Vec<crate::platform::ClientCommandRegistration>,
    ) {
    }

    /// `Hooks::compute_camera_angles`, on the client: the camera's turn this frame.
    fn compute_camera_angles(
        &self,
        _host: &dyn ClientHost,
        _event: &mut crate::platform::ComputeCameraAnglesEvent,
    ) {
    }

    /// `Hooks::mouse_scrolling`, on the client: `Flow::Cancel` when the scroll was taken.
    fn mouse_scrolling(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut MouseScrollingEvent,
    ) -> Flow {
        Flow::Continue
    }

    /// After a key or mouse button was handled (`input_key`, `mouse_button_post`), with a
    /// client that may be changed: what the read-only screen hooks left (a screen to close, edits
    /// to send) goes now, in the same input as Create's, not at the next client tick.
    fn input_handled(&self, _host: &mut dyn ClientHost) {}

    /// A new or continuing client dig, before prediction.
    fn client_mining_predict(
        &self,
        _host: &dyn ClientHost,
        _event: &mut crate::platform::ClientMiningPredictEvent,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::client_attack_target`: the local player's melee click is about to attack
    /// `targets`.
    fn client_attack_target(
        &self,
        _host: &mut dyn ClientHost,
        _targets: &mut Vec<crate::platform::EntityRef>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::interaction_key_mapping_triggered`, on the client: `Flow::Cancel` when the
    /// click was taken.
    fn interaction_key(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::entity_join_level`: an entity joins a server level.
    fn entity_join_level(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut EntityJoinLevelEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::entity_leave_level`: an entity left a server level (removed or unloaded).
    fn entity_leave_level(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::EntityLeaveLevelEvent<'_>,
    ) {
    }

    /// `Hooks::movement_input_update`, on the client: the local player's movement keys.
    fn movement_input_update(
        &self,
        _host: &dyn ClientHost,
        _input: &mut crate::platform::MovementInput,
    ) {
    }
    /// `Hooks::render_gui_post`: draw on the HUD.
    fn render_gui_post(&self, _host: &dyn ClientHost, _event: &mut RenderGuiPostEvent<'_>) {}

    /// `Hooks::data_pack_files`: pack files (`<kind>/<namespace>:<path>`, JSON) for this load.
    fn data_pack_files(&self, _files: &mut Vec<(String, Vec<u8>)>) {}

    /// `Hooks::client_information_updated`: a player's client settings (language, main hand).
    fn client_info(&self, _player: u128, _info: &crate::platform::ClientInfo) {}

    /// `Hooks::living_entity_use_item_tick`, on the server: each tick of an item's use.
    fn use_item_tick(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::LivingEntityUseItemTickEvent<'_>,
    ) {
    }

    /// `Hooks::living_entity_use_item_finish`, on the server: an item's use ran its time.
    fn use_item_finished(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
    ) {
    }

    /// `Hooks::submit_custom_geometry`: draw in the world at one stage of the frame.
    fn submit_custom_geometry(
        &self,
        _host: &dyn ClientHost,
        _event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
    }

    /// `Hooks::prepare_render_buffers`: prepare the world lines and quads this frame draws at
    /// a stage (`render_level_stage` draws them).
    fn prepare_render_buffers(
        &self,
        _host: &dyn ClientHost,
        _event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
    }

    /// `Hooks::render_level_stage`: a stage of the world view's frame, where what
    /// `prepare_render_buffers` prepared is drawn.
    fn render_level_stage(
        &self,
        _host: &dyn ClientHost,
        _event: &mut crate::platform::RenderLevelStageEvent<'_>,
    ) {
    }

    /// The wrench used on this subsystem's Create block `block` at `pos`, `clicked` the face at
    /// `point` (`IWrenchable.onWrenched`, or `onSneakWrenched` when `sneaking`), on the server:
    /// true when the block took it its own way, and the wrench then neither turns nor picks it
    /// up. Asked by the wrench (`items::wrench`) in `SUBSYSTEMS` order.
    #[allow(clippy::too_many_arguments)]
    fn wrench_used(
        &self,
        _lv: &mut ServerLevel<'_>,
        _player: PlayerRef,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _clicked: create_engine::kinetics::Dir,
        _point: [f64; 3],
        _sneaking: bool,
    ) -> bool {
        false
    }

    /// Lines this subsystem adds to the goggles' tooltip for its Create block `block` at `pos`
    /// under the client's crosshair (`IHaveGoggleInformation.addToGoggleTooltip`): each line a
    /// run of `(text, rgb)`. Asked by the goggles' overlay (`interaction`).
    fn goggle_tooltip(
        &self,
        _host: &dyn ClientHost,
        _pos: [i32; 3],
        _block: create_engine::Block,
        _lines: &mut Vec<Vec<(String, u32)>>,
    ) {
    }

    /// `Hooks::mod_container_viewers`: the players with a mod container's menu open changed in
    /// number (the container at `event.pos`, as `AnimatedContainerBehaviour`'s open count).
    fn mod_container_viewers(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut ModContainerViewersEvent<'_>,
    ) {
    }

    /// `Hooks::screen_render_post`: draw over the open screen (the mod's own, `mod_screen`).
    fn screen_render_post(&self, _host: &dyn ClientHost, _event: &mut ScreenRenderPostEvent<'_>) {}

    /// `Hooks::screen_mouse_button_pressed_pre`: `Flow::Cancel` when the click was taken.
    fn screen_mouse_pressed(
        &self,
        _host: &dyn ClientHost,
        _event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::screen_mouse_button_released_pre`.
    fn screen_mouse_released(
        &self,
        _host: &dyn ClientHost,
        _event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// The text boxes of the subsystem's screen that is open, for a drag that began in one.
    fn text_boxes(&self, _each: &mut dyn FnMut(&mut super::text_box::TextBox)) {}

    /// `Hooks::screen_mouse_scrolled_pre`.
    fn screen_mouse_scrolled(
        &self,
        _host: &dyn ClientHost,
        _event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::screen_key_pressed_pre`.
    fn screen_key_pressed(
        &self,
        _host: &dyn ClientHost,
        _event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::screen_key_released_pre`.
    fn screen_key_released(
        &self,
        _host: &dyn ClientHost,
        _event: &mut crate::platform::ScreenKeyReleasedPreEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::screen_char_typed_pre`.
    fn screen_char_typed(
        &self,
        _host: &dyn ClientHost,
        _event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        Flow::Continue
    }

    /// `Hooks::screen_closing`: the open screen is being replaced or closed. `screen.menu` is the
    /// menu it showed (`glue::closing`).
    fn screen_closing(&self, _host: &dyn ClientHost, _screen: &ScreenView<'_>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{OitStage, RenderLevelStage};

    #[test]
    fn overlay_stages_follow_the_transparency_mode() {
        let camera = crate::platform::Camera {
            position: [0.0; 3],
            eye_height: 1.62,
            partial_tick: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            fov_degrees: 70.0,
            near: 0.05,
            far: 128.0,
            view: [0.0; 16],
            projection: [0.0; 16],
            dimension: "minecraft:overworld".into(),
        };
        let classic = crate::platform::WorldRenderView::new(&camera, None, 0.0, 0, 0.0, false, &[]);
        assert_eq!(
            overlay_stages(&classic),
            &[RenderLevelStage::AfterTranslucentBlocks]
        );
        let oit = crate::platform::WorldRenderView::new(&camera, None, 0.0, 0, 0.0, true, &[]);
        assert_eq!(
            overlay_stages(&oit),
            &[
                RenderLevelStage::OitTranslucent(OitStage::DepthBounds),
                RenderLevelStage::OitTranslucent(OitStage::Transmittance),
                RenderLevelStage::OitTranslucent(OitStage::Accumulate),
            ]
        );
    }
}
