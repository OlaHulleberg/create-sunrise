//! Create's stock logistics: stock links joining packagers into logistics networks, stock
//! tickers, redstone requesters and factory gauges. A sibling of `packages` (packagers pack
//! and send what is ordered); the rules are `create_engine::stock`'s. State is typed, per
//! level, on the server thread and saved with their block entities; a network is one over every
//! level, as its links are in Create (`LINKS`, by network only). The networks
//! themselves (their links loaded or not, promises and owners: Create's
//! `LogisticsNetworkSavedData`) in the world's folder (`world_data`), written when they changed. Nothing here ticks: a network's stock is
//! summed when something asks for it (a ticker's dump, an order, a requester's pulse, a gauge's
//! look) and kept for Create's cache times (one tick for orders, 20 for gauges); gauges are
//! looked at on their interval only.
//!
//! Screens: the stock keeper's request screen (`keeper`: a mob seated beside a ticker, or a
//! blaze burner beside it, is clicked), the ticker's category editor (`categories`: the ticker
//! itself is clicked while it has a keeper) and the redstone requester's (`requester`). Factory
//! gauges (`gauge`: four panels a block, their value boxes, joining and the production requests;
//! `gauge_screen`, `gauge_client`). A locked network (`LogisticsNetwork.locked`, set from the
//! keeper's screen by its owner) is used by its owner only: keepers, tickers, requesters and
//! linking items say so to anyone else.
//!
//! The saved networks are read as the world opens: a link whose column loaded before then is not counted as unloaded.

mod address_box;
pub(crate) mod categories;
mod gauge;
pub(crate) mod gauge_client;
mod gauge_screen;
pub(crate) mod keeper;
mod levels;
mod linked;
mod package_filter;
mod payments;
mod requester;
#[cfg(test)]
mod saved_link_tests;
pub(crate) mod shop;

use super::packages::{self as packages, block_of, body, command_player, coords, feedback};
use super::packages::{debug_verb, ints, list, pos_of, text};
use super::processing::acting_for;
use super::server::{ServerLevel, UPDATE_CLIENTS, update_all};
use super::states;
use super::subsystem::Subsystem;
use super::world::{level_id, level_index, with_world};
use super::{kinetics, persist};
use crate::glue::names::Named as _;
use crate::glue::subsystem::CommandCall;
use crate::glue::world_data::WorldData;
use crate::platform::{
    AnalogOutputEvent, BlockPart, Command, CommandArgumentValue, Compound, Flow,
    HasAnalogOutputEvent, HostBlockStates, InteractionResult, ItemPart, ItemStack, LevelHost,
    OnBlockPlacedByEvent, PlayerRef, Registrar, RegistrationContext, ServerHost, SetPlacedByEvent,
    Tag, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::kinetics::Dir;
use create_engine::pos::{saturating_add as add, saturating_sub as sub};
use create_engine::steam::Face;
use create_engine::stock::{
    self as st, InventoryId, LevelNetworks, Network, Order, OrderData, Ownership, Panel, PanelPos,
    RequestType, Requester, Ride, Riding, SavedNetwork, Shared, Site, Source, Summary, Trigger,
};
use levels::Errand;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// `FactoryPanelSupportBehaviour.notifyPanels` of the redstone link at `link` (its signal
/// changed, or it is gone).
pub(crate) fn link_panels_changed(lv: &ServerLevel<'_>, link: [i32; 3]) {
    if present() {
        gauge::link_panels_changed(lv, link);
    }
}

/// `FactoryPanelSupportBehaviour.shouldBePoweredTristate` of the redstone link at `link`.
pub(crate) fn link_panels_power(lv: &ServerLevel<'_>, link: [i32; 3]) -> Option<bool> {
    if !present() {
        return Some(false);
    }
    gauge::link_panels_power(lv, link)
}

/// A stack as an order or a summary keys it: count 1, compared as Create compares stacks.
#[derive(Clone)]
pub struct Key(pub ItemStack);

impl PartialEq for Key {
    fn eq(&self, o: &Self) -> bool {
        self.0.is_stackable_with(&o.0)
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.0.item())
    }
}

impl Key {
    pub fn of(s: &ItemStack) -> Key {
        Key(body::with_count(s, 1).unwrap_or_else(|| s.clone()))
    }
}

fn order_key(o: &Order<ItemStack>) -> Order<Key> {
    let grid = |p: &[Option<ItemStack>]| p.iter().map(|s| s.as_ref().map(Key::of)).collect();
    Order {
        stacks: o.stacks.iter().map(|(s, n)| (Key::of(s), *n)).collect(),
        crafts: o.crafts.iter().map(|(p, n)| (grid(p), *n)).collect(),
    }
}

fn order_stack(o: &Order<Key>) -> Order<ItemStack> {
    let stack = |k: &Key| k.0.clone();
    let grid = |p: &[Option<Key>]| p.iter().map(|k| k.as_ref().map(stack)).collect();
    Order {
        stacks: o.stacks.iter().map(|(k, n)| (stack(k), *n)).collect(),
        crafts: o.crafts.iter().map(|(p, n)| (grid(p), *n)).collect(),
    }
}

pub fn order_data_key(d: &OrderData<ItemStack>) -> OrderData<Key> {
    OrderData {
        order_id: d.order_id,
        link_index: d.link_index,
        final_link: d.final_link,
        fragment_index: d.fragment_index,
        is_final: d.is_final,
        context: d.context.as_ref().map(order_key),
    }
}

pub fn order_data_stack(d: &OrderData<Key>) -> OrderData<ItemStack> {
    OrderData {
        order_id: d.order_id,
        link_index: d.link_index,
        final_link: d.final_link,
        fragment_index: d.fragment_index,
        is_final: d.is_final,
        context: d.context.as_ref().map(order_stack),
    }
}

/// A stock link: its network (`freqId`, set by `/create_debug network`) and the signal into it
/// (`redstonePower`; at 15 it leaves the network).
#[derive(Clone, Copy, Debug, Default)]
struct Link {
    network: Option<Network>,
    power: i32,
}

#[derive(Clone, Debug, Default)]
struct Ticker {
    network: Option<Network>,
    /// `previouslyUsedAddress`.
    previous: String,
    /// `categories`: the filters the request screen groups the stock by, named by their stack's
    /// custom name (`StockKeeperCategoryScreen`); None an empty category.
    categories: Vec<Option<ItemStack>>,
    /// `hiddenCategoriesByPlayer`: the categories each player folded (`-1` the unsorted one).
    hidden: HashMap<u128, Vec<i32>>,
    /// `receivedPayments`: what shoppers paid at its keeper (27 slots of up to 64).
    payments: Vec<Option<ItemStack>>,
}

#[derive(Clone, Debug, Default)]
struct Req {
    network: Option<Network>,
    r: Requester<Key>,
}

/// A level's stock logistics.
#[derive(Default)]
struct Net {
    /// Its level's index.
    dim: usize,
    links: HashMap<[i32; 3], Link>,
    tickers: HashMap<[i32; 3], Ticker>,
    requesters: HashMap<[i32; 3], Req>,
    /// Factory gauges' active panels (network 0: none set).
    gauges: HashMap<PanelPos, Panel<Key>>,
    /// What panels were saved with of items the game does not know now.
    unknown: HashMap<PanelPos, gauge::Unknown>,
    /// Panels with an item, and the tick each is looked at next; the earliest of them.
    due: HashMap<PanelPos, u64>,
    /// Gauges whose panels changed, sent to their clients in the level's tick.
    redraw: Vec<[i32; 3]>,
    /// How often each panel's bulb lit up (`sendEffect`), for its clients.
    flashes: HashMap<PanelPos, u32>,
    next: u64,
    /// Each packager's last stock (`availableItems`), for `submitNewArrivals`.
    last: HashMap<[i32; 3], Summary<Key>>,
    /// Links in columns not loaded, by network (`getUnloadedLinkCount`).
    unloaded: HashMap<Network, Vec<[i32; 3]>>,
    /// Links a moving structure took from here: unloaded too, as `LinkBehaviour.unload` without
    /// `destroy` leaves them in `LogisticsNetwork.totalLinks`.
    riding: Riding,
    /// Columns or the saved networks came in: `unloaded` may name links that are loaded.
    rejoin: bool,
    /// Links and requesters whose neighbours changed.
    neighbours: Vec<[i32; 3]>,
    /// Each factory gauge's `SmartBlockEntity` lazy tick (the default rate, 10), for
    /// `FactoryPanelBlockEntity.lazyTick`.
    gauge_lazy: HashMap<[i32; 3], create_engine::block_entity::SmartBlockEntity>,
    /// Each panel's `FactoryPanelBehaviour` lazy tick (rate 40), for `checkForRedstoneInput`.
    panel_lazy: HashMap<PanelPos, create_engine::block_entity::SmartBlockEntity>,
    /// Panels whose redstone input to look at again: a link joined to them went.
    redstone_checks: Vec<PanelPos>,
    /// Tickers whose network their clients are told again (`TICKER_NETWORK`).
    ticker_syncs: Vec<[i32; 3]>,
    /// What blocks that went drop, in the level's tick.
    left: Vec<([i32; 3], Left)>,
    /// Links placed or removed: the packagers beside them look again in the level's tick.
    relink: Vec<[i32; 3]>,
    /// Data of blocks a moving structure is about to take (`Subsystem::carry_begin`).
    leaving: super::entity_data::Entities,
    unsaved: Vec<(i32, i32)>,
}

/// What a block of ours drops beside itself as it goes (`SmartBlockEntity.destroy`).
enum Left {
    /// A ticker's payments and categories.
    Ticker(Ticker),
    /// A gauge's other panels.
    Gauges(usize),
}

impl Left {
    /// What of `own`'s tickers and gauges drops.
    fn of(host: &dyn crate::platform::Host, own: &Compound) -> Vec<Left> {
        let mut left: Vec<Left> = list(own, "tickers")
            .iter()
            .map(|c| Left::Ticker(ticker_of(host, c)))
            .collect();
        let panels: std::collections::HashSet<u8> =
            list(own, "gauges").iter().map(gauge::slot_of).collect();
        if panels.len() > 1 {
            left.push(Left::Gauges(panels.len() - 1));
        }
        left
    }

    fn stacks(self, host: &dyn crate::platform::Host) -> Vec<ItemStack> {
        match self {
            // `StockTickerBlockEntity.destroy`.
            Left::Ticker(t) => {
                let mut stacks: Vec<ItemStack> = t.payments.into_iter().flatten().collect();
                let filters = t.categories.into_iter().flatten();
                stacks.extend(filters.filter(|f| categories::is_filter(host, f)));
                stacks
            }
            Left::Gauges(extra) => body::new_stack(host, "create:factory_gauge", extra as u32)
                .into_iter()
                .collect(),
        }
    }
}

/// A cloth at `pos` with `item` on it, as a structure takes it.
#[cfg(test)]
pub(super) fn carried_cloth(pos: [i32; 3], item: Tag) -> Compound {
    shop::carried(pos, item)
}

/// Whether a link or a requester at `pos` is known.
#[cfg(test)]
pub(super) fn keeps(dim: usize, pos: [i32; 3]) -> bool {
    with(dim, |n| {
        n.links.contains_key(&pos) || n.requesters.contains_key(&pos)
    })
}

/// How many stacks what went in level `dim` still has to drop, taken.
#[cfg(test)]
pub(super) fn dropping(dim: usize) -> usize {
    with(dim, |n| {
        let left = std::mem::take(&mut n.left).into_iter();
        left.map(|(_, left)| match left {
            Left::Ticker(t) => t.payments.iter().chain(&t.categories).flatten().count(),
            Left::Gauges(extra) => extra,
        })
        .sum()
    })
}

/// A display or redstone link gone: the panels joined to it let go of it.
fn link_replaced(dim: usize, pos: [i32; 3], old: Option<Block>, new: Option<Block>) {
    let link = matches!(old, Some(Block::DisplayLink | Block::RedstoneLink));
    if link && new != old && present() {
        with(dim, |n| gauge::link_gone(n, pos));
    }
}

impl Net {
    /// The network's links here that are not loaded.
    fn unloaded_links(&self, net: Network) -> usize {
        self.unloaded.get(&net).map_or(0, Vec::len) + self.riding.count(net)
    }

    /// The network of the link at `pos` whose data was not read yet: the only one naming the place.
    /// A link two networks name is on neither (`stock::rejoin`).
    fn only_claim(&self, pos: [i32; 3]) -> Option<Network> {
        let mut named = self.unloaded.iter().filter(|(_, l)| l.contains(&pos));
        let (net, _) = named.next()?;
        named.next().is_none().then_some(*net)
    }

    /// Whether a link here is on `net`, unloaded and riding ones with it.
    fn links_to(&self, net: Network) -> bool {
        self.unloaded_links(net) > 0 || self.links.values().any(|l| l.network == Some(net))
    }

    /// The link at `pos` is on `net`, whose unloaded and lost links from there it stands for
    /// (`totalLinks` has a place once). Whether it was an unloaded one.
    fn link_back(&mut self, net: Network, pos: [i32; 3]) -> bool {
        self.riding.stands(net, pos);
        let Some(links) = self.unloaded.get_mut(&net) else {
            return false;
        };
        let Some(i) = links.iter().position(|p| *p == pos) else {
            return false;
        };
        links.swap_remove(i);
        true
    }

    /// The `block` at `pos` is gone, with what was kept for it; `drops`: what it held is dropped.
    fn removed(&mut self, pos: [i32; 3], block: Block, drops: bool) {
        match block {
            // `linkRemoved`.
            Block::StockLink => {
                let read = self.links.remove(&pos).and_then(|l| l.network);
                if let Some(net) = read.or_else(|| self.only_claim(pos)) {
                    note_unlinked(net);
                }
            }
            Block::StockTicker => {
                if let Some(t) = self.tickers.remove(&pos).filter(|_| drops) {
                    self.left.push((pos, Left::Ticker(t)));
                }
            }
            Block::RedstoneRequester => {
                self.requesters.remove(&pos);
            }
            // `FactoryPanelBlockEntity.destroy` (its other panels' gauges dropped) and each
            // panel's `disconnectAll`.
            Block::FactoryGauge => {
                self.gauge_lazy.remove(&pos);
                let extra = gauge::extra_drops(self, pos);
                if drops && extra > 0 {
                    self.left.push((pos, Left::Gauges(extra)));
                }
                for slot in create_engine::factory::SLOTS {
                    gauge::remove_panel(self, (pos, slot));
                }
            }
            _ => {}
        }
        self.settle(pos, block);
    }

    /// The `block` at `pos` was placed. One the mod placed itself may have its data already
    /// (`Subsystem::carry_in`), as the notice of it comes later.
    fn placed(&mut self, pos: [i32; 3], block: Block) {
        match block {
            Block::StockLink => {
                self.links.entry(pos).or_default();
                self.neighbours.push(pos);
            }
            Block::StockTicker => {
                self.tickers.entry(pos).or_default();
            }
            // A requester reads its signal at its first neighbour change (its block entity starts
            // unpowered).
            Block::RedstoneRequester => {
                self.requesters.entry(pos).or_default();
            }
            // Its panels are added by the item that placed it (`setPlacedBy`).
            Block::FactoryGauge => {
                self.gauge_lazy.entry(pos).or_default();
            }
            _ => {}
        }
        self.settle(pos, block);
    }

    fn settle(&mut self, pos: [i32; 3], block: Block) {
        if block == Block::StockLink {
            // Networks that still name a link lost here (`stock::rejoin`) let it go.
            self.unloaded.retain(|_, links| {
                let before = links.len();
                links.retain(|p| *p != pos);
                if links.len() != before {
                    mark_dirty();
                }
                !links.is_empty()
            });
            self.relink.push(pos);
        }
        self.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }
}

/// A stock ticker's network in its block entity's data, for its clients
/// (`StockTickerBlockEntity.behaviour.freqId`, which Create's client reads to match a shopping
/// list to the ticker its keeper serves: `TableClothOverlayRenderer.tick`).
pub(super) const TICKER_NETWORK: &str = "TickerFreq";

/// The network a stock link or redstone requester is listed on, for its clients (`linked`).
const LINK_NETWORK: &str = "LinkFreq";

/// Tells the clients of the ticker at `pos` its network.
fn sync_ticker_network(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let net = with(lv.dim, |n| n.tickers.get(&pos).map(|t| t.network));
    let Some(net) = net else { return };
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let value = net.map_or_else(super::kinetics::absent, |id| {
        Tag::IntArray(st::network_ints(id).to_vec())
    });
    let _ = entity.merge_data(
        &mut *lv.host,
        Compound::from([(TICKER_NETWORK.into(), value)]),
    );
}

/// The saved networks (`data/create/logistics_networks.dat` in Create).
static NETWORKS: WorldData = WorldData::new("create:logistics_networks", "logistics_networks.nbt");

thread_local! {
    static STOCK: RefCell<Option<Vec<Net>>> = const { RefCell::new(None) };
    /// `LogisticsNetwork.panelPromises`, `owner` and `locked`.
    static SHARED: RefCell<Shared<Key>> = RefCell::default();
    /// `LogisticsManager.ACCURATE_SUMMARIES`.
    static ACCURATE: Summaries = RefCell::default();
    /// `LogisticsManager.SUMMARIES`.
    static RECENT: Summaries = RefCell::default();
    /// `LogisticsNetworkSavedData.setDirty`: a network's links, promises or owner changed since
    /// they were last written.
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    /// Networks a link of was destroyed since [`end_unlinked`] last looked.
    static UNLINKED: RefCell<Vec<Network>> = const { RefCell::new(Vec::new()) };
    /// Whether the saved networks were read for this world.
    static LOADED: Cell<bool> = const { Cell::new(false) };
    /// `LogisticsManager.r` and friends: order ids and picks.
    static RNG: Cell<u64> = const { Cell::new(0x2545_f491_4f6c_dd1d) };
}

/// Networks' stocks, each with the tick it was summed.
type Summaries = RefCell<HashMap<Network, (u64, Summary<Key>)>>;

fn with<R>(dim: usize, f: impl FnOnce(&mut Net) -> R) -> R {
    STOCK.with_borrow_mut(|s| {
        let levels = s.get_or_insert_with(Vec::new);
        if levels.len() <= dim {
            levels.resize_with(dim + 1, Net::default);
            for (i, n) in levels.iter_mut().enumerate() {
                n.dim = i;
            }
        }
        f(&mut levels[dim])
    })
}

fn present() -> bool {
    STOCK.with_borrow(Option::is_some)
}

/// `GlobalLogisticsManager.markDirty`.
fn mark_dirty() {
    DIRTY.set(true);
}

/// A link of `net` was destroyed ([`end_unlinked`]).
fn note_unlinked(net: Network) {
    mark_dirty();
    UNLINKED.with_borrow_mut(|u| u.push(net));
}

/// The network of a link's saved data.
fn network_in(link: &Compound) -> Option<Network> {
    st::network_from_ints(&ints(link.get(&"Freq".into())))
}

/// Links that stand on a network their level was not told of yet, with their level: their data waits
/// for its next tick (`/clone` into another level), or they were placed in this one.
fn coming_links() -> Vec<(usize, [i32; 3], Network)> {
    let mut coming = Vec::new();
    super::entity_data::each_unread(Block::StockLink, |dim, pos, fields| {
        let link = list(fields, SAVED[0].1);
        coming.extend(link.first().and_then(network_in).map(|net| (dim, pos, net)));
    });
    JOINS.with_borrow(|j| {
        let joining = j
            .iter()
            .filter_map(|(dim, net, pos, _)| Some((*dim, *pos, (*net)?)));
        coming.extend(joining.filter(|(dim, pos, _)| with(*dim, |n| n.links.contains_key(pos))));
    });
    coming
}

/// Whether any level has a link on `net`.
fn has_link(net: Network) -> bool {
    STOCK.with_borrow(|s| s.iter().flatten().any(|n| n.links_to(net)))
}

/// Whether links in level `dim` answer one asking in level `from`: the game stops ticking a level
/// nobody is in and keeps its columns, which Create's links unload with.
fn answers(dim: usize, from: usize) -> bool {
    dim == from || super::world::ticking(dim)
}

/// `getUnloadedLinkCount`, asked in level `from`.
fn unloaded_links(from: usize, net: Network) -> usize {
    STOCK.with_borrow(|s| {
        let levels = s.iter().flatten();
        let count = levels.map(|n| {
            let asleep = n.links.values().filter(|l| l.network == Some(net));
            let asleep = if answers(n.dim, from) {
                0
            } else {
                asleep.count()
            };
            n.unloaded_links(net) + asleep
        });
        count.sum()
    })
}

/// `linkRemoved`: a network goes with its last link, and its owner, lock and promises with it.
/// Links lost without being destroyed end none: worlds of 0.2.0 may have them back. One a link is
/// still to join waits for that.
fn end_unlinked() {
    if !LOADED.get() || UNLINKED.with_borrow(Vec::is_empty) {
        return;
    }
    let coming = coming_links();
    for net in UNLINKED.take() {
        if has_link(net) {
            continue;
        }
        if coming.iter().any(|(_, _, joins)| *joins == net) {
            UNLINKED.with_borrow_mut(|u| u.push(net));
            continue;
        }
        SHARED.with_borrow_mut(|s| {
            s.owners.remove(&net);
            s.promises.remove(&net);
        });
        mark_dirty();
    }
}

/// `Random.nextInt()` stand-in, mixed with the level's game time.
pub fn next_int(time: i64) -> i32 {
    RNG.with(|r| {
        let mut x = r.get() ^ (time as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 30;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^= x >> 31;
        r.set(x);
        x as i32
    })
}

pub fn ours(b: Block) -> bool {
    matches!(
        b,
        Block::StockLink | Block::StockTicker | Block::RedstoneRequester | Block::FactoryGauge
    )
}

fn block_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Block> {
    block_of(lv.block(pos))
}

fn now(lv: &ServerLevel<'_>) -> u64 {
    lv.game_time().max(0) as u64
}

/// `FaceAttachedHorizontalDirectionalBlock.getConnectedDirection` of a link or gauge: away from
/// what it hangs on.
fn connected(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Block, Dir)> {
    let state = lv.block(pos);
    with_world(|w| {
        let (b, i) = w.table.get(state)?;
        let d = match i.face {
            Some(Face::Floor) => Dir::Up,
            Some(Face::Ceiling) => Dir::Down,
            _ => i.facing?,
        };
        Some((b, d))
    })
    .flatten()
}

/// `PackagerBlockEntity.getLinkPos`: a stock link hanging on the packager.
pub fn link_of(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<[i32; 3]> {
    Dir::ALL.into_iter().find_map(|d| {
        let at = add(pos, d.offset());
        (connected(lv, at) == Some((Block::StockLink, d))).then_some(at)
    })
}

/// `PackagerLinkBlockEntity.getPackager`: the packager the link hangs on (not a re-packager),
/// none at full power.
fn link_packager(lv: &ServerLevel<'_>, dim: usize, pos: [i32; 3]) -> Option<[i32; 3]> {
    if with(dim, |n| n.links.get(&pos).is_some_and(|l| l.power == 15)) {
        return None;
    }
    let (Block::StockLink, d) = connected(lv, pos)? else {
        return None;
    };
    let at = sub(pos, d.offset());
    (block_at(lv, at) == Some(Block::Packager)).then_some(at)
}

/// `FactoryPanelBlockEntity.getRestockedPackager`.
fn restocked(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<[i32; 3]> {
    let (Block::FactoryGauge, d) = connected(lv, pos)? else {
        return None;
    };
    let at = sub(pos, d.offset());
    (block_at(lv, at) == Some(Block::Packager)).then_some(at)
}

/// `recheckIfLinksPresent`: a packager's `linked` follows a link on it.
pub fn recheck_linked(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if block_at(lv, pos) != Some(Block::Packager) {
        return;
    }
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let linked = state
        .property(&lv.host.block_states(), "linked")
        .ok()
        .flatten()
        == Some("true");
    let should = link_of(lv, pos).is_some();
    if linked != should {
        lv.set_property(
            pos,
            "linked",
            if should { "true" } else { "false" },
            update_all(),
        );
    }
}

/// Drops what blocks of ours that went held.
fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let left = with(lv.dim, |n| std::mem::take(&mut n.left));
    let any = !left.is_empty();
    for (pos, left) in left {
        let at = match left {
            Left::Ticker(_) => pos.map(f64::from),
            Left::Gauges(_) => pos.map(|v| f64::from(v) + 0.5),
        };
        for stack in left.stacks(&*lv.host) {
            let _ = lv
                .level
                .spawn_item(&mut *lv.host, at[0], at[1], at[2], stack, 10);
        }
    }
    any
}

/// Tells the packagers beside links placed or removed.
fn blocks_moved(lv: &mut ServerLevel<'_>) {
    for pos in with(lv.dim, |n| std::mem::take(&mut n.relink)) {
        for d in Dir::ALL {
            recheck_linked(lv, add(pos, d.offset()));
        }
    }
}

/// `getStateForPlacement`: a link on a ceiling turns round (`PackagerLinkBlock`), a gauge on a
/// floor too (`FactoryPanelBlock`); a requester reads its signal.
fn place_block(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let state = lv.block(pos);
    let Some((b, info)) = with_world(|w| w.table.get(state).map(|(b, i)| (b, *i))).flatten() else {
        return;
    };
    let turn = match b {
        Block::StockLink => info.face == Some(Face::Ceiling),
        Block::FactoryGauge => info.face == Some(Face::Floor),
        Block::RedstoneRequester => {
            let signal = lv.has_neighbor_signal(pos);
            if signal != info.powered {
                lv.set_property(
                    pos,
                    "powered",
                    if signal { "true" } else { "false" },
                    update_all(),
                );
            }
            return;
        }
        _ => return,
    };
    if turn && let Some(f) = info.facing {
        lv.set_property(
            pos,
            "facing",
            kinetics::dir_name(f.opposite()),
            update_all(),
        );
    }
}

/// `PackagerLinkBlock.getPower`: the strongest signal from every side but the one it hangs on.
fn link_power(lv: &ServerLevel<'_>, pos: [i32; 3]) -> i32 {
    let Some((_, c)) = connected(lv, pos) else {
        return 0;
    };
    let mut power = 0;
    for d in Dir::ALL {
        if d.opposite() == c {
            continue;
        }
        let at = add(pos, d.offset());
        power = power.max(lv.signal(at, packages::direction(d)));
    }
    power
}

pub struct Stock;

impl Subsystem for Stock {
    /// The factory gauges' lit bulbs.
    fn submit_custom_geometry(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        gauge_client::submit_custom_geometry(host, event);
    }

    /// A table cloth's corners, tag and goods (`TableClothRenderer`) and a factory gauge's panels.
    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if shop::is_cloth(block) {
            crate::glue::decor::cloth::ClothDraw.submit(host, event);
            return shop::ClothEntity.submit(host, event);
        } else if block == Block::FactoryGauge {
            gauge_client::GaugeDraw.submit(host, event);
        }
        false
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        for b in [
            Block::StockLink,
            Block::FactoryGauge,
            Block::RedstoneRequester,
            Block::StockTicker,
        ] {
            states::block_part(r, b, StockBlock);
        }
        states::block_part(r, Block::FactoryGauge, gauge::Collision);
        states::block_part(r, Block::RedstoneRequester, RequesterPlacement);
        for item in [
            "create:stock_link",
            "create:stock_ticker",
            "create:factory_gauge",
            "create:redstone_requester",
        ] {
            let key = r.item_key(item);
            r.item_part(key, StockItem);
        }
        let key = r.item_key("create:package_filter");
        r.item_part(key, package_filter::PackageFilterPart);
        shop::register(r);
        if let Err(e) =
            r.register_menu_screen(keeper::MENU, std::sync::Arc::new(keeper::open_screen))
        {
            crate::create_log!("[create] the stock keeper screen was refused: {e}");
        }
        NETWORKS.register(r);
        super::kinetics::on_kind(r, |r, kind| {
            r.block_entity_capability_before_game(&crate::platform::ITEMS, kind, payments::offer);
            if let Err(e) = r.block_entity_part(kind, gauge_client::GaugeDraw) {
                crate::create_log!("[create] the factory gauge's drawing part was refused: {e:?}");
            }
            if let Err(e) = r.block_entity_part(kind, linked::Listed) {
                crate::create_log!("[create] the linked blocks' client part was refused: {e:?}");
            }
        });
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[gauge::PANELS, TICKER_NETWORK, LINK_NETWORK]
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(gauge_client::MODELS.iter().map(|m| (*m).to_owned()));
        models.extend(gauge_client::SEGMENTS.iter().map(|m| (*m).to_owned()));
        models.extend(gauge_client::DOTS.iter().map(|m| (*m).to_owned()));
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        gauge_client::prepare_render_buffers(host, event);
        linked::prepare(event);
    }

    /// A shop's trade overlay (`TableClothOverlayRenderer`).
    fn render_gui_post(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        shop::render_overlay(host, event.draw);
    }

    /// `FactoryPanelBlock.onSneakWrenched`: one panel off.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: Dir,
        point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        block == Block::FactoryGauge && sneaking && gauge::sneak_wrenched(lv, player, pos, point)
    }

    /// `FactoryPanelBlock.onDestroyedByPlayer`: one panel of several broken.
    fn break_block(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::BreakBlockEvent<'_>,
    ) -> Flow {
        if event.cancelled
            || super::items::wrench::asking()
            || states::id(event.state).and_then(block_of) != Some(Block::FactoryGauge)
        {
            return Flow::Continue;
        }
        if gauge::break_sub_panel(host, event.pos) {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: crate::platform::PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        match channel {
            gauge_screen::CHANNEL => gauge_screen::client_message(host, player, data),
            keeper::CHANNEL => keeper::client_message(host, player, data),
            categories::CHANNEL => categories::client_message(host, player, data),
            package_filter::CHANNEL => package_filter::client_message(host, player, data),
            requester::CHANNEL => requester::client_message(host, player, data),
            _ => return false,
        }
        true
    }

    fn server_message(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == keeper::NEARBY_CHANNEL {
            keeper::nearby_from_server(data);
            return true;
        }
        keeper::server_message(host, channel, data)
            || categories::server_message(host, channel, data)
            || package_filter::server_message(host, channel, data)
            || requester::server_message(host, channel, data)
            || gauge_screen::server_message(host, channel, data)
    }

    fn interaction_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        gauge_client::interaction_key(host, event)
    }

    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        shop::tick(host);
        keeper::tick(host);
        categories::tick(host);
        package_filter::tick(host);
        requester::tick(host);
        gauge_screen::tick(host);
        gauge_client::tick(host);
        linked::client_tick(host);
    }

    fn client_reset(&self) {
        keeper::reset();
        keeper::forget_nearby();
        categories::reset();
        package_filter::reset();
        requester::reset();
        gauge_screen::reset();
        gauge_client::reset();
        linked::reset();
    }

    fn screen_render_post(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenRenderPostEvent<'_>,
    ) {
        categories::screen_render_post(host, event);
        package_filter::screen_render_post(host, event);
        requester::screen_render_post(host, event);
        gauge_screen::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if keeper::screen_mouse_pressed(host, event) == Flow::Cancel
            || categories::screen_mouse_pressed(host, event) == Flow::Cancel
            || package_filter::screen_mouse_pressed(host, event) == Flow::Cancel
            || gauge_screen::screen_mouse_pressed(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        requester::screen_mouse_pressed(host, event)
    }

    fn screen_mouse_released(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        keeper::screen_mouse_released(host, event)
    }

    fn text_boxes(&self, each: &mut dyn FnMut(&mut super::text_box::TextBox)) {
        keeper::text_boxes(each);
        categories::text_boxes(each);
        package_filter::text_boxes(each);
        requester::text_boxes(each);
        gauge_screen::text_boxes(each);
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if keeper::screen_mouse_scrolled(host, event) == Flow::Cancel
            || categories::screen_mouse_scrolled(host, event) == Flow::Cancel
            || package_filter::screen_mouse_scrolled(host, event) == Flow::Cancel
            || gauge_screen::screen_mouse_scrolled(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        requester::screen_mouse_scrolled(host, event)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if keeper::screen_key_pressed(host, event) == Flow::Cancel
            || categories::screen_key_pressed(host, event) == Flow::Cancel
            || package_filter::screen_key_pressed(host, event) == Flow::Cancel
            || gauge_screen::screen_key_pressed(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        requester::screen_key_pressed(host, event)
    }

    fn screen_char_typed(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if keeper::screen_char_typed(host, event) == Flow::Cancel
            || categories::screen_char_typed(host, event) == Flow::Cancel
            || package_filter::screen_char_typed(host, event) == Flow::Cancel
            || gauge_screen::screen_char_typed(host, event) == Flow::Cancel
        {
            return Flow::Cancel;
        }
        requester::screen_char_typed(host, event)
    }

    fn screen_closing(
        &self,
        host: &dyn crate::platform::ClientHost,
        screen: &crate::platform::ScreenView<'_>,
    ) {
        keeper::screen_closing(host, screen);
        categories::screen_closing(host, screen);
        package_filter::screen_closing(host, screen);
        requester::screen_closing(host, screen);
        gauge_screen::screen_closing(host, screen);
    }

    /// `StockTickerInteractionHandler.interactWithLogisticsManager`: a mob seated beside a
    /// ticker is its keeper; clicking it opens the ticker's request screen.
    fn entity_interact(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return None;
        };
        if event.hand != crate::platform::Hand::Main || event.kind == "minecraft:player" {
            return None;
        }
        let player = host.players().acting_player()?;
        if player.entity().spectator(&*host) == Some(true) {
            return None;
        }
        let dimension = player
            .level(&*host)?
            .dimension()
            .id(&*host)
            .map(str::to_owned)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        let entity = lv.host.entity(event.entity as u32)?;
        let ticker = keeper::ticker_beside(&lv, entity)?;
        keeper::interact(&mut lv, player, ticker);
        Some(InteractionResult::Success)
    }

    /// `FactoryPanelConnectionHandler.onRightClick` and the clicks on the panels themselves.
    fn right_click_block(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> Flow {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                // `FactoryPanelConnectionHandler.onRightClick`: a click off the panels.
                let click = event.click;
                let sneaking = host
                    .player(click.player)
                    .is_some_and(|p| super::items::sneaking(&*host, p));
                if click.hand == crate::platform::Hand::Main
                    && gauge_client::hit(&*host, click.pos, click.hit.point).is_none()
                    && gauge_client::right_click_off_panel(host, click.pos, sneaking)
                {
                    *event.cancellation_result = InteractionResult::Success;
                    return Flow::Cancel;
                }
                return Flow::Continue;
            }
        };
        gauge::right_click(host, event)
    }

    fn world_closed(&self) {
        linked::forget();
        STOCK.with_borrow_mut(|s| *s = None);
        shop::reset();
        keeper::world_closed();
        levels::world_closed();
        SHARED.take();
        ACCURATE.take();
        RECENT.take();
        UNLINKED.take();
        DIRTY.set(false);
        LOADED.set(false);
    }

    /// What lay on a cloth, a ticker's payments and categories and a gauge's other panels drop.
    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) -> bool {
        let Some(was) = block_of(old) else {
            return true;
        };
        if shop::is_cloth(was) {
            shop::block_moved(lv, pos, None);
        }
        link_replaced(lv.dim, pos, Some(was), None);
        if ours(was) {
            super::entity_data::gone(lv.dim, pos, was);
            with(lv.dim, |n| n.removed(pos, was, true));
            drop_gone(lv);
        }
        true
    }

    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: crate::platform::BlockUpdateFlags,
    ) {
        if block_of(old).is_some_and(shop::is_cloth) || block_of(new).is_some_and(shop::is_cloth) {
            shop::changed(dim, pos);
        }
        if block_of(old).is_some_and(shop::is_cloth) && super::keeps_contents(old, new, flags) {
            shop::clear_content(dim, pos);
        }
        if !crate::glue::contraptions::takes(flags) {
            link_replaced(dim, pos, block_of(old), block_of(new));
        }
        let (o, n) = (
            block_of(old).filter(|b| ours(*b)),
            block_of(new).filter(|b| ours(*b)),
        );
        use crate::platform::BlockUpdateFlags as Flags;
        if o == n {
            // `/setblock` over a link: networks that name its place and it is not on let it go.
            if o == Some(Block::StockLink) && flags.contains(Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS)
            {
                with(dim, |net| net.settle(pos, Block::StockLink));
            }
            return;
        }
        if let Some(o) = o {
            super::entity_data::gone(dim, pos, o);
        }
        // `Clearable.tryClear`: `/setblock` empties a ticker before it goes. A gauge it doesn't,
        // and `/clone`'s `move` drops nothing.
        let drops = if o.is_some_and(create_engine::drops::outlives_clearing) {
            !flags.contains(Flags::SUPPRESS_DROPS)
        } else {
            !flags.contains(Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS)
        };
        with(dim, |net| {
            if let Some(o) = o {
                net.removed(pos, o, drops);
            }
            if let Some(n) = n {
                net.placed(pos, n);
            }
        });
    }

    /// A neighbour of a link, requester or gauge changed: looked at in the level's tick.
    fn neighbor_changed(&self, dim: usize, pos: [i32; 3], state: u32) {
        if !block_of(state).is_some_and(|b| ours(b) && b != Block::FactoryGauge) {
            return;
        }
        with(dim, |n| {
            if !n.neighbours.contains(&pos) {
                n.neighbours.push(pos);
            }
        });
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        (present() && drop_gone(lv)) | shop::drop_gone(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        shop::level_tick(lv);
        keeper::advertise_clipboards(lv);
        keeper::check_viewers(lv);
        open(lv);
        level_tick(lv);
    }

    /// Also while the server is frozen, as players still pay and set things then.
    fn write_entities(&self, lv: &mut ServerLevel<'_>) {
        if present() {
            let unsaved = with(lv.dim, |n| std::mem::take(&mut n.unsaved));
            for (cx, cz) in unsaved {
                persist::mark_unsaved(lv.dim, [cx, cz]);
            }
        }
    }

    /// The networks are read with everyone in another level too.
    fn idle_tick(&self, lv: &mut ServerLevel<'_>) {
        open(lv);
    }

    fn world_save_start(&self, overworld: &mut ServerLevel<'_>) {
        open(overworld);
        end_unlinked();
        if LOADED.get() && DIRTY.get() {
            level_save(overworld);
        }
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        shop::load(lv, data);
        if let Some(Tag::Compound(own)) = data.get(&KEY.into()) {
            chunk_load(lv, own);
        }
        if present() {
            with(lv.dim, |n| n.rejoin = true);
        }
    }

    /// `PackagerLinkBlockEntity.write`, `StockTickerBlockEntity.write`,
    /// `RedstoneRequesterBlockEntity.write`, `FactoryPanelBlockEntity.write` and
    /// `TableClothBlockEntity.write` of column `chunk`.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        let mut data = Compound::new();
        shop::save(lv, chunk, &mut data);
        super::entity_data::split(&data, "Pos", &CLOTHS, out);
        for (pos, fields) in entities(lv, &|p| [p[0] >> 4, p[2] >> 4] == chunk) {
            out.entry(pos).or_default().extend(fields);
        }
    }

    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        let cloths = super::entity_data::join(tag, pos, "Pos", cloths_of(block));
        if !cloths.is_empty() {
            shop::load(lv, &cloths);
        }
        let own = super::entity_data::join(tag, pos, "Pos", saved_of(block));
        if block == Block::FactoryGauge && present() {
            let listed: Vec<u8> = list(&own, "gauges").iter().map(gauge::slot_of).collect();
            with(lv.dim, |n| gauge::keep_only(n, pos, &listed));
        }
        if !own.is_empty() {
            chunk_load(lv, &own);
        }
    }

    fn forget_held(&self, dim: usize, pos: [i32; 3], block: create_engine::Block) {
        if shop::is_cloth(block) {
            shop::forget(dim, pos);
        }
        if present() && ours(block) {
            with(dim, |n| n.removed(pos, block, false));
        }
    }

    /// What lay on a cloth, a ticker's payments and categories, and a gauge's other panels.
    fn drop_unread(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
        _cleared: bool,
    ) {
        shop::drop_unread(
            lv,
            &super::entity_data::join(tag, pos, "Pos", cloths_of(block)),
        );
        let own = super::entity_data::join(tag, pos, "Pos", saved_of(block));
        let left = Left::of(&*lv.host, &own);
        if !left.is_empty() {
            with(lv.dim, |n| {
                n.left.extend(left.into_iter().map(|l| (pos, l)))
            });
        }
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        if shop::is_cloth(block) {
            return &["ClothState"];
        }
        match block {
            Block::StockLink => &["StockLink"],
            Block::StockTicker => &["StockTicker"],
            Block::RedstoneRequester => &["Requester"],
            Block::FactoryGauge => &["GaugePanels"],
            _ => &[],
        }
    }

    /// The age of a gauge's promises.
    fn steady(&self, block: create_engine::Block, fields: &mut Compound) {
        if block != Block::FactoryGauge {
            return;
        }
        let Some(Tag::List(panels)) = fields.get_mut(&SAVED[3].1.into()) else {
            return;
        };
        for panel in panels {
            if let Tag::Compound(c) = panel
                && let Some(Tag::List(promises)) = c.get_mut(&"Promises".into())
            {
                for promise in promises {
                    if let Tag::Compound(c) = promise
                        && let Some(Tag::IntArray(v)) = c.get_mut(&"Count".into())
                    {
                        v.truncate(1);
                    }
                }
            }
        }
    }

    /// Every block's data as it stands, before the first one taken lets go of the others.
    fn carry_begin(
        &self,
        lv: &mut ServerLevel<'_>,
        positions: &std::collections::HashSet<[i32; 3]>,
    ) {
        if present() {
            let leaving = entities(lv, &|p| positions.contains(p));
            with(lv.dim, |n| n.leaving = leaving);
        }
    }

    /// `removeBlocksFromWorld`: the block entity goes without `destroy`, so it drops nothing and
    /// a link stays in its network, unloaded (`linkInvalidated`).
    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
        if shop::is_cloth(block) {
            shop::carry_out(lv, pos, out);
        }
        if !ours(block) || !present() {
            return;
        }
        let data = with(lv.dim, |n| n.leaving.remove(&pos))
            .or_else(|| entities(lv, &|p| *p == pos).remove(&pos));
        out.extend(data.into_iter().flatten());
        with(lv.dim, |n| {
            let network = n.links.get(&pos).and_then(|l| l.network);
            n.removed(pos, block, false);
            if let Some(net) = network {
                let id = super::contraptions::kept::new_id();
                let ride = Ride {
                    from: pos,
                    id: Some(id),
                };
                n.riding.add(net, ride);
                let from = Tag::compound([
                    ("Pos", Tag::IntArray(pos.to_vec())),
                    ("Dim", Tag::String(lv.dimension.into())),
                    (RIDE, Tag::Long(id)),
                ]);
                out.insert(FROM.into(), from);
            }
        });
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        if shop::is_cloth(block) {
            shop::carry_saved(own, out);
        }
        let keep =
            |(_, key): &(&str, &str)| Some(((*key).into(), own.get(&(*key).into())?.clone()));
        out.extend(saved_of(block).iter().filter_map(keep));
    }

    /// `addBlocksToWorld`: the block entity placed at `pos` loads what it was taken with. What
    /// stood there before was destroyed for it, though its notice is still to come.
    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        data: &Compound,
        turn: create_engine::contraption::Transform,
    ) {
        if shop::is_cloth(block) {
            shop::carry_in(lv, pos, data, turn);
        }
        if !ours(block) {
            return;
        }
        with(lv.dim, |n| n.removed(pos, block, true));
        chunk_load(lv, &super::entity_data::join(data, pos, "Pos", &SAVED));
        with(lv.dim, |n| n.placed(pos, block));
        ride_ends(data, Riding::landed);
    }

    /// `addBlocksToWorld` destroys no block entity it has no room for: the network of a link stays.
    fn carry_lost(&self, data: &Compound) {
        ride_ends(data, Riding::lost);
    }

    /// What lay on a cloth that could not go back, a ticker's payments and categories, and a
    /// gauge's other panels.
    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        let host = &*lv.host;
        let own = super::entity_data::join(data, [0; 3], "Pos", &SAVED);
        let left = Left::of(host, &own).into_iter();
        let left = left.flat_map(|l| l.stacks(host));
        shop::carry_drops(host, data)
            .into_iter()
            .chain(left)
            .collect()
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        shop::unload(dim, chunk);
        chunk_unload(dim, chunk);
    }

    /// Our debug commands, for tests: a block's network (`network`), a ticker's stock and an
    /// order (`stock`, `order`; its screen does both), a requester's order (`requester`), and the
    /// gauge's settings and connections (`gauge`, `gauge_connect`, `gauge_craft`: what its
    /// screens do).
    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        for usage in [
            "create_debug network <pos:block_pos> <id:text>",
            "create_debug stock <pos:block_pos>",
            "create_debug order <pos:block_pos> <order:text>",
            "create_debug requester <pos:block_pos> <order:text>",
            "create_debug gauge <pos:block_pos> <settings:text>",
            "create_debug gauge_connect <from:block_pos> <to:text>",
            "create_debug gauge_craft <pos:block_pos> <recipe:text>",
        ] {
            commands.push(Command::op(usage, 2));
        }
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let verbs = [
            "network",
            "stock",
            "order",
            "requester",
            "gauge",
            "gauge_connect",
            "gauge_craft",
        ];
        let Some(verb) = debug_verb(event, &verbs) else {
            return Flow::Continue;
        };
        let here = event.command.position;
        let player = command_player(event.source).map(|p| p.uuid());
        let Some(dimension) = event.command.dimension.id(&*host).map(str::to_owned) else {
            return Flow::Cancel;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return Flow::Cancel;
        };
        let dim = lv.dim;
        let arg = |name: &str| match event.command.argument(name) {
            Some(CommandArgumentValue::BlockPos(p)) => Some(*p),
            _ => None,
        };
        let rest = ["id", "order", "settings", "to", "recipe"]
            .into_iter()
            .find_map(|name| match event.command.argument(name) {
                Some(CommandArgumentValue::String(s)) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let args: Vec<&str> = rest.split_whitespace().collect();
        let line = match arg("pos").or_else(|| arg("from")) {
            None => format!("usage: create_debug {verb} <x y z> ..."),
            Some(pos) => {
                let result = match verb {
                    "network" => set_network(&mut lv, dim, pos, &args, player),
                    "stock" => Ok(describe(&mut lv, dim, pos)),
                    "order" => order(&mut lv, dim, pos, &args),
                    "requester" => set_requester(&lv, dim, pos, &args),
                    "gauge" => gauge::set_gauge(&lv, dim, pos, &args),
                    "gauge_connect" => gauge::connect_link_command(&mut lv, pos, &args, here)
                        .unwrap_or_else(|| gauge::connect_command(dim, pos, &args, here)),
                    _ => gauge::set_craft(&lv, dim, pos, &args),
                };
                result.unwrap_or_else(|e| e)
            }
        };
        feedback(lv.host, line);
        Flow::Cancel
    }
}

/// The level's tick: blocks placed and removed, changed neighbours, then the gauges due.
/// Nothing in a level without any of ours.
fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if present() {
        end_unlinked();
        drop_gone(lv);
        blocks_moved(lv);
    }
    levels::tick(lv);
    let checks = with(dim, |n| std::mem::take(&mut n.redstone_checks));
    for pp in checks {
        gauge::check_redstone_input(lv, pp);
    }
    let syncs = with(dim, |n| std::mem::take(&mut n.ticker_syncs));
    for pos in syncs {
        sync_ticker_network(lv, pos);
    }
    // Blocks placed from a linking item join their network now they are known.
    let joins: Vec<(Option<Network>, [i32; 3], u128)> = JOINS.with_borrow_mut(|j| {
        let (mine, rest): (Vec<_>, Vec<_>) =
            std::mem::take(j).into_iter().partition(|x| x.0 == dim);
        *j = rest;
        mine.into_iter()
            .map(|(_, net, pos, p)| (net, pos, p))
            .collect()
    });
    for (net, pos, player) in joins {
        let net = net.unwrap_or_else(|| new_network(lv));
        let text = st::network_text(net);
        let _ = set_network(lv, dim, pos, &[text.as_str()], Some(player));
    }
    let programmed: Vec<_> = PROGRAMMED.with_borrow_mut(|p| {
        let (mine, rest): (Vec<_>, Vec<_>) =
            std::mem::take(p).into_iter().partition(|x| x.0 == dim);
        *p = rest;
        mine
    });
    for (_, pos, r) in programmed {
        with(dim, |n| {
            if let Some(q) = n.requesters.get_mut(&pos) {
                q.r.order = r.order;
                q.r.address = r.address;
                n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
        });
    }
    if !present() {
        return;
    }
    rejoin_links(lv);
    let mut touched = Vec::new();
    for pos in with(dim, |n| std::mem::take(&mut n.neighbours)) {
        match block_at(lv, pos) {
            // `PackagerLinkBlock.neighborChanged`: `powered` follows the signal;
            // `redstonePowerChanged`.
            Some(Block::StockLink) => {
                let power = link_power(lv, pos);
                let state = lv.block(pos);
                let was = with_world(|w| w.table.get(state).map(|(_, i)| i.powered)).flatten();
                if was.is_some_and(|w| w != (power > 0)) {
                    lv.set_property(
                        pos,
                        "powered",
                        if power > 0 { "true" } else { "false" },
                        UPDATE_CLIENTS,
                    );
                }
                with(dim, |n| {
                    if let Some(l) = n.links.get_mut(&pos)
                        && l.power != power
                    {
                        l.power = power;
                        n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
                    }
                });
            }
            // `RedstoneRequesterBlock.neighborChanged`, `onRedstonePowerChanged`.
            Some(Block::RedstoneRequester) => {
                let signal = lv.has_neighbor_signal(pos);
                let state = lv.block(pos);
                let was = with_world(|w| w.table.get(state).map(|(_, i)| i.powered)).flatten();
                if was.is_some_and(|w| w != signal) {
                    lv.set_property(
                        pos,
                        "powered",
                        if signal { "true" } else { "false" },
                        update_all(),
                    );
                }
                let rising = with(dim, |n| {
                    let r = n.requesters.get_mut(&pos)?;
                    let lit = r.r.last_succeeded;
                    let rising = r.r.power(signal);
                    n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
                    Some((rising, lit))
                });
                if let Some((rising, lit)) = rising {
                    if rising {
                        trigger_requester(lv, dim, pos);
                    }
                    if with(dim, |n| n.requesters.get(&pos).map(|r| r.r.last_succeeded))
                        != Some(lit)
                    {
                        touched.push(pos);
                    }
                }
            }
            _ => {}
        }
    }
    // `SmartBlockEntity.tick`: each loaded gauge's lazy tick (`FactoryPanelBlockEntity.lazyTick`),
    // then its panels' (`FactoryPanelBehaviour.lazyTick`).
    let blocks: Vec<[i32; 3]> = with(dim, |n| {
        let mut v: Vec<[i32; 3]> = n
            .gauges
            .keys()
            .map(|p| p.0)
            .chain(n.gauge_lazy.keys().copied())
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    });
    for pos in blocks {
        if !lv.is_loaded(pos) {
            continue;
        }
        if block_at(lv, pos) != Some(Block::FactoryGauge) {
            with(dim, |n| n.gauge_lazy.remove(&pos));
            continue;
        }
        if !with(dim, |n| n.gauge_lazy.entry(pos).or_default().tick()) {
            continue;
        }
        // A restocker while a packager is behind it.
        if with(dim, |n| gauge::panels_at(n, pos).is_empty()) {
            lv.destroy_block(pos, false);
            continue;
        }
        let restocker = restocked(lv, pos).is_some();
        with(dim, |n| {
            let mut changed = false;
            for slot in create_engine::factory::SLOTS {
                if let Some(g) = n.gauges.get_mut(&(pos, slot))
                    && g.restocker != restocker
                {
                    g.restocker = restocker;
                    changed = true;
                }
            }
            if changed {
                n.redraw.push(pos);
            }
        });
    }
    let panels: Vec<PanelPos> = with(dim, |n| {
        n.panel_lazy.retain(|p, _| n.gauges.contains_key(p));
        let mut v: Vec<PanelPos> = n.gauges.keys().copied().collect();
        v.sort_unstable();
        v.into_iter()
            .filter(|pp| {
                n.panel_lazy
                    .entry(*pp)
                    .or_insert_with(|| {
                        create_engine::block_entity::SmartBlockEntity::behaviour(
                            create_engine::factory::PANEL_LAZY_RATE,
                        )
                    })
                    .tick()
            })
            .collect()
    });
    for pp in panels {
        gauge::check_redstone_input(lv, pp);
    }
    let now = now(lv);
    if with(dim, |n| !n.due.is_empty() && now >= n.next) {
        let due: Vec<PanelPos> = with(dim, |n| {
            let mut v: Vec<PanelPos> = n
                .due
                .iter()
                .filter(|(_, t)| **t <= now)
                .map(|(p, _)| *p)
                .collect();
            v.sort_unstable();
            v
        });
        for pp in due {
            with(dim, |n| n.due.insert(pp, now + st::SUMMARY_TICKS));
            gauge::look(lv, dim, pp, now);
        }
        with(dim, |n| {
            n.next = n.due.values().copied().min().unwrap_or(u64::MAX)
        });
    }
    // Comparators beside requesters whose last request changed read them again.
    for pos in touched {
        update_comparators(lv, pos);
    }
    gauge::send_redraws(lv);
    linked::tell_clients(lv);
}

/// A packager's stock (`getAvailableItems`), and what arrived since it was last summed handed
/// to the promises waiting for it (`submitNewArrivals`: restocking gauges on the packager and
/// its link's network).
fn packager_stock(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    packager: [i32; 3],
) -> (Summary<Key>, Option<InventoryId>) {
    let (s, id) = packages::available(lv, dim, packager);
    let before = with(dim, |n| n.last.insert(packager, s.clone()));
    let Some(before) = before else {
        return (s, id);
    };
    let arrived = st::arrivals(&before, &s);
    if arrived.is_empty() {
        return (s, id);
    }
    for d in Dir::ALL {
        let at = add(packager, d.offset());
        match connected(lv, at) {
            Some((Block::FactoryGauge, c)) if c == d => with(dim, |n| {
                for slot in create_engine::factory::SLOTS {
                    if let Some(g) = n.gauges.get_mut(&(at, slot))
                        && g.restocker
                        && g.filter.is_some()
                    {
                        for (k, a) in &arrived {
                            g.restocker_promises.arrived(k, *a);
                        }
                        n.unsaved.push((at[0] >> 4, at[2] >> 4));
                    }
                }
            }),
            Some((Block::StockLink, c)) if c == d => {
                let Some(net) = with(dim, |n| n.links.get(&at).and_then(|l| l.network)) else {
                    continue;
                };
                SHARED.with_borrow_mut(|s| {
                    let Some(p) = s.promises.get_mut(&net) else {
                        return;
                    };
                    let before = p.list.clone();
                    for (k, a) in &arrived {
                        p.arrived(k, *a);
                    }
                    if p.list != before {
                        mark_dirty();
                    }
                });
            }
            _ => {}
        }
    }
    (s, id)
}

/// `triggerStockCheck`.
pub fn stock_check(lv: &mut ServerLevel<'_>, dim: usize, packager: [i32; 3]) {
    if present() {
        packager_stock(lv, dim, packager);
    }
}

/// The links of a network in every level (`getAllPresent`): loaded, below full power, by level and
/// position, each with its power.
fn links_of(from: usize, net: Network) -> Vec<(Site, i32)> {
    STOCK.with_borrow(|s| {
        let mut v: Vec<(Site, i32)> = Vec::new();
        for n in s.iter().flatten().filter(|n| answers(n.dim, from)) {
            let on = n.links.iter();
            let on = on.filter(|(_, l)| l.network == Some(net) && l.power < 15);
            v.extend(on.map(|(p, l)| ((n.dim, *p), l.power)));
        }
        v.sort_unstable();
        v
    })
}

/// What a link has behind it: its power, and its packager's place, stock and inventory if it has
/// one.
type Behind = (i32, Option<(Site, Summary<Key>, Option<InventoryId>)>);

/// What `links`, of `lv` itself, have behind them.
fn behind(lv: &mut ServerLevel<'_>, links: &[(Site, i32)]) -> Vec<Behind> {
    let look = |((dim, pos), power): &(Site, i32)| {
        let packager = link_packager(lv, *dim, *pos).map(|p| {
            let (stock, inventory) = packager_stock(lv, *dim, p);
            ((*dim, p), stock, inventory)
        });
        (*power, packager)
    };
    links.iter().map(look).collect()
}

/// What [`links_of`] `net` have behind them, other levels' as they last looked.
fn link_stocks(lv: &mut ServerLevel<'_>, net: Network) -> Vec<Behind> {
    levels::pack_ordered(lv);
    let links = links_of(lv.dim, net);
    let mut out = Vec::with_capacity(links.len());
    for level in links.chunk_by(|a, b| a.0.0 == b.0.0) {
        let dim = level[0].0.0;
        if dim == lv.dim {
            out.extend(behind(lv, level));
        } else {
            out.extend(levels::seen(dim, net));
        }
    }
    out
}

/// `LogisticsManager.getSummaryOfNetwork`: each inventory once, from Create's caches
/// (`accurate`: summed again each tick; else every 20).
fn network_stock(lv: &mut ServerLevel<'_>, net: Network, accurate: bool) -> Summary<Key> {
    let now = now(lv);
    let (cache, ticks) = if accurate {
        (&ACCURATE, st::ACCURATE_TICKS)
    } else {
        (&RECENT, st::SUMMARY_TICKS)
    };
    let cached = cache.with_borrow(|map| {
        map.get(&net)
            .filter(|(at, _)| now.saturating_sub(*at) < ticks)
            .map(|(_, s)| s.clone())
    });
    if let Some(s) = cached {
        return s;
    }
    let mut out = Summary::default();
    let mut seen: Vec<(usize, InventoryId)> = Vec::new();
    for (_, behind) in link_stocks(lv, net) {
        let Some(((dim, _), s, id)) = behind else {
            continue;
        };
        if let Some(id) = id.map(|id| (dim, id)) {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
        }
        out.contributing_links += 1;
        out.add_all(&s);
    }
    cache.with_borrow_mut(|map| map.insert(net, (now, out.clone())));
    out
}

/// The network's links as an order sees them, by priority (`getAllPresent(freq, true)`: least
/// power first); a link whose packager reaches `ignored` gives nothing.
fn sources(
    lv: &mut ServerLevel<'_>,
    net: Network,
    ignored: Option<(usize, InventoryId)>,
) -> Vec<Source<Key>> {
    let mut links = link_stocks(lv, net);
    links.sort_by_key(|l| l.0);
    links
        .into_iter()
        .map(|(_, behind)| {
            let (packager, stock, inventory) = match behind {
                Some((site, stock, id)) => (Some(site), stock, id.map(|id| (site.0, id))),
                None => (None, Summary::default(), None),
            };
            let same = ignored.is_some() && inventory == ignored;
            Source {
                packager: packager.filter(|_| !same),
                inventory,
                stock: if same { Summary::default() } else { stock },
            }
        })
        .collect()
}

/// `LogisticsManager.broadcastPackageRequest`: the order split over the network's packagers
/// (none if any of them is too busy), each packing its part.
fn broadcast(
    lv: &mut ServerLevel<'_>,
    net: Network,
    kind: RequestType,
    order: &Order<Key>,
    ignored: Option<(usize, InventoryId)>,
    address: &str,
) -> bool {
    if order.is_empty() {
        return false;
    }
    let srcs = sources(lv, net, ignored);
    let time = lv.game_time();
    let order_id = next_int(time);
    let requests = st::find_packagers(&srcs, order, address, order_id, |n| {
        (next_int(time) as u32 % n.max(1) as u32) as usize
    });
    let grouped = st::by_packager(requests);
    if grouped.iter().any(|(site, _)| too_busy(*site, kind)) {
        return false;
    }
    perform(lv, grouped);
    true
}

/// `performPackageRequests`: each packager packs its requests; what went into boxes leaves the
/// network's accurate stock (`deductFromAccurateSummary`); the packagers' stock is looked at
/// again (`triggerStockCheck`).
fn perform(lv: &mut ServerLevel<'_>, grouped: Vec<(Site, Requests)>) {
    for (site, mut queue) in grouped {
        levels::left(site, &queue);
        if site.0 == lv.dim {
            pack(lv, site.1, &mut queue);
        } else {
            levels::send(site, queue);
        }
    }
}

/// `isTooBusyFor`.
fn too_busy(site: Site, kind: RequestType) -> bool {
    packages::too_busy(site.0, site.1, levels::tasks(site), kind)
}

/// What one packager is asked for.
type Requests = std::collections::VecDeque<st::Request<Key>>;

/// [`perform`] of the packager at `p`.
fn pack(lv: &mut ServerLevel<'_>, p: [i32; 3], queue: &mut Requests) {
    let dim = lv.dim;
    // `flashLink`.
    if !queue.is_empty()
        && let Some(link) = link_of(lv, p)
    {
        waves(lv, link);
        crate::glue::display::bulb::pulse(lv, link);
    }
    let boxed = packages::perform_requests(lv, dim, p, queue);
    let net = link_of(lv, p).and_then(|l| with(dim, |n| n.links.get(&l).and_then(|l| l.network)));
    if let Some(net) = net {
        ACCURATE.with_borrow_mut(|map| {
            if let Some((_, s)) = map.get_mut(&net) {
                for b in &boxed {
                    let k = Key::of(b);
                    let take = s.count_of(&k).min(b.count() as i32);
                    s.add(&k, -take);
                }
            }
        });
    }
    packager_stock(lv, dim, p);
}

fn update_comparators(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if let Some(state) = lv.block_state(pos) {
        let _ = lv.level.update_neighbors(
            &mut *lv.host,
            pos,
            state,
            crate::platform::NeighbourUpdate::OutputSignal,
        );
    }
}

/// `RedstoneRequesterBlockEntity.triggerRequest`.
fn trigger_requester(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) {
    let Some(net) = with(dim, |n| n.requesters.get(&pos).map(|r| r.network)) else {
        return;
    };
    if !levels::ready(lv, net.as_slice(), false, || Errand::Pulse(pos)) {
        return;
    }
    let stock = net.map_or_else(Summary::default, |net| network_stock(lv, net, true));
    let Some((trigger, order, address)) = with(dim, |n| {
        let r = n.requesters.get_mut(&pos)?;
        Some((r.r.trigger(&stock), r.r.order.clone(), r.r.address.clone()))
    }) else {
        return;
    };
    if let (Trigger::Send { .. }, Some(net)) = (&trigger, net) {
        broadcast(lv, net, RequestType::Redstone, &order, None, &address);
    }
    let denied = match trigger {
        Trigger::Nothing => return,
        Trigger::Denied => true,
        Trigger::Send { any_in_stock } => !any_in_stock,
    };
    let told = create_engine::machine_fx::Told::Asked { pos, denied };
    let range = create_engine::machine_fx::WAVES_RANGE;
    crate::glue::processing::fx::tell_around(lv, pos, range, &told);
}

/// `WiFiEffectPacket.send`: the link or ticker at `pos` sends out its waves.
pub(super) fn waves(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use create_engine::machine_fx::{Told, WAVES_RANGE};
    crate::glue::processing::fx::tell_around(lv, pos, WAVES_RANGE, &Told::Waves { pos });
}

/// `getAnalogOutputSignal` of a redstone requester: whether its last request went out. None
/// for anything else.
fn requester_succeeded(dim: usize, pos: [i32; 3]) -> Option<bool> {
    STOCK.with(|s| {
        let s = s.try_borrow().ok()?;
        Some(s.as_ref()?.get(dim)?.requesters.get(&pos)?.r.last_succeeded)
    })
}

/// Links', gauges' and requesters' own moments.
struct StockBlock;

#[crate::platform::sunrise_part]
impl BlockPart for StockBlock {
    /// A right click on a stock link or a gauge does nothing here (their screens are
    /// commands): the click is used, so the block's template does nothing either. A linking
    /// item goes on to its own use (tuning it to the block's network).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                return predict_stock(host, event.state, event.click, true);
            }
        };
        use_linked(host, event.state, event.click)
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut crate::platform::UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                return predict_stock(host, event.state, event.click, false);
            }
        };
        own_use(host, event.state, event.click)
    }

    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        if states::id(event.state).and_then(block_of) == Some(Block::RedstoneRequester) {
            event.output = true;
        }
    }

    fn analog_output(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut AnalogOutputEvent,
    ) {
        if states::id(event.state).and_then(block_of) != Some(Block::RedstoneRequester) {
            return;
        }
        let Some(dim) = level_index(event.dimension.key().id()) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if let Some(lit) = requester_succeeded(dim, pos) {
            event.output = if lit { 15 } else { 0 };
        }
    }
}

/// A click with an item on a link, gauge, requester or ticker.
fn use_linked(
    host: &mut dyn crate::platform::ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    if states::id(state).and_then(block_of) == Some(Block::FactoryGauge) {
        return gauge::use_item_on(host, click);
    }
    let linking = click.stack.is_some_and(|s| {
        matches!(
            s.item().name(&*host).as_str(),
            "create:stock_link"
                | "create:stock_ticker"
                | "create:factory_gauge"
                | "create:redstone_requester"
        )
    });
    if linking {
        // `LogisticallyLinkedBlockItem.useOn` (the block has no use of its own).
        let player = crate::glue::clicker(&*host, click)?;
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let stack = click.stack?.clone();
        tune(host, player, click.hand, stack, click.pos);
        return Some(InteractionResult::Success);
    }
    own_use(host, state, click)
}

/// The same clicks on the client, from what Create's client answers: `FactoryPanelBlock`,
/// `StockTickerBlock` and `RedstoneRequesterBlock` take them (`SUCCESS`), a link has no use of
/// its own, nor its template's. A linking item goes on to its own use unless sneaking (`with_item`:
/// the click had an item to be used; an empty hand's second turn has none).
fn predict_stock(
    host: &mut dyn crate::platform::ClientHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
    with_item: bool,
) -> Option<InteractionResult> {
    let (block, _) = crate::glue::client_state(&*host, state)?;
    let player = host.player(click.player)?;
    let sneaking = super::items::sneaking(&*host, player);
    if block == Block::FactoryGauge {
        return Some(InteractionResult::Success);
    }
    let linking = with_item
        && click.stack.is_some_and(|s| {
            matches!(
                s.item().name(&*host).as_str(),
                "create:stock_link"
                    | "create:stock_ticker"
                    | "create:factory_gauge"
                    | "create:redstone_requester"
            )
        });
    if linking {
        return (!sneaking).then_some(InteractionResult::Success);
    }
    match block {
        Block::RedstoneRequester => (!sneaking).then_some(InteractionResult::Success),
        Block::StockTicker => Some(InteractionResult::Success),
        Block::StockLink if !with_item => Some(InteractionResult::Pass),
        _ => None,
    }
}

/// A click on a link, gauge, requester or ticker, after a linking item's: a requester opens its
/// screen (`RedstoneRequesterBlockEntity.use`); a ticker opens its category editor when it has a
/// keeper, else says it has none (`StockTickerBlock.useItemOn`); a gauge takes the click. A link
/// leaves it to the item in hand.
fn own_use(
    host: &mut dyn ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let b = block_of(states::id(state)?)?;
    if b == Block::StockLink {
        return Some(InteractionResult::Pass);
    }
    let player = crate::glue::clicker(&*host, click)?;
    let fake = crate::glue::is_fake(&*host, player);
    // `RedstoneRequesterBlockEntity.use` passes a fake player's click.
    if fake && b != Block::StockTicker {
        return None;
    }
    if b == Block::RedstoneRequester {
        if player.entity().is_shift_key_down(&*host) == Some(true) {
            return None;
        }
        let dimension = player.dimension(&*host)?.to_string();
        let mut lv = ServerLevel::new(host, &dimension)?;
        if may_interact_message(&mut lv, click.pos, player) {
            requester::open(&mut lv, player, click.pos);
        }
        return Some(InteractionResult::Success);
    }
    if b == Block::StockTicker {
        let dimension = player.dimension(&*host)?.to_string();
        let mut lv = ServerLevel::new(host, &dimension)?;
        if !may_interact_message(&mut lv, click.pos, player) {
            return Some(InteractionResult::Success);
        }
        // `receivedPayments` go to the player first (`placeItemBackInInventory`).
        let paid = with(lv.dim, |n| {
            n.tickers
                .get_mut(&click.pos)
                .map(|t| std::mem::take(&mut t.payments))
        })
        .unwrap_or_default();
        if paid.iter().any(Option::is_some) {
            for p in paid.into_iter().flatten() {
                super::items::give_back(lv.host, player, p);
            }
            with(lv.dim, |n| {
                n.unsaved.push((click.pos[0] >> 4, click.pos[2] >> 4))
            });
            // `AllSoundEvents.playItemPickup`.
            let at = player
                .entity()
                .block_position(&*lv.host)
                .map_or([0.0; 3], |p| p.map(|v| f64::from(v) + 0.5));
            let pitch = 1.0 + shop::random_spread(&mut lv);
            let _ = lv.level.play_sound(
                &mut *lv.host,
                "minecraft:entity.item.pickup",
                at,
                crate::platform::SoundSource::Players,
                0.2,
                pitch,
                None,
            );
            return Some(InteractionResult::Success);
        }
        // `DeployerFakePlayer.openMenu` opens nothing.
        if fake {
            return Some(InteractionResult::Success);
        }
        if keeper::keeper_present(&lv, click.pos) {
            categories::open(&mut lv, player, click.pos);
        } else {
            let line =
                crate::platform::Text::translate("create.stock_ticker.keeper_missing", Vec::new());
            let _ = player.action_bar(lv.host, line);
        }
        return Some(InteractionResult::Success);
    }
    (b == Block::FactoryGauge).then_some(InteractionResult::Success)
}

/// The items placing links, tickers, gauges and requesters (`LogisticallyLinkedBlockItem`):
/// their placement (`getStateForPlacement`), joining the network the item was tuned to (or a
/// new one); a click on a linked block tunes the item to its network, a click in the air clears
/// it. The network is kept in the stack's custom data (`Freq`), which also makes it glint.
struct StockItem;

/// The key of a tuned item's network in its custom data.
const FREQ: &str = "Freq";

type Join = (usize, Option<Network>, [i32; 3], u128);

thread_local! {
    /// Blocks placed from a linking item, joined at their level's next tick.
    static JOINS: RefCell<Vec<Join>> = const { RefCell::new(Vec::new()) };
}

/// The network a tuned stack is tuned to.
fn tuned(stack: &ItemStack) -> Option<Network> {
    match super::items::custom(stack).get(&FREQ.into()) {
        Some(Tag::String(s)) => Some(st::network_id(&s.to_string_lossy())),
        _ => None,
    }
}

/// `UUID.randomUUID()` for `new_network_started`, from the level's random.
fn new_network(lv: &mut ServerLevel<'_>) -> Network {
    let half = |lv: &mut ServerLevel<'_>| {
        lv.level
            .with_random(&mut *lv.host, |r| r.next_long())
            .unwrap_or(0) as u64
    };
    (u128::from(half(lv)) << 64) | u128::from(half(lv))
}

/// The key of a programmed requester's order in its item's custom data (Create's
/// `AUTO_REQUEST_DATA` component: the order and its address).
const AUTO_REQUEST: &str = "AutoRequest";

/// `RedstoneRequesterBlock.programRequester`: the redstone requester in `player`'s main hand
/// keeps `order` and `address`, and is tuned to the ticker's network (its `Freq`).
pub(super) fn program_requester(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    order: &Order<Key>,
    address: &str,
) {
    let Some(mut stack) = super::items::held(&*lv.host, player, crate::platform::Hand::Main) else {
        return;
    };
    let id = stack.item().name(&*lv.host);
    let cloth = id.starts_with("create:") && id.ends_with("_table_cloth");
    if id != "create:redstone_requester" && !cloth {
        return;
    }
    let mut data = Tag::compound([
        (
            "EncodedRequest",
            body::order_nbt(&*lv.host, &order_stack(order)),
        ),
        ("EncodedAddress", Tag::String(address.into())),
    ]);
    // `AutoRequestData.writeToItem`: a cloth keeps its ticker's place and dimension too, and
    // glints (`isFoil`); it carries no network.
    if cloth {
        if let (Tag::Compound(c), Some(pos)) = (&mut data, OPENED.get()) {
            c.insert(shop::TARGET_POS.into(), Tag::IntArray(pos.to_vec()));
            c.insert(
                shop::TARGET_DIM.into(),
                Tag::String(lv.dimension.to_string().as_str().into()),
            );
        }
        super::items::set_custom(&mut stack, &[(AUTO_REQUEST, Some(data))]);
        let _ = stack.set(&Glint, true);
        let _ = super::items::set_held(lv.host, player, crate::platform::Hand::Main, Some(stack));
        return;
    }
    let net = OPENED.get().and_then(|pos| network_at(lv.dim, pos));
    let mut entries = vec![(AUTO_REQUEST, Some(data))];
    let freq = net.map(|n| Tag::String(st::network_text(n).as_str().into()));
    if freq.is_some() {
        entries.push((FREQ, freq));
    }
    super::items::set_custom(&mut stack, &entries);
    if net.is_some() {
        let _ = stack.set(&Glint, true);
    }
    let _ = super::items::set_held(lv.host, player, crate::platform::Hand::Main, Some(stack));
}

/// A requester placed from a programmed item: its level, position and order.
type Programmed = (usize, [i32; 3], Requester<Key>);

thread_local! {
    /// The ticker whose screen programs a requester (set while its order is handled).
    static OPENED: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    /// Requesters placed from a programmed item, set up at their level's next tick.
    static PROGRAMMED: RefCell<Vec<Programmed>> = const { RefCell::new(Vec::new()) };
}

/// The ticker `keeper::order` acts for, while `f` runs.
pub(super) fn for_ticker<R>(pos: [i32; 3], f: impl FnOnce() -> R) -> R {
    OPENED.set(Some(pos));
    let r = f();
    OPENED.set(None);
    r
}

/// `AutoRequestData.readFromItem`: the order a programmed requester item carries.
fn programmed(host: &dyn crate::platform::Host, stack: &ItemStack) -> Option<Requester<Key>> {
    let Some(Tag::Compound(c)) = super::items::custom(stack)
        .get(&AUTO_REQUEST.into())
        .cloned()
    else {
        return None;
    };
    let order = c
        .get(&"EncodedRequest".into())
        .and_then(|t| body::order_from_nbt(host, t))
        .map(|o| order_key(&o))?;
    Some(Requester {
        order,
        address: text(c.get(&"EncodedAddress".into())),
        ..Requester::default()
    })
}

/// `RedstoneRequesterBlock.setPlacedBy`: restore the order from a programmed stack.
struct RequesterPlacement;

#[crate::platform::sunrise_part]
impl BlockPart for RequesterPlacement {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let Some(request) = event.stack.and_then(|stack| programmed(&*host, stack)) else {
            return;
        };
        let Some(dim) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| level_index(&d))
        else {
            return;
        };
        PROGRAMMED.with_borrow_mut(|p| p.push((dim, event.pos, request)));
    }
}

/// `BlazeBurnerBlock.useItemOn` for a stock keeper: a burner with a ticker on one of its sides
/// (`getStockTicker`) gives the click to the ticker, and takes no fuel from anyone; goggles still
/// go on its blaze. An empty burner has no block entity, so it is no keeper. Create's client
/// stops at the main hand's click, where this one sends the off hand's too: that one is taken
/// and does nothing. Whether it took the click.
pub(super) fn keeper_burner(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: crate::platform::Hand,
    stack: Option<&ItemStack>,
) -> bool {
    let main = hand == crate::platform::Hand::Main;
    let lit = lv
        .info(pos)
        .and_then(|(_, i)| i.heat)
        .is_some_and(|h| h != create_engine::fan::Heat::None);
    if !lit || main && stack.is_some_and(|s| s.item().name(&*lv.host) == "create:goggles") {
        return false;
    }
    let ticker = Dir::ALL
        .into_iter()
        .filter(|d| d.axis() != create_engine::kinetics::Axis::Y)
        .map(|d| add(pos, d.offset()))
        .find(|p| block_at(lv, *p) == Some(Block::StockTicker));
    let Some(ticker) = ticker else {
        return false;
    };
    if main {
        keeper::interact(lv, player, ticker);
    }
    true
}

/// `assignFrequency`: the held linking item tuned to the network of the block at `pos`.
fn tune(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    hand: crate::platform::Hand,
    mut stack: ItemStack,
    pos: [i32; 3],
) -> Option<()> {
    let dimension = player.dimension(&*host)?.to_string();
    let dim = level_index(&dimension)?;
    let net = network_at(dim, pos)?;
    {
        let mut lv = ServerLevel::new(host, &dimension)?;
        if !may_interact_message(&mut lv, pos, player) {
            return Some(());
        }
    }
    super::items::set_custom(
        &mut stack,
        &[(
            FREQ,
            Some(Tag::String(st::network_text(net).as_str().into())),
        )],
    );
    let _ = stack.set(&Glint, true);
    if !super::items::set_held(host, player, hand, Some(stack)) {
        return None;
    }
    let _ = player.action_bar(
        host,
        crate::platform::Text::translate("create.logistically_linked.tuned", Vec::new()),
    );
    Some(())
}

/// `PackagerLinkBlock.setPlacedBy` (`placedBy`): the block `player` placed at `pos` joins `net`
/// (a new network: None) in its level's tick.
fn join(dim: usize, net: Option<Network>, pos: [i32; 3], player: PlayerRef) {
    let owner = acting_for(player.uuid());
    JOINS.with_borrow_mut(|j| j.push((dim, net, pos, owner)));
}

const GAUGE: &str = "create:factory_gauge";

/// Whether `state` gives way to a gauge placed on it (`BlockPlaceContext.replacingClickedOnBlock`).
fn replaced_by_gauge(host: &dyn crate::platform::Host, state: crate::platform::BlockState) -> bool {
    use crate::platform::HostBlockStates as _;
    let facts = host.block_states();
    let snow = state.block().name(host).as_str() == "minecraft:snow";
    let layers = state.property(&facts, "layers").ok().flatten();
    create_engine::factory::replaced_by_gauge(
        facts.replaceable(state) == Some(true),
        layers.filter(|_| snow),
    )
}

/// Whether `stack` is a gauge the game lets `player` place by a click on `event`'s block
/// (`ItemStack.useOn`: in adventure mode, one that can be placed on that block).
fn places_gauge(
    host: &dyn crate::platform::Host,
    player: PlayerRef,
    event: &crate::platform::UseOnEvent<'_>,
) -> bool {
    let Some(face) = create_engine::kinetics::Dir::from_offset(event.face) else {
        return false;
    };
    let beside = [0, 1, 2].map(|i| event.pos[i].saturating_add(event.face[i]));
    let face = crate::glue::decor::face_of(face);
    event.stack.item().name(host) == GAUGE
        && player.may_use_item_at(host, beside, face, event.stack) == Some(true)
}

/// The panels of a gauge printed with the saved `panels` ([`gauge::printed`]).
pub(crate) fn printed_panels(panels: &Tag) -> Vec<Tag> {
    match panels {
        Tag::List(list) => gauge::printed(list),
        _ => Vec::new(),
    }
}

/// What a print keeps of what a link, a ticker or a requester saved
/// (`LogisticallyLinkedBehaviour.writeSafe`, `RedstoneRequesterBlockEntity.writeSafe`), if that
/// names a network: one without gets its own as it is placed.
pub(crate) fn printed_linked(saved: &Tag) -> Option<Tag> {
    let Tag::List(all) = saved else { return None };
    let Some(Tag::Compound(c)) = all.first() else {
        return None;
    };
    let network = st::network_from_ints(&ints(c.get(&"Freq".into())))?;
    let mut kept = Compound::from([("Freq".into(), freq(Some(network)))]);
    if let Some(partial) = ints(c.get(&"State".into())).get(2) {
        let state = vec![0, 0, i32::from(*partial != 0)];
        kept.insert("State".into(), Tag::IntArray(state));
    }
    if let Some(address @ Tag::String(_)) = c.get(&"EncodedAddress".into()) {
        kept.insert("EncodedAddress".into(), address.clone());
    }
    if let Some(request @ Tag::Compound(_)) = c.get(&"EncodedRequest".into()) {
        kept.insert("EncodedRequest".into(), request.clone());
    }
    Some(Tag::List(vec![Tag::Compound(kept)]))
}

/// `LogisticallyLinkedBlockItem`s.
fn linked_item(id: &str) -> bool {
    matches!(
        id,
        "create:stock_link"
            | "create:stock_ticker"
            | "create:factory_gauge"
            | "create:redstone_requester"
    )
}

fn linked_block(b: Block) -> bool {
    matches!(
        b,
        Block::StockLink | Block::StockTicker | Block::RedstoneRequester | Block::FactoryGauge
    )
}

#[crate::platform::sunrise_part]
impl ItemPart for StockItem {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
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
        place_block(&mut lv, event.pos);
        let Some(player) = event.placer else {
            return;
        };
        if block_at(&lv, event.pos) == Some(Block::FactoryGauge) {
            gauge::placed(&mut lv, event.pos, event.click, tuned(event.stack));
            let _ = player.action_bar(
                &mut *lv.host,
                crate::platform::Text::translate(
                    "create.logistically_linked.connected",
                    Vec::new(),
                ),
            );
            return;
        }
        let net = tuned(event.stack);
        // `useOn`: `connected`, or `new_network_started`.
        let key = if net.is_some() {
            "create.logistically_linked.connected"
        } else {
            "create.logistically_linked.new_network_started"
        };
        let _ = player.action_bar(
            &mut *lv.host,
            crate::platform::Text::translate(key, Vec::new()),
        );
        join(lv.dim, net, event.pos, player);
    }

    /// `LogisticallyLinkedBlockItem.useOn` on a linked block, not sneaking: tuned to its network
    /// (`assignFrequency`).
    fn use_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Client(host) => {
                let player = host.player(event.player)?;
                let places = places_gauge(&*host, player, event);
                if places
                    && gauge_client::placed_beside(&*host, event.pos, event.face, event.hit.point)
                {
                    return Some(InteractionResult::Fail);
                }
                if player.entity().is_shift_key_down(&*host) != Some(true) {
                    let state = host
                        .level(host.dimension())?
                        .block_state(&*host, event.pos)?;
                    let b = states::id(state).and_then(block_of);
                    if b.is_some_and(linked_block) {
                        return Some(InteractionResult::Success);
                    }
                }
                // `FactoryPanelBlockItem.place`: an untuned gauge is refused.
                (places && tuned(event.stack).is_none()).then_some(InteractionResult::Fail)
            }
            crate::platform::HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                let places = places_gauge(&*host, player, event);
                if places
                    && let Some(result) = gauge::placed_beside(
                        host,
                        player,
                        event.hand,
                        event.stack,
                        event.pos,
                        event.face,
                        event.hit.point,
                    )
                {
                    return Some(result);
                }
                let sneaking = player.entity().is_shift_key_down(&*host) == Some(true);
                let dimension = player.dimension(&*host)?.to_string();
                let lv = ServerLevel::new(host, &dimension)?;
                if !sneaking && block_at(&lv, event.pos).is_some_and(linked_block) {
                    tune(host, player, event.hand, event.stack.clone(), event.pos);
                    return Some(InteractionResult::Success);
                }
                if places && tuned(event.stack).is_none() {
                    gauge::refuse_untuned(host, player, event.pos);
                    return Some(InteractionResult::Fail);
                }
                None
            }
        }
    }

    /// `LogisticallyLinkedBlockItem.use`: a tuned item used in the air forgets its network.
    fn use_item(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        tuned(event.stack)?;
        let host = match host {
            crate::platform::HostSide::Client(host) => {
                let at = host.player(event.player)?.entity().position(&*host)?;
                let at = at.map(|v| v.floor() + 0.5);
                let id = "minecraft:entity.item_frame.remove_item";
                let sound =
                    crate::platform::SoundPlay::at(id, crate::platform::SoundSource::Blocks, at);
                host.play_local_sound(&sound.with_volume(0.75), 0);
                return Some(InteractionResult::Success);
            }
            crate::platform::HostSide::Server(host) => host,
        };
        if let Some(player) = crate::glue::player_of(&*host, event.player) {
            let mut stack = event.stack.clone();
            super::items::set_custom(&mut stack, &[(FREQ, None)]);
            stack.remove(&Glint);
            if super::items::set_held(host, player, event.hand, Some(stack)) {
                let _ = player.action_bar(
                    host,
                    crate::platform::Text::translate(
                        "create.logistically_linked.cleared",
                        Vec::new(),
                    ),
                );
            }
        }
        Some(InteractionResult::Success)
    }

    /// `appendHoverText` of a tuned item.
    fn tooltip(
        &self,
        _host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::TooltipEvent<'_, '_>,
    ) {
        if tuned(event.stack).is_some() {
            let line = |key: &str| crate::platform::Text::translate(key, Vec::new());
            let _ = event
                .lines
                .push((line("create.logistically_linked.tooltip"), 0xFFAA00));
            let _ = event
                .lines
                .push((line("create.logistically_linked.tooltip_clear"), 0xAAAAAA));
        }
    }
}

/// `minecraft:enchantment_glint_override`: a tuned item glints (`isFoil`).
struct Glint;

impl crate::platform::Component for Glint {
    type Value = bool;
    fn id(&self) -> &str {
        "minecraft:enchantment_glint_override"
    }
    fn decode(&self, value: &Tag) -> Option<bool> {
        match value {
            Tag::Byte(b) => Some(*b != 0),
            _ => None,
        }
    }
    fn encode(&self, value: bool) -> Tag {
        Tag::Byte(i8::from(value))
    }
}

/// An item from a command (`minecraft:` when it names none).
fn item_of(lv: &ServerLevel<'_>, word: &str) -> Option<Key> {
    let id = if word.contains(':') {
        word.to_owned()
    } else {
        format!("minecraft:{word}")
    };
    body::new_stack(&*lv.host, &id, 1).map(Key)
}

/// `<item> <count>` pairs.
fn stacks_of(lv: &ServerLevel<'_>, words: &[&str]) -> Result<Vec<(Key, u32)>, String> {
    if !words.len().is_multiple_of(2) {
        return Err("expected <item> <count> pairs".into());
    }
    words
        .chunks(2)
        .map(|w| {
            let item = item_of(lv, w[0]).ok_or_else(|| format!("no item {}", w[0]))?;
            let n = w[1]
                .parse::<u32>()
                .map_err(|_| format!("not a count: {}", w[1]))?;
            Ok((item, n))
        })
        .collect()
}

/// The linking item's click (`LogisticallyLinkedBlockItem`): the block joins network `id`.
fn set_network(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    args: &[&str],
    player: Option<u128>,
) -> Result<String, String> {
    let text = args.join(" ");
    if text.is_empty() {
        return Err("usage: create_debug network <x y z> <id>".into());
    }
    let net = st::network_id(&text);
    let block = block_at(lv, pos);
    // `linkAdded`: a link joining a network; the first player to link one owns it.
    if block == Some(Block::StockLink) && with(dim, |n| n.links.contains_key(&pos)) {
        if let Some(p) = player {
            SHARED.with_borrow_mut(|s| {
                let o = s.owners.entry(net).or_default();
                if o.owner.is_none() {
                    o.owner = Some(p);
                }
            });
        }
        mark_dirty();
    }
    let set = with(dim, |n| {
        let set = match block {
            Some(Block::StockLink) => {
                n.link_back(net, pos);
                n.links.get_mut(&pos).map(|l| l.network = Some(net))
            }
            Some(Block::StockTicker) => n.tickers.get_mut(&pos).map(|t| {
                t.network = Some(net);
                n.ticker_syncs.push(pos);
            }),
            Some(Block::RedstoneRequester) => {
                n.requesters.get_mut(&pos).map(|r| r.network = Some(net))
            }
            Some(Block::FactoryGauge) => {
                let mut any = None;
                for slot in create_engine::factory::SLOTS {
                    if let Some(g) = n.gauges.get_mut(&(pos, slot)) {
                        g.network = net;
                        any = Some(());
                    }
                }
                any
            }
            _ => None,
        };
        n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        set
    });
    for cache in [&RECENT, &ACCURATE] {
        cache.with_borrow_mut(|map| map.remove(&net));
    }
    match set {
        Some(()) => Ok(format!("network {} for {pos:?}", st::network_text(net))),
        None => Err("no stock link, ticker, requester or gauge there".into()),
    }
}

/// The network of the block at `pos`.
fn network_at(dim: usize, pos: [i32; 3]) -> Option<Network> {
    with(dim, |n| {
        n.links
            .get(&pos)
            .and_then(|l| l.network)
            .or_else(|| n.tickers.get(&pos).and_then(|t| t.network))
            .or_else(|| n.requesters.get(&pos).and_then(|r| r.network))
            .or_else(|| {
                create_engine::factory::SLOTS
                    .iter()
                    .find_map(|s| n.gauges.get(&(pos, *s)).map(|g| g.network))
                    .filter(|n| *n != 0)
            })
    })
}

/// `LogisticsManager.mayInteract`: the block's network unlocked, or `player` its owner.
pub(super) fn may_interact(dim: usize, pos: [i32; 3], player: PlayerRef) -> bool {
    network_at(dim, pos).is_none_or(|net| gauge::may_interact(net, player))
}

/// `LogisticallyLinkedBehaviour.mayInteractMessage`: `mayInteract`, saying so when not.
pub(super) fn may_interact_message(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
) -> bool {
    if may_interact(lv.dim, pos, player) {
        return true;
    }
    let line = crate::platform::Text::translate("create.logistically_linked.protected", Vec::new())
        .with_style(keeper::style("red", false));
    let _ = player.action_bar(lv.host, line);
    false
}

/// `LogisticsManager.mayAdministrate`: no owner, or `player` it; and `isLockable`, whether the
/// network is known (a link joined it).
pub(super) fn may_administrate(dim: usize, pos: [i32; 3], player: PlayerRef) -> (bool, bool) {
    let Some(net) = network_at(dim, pos) else {
        return (true, false);
    };
    let known = SHARED.with_borrow(|s| s.owners.contains_key(&net)) || has_link(net);
    let admin = SHARED.with_borrow(|s| {
        s.owners
            .get(&net)
            .is_none_or(|o| o.owner.is_none_or(|p| p == player.uuid()))
    });
    (admin, known)
}

/// What shoppers paid at the ticker at `pos`, most first (`StockTickerBlockEntity.addToTooltip`),
/// for a `player` who may take it.
pub(super) fn payments_for(dim: usize, pos: [i32; 3], player: PlayerRef) -> Vec<(ItemStack, u32)> {
    if !present() || !may_administrate(dim, pos, player).0 {
        return Vec::new();
    }
    let mut summary = Summary::default();
    with(dim, |n| {
        for s in n
            .tickers
            .get(&pos)
            .iter()
            .flat_map(|t| t.payments.iter().flatten())
        {
            summary.add(&Key::of(s), s.count() as i32);
        }
    });
    summary
        .by_count()
        .into_iter()
        .map(|(k, n)| (k.0, n.max(0) as u32))
        .collect()
}

/// `GlobalLogisticsManager.isLocked`.
pub(super) fn is_locked(dim: usize, pos: [i32; 3]) -> bool {
    network_at(dim, pos)
        .is_some_and(|net| SHARED.with_borrow(|s| s.owners.get(&net).is_some_and(|o| o.locked)))
}

/// `StockKeeperLockPacket`: the owner locks or opens the network.
pub(super) fn set_locked(dim: usize, pos: [i32; 3], player: PlayerRef, lock: bool) {
    let Some(net) = network_at(dim, pos) else {
        return;
    };
    if may_administrate(dim, pos, player) != (true, true) {
        return;
    }
    SHARED.with_borrow_mut(|s| s.owners.entry(net).or_default().locked = lock);
    mark_dirty();
}

/// The ticker's screen (`LogisticalStockRequestPacket`: `getRecentSummary`), or a gauge's state.
fn describe(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3]) -> String {
    let host: &dyn crate::platform::Host = &*lv.host;
    let id = |k: &Key| body::item_id(host, &k.0);
    if let Some(line) = gauge::describe(host, dim, pos) {
        return line;
    }
    if let Some(r) = with(dim, |n| n.requesters.get(&pos).cloned()) {
        return format!(
            "requester to \"{}\" partial={} powered={} succeeded={} order=[{}]",
            r.r.address,
            r.r.allow_partial,
            r.r.powered,
            r.r.last_succeeded,
            r.r.order
                .stacks
                .iter()
                .map(|(k, n)| format!("{n} {}", id(k)))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let Some(net) = network_at(dim, pos) else {
        return "no network there".into();
    };
    let s = network_stock(lv, net, false);
    let host: &dyn crate::platform::Host = &*lv.host;
    let line = s
        .by_count()
        .iter()
        .map(|(k, n)| format!("{n} {}", body::item_id(host, &k.0)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "stock of {} from {} links: {line}",
        st::network_text(net),
        s.contributing_links,
    )
}

/// The ticker's order (`PackageOrderRequestPacket`): `<address> <item> <count>...`.
fn order(
    lv: &mut ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    args: &[&str],
) -> Result<String, String> {
    let usage = "usage: create_debug order <x y z> <address> <item> <count>...";
    let Some((address, items)) = args.split_first() else {
        return Err(usage.into());
    };
    let Some(net) = with(dim, |n| n.tickers.get(&pos).map(|t| t.network)) else {
        return Err("no stock ticker there".into());
    };
    let Some(net) = net else {
        return Err("the ticker is on no network".into());
    };
    let order = Order::simple(stacks_of(lv, items)?);
    let later = || Errand::Order(net, order.clone(), (*address).to_owned());
    let sent = levels::ready(lv, &[net], false, later)
        .then(|| broadcast(lv, net, RequestType::Player, &order, None, address));
    with(dim, |n| {
        if let Some(t) = n.tickers.get_mut(&pos) {
            t.previous = (*address).to_owned();
        }
        n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    });
    Ok(match sent {
        Some(true) => format!("ordered {} stacks to \"{address}\"", order.stacks.len()),
        Some(false) => "nothing ordered: the packagers are busy or the order is empty".into(),
        None => "ordered once the network's other levels have looked".into(),
    })
}

/// The requester's screen: `<address> <all|partial> <item> <count>...`.
fn set_requester(
    lv: &ServerLevel<'_>,
    dim: usize,
    pos: [i32; 3],
    args: &[&str],
) -> Result<String, String> {
    let usage = "usage: create_debug requester <x y z> <address> <all|partial> <item> <count>...";
    let [address, mode, items @ ..] = args else {
        return Err(usage.into());
    };
    let partial = match *mode {
        "all" => false,
        "partial" => true,
        _ => return Err(usage.into()),
    };
    let stacks = stacks_of(lv, items)?;
    with(dim, |n| {
        let r = n.requesters.get_mut(&pos)?;
        r.r.order = Order::simple(stacks);
        r.r.address = (*address).to_owned();
        r.r.allow_partial = partial;
        n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        Some(format!("requester to \"{address}\""))
    })
    .ok_or_else(|| "no redstone requester there".into())
}

const KEY: &str = "create_stock";
/// Where a link riding a moving structure was taken from ([`Net::riding`]), and its [`Ride::id`].
const FROM: &str = "StockLinkFrom";
const RIDE: &str = "Ride";
/// In a saved [`Ride`]: its link found no room to land.
const LOST: &str = "Lost";
/// The column lists an older version kept and the block entity keys their entries are now.
static SAVED: [(&str, &str); 4] = [
    ("links", "StockLink"),
    ("tickers", "StockTicker"),
    ("requesters", "Requester"),
    ("gauges", "GaugePanels"),
];
static CLOTHS: [(&str, &str); 1] = [(shop::SAVED, "ClothState")];

/// Which of [`SAVED`] `block` keeps.
fn saved_of(block: Block) -> &'static [(&'static str, &'static str)] {
    match block {
        Block::StockLink => &SAVED[..1],
        Block::StockTicker => &SAVED[1..2],
        Block::RedstoneRequester => &SAVED[2..3],
        Block::FactoryGauge => &SAVED[3..],
        _ => &[],
    }
}

/// Which of [`CLOTHS`] `block` keeps.
fn cloths_of(block: Block) -> &'static [(&'static str, &'static str)] {
    if shop::is_cloth(block) { &CLOTHS } else { &[] }
}

/// The [`Ride`] in `tag`.
fn ride_of(tag: &Compound) -> Option<Ride> {
    let id = match tag.get(&RIDE.into()) {
        Some(Tag::Long(id)) => *id,
        _ => 0,
    };
    let id = (!tag.contains_key(&LOST.into())).then_some(id);
    Some(Ride {
        from: pos_of(tag)?,
        id,
    })
}

/// The ride of the link a structure took as `data` ends as `how` says, in the level it was taken in.
fn ride_ends(data: &Compound, how: fn(&mut Riding, Network, Ride) -> bool) {
    if let Some(Tag::Compound(from)) = data.get(&FROM.into())
        && let Some(net) = list(data, SAVED[0].1).first().and_then(network_in)
        && let (Some(ride), Some(dim)) =
            (ride_of(from), level_index(&text(from.get(&"Dim".into()))))
        && with(dim, |n| how(&mut n.riding, net, ride))
    {
        mark_dirty();
    }
}

fn freq(net: Option<Network>) -> Tag {
    Tag::IntArray(net.map_or_else(Vec::new, |n| st::network_ints(n).to_vec()))
}

/// What each of our blocks at a position `inside` keeps in its block entity (`write`).
fn entities(
    lv: &ServerLevel<'_>,
    inside: &dyn Fn(&[i32; 3]) -> bool,
) -> super::entity_data::Entities {
    let mut out = super::entity_data::Entities::new();
    if let Some(own) = lists(lv, inside) {
        super::entity_data::split(&own, "Pos", &SAVED, &mut out);
    }
    out
}

/// Links, tickers, requesters and gauges at the positions `inside` (`write`), as an older version
/// saved a column's under `create_stock`: what [`SAVED`]'s block entities keep.
fn lists(lv: &ServerLevel<'_>, inside: &dyn Fn(&[i32; 3]) -> bool) -> Option<Compound> {
    if !present() {
        return None;
    }
    let host: &dyn crate::platform::Host = &*lv.host;
    let now = now(lv);
    let pos_tag = |p: [i32; 3]| Tag::IntArray(p.to_vec());
    let lists = with(lv.dim, |n| {
        let sorted = |mut v: Vec<[i32; 3]>| {
            v.sort_unstable();
            v
        };
        let links: Vec<Tag> = sorted(n.links.keys().filter(|p| inside(p)).copied().collect())
            .into_iter()
            .map(|p| {
                let l = n.links[&p];
                Tag::compound([
                    ("Pos", pos_tag(p)),
                    ("Freq", freq(l.network)),
                    ("Power", Tag::IntArray(vec![l.power])),
                ])
            })
            .collect();
        let tickers: Vec<Tag> = sorted(n.tickers.keys().filter(|p| inside(p)).copied().collect())
            .into_iter()
            .map(|p| {
                let t = &n.tickers[&p];
                let categories = t
                    .categories
                    .iter()
                    .map(|s| {
                        s.as_ref()
                            .and_then(|s| s.to_nbt(host))
                            .map_or_else(|| Tag::Compound(Compound::new()), Tag::Compound)
                    })
                    .collect();
                let mut hidden: Vec<(&u128, &Vec<i32>)> = t.hidden.iter().collect();
                hidden.sort();
                let hidden = hidden
                    .into_iter()
                    .map(|(id, list)| {
                        Tag::compound([
                            ("Id", uuid_tag(*id)),
                            ("Indices", Tag::IntArray(list.clone())),
                        ])
                    })
                    .collect();
                Tag::compound([
                    ("Pos", pos_tag(p)),
                    ("Freq", freq(t.network)),
                    ("PreviousAddress", Tag::String(t.previous.as_str().into())),
                    ("Categories", Tag::List(categories)),
                    ("HiddenCategories", Tag::List(hidden)),
                    (
                        "ReceivedPayments",
                        Tag::List(
                            t.payments
                                .iter()
                                .flatten()
                                .filter_map(|s| s.to_nbt(host).map(Tag::Compound))
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect();
        let requesters: Vec<Tag> =
            sorted(n.requesters.keys().filter(|p| inside(p)).copied().collect())
                .into_iter()
                .map(|p| {
                    let r = &n.requesters[&p];
                    Tag::compound([
                        ("Pos", pos_tag(p)),
                        ("Freq", freq(r.network)),
                        (
                            "State",
                            Tag::IntArray(vec![
                                i32::from(r.r.powered),
                                i32::from(r.r.last_succeeded),
                                i32::from(r.r.allow_partial),
                            ]),
                        ),
                        ("EncodedAddress", Tag::String(r.r.address.as_str().into())),
                        (
                            "EncodedRequest",
                            body::order_nbt(host, &order_stack(&r.r.order)),
                        ),
                    ])
                })
                .collect();
        let gauges = gauge::save(host, n, now, inside);
        (links, tickers, requesters, gauges)
    });
    let (links, tickers, requesters, gauges) = lists;
    Some(Compound::from([
        ("links".into(), Tag::List(links)),
        ("tickers".into(), Tag::List(tickers)),
        ("requesters".into(), Tag::List(requesters)),
        ("gauges".into(), Tag::List(gauges)),
    ]))
}

/// A ticker's saved data.
fn ticker_of(host: &dyn crate::platform::Host, c: &Compound) -> Ticker {
    Ticker {
        network: st::network_from_ints(&ints(c.get(&"Freq".into()))),
        previous: text(c.get(&"PreviousAddress".into())),
        // `read`: stacks that are not filters are left out.
        categories: match c.get(&"Categories".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .map(|t| match t {
                    Tag::Compound(t) => ItemStack::from_nbt(host, t),
                    _ => None,
                })
                .filter(|s| s.as_ref().is_none_or(|s| categories::is_filter(host, s)))
                .collect(),
            _ => Vec::new(),
        },
        payments: match c.get(&"ReceivedPayments".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| match t {
                    Tag::Compound(t) => ItemStack::from_nbt(host, t).map(Some),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        },
        hidden: match c.get(&"HiddenCategories".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| match t {
                    Tag::Compound(t) => Some((
                        st::network_from_ints(&ints(t.get(&"Id".into())))?,
                        ints(t.get(&"Indices".into())),
                    )),
                    _ => None,
                })
                .collect(),
            _ => HashMap::new(),
        },
    }
}

/// Links, tickers, requesters and gauges back (`read`): from an older version's column data, or
/// one block entity's (`entity_data::join`).
fn chunk_load(lv: &ServerLevel<'_>, data: &Compound) {
    let host: &dyn crate::platform::Host = &*lv.host;
    let now = now(lv);
    with(lv.dim, |n| {
        for c in list(data, "links") {
            let Some(pos) = pos_of(&c) else { continue };
            let network = network_in(&c);
            n.rejoin = true;
            let mut was = n.links.get(&pos).and_then(|l| l.network);
            if network.is_some_and(|net| n.link_back(net, pos)) {
                was = network;
            }
            // `linkAdded`: a link its network did not know of.
            if was != network {
                mark_dirty();
            }
            n.links.insert(
                pos,
                Link {
                    network,
                    power: ints(c.get(&"Power".into())).first().copied().unwrap_or(0),
                },
            );
        }
        for c in list(data, "tickers") {
            let Some(pos) = pos_of(&c) else { continue };
            n.ticker_syncs.push(pos);
            let ticker = ticker_of(host, &c);
            n.tickers.insert(pos, ticker);
        }
        for c in list(data, "requesters") {
            let Some(pos) = pos_of(&c) else { continue };
            let s = ints(c.get(&"State".into()));
            let flag = |i: usize| s.get(i).is_some_and(|v| *v != 0);
            let order = c
                .get(&"EncodedRequest".into())
                .and_then(|t| body::order_from_nbt(host, t))
                .map(|o| order_key(&o))
                .unwrap_or_default();
            n.requesters.insert(
                pos,
                Req {
                    network: network_in(&c),
                    r: Requester {
                        order,
                        address: text(c.get(&"EncodedAddress".into())),
                        allow_partial: flag(2),
                        powered: flag(0),
                        last_succeeded: flag(1),
                    },
                },
            );
        }
        gauge::load(host, n, now, &list(data, "gauges"));
    });
}

/// A column left a level: what was in it is forgotten (kept in its save); its links count as
/// unloaded in their networks.
fn chunk_unload(dim: usize, chunk: [i32; 2]) {
    if !present() {
        return;
    }
    let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    with(dim, |n| {
        let gone: Vec<([i32; 3], Option<Network>)> = n
            .links
            .iter()
            .filter(|(p, _)| inside(p))
            .map(|(p, l)| (*p, l.network))
            .collect();
        for (p, net) in gone {
            n.links.remove(&p);
            if let Some(net) = net {
                n.unloaded.entry(net).or_default().push(p);
            }
        }
        n.tickers.retain(|p, _| !inside(p));
        n.requesters.retain(|p, _| !inside(p));
        n.gauges.retain(|p, _| !inside(&p.0));
        n.unknown.retain(|p, _| !inside(&p.0));
        n.due.retain(|p, _| !inside(&p.0));
        n.gauge_lazy.retain(|p, _| !inside(p));
        n.panel_lazy.retain(|p, _| !inside(&p.0));
        n.last.retain(|p, _| !inside(p));
    });
}

/// The `block` at `pos` of an older version has a block entity now (`entityless`): a link looks for
/// its network, a requester starts empty.
pub(super) fn has_entity(dim: usize, pos: [i32; 3], block: Block) {
    if !matches!(block, Block::StockLink | Block::RedstoneRequester) {
        return;
    }
    with(dim, |n| {
        if block == Block::StockLink {
            n.links.entry(pos).or_default();
            n.rejoin = true;
            n.neighbours.push(pos);
        } else {
            n.requesters.entry(pos).or_default();
        }
        n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    });
}

/// Links an older version saved without their network get it back (`stock::rejoin`).
fn rejoin_links(lv: &ServerLevel<'_>) {
    with(lv.dim, |n| {
        if !std::mem::take(&mut n.rejoin) || n.unloaded.is_empty() {
            return;
        }
        let links = &n.links;
        let (back, dropped) = st::rejoin(
            &mut n.unloaded,
            |pos| lv.is_loaded(pos),
            |pos| {
                (block_at(lv, pos) == Some(Block::StockLink))
                    .then(|| links.get(&pos).and_then(|l| l.network))
            },
        );
        if dropped {
            mark_dirty();
        }
        for (pos, net) in back {
            n.links.entry(pos).or_default().network = Some(net);
            n.neighbours.push(pos);
            n.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
    });
}

fn uuid_tag(id: u128) -> Tag {
    Tag::IntArray(st::network_ints(id).to_vec())
}

/// Reads the networks once, as the world opens.
fn open(lv: &mut ServerLevel<'_>) {
    if lv.dimension == "minecraft:overworld" && !LOADED.get() {
        LOADED.set(level_load(lv));
    }
}

/// `LogisticsNetworkSavedData.load` of the world as Create for Java saved it.
fn javas_networks(host: &dyn ServerHost) -> Option<Compound> {
    let data = super::world_data::read_javas(host, super::world_data::LOGISTICS)?;
    super::schematics::javas_networks(host, &data)
}

/// `GlobalLogisticsManager.levelLoaded`: the networks back from the overworld's saved data.
/// Their links count as unloaded until their columns load (a link already loaded is not).
/// False while they can't be read.
fn level_load(lv: &mut ServerLevel<'_>) -> bool {
    let now = now(lv);
    let data = match NETWORKS.load(lv) {
        Some(Some(data)) => data,
        Some(None) => match javas_networks(&*lv.host) {
            Some(data) => {
                // The port's own file is what tells that Java's was read.
                mark_dirty();
                data
            }
            None => return true,
        },
        None => return false,
    };
    let host: &dyn crate::platform::Host = &*lv.host;
    let mut saved: Vec<SavedNetwork<Key>> = Vec::new();
    for c in list(&data, "LogisticsNetworks") {
        let Some(id) = st::network_from_ints(&ints(c.get(&"Id".into()))) else {
            continue;
        };
        let dim_of = |l: &Compound| match l.get(&"Dim".into()) {
            Some(Tag::String(d)) => level_index(&d.to_string_lossy()),
            _ => Some(0),
        };
        let links = list(&c, "Links");
        let links = links.iter().filter_map(|l| Some((dim_of(l)?, pos_of(l)?)));
        let riding = list(&c, "Riding");
        let riding = riding
            .iter()
            .filter_map(|l| Some((dim_of(l)?, ride_of(l)?)));
        let promises = match c.get(&"Promises".into()) {
            Some(Tag::Compound(q)) => list(q, "List"),
            _ => Vec::new(),
        };
        let promises = promises
            .iter()
            .filter_map(|e| {
                let age = ints(e.get(&"ticks_existed".into())).first().copied()?;
                let Some(Tag::Compound(big)) = e.get(&"promised_stack".into()) else {
                    return None;
                };
                let stack = big
                    .get(&"item_stack".into())
                    .and_then(|t| body::from_nbt(host, t))?;
                let count = ints(big.get(&"count".into())).first().copied()?;
                Some((Key::of(&stack), count.max(0) as u32, age.max(0) as u64))
            })
            .collect();
        let ownership = Ownership {
            owner: st::network_from_ints(&ints(c.get(&"Owner".into()))),
            locked: ints(c.get(&"Locked".into())).first() == Some(&1),
        };
        saved.push(SavedNetwork {
            id,
            links: links.collect(),
            riding: riding.collect(),
            promises,
            ownership,
        });
    }
    let levels = saved
        .iter()
        .flat_map(|n| {
            let links = n.links.iter().map(|l| l.0);
            links.chain(n.riding.iter().map(|r| r.0)).map(|dim| dim + 1)
        })
        .max()
        .unwrap_or(1)
        .max(3);
    let (levels, shared) = st::load_networks(&saved, levels, now);
    for (dim, level) in levels.into_iter().enumerate() {
        with(dim, |n| {
            for (ride, net) in level.riding {
                n.riding.add(net, ride);
            }
            for (pos, net) in level.links {
                if !n.links.contains_key(&pos) {
                    n.unloaded.entry(net).or_default().push(pos);
                }
            }
            n.rejoin = true;
        });
    }
    SHARED.set(shared);
    levels::load(&*lv.host, &data);
    true
}

/// The networks as `LogisticsNetworkSavedData.save` writes them, every level's links loaded
/// or not.
fn networks_tag(host: &dyn crate::platform::Host, now: u64) -> Tag {
    let coming = coming_links();
    let count = STOCK.with_borrow(|s| s.as_ref().map_or(0, Vec::len));
    let count = coming.iter().map(|l| l.0 + 1).fold(count, usize::max);
    let levels: Vec<LevelNetworks> = (0..count)
        .map(|dim| {
            with(dim, |n| {
                let mut links: Vec<([i32; 3], Network)> = n
                    .links
                    .iter()
                    .filter_map(|(p, l)| Some((*p, l.network?)))
                    .collect();
                for (net, list) in &n.unloaded {
                    links.extend(list.iter().map(|p| (*p, *net)));
                }
                let coming = coming.iter().filter(|l| l.0 == dim);
                links.extend(coming.map(|(_, pos, net)| (*pos, *net)));
                LevelNetworks {
                    links,
                    riding: n.riding.iter().collect(),
                }
            })
        })
        .collect();
    let list = SHARED
        .with_borrow(|shared| st::save_networks(&levels, shared, now))
        .into_iter()
        .map(|n| {
            let place = |dim: usize, pos: [i32; 3]| {
                let mut c = vec![("Pos", Tag::IntArray(pos.to_vec()))];
                if dim != 0
                    && let Some(name) = level_id(dim)
                {
                    c.push(("Dim", Tag::String(name.as_str().into())));
                }
                c
            };
            let links = n.links.iter();
            let links = links.map(|(dim, pos)| Tag::compound(place(*dim, *pos)));
            let riding = n.riding.iter().map(|(dim, ride)| {
                let mut c = place(*dim, ride.from);
                c.push(
                    ride.id
                        .map_or((LOST, Tag::Byte(1)), |id| (RIDE, Tag::Long(id))),
                );
                Tag::compound(c)
            });
            let promises = n
                .promises
                .iter()
                .map(|(k, count, age)| {
                    Tag::compound([
                        ("ticks_existed", Tag::IntArray(vec![*age as i32])),
                        (
                            "promised_stack",
                            Tag::compound([
                                ("item_stack", body::to_nbt(host, &k.0)),
                                ("count", Tag::IntArray(vec![*count as i32])),
                            ]),
                        ),
                    ])
                })
                .collect();
            let mut c = vec![
                ("Id", uuid_tag(n.id)),
                ("Promises", Tag::compound([("List", Tag::List(promises))])),
                ("Links", Tag::List(links.collect())),
                ("Riding", Tag::List(riding.collect())),
                ("Locked", Tag::IntArray(vec![i32::from(n.ownership.locked)])),
            ];
            if let Some(owner) = n.ownership.owner {
                c.push(("Owner", uuid_tag(owner)));
            }
            Tag::compound(c)
        })
        .collect();
    Tag::List(list)
}

/// The networks into the world's saved data, when they changed (`setDirty`).
fn level_save(lv: &mut ServerLevel<'_>) {
    let now = now(lv);
    let networks = networks_tag(&*lv.host, now);
    let mut data = Compound::from([("LogisticsNetworks".into(), networks)]);
    if let Some(orders) = levels::save(&*lv.host) {
        data.insert("Orders".into(), orders);
    }
    if NETWORKS.save(&*lv.host, data) {
        DIRTY.set(false);
    }
}

/// `FactoryGaugeDisplaySource.provideEntries` for the display link at `link`: each joined
/// panel's stock and its mark (`✔` satisfied, `↑` promised, `▪` asking, blank without an amount)
/// before its item's name; a panel no longer there is skipped. The stock and promises are those
/// the panel last looked at (`lastReportedLevelInStorage`, at the gauges' summary age).
pub(crate) fn gauge_status(lv: &ServerLevel<'_>, link: [i32; 3]) -> Vec<(i64, String)> {
    let dim = lv.dim;
    let host: &dyn crate::platform::Host = &*lv.host;
    super::display::link_panels(dim, link)
        .into_iter()
        .filter_map(|pp| {
            with(dim, |n| {
                let g = n.gauges.get(&pp)?;
                let (name, max) = match &g.filter {
                    Some(k) => (
                        crate::glue::display::plain_item_text(host, &k.0),
                        crate::glue::logistics::items::max_stack(host, &k.0),
                    ),
                    None => (
                        crate::glue::display::with_names(host, |l| l.get("block.minecraft.air")),
                        64,
                    ),
                };
                let mark = if g.demand(max) == 0 {
                    " "
                } else if g.satisfied {
                    "\u{2714}"
                } else if g.last_promised != 0 {
                    "\u{2191}"
                } else {
                    "\u{25aa}"
                };
                // The mark in `getIngredientStatusColor`, the name as it is.
                let colour =
                    create_engine::factory::ingredient_color(create_engine::factory::Status {
                        count: g.count,
                        missing_address: create_engine::factory::missing_address(
                            !g.inputs.is_empty(),
                            g.restocker,
                            g.count,
                            &g.recipe_address,
                        ),
                        redstone_powered: g.redstone_powered,
                        waiting: g.waiting,
                        satisfied: g.satisfied,
                        promised_satisfied: g.promised_satisfied,
                    });
                Some((
                    i64::from(g.last_level),
                    format!(
                        "{}{}",
                        create_engine::display::coloured(&format!("{mark} "), colour),
                        name
                    ),
                ))
            })
        })
        .collect()
}

#[cfg(test)]
mod deployer_tests {
    use super::*;
    use crate::glue::processing::as_deployer;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::Hand;

    const OWNER: u128 = 0xA11CE;
    const OTHER: u128 = 0xB0B;
    const FAKE: u128 = create_engine::deployer::FAKE_UUID;
    const POS: [i32; 3] = [0, 64, 0];

    fn fake(s: &mut TestServer) -> PlayerRef {
        let lv = s.level();
        lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap()
    }

    fn lock_to_owner() {
        let owner = Some(OWNER);
        let ownership = Ownership {
            owner,
            locked: true,
        };
        SHARED.with_borrow_mut(|s| s.owners.insert(5, ownership));
    }

    /// Through the click the mod is told of: `processing` asks the keeper before the fuel.
    #[test]
    fn a_stock_keeper_s_burner_takes_the_click_and_no_fuel() {
        const BURNER: &str = "create:blaze_burner[blaze=smouldering,facing=north]";
        const EMPTY: &str = "create:blaze_burner[blaze=none,facing=north]";
        const TICKER: &str = "create:stock_ticker[facing=north]";
        isolated_assembly(
            "glue::stock::deployer_tests::a_stock_keeper_s_burner_takes_the_click_and_no_fuel",
            || {
                let extra = [(BURNER, 0), (EMPTY, 1), (TICKER, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    fake(&mut s);
                    s.join(OTHER);
                    let coal = s.stack("minecraft:coal", 4);
                    // Whether the burner took the click, and the coal left in hand.
                    let click = |s: &mut TestServer, uuid: u128, hand| {
                        s.act(uuid, Some(&coal));
                        let click = crate::platform::__private::parts_installation::block_click(
                            crate::platform::LogicalSide::Server,
                            crate::platform::LevelDimension::Overworld,
                            POS,
                            crate::platform::BlockHit::new([0.5, 65.0, 0.5], [0, 1, 0], false),
                            hand,
                            Some(&coal),
                            (uuid, 100),
                        );
                        let took = crate::glue::processing::clicked(&mut s.level(), &click)
                            .is_some_and(|(_, took)| took);
                        let player = crate::glue::clicker(&*s, &click).unwrap();
                        let held =
                            super::super::items::held(&*s, player, crate::platform::Hand::Main);
                        (took, held.map_or(0, |h| h.count()))
                    };
                    let empty = s.state(EMPTY);
                    let [burner, ticker, air] =
                        [BURNER, TICKER, "minecraft:air"].map(|n| s.state(n));
                    for uuid in [FAKE, OTHER] {
                        s.level().set_state(POS, burner, update_all());
                        s.level().set_state([1, 64, 0], ticker, update_all());
                        let t = Ticker {
                            network: Some(5),
                            ..Ticker::default()
                        };
                        with(0, |n| n.tickers.insert([1, 64, 0], t));
                        // Opening the keeper's menu panics in the test host.
                        assert_eq!(click(&mut s, uuid, Hand::Off), (true, 4), "the off hand");
                        let goggles = s.stack("create:goggles", 1);
                        let mut lv = s.level();
                        let player = lv.host.players().acting_player().unwrap();
                        let worn = [Hand::Main, Hand::Off]
                            .map(|h| !keeper_burner(&mut lv, POS, player, h, Some(&goggles)));
                        assert_eq!(worn, [true, false], "goggles go on from the main hand");
                        // So a lock keeps the real player out of it.
                        if uuid == OTHER {
                            lock_to_owner();
                        }
                        assert_eq!(
                            click(&mut s, uuid, Hand::Main),
                            (true, 4),
                            "a stock keeper's"
                        );
                        s.level().set_state(POS, empty, update_all());
                        assert_eq!(click(&mut s, uuid, Hand::Main), (false, 4), "an empty one");
                        s.level().set_state(POS, burner, update_all());
                        s.level().set_state([1, 64, 0], air, update_all());
                        assert_eq!(
                            click(&mut s, uuid, Hand::Main),
                            (true, 3),
                            "an ordinary burner"
                        );
                    }
                });
            },
        );
    }

    const TICKER: &str = "create:stock_ticker[facing=north]";
    const LINK: &str = "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]";
    const USES: &[crate::glue::trains::test_server::BlockUse] = &[use_linked, own_use];

    /// `ServerPlayerGameMode.useItemOn` skips a sneaking player's click on the block while an
    /// item is in hand: the item is used, whatever it is.
    #[test]
    fn a_sneaking_player_s_item_goes_past_a_keeper_s_burner() {
        use crate::glue::deployer_clicks::{FAKE, PLAYER, middle, place, run};
        const BURNER: &str = "create:blaze_burner[blaze=smouldering,facing=north]";
        run(
            "glue::stock::deployer_tests::a_sneaking_player_s_item_goes_past_a_keeper_s_burner",
            &[(BURNER, 0), (TICKER, 0)],
            &["minecraft:hopper"],
            |s| {
                place(s, POS, BURNER);
                place(s, [1, 64, 0], TICKER);
                with(0, |n| n.tickers.insert([1, 64, 0], Ticker::default()));
                let up = middle(create_engine::kinetics::Dir::Up);
                for id in ["minecraft:hopper", "create:wrench", "minecraft:coal"] {
                    let held = s.stack(id, 2);
                    for uuid in [PLAYER, FAKE] {
                        s.sneaking = true;
                        let r = s.click(uuid, Some(&held), up, &[]);
                        assert_eq!(r, InteractionResult::Pass, "sneaking with {id}");
                        assert_eq!(s.carried(uuid), [(id.to_owned(), 2)]);
                    }
                    s.sneaking = false;
                    let r = s.click(FAKE, Some(&held), up, &[]);
                    assert!(r.consumes_action(), "with {id}");
                    assert_eq!(s.carried(FAKE), [(id.to_owned(), 2)]);
                }
                // With empty hands the sneaking click is still the keeper's.
                s.sneaking = true;
                s.empty(FAKE);
                assert!(s.click(FAKE, None, up, &[]).consumes_action());
            },
        );
    }

    /// `StockTickerBlock.useItemOn`: `receivedPayments` go to who clicks, once.
    #[test]
    fn a_deployer_collects_a_ticker_s_payments() {
        use crate::glue::deployer_clicks::{FAKE, PLAYER, coal, middle, place, run};
        run(
            "glue::stock::deployer_tests::a_deployer_collects_a_ticker_s_payments",
            &[(TICKER, 0)],
            &[],
            |s| {
                place(s, POS, TICKER);
                let up = middle(create_engine::kinetics::Dir::Up);
                for uuid in [PLAYER, FAKE] {
                    let t = Ticker {
                        payments: vec![Some(s.stack("minecraft:coal", 5))],
                        ..Ticker::default()
                    };
                    with(0, |n| n.tickers.insert(POS, t));
                    assert!(s.click(uuid, None, up, USES).consumes_action());
                    assert_eq!(s.carried(uuid), coal(5));
                    assert!(with(0, |n| n.tickers[&POS].payments.is_empty()));
                }
                // With nothing to collect the click is taken, and no screen opens for a deployer.
                let held = s.stack("minecraft:coal", 2);
                assert!(s.click(FAKE, Some(&held), up, USES).consumes_action());
                assert_eq!(s.carried(FAKE), coal(2));
            },
        );
    }

    /// `BlockEntityConfigurationPacket.handle`: a spectator and an adventure player set nothing.
    #[test]
    fn only_a_player_who_may_build_sets_up_a_requester() {
        use crate::glue::deployer_clicks::{PLAYER, place, run};
        use crate::platform::GameMode;
        use crate::platform::prelude::PlayersHost as _;
        const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
        run(
            "glue::stock::deployer_tests::only_a_player_who_may_build_sets_up_a_requester",
            &[(REQUESTER, 0)],
            &[],
            |s| {
                place(s, POS, REQUESTER);
                with(0, |n| n.requesters.insert(POS, Default::default()));
                // Create reaches 20 blocks past the player's own reach.
                s.standing.retain(|(uuid, _)| *uuid != PLAYER);
                let at = POS.map(f64::from);
                s.standing
                    .push((PLAYER, [at[0] + 12.5, at[1], at[2] + 0.5]));
                let mut m = Vec::new();
                crate::glue::trains::gui::put_pos(&mut m, POS);
                keeper::put_str(&mut m, "Home");
                m.extend([0, 0]);
                for (mode, want) in [
                    (GameMode::Spectator, ""),
                    (GameMode::Adventure, ""),
                    (GameMode::Survival, "Home"),
                ] {
                    s.set_game_mode(PLAYER, mode);
                    let player = s.player(PLAYER).unwrap();
                    s.spectators.clear();
                    if mode == GameMode::Spectator {
                        s.spectators.push(player.entity());
                    }
                    requester::client_message(s, player, &m);
                    assert_eq!(
                        with(0, |n| n.requesters[&POS].r.address.clone()),
                        want,
                        "{mode:?}"
                    );
                }
            },
        );
    }

    /// `RedstoneRequesterConfigurationPacket.applySettings`: the crafts stay while the stacks do.
    #[test]
    fn a_requester_set_up_again_keeps_its_crafts() {
        use crate::glue::deployer_clicks::{PLAYER, place, run};
        use crate::platform::prelude::PlayersHost as _;
        const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
        run(
            "glue::stock::deployer_tests::a_requester_set_up_again_keeps_its_crafts",
            &[(REQUESTER, 0)],
            &[],
            |s| {
                place(s, POS, REQUESTER);
                s.standing.retain(|(uuid, _)| *uuid != PLAYER);
                s.standing.push((PLAYER, POS.map(f64::from)));
                let coal = s.stack("minecraft:coal", 1);
                let key = Key::of(&coal);
                let order = Order {
                    stacks: vec![(key.clone(), 4)],
                    crafts: vec![(vec![Some(key)], 4)],
                };
                with(0, |n| {
                    let mut q = Req::default();
                    q.r.order = order.clone();
                    n.requesters.insert(POS, q);
                });
                for (count, want) in [(4, order.crafts), (5, Vec::new())] {
                    let mut m = Vec::new();
                    crate::glue::trains::gui::put_pos(&mut m, POS);
                    keeper::put_str(&mut m, "Home");
                    m.extend([0, 1]);
                    assert!(keeper::put_named(&*s, &mut m, &coal, count));
                    let player = s.player(PLAYER).unwrap();
                    requester::client_message(s, player, &m);
                    let set = with(0, |n| n.requesters[&POS].r.order.clone());
                    assert_eq!((set.stacks[0].1, set.crafts), (count, want));
                }
            },
        );
    }

    /// `ValueSettingsInputHandler` on a gauge: a deployer's click is a short one
    /// (`FactoryPanelBehaviour.onShortInteract`), and an empty hand opens it no screen.
    #[test]
    fn a_deployer_sets_a_gauge_s_item() {
        use crate::glue::deployer_clicks::{FAKE, coal, middle, place, run};
        const GAUGE: &str =
            "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
        run(
            "glue::stock::deployer_tests::a_deployer_sets_a_gauge_s_item",
            &[(GAUGE, 0)],
            &[],
            |s| {
                place(s, POS, GAUGE);
                with(0, |n| n.gauges.insert((POS, 2), Panel::new(5)));
                let filled = || with(0, |n| n.gauges[&(POS, 2)].filter.is_some());
                let front = middle(create_engine::kinetics::Dir::North);
                assert!(s.click(FAKE, None, front, &[]).consumes_action());
                assert!(!filled());
                let held = s.stack("minecraft:coal", 2);
                assert!(s.click(FAKE, Some(&held), front, &[]).consumes_action());
                assert!(filled());
                assert_eq!(s.carried(FAKE), coal(2));
            },
        );
    }

    /// `FactoryPanelBlock.onSneakWrenched`: another mod cancels the `BreakEvent`, and every panel
    /// stays. Its own break, which takes the panel looked at, isn't run for the question.
    #[test]
    fn a_wrench_takes_no_panel_another_mod_keeps() {
        use crate::glue::deployer_clicks::{PLAYER, place, run_refused, sneak_wrench};
        const GAUGE: &str =
            "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
        run_refused(
            "glue::stock::deployer_tests::a_wrench_takes_no_panel_another_mod_keeps",
            &[(GAUGE, 0)],
            &["create:factory_gauge"],
            |s| {
                place(s, POS, GAUGE);
                for slot in 0..4 {
                    with(0, |n| n.gauges.insert((POS, slot), Panel::new(5)));
                }
                s.picked = Some(crate::platform::ClipHit {
                    miss: false,
                    block: POS,
                    face: crate::platform::BlockFace::North,
                    location: POS.map(|v| f64::from(v) + 0.25),
                    inside: false,
                    world_border: false,
                });
                sneak_wrench(s, PLAYER);
                assert_eq!(with(0, |n| n.gauges.len()), 4);
                assert_eq!(s.carried(PLAYER), [("create:wrench".to_owned(), 1)]);
                assert_eq!(s.blocks[&POS], s.state(GAUGE));
            },
        );
    }

    /// `FactoryPanelBlockEntity` is no `Clearable`: set over, it drops its other panels' gauges as
    /// it goes. Moved away (`/clone move`), its copy has them.
    #[test]
    fn a_gauge_set_over_drops_its_other_panels() {
        use crate::glue::deployer_clicks::{place, run};
        use crate::platform::BlockUpdateFlags as Flags;
        const GAUGE: &str =
            "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
        run(
            "glue::stock::deployer_tests::a_gauge_set_over_drops_its_other_panels",
            &[(GAUGE, 0)],
            &["create:factory_gauge"],
            |s| {
                s.tells_all = true;
                let cleared = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                for (flags, want) in [
                    (cleared, vec![2]),
                    (cleared | Flags::SUPPRESS_DROPS, vec![]),
                ] {
                    place(s, POS, GAUGE);
                    for slot in 0..3 {
                        with(0, |n| n.gauges.insert((POS, slot), Panel::new(5)));
                    }
                    s.dropped.clear();
                    let air = s.state("minecraft:air");
                    assert!(s.level().set_state(POS, air, flags));
                    level_tick(&mut s.level());
                    assert_eq!(s.dropped.iter().map(|d| d.1).collect::<Vec<_>>(), want);
                }
            },
        );
    }

    /// A structure lands on them: a gauge drops its other panels, and one loses the link joined to
    /// it, before the host tells of either.
    #[test]
    fn a_gauge_and_a_link_landed_on_go_at_once() {
        use crate::glue::contraptions::{num, put_back_blocks};
        use crate::glue::deployer_clicks::{place, run};
        const GAUGE: &str =
            "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
        const LINK: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";
        run(
            "glue::stock::deployer_tests::a_gauge_and_a_link_landed_on_go_at_once",
            &[(GAUGE, 0), (LINK, 0), ("minecraft:stone", 0)],
            &["create:factory_gauge"],
            |s| {
                let link = [POS[0] + 2, POS[1], POS[2]];
                place(s, POS, GAUGE);
                place(s, link, LINK);
                let mut panel = Panel::new(5);
                panel
                    .links
                    .push(create_engine::stock::Input::new((link, 0), 1));
                with(0, |n| n.gauges.insert((POS, 0), panel));
                for slot in 1..3 {
                    with(0, |n| n.gauges.insert((POS, slot), Panel::new(5)));
                }
                s.dropped.clear();
                s.held_notices = Some(Vec::new());
                let stone = num(s.state("minecraft:stone"));
                assert!(put_back_blocks(&mut s.level(), &[(link, stone)]).contains(&link));
                assert!(with(0, |n| n.gauges[&(POS, 0)].links.is_empty()));
                assert!(put_back_blocks(&mut s.level(), &[(POS, stone)]).contains(&POS));
                let fell = |s: &TestServer| s.dropped.iter().map(|d| d.1).collect::<Vec<_>>();
                assert_eq!((with(0, |n| n.gauges.len()), fell(s)), (0, vec![2]));
                s.release_notices();
                level_tick(&mut s.level());
                assert_eq!(fell(s), [2]);
            },
        );
    }

    /// `removeBlocksFromWorld` destroys no block entity: a gauge keeps the link a structure took,
    /// paused as it was, and a gauge taken keeps the places it is joined to, wherever it lands.
    #[test]
    fn a_gauge_and_its_link_stay_joined_as_either_rides_a_structure() {
        use crate::glue::contraptions::{actors, num, put_back_blocks, remove_cells};
        use crate::glue::deployer_clicks::{place, run};
        const GAUGE: &str =
            "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
        const LINK: &str = "create:redstone_link[facing=up,powered=false,receiver=true]";
        run(
            "glue::stock::deployer_tests::a_gauge_and_its_link_stay_joined_as_either_rides_a_structure",
            &[(GAUGE, 0), (LINK, 0)],
            &["create:factory_gauge"],
            |s| {
                s.tells_all = true;
                let link = [POS[0] + 2, POS[1], POS[2]];
                let far = [POS[0], POS[1] + 3, POS[2]];
                place(s, POS, GAUGE);
                place(s, link, LINK);
                let joined = create_engine::stock::Input::new((link, 0), 1);
                let mut panel = Panel::new(5);
                panel.links.push(joined);
                panel.redstone_powered = true;
                with(0, |n| n.gauges.insert((POS, 0), panel));
                let mut ride = |from: [i32; 3], to: [i32; 3], name: &str| {
                    let block = [([0; 3], num(s.state(name)))];
                    let air = s.state("minecraft:air");
                    let (_, failed) = actors::carry_storage(&mut s.level(), from, from, &block);
                    let cell = [(from, block[0].1)];
                    let refused = remove_cells(&mut s.level(), &cell, air, &failed);
                    assert!(refused.is_empty());
                    level_tick(&mut s.level());
                    gauge::check_redstone_input(&s.level(), (POS, 0));
                    let left = with(0, |n| {
                        n.gauges
                            .get(&(POS, 0))
                            .map(|g| (g.links.clone(), g.redstone_powered))
                    });
                    let landed = put_back_blocks(&mut s.level(), &[(to, block[0].1)]);
                    actors::release_storage(&mut s.level(), from, |_| to, |p| landed.contains(&p));
                    left
                };
                let stays = Some((vec![joined], true));
                assert_eq!(ride(link, link, LINK), stays);
                assert_eq!(ride(POS, far, GAUGE), None);
                let links = with(0, |n| n.gauges[&(far, 0)].links.clone());
                assert_eq!(links, [joined]);
            },
        );
    }

    /// `FactoryPanelBlock.canBeReplaced`: a gauge used on the floor in a free quarter beside a
    /// gauge adds a panel there, and is used; a taken quarter or an untuned gauge adds none.
    #[test]
    fn a_gauge_used_on_the_floor_beside_a_gauge_adds_a_panel() {
        use crate::glue::deployer_clicks::{PLAYER, place, run};
        const GAUGE: &str =
            "create:factory_gauge[face=floor,facing=north,powered=false,waterlogged=false]";
        run(
            "glue::stock::deployer_tests::a_gauge_used_on_the_floor_beside_a_gauge_adds_a_panel",
            &[(GAUGE, 0), ("minecraft:stone", 0)],
            &["create:factory_gauge"],
            |s| {
                let floor = [POS[0], POS[1] - 1, POS[2]];
                place(s, floor, "minecraft:stone");
                place(s, POS, GAUGE);
                with(0, |n| n.gauges.insert((POS, 0), Panel::new(5)));
                let mut tuned_stack = s.stack("create:factory_gauge", 3);
                let freq = Tag::String(st::network_text(5).as_str().into());
                super::super::items::set_custom(&mut tuned_stack, &[(FREQ, Some(freq))]);
                let on_floor = |slot| {
                    let c = create_engine::factory::slot_center(
                        create_engine::steam::Face::Floor,
                        create_engine::kinetics::Dir::North,
                        slot,
                    );
                    [c[0], f64::from(POS[1]), c[2]]
                };
                let use_on = |s: &mut TestServer, stack: &ItemStack, slot| {
                    s.act(PLAYER, Some(stack));
                    let up = [0, 1, 0];
                    let mut result = None;
                    crate::platform::dispatch_use_on(
                        crate::platform::HostSide::Server(s),
                        crate::platform::__private::UseOnCall {
                            stack,
                            pos: floor,
                            face: up,
                            hand: Hand::Main,
                            hit: crate::platform::BlockHit::new(on_floor(slot), up, false),
                            player: PLAYER,
                            player_entity_id: 0,
                            result: &mut result,
                        },
                    );
                    result
                };
                assert_eq!(use_on(s, &tuned_stack, 3), Some(InteractionResult::Fail));
                assert!(with(0, |n| n.gauges.get(&(POS, 3)).map(|p| p.network)) == Some(5));
                assert_eq!(s.carried(PLAYER), [("create:factory_gauge".to_owned(), 2)]);
                // The quarter holding the first panel: placed as a block would be, beside it.
                assert_eq!(use_on(s, &tuned_stack, 0), None);
                assert_eq!(s.carried(PLAYER), [("create:factory_gauge".to_owned(), 3)]);
                // `ItemStack.useOn`: an adventure player places nothing.
                s.set_game_mode(PLAYER, crate::platform::GameMode::Adventure);
                assert_eq!(use_on(s, &tuned_stack, 1), None);
                assert!(with(0, |n| !n.gauges.contains_key(&(POS, 1))));
                // One that can be placed on the block beside the floor, then on the floor.
                s.places_on = vec![[floor[0] + 1, floor[1], floor[2]]];
                assert_eq!(use_on(s, &tuned_stack, 1), None);
                s.places_on = vec![floor];
                assert_eq!(use_on(s, &tuned_stack, 1), Some(InteractionResult::Fail));
                assert!(with(0, |n| n.gauges.remove(&(POS, 1))).is_some());
                s.set_game_mode(PLAYER, crate::platform::GameMode::Survival);
                let untuned = s.stack("create:factory_gauge", 3);
                assert_eq!(use_on(s, &untuned, 1), Some(InteractionResult::Fail));
                assert!(with(0, |n| !n.gauges.contains_key(&(POS, 1))));
                assert_eq!(s.carried(PLAYER), [("create:factory_gauge".to_owned(), 3)]);
                // `LogisticallyLinkedBlockItem.useOn` sneaking goes to `place` too.
                with(0, |n| n.gauges.clear());
                crate::glue::deployer_clicks::clear(s, POS);
                for sneaking in [false, true] {
                    s.sneaking = sneaking;
                    assert_eq!(use_on(s, &untuned, 1), Some(InteractionResult::Fail));
                    assert_eq!(use_on(s, &tuned_stack, 1), None);
                }
            },
        );
    }

    /// `PackagerLinkBlock` has no use: the wrench in hand turns it, a block in hand is placed.
    #[test]
    fn a_link_leaves_the_click_to_the_item() {
        use crate::glue::deployer_clicks::{FAKE, PLAYER, middle, place, run, wrench_on};
        const EAST: &str =
            "create:stock_link[face=floor,facing=east,powered=false,waterlogged=false]";
        run(
            "glue::stock::deployer_tests::a_link_leaves_the_click_to_the_item",
            &[(LINK, 0), (EAST, 1)],
            &["minecraft:hopper"],
            |s| {
                use create_engine::kinetics::Dir;
                place(s, POS, LINK);
                for uuid in [PLAYER, FAKE] {
                    for item in ["create:wrench", "minecraft:hopper"] {
                        let held = s.stack(item, 1);
                        let r = s.click(uuid, Some(&held), middle(Dir::Up), USES);
                        assert_eq!(r, InteractionResult::Pass, "{item}");
                    }
                    let r = s.click(uuid, None, middle(Dir::Up), USES);
                    assert_eq!(r, InteractionResult::Pass);
                }
                let turned = wrench_on(s, PLAYER, Dir::Up);
                assert_eq!(turned, Some(InteractionResult::Success));
                assert_eq!(s.blocks[&POS], s.state(EAST));
            },
        );
    }

    /// `LogisticallyLinkedBlockItem.useOn`.
    #[test]
    fn a_deployer_tunes_a_linking_item() {
        use crate::glue::deployer_clicks::{FAKE, PLAYER, middle, place, run};
        run(
            "glue::stock::deployer_tests::a_deployer_tunes_a_linking_item",
            &[(TICKER, 0), (LINK, 0)],
            &[],
            |s| {
                place(s, POS, TICKER);
                let t = Ticker {
                    network: Some(5),
                    ..Ticker::default()
                };
                with(0, |n| n.tickers.insert(POS, t));
                let link = s.stack("create:stock_link", 2);
                let up = middle(create_engine::kinetics::Dir::Up);
                for uuid in [PLAYER, FAKE] {
                    assert!(s.click(uuid, Some(&link), up, USES).consumes_action());
                    let player = crate::glue::player_of(s, uuid).unwrap();
                    let held = super::super::items::held(s, player, Hand::Main).unwrap();
                    assert_eq!((tuned(&held), held.count()), (Some(5), 2));
                }
            },
        );
    }

    /// `PackagerLinkBlock.setPlacedBy`.
    #[test]
    fn a_link_a_deployer_places_joins_for_its_owner() {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        let fake = fake(&mut s);
        as_deployer(Some(OWNER), || join(0, Some(5), POS, fake));
        as_deployer(None, || join(0, None, POS, fake));
        assert_eq!(
            JOINS.with_borrow_mut(std::mem::take),
            [(0, Some(5), POS, OWNER), (0, None, POS, FAKE)]
        );
    }

    /// `GlobalLogisticsManager.mayInteract` and `mayAdministrate`.
    #[test]
    fn a_locked_network_takes_its_owner_s_deployers() {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        let fake = fake(&mut s);
        lock_to_owner();
        let may = |owner| as_deployer(owner, || gauge::may_interact(5, fake));
        assert_eq!(
            [Some(OWNER), Some(OTHER), None].map(may),
            [true, false, false]
        );
    }
}

/// The big items a client names in its orders and screens, through the messages it sends.
#[cfg(test)]
mod named_tests {
    use super::keeper::{Reader, put_i32, put_named, put_stack, put_str};
    use super::*;
    use crate::glue::logistics::names;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const TICKER: &str = "create:stock_ticker[facing=north]";
    const POS: [i32; 3] = [0, 64, 0];

    fn at(mut m: Vec<u8>) -> Vec<u8> {
        POS.into_iter().for_each(|v| put_i32(&mut m, v));
        m
    }

    /// `RedstoneRequesterEffectPacket` and `WiFiEffectPacket` go to those within 32 blocks.
    #[test]
    fn those_near_a_requester_hear_whether_it_was_heard() {
        use create_engine::machine_fx::{self as fx, Told};
        const NEAR: u128 = 1;
        isolated_assembly(
            "glue::stock::named_tests::those_near_a_requester_hear_whether_it_was_heard",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(TICKER, 0)], |_| {});
                with_test_world(world, || {
                    let stands = |s: &mut TestServer, x: f64| {
                        s.standing.retain(|(uuid, _)| *uuid != NEAR);
                        s.standing.push((NEAR, [x, 64.0, 0.0]));
                    };
                    s.join(NEAR);
                    s.online.push(NEAR);
                    stands(&mut s, 31.0);
                    let coal = s.stack("minecraft:coal", 1);
                    let heard = |s: &mut TestServer| -> Vec<(u128, Told)> {
                        let sent = std::mem::take(&mut s.sent).into_iter();
                        let fx = sent.filter(|m| m.1 == fx::CHANNEL);
                        fx.map(|m| (m.0, fx::decode(&m.2).unwrap())).collect()
                    };
                    let asks = |partial: bool, orders: bool| Req {
                        network: Some(5),
                        r: Requester {
                            order: order_key(&Order::simple(if orders {
                                vec![(coal.clone(), 1)]
                            } else {
                                Vec::new()
                            })),
                            allow_partial: partial,
                            ..Requester::default()
                        },
                    };
                    let asked = |denied| Told::Asked { pos: POS, denied };
                    for (req, told) in [
                        (asks(false, true), Some(asked(true))),
                        (asks(true, true), Some(asked(true))),
                        (asks(true, false), None),
                    ] {
                        with(0, |n| n.requesters.insert(POS, req));
                        trigger_requester(&mut s.level(), 0, POS);
                        let to_near = told.map(|t| (NEAR, t));
                        assert_eq!(heard(&mut s), Vec::from_iter(to_near));
                    }
                    waves(&mut s.level(), POS);
                    assert_eq!(heard(&mut s), [(NEAR, Told::Waves { pos: POS })]);
                    stands(&mut s, 33.0);
                    waves(&mut s.level(), POS);
                    assert_eq!(heard(&mut s), []);
                });
            },
        );
    }

    /// Runs `message` twice, with the box the server showed as the client names it: once known,
    /// and once no longer. `got` is the item the server then has from it, if any. Where `refuse`
    /// has its block refuse the player, the item isn't even looked up, so nothing is said of it.
    fn named(
        test: &str,
        refuse: Option<fn(&mut Net)>,
        message: fn(&TestServer, &ItemStack) -> Vec<u8>,
        send: fn(&mut dyn ServerHost, PlayerRef, &[u8]),
        got: fn(&TestServer, PlayerRef) -> Option<ItemStack>,
    ) {
        isolated_assembly(test, || {
            let items = ["create:redstone_requester", "minecraft:shulker_box"];
            let (mut s, world) =
                TestServer::with_extra_states_and_items(&[(TICKER, 0)], &items, |_| {});
            with_test_world(world, || {
                s.place(POS, TICKER);
                s.join(1);
                let programmable = s.stack("create:redstone_requester", 1);
                s.act(1, Some(&programmable));
                s.standing.retain(|(uuid, _)| *uuid != 1);
                s.standing.push((1, [0.5, 64.0, 1.5]));
                let player = (&s as &dyn ServerHost).player(1).unwrap();
                let blocks = |n: &mut Net| {
                    n.tickers.insert(POS, Ticker::default());
                    n.requesters.insert(POS, Req::default());
                };
                with(0, |n| {
                    blocks(n);
                    gauge::add_panel(n, (POS, 0), 5);
                });
                let big = names::testing::stack(&s, &names::testing::shulker());
                let mut list = Vec::new();
                assert!(put_stack(&s, &mut list, &big, 1));
                let (shown, _) = Reader(&list).stack(&s).unwrap();
                let message = names::testing::on_a_client(|| message(&s, &shown));

                let kept = names::testing::forget();
                if let Some(refuse) = refuse {
                    with(0, refuse);
                    send(&mut s, player, &message);
                    assert!(s.told.is_empty());
                    with(0, blocks);
                }
                send(&mut s, player, &message);
                assert!(got(&s, player).is_none());
                assert_eq!(s.told.len(), 1);

                names::testing::remember(kept);
                send(&mut s, player, &message);
                assert!(got(&s, player).unwrap().is_stackable_with(&big));
                assert_eq!(s.told.len(), 1);
            });
        });
    }

    #[test]
    fn an_order_is_of_the_whole_item() {
        named(
            "glue::stock::named_tests::an_order_is_of_the_whole_item",
            Some(|n| {
                n.tickers.get_mut(&POS).unwrap().network = Some(7);
                let theirs = Ownership {
                    owner: Some(2),
                    locked: true,
                };
                SHARED.with_borrow_mut(|s| s.owners.insert(7, theirs));
            }),
            |s, item| {
                let mut m = at(vec![b'O']);
                put_str(&mut m, "home");
                // Programmed into the requester in hand, where the order can be read.
                m.extend([1, 1]);
                assert!(put_named(s, &mut m, item, 1));
                m
            },
            keeper::client_message,
            |s, player| {
                let hand = super::super::items::held(s, player, crate::platform::Hand::Main)?;
                Some(programmed(s, &hand)?.order.stacks.first()?.0.0.clone())
            },
        );
    }

    #[test]
    fn a_requester_keeps_the_whole_item() {
        named(
            "glue::stock::named_tests::a_requester_keeps_the_whole_item",
            Some(|n| drop(n.requesters.remove(&POS))),
            |s, item| {
                let mut m = at(Vec::new());
                put_str(&mut m, "home");
                m.extend([0, 1]);
                assert!(put_named(s, &mut m, item, 1));
                m
            },
            requester::client_message,
            |_, _| {
                with(0, |n| {
                    Some(n.requesters[&POS].r.order.stacks.first()?.0.0.clone())
                })
            },
        );
    }

    #[test]
    fn a_gauge_is_set_to_the_whole_item() {
        named(
            "glue::stock::named_tests::a_gauge_is_set_to_the_whole_item",
            None,
            |s, item| {
                let mut m = at(vec![b'I']);
                m.push(0);
                assert!(put_named(s, &mut m, item, 1));
                m
            },
            gauge_screen::client_message,
            |_, _| with(0, |n| Some(n.gauges[&(POS, 0)].filter.as_ref()?.0.clone())),
        );
    }

    #[test]
    fn a_gauge_s_crafting_is_of_the_whole_items() {
        named(
            "glue::stock::named_tests::a_gauge_s_crafting_is_of_the_whole_items",
            None,
            |s, item| {
                let mut m = at(vec![b'K']);
                m.push(0);
                put_str(&mut m, "home");
                // No inputs; an empty cell, then the item's.
                m.extend([0, 2, 0, 1]);
                assert!(put_named(s, &mut m, item, 1));
                put_i32(&mut m, 1);
                put_i32(&mut m, -1);
                m.push(0);
                m
            },
            gauge_screen::client_message,
            |_, _| {
                with(0, |n| match n.gauges[&(POS, 0)].craft.as_slice() {
                    [None, Some(item)] => Some(item.0.clone()),
                    _ => None,
                })
            },
        );
    }
}
