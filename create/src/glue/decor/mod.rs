//! Create's decorative and simple blocks: girders and their encased shafts, brackets on shafts,
//! cogs and pipes, the large water wheel's frame, placards, the desk bell (`bell`), the peculiar
//! and haunted bells ringing and their haunting (`bells`), the creative crate, the item hatch, clipboards, table cloths (their corners, `cloth`) and cardboard, the
//! vertical gearbox and empty blaze burner items, and Create's copper shingles and tiles
//! weathering, scraped and waxed. The rules are `create_engine::decor`'s. The palettes' pillars
//! publish their columns' connection groups (`pillars`).
//!
//! A placed clipboard opens its pages' screen (the clipboard port's, `display::clipboard`), which
//! writes them back onto it and its `written` state; sneaking or a left click picks it up.
//!
//! What blocks hold (brackets, placards' items, crates' supplies, hatches' filters, clipboards)
//! is kept per level and saved with their block entities. Only
//! placards, bells and hatches with a timer running, and blocks that changed, are looked at each
//! tick. Clients see a bracket through its shaft's, cog's or pipe's block entity (`Bracket` in
//! the kinetic block entity's data), a placard's item through the placard's own block entity
//! (`create:placard`) and a hatch's filter through the hatch's (`create:item_hatch`), each drawn
//! by its renderer. An item hatch lets through what its filter passes (`items::filters`: a list
//! filter's items, an attribute filter's attributes, or an item). A girder item clicked on a
//! girder extends its line (`GirderPlacementHelper`). Table cloths' items and shops are the stock
//! logistics' (`stock::shop`); their placement helper is here.
//!
//! The placement helpers' targets (cloths, sails, girders, metal ladders) are offered to the
//! indicator round the crosshair (`interaction::placement`), and `interaction::ghost` draws their
//! ghost of the block a click would place (a girder's state is `girders`'). A haunted bell's
//! souls are `souls`'.
//!
//! Lightning clears Create's copper as vanilla's: the glue gives the server's data Create's
//! chains as NeoForge's `neoforge:oxidizables` and `neoforge:waxables` block data maps
//! (`data_pack_files`), which the game's own `clearCopperOnLightningStrike` reads.

mod bell;
mod bells;
mod brackets;
mod carried;
pub(crate) use carried::supply as carried_supply;
pub(crate) mod clicks;
pub(crate) use clicks::picked_clipboard;
#[cfg(test)]
pub(crate) use clicks::predict_item_on;
pub(crate) mod cloth;
pub(crate) mod copper;
mod crates;
pub(crate) mod doors;
mod effects;
mod girder_brackets;
mod girders;
mod hatch;
mod items;
pub(crate) mod ladders;
mod pillars;
mod placard;
mod place;
pub(crate) mod saved;
mod scaffolding;
pub(super) mod souls;
mod sounds;
pub(in crate::glue) mod tick;

/// The decor helpers' target for the placement indicator (cloths, sails, girders, metal
/// ladders): where `item` clicked at `point` on the block at `pos` would go.
pub(crate) fn helper_target(
    lv: &super::server::ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    point: [f64; 3],
    item: crate::platform::ItemKey,
) -> Option<crate::glue::interaction::HelperTarget> {
    let id = item.name(&*lv.host);
    clicks::helper_target(lv, player, pos, point, &id)
        .or_else(|| ladders::helper_target(lv, player, pos, item))
}

use super::items::use_one;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockFace, BlockState, Compound, Direction, Flow, Host, HostBlockStates, ItemStack,
    LeftClickBlockEvent, PlayerRef, Registrar, RegistrationContext, ServerHost, SoundSource,
};
use create_engine::Block;
use create_engine::decor::Bracket;
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;
use std::cell::RefCell;
use std::collections::HashMap;

/// The key of a column's decorative state in its saved data.
const KEY: &str = "create_decor";

/// The kinetic block entity's data key a bracket is shown under (its state text).
pub const BRACKET: &str = "Bracket";

/// A timer running on a block: due at a game time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Timer {
    /// `PlacardBlockEntity.poweredTicks` ran out.
    Placard,
    /// `DeskBellBlockEntity.blockStateTimer` ran out.
    Bell,
    /// `ItemHatchBlock.tick`: it closes.
    Hatch,
}

/// One level's decorative state.
#[derive(Default)]
struct Dim {
    brackets: HashMap<[i32; 3], Bracket>,
    placards: HashMap<[i32; 3], ItemStack>,
    /// `CreativeCrateBlockEntity.filtering`: what the crate gives.
    supplies: HashMap<[i32; 3], create_engine::filter::Filter>,
    /// `ItemHatchBlockEntity.filtering`: a filter item's list and attributes, or a plain item.
    hatch_filters: HashMap<[i32; 3], create_engine::filter::Filter>,
    clipboards: HashMap<[i32; 3], ItemStack>,
    timers: Vec<([i32; 3], i64, Timer)>,
    /// Blocks of ours placed, changed or removed: position, old and new engine state, what one
    /// removed held and drops.
    changes: Vec<([i32; 3], u32, u32, tick::Held)>,
    /// Girders and encased shafts whose neighbour changed (`updateShape`), peculiar bells to
    /// look under.
    girder_checks: Vec<[i32; 3]>,
    /// Metal scaffolding whose neighbour changed: whether it is a bottom one.
    scaffold_checks: Vec<[i32; 3]>,
    /// Metal ladders whose neighbour changed: whether anything still holds them.
    ladder_checks: Vec<[i32; 3]>,
    bell_checks: Vec<[i32; 3]>,
    /// Table cloths placed or whose neighbour changed: which sides are culled.
    cloth_checks: Vec<[i32; 3]>,
    /// Blocks whose bracket or placard item clients must see again.
    shown: Vec<[i32; 3]>,
    /// Pillars placed or broken, and columns loaded: their pillars' groups are published.
    pillar_checks: Vec<[i32; 3]>,
    pillar_chunks: Vec<[i32; 2]>,
    /// Columns that loaded, whose pulses cut short are to end ([`tick::columns_came`]).
    pulse_chunks: Vec<[i32; 2]>,
}

thread_local! {
    static DECOR: RefCell<HashMap<usize, Dim>> = RefCell::new(HashMap::new());
}

fn with<R>(dim: usize, f: impl FnOnce(&mut Dim) -> R) -> R {
    DECOR.with_borrow_mut(|d| f(d.entry(dim).or_default()))
}

/// A lookup in level `dim`'s state that makes no entry for a level with none.
fn read<R>(dim: usize, f: impl FnOnce(&Dim) -> Option<R>) -> Option<R> {
    DECOR.with_borrow(|d| d.get(&dim).and_then(f))
}

/// The clipboards placed within `range` blocks of `at` in level `dim` (their centres), with
/// their pages.
pub(crate) fn clipboards_near(dim: usize, at: [f64; 3], range: f64) -> Vec<ItemStack> {
    read(dim, |d| {
        Some(
            d.clipboards
                .iter()
                .filter(|(p, _)| {
                    (0..3)
                        .map(|i| (f64::from(p[i]) + 0.5 - at[i]).powi(2))
                        .sum::<f64>()
                        <= range * range
                })
                .map(|(_, s)| s.clone())
                .collect(),
        )
    })
    .unwrap_or_default()
}

/// The block and state facts of engine state `id` (server side).
fn block_of(id: u32) -> Option<(Block, StateInfo)> {
    with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()
}

/// The Create block `state` is, from its key alone (either side).
pub(in crate::glue) fn create_block(host: &dyn Host, state: BlockState) -> Option<Block> {
    state
        .block()
        .name(host)
        .strip_prefix("create:")
        .and_then(Block::from_name)
}

/// `BlockState.hasBlockEntity`: the game knows of none on Create's own blocks.
pub(in crate::glue) fn has_block_entity(host: &dyn Host, state: BlockState) -> bool {
    host.block_states().has_block_entity(state) == Some(true)
        || create_block(host, state).is_some_and(Block::has_block_entity)
}

/// Blocks a bracket goes on (`BracketedBlockEntityBehaviour`: shafts and cogs,
/// `AbstractSimpleShaftBlock`; fluid pipes, with a window too, but no encased one).
pub(in crate::glue) fn bracketed(b: Block) -> bool {
    matches!(
        b,
        Block::Shaft
            | Block::Cogwheel
            | Block::LargeCogwheel
            | Block::FluidPipe
            | Block::GlassFluidPipe
    )
}

/// `BracketedBlockEntityBehaviour.isBracketPresent` of the block at `pos`.
pub(in crate::glue) fn has_bracket(dim: usize, pos: [i32; 3]) -> bool {
    DECOR.with_borrow(|d| d.get(&dim).is_some_and(|d| d.brackets.contains_key(&pos)))
}

/// Whether the block entity's data tells of a bracket, on either side.
pub(in crate::glue) fn shows_bracket(data: &Compound) -> bool {
    matches!(data.get(&BRACKET.into()), Some(crate::platform::Tag::String(s)) if s.modified_utf8_len() > 0)
}

/// Whether the placard at `pos` holds an item.
pub(in crate::glue) fn holds_placard(dim: usize, pos: [i32; 3]) -> bool {
    DECOR.with_borrow(|d| d.get(&dim).is_some_and(|d| d.placards.contains_key(&pos)))
}

/// Whether what `b` holds drops whatever takes it, as no `clearContent` empties it first.
pub(in crate::glue) fn drops_by_itself(b: Block) -> bool {
    matches!(b, Block::Placard | Block::LecternController) || bracketed(b)
}

/// The blocks whose changes this module looks at (besides bracketed ones holding a bracket).
fn ours(b: Block) -> bool {
    matches!(
        b,
        Block::MetalGirder
            | Block::MetalGirderEncasedShaft
            | Block::Placard
            | Block::Clipboard
            | Block::CreativeCrate
            | Block::ItemHatch
            | Block::PeculiarBell
            | Block::DeskBell
    )
}

fn add(p: [i32; 3], d: Dir) -> [i32; 3] {
    create_engine::pos::saturating_add(p, d.offset())
}

fn center(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

fn dir(d: Direction) -> Dir {
    Dir::ALL[d as usize]
}

pub(crate) fn face_of(d: Dir) -> BlockFace {
    match d {
        Dir::Down => BlockFace::Down,
        Dir::Up => BlockFace::Up,
        Dir::North => BlockFace::North,
        Dir::South => BlockFace::South,
        Dir::West => BlockFace::West,
        Dir::East => BlockFace::East,
    }
}

fn flag(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

fn dir_named(v: &str) -> Option<Dir> {
    Dir::ALL
        .into_iter()
        .find(|d| super::kinetics::dir_name(*d) == v)
}

/// One property of `state`.
fn prop(host: &dyn Host, state: BlockState, key: &str) -> Option<String> {
    state
        .property(&host.block_states(), key)
        .ok()
        .flatten()
        .map(str::to_owned)
}

/// `state` with `props` set; None when it lacks one or a value.
fn with_props(host: &dyn Host, state: BlockState, props: &[(&str, &str)]) -> Option<BlockState> {
    let facts = host.block_states();
    props
        .iter()
        .try_fold(state, |s, (k, v)| s.with(&facts, k, v).ok())
}

/// The state of block `block` with `props` (`BlockHelper.copyProperties` onto its default).
fn state_with(host: &dyn Host, block: Block, props: &[(&str, &str)]) -> Option<BlockState> {
    let base = host.block_state_default(states::key(block))?;
    with_props(host, base, props)
}

/// The state text and name of `state`: `create:shaft[axis=y]`.
fn state_text(host: &dyn Host, state: BlockState) -> String {
    host.block_state_string(state).unwrap_or_default()
}

impl ServerLevel<'_> {
    /// Plays `sound` at the centre of `pos`, as a block's (`SoundSource.BLOCKS`).
    pub(super) fn block_sound(&mut self, sound: &str, pos: [i32; 3], volume: f32, pitch: f32) {
        self.level.play_sound(
            &mut *self.host,
            sound,
            center(pos),
            SoundSource::Blocks,
            volume,
            pitch,
            None,
        );
    }

    /// `Block.popResource`: `stack` dropped at `pos`.
    pub(crate) fn drop_at(&mut self, pos: [i32; 3], stack: ItemStack) {
        let _ = self.level.pop_resource(&mut *self.host, pos, stack);
    }

    /// Sets the state at `pos` with every update (`Block.UPDATE_ALL`).
    fn put(&mut self, pos: [i32; 3], state: BlockState) -> bool {
        self.set_state(pos, state, super::server::update_all())
    }
}

/// Whether `player` plays in creative (`getAbilities().instabuild`).
fn creative(host: &dyn Host, player: PlayerRef) -> bool {
    player.is_creative(host) == Some(true)
}

/// Whether `player` is sneaking (`isShiftKeyDown`).
fn sneaking(host: &dyn Host, player: PlayerRef) -> bool {
    player.entity().is_shift_key_down(host) == Some(true)
}

/// `count` of item `id`, if the game has it.
fn stack_of(host: &dyn Host, id: &str, count: u32) -> Option<ItemStack> {
    let key = host.item_key(&crate::platform::Identifier::parse(id).ok()?)?;
    ItemStack::new(key, count)
}

/// Gives `player` one of item `id` (what doesn't fit drops at them).
fn give(host: &mut dyn ServerHost, player: PlayerRef, id: &str) {
    if let Some(stack) = stack_of(&*host, id, 1) {
        crate::glue::items::give_back(host, player, stack);
    }
}

/// The id of the level `player` is in.
fn player_dimension(host: &dyn Host, player: PlayerRef) -> Option<String> {
    player.level(host)?.dimension().id(host).map(str::to_owned)
}

pub struct Decor;

impl Subsystem for Decor {
    fn synced_keys(&self) -> &'static [&'static str] {
        &[BRACKET, bell::DING, bells::RINGING]
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        sounds::register(commands);
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut super::subsystem::CommandCall<'_>,
    ) -> Flow {
        sounds::run(host, event)
    }

    fn animated(
        &self,
        block: Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        (block == Block::DeskBell && bell::animated(pos, entity))
            || (bells::is_bell(block) && bells::animated(pos, entity))
    }

    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], b: Block, out: &mut Compound) {
        carried::carry_out(lv, pos, b, out);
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

    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        carried::carry_drops(lv, data)
    }

    fn forget_carried(&self, positions: &[[i32; 3]]) {
        doors::forget_drawn(positions);
    }

    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if block == Block::Placard {
            placard::draw_carried(host, event);
        } else if bracketed(block) {
            brackets::draw_carried(host, event);
        } else if create_engine::dye::is_sliding_door(block) {
            return doors::draw_carried(host, event);
        } else if block == Block::DeskBell {
            bell::BellDraw.submit(host, event);
        } else if matches!(block, Block::PeculiarBell | Block::HauntedBell) {
            bells::BellDraw.submit(host, event);
        } else if block == Block::ItemHatch {
            hatch::HatchEntity.submit(host, event);
        }
        false
    }

    fn passing_keys(&self) -> &'static [&'static str] {
        &[bell::DING, bells::RINGING]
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

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        girders::forget_families();
        for block in [Block::MetalGirder, Block::MetalGirderEncasedShaft] {
            states::block_part(r, block, girders::GirderPart);
        }
        let _ = CLIPBOARD_ITEM.set(r.item_key("create:clipboard"));
        clicks::register(r);
        place::register(r);
        items::register(r);
        brackets::register(r);
        placard::register(r);
        hatch::register(r);
        // `ClipboardBlockEntity` and `CreativeCrateBlockEntity`: their saved fields, and the
        // crate's supply in its slot.
        for id in ["create:clipboard", "create:creative_crate"] {
            let kind = r.block_entity_type(id).blocks(&[id]).build();
            super::entity_data::attach(r, &kind);
            if id == "create:creative_crate"
                && let Err(e) = r.block_entity_part(&kind, crates::CrateDraw)
            {
                crate::create_log!("[create] the creative crate's part was refused: {e:?}");
            }
        }
        doors::register(r);
        crates::register(r);
        copper::register(r);
        scaffolding::register(r);
        ladders::register(r);
        super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, bell::BellDraw) {
                crate::create_log!("[create] the desk bell's drawing part was refused: {e:?}");
            }
        });
        // On the cloths' own block entity type (`stock::shop`), beside the shop's drawing.
        let cloth_kind = r.block_entity_type_key(crate::glue::stock::shop::TYPE);
        if let Err(e) = r.block_entity_part(&cloth_kind, cloth::ClothDraw) {
            crate::create_log!("[create] the table cloths' drawing part was refused: {e:?}");
        }
        super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, bells::BellDraw) {
                crate::create_log!("[create] the bells' drawing part was refused: {e:?}");
            }
        });
        bells::register(r);
        souls::register(r);
        effects::register(r);
    }

    fn world_opened(&self, host: &mut dyn ServerHost) {
        girders::check();
        brackets::check(&*host);
    }

    fn world_closed(&self) {
        DECOR.with_borrow_mut(HashMap::clear);
        bells::forget();
        souls::forget();
    }

    /// Create's copper as NeoForge's block data maps (see the module's doc).
    fn data_pack_files(&self, files: &mut Vec<(String, Vec<u8>)>) {
        let (oxidizables, waxables) = create_engine::decor::copper_data_maps();
        files.push((
            "data_maps/neoforge:block/oxidizables".into(),
            oxidizables.into_bytes(),
        ));
        files.push((
            "data_maps/neoforge:block/waxables".into(),
            waxables.into_bytes(),
        ));
    }

    /// A held haunted bell's pulses (`HauntedBellPulser`).
    fn player_tick(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::PlayerTickPostEvent,
    ) {
        if let crate::platform::HostSide::Server(host) = host {
            souls::player_tick(host, event.player);
        }
    }

    fn particle_providers(&self, providers: &mut dyn crate::platform::ParticleProviders) {
        if let Some(&[soul, base]) = souls::TYPES.get() {
            providers.register_sprite_set(soul, |_| souls::Soul);
            providers.register_sprite_set(base, |_| souls::SoulBase);
        }
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        girder_brackets::models(models);
    }

    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        girders::client_tick(host);
        girder_brackets::client_tick(host);
    }

    fn prepare_render_buffers(
        &self,
        _host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        girders::prepare_render_buffers(event);
    }

    fn client_reset(&self) {
        girders::client_forget();
        girder_brackets::client_forget();
        doors::forget();
        bell::forget();
        bells::client_forget();
    }

    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) -> bool {
        let held = block_of(old).map(|(b, _)| tick::take(lv.dim, pos, b));
        tick::changed(lv, pos, old, 0, held.unwrap_or_default());
        true
    }

    /// `HauntedBellBlock.onPlace`: one put down gives off souls for a moment.
    fn entity_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut super::subsystem::Placed,
    ) -> Flow {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let bell = create_block(&*host, event.state) == Some(Block::HauntedBell);
        if bell
            && !event.cancelled
            && let Some(level) = event.placer.and_then(|e| e.level(&*host))
            && let Some(dim) = (level.dimension().id(&*host)).and_then(super::world::level_index)
        {
            souls::placed(dim, pos);
        }
        Flow::Continue
    }

    /// A Create block changed: ours are looked at after the level's tick. Shafts, cogs and pipes
    /// only when they hold a bracket.
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: crate::platform::BlockUpdateFlags,
    ) {
        let (o, n) = (block_of(old).map(|x| x.0), block_of(new).map(|x| x.0));
        let mine = |b: Option<Block>| b.is_some_and(ours);
        let bracket = o.is_some_and(bracketed) && has_bracket(dim, pos);
        if mine(o) || mine(n) || bracket {
            let kept = o.is_some_and(|b| crate::glue::empties(b, old, new, flags));
            let held = (o.filter(|_| o != n || kept))
                .map(|b| tick::take(dim, pos, b))
                .filter(|_| !kept)
                .unwrap_or_default();
            with(dim, |d| d.changes.push((pos, old, new, held)));
        }
        if o.is_some_and(create_engine::pillar::is_pillar)
            || n.is_some_and(create_engine::pillar::is_pillar)
        {
            pillars::changed(dim, pos);
        }
        if n.is_some_and(cloth::is_cloth) {
            with(dim, |d| d.cloth_checks.push(pos));
        }
        if let Some((b, info)) = block_of(new)
            && bells::is_bell(b)
        {
            let was = block_of(old)
                .filter(|(o, _)| *o == b)
                .map(|(_, i)| i.powered);
            bells::changed(dim, pos, was, info.powered);
        }
    }

    /// A peculiar bell looks at what is under it, metal scaffolding at what holds it.
    fn neighbor_changed(&self, dim: usize, pos: [i32; 3], state: u32) {
        match block_of(state).map(|(b, _)| b) {
            Some(Block::PeculiarBell) => with(dim, |d| d.bell_checks.push(pos)),
            Some(b) if scaffolding::BLOCKS.contains(&b) => {
                with(dim, |d| d.scaffold_checks.push(pos))
            }
            Some(b) if cloth::is_cloth(b) => with(dim, |d| d.cloth_checks.push(pos)),
            _ if ladders::is_ladder(state) => with(dim, |d| d.ladder_checks.push(pos)),
            _ => {}
        }
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        saved::load(lv, data);
        pillars::chunk_loaded(lv.dim, chunk);
        with(lv.dim, |d| d.pulse_chunks.push(chunk));
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        saved::save(lv, chunk, out);
    }

    fn reads_gone(&self) -> bool {
        true
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        saved::load_entity(lv, pos, block, tag);
        // A copy broken before its data was read.
        let here = lv.block_state(pos).is_some().then(|| lv.block(pos));
        let here = here.map(|id| block_of(id).map(|x| x.0));
        if here.is_some_and(|b| b != Some(block) && !(bracketed(block) && b.is_some_and(bracketed)))
        {
            let mut held = tick::take(lv.dim, pos, block);
            // Its block's drops didn't have it yet.
            if let Some(clipboard) = held.clipboard.take() {
                lv.drop_at(pos, clipboard);
            }
            tick::drop_held(lv, pos, held);
        }
    }

    fn forget_held(&self, dim: usize, pos: [i32; 3], block: Block) {
        tick::take(dim, pos, block);
    }

    /// Another of its kind stands there by now: what it held is put in and taken out again.
    fn drop_unread(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        tag: &Compound,
        cleared: bool,
    ) {
        if !cleared || drops_by_itself(block) {
            saved::load_entity(lv, pos, block, tag);
            let held = tick::take(lv.dim, pos, block);
            tick::drop_held(lv, pos, held);
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        saved::saved_keys(block)
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        let outside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] != chunk;
        with(dim, |d| {
            d.brackets.retain(|p, _| outside(p));
            d.placards.retain(|p, _| outside(p));
            d.clipboards.retain(|p, _| outside(p));
            d.supplies.retain(|p, _| outside(p));
            d.hatch_filters.retain(|p, _| outside(p));
            d.timers.retain(|t| outside(&t.0));
            d.pillar_chunks.retain(|c| *c != chunk);
            d.pulse_chunks.retain(|c| *c != chunk);
        });
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        tick::settle(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick::tick(lv);
        pillars::tick(lv);
        bells::tick(lv);
        souls::tick(lv);
    }

    fn left_click_block(&self, host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
        clicks::left_click(host, event)
    }

    /// A girder takes the wrench as its own (`GirderBlock.useItemOn`: its top or bottom bracket,
    /// never turned), and an encased shaft wrenched turns back into its girder.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: Dir,
        point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if sneaking {
            return false;
        }
        match block {
            Block::MetalGirder => {
                girders::wrench(lv, pos, point);
                true
            }
            Block::MetalGirderEncasedShaft => {
                girders::unencase(lv, player, pos);
                true
            }
            _ => false,
        }
    }
}

pub(crate) use brackets::{BracketTaken, add_bracket, is_bracket_item, is_registered_bracket};
pub(in crate::glue) use carried::{stage_clipboard, unlanded_clipboard};
pub(crate) use girder_brackets::{Finder as GirderFinder, Riding as RidingGirders};
pub(crate) use girders::add_family as add_girder_family;
pub(crate) use hatch::FILTER as HATCH_FILTER;

/// `ItemHatchBlockEntity.filtering`: the filter of the hatch at `pos`, if one.
pub(crate) fn hatch_filter(dim: usize, pos: [i32; 3]) -> Option<create_engine::filter::Filter> {
    read(dim, |d| d.hatch_filters.get(&pos).cloned())
}

/// `FilteringBehaviour.setFilter` on the hatch at `pos`.
pub(crate) fn set_hatch_filter(
    dim: usize,
    pos: [i32; 3],
    filter: Option<create_engine::filter::Filter>,
) {
    with(dim, |d| {
        d.shown.push(pos);
        match filter {
            Some(f) => d.hatch_filters.insert(pos, f),
            None => d.hatch_filters.remove(&pos),
        }
    });
    super::persist::mark_pos_unsaved(dim, pos);
}

/// `FilteringBehaviour.setFilter` on the creative crate at `pos`: its supply. Returns the old one.
pub(crate) fn set_crate_supply(
    dim: usize,
    pos: [i32; 3],
    filter: Option<create_engine::filter::Filter>,
) -> Option<create_engine::filter::Filter> {
    let old = with(dim, |d| match filter {
        Some(f) => d.supplies.insert(pos, f),
        None => d.supplies.remove(&pos),
    });
    super::persist::mark_pos_unsaved(dim, pos);
    old
}

/// The creative crate's supply at `pos` (by level).
pub(crate) fn crate_supply_of(dim: usize, pos: [i32; 3]) -> Option<create_engine::filter::Filter> {
    read(dim, |d| d.supplies.get(&pos).cloned())
}

/// A clipboard of no pages.
pub(crate) fn clipboard_stack(host: &dyn Host) -> Option<ItemStack> {
    crate::platform::Identifier::parse("create:clipboard")
        .ok()
        .and_then(|i| host.item_key(&i))
        .map(ItemStack::of)
}

/// The clipboard placed at `pos` (`ClipboardBlockEntity.components()` on its stack).
pub(crate) fn placed_clipboard(dim: usize, pos: [i32; 3]) -> Option<ItemStack> {
    read(dim, |d| d.clipboards.get(&pos).cloned())
}

/// `ClipboardBlock.getDrops`: the clipboard at `pos`, or one gone from there since the last tick
/// (a player's break drops it once the block is gone); a plain one where it has nothing on it.
/// None while data not read yet names it: it drops once that is.
pub(crate) fn dropped_clipboard(dim: usize, pos: [i32; 3]) -> Option<ItemStack> {
    match super::entity_data::unread_names(dim, pos, saved::CLIPBOARD) {
        Some(true) => return None,
        Some(false) => return plain_clipboard(),
        None => {}
    }
    let kept = read(dim, |d| {
        let gone = || {
            let change = d.changes.iter().rev().find(|c| c.0 == pos)?;
            change.3.clipboard.as_ref()
        };
        d.clipboards.get(&pos).or_else(gone).cloned()
    });
    kept.or_else(plain_clipboard)
}

pub(crate) use saved::CLIPBOARD as CLIPBOARD_ITEM_KEY;

/// `create:clipboard`, nothing on it.
pub(crate) fn plain_clipboard() -> Option<ItemStack> {
    CLIPBOARD_ITEM.get().copied().map(ItemStack::of)
}

/// `create:clipboard`, set at registration.
static CLIPBOARD_ITEM: std::sync::OnceLock<crate::platform::ItemKey> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn register_clipboard(item: crate::platform::ItemKey) {
    let _ = CLIPBOARD_ITEM.set(item);
}

/// `ClipboardEditPacket` on a placed clipboard (`setComponents`, `onEditedBy`): its stack, and
/// its `written` state following whether it has pages (`updateWrittenState`). False, with the
/// clipboard kept as it was, when the world refused the state write.
pub(crate) fn set_placed_clipboard(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: ItemStack,
    written: bool,
) -> bool {
    let value = flag(written);
    if lv.property(pos, "written").as_deref() != Some(value)
        && !lv.set_property(pos, "written", value, super::server::update_all())
    {
        return false;
    }
    let dim = lv.dim;
    with(dim, |d| d.clipboards.insert(pos, stack));
    super::persist::mark_pos_unsaved(dim, pos);
    true
}

/// `BottomlessItemHandler` of a creative crate at `pos`: the stack it gives, its components too.
pub(in crate::glue) fn crate_supply(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<ItemStack> {
    let (b, _) = block_of(lv.block(pos))?;
    let supply = (b == Block::CreativeCrate).then(|| crate_supply_of(lv.dim, pos))??;
    super::items::filters::filter_stack(&*lv.host, &supply)
}
