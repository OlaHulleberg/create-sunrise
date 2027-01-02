//! Create's package logistics: packagers, frogports, postboxes' packages and chain conveyors.
//! The rules are `create_engine`'s `package`, `packager`, `port` and `chain_conveyor`; their
//! state is typed, per level, on the server thread, saved with their block entities; only packagers and frogports with something to do and conveyors
//! carrying packages tick. A package's address, contents and order data are kept in its
//! stack's `minecraft:custom_data` (`body`). Clients draw the conveyors' packages from the
//! `create:chain` messages, round the wheel and gliding along each chain, every frame.
//!
//! The inventories a packager packs from and unpacks into, and a frogport's below it, are any
//! block's `ITEMS` capability through the face toward it (`inv`).
//!
//! Conveyors draw their wheel, shaft, guards and chains (`ChainConveyorRenderer`; a turning
//! conveyor's chains scroll a pixel at a time, through pre-shifted chain models; Create's plainer
//! chain past `MIP_DISTANCE` is not drawn, as a kept block entity is not drawn again when only the
//! camera moves) and are joined with
//! chains (`chain_preview`). A frogport is
//! aimed at a chain point with its item (`frog_target`) and draws its body, head, tongue and
//! catch (`frog_draw`). A player with a wrench rides the chains (`riding`); a package is taken off
//! a chain by hand (`hand`).
//!
//! Other blocks' automation (hoppers, funnels, chutes) reaches a packager's box and a port's
//! packages through block entity slots mirroring them (`automation`).
//!
//! A package in the world is Create's package entity (`entity`).

mod automation;
pub mod body;
mod box_draw;
mod carried;
#[cfg(test)]
mod carried_tests;
mod chain_preview;
#[cfg(test)]
mod chain_tests;
pub(crate) mod clicks;
pub mod entity;
mod frog_draw;
pub(crate) use frog_draw::address as frog_address;
pub(crate) mod frog_target;
mod hand;
mod inv;
pub(crate) mod port_screen;
pub(crate) mod riding;
pub(in crate::glue) mod station_ports;
pub(crate) mod unpacking;

use super::kept::{Kept, MAX_PLACES};
use super::processing::basin::PackagerMode;
use super::server::{ServerLevel, UPDATE_CLIENTS};
use super::states;
use super::subsystem::Subsystem;
use super::world::{level_index, with_world};
use super::{nearby, net, persist, stock};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::subsystem::CommandCall;
use crate::platform::{
    AnalogOutputEvent, BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockPart, ClientHost,
    Command, CommandArgumentValue, CommandSource, Compound, Direction, Flow, Hand,
    HasAnalogOutputEvent, InteractionResult, ItemDisplayContext, ItemKey, ItemStack, LevelHost,
    NeighbourUpdate, PlayerRef, Registrar, RegistrationContext, ResourceHandler as _, ServerHost,
    SoundSource, Tag, Text, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::chain_conveyor::{self as chain, Drawn, Parcel};
use create_engine::dangle;
use create_engine::kinetics::Dir;
use create_engine::package;
use create_engine::port::{Out, Packaging, Target};
use create_engine::pos::saturating_add as add;
use inv::Inv;
#[cfg(test)]
pub(crate) use inv::insert_items;
#[cfg(test)]
pub(in crate::glue) use station_ports::{
    joined as station_ports_at, register as register_station_ports,
    world_save_start as open_station_ports,
};
pub(in crate::glue) use station_ports::{
    migrated as station_migrated, save_now as save_station_ports,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use unpacking::Own;

pub type Pk = Packaging<ItemStack>;

/// A block of ours placed or removed: level, position, was, is, what drops of it.
type Change = (usize, [i32; 3], Option<Block>, Option<Block>, Spill);

/// What a packager or a chain conveyor drops as it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spill {
    All,
    /// `cancelDrops`: its packages, but no chains.
    Packages,
    /// `Clearable.tryClear` emptied it first: `/setblock`, `/fill`, `/clone`'s `move`.
    Nothing,
}

/// The key the column's data keeps this under.
const KEY: &str = "create_packages";
/// The column lists an older version kept and the block entity keys their entries are now.
const SAVED: [(&str, &str); 3] = [
    ("packagers", "Packager"),
    ("ports", "PackagePort"),
    ("conveyors", "ChainConveyor"),
];

/// What the client draws of one conveyor: when it got them (on the animation clock, set at the
/// first frame) and the packages.
struct Shown {
    since: Option<f64>,
    drawn: Vec<(Drawn, Option<ItemStack>)>,
}

/// A postbox a player placed, and the station it joins.
struct PostboxPlaced {
    dim: usize,
    pos: [i32; 3],
    player: PlayerRef,
    station: [i32; 3],
}

thread_local! {
    /// Postboxes players placed, joined to their chosen station at the next tick.
    static POSTBOX_PLACED: RefCell<Vec<PostboxPlaced>> = const { RefCell::new(Vec::new()) };
    /// Each level's package logistics, by level index, made when first needed.
    static PACKAGES: RefCell<Option<Vec<Pk>>> = const { RefCell::new(None) };
    /// Blocks of ours placed or removed, handled at the level's tick.
    static CHANGES: RefCell<Vec<Change>> = const { RefCell::new(Vec::new()) };
    /// Conveyors a creative player is breaking (`cancelDrops`).
    static CHAINS_KEPT: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// Conveyors removed since the last send: clients clear what they drew there.
    static GONE: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// The largest stack of each item a port held, for what comparators read of it.
    static MAXES: RefCell<HashMap<ItemKey, u32>> = RefCell::new(HashMap::new());
    /// The client's conveyors' packages, by conveyor.
    static SHOWN: RefCell<Kept<Shown>> = RefCell::new(Kept::default());
    /// The animation clock of the last frame a conveyor was drawn in.
    static FRAME: Cell<f64> = const { Cell::new(0.0) };
    /// How each package on a chain hangs, by its number.
    static DANGLING: RefCell<HashMap<u32, dangle::Dangle>> = RefCell::new(HashMap::new());
    /// Conveyors whose packages are all gone: drawn once more without them.
    static CLEARED: RefCell<Vec<[i32; 3]>> = const { RefCell::new(Vec::new()) };
    /// Whether this client told the server it is there (`sync`, which `riding` answers).
    static SYNCED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` on level `dim`'s package logistics.
pub fn with<R>(dim: usize, f: impl FnOnce(&mut Pk) -> R) -> R {
    PACKAGES.with_borrow_mut(|p| {
        let levels = p.get_or_insert_with(Vec::new);
        if levels.len() <= dim {
            levels.resize_with(dim + 1, || {
                let mut pk = Pk::default();
                pk.chains.capacity = config::rules().chain_conveyor_capacity;
                pk
            });
        }
        f(&mut levels[dim])
    })
}

/// Drops the boxes aborted transactions gave back to broken packagers (`Packaging::take_spilled`),
/// at the end of the server tick they were given back in.
pub(crate) fn drop_spilled(host: &mut dyn ServerHost) {
    if !present() {
        return;
    }
    let levels = PACKAGES.with_borrow(|p| p.as_ref().map_or(0, Vec::len));
    for dim in 0..levels {
        if !with(dim, |pk| pk.has_spilled()) {
            continue;
        }
        let dimension = crate::glue::world::level_id(dim).unwrap_or_default();
        if let Some(mut lv) = ServerLevel::new(host, &dimension) {
            drop_spilled_in(&mut lv);
        }
    }
}

fn drop_spilled_in(lv: &mut ServerLevel<'_>) -> bool {
    let spilled = with(lv.dim, |pk| pk.take_spilled());
    let any = !spilled.is_empty();
    for (at, parcel) in spilled {
        drop_stack(lv, at, parcel.stack);
    }
    any
}

/// The packages and chains of blocks that are gone drop.
fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let gone = carried::any_gone(lv.dim);
    if gone {
        carried::settle(lv, None);
        let changed = flush_chains(lv);
        mark_unsaved(lv.dim, &changed);
    }
    gone | (present() && drop_spilled_in(lv))
}

fn present() -> bool {
    PACKAGES.with_borrow(Option::is_some)
}

/// The packages going round the chain conveyor at `pos` (`getLoopingPackages`), none for any
/// other block.
pub(crate) fn looping_packages(dim: usize, pos: [i32; 3]) -> Vec<ItemStack> {
    if !present() {
        return Vec::new();
    }
    with(dim, |pk| {
        pk.chains.conveyors.get(&pos).map_or_else(Vec::new, |c| {
            c.looping.iter().map(|p| p.parcel.stack.clone()).collect()
        })
    })
}

fn ours(b: Block) -> bool {
    matches!(
        b,
        Block::Packager | Block::Repackager | Block::PackageFrogport | Block::ChainConveyor
    ) || create_engine::dye::is_postbox(b)
}

/// A packager or a re-packager.
fn is_packager(b: Block) -> bool {
    matches!(b, Block::Packager | Block::Repackager)
}

/// A frogport or a postbox.
fn is_port(b: Block) -> bool {
    b == Block::PackageFrogport || create_engine::dye::is_postbox(b)
}

pub fn block_of(state: u32) -> Option<Block> {
    with_world(|w| w.table.get(state).map(|(b, _)| b)).flatten()
}

/// On either side: a client may have no server world to ask.
fn is_chain_conveyor(host: &dyn crate::platform::Host, state: crate::platform::BlockState) -> bool {
    crate::glue::decor::create_block(host, state) == Some(Block::ChainConveyor)
}

fn center(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

pub fn direction(d: Dir) -> Direction {
    Direction::ALL[d as usize]
}

/// A package as the rules carry it: its stack and its address.
pub fn parcel(stack: ItemStack) -> Parcel<ItemStack> {
    Parcel {
        address: body::address(&stack),
        stack,
    }
}

/// `Block.popResource`: the stack drops as an item at `at` (a package's becomes a package,
/// `entity`).
fn drop_stack(lv: &mut ServerLevel<'_>, at: [f64; 3], stack: ItemStack) {
    let _ = lv
        .level
        .spawn_item(&mut *lv.host, at[0], at[1], at[2], stack, 10);
}

/// `ChainConveyorBlockEntity.drop`: a package off a chain is set down half a block under where
/// it hung (`PackageEntity.fromItemStack`).
fn fall(lv: &mut ServerLevel<'_>, at: [f64; 3], stack: ItemStack) {
    entity::set_down(lv, [at[0], at[1] - 0.5, at[2]], stack);
}

/// The kinetic network's chains of the conveyor at `pos`: the conveyors it joins turn with it.
fn sync_far(dim: usize, pos: [i32; 3]) {
    let to: Vec<[i32; 3]> = with(dim, |pk| {
        pk.chains
            .conveyors
            .get(&pos)
            .map(|c| c.connections.iter().map(|k| add(pos, *k)).collect())
            .unwrap_or_default()
    });
    with_world(|w| w.dims[dim].kinetics.set_far(pos, to));
}

fn speed_of(dim: usize, pos: [i32; 3]) -> f32 {
    with_world(|w| w.speed(dim, pos)).flatten().unwrap_or(0.0)
}

/// `minecraft:happy_villager`, for a postbox trading with a train.
static HAPPY: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

/// A postbox used on the station at `station` by `player` (`onUse`): chosen for the next
/// postbox placed.
pub(crate) fn choose_station(lv: &mut ServerLevel<'_>, player: PlayerRef, station: [i32; 3]) {
    frog_target::choose(lv, player, frog_target::Chosen::Station(station));
}

/// The stations a train's package instruction may go to (`station_ports::package_stations`).
pub(crate) fn package_stations(
    lv: &ServerLevel<'_>,
    fetch: Option<&str>,
    aboard: &[ItemStack],
) -> Vec<create_engine::network::Place> {
    station_ports::package_stations(lv, fetch, aboard)
}

/// `minecraft:block`, for the rope's dust as a frogport catches.
static BLOCK_PARTICLE: std::sync::OnceLock<crate::platform::ParticleKey> =
    std::sync::OnceLock::new();

/// `minecraft:dust`, for a frogport's line to its point (`animateConnection`).
static DUST_PARTICLE: std::sync::OnceLock<crate::platform::ParticleKey> =
    std::sync::OnceLock::new();

pub struct Packages;

impl Subsystem for Packages {
    fn draw_carried(
        &self,
        host: &dyn ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        match block {
            Block::PackageFrogport => frog_draw::FrogDraw.submit(host, event),
            Block::ChainConveyor => draw_conveyor(&mut *event.draw, host, None, event.entity.nbt()),
            _ => {
                box_draw::BoxDraw.submit(host, event);
                // A packager's tray goes on to the end of its cycle.
                return box_draw::animated(block, event.pos, event.entity);
            }
        }
        false
    }

    fn forget_carried(&self, positions: &[[i32; 3]]) {
        box_draw::forget_drawn(positions);
    }

    fn passing_keys(&self) -> &'static [&'static str] {
        &[box_draw::FLAG]
    }

    /// A chain conveyor carrying packages is drawn every frame, as they move along it (its
    /// drawing is otherwise kept, and drawn anew only when its data changes).
    fn animated(
        &self,
        block: Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        if block == Block::PackageFrogport {
            return frog_draw::animated(entity.nbt());
        }
        if block != Block::ChainConveyor {
            return box_draw::animated(block, pos, entity);
        }
        let carrying = matches!(
            super::kinetics::synced(entity.nbt(), CARRYING),
            Some(Tag::Byte(b)) if *b != 0
        );
        // A turning conveyor's chains scroll (`renderChain`'s `animation`).
        let turning = super::kinetics::speeds_of(entity.nbt())[0] != 0.0
            && matches!(entity.nbt().get(&CHAINS.into()), Some(Tag::IntArray(v)) if !v.is_empty());
        carrying
            || turning
            || SHOWN.with_borrow(|s| s.contains_key(&pos))
            || CLEARED.with_borrow_mut(|c| {
                let was = c.contains(&pos);
                c.retain(|p| *p != pos);
                was
            })
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let _ = BLOCK_PARTICLE.set(r.particle_key("minecraft:block"));
        let _ = DUST_PARTICLE.set(r.particle_key("minecraft:dust"));
        let _ = HAPPY.set(r.particle_key("minecraft:happy_villager"));
        automation::register(r);
        entity::register(r);
        port_screen::register(r);
        station_ports::register(r);
        for &b in Block::ALL.iter().filter(|&&b| is_packager(b) || is_port(b)) {
            states::block_part(r, b, PackageBlock);
        }
        super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, box_draw::BoxDraw) {
                crate::create_log!("[create] the packagers' drawing part was refused: {e:?}");
            }
        });
        super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, frog_draw::FrogDraw) {
                crate::create_log!("[create] the frogport's drawing part was refused: {e:?}");
            }
        });
        let frogport = r.item_key("create:package_frogport");
        r.item_part(frogport, FrogportItem);
        super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, ConveyorDraw) {
                crate::create_log!("[create] the chain conveyor's drawing part was refused: {e:?}");
            }
        });
    }

    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        entity::entity_renderers(renderers);
    }

    fn entity_interact(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        entity::interact(host, event)
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(CONVEYOR_MODELS.iter().map(|m| (*m).to_owned()));
        models.extend((1..16).map(|k| format!("create:block/chain_conveyor/chain_{k}")));
        models.extend(RIGGING_MODELS.iter().map(|m| (*m).to_owned()));
        models.extend(frog_draw::models());
    }

    /// `ChainConveyorConnectionHandler.onItemUsedOnBlock`: a chain conveyor clicked with chains
    /// (taken on both sides; the client chooses and asks for the join, `chain_preview`).
    fn right_click_block(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> Flow {
        let click = event.click;
        let id = |h: &dyn crate::platform::Host| click.stack.map(|s| s.item().name(h));
        let chains = match &host {
            crate::platform::HostSide::Client(h) => id(&**h),
            crate::platform::HostSide::Server(h) => id(&**h),
        };
        // `PackagePortTargetSelectionHandler.onUse`: a postbox used on a station chooses it.
        if chains
            .as_deref()
            .is_some_and(|i| i.starts_with("create:") && i.ends_with("_postbox"))
        {
            if let crate::platform::HostSide::Client(h) = host
                && click.hand == Hand::Main
                && frog_target::choose_station(h, click.pos)
            {
                *event.cancellation_result = InteractionResult::Success;
                return Flow::Cancel;
            }
            return Flow::Continue;
        }
        if chains.as_deref() != Some("minecraft:iron_chain") {
            return Flow::Continue;
        }
        match host {
            crate::platform::HostSide::Client(host) => {
                let Some(level) = host.level(host.dimension()) else {
                    return Flow::Continue;
                };
                let conveyor = level
                    .block_state(&*host, click.pos)
                    .is_some_and(|state| is_chain_conveyor(&*host, state));
                let player = host
                    .player(click.player)
                    .filter(|p| p.may_build(&*host) == Some(true));
                let (true, Some(player)) = (conveyor, player) else {
                    return Flow::Continue;
                };
                chain_preview::clicked(host, player, click.pos);
            }
            crate::platform::HostSide::Server(host) => {
                let Some(player) = host.player(click.player) else {
                    return Flow::Continue;
                };
                let dimension = click.dimension.key().id().to_string();
                let Some(lv) = ServerLevel::new(host, &dimension) else {
                    return Flow::Continue;
                };
                if block_of(lv.block(click.pos)) != Some(Block::ChainConveyor)
                    || player.may_build(&*lv.host) != Some(true)
                {
                    return Flow::Continue;
                }
            }
        }
        *event.cancellation_result = InteractionResult::Consume;
        Flow::Cancel
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            CHAINS,
            CARRYING,
            frog_draw::FROG,
            box_draw::TRAY,
            box_draw::FLAG,
        ]
    }

    fn world_closed(&self) {
        frog_target::reset_server();
        riding::reset_server();
        automation::reset();
        station_ports::reset();
        frog_draw::reset();
        box_draw::reset();
        PACKAGES.with_borrow_mut(|p| *p = None);
        CHANGES.with_borrow_mut(Vec::clear);
        CHAINS_KEPT.with_borrow_mut(Vec::clear);
        GONE.with_borrow_mut(Vec::clear);
        carried::reset();
        MAXES.with_borrow_mut(HashMap::clear);
        CHAINS_SENT.with_borrow_mut(HashMap::clear);
    }

    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _old: u32) -> bool {
        if present() || CHANGES.with_borrow(|c| !c.is_empty()) {
            carried::broken(lv, pos);
        }
        true
    }

    /// Ours placed or gone are handled at the level's tick.
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: crate::platform::BlockUpdateFlags,
    ) {
        let (o, n) = (
            block_of(old).filter(|b| ours(*b)),
            block_of(new).filter(|b| ours(*b)),
        );
        let replaced = o == Some(Block::ChainConveyor) && o == n && replaces(old, new);
        if o == n && !replaced {
            return;
        }
        let spill =
            if flags.contains(crate::platform::BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS) {
                Spill::Nothing
            } else if CHAINS_KEPT.with_borrow(|k| k.contains(&(dim, pos))) {
                Spill::Packages
            } else {
                Spill::All
            };
        CHAINS_KEPT.with_borrow_mut(|k| k.retain(|x| *x != (dim, pos)));
        CHANGES.with_borrow_mut(|c| c.push((dim, pos, o, n, spill)));
    }

    fn entity_gone(&self, dim: usize, pos: [i32; 3]) {
        frog_draw::forget(dim, pos);
        box_draw::forget(dim, pos);
        CHAINS_SENT.with_borrow_mut(|s| s.remove(&(dim, pos)));
    }

    /// `ChainConveyorBlock.playerWillDestroy`: a creative player breaking a conveyor keeps its
    /// chains from dropping.
    fn break_block(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::BreakBlockEvent<'_>,
    ) -> Flow {
        if super::items::wrench::asking()
            || states::id(event.state).and_then(block_of) != Some(Block::ChainConveyor)
        {
            return Flow::Continue;
        }
        let Some(player) = host.players().acting_player() else {
            return Flow::Continue;
        };
        let Some(dim) = player
            .dimension(&*host)
            .and_then(|d| level_index(&d.to_string()))
        else {
            return Flow::Continue;
        };
        let keeps = !event.cancelled && super::items::creative(&*host, player);
        CHAINS_KEPT.with_borrow_mut(|k| {
            k.retain(|x| *x != (dim, event.pos));
            if keeps {
                k.push((dim, event.pos));
            }
        });
        Flow::Continue
    }

    /// `ChainConveyorBlock.onSneakWrenched`: its chains go to the player before the wrench picks
    /// the block up, so a conveyor that stays after all has none left to give.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if block == Block::ChainConveyor && sneaking {
            carried::settle(lv, Some(pos));
            load_far_ends(lv, pos);
            let reversed = chain_reversed(lv.dim, pos);
            for k in connections(lv.dim, pos) {
                if chain_command(lv, pos, add(pos, k), false).starts_with("unchained ") {
                    chain_break_effect(lv, pos, k, reversed);
                    chains_back(lv.host, player, k);
                }
            }
        }
        false
    }

    /// A packager reads its power at the level's tick (`PackagerBlock.neighborChanged`); a
    /// frogport looks at the inventory below.
    fn neighbor_changed(&self, dim: usize, pos: [i32; 3], state: u32) {
        match block_of(state) {
            Some(Block::Packager | Block::Repackager) => with(dim, |pk| pk.redstone.push(pos)),
            Some(Block::PackageFrogport) => with(dim, |pk| pk.wake(pos)),
            _ => {}
        }
    }

    /// A chain conveyor's packages move at its new speed, and the frogports on it register
    /// again (a chain running the other way moves them).
    fn speed_changed(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], speed: f32) {
        if !present() {
            return;
        }
        with(lv.dim, |pk| {
            if pk.chains.conveyors.contains_key(&pos) {
                pk.chains.set_speed(pos, speed);
                pk.conveyor_changed(pos);
            }
        });
    }

    fn world_save_start(&self, overworld: &mut ServerLevel<'_>) {
        station_ports::world_save_start(overworld);
    }

    fn world_saved(&self, _overworld: &mut ServerLevel<'_>, flushed: bool) {
        station_ports::world_saved(flushed);
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        drop_gone(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        level_tick(lv);
        frog_target::forget_gone(lv);
        let dim = lv.dim;
        let placed: Vec<PostboxPlaced> =
            POSTBOX_PLACED.with_borrow_mut(|p| p.extract_if(.., |p| p.dim == dim).collect());
        for p in placed {
            station_ports::placed(lv, p.player, p.pos, p.station);
        }
        station_ports::level_tick(lv);
    }

    fn idle_tick(&self, lv: &mut ServerLevel<'_>) {
        station_ports::idle_tick(lv);
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        if let Some(Tag::Compound(own)) = data.get(&KEY.into()) {
            chunk_load(lv, own);
        }
    }

    /// `PackagerBlockEntity.write`, `FrogportBlockEntity.write`/`PostboxBlockEntity.write` and
    /// `ChainConveyorBlockEntity.write` of column `chunk`.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        if let Some(mut own) = own_data(lv, &|p| [p[0] >> 4, p[2] >> 4] == chunk) {
            carried::note_places(&mut own);
            super::entity_data::split(&own, "Pos", &SAVED, out);
        }
    }

    fn reads_gone(&self) -> bool {
        true
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        let mut own = super::entity_data::join(tag, pos, "Pos", &SAVED);
        if !own.is_empty() {
            carried::from_places(&mut own, pos);
            // What stood there goes before the new block's data is read.
            carried::settle_placed(lv);
            // The slots of a port gone already dropped what it held.
            if !is_port(block) || lv.create_block(pos) == Some(block) {
                chunk_load(lv, &own);
            }
        }
    }

    /// Where a conveyor's packages are and how far a packager's animation is.
    fn steady(&self, block: Block, fields: &mut Compound) {
        use super::entity_data::strip;
        if !ours(block) {
            return;
        }
        let conveyor = SAVED[2].1;
        strip(fields, &[conveyor, "*", "LoopingPackages", "*", "Position"]);
        strip(
            fields,
            &[
                conveyor,
                "*",
                "TravellingPackages",
                "*",
                "Packages",
                "*",
                "Position",
            ],
        );
        if let Some(Tag::List(l)) = fields.get_mut(&SAVED[0].1.into()) {
            for tag in l {
                if let Tag::Compound(c) = tag
                    && let Some(Tag::IntArray(v)) = c.get_mut(&"State".into())
                {
                    v.iter_mut().skip(1).step_by(2).for_each(|ticks| *ticks = 0);
                }
            }
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        match block {
            Block::Packager | Block::Repackager => &[SAVED[0].1],
            Block::ChainConveyor => &[SAVED[2].1],
            b if b == Block::PackageFrogport || create_engine::dye::is_postbox(b) => &[SAVED[1].1],
            _ => &[],
        }
    }

    fn carry_begin(
        &self,
        lv: &mut ServerLevel<'_>,
        positions: &std::collections::HashSet<[i32; 3]>,
    ) {
        carried::begin(lv.dim, positions);
    }

    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
        carried::take(lv, pos, block, out);
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        carried::carry_saved(block, own, out);
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        data: &Compound,
        turn: create_engine::contraption::Transform,
    ) {
        carried::land(lv, pos, block, data, turn);
    }

    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        carried::packages(&*lv.host, data)
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        chunk_unload(dim, chunk);
    }

    /// A client joining asks for what it draws (`sync`): every conveyor carrying packages in
    /// its level. Not this subsystem's channel alone: the others answer it too.
    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == port_screen::CHANNEL {
            port_screen::client_message(host, player, data);
            return true;
        }
        if channel == frog_target::CHANNEL {
            frog_target::client_message(host, player, data);
            return true;
        }
        if channel == riding::CHANNEL {
            riding::client_message(host, player, data);
            return true;
        }
        if channel == clicks::PICK {
            clicks::client_message(host, player, data);
            return true;
        }
        if channel == hand::CHANNEL {
            hand::client_message(host, player, data);
            return true;
        }
        if channel == riding::UNHOOK {
            chain_unhooked(host, player, data);
            return true;
        }
        if channel == chain_preview::CONNECT {
            chain_connected(host, player, data);
            return true;
        }
        if channel == create_engine::client::CHANNEL && data == b"sync" {
            riding::greet(host, player);
        }
        false
    }

    fn show_columns(&self, lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
        if !present() {
            return;
        }
        let dim = lv.dim;
        let carrying = with(dim, |pk| {
            let carrying = pk.chains.conveyors.iter().filter(|(_, c)| !c.is_empty());
            nearby::within(columns, carrying.map(|(p, _)| p))
        });
        send_chains(lv.host, &[player], dim, &carrying);
    }

    fn forget_columns(&self, columns: &nearby::Columns) {
        SHOWN.with_borrow_mut(|s| s.forget_columns(columns));
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if port_screen::server_message(host, channel, data)
            || frog_target::server_message(channel)
            || riding::server_message(host, channel, data)
        {
            return true;
        }
        if channel != chain::CHANNEL {
            return false;
        }
        if let Some((pos, drawn)) = chain::decode(data) {
            SHOWN.with_borrow_mut(|s| {
                if drawn.is_empty() {
                    // Drawn once more without them, then kept.
                    if s.remove(&pos).is_some() {
                        CLEARED.with_borrow_mut(|c| {
                            if c.len() < MAX_PLACES && !c.contains(&pos) {
                                c.push(pos);
                            }
                        });
                    }
                } else {
                    let bytes = drawn
                        .iter()
                        .map(|d| d.item.len() + std::mem::size_of_val(d))
                        .sum();
                    let drawn = drawn.into_iter().map(|d| (d, None)).collect();
                    s.insert(pos, Shown { since: None, drawn }, bytes);
                }
            });
        }
        true
    }

    /// `AnimatedContainerBehaviour.openCount` of a frogport: its head opens while a player has
    /// its menu open.
    fn mod_container_viewers(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::ModContainerViewersEvent<'_>,
    ) {
        let Some(dim) = level_index(event.dimension) else {
            return;
        };
        if with(dim, |pk| pk.ports.get(&event.pos).is_some_and(|p| p.frog)) {
            frog_draw::viewed(dim, event.pos, event.viewers > 0);
        }
    }

    /// Once in each world, the client asks for what it draws.
    fn client_tick(&self, host: &mut dyn ClientHost) {
        port_screen::tick(host);
        frog_target::client_tick(host);
        riding::client_tick(host);
        chain_preview::client_tick(host);
        frog_draw::client_tick(host);
        clicks::client_tick(host);
        box_draw::client_tick(host);
        if !SYNCED.get() && net::send_to_server(host, create_engine::client::CHANNEL, b"sync") {
            SYNCED.set(true);
        }
    }

    fn interaction_key(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        if clicks::interaction_key(host, event) == Flow::Cancel
            || chain_preview::interaction_key(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        match riding::interaction_key(host, event) {
            Flow::Continue => hand::interaction_key(host, event),
            cancel => cancel,
        }
    }

    fn client_attack_target(
        &self,
        host: &mut dyn ClientHost,
        targets: &mut Vec<crate::platform::EntityRef>,
    ) -> Flow {
        clicks::attack_target(&*host, targets);
        Flow::Continue
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        port_screen::screen_mouse_pressed(host, event)
    }

    fn text_boxes(&self, each: &mut dyn FnMut(&mut super::text_box::TextBox)) {
        port_screen::text_boxes(each);
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        port_screen::screen_key_pressed(host, event)
    }

    fn screen_char_typed(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        port_screen::screen_char_typed(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, screen: &crate::platform::ScreenView<'_>) {
        port_screen::screen_closing(host, screen);
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        frog_draw::submit_custom_geometry(host, event);
        chain_preview::submit_custom_geometry(host, event);
    }

    fn render_gui_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        chain_preview::render_gui_post(host, event.draw);
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        frog_target::prepare_render_buffers(host, event);
    }

    /// `PackagePortPlacementPacket`: a frogport placed by a player takes the point chosen.
    fn entity_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::glue::subsystem::Placed,
    ) -> Flow {
        let block = states::id(event.state).and_then(block_of);
        // `flushSettings` for a postbox: the station chosen, or nothing chosen.
        if block.is_some_and(create_engine::dye::is_postbox)
            && let Some(placer) = event.placer
            && let Some(player) = host
                .players()
                .server_players()
                .into_iter()
                .find(|p| p.entity() == placer)
            && let Some(dimension) = player.dimension(&*host).map(|d| d.to_string())
            && let Some(dim) = level_index(&dimension)
        {
            let pos = [event.pos.x, event.pos.y, event.pos.z];
            let Some(frog_target::Chosen::Station(station)) = frog_target::take(host, player)
            else {
                frog_target::nothing_chosen(host, player);
                return Flow::Continue;
            };
            // The port is known at the level's next tick (`block_moved`): joined then.
            let placed = PostboxPlaced {
                dim,
                pos,
                player,
                station,
            };
            POSTBOX_PLACED.with_borrow_mut(|p| p.push(placed));
            return Flow::Continue;
        }
        let frog = block == Some(Block::PackageFrogport);
        if let (true, Some(placer)) = (frog, event.placer)
            && let Some(player) = host
                .players()
                .server_players()
                .into_iter()
                .find(|p| p.entity() == placer)
            && let Some(dim) = player
                .dimension(&*host)
                .and_then(|d| level_index(&d.to_string()))
        {
            let pos = [event.pos.x, event.pos.y, event.pos.z];
            frog_target::placed(host, player, dim, pos);
        }
        Flow::Continue
    }

    fn client_reset(&self) {
        frog_target::reset_client();
        chain_preview::client_reset();
        riding::reset_client();
        clicks::client_reset();
        port_screen::reset();
        SHOWN.with_borrow_mut(Kept::clear);
        DANGLING.with_borrow_mut(HashMap::clear);
        CLEARED.with_borrow_mut(Vec::clear);
        SYNCED.set(false);
        box_draw::client_reset();
    }

    /// Our debug commands, standing in for the clipboard (`address`; signs are read), the frogport
    /// item's selection (`frogport`) and the chain item (`chain`, `unchain`).
    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        for usage in [
            "create_debug address <pos:block_pos> <address:text>",
            "create_debug frogport <pos:block_pos> <target:text>",
            "create_debug chain <from:block_pos> <to:block_pos>",
            "create_debug unchain <from:block_pos> <to:block_pos>",
            "create_debug packages <pos:block_pos>",
        ] {
            commands.push(Command::op(usage, 2));
        }
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let Some(verb) = debug_verb(
            event,
            &["address", "frogport", "chain", "unchain", "packages"],
        ) else {
            return Flow::Continue;
        };
        let here = event.command.position;
        let Some(dimension) = event.command.dimension.id(&*host).map(str::to_owned) else {
            return Flow::Cancel;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return Flow::Cancel;
        };
        let dim = lv.dim;
        let pos = |name: &str| match event.command.argument(name) {
            Some(CommandArgumentValue::BlockPos(p)) => Some(*p),
            _ => None,
        };
        let text = |name: &str| match event.command.argument(name) {
            Some(CommandArgumentValue::String(s)) => s.clone(),
            _ => String::new(),
        };
        let line = match (verb, pos("pos")) {
            ("address", Some(p)) => set_address(dim, p, text("address").trim()),
            ("frogport", Some(p)) => {
                let target = text("target");
                let words: Vec<&str> = target.split_whitespace().collect();
                set_frogport(dim, p, &words, here)
            }
            ("packages", Some(p)) => describe(&lv, dim, p),
            ("chain" | "unchain", _) => match (pos("from"), pos("to")) {
                (Some(a), Some(b)) => chain_command(&mut lv, a, b, verb == "chain"),
                _ => format!("usage: create_debug {verb} <x y z> <x y z>"),
            },
            _ => format!("usage: create_debug {verb} <x y z> ..."),
        };
        feedback(lv.host, line);
        Flow::Cancel
    }
}

/// The `ITEMS` handler of the packager `side` asks, if it is one (`automation`).
pub(crate) fn packager_items(
    side: crate::platform::BlockSide,
    dim: usize,
) -> Option<Box<dyn crate::platform::ResourceHandler<crate::platform::ItemResource>>> {
    if !present() {
        return None;
    }
    automation::provide(side, dim)
}

/// The verb of a `create_debug` command when it is one of `verbs`.
pub fn debug_verb(event: &CommandCall<'_>, verbs: &[&'static str]) -> Option<&'static str> {
    let l = &event.command.literals;
    if l.first().map(String::as_str) != Some("create_debug") {
        return None;
    }
    let verb = l.get(1)?;
    verbs.iter().copied().find(|v| v == verb)
}

/// A command's answer to whoever ran it.
pub fn feedback(host: &mut dyn ServerHost, line: String) {
    let _ = host.commands().feedback(Text::literal(line), false);
}

/// The player who ran a command, if a player did.
pub fn command_player(source: &CommandSource) -> Option<PlayerRef> {
    match source {
        CommandSource::Player { player, .. } => Some(*player),
        _ => None,
    }
}

/// Coordinates from words (`~` from `here`).
pub fn coords(words: &[&str], here: Option<[f64; 3]>) -> Option<[i32; 3]> {
    let mut out = [0; 3];
    for (i, v) in out.iter_mut().enumerate() {
        let t = words.get(i)?;
        *v = match t.strip_prefix('~') {
            Some(off) => here?[i].floor() as i32 + off.parse::<i32>().unwrap_or(0),
            None => t.parse().ok()?,
        };
    }
    Some(out)
}

/// The level's tick: blocks placed and removed, packagers' power, the packagers, chains and
/// frogports, then what clients draw. Nothing runs in a level with nothing to do.
fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if !present() && CHANGES.with_borrow(Vec::is_empty) {
        return;
    }
    carried::settle(lv, None);
    carried::check_chains(lv);
    automation::reconcile(lv);
    // What comparators read of packagers and ports that changed (since the last tick too: a
    // menu took or gave a package) is looked at after this tick.
    let mut touched = with(dim, |pk| std::mem::take(&mut pk.changed));
    if with(dim, |pk| pk.is_idle()) && GONE.with_borrow(Vec::is_empty) {
        // A stopped or empty conveyor's chains and packages changed (a speed, a hand).
        let changed = flush_chains(lv);
        frog_draw::sync(lv);
        box_draw::sync(lv);
        automation::sync(lv);
        analog_touched(lv, &touched);
        mark_unsaved(dim, &changed);
        return;
    }
    // PackagerBlock.neighborChanged: `powered` follows the signal; a new one activates it.
    for pos in with(dim, |pk| std::mem::take(&mut pk.redstone)) {
        let state = lv.block(pos);
        let Some((Block::Packager | Block::Repackager, was)) =
            with_world(|w| w.table.get(state).map(|(b, i)| (b, i.powered))).flatten()
        else {
            continue;
        };
        let now_powered = lv.has_neighbor_signal(pos);
        if was == now_powered {
            continue;
        }
        lv.set_property(
            pos,
            "powered",
            if now_powered { "true" } else { "false" },
            UPDATE_CLIENTS,
        );
        if !was {
            activate(lv, dim, pos);
        }
    }
    let mut out = Vec::new();
    with(dim, |pk| {
        pk.chains.capacity = config::rules().chain_conveyor_capacity;
        pk.tick(&mut out)
    });
    for o in out {
        match o {
            Out::Recheck(pos) => {
                // `lazyTick`: `redstonePowered` read back from the block, then a try to send.
                let state = lv.block(pos);
                let powered = with_world(|w| w.table.get(state).map(|(_, i)| i.powered))
                    .flatten()
                    .unwrap_or(false);
                with(dim, |pk| pk.packager(pos).powered = powered);
                if redstone_mode(lv, dim, pos) && with(dim, |pk| pk.packager(pos).can_send()) {
                    attempt_send(lv, dim, pos);
                }
            }
            Out::PackagerDone(_) => {}
            Out::Drop(at, p) => drop_stack(lv, at, p.stack),
            Out::Fell(at, p) => fall(lv, at, p.stack),
            Out::Caught(pos) => crate::glue::advancements::award_placer(lv, pos, "frogport"),
        }
    }
    for pos in with(dim, |pk| pk.due()) {
        frogport(lv, dim, pos);
    }
    let changed = flush_chains(lv);
    // Frogports placed with a chain point, now known; what clients draw of frogports.
    frog_target::level_tick(lv);
    frog_draw::sync(lv);
    box_draw::sync(lv);
    automation::sync(lv);
    touched.extend(with(dim, |pk| std::mem::take(&mut pk.changed)));
    analog_touched(lv, &touched);
    mark_unsaved(dim, &changed);
}

/// The columns whose packagers, ports or conveyors changed (and those holding `also`) are
/// written at the end of this tick.
fn mark_unsaved(dim: usize, also: &[[i32; 3]]) {
    let mut unsaved = with(dim, |pk| std::mem::take(&mut pk.unsaved));
    unsaved.extend(also.iter().map(|p| (p[0] >> 4, p[2] >> 4)));
    unsaved.sort_unstable();
    unsaved.dedup();
    for (cx, cz) in unsaved {
        persist::mark_unsaved(dim, [cx, cz]);
    }
}

/// Comparators beside packagers and ports whose output may have changed read them again
/// (`updateNeighbourForOutputSignal`); the items their ports hold are noted for that reading.
fn analog_touched(lv: &mut ServerLevel<'_>, touched: &[[i32; 3]]) {
    if touched.is_empty() {
        return;
    }
    let mut seen: Vec<[i32; 3]> = Vec::with_capacity(touched.len());
    for &pos in touched {
        if seen.contains(&pos) {
            continue;
        }
        seen.push(pos);
        note_maxes(lv, pos);
        if let Some(state) = lv.block_state(pos) {
            let _ =
                lv.level
                    .update_neighbors(&mut *lv.host, pos, state, NeighbourUpdate::OutputSignal);
        }
    }
}

/// Notes the largest stack of each item the port at `pos` holds.
fn note_maxes(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let items: Vec<ItemKey> = with(lv.dim, |pk| {
        pk.ports
            .get(&pos)
            .map(|p| p.items.iter().flatten().map(|b| b.stack.item()).collect())
            .unwrap_or_default()
    });
    MAXES.with_borrow_mut(|m| {
        for item in items {
            m.entry(item)
                .or_insert_with(|| lv.host.max_stack_size(item).unwrap_or(64));
        }
    });
}

/// `getAnalogOutputSignal` of a packager (`PackagerBlock`: 15 while it holds a box or animates)
/// or a frogport or postbox (`PackagePortBlockEntity.getComparatorOutput`: its 18 slots of
/// packages, as `calcRedstoneFromInventory` counts them); None for anything else.
fn analog(dim: usize, pos: [i32; 3]) -> Option<i32> {
    PACKAGES.with(|p| {
        let p = p.try_borrow().ok()?;
        let pk = p.as_ref()?.get(dim)?;
        if let Some(k) = pk.packagers.get(&pos) {
            return Some(i32::from(k.comparator()));
        }
        let port = pk.ports.get(&pos)?;
        Some(MAXES.with_borrow(|m| {
            create_engine::comparator::inventory(
                port.items.iter().map(|s| {
                    s.as_ref().map(|p| {
                        let max = crate::glue::logistics::items::max_stack_or(&p.stack, || {
                            m.get(&p.stack.item()).copied()
                        });
                        (p.stack.count(), max)
                    })
                }),
                64,
            )
        }))
    })
}

/// One of our blocks placed or removed.
fn block_moved(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    was: Option<Block>,
    is: Option<Block>,
    spill: Spill,
) {
    let mut drops: Vec<([f64; 3], ItemStack)> = Vec::new();
    let mut fell: Vec<([f64; 3], ItemStack)> = Vec::new();
    let mut chains: Vec<[f64; 3]> = Vec::new();
    match was {
        // `PackagerBlockEntity.destroy`: its box and queued boxes drop.
        Some(Block::Packager | Block::Repackager) => with(dim, |pk| {
            if let Some(p) = pk.remove_packager(pos)
                && spill != Spill::Nothing
            {
                for b in p.held.into_iter().chain(p.sliding) {
                    drops.push((center(pos), b.stack));
                }
                for (b, n) in p.queue {
                    for _ in 0..n.max(1) {
                        drops.push((center(pos), b.stack.clone()));
                    }
                }
            }
        }),
        // `ChainConveyorBlockEntity.destroy`: its chains and packages drop, the conveyors it
        // joined let go.
        Some(Block::ChainConveyor) => {
            load_far_ends(lv, pos);
            let connected = connections(dim, pos);
            let joined: Vec<[i32; 3]> = connected.iter().map(|k| add(pos, *k)).collect();
            // `ChainConveyorBlockEntity.remove` on the client: chain particles along each chain.
            let reversed = chain_reversed(dim, pos);
            for k in connected {
                chain_break_effect(lv, pos, k, reversed);
            }
            with(dim, |pk| {
                if spill == Spill::All {
                    chains = pk.chains.chain_drops(pos);
                }
                let mut ev = Vec::new();
                pk.chains.remove(pos, &mut ev);
                for e in ev {
                    if let chain::Event::Drop(at, p) = e {
                        fell.push((at, p.stack));
                    }
                }
            });
            with_world(|w| w.dims[dim].kinetics.set_far(pos, Vec::new()));
            for j in joined {
                sync_far(dim, j);
                with(dim, |pk| pk.conveyor_changed(j));
            }
            GONE.with_borrow_mut(|g| g.push((dim, pos)));
        }
        // `PackagePortBlockEntity.destroy`: its packages drop.
        // Those in its slots drop with the block (`automation`); one joined to a station leaves
        // it (`removePackagePort`).
        Some(_) => {
            station_ports::detach(dim, pos);
            let removed: Vec<ItemStack> = with(dim, |pk| {
                pk.remove_port(pos).into_iter().map(|p| p.stack).collect()
            });
            for s in automation::port_unmirrored(dim, pos, removed) {
                drops.push((center(pos), s));
            }
        }
        None => {}
    }
    match is {
        Some(b @ (Block::Packager | Block::Repackager)) => {
            with(dim, |pk| {
                pk.packager(pos).repackager = b == Block::Repackager;
                pk.touch(pos);
            });
            // `initialize`: `linked` follows a stock link on it.
            stock::recheck_linked(lv, pos);
        }
        Some(Block::ChainConveyor) => {
            let speed = speed_of(dim, pos);
            with(dim, |pk| {
                pk.chains.add(pos, Vec::new());
                pk.chains.set_speed(pos, speed);
                pk.touch(pos);
            });
        }
        Some(b) => {
            let new = with(dim, |pk| {
                let new = !pk.ports.contains_key(&pos);
                pk.port(pos, b == Block::PackageFrogport);
                new
            });
            if new {
                automation::adopt(lv, pos);
            }
            with(dim, |pk| {
                pk.touch(pos);
                pk.wake(pos);
            });
        }
        None => {}
    }
    for (at, s) in drops {
        drop_stack(lv, at, s);
    }
    for (at, s) in fell {
        fall(lv, at, s);
    }
    for at in chains {
        if let Some(s) = body::new_stack(&*lv.host, "minecraft:iron_chain", 1) {
            let _ = lv
                .level
                .spawn_item(&mut *lv.host, at[0], at[1], at[2], s, 0);
        }
    }
}

/// Whether engine state `new` is another block than `old`.
fn replaces(old: u32, new: u32) -> bool {
    let block = |id| states::state(id).map(crate::platform::BlockState::block);
    states::any_alias() && block(old) != block(new)
}

/// The connections of the conveyor at `pos`.
fn connections(dim: usize, pos: [i32; 3]) -> Vec<[i32; 3]> {
    with(dim, |pk| {
        let c = pk.chains.conveyors.get(&pos);
        c.map_or_else(Vec::new, |c| c.connections.clone())
    })
}

fn chain_reversed(dim: usize, pos: [i32; 3]) -> bool {
    with(dim, |pk| {
        let c = pk.chains.conveyors.get(&pos);
        c.is_some_and(|c| c.reversed)
    })
}

/// The conveyors joined to the one at `pos` are there to let go of it, as `getBlockEntity` loads
/// them: one left out would come back with a chain already given back.
fn load_far_ends(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    for k in connections(lv.dim, pos) {
        let far = add(pos, k);
        if !lv.is_loaded(far) {
            let _ = lv
                .level
                .load_chunk(&mut *lv.host, [far[0] >> 4, far[2] >> 4]);
        }
    }
}

/// The packager's facing and the inventory behind it (`oppositeOfBlockFacing`), reached through
/// the face toward the packager.
fn behind(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<([i32; 3], Direction)> {
    let state = lv.block(pos);
    let facing = with_world(|w| w.table.get(state).and_then(|(_, i)| i.facing)).flatten()?;
    let o = facing.offset();
    Some((
        [pos[0] - o[0], pos[1] - o[1], pos[2] - o[2]],
        direction(facing),
    ))
}

/// The inventory behind the packager at `pos`, when there is one it works with: not a portable
/// interface's (`PackagerBlockEntity.supportsBlockEntity`).
fn behind_inv(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) -> Option<([i32; 3], Inv)> {
    let (at, face) = behind(lv, pos)?;
    if crate::glue::contraptions::actors::is_interface(lv, at) {
        return None;
    }
    Some((at, inv::at(lv, dim, at, face)?))
}

/// `activate`: a pulse packs the inventory behind into a package (`attemptToSend`), and the
/// button cooldown starts.
fn activate(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) {
    with(dim, |pk| pk.packager(pos).pulse());
    // `recheckIfLinksPresent`, then a linked packager waits for its network's orders.
    stock::recheck_linked(lv, pos);
    if !redstone_mode(lv, dim, pos) {
        with(dim, |pk| pk.activate(pos));
        return;
    }
    if with(dim, |pk| pk.packager(pos).can_send()) {
        attempt_send(lv, dim, pos);
    }
    with(dim, |pk| {
        pk.packager(pos).after_pulse();
        pk.activate(pos);
    });
}

/// A stack compared as Create compares stacks (`isSameItemSameComponents`).
struct Same<'a>(&'a ItemStack);

impl PartialEq for Same<'_> {
    fn eq(&self, o: &Self) -> bool {
        self.0.is_stackable_with(o.0)
    }
}

/// The packing view of an inventory's slots.
fn slots_of<'a, K>(
    lv: &ServerLevel<'_>,
    view: &'a [Option<ItemStack>],
    key: impl Fn(&'a ItemStack) -> K,
) -> Vec<Option<package::Slot<K>>> {
    view.iter()
        .map(|s| {
            s.as_ref().map(|s| {
                let id = body::item_id(&*lv.host, s);
                package::Slot {
                    key: key(s),
                    count: s.count(),
                    max: crate::glue::logistics::items::max_stack(&*lv.host, s),
                    bulky: !create_engine::toolbox::fits_inside_container_items(
                        &id,
                        &config::rules(),
                    ),
                    package: package::is_package(&id),
                }
            })
        })
        .collect()
}

/// What a packing took: the package taken whole, or a new box of the contents.
fn packed_stack(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    inv: &Inv,
    view: &[Option<ItemStack>],
    packed: &package::Packed,
    boxed: Option<&mut Vec<ItemStack>>,
) -> Option<ItemStack> {
    let mut taken: HashMap<usize, Parcel<ItemStack>> = HashMap::new();
    for &(slot, n) in &packed.taken {
        if let Some(p) = inv::take(lv, dim, inv, slot, n) {
            taken.insert(slot, p);
        }
    }
    if let Some(p) = packed.package.and_then(|s| taken.remove(&s)) {
        return Some(p.stack);
    }
    let contents: Vec<Option<ItemStack>> = packed
        .contents
        .iter()
        .map(|c| {
            let (from, n) = (*c)?;
            body::with_count(view.get(from)?.as_ref()?, n)
        })
        .collect();
    if let Some(boxed) = boxed {
        boxed.extend(contents.iter().flatten().cloned());
    }
    new_box(lv, pos, &contents)
}

/// `PackagerBlockEntity.attemptToSend(null)`: the inventory behind packed into one box (a
/// package there goes as it is), addressed with the packager's address, sliding out.
fn attempt_send(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) {
    update_sign_address(lv, dim, pos);
    if with(dim, |pk| pk.packager(pos).repackager) {
        attempt_repackage(lv, dim, pos);
        return;
    }
    let Some((at, inv)) = behind_inv(lv, dim, pos) else {
        return;
    };
    // A packager behind a packager is no inventory to it (`instanceof PackagerItemHandler`).
    if inv.is_packager() {
        return;
    }
    let view = inv::view(lv, dim, &inv);
    let packed = package::pack(&slots_of(lv, &view, Same));
    let Some(packed) = packed else { return };
    let Some(mut stack) = packed_stack(lv, dim, pos, &inv, &view, &packed, None) else {
        return;
    };
    let address = with(dim, |pk| pk.packager(pos).address.clone());
    let address = (!package::is_blank(&address)).then_some(address);
    body::set_address(&mut stack, address.as_deref());
    with(dim, |pk| {
        pk.packager(pos).send(Parcel {
            stack,
            address: address.unwrap_or_default(),
        });
        pk.activate(pos);
    });
    crate::glue::advancements::award_placer(lv, pos, "packager");
    let _ = at;
}

/// `unwrapBox`: whether the package's contents fit the inventory behind (`simulate`), else
/// they go in (`DefaultUnpackingHandler.unpack`) and the tray slides in. An empty package
/// always unwraps, without the tray.
fn unwrap(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    stack: &ItemStack,
    simulate: bool,
) -> bool {
    if !with(dim, |pk| pk.packager(pos).can_unwrap()) {
        return false;
    }
    if with(dim, |pk| pk.packager(pos).repackager) {
        return unwrap_whole(lv, dim, pos, stack, simulate);
    }
    let items: Vec<ItemStack> = body::contents(&*lv.host, stack)
        .into_iter()
        .flatten()
        .collect();
    if items.is_empty() {
        return true;
    }
    // The block behind may unpack its own way (`UnpackingHandler.REGISTRY`).
    if let Some(own) = unpacking::unpack(lv, pos, stack, &items, simulate) {
        if own == Own::Unpacked && !simulate {
            slid_in(lv, dim, pos, stack);
        }
        return own != Own::Refused;
    }
    let Some((at, inv)) = behind_inv(lv, dim, pos) else {
        return false;
    };
    let basin = lv.block_state(at).map(|s| s.block()) == Some(states::key(Block::Basin));
    let _mode = basin.then(PackagerMode::on);
    if simulate {
        return match &inv {
            Inv::Packager(_) => false,
            Inv::Cap(items_cap) => inv::fits(lv, items_cap, &items),
            // A port takes packages only.
            Inv::Port(_) => items
                .iter()
                .all(|i| package::is_package(&body::item_id(&*lv.host, i))),
        };
    }
    if inv.is_packager() {
        return false;
    }
    for i in items {
        if let Some(left) = inv::insert(lv, dim, &inv, parcel(i)) {
            // `unpack` trusts its simulation: what still did not fit drops.
            drop_stack(lv, center(pos), left.stack);
        }
    }
    slid_in(lv, dim, pos, stack);
    true
}

/// The tray of the packager at `pos` slides in with package `stack`, now unpacked.
fn slid_in(lv: &ServerLevel<'_>, dim: usize, pos: [i32; 3], stack: &ItemStack) {
    box_draw::unwrapped(dim, pos, body::item_id(&*lv.host, stack));
    with(dim, |pk| {
        pk.packager(pos).unwrapped();
        pk.activate(pos);
    });
}

/// Whether the block behind the packager at `pos` unpacks its own way and has no room for package
/// `stack` any more. Java asks and unpacks in one go; a package other blocks' automation puts in
/// is unpacked once the whole transfer is settled, and what came before may have filled the block.
fn no_longer_fits(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3], stack: &ItemStack) -> bool {
    if with(dim, |pk| pk.packager(pos).repackager) {
        return false;
    }
    let items: Vec<ItemStack> = body::contents(&*lv.host, stack)
        .into_iter()
        .flatten()
        .collect();
    !items.is_empty() && unpacking::unpack(lv, pos, stack, &items, true) == Some(Own::Refused)
}

/// Package `stack`, taken in by the packager at `pos` after it said it unpacks, is unpacked. One
/// that doesn't go in after all, by no word of an addon's block, drops.
fn unwrap_taken(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3], stack: &ItemStack) -> bool {
    let went = unwrap(lv, dim, pos, stack, false);
    if !went {
        drop_stack(lv, center(pos), stack.clone());
    }
    went
}

/// `RepackagerBlockEntity.unwrapBox`: the package goes into the inventory behind as it is, when
/// a slot takes it.
fn unwrap_whole(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    stack: &ItemStack,
    simulate: bool,
) -> bool {
    let Some((_, inv)) = behind_inv(lv, dim, pos) else {
        return false;
    };
    let room = match &inv {
        Inv::Packager(_) => return false,
        Inv::Cap(items) => inv::has_empty(lv, items),
        Inv::Port(p) => with(dim, |pk| {
            pk.ports.get(p).is_some_and(|port| {
                port.automation_takes(&body::address(stack)) && !port.backed_up()
            })
        }),
    };
    if !room || simulate {
        return room;
    }
    if let Some(left) = inv::insert(lv, dim, &inv, parcel(stack.clone())) {
        drop_stack(lv, center(pos), left.stack);
    }
    slid_in(lv, dim, pos, stack);
    true
}

/// `RepackagerBlockEntity.attemptToSend`: a package without order data in the inventory behind
/// goes out as it is (with the sign's address); else, once every fragment of an order is there,
/// they are taken and the order goes out repacked (`PackageRepackageHelper`), queued.
/// `PackagerBlockEntity.updateSignAddress`: the text of a sign on any side of the packager (its
/// front, else its back; the lines joined by spaces) is its address, the last side found
/// winning. With no sign written, the address set before (`/create_debug address`) stays.
fn update_sign_address(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) {
    let mut found = None;
    for d in Dir::ALL {
        let o = d.offset();
        let at = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        if let Some(text) = sign_text(lv, at) {
            found = Some(text);
        }
    }
    if let Some(address) = found {
        with(dim, |pk| pk.packager(pos).address = address);
    }
}

/// The written text of the sign at `pos` (`getSign`): its front's lines, else its back's.
fn sign_text(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    let host: &dyn crate::platform::Host = &*lv.host;
    let state = lv.block_state(pos)?;
    if crate::glue::block_in_tag(host.tags(), state.block(), "minecraft:all_signs") != Some(true) {
        return None;
    }
    let data = lv.host.block_entity(lv.level, pos)?.data(host)?;
    for side in ["front_text", "back_text"] {
        let Some(Tag::Compound(text)) = data.get(&side.into()) else {
            continue;
        };
        let Some(Tag::List(messages)) = text.get(&"messages".into()) else {
            continue;
        };
        let mut address = String::new();
        for m in messages {
            let line = component_text(m);
            if !line.trim().is_empty() {
                address.push_str(line.trim());
                address.push(' ');
            }
        }
        if !address.trim().is_empty() {
            return Some(address.trim().to_owned());
        }
    }
    None
}

/// A text component's plain text, as a sign keeps it: a string (JSON or plain) or a compound
/// with `text` and `extra`.
fn component_text(tag: &Tag) -> String {
    match tag {
        Tag::String(s) => {
            let s = s.to_string_lossy();
            match s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
                None if s.starts_with('{') => s
                    .split("\"text\":\"")
                    .skip(1)
                    .filter_map(|r| r.split('"').next())
                    .collect(),
                None => s,
            }
        }
        Tag::Compound(c) => {
            let mut out = match c.get(&"text".into()) {
                Some(Tag::String(t)) => t.to_string_lossy(),
                _ => String::new(),
            };
            if let Some(Tag::List(extra)) = c.get(&"extra".into()) {
                for e in extra {
                    out.push_str(&component_text(e));
                }
            }
            out
        }
        Tag::List(parts) => parts.iter().map(component_text).collect(),
        _ => String::new(),
    }
}

fn attempt_repackage(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) {
    if !with(dim, |pk| {
        let k = pk.packager(pos);
        k.can_send() && k.queue.is_empty()
    }) {
        return;
    }
    let Some((_, inv)) = behind_inv(lv, dim, pos) else {
        return;
    };
    if inv.is_packager() {
        return;
    }
    let view = inv::view(lv, dim, &inv);
    let mut fragments: Vec<(usize, create_engine::stock::OrderData<ItemStack>)> = Vec::new();
    let mut completed = None;
    for (slot, s) in view.iter().enumerate() {
        let Some(s) = s else { continue };
        if !package::is_package(&body::item_id(&*lv.host, s)) {
            continue;
        }
        let Some(order) = body::order(&*lv.host, s) else {
            // Not fragmented: it goes out as it is.
            let Some(mut p) = inv::take(lv, dim, &inv, slot, 1) else {
                return;
            };
            let address = with(dim, |pk| pk.packager(pos).address.clone());
            if !package::is_blank(&address) {
                body::set_address(&mut p.stack, Some(&address));
                p.address = address;
            }
            with(dim, |pk| {
                pk.packager(pos).send(p);
                pk.activate(pos);
            });
            return;
        };
        let id = order.order_id;
        fragments.push((slot, order));
        let mine: Vec<&create_engine::stock::OrderData<ItemStack>> = fragments
            .iter()
            .filter(|f| f.1.order_id == id)
            .map(|f| &f.1)
            .collect();
        if create_engine::stock::is_order_complete(&mine) {
            completed = Some(id);
            break;
        }
    }
    let Some(id) = completed else { return };
    let mut frags = Vec::new();
    for (slot, order) in fragments.into_iter().filter(|f| f.1.order_id == id) {
        let Some(s) = view[slot].as_ref() else {
            continue;
        };
        frags.push(create_engine::stock::Fragment {
            order: stock::order_data_key(&order),
            address: body::address(s),
            contents: body::contents(&*lv.host, s)
                .into_iter()
                .flatten()
                .map(|i| (stock::Key::of(&i), i.count()))
                .collect(),
        });
    }
    let host: &dyn crate::platform::Host = &*lv.host;
    let time = lv.game_time();
    let boxes = create_engine::stock::repack(
        &frags,
        id,
        |k| crate::glue::logistics::items::max_stack(host, &k.0),
        || stock::next_int(time),
    );
    // Every fragment of the order leaves the inventory.
    for (slot, s) in view.iter().enumerate() {
        let fragment = s.as_ref().is_some_and(|s| {
            package::is_package(&body::item_id(&*lv.host, s))
                && body::order(&*lv.host, s).is_some_and(|o| o.order_id == id)
        });
        if fragment {
            inv::take(lv, dim, &inv, slot, 1);
        }
    }
    for b in boxes {
        let contents: Vec<Option<ItemStack>> = b
            .contents
            .iter()
            .map(|(k, n)| body::with_count(&k.0, *n))
            .collect();
        let Some(mut stack) = new_box(lv, pos, &contents) else {
            continue;
        };
        body::set_address(&mut stack, Some(&b.address));
        body::set_order(&*lv.host, &mut stack, &stock::order_data_stack(&b.order));
        with(dim, |pk| {
            pk.packager(pos).queue.push_back((
                Parcel {
                    stack,
                    address: b.address.clone(),
                },
                b.count,
            ))
        });
    }
    with(dim, |pk| pk.activate(pos));
}

/// `PackageItem.containing`: a box of a random style holding `contents`.
fn new_box(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    contents: &[Option<ItemStack>],
) -> Option<ItemStack> {
    let mut seed = (lv.game_time() as u64)
        ^ (pos[0] as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (pos[2] as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (pos[1] as u64) << 40;
    let next = |n: u32| {
        seed ^= seed >> 31;
        seed = seed.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        seed ^= seed >> 29;
        (seed % u64::from(n.max(1))) as u32
    };
    let mut b = body::new_stack(&*lv.host, package::random_box(next), 1)?;
    body::set_contents(&*lv.host, &mut b, contents);
    Some(b)
}

/// The packager's inventory as `getAvailableItems` sums it, and which inventory it is
/// (`InventoryIdentifier`: a vault's first block, else the backing slots the face reaches, as
/// `AllInventoryIdentifiers` tells the faces of a sided container apart), or None when nothing
/// is behind it. A packager behind it is an inventory of nothing.
pub fn available(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
) -> (
    create_engine::stock::Summary<stock::Key>,
    Option<create_engine::stock::InventoryId>,
) {
    use create_engine::stock::InventoryId;
    let mut s = create_engine::stock::Summary::default();
    let Some((at, inv)) = behind_inv(lv, dim, pos) else {
        return (s, None);
    };
    let vault = block_of(lv.block(at)) == Some(Block::ItemVault);
    let vault_start = vault
        .then(|| with_world(|w| w.dims[dim].vaults.inventory(at)).flatten())
        .flatten()
        .and_then(|parts| parts.iter().min().copied());
    let id = match (&inv, vault_start) {
        (_, Some(start)) => InventoryId::Block(start),
        (Inv::Cap(items), None) => {
            let host = &mut *lv.host;
            let size = items.size(host);
            let slots: Vec<_> = (0..size)
                .map(|i| items.backing(host, i).map(|b| (b.pos, b.slot)))
                .collect();
            InventoryId::of_face(at, slots)
        }
        _ => InventoryId::Block(at),
    };
    if inv.is_packager() {
        return (s, Some(id));
    }
    for stack in inv::view(lv, dim, &inv).iter().flatten() {
        s.add(&stock::Key::of(stack), stack.count() as i32);
    }
    (s, Some(id))
}

/// `isTooBusyFor`: a packager with that many boxes queued takes no order.
pub fn too_busy(
    dim: usize,
    pos: [i32; 3],
    coming: usize,
    kind: create_engine::stock::RequestType,
) -> bool {
    with(dim, |pk| {
        let packager = pk.packagers.get(&pos);
        packager.map_or(coming > kind.busy_at(), |k| k.too_busy(coming, kind))
    })
}

/// `performPackageRequests` for one packager: up to 100 boxes of its requests
/// (`attemptToSend(requests)`), each sliding out or queued. The stacks put in boxes (not
/// packages sent as they are), for `deductFromAccurateSummary`.
pub fn perform_requests(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    queue: &mut std::collections::VecDeque<create_engine::stock::Request<stock::Key>>,
) -> Vec<ItemStack> {
    let mut boxed = Vec::new();
    for _ in 0..create_engine::stock::MAX_PACKAGES {
        if queue.is_empty() {
            break;
        }
        let Some((_, inv)) = behind_inv(lv, dim, pos) else {
            break;
        };
        if inv.is_packager() {
            break;
        }
        let view = inv::view(lv, dim, &inv);
        let mut slots = slots_of(lv, &view, stock::Key::of);
        let Some(r) = create_engine::stock::pack_requests(&mut slots, queue) else {
            continue;
        };
        let Some(mut stack) = packed_stack(lv, dim, pos, &inv, &view, &r.packed, Some(&mut boxed))
        else {
            continue;
        };
        body::set_address(&mut stack, Some(&r.address));
        body::set_order(&*lv.host, &mut stack, &stock::order_data_stack(&r.order));
        if with(dim, |pk| pk.packager(pos).sends_now()) {
            crate::glue::advancements::award_placer(lv, pos, "packager");
        }
        with(dim, |pk| {
            pk.packager(pos).send_or_queue(Parcel {
                stack,
                address: r.address.clone(),
            });
            pk.activate(pos);
        });
    }
    // At once, as a frozen server ticks no packager.
    if !boxed.is_empty() {
        persist::mark_pos_unsaved(dim, pos);
    }
    boxed
}

/// `redstoneModeActive`: a packager with a stock link on it packs for its network only, not on
/// a signal; a re-packager always on a signal.
fn redstone_mode(lv: &ServerLevel<'_>, dim: usize, pos: [i32; 3]) -> bool {
    with(dim, |pk| {
        pk.packagers.get(&pos).is_some_and(|k| k.repackager)
    }) || stock::link_of(lv, pos).is_none()
}

/// A frogport looks at its inventories (`lazyTick`): what it caught for its address goes down
/// into the inventory below (`tryPushingToAdjacentInventories`), then a package not for it,
/// its own or from below, is sent onto its chain (`tryPullingFromOwnAndAdjacentInventories`).
/// It looks again at its next lazy tick (every 11 ticks) while something waits, and while an
/// inventory is below it (that inventory's changes are not told: Create's lazy tick).
fn frogport(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) {
    let Some(animating) = with(dim, |pk| pk.ports.get(&pos).map(|p| p.is_animating())) else {
        return;
    };
    if animating {
        return;
    }
    let below = [pos[0], pos[1] - 1, pos[2]];
    let below_is_frog = with(dim, |pk| pk.ports.get(&below).is_some_and(|p| p.frog));
    let inv = if below_is_frog {
        None
    } else {
        inv::at(lv, dim, below, Direction::Up)
    };
    let mut failed = false;
    if let Some(inv) = &inv {
        for slot in 0..create_engine::port::SLOTS {
            let p = with(dim, |pk| {
                let port = pk.ports.get_mut(&pos)?;
                let gives = port.items[slot]
                    .as_ref()
                    .is_some_and(|b| port.automation_gives(&b.address));
                if gives { port.items[slot].take() } else { None }
            });
            let Some(p) = p else { continue };
            if let Some(back) = inv::insert(lv, dim, inv, p) {
                with(dim, |pk| {
                    if let Some(port) = pk.ports.get_mut(&pos) {
                        port.items[slot] = Some(back);
                    }
                });
                failed = true;
            } else {
                with(dim, |pk| pk.touch(pos));
            }
        }
    }
    with(dim, |pk| {
        if let Some(port) = pk.ports.get_mut(&pos) {
            port.failed_export = failed;
        }
    });
    let mut waiting = failed || inv.is_some();
    if with(dim, |pk| pk.can_send(pos)) {
        if !with(dim, |pk| pk.send_own(pos))
            && let Some(inv) = &inv
        {
            let filter = with(dim, |pk| port_filter(pk, pos));
            let view = inv::view(lv, dim, inv);
            let packager = inv.is_packager();
            let slot = view.iter().position(|s| {
                s.as_ref().is_some_and(|s| {
                    package::is_package(&body::item_id(&*lv.host, s))
                        && (packager
                            || filter
                                .as_deref()
                                .is_none_or(|f| !package::match_address(&body::address(s), f)))
                })
            });
            if let Some(slot) = slot
                && let Some(p) = inv::take(lv, dim, inv, slot, 1)
            {
                with(dim, |pk| pk.start(pos, p, true));
            }
        }
    } else {
        // Held back by its target: it waits only if it has something to send.
        let own = with(dim, |pk| {
            let port = pk.ports.get(&pos);
            port.is_some_and(|p| p.target.is_some() && p.has_outgoing())
        });
        waiting |= own;
    }
    if waiting {
        with(dim, |pk| pk.retry(pos));
    }
}

/// The frogport's filter (`getFilterString`).
fn port_filter(pk: &Pk, pos: [i32; 3]) -> Option<String> {
    let port = pk.ports.get(&pos)?;
    port.filter_string().map(str::to_owned)
}

/// A right click on a packager (`PackagerBlock.useItemOn`): a wrench, a frogport or a gauge in
/// hand (or a stock link, unless one is on it) passes; with nothing held, a package in hand is
/// unpacked into the inventory behind; a held box goes to the player.
fn use_packager(
    host: &mut dyn ServerHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let click = event.click;
    let dimension = click.dimension.key().id();
    let mut lv = ServerLevel::new(host, dimension)?;
    let (dim, pos) = (lv.dim, click.pos);
    let hand = click.stack.map(|s| body::item_id(&*lv.host, s));
    let linked = stock::link_of(&lv, pos).is_some();
    if hand.as_deref().is_some_and(|h| {
        matches!(h, "create:package_frogport" | "create:factory_gauge")
            || crate::glue::items::is_wrench_id(h)
            || (h == "create:stock_link" && !linked)
    }) {
        return Some(InteractionResult::TryWithEmptyHand);
    }
    let (animating, held) = with(dim, |pk| {
        let p = pk.packager(pos);
        (p.animation_ticks > 0, p.held.is_some())
    });
    if animating {
        return Some(InteractionResult::Success);
    }
    let player = crate::glue::clicker(&*lv.host, click)?;
    if !held {
        let Some(stack) = click.stack.cloned() else {
            return Some(InteractionResult::Success);
        };
        let id = body::item_id(&*lv.host, &stack);
        if !package::is_package(&id) || !unwrap(&mut lv, dim, pos, &stack, true) {
            return Some(InteractionResult::Success);
        }
        if !super::items::shrink_held(&mut *lv.host, player, click.hand, 1) {
            return Some(InteractionResult::Success);
        }
        unwrap_taken(&mut lv, dim, pos, &stack);
        automation::sync(&mut lv);
        stock::stock_check(&mut lv, dim, pos);
        let (sound, volume, pitch) = create_engine::moving_use::DEPOT_PLOP;
        let _ = lv.level.play_sound(
            &mut *lv.host,
            sound,
            center(pos),
            SoundSource::Blocks,
            volume,
            pitch,
            None,
        );
        return Some(InteractionResult::Success);
    }
    let Some(b) = with(dim, |pk| inv::take_box(pk, pos)) else {
        return Some(InteractionResult::Success);
    };
    // `placeItemBackInInventory`: into the inventory, else dropped.
    crate::glue::items::give_back(&mut *lv.host, player, b.stack);
    with(dim, |pk| pk.wake([pos[0], pos[1] + 1, pos[2]]));
    automation::sync(&mut lv);
    Some(InteractionResult::Success)
}

/// `PackagerItemHandler.insertItem` of one package from a mechanical arm (its `PackagerType`
/// point): while it holds no box and sends none, a package that unwraps into the inventory
/// behind is unwrapped (only looked at with `simulate`). Whether it took one.
pub fn arm_insert(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: &ItemStack,
    simulate: bool,
) -> bool {
    let dim = lv.dim;
    let busy = with(dim, |pk| {
        let p = pk.packager(pos);
        p.held.is_some() || !p.queue.is_empty()
    });
    let id = body::item_id(&*lv.host, stack);
    if busy || !package::is_package(&id) || !unwrap(lv, dim, pos, stack, true) {
        return false;
    }
    if !simulate {
        unwrap_taken(lv, dim, pos, stack);
        stock::stock_check(lv, dim, pos);
    }
    true
}

/// `PackagerItemHandler.extractItem` for a mechanical arm: the box it holds, while it is not
/// animating (only looked at with `simulate`).
pub fn arm_extract(lv: &mut ServerLevel<'_>, pos: [i32; 3], simulate: bool) -> Option<ItemStack> {
    let dim = lv.dim;
    if simulate {
        return with(dim, |pk| {
            let p = pk.packager(pos);
            if p.animation_ticks != 0 {
                return None;
            }
            p.held.as_ref().map(|b| b.stack.clone())
        });
    }
    let b = with(dim, |pk| inv::take_box(pk, pos))?;
    with(dim, |pk| pk.wake([pos[0], pos[1] + 1, pos[2]]));
    Some(b.stack)
}

/// `PackagerBlock.useItemOn` and `FrogportBlock.useItemOn` / `useWithoutItem` on the client:
/// what the server's clicks take, answered from the state and the hand.
fn predict_package(
    host: &mut dyn crate::platform::ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let (block, _) = crate::glue::client_state(&*host, event.state)?;
    let held = event.click.stack.map(|s| s.item().name(&*host));
    if block == Block::PackageFrogport {
        return predict_frogport(host, event.click, held.as_deref());
    }
    if !is_packager(block) {
        return None;
    }
    let (_, props) = crate::glue::contraptions::state_name_props(&*host, event.state)?;
    let linked = props.iter().any(|(k, v)| k == "linked" && v == "true");
    let passes = held.as_deref().is_some_and(|h| {
        matches!(h, "create:factory_gauge" | "create:package_frogport")
            || crate::glue::items::is_wrench_id(h)
            || (h == "create:stock_link" && !linked)
    });
    Some(if passes {
        InteractionResult::TryWithEmptyHand
    } else {
        InteractionResult::Success
    })
}

/// `PackagePortBlockEntity.use` on the client: not sneaking, the click is the port's; the wrench
/// and the frogport's own item (choosing a target) pass.
fn predict_frogport(
    host: &mut dyn crate::platform::ClientHost,
    click: &crate::platform::BlockClick<'_>,
    held: Option<&str>,
) -> Option<InteractionResult> {
    let player = host.player(click.player)?;
    if held.is_some_and(|h| h == "create:package_frogport" || crate::glue::items::is_wrench_id(h))
        || super::items::sneaking(&*host, player)
    {
        return None;
    }
    Some(InteractionResult::Success)
}

/// `PackagePortBlockEntity.use`: the main hand's click, not sneaking, opens the port's menu; a
/// `FakePlayer`'s passes.
pub(crate) fn use_port(
    host: &mut dyn ServerHost,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(&*host, click)?;
    if crate::glue::is_fake(&*host, player) {
        return Some(InteractionResult::Pass);
    }
    // Create's `PASS_TO_DEFAULT` opens nothing; `None` would let the game open a bare menu.
    if player.entity().is_shift_key_down(&*host) == Some(true) {
        return Some(InteractionResult::Fail);
    }
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    if frog_draw::put_on_goggles(&mut lv, click) {
        return Some(InteractionResult::Success);
    }
    if port_clipboard(&mut lv, player, click.pos) {
        return Some(InteractionResult::Success);
    }
    if !port_screen::open(&mut lv, player, click.pos) {
        return None;
    }
    Some(InteractionResult::Success)
}

/// `PackagePortBlockEntity.use` with a clipboard in the main hand: the port's address is written
/// on it, and the screen does not open. False without a clipboard.
pub(crate) fn port_clipboard(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    let held = super::items::held(&*lv.host, player, Hand::Main);
    let Some(clip) = held.filter(|s| s.item().name(&*lv.host) == "create:clipboard") else {
        return false;
    };
    let filter = with(lv.dim, |pk| pk.ports.get(&pos).map(|p| p.filter.clone()));
    if let Some((clip, address)) = filter.and_then(|f| address_to_clipboard(&clip, &f))
        && super::items::set_held(lv.host, player, Hand::Main, Some(clip))
    {
        let line = Text::translate(
            "create.clipboard.address_added",
            vec![Text::literal(address)],
        );
        let _ = player.action_bar(lv.host, line);
    }
    true
}

/// `PackagePortBlockEntity.addAddressToClipboard`: `#address` added to the first page with room
/// (twelve entries), or a new one, unless the clipboard has it already; it is then written on.
fn address_to_clipboard(clip: &ItemStack, address: &str) -> Option<(ItemStack, String)> {
    use super::display::clipboard;
    if address.trim().is_empty() {
        return None;
    }
    let mut content = clipboard::content(clip);
    let entry = format!("#{address}");
    let spaced = format!("# {address}");
    if content
        .pages
        .iter()
        .flatten()
        .any(|e| e.text == entry || e.text == spaced)
    {
        return None;
    }
    let page = match content.pages.iter().position(|p| p.len() <= 11) {
        Some(i) => i,
        None => {
            content.pages.push(Vec::new());
            content.pages.len() - 1
        }
    };
    content.pages[page].push(create_engine::clipboard::Entry {
        checked: false,
        text: entry,
        icon: None,
        came: None,
    });
    content.kind = create_engine::clipboard::Kind::Written;
    Some((
        clipboard::with_content(clip, Some(&content)),
        address.to_owned(),
    ))
}

/// Packagers', frogports' and postboxes' own moments: a packager's click, and what comparators
/// read of each.
struct PackageBlock;

#[crate::platform::sunrise_part]
impl BlockPart for PackageBlock {
    /// A port's slots changed: its menu took or gave a package (`automation`).
    fn contents_changed(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ContentsChangedEvent,
    ) {
        let Some(dimension) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .map(|d| d.to_string())
        else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if with(lv.dim, |pk| pk.ports.contains_key(&pos)) {
            automation::port_contents_changed(&mut lv, pos);
            automation::sync(&mut lv);
        }
    }

    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => return predict_package(host, event),
        };
        let b = block_of(states::id(event.state)?)?;
        if b == Block::PackageFrogport {
            let held = event.click.stack.map(|s| s.item().name(&*host));
            // The wrench and the frogport's own item (choosing a target) pass.
            if held.as_deref().is_some_and(|h| {
                h == "create:package_frogport" || crate::glue::items::is_wrench_id(h)
            }) {
                return None;
            }
            return use_port(host, event.click).map(|r| match r {
                InteractionResult::Pass => InteractionResult::TryWithEmptyHand,
                r => r,
            });
        }
        if !is_packager(b) {
            return None;
        }
        use_packager(host, event)
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut crate::platform::UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                let (Block::PackageFrogport, _) = crate::glue::client_state(&*host, event.state)?
                else {
                    return None;
                };
                return predict_frogport(host, event.click, None);
            }
        };
        if block_of(states::id(event.state)?)? != Block::PackageFrogport {
            return None;
        }
        use_port(host, event.click)
    }

    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut AnalogOutputEvent,
    ) {
        let Some(dim) = level_index(event.dimension.key().id()) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        event.output = analog(dim, pos).unwrap_or(0);
    }
}

/// A packager's address (its sign's) or a port's filter (`addressFilter`, `filterChanged`).
fn set_address(dim: usize, pos: [i32; 3], text: &str) -> String {
    let line = with(dim, |pk| {
        if let Some(p) = pk.packagers.get_mut(&pos) {
            p.address = text.to_owned();
            pk.touch(pos);
            return format!("packager address \"{text}\"");
        }
        if let Some(p) = pk.ports.get_mut(&pos) {
            p.filter = text.to_owned();
            pk.register(pos);
            pk.wake(pos);
            pk.touch(pos);
            return format!("port filter \"{text}\"");
        }
        "no packager or port there".to_owned()
    });
    station_ports::filter_changed(dim, pos);
    line
}

/// A frogport's target: a chain conveyor, round its wheel at an angle or along one of its
/// chains (`ChainConveyorFrogportTarget`, `setup`: flipped when the chain runs backwards).
fn set_frogport(dim: usize, pos: [i32; 3], words: &[&str], here: [f64; 3]) -> String {
    let usage = "usage: create_debug frogport <x y z> <conveyor x y z> <angle | distance dx dy dz>";
    let Some(conveyor) = coords(words, Some(here)) else {
        return usage.into();
    };
    let Some(chain_pos) = words.get(3).and_then(|w| w.parse::<f32>().ok()) else {
        return usage.into();
    };
    let connection = if words.len() >= 7 {
        coords(&words[4..], None)
    } else {
        None
    };
    with(dim, |pk| {
        if !pk.ports.get(&pos).is_some_and(|p| p.frog) {
            return "no frogport there".to_owned();
        }
        let Some(c) = pk.chains.conveyors.get(&conveyor) else {
            return "no chain conveyor there".to_owned();
        };
        if connection.is_some_and(|k| !c.connections.contains(&k)) {
            return "no such chain on that conveyor".to_owned();
        }
        let flipped = c.speed < 0.0;
        if let Some(old) = pk.ports[&pos].target {
            pk.chains.deregister_port(pos, old.conveyor);
        }
        if let Some(port) = pk.ports.get_mut(&pos) {
            port.target = Some(Target {
                conveyor,
                chain_pos,
                connection,
                flipped,
            });
        }
        pk.register(pos);
        pk.wake(pos);
        pk.touch(pos);
        format!("frogport on {conveyor:?} at {chain_pos} {connection:?}")
    })
}

/// `getChainsFromInventory(.., false)`: `cost` chains out of the inventory in Create's order
/// (`items::payable`), all or nothing. The stacks taken from, as they were (`items::refund` gives
/// them back), or None.
fn take_chains(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    mut cost: u32,
) -> Option<Vec<(super::items::Slot, ItemStack)>> {
    let mut plan = Vec::new();
    for (slot, s) in super::items::payable(&*lv.host, player, |s| {
        s.item().name(&*lv.host) == "minecraft:iron_chain"
    }) {
        let n = s.count().min(cost);
        if n == 0 {
            break;
        }
        cost -= n;
        plan.push((slot, s, n));
    }
    if cost != 0 {
        return None;
    }
    super::items::debit(&mut *lv.host, player, plan)
}

/// `ChainConveyorConnectionPacket` with `connect`: `player` joins two conveyors, their chains
/// taken outside creative, if a click there could (`validateAndConnect`).
fn chain_connected(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((dimension, first, k)) = chain_message(&*host, player, data) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    if k == [0; 3] {
        let hand = super::items::held(&*lv.host, player, Hand::Main)
            .filter(|s| s.item().name(&*lv.host) == "minecraft:iron_chain")
            .map_or(Hand::Off, |_| Hand::Main);
        if let Some(living) = lv.host.living(player.entity()) {
            let _ = living.swing(&mut *lv.host, hand, true);
        }
        return;
    }
    let pos = [first[0] + k[0], first[1] + k[1], first[2] + k[2]];
    let dim = lv.dim;
    let stands = |lv: &ServerLevel<'_>, p| block_of(lv.block(p)) == Some(Block::ChainConveyor);
    let connections = stands(&lv, pos).then(|| {
        with(dim, |pk| {
            let conveyor = pk.chains.conveyors.get(&pos);
            conveyor.map_or_else(Vec::new, |c| c.connections.clone())
        })
    });
    let rules = config::rules();
    let full = with(dim, |pk| {
        let conveyor = pk.chains.conveyors.get(&first);
        conveyor
            .is_some_and(|c| c.connections.len() >= rules.max_chain_conveyor_connections as usize)
    });
    let held = chain_preview::chains_of(&*lv.host, player);
    let join = create_engine::chain_preview::joining(
        k,
        connections.as_deref(),
        stands(&lv, first) && !full,
        held,
        &rules,
    );
    if join.refused.is_some() {
        return;
    }
    let paid = match join.cost {
        None => Vec::new(),
        Some(cost) => match take_chains(&mut lv, player, cost) {
            Some(paid) => paid,
            None => return,
        },
    };
    if !chain_command(&mut lv, first, pos, true).starts_with("chain ") {
        super::items::refund(&mut *lv.host, player, paid);
    }
}

pub(super) fn max_chain_length() -> f64 {
    f64::from(config::rules().max_chain_conveyor_length)
}

/// `ChainConveyorConnectionHandler`'s connection (the chain item's, after its checks; the
/// command's, with none) or its removal.
fn chain_command(lv: &mut ServerLevel<'_>, a: [i32; 3], b: [i32; 3], on: bool) -> String {
    let dim = lv.dim;
    let mut drops = Vec::new();
    let ok = with(dim, |pk| {
        let ok = if on {
            pk.chains.connect(a, b)
        } else {
            let had = pk.chains.conveyors.get(&a).is_some_and(|c| {
                c.connections
                    .contains(&[b[0] - a[0], b[1] - a[1], b[2] - a[2]])
            });
            let mut ev = Vec::new();
            pk.chains.disconnect(a, b, &mut ev);
            for e in ev {
                if let chain::Event::Drop(at, p) = e {
                    drops.push((at, p.stack));
                }
            }
            had
        };
        if ok {
            pk.conveyor_changed(a);
            pk.conveyor_changed(b);
            pk.touch(a);
            pk.touch(b);
        }
        ok
    });
    sync_far(dim, a);
    sync_far(dim, b);
    for (at, s) in drops {
        fall(lv, at, s);
    }
    match (ok, on) {
        (true, true) => format!("chain {a:?} - {b:?}"),
        (true, false) => format!("unchained {a:?} - {b:?}"),
        (false, _) => "no such conveyors or chain".to_owned(),
    }
}

/// The dimension, the conveyor and the offset from it of a client's
/// `ChainConveyorConnectionPacket`, while the player may ask for it.
fn chain_message(
    host: &dyn ServerHost,
    player: PlayerRef,
    data: &[u8],
) -> Option<(String, [i32; 3], [i32; 3])> {
    let ints = data.first_chunk::<24>()?;
    let v = |i: usize| i32::from_le_bytes(ints[i * 4..i * 4 + 4].try_into().unwrap_or([0; 4]));
    let (pos, k) = ([v(0), v(1), v(2)], [v(3), v(4), v(5)]);
    let dimension = net::configurable(host, player, pos, max_chain_length() + 16.0)?;
    let length: f64 = k.iter().map(|&d| f64::from(d).powi(2)).sum();
    (length < (max_chain_length() + 1.0).powi(2)).then_some((dimension, pos, k))
}

/// `ChainConveyorConnectionPacket` with `connect` false: a chain taken off with a wrench, its
/// chains handed back outside creative.
fn chain_unhooked(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((dimension, pos, k)) = chain_message(&*host, player, data) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let target = [pos[0] + k[0], pos[1] + k[1], pos[2] + k[2]];
    if [pos, target].map(|p| block_of(lv.block(p))) != [Some(Block::ChainConveyor); 2] {
        return;
    }
    let reversed = with(lv.dim, |pk| {
        pk.chains.conveyors.get(&pos).map(|c| c.reversed)
    });
    if !chain_command(&mut lv, pos, target, false).starts_with("unchained ") {
        return;
    }
    chain_break_effect(&mut lv, pos, k, reversed.unwrap_or(false));
    chains_back(lv.host, player, k);
    let Some(at) = player.entity().position(&*lv.host) else {
        return;
    };
    let at = at.map(|c| c.floor() + 0.5);
    let _ = lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.chain.break",
        at,
        SoundSource::Blocks,
        1.0,
        1.0,
        None,
    );
}

/// The chains of connection `k` back to `player`, none in creative.
fn chains_back(host: &mut dyn ServerHost, player: PlayerRef, k: [i32; 3]) {
    if super::items::creative(&*host, player) {
        return;
    }
    let mut cost = chain::chain_cost(k).max(0) as u32;
    while cost > 0 {
        let n = cost.min(64);
        if let Some(s) = body::new_stack(&*host, "minecraft:iron_chain", n) {
            super::items::give_back(host, player, s);
        }
        cost -= n;
    }
}

/// `spawnDestroyParticles` for `chainDestroyed`'s effect: chain block particles along the chains.
fn chain_break_effect(lv: &mut ServerLevel<'_>, pos: [i32; 3], k: [i32; 3], reversed: bool) {
    let (Some(&key), Some(chain)) = (
        BLOCK_PARTICLE.get(),
        lv.host.block_state_id("minecraft:iron_chain"),
    ) else {
        return;
    };
    let options = crate::platform::ParticleOptions::simple(key);
    let stats = chain::connection_stats(pos, k, reversed);
    for at in chain::points_along_chains(pos, &stats, chain::destroy_particles(k)) {
        let _ = lv
            .level
            .send_particles(&mut *lv.host, &options, Some(chain), at, [0.0; 3], 0.0, 1);
    }
}

/// A packager's, port's or conveyor's state, for tests.
fn describe(lv: &ServerLevel<'_>, dim: usize, pos: [i32; 3]) -> String {
    let id = |s: &ItemStack| body::item_id(&*lv.host, s);
    with(dim, |pk| {
        if let Some(p) = pk.packagers.get(&pos) {
            let held = p.held.as_ref().or(p.sliding.as_ref());
            let queued: u32 = p.queue.iter().map(|q| q.1.max(1)).sum();
            return format!(
                "{} address=\"{}\" powered={} animation={} inward={} held={} queued={queued}",
                if p.repackager {
                    "repackager"
                } else {
                    "packager"
                },
                p.address,
                p.powered,
                p.animation_ticks,
                p.inward,
                held.map_or("-".to_owned(), |b| format!(
                    "{} to \"{}\"",
                    id(&b.stack),
                    b.address
                )),
            );
        }
        if let Some(p) = pk.ports.get(&pos) {
            let items: Vec<String> = p
                .items
                .iter()
                .flatten()
                .map(|b| format!("{} to \"{}\"", id(&b.stack), b.address))
                .collect();
            return format!(
                "{} filter=\"{}\" target={:?} station={:?} animating={} items=[{}]",
                if p.frog { "frogport" } else { "postbox" },
                p.filter,
                p.target.map(|t| (t.conveyor, t.chain_pos, t.connection)),
                p.station,
                p.is_animating(),
                items.join(", ")
            );
        }
        if let Some(c) = pk.chains.conveyors.get(&pos) {
            let travelling: usize = c.travelling.iter().map(|(_, l)| l.len()).sum();
            let routes: Vec<String> = c
                .routes()
                .iter()
                .map(|(f, d, k)| format!("{f}:{d}->{k:?}"))
                .collect();
            return format!(
                "chain_conveyor speed={} connections={:?} looping={} travelling={} ports={} routes=[{}]",
                c.speed,
                c.connections,
                c.looping.len(),
                travelling,
                c.loop_ports.len() + c.travel_ports.len(),
                routes.join(", ")
            );
        }
        "nothing of the package logistics there".to_owned()
    })
}

/// The conveyors' packages to `players`, each conveyor in one message.
fn send_chains(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    dim: usize,
    conveyors: &[[i32; 3]],
) {
    if players.is_empty() {
        return;
    }
    for &pos in conveyors {
        let drawn = with(dim, |pk| pk.chains.drawn(pos, |s| s.item().name(&*host)));
        let data = chain::encode(pos, &drawn);
        let key: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
        net::send_latest_to_players(host, players, chain::CHANNEL, &key, &data);
    }
}

/// `ChainConveyorRenderer.renderBox`: how far a package hangs up from its target, by the
/// style's hook.
fn lift(item: &str) -> f32 {
    package::style(item).map_or(0.0, |s| {
        17.0 / 16.0 - s.rigging / 16.0 + f32::from(s.height) / 32.0
    })
}

/// The key of a conveyor's chains in its block entity's data, for its clients: each
/// connection's offset.
pub const CHAINS: &str = "Chains";
/// The key of whether a conveyor carries packages in its block entity's data, for its clients.
const CARRYING: &str = "Carrying";

/// The conveyor's partial models (`AllPartialModels.CHAIN_CONVEYOR_*`).
const CONVEYOR_MODELS: [&str; 4] = [
    "create:block/chain_conveyor/wheel",
    "create:block/chain_conveyor/guard",
    "create:block/chain_conveyor/shaft",
    "minecraft:block/iron_chain",
];

/// The packages' riggings (`PackageStyle.getRiggingModel`), by size.
const RIGGING_MODELS: [&str; 4] = [
    "create:item/package/rigging_12x12",
    "create:item/package/rigging_10x12",
    "create:item/package/rigging_12x10",
    "create:item/package/rigging_10x8",
];

/// The rigging a package hangs from on a chain, by its style's size.
fn rigging(item: &str) -> Option<&'static str> {
    let s = package::style(item)?;
    Some(match (s.width, s.height) {
        (12, 12) => RIGGING_MODELS[0],
        (10, 12) => RIGGING_MODELS[1],
        (12, 10) => RIGGING_MODELS[2],
        (10, 8) => RIGGING_MODELS[3],
        _ => return None,
    })
}

/// What each conveyor's block entity was last told of its chains, by level and position.
type SentChains = HashMap<(usize, [i32; 3]), (Vec<i32>, bool)>;

thread_local! {
    static CONVEYOR_MODEL_REFS: RefCell<HashMap<&'static str, crate::platform::ModelRef>> =
        RefCell::new(HashMap::new());
    /// What each conveyor's block entity was last told of its chains.
    static CHAINS_SENT: RefCell<SentChains> =
        RefCell::new(HashMap::new());
}

fn conveyor_model(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    host: &dyn ClientHost,
    file: &'static str,
) {
    for fresh in [false, true] {
        let cached = (!fresh)
            .then(|| CONVEYOR_MODEL_REFS.with_borrow(|m| m.get(file).copied()))
            .flatten();
        let model = cached.or_else(|| {
            let id = crate::platform::Identifier::parse(file).ok()?;
            let m = host.render_assets().model(&id).ok()?;
            CONVEYOR_MODEL_REFS.with_borrow_mut(|c| c.insert(file, m));
            Some(m)
        });
        let Some(m) = model else { return };
        // Vanilla's chain model names no render type (its block's layer is cutout): drawn
        // cut out, as `RenderTypes.chain`.
        let mut options = crate::platform::TerrainModelOptions::default();
        if file.ends_with("iron_chain") || file.contains("chain_conveyor/chain_") {
            options.material = crate::platform::TerrainMaterial::Cutout;
        }
        match draw.terrain_model(m, options) {
            Ok(()) => return,
            Err(_) if !fresh => continue,
            Err(_) => return,
        }
    }
}

/// Clients redraw the conveyors whose packages or chains changed, which are given back.
fn flush_chains(lv: &mut ServerLevel<'_>) -> Vec<[i32; 3]> {
    let dim = lv.dim;
    let mut changed = with(dim, |pk| pk.chains.take_changed());
    changed.extend(GONE.with_borrow_mut(|g| {
        let mine: Vec<_> = g.iter().filter(|x| x.0 == dim).map(|x| x.1).collect();
        g.retain(|x| x.0 != dim);
        mine
    }));
    if !changed.is_empty() {
        for (players, seen) in nearby::by_watchers(lv, &changed) {
            send_chains(lv.host, &players, dim, &seen);
        }
        sync_chains(lv, &changed);
    }
    changed
}

/// The conveyor's chains in its block entity's data, and whether it carries packages, written
/// when they changed: a conveyor carrying packages is drawn anew every frame (`animated`), its
/// drawing kept again once they are gone.
fn sync_chains(lv: &mut ServerLevel<'_>, conveyors: &[[i32; 3]]) {
    let dim = lv.dim;
    for &pos in conveyors {
        let data = with(dim, |pk| {
            pk.chains.conveyors.get(&pos).map(|c| {
                let v: Vec<i32> = c.connections.iter().flatten().copied().collect();
                (v, !c.is_empty())
            })
        });
        let Some(data) = data else {
            CHAINS_SENT.with_borrow_mut(|s| s.remove(&(dim, pos)));
            continue;
        };
        if CHAINS_SENT.with_borrow(|s| s.get(&(dim, pos)) == Some(&data)) {
            continue;
        }
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let tag = Compound::from([
            (CHAINS.into(), Tag::IntArray(data.0.clone())),
            (CARRYING.into(), Tag::Byte(i8::from(data.1))),
        ]);
        if entity.merge_data(&mut *lv.host, tag).is_ok() {
            CHAINS_SENT.with_borrow_mut(|s| s.insert((dim, pos), data));
        }
    }
}

/// `ChainConveyorRenderer`/`ChainConveyorVisual`: the wheel, a guard toward each chain, the
/// shaft turning at the conveyor's speed, and each chain running from the wheel to the next
/// (`renderChain`: crossed quads of the chain's sprite, scrolling along at the speed).
fn draw_conveyor(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    host: &dyn ClientHost,
    standing: Option<[i32; 3]>,
    nbt: &Compound,
) {
    let speed = super::kinetics::speeds_of(nbt)[0];
    // `renderChains`: the chains' scroll, a full texture per `360 / |speed|` ticks.
    let time = if speed == 0.0 {
        0.0
    } else {
        ((draw.game_time() as f64 + f64::from(draw.partial())) / (360.0 / f64::from(speed.abs())))
            .rem_euclid(1.0)
    };
    let animation = time - 0.5;
    conveyor_model(draw, host, CONVEYOR_MODELS[0]);
    draw.spin([0.0, 1.0, 0.0], [0.5; 3], speed * 0.3, 0.0);
    conveyor_model(draw, host, CONVEYOR_MODELS[2]);
    draw.still();
    let chains = match nbt.get(&CHAINS.into()) {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => return,
    };
    // `calculateConnectionStats` reads `getSpeed() < 0`, and the client computes them anew from
    // each update of the block entity's data (`read`), so a stopped conveyor's chains are
    // forward ones whichever way it last ran.
    let reversed = speed < 0.0;
    if let Some(pos) = standing {
        frog_target::seen(
            pos,
            reversed,
            chains
                .as_chunks::<3>()
                .0
                .iter()
                .map(|k| [k[0], k[1], k[2]])
                .collect(),
        );
    }
    for k in chains.as_chunks::<3>().0 {
        let stats = chain::connection_stats([0, 0, 0], *k, reversed);
        let d = [0, 1, 2].map(|i| stats.end[i] - stats.start[i]);
        let yaw = d[0].atan2(d[2]).to_degrees() as f32;
        let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
        let pitch = d[1].atan2(flat).to_degrees() as f32;
        draw.push();
        draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.5; 3]);
        conveyor_model(draw, host, CONVEYOR_MODELS[1]);
        draw.pop();
        // The chain: from its start (the block's corner frame), turned along it.
        let start = [0, 1, 2].map(|i| stats.start[i] as f32);
        draw.push();
        draw.translate(start);
        draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], 90.0 - pitch, [0.0; 3]);
        draw.rotate_about([0.0, 1.0, 0.0], 45.0, [0.0; 3]);
        draw_chain(draw, host, stats.length, animation);
        draw.pop();
    }
}

/// `renderChain`: the chain's sprite in two crossed planes `length` long up the pose's y,
/// each block of it vanilla's chain model (`renderPart`'s quads, the same columns of the
/// sprite), its texture scrolled by `animation` (`minV`), to the pixel: the models
/// `chain_conveyor/chain_<k>` generated by `create-data registry` shift the chain `k` pixels.
fn draw_chain(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    host: &dyn ClientHost,
    length: f32,
    animation: f64,
) {
    // The top of every whole block of chain starts at `minV` plus the part of a block past
    // the last whole one (`maxV = length + minV` at the bottom).
    let phase = (animation + f64::from(length).fract()).rem_euclid(1.0);
    let k = ((phase * 16.0) as usize) % 16;

    let model = if k == 0 {
        None
    } else {
        CHAIN_MODELS.get(k - 1).copied()
    };
    let mut y = 0.0f32;
    while y < length {
        let piece = (length - y).min(1.0);
        draw.push();
        draw.translate([-0.5, y, -0.5]);
        if piece < 1.0 {
            draw.scale([1.0, piece, 1.0]);
        }
        conveyor_model(draw, host, model.unwrap_or(CONVEYOR_MODELS[3]));
        draw.pop();
        y += 1.0;
    }
}

/// The chain scrolled 1 to 15 pixels (generated by `create-data registry`).
const CHAIN_MODELS: [&str; 15] = [
    "create:block/chain_conveyor/chain_1",
    "create:block/chain_conveyor/chain_2",
    "create:block/chain_conveyor/chain_3",
    "create:block/chain_conveyor/chain_4",
    "create:block/chain_conveyor/chain_5",
    "create:block/chain_conveyor/chain_6",
    "create:block/chain_conveyor/chain_7",
    "create:block/chain_conveyor/chain_8",
    "create:block/chain_conveyor/chain_9",
    "create:block/chain_conveyor/chain_10",
    "create:block/chain_conveyor/chain_11",
    "create:block/chain_conveyor/chain_12",
    "create:block/chain_conveyor/chain_13",
    "create:block/chain_conveyor/chain_14",
    "create:block/chain_conveyor/chain_15",
];

/// The frogport's item: used in the air on a chain point, it chooses it
/// (`ChainConveyorInteractionHandler.onUse`).
struct FrogportItem;

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for FrogportItem {
    fn use_item(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Client(h) if event.hand == Hand::Main => {
                frog_target::use_on_chain(h).then_some(InteractionResult::Success)
            }
            _ => None,
        }
    }
}

fn conveyor_drawn(state: crate::platform::BlockState) -> bool {
    states::acts_as(state, Block::ChainConveyor) && !states::keeps_renderer(state)
}

/// Draws the chain conveyor's packages from the server's last message, every frame: round the
/// wheel turning about the conveyor at its speed, along a chain gliding at the chain's.
struct ConveyorDraw;

/// How package `id` hangs in tick `tick`, at `place` by the tick. A new one drops those not seen for
/// a while.
fn hangs(id: u32, tick: i64, place: impl Fn(i64) -> ([f64; 3], f32)) -> dangle::Dangle {
    DANGLING.with_borrow_mut(|all| {
        if !all.contains_key(&id) {
            all.retain(|_, h| tick - h.tick <= dangle::EXPIRES);
        }
        let h = all.entry(id).or_insert_with(|| {
            let (at, yaw) = place(tick);
            dangle::Dangle::new(at, yaw, tick)
        });
        h.run(tick, place);
        *h
    })
}

/// The packed light at `at` (as `BlockEntityDrawContext::set_light` takes it).
fn light_in(
    host: &dyn ClientHost,
    level: Option<&crate::platform::LevelRef>,
    at: [f64; 3],
) -> Option<u32> {
    use crate::platform::LightLayer;
    let cell = at.map(|v| v.floor() as i32);
    let read = |layer| level?.brightness(host, layer, cell);
    let sky = read(LightLayer::Sky)?.clamp(0, 15) as u32;
    let block = read(LightLayer::Block)?.clamp(0, 15) as u32;
    Some((sky * 16) | ((block * 16) << 8))
}

#[crate::platform::sunrise_part]
impl BlockPart for ConveyorDraw {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for ConveyorDraw {
    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        if !conveyor_drawn(event.state) {
            return;
        }
        let pos = event.pos;
        let draw = &mut *event.draw;
        let now = draw.animation_time();
        FRAME.set(now);
        draw_conveyor(draw, host, Some(pos), event.entity.nbt());
        let level = host.level(host.dimension());
        let reversed = super::kinetics::speeds_of(event.entity.nbt())[0] < 0.0;
        SHOWN.with_borrow_mut(|shown| {
            let Some(s) = shown.get_mut(&pos) else {
                return;
            };
            let since = *s.since.get_or_insert(now);
            // The server's speeds are per second; the clock counts ticks.
            for (d, stack) in &mut s.drawn {
                if stack.is_none() {
                    *stack = body::new_stack(host, &d.item, 1);
                }
                let Some(stack) = stack.as_ref() else {
                    continue;
                };
                // Where it is on the chain in tick `tick`, and its turn.
                let place = |tick: i64| {
                    let seconds = ((tick as f64 - since) / 20.0) as f32;
                    if d.looping {
                        let on = d.degrees * seconds;
                        let (s, c) = (d.angle + on).to_radians().sin_cos();
                        let by = [0.5 + 0.875 * s, 6.0 / 16.0, 0.5 + 0.875 * c];
                        let at = [0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(by[i]));
                        (at, d.yaw + on)
                    } else {
                        let at = [0, 1, 2]
                            .map(|i| f64::from(d.at[i]) + f64::from(d.velocity[i] * seconds));
                        ([at[0], at[1] + 9.0 / 16.0, at[2]], d.yaw)
                    }
                };
                let tick = now.floor() as i64;
                let hangs = hangs(d.id, tick, place).hanging((now - now.floor()) as f32);
                if let Some(light) = light_in(host, level.as_ref(), hangs.pos) {
                    draw.set_light(light);
                }
                draw.push();
                draw.translate([0, 1, 2].map(|i| (hangs.target[i] - f64::from(pos[i])) as f32));
                draw.translate([0.0, 10.0 / 16.0, 0.0]);
                draw.rotate_about([0.0, 1.0, 0.0], hangs.yaw, [0.0; 3]);
                draw.rotate_about([0.0, 0.0, 1.0], hangs.lean[0], [0.0; 3]);
                draw.rotate_about([1.0, 0.0, 0.0], hangs.lean[1], [0.0; 3]);
                // The item model is drawn about its centre, which hangs under the hook.
                draw.translate([0.0, lift(&d.item) + 0.5 - 10.0 / 16.0, 0.0]);
                // Its rigging (`PACKAGE_RIGGING`), posed as the box's model is, turned round on a
                // conveyor running backwards.
                if let Some(rig) = rigging(&d.item) {
                    draw.push();
                    if reversed {
                        draw.rotate_about([0.0, 1.0, 0.0], 180.0, [0.0; 3]);
                    }
                    draw.translate([-0.5; 3]);
                    conveyor_model(draw, host, rig);
                    draw.pop();
                }
                draw.item(stack, ItemDisplayContext::None, None, d.id as i32);
                draw.pop();
            }
        });
    }

    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if !states::acts_as(event.state, Block::ChainConveyor) {
            return;
        }
        let pos = event.pos;
        SHOWN.with_borrow(|shown| {
            let Some(s) = shown.get(&pos) else {
                return;
            };
            let b = &mut *event.bounds;
            for (d, _) in &s.drawn {
                // A package on a chain glides on until the next message: reach its whole way.
                let reach = if d.looping { 2.0 } else { 34.0 };
                for i in 0..3 {
                    let at = d.at[i] - pos[i] as f32;
                    let (lo, hi) = if d.looping {
                        (-reach, 1.0 + reach)
                    } else if d.velocity[i] >= 0.0 {
                        (at - 1.0, at + 1.0 + d.velocity[i].abs().min(1.0) * reach)
                    } else {
                        (at - 1.0 - d.velocity[i].abs().min(1.0) * reach, at + 1.0)
                    };
                    b[i] = b[i].min(lo);
                    b[i + 3] = b[i + 3].max(hi);
                }
            }
        });
    }
}

/// The packagers, ports and conveyors `inside` (`write`), as an older version saved a column's
/// under `create_packages`: what [`SAVED`]'s block entities keep.
fn own_data(lv: &ServerLevel<'_>, inside: &dyn Fn(&[i32; 3]) -> bool) -> Option<Compound> {
    if !present() {
        return None;
    }
    let host: &dyn crate::platform::Host = &*lv.host;
    let parcel_tag = |p: &Parcel<ItemStack>| {
        Tag::compound([
            ("Item", body::to_nbt(host, &p.stack)),
            ("Address", Tag::String(p.address.as_str().into())),
        ])
    };
    let pos_tag = |p: [i32; 3]| Tag::IntArray(p.to_vec());
    let own = with(lv.dim, |pk| {
        let mut packagers: Vec<Tag> = Vec::new();
        let mut list: Vec<_> = pk.packagers.iter().filter(|(p, _)| inside(p)).collect();
        list.sort_by_key(|(p, _)| **p);
        for (p, k) in list {
            let mut c = vec![
                ("Pos", pos_tag(*p)),
                ("SignAddress", Tag::String(k.address.as_str().into())),
                (
                    "State",
                    Tag::IntArray(vec![
                        i32::from(k.powered),
                        k.animation_ticks as i32,
                        i32::from(k.inward),
                        k.button_cooldown as i32,
                    ]),
                ),
            ];
            if let Some(b) = pk.saved_held(*p) {
                c.push(("HeldBox", parcel_tag(b)));
            }
            if let Some(b) = &k.sliding {
                c.push(("SlidingBox", parcel_tag(b)));
            }
            if k.repackager {
                c.push(("Repackager", Tag::IntArray(vec![1])));
            }
            if !k.queue.is_empty() {
                // `QueuedExitingPackages`: each box with its count.
                let queue = k
                    .queue
                    .iter()
                    .filter_map(|(b, n)| {
                        let Tag::Compound(mut c) = parcel_tag(b) else {
                            return None;
                        };
                        c.insert("Count".into(), Tag::IntArray(vec![*n as i32]));
                        Some(Tag::Compound(c))
                    })
                    .collect();
                c.push(("QueuedExitingPackages", Tag::List(queue)));
            }
            packagers.push(Tag::compound(c));
        }
        let mut ports: Vec<Tag> = Vec::new();
        let mut list: Vec<_> = pk.ports.iter().filter(|(p, _)| inside(p)).collect();
        list.sort_by_key(|(p, _)| **p);
        for (p, port) in list {
            let items: Vec<Tag> = port
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    let b = s.as_ref()?;
                    let Tag::Compound(mut c) = parcel_tag(b) else {
                        return None;
                    };
                    c.insert("Slot".into(), Tag::IntArray(vec![i as i32]));
                    Some(Tag::Compound(c))
                })
                .collect();
            let mut c = vec![
                ("Pos", pos_tag(*p)),
                (
                    "Frog",
                    Tag::IntArray(vec![
                        i32::from(port.frog),
                        i32::from(port.accepts),
                        i32::from(port.goggles),
                    ]),
                ),
                ("AddressFilter", Tag::String(port.filter.as_str().into())),
                ("Inventory", Tag::List(items)),
            ];
            if let Some(s) = port.station {
                c.push(("Station", Tag::IntArray(s.to_vec())));
                c.push(("News", Tag::Int(port.news)));
            }
            if let Some(t) = port.target {
                let k = t.connection.unwrap_or([0; 3]);
                c.push((
                    "Target",
                    Tag::IntArray(vec![
                        t.conveyor[0],
                        t.conveyor[1],
                        t.conveyor[2],
                        i32::from(t.connection.is_some()),
                        k[0],
                        k[1],
                        k[2],
                        i32::from(t.flipped),
                    ]),
                ));
                c.push(("ChainPos", Tag::Double(f64::from(t.chain_pos).to_bits())));
            }
            if let Some(b) = &port.animated {
                c.push(("AnimatedPackage", parcel_tag(b)));
                c.push(("Deposit", Tag::IntArray(vec![i32::from(port.deposit)])));
            }
            ports.push(Tag::compound(c));
        }
        let mut conveyors: Vec<Tag> = Vec::new();
        let mut list: Vec<_> = pk
            .chains
            .conveyors
            .iter()
            .filter(|(p, _)| inside(p))
            .collect();
        list.sort_by_key(|(p, _)| **p);
        let package_tag = |b: &chain::Package<ItemStack>| {
            let mut c = match parcel_tag(&b.parcel) {
                Tag::Compound(c) => c,
                _ => Compound::new(),
            };
            c.insert(
                "Position".into(),
                Tag::Double(f64::from(b.position).to_bits()),
            );
            Tag::Compound(c)
        };
        for (p, c) in list {
            let travelling: Vec<Tag> = c
                .travelling
                .iter()
                .map(|(k, l)| {
                    Tag::compound([
                        ("Target", Tag::IntArray(k.to_vec())),
                        ("Packages", Tag::List(l.iter().map(package_tag).collect())),
                    ])
                })
                .collect();
            conveyors.push(Tag::compound([
                ("Pos", pos_tag(*p)),
                (
                    "Connections",
                    Tag::IntArray(c.connections.iter().flatten().copied().collect()),
                ),
                (
                    "LoopingPackages",
                    Tag::List(c.looping.iter().map(package_tag).collect()),
                ),
                ("TravellingPackages", Tag::List(travelling)),
            ]));
        }
        (packagers, ports, conveyors)
    });
    let (packagers, ports, conveyors) = own;
    if packagers.is_empty() && ports.is_empty() && conveyors.is_empty() {
        return None;
    }
    Some(Compound::from([
        ("packagers".into(), Tag::List(packagers)),
        ("ports".into(), Tag::List(ports)),
        ("conveyors".into(), Tag::List(conveyors)),
    ]))
}

/// What a print turned by `turn` keeps of what a chain conveyor saved
/// (`ChainConveyorBlockEntity.writeSafe`, `transform`).
pub(crate) fn printed_chains(saved: &Tag, turn: create_engine::printed::Turn) -> Tag {
    let all = match saved {
        Tag::List(l) => l.first(),
        _ => None,
    };
    let connections = match all {
        Some(Tag::Compound(c)) => ints(c.get(&CONNECTIONS.into())),
        _ => Vec::new(),
    };
    let kept = chain::printed(connections.as_chunks::<3>().0, &config::rules()).into_iter();
    let kept = kept.flat_map(|c| turn.offset(c)).collect();
    Tag::List(vec![Tag::compound([(CONNECTIONS, Tag::IntArray(kept))])])
}

const CONNECTIONS: &str = "Connections";

pub fn ints(t: Option<&Tag>) -> Vec<i32> {
    match t {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    }
}

pub fn text(t: Option<&Tag>) -> String {
    match t {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    }
}

fn float(t: Option<&Tag>) -> f32 {
    match t {
        Some(Tag::Double(bits)) => crate::glue::finite_f32(f64::from_bits(*bits) as f32),
        _ => 0.0,
    }
}

pub fn pos_of(c: &Compound) -> Option<[i32; 3]> {
    let v = ints(c.get(&"Pos".into()));
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

/// The compounds of the list under `key`.
pub fn list(data: &Compound, key: &str) -> Vec<Compound> {
    match data.get(&key.into()) {
        Some(Tag::List(l)) => l
            .iter()
            .filter_map(|t| match t {
                Tag::Compound(c) => Some(c.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parcel_from(host: &dyn crate::platform::Host, t: Option<&Tag>) -> Option<Parcel<ItemStack>> {
    let Some(Tag::Compound(c)) = t else {
        return None;
    };
    Some(Parcel {
        stack: body::from_nbt(host, c.get(&"Item".into())?)?,
        address: text(c.get(&"Address".into())),
    })
}

/// Packagers, ports and conveyors back (`read`): from an older version's column data, or one
/// block entity's (`entity_data::join`).
fn chunk_load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let dim = lv.dim;
    let host: &dyn crate::platform::Host = &*lv.host;
    let mut conveyors = Vec::new();
    let mut ports_loaded = Vec::new();
    with(dim, |pk| {
        for c in list(data, "packagers") {
            let Some(pos) = pos_of(&c) else { continue };
            let s = ints(c.get(&"State".into()));
            automation::loaded(dim, pos);
            let k = pk.packager(pos);
            k.address = text(c.get(&"SignAddress".into()));
            k.powered = s.first().is_some_and(|v| *v != 0);
            k.animation_ticks = s.get(1).copied().unwrap_or(0).clamp(0, 20) as u32;
            k.inward = s.get(2).is_none_or(|v| *v != 0);
            k.button_cooldown = s.get(3).copied().unwrap_or(0).clamp(0, 40) as u32;
            k.held = parcel_from(host, c.get(&"HeldBox".into()));
            k.sliding = parcel_from(host, c.get(&"SlidingBox".into()));
            k.repackager = !ints(c.get(&"Repackager".into())).is_empty();
            k.queue.clear();
            if let Some(Tag::List(l)) = c.get(&"QueuedExitingPackages".into()) {
                k.queue = l
                    .iter()
                    .filter_map(|t| {
                        let Tag::Compound(e) = t else { return None };
                        let n = ints(e.get(&"Count".into())).first().copied().unwrap_or(1);
                        Some((parcel_from(host, Some(t))?, n.max(0) as u32))
                    })
                    .collect();
            }
            if k.active() {
                pk.activate(pos);
            }
        }
        for c in list(data, "conveyors") {
            let Some(pos) = pos_of(&c) else { continue };
            let connections: Vec<[i32; 3]> = ints(c.get(&"Connections".into()))
                .as_chunks::<3>()
                .0
                .iter()
                .map(|k| [k[0], k[1], k[2]])
                .collect();
            let packages = |t: Option<&Tag>| -> Vec<(f32, Parcel<ItemStack>)> {
                match t {
                    Some(Tag::List(l)) => l
                        .iter()
                        .filter_map(|t| {
                            let Tag::Compound(c) = t else { return None };
                            Some((
                                float(c.get(&"Position".into())),
                                parcel_from(host, Some(t))?,
                            ))
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            };
            let looping = packages(c.get(&"LoopingPackages".into()));
            let travelling = match c.get(&"TravellingPackages".into()) {
                Some(Tag::List(l)) => l
                    .iter()
                    .filter_map(|t| {
                        let Tag::Compound(e) = t else { return None };
                        let k = ints(e.get(&"Target".into()));
                        (k.len() == 3)
                            .then(|| ([k[0], k[1], k[2]], packages(e.get(&"Packages".into()))))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            pk.chains.read(pos, connections, looping, travelling);
            conveyors.push(pos);
        }
        for c in list(data, "ports") {
            let Some(pos) = pos_of(&c) else { continue };
            let f = ints(c.get(&"Frog".into()));
            let frog = f.first().is_some_and(|v| *v != 0);
            let left = pk.ports.get(&pos).and_then(|p| p.station);
            let port = pk.read_port(pos, frog);
            port.accepts = f.get(1).is_none_or(|v| *v != 0);
            port.goggles = f.get(2).is_some_and(|v| *v != 0);
            port.filter = text(c.get(&"AddressFilter".into()));
            if let Some(Tag::List(items)) = c.get(&"Inventory".into()) {
                for t in items {
                    let Tag::Compound(e) = t else { continue };
                    let slot = ints(e.get(&"Slot".into())).first().copied().unwrap_or(-1);
                    if let (Some(s), Some(b)) = (
                        port.items.get_mut(slot.max(0) as usize),
                        parcel_from(host, Some(t)),
                    ) {
                        *s = Some(b);
                    }
                }
            }
            let s = ints(c.get(&"Station".into()));
            if s.len() == 3 {
                port.station = Some([s[0], s[1], s[2]]);
            }
            if let Some(Tag::Int(news)) = c.get(&"News".into()) {
                port.news = *news;
            }
            if left.is_some() && left != port.station {
                station_ports::detach(dim, pos);
            }
            let t = ints(c.get(&"Target".into()));
            if t.len() == 8 {
                port.target = Some(Target {
                    conveyor: [t[0], t[1], t[2]],
                    chain_pos: float(c.get(&"ChainPos".into())),
                    connection: (t[3] != 0).then_some([t[4], t[5], t[6]]),
                    flipped: t[7] != 0,
                });
            }
            let deposit = ints(c.get(&"Deposit".into()))
                .first()
                .is_some_and(|v| *v != 0);
            if let Some(b) = parcel_from(host, c.get(&"AnimatedPackage".into())) {
                pk.start(pos, b, deposit);
            }
            pk.register(pos);
            pk.wake(pos);
            ports_loaded.push(pos);
        }
    });
    for pos in ports_loaded {
        note_maxes(lv, pos);
        station_ports::attach(dim, pos);
    }
    for pos in conveyors {
        sync_far(dim, pos);
        with(dim, |pk| pk.conveyor_changed(pos));
        carried::unchecked(dim, pos);
    }
}

/// A column left a level: what was in it is forgotten (kept in its save).
fn chunk_unload(dim: usize, chunk: [i32; 2]) {
    if !present() {
        return;
    }
    let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    let conveyors = with(dim, |pk| {
        pk.packagers.retain(|p, _| !inside(p));
        pk.active.retain(|p| !inside(p));
        let ports: Vec<[i32; 3]> = pk.ports.keys().filter(|p| inside(p)).copied().collect();
        for p in ports {
            // `saveOfflineBuffer`: a postbox joined to a station leaves its packages there.
            if let Some(port) = pk.ports.get(&p) {
                let items: Vec<Option<ItemStack>> = port
                    .items
                    .iter()
                    .map(|s| s.as_ref().map(|b| b.stack.clone()))
                    .collect();
                station_ports::save_buffer(dim, p, &items);
            }
            pk.remove_port(p);
        }
        let conveyors: Vec<[i32; 3]> = pk
            .chains
            .conveyors
            .keys()
            .filter(|p| inside(p))
            .copied()
            .collect();
        for p in &conveyors {
            pk.chains.unload(*p);
        }
        conveyors
    });
    for p in conveyors {
        with_world(|w| w.dims[dim].kinetics.set_far(p, Vec::new()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{
        PORTABLE_FLUID_INTERFACE, PORTABLE_STORAGE_INTERFACE, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;

    /// Issue #1016: a destroyed conveyor shows chain particles along each of its chains
    /// (`ChainConveyorBlockEntity.remove`, `spawnDestroyParticles`), not only a cut one.
    #[test]
    fn a_destroyed_chain_conveyor_shows_particles_along_its_chains() {
        isolated_assembly(
            "glue::packages::tests::a_destroyed_chain_conveyor_shows_particles_along_its_chains",
            || {
                const CONVEYOR: &str = "create:chain_conveyor[waterlogged=false]";
                const A: [i32; 3] = [0, 64, 0];
                const B: [i32; 3] = [0, 64, 8];
                let extra = [
                    (CONVEYOR, 0),
                    ("minecraft:iron_chain[axis=y,waterlogged=false]", 0),
                ];
                let (mut s, world) = TestServer::with_create(&extra, &[]);
                with_test_world(world, || {
                    for pos in [A, B] {
                        s.place(pos, CONVEYOR);
                    }
                    {
                        let mut lv = s.level();
                        crate::glue::world::note_level(lv.level, 0);
                        for pos in [A, B] {
                            block_moved(
                                &mut lv,
                                0,
                                pos,
                                None,
                                Some(Block::ChainConveyor),
                                Spill::All,
                            );
                        }
                        assert_eq!(
                            chain_command(&mut lv, A, B, true),
                            format!("chain {A:?} - {B:?}")
                        );
                    }
                    s.particles.clear();
                    block_moved(
                        &mut s.level(),
                        0,
                        A,
                        Some(Block::ChainConveyor),
                        None,
                        Spill::All,
                    );
                    let k = [B[0] - A[0], B[1] - A[1], B[2] - A[2]];
                    let chain::Stats { start, end, .. } = chain::connection_stats(A, k, false);
                    assert_eq!(
                        s.particles.len(),
                        chain::destroy_particles(k),
                        "a particle for each point along the two chains"
                    );
                    // Between the two conveyors, along the chain's own direction.
                    let d = [0, 1, 2].map(|i| end[i] - start[i]);
                    let axis = (0..3)
                        .max_by(|&a, &b| d[a].abs().total_cmp(&d[b].abs()))
                        .unwrap();
                    assert!(
                        s.particles.iter().all(|(at, _)| {
                            let t = (at[axis] - start[axis]) / d[axis];
                            t > 0.0 && t < 1.0
                        }),
                        "along the chain: {:?}",
                        &s.particles[..s.particles.len().min(4)]
                    );
                });
            },
        );
    }

    #[test]
    fn a_chain_conveyor_is_known_on_a_client_without_a_server_world() {
        isolated_assembly(
            "glue::packages::tests::a_chain_conveyor_is_known_on_a_client_without_a_server_world",
            || {
                let conveyor = "create:chain_conveyor";
                let (mut s, _) = TestServer::with_create(&[(conveyor, 0)], &[]);
                s.place([5, 64, 5], conveyor);
                s.place([5, 64, 6], PORTABLE_STORAGE_INTERFACE);
                assert!(is_chain_conveyor(&s, s.blocks[&[5, 64, 5]]));
                assert!(!is_chain_conveyor(&s, s.blocks[&[5, 64, 6]]));
            },
        );
    }

    /// `PackagerBlockEntity.attemptToSend`: a package's slot holds the stack's own size.
    #[test]
    fn a_package_holds_stacks_of_their_own_size() {
        isolated_assembly(
            "glue::packages::tests::a_package_holds_stacks_of_their_own_size",
            || {
                let items = ["minecraft:stone", "minecraft:potion"];
                let (mut s, world) = TestServer::with_create(&[], &items);
                with_test_world(world, || {
                    for id in items {
                        let mut stack = s.stack(id, 16);
                        let size = [("minecraft:max_stack_size".into(), Tag::Int(16))];
                        stack.set_components(Compound::from(size)).unwrap();
                        let view = vec![Some(stack); 10];
                        let slots = slots_of(&s.level(), &view, Same);
                        let packed = package::pack(&slots).unwrap();
                        let counts: Vec<u32> =
                            packed.contents.iter().map(|c| c.unwrap().1).collect();
                        assert_eq!(counts, [16; 9], "{id}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_packager_refuses_a_portable_interface_behind_it() {
        isolated_assembly(
            "glue::packages::tests::a_packager_refuses_a_portable_interface_behind_it",
            || {
                let packager = "create:packager[facing=east,linked=false,powered=false]";
                let (mut s, world) = TestServer::with_create(&[(packager, 0)], &[]);
                s.place([6, 64, 5], packager);
                with_test_world(world, || {
                    for interface in [PORTABLE_STORAGE_INTERFACE, PORTABLE_FLUID_INTERFACE] {
                        s.place([5, 64, 5], interface);
                        s.set_entity_kind([5, 64, 5], crate::glue::kinetics::kind().unwrap());
                        let mut lv = s.level();
                        crate::glue::world::note_level(lv.level, 0);
                        assert_eq!(behind(&lv, [6, 64, 5]).map(|b| b.0), Some([5, 64, 5]));
                        if interface == PORTABLE_STORAGE_INTERFACE {
                            assert!(inv::at(&mut lv, 0, [5, 64, 5], Direction::East).is_some());
                        }
                        assert!(behind_inv(&mut lv, 0, [6, 64, 5]).is_none());
                    }
                });
            },
        );
    }

    #[test]
    fn conveyor_draw_guards_accept_an_addon_chain_conveyor() {
        isolated_assembly(
            "glue::packages::tests::conveyor_draw_guards_accept_an_addon_chain_conveyor",
            || {
                let extra = [
                    ("create:chain_conveyor[waterlogged=false]", 0),
                    ("addon:chain_conveyor[waterlogged=false,finish=bare]", 0),
                    ("addon:own_chain_conveyor[waterlogged=false,finish=bare]", 0),
                    ("addon:other[waterlogged=false]", 0),
                ];
                let (server, _) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    let _ = registrar.block_key("addon:other");
                    states::add_alias(registrar, "addon:chain_conveyor", Block::ChainConveyor)
                        .unwrap();
                    states::add_alias_with_options(
                        registrar,
                        "addon:own_chain_conveyor",
                        Block::ChainConveyor,
                        None,
                        states::AliasConfig {
                            keep_own_renderer: true,
                            replacement: None,
                        },
                    )
                    .unwrap();
                });
                assert!(conveyor_drawn(server.state(extra[0].0)));
                assert!(conveyor_drawn(server.state(extra[1].0)));
                assert!(!conveyor_drawn(server.state(extra[2].0)));
                assert!(!conveyor_drawn(server.state(extra[3].0)));
                assert!(!conveyor_drawn(server.state(PORTABLE_STORAGE_INTERFACE)));
            },
        );
    }

    #[test]
    fn packages_not_seen_for_a_while_are_forgotten_as_another_comes() {
        let at = |_| ([0.0; 3], 0.0);
        let kept = || {
            let mut all = DANGLING.with_borrow(|d| d.keys().copied().collect::<Vec<_>>());
            all.sort_unstable();
            all
        };
        DANGLING.take();
        hangs(1, 0, at);
        hangs(2, dangle::EXPIRES, at);
        assert_eq!(kept(), [1, 2]);
        hangs(3, dangle::EXPIRES + 1, at);
        assert_eq!(kept(), [2, 3]);
        DANGLING.take();
    }
}
