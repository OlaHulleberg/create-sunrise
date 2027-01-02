//! Postboxes joined to train stations (`GlobalStation.connectedPorts`, `GlobalPackagePort`,
//! `TrainStationFrogportTarget`). A postbox in hand used on a station chooses it
//! (`PackagePortTargetSelectionHandler.onUse`); the next postbox placed within reach
//! (`packagePortRange`, no "can't reach down" for a postbox) joins it with its address.
//!
//! While a train stands at a station (on arrival and every 21 ticks, `runMailTransfer`), each
//! carriage takes the packages of the station's postboxes that are not for that postbox's
//! address, and gives each package it holds to the first postbox whose address takes it. A
//! postbox not loaded is reached through its offline buffer (`offlineBuffer`, `primed`), which
//! fills it again when it loads (`restoreOfflineBuffer`) and follows what it holds while loaded
//! (`saveOfflineBuffer`). The joins are kept as the overworld's
//! `SavedData` (`world_data`).
//!
//! The schedule's package instructions find their stations here (`package_stations`):
//! `DeliverPackagesInstruction` the stations with a postbox for a package aboard,
//! `FetchPackagesInstruction` the stations whose postboxes hold packages to send matching its
//! filter.

use super::{body, parcel, with};
use crate::glue::contraptions::{actors, mounted_items};
use crate::glue::server::ServerLevel;
use crate::glue::trains::trades::{self, Good};
use crate::glue::world::{level_id, with_world};
use crate::glue::world_data::WorldData;
use crate::platform::{Compound, ItemResource, ItemStack, PlayerRef, Registrar, ServerHost, Tag};
use create_engine::java_railway::Port;
use create_engine::kept::column;
use create_engine::network::Place;
use create_engine::package;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

const SLOTS: usize = create_engine::port::SLOTS;
/// A saved `News` that isn't one.
const NOT_COUNTED: i32 = -1;
/// The most memory a buffer of Create for Java's may take as it is read.
const MOST_OF_A_BUFFER: u64 = 1 << 26;
/// The most postboxes read of a station that lost its track.
const MOST_OF_A_STATION: usize = 1 << 10;

/// A postbox joined to a station: where, the address it took, its offline buffer and whether
/// that has news its block entity may not have saved.
#[derive(Clone, Debug)]
pub(super) struct StationPort {
    pub pos: [i32; 3],
    pub address: String,
    pub buffer: Vec<Option<ItemStack>>,
    pub primed: bool,
    /// How many times it got news while its block entity was away; that keeps the last it took
    /// (`Port::news`). None from a version that didn't count.
    pub news: Option<i32>,
    /// The last trade with a train its buffer has the postbox's half of (`trades::mail`), while
    /// that is news.
    pub traded: i64,
    taken: Option<Taken>,
}

/// News a postbox took. The file has it as news, as it was then, until the postbox's column is on
/// disk: one from before takes it again.
#[derive(Clone, Debug)]
struct Taken {
    buffer: Vec<Option<ItemStack>>,
    news: Option<i32>,
    traded: i64,
    /// Whether a save began since, and those that ended.
    saves: (bool, u8),
}

impl StationPort {
    /// What its buffer has for it, as news.
    fn news(&self) -> Taken {
        Taken {
            buffer: self.buffer.clone(),
            news: self.news,
            traded: self.traded,
            saves: (false, 0),
        }
    }
}

/// A station by level and position.
type At = (usize, [i32; 3]);

/// A train's station last tick and the ticks since its last transfer.
type Standing = ([i32; 3], u32);

thread_local! {
    static PORTS: RefCell<HashMap<At, Vec<StationPort>>> = RefCell::new(HashMap::new());
    /// Each train's station last tick and the ticks since its last transfer.
    static AT: RefCell<HashMap<(usize, u32), Standing>> = RefCell::new(HashMap::new());
    /// The postboxes traded with in this tick, until their level's own tick shows it.
    static TRADED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// The last trade each postbox has by the file as the world opened.
    static READ: RefCell<HashMap<(usize, [i32; 3]), i64>> = RefCell::new(HashMap::new());
    static LOADED: Cell<bool> = const { Cell::new(false) };
    static DIRTY: Cell<bool> = const { Cell::new(false) };
}

static SAVED: WorldData = WorldData::new("create:station_ports", "station_ports.nbt");

pub(in crate::glue) fn register(r: &mut dyn Registrar) {
    SAVED.register(r);
}

pub(super) fn reset() {
    PORTS.with_borrow_mut(HashMap::clear);
    AT.with_borrow_mut(HashMap::clear);
    TRADED.with_borrow_mut(Vec::clear);
    READ.with_borrow_mut(HashMap::clear);
    LOADED.set(false);
    DIRTY.set(false);
}

/// `flushSettings` for a postbox placed at `pos` by `player`, who chose station `s`: joined to
/// it when it is in reach (`validateDiff` for a postbox: within `packagePortRange` of the placed
/// block's bottom centre), else why not.
pub(super) fn placed(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3], s: [i32; 3]) {
    let source = [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]),
        f64::from(pos[2]) + 0.5,
    ];
    let target = s.map(|v| f64::from(v) + 0.5);
    let d: f64 = (0..3).map(|i| (target[i] - source[i]).powi(2)).sum();
    if d.sqrt() > 5.0 {
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some("#ff7171".to_owned());
        let _ = player.action_bar(
            lv.host,
            crate::platform::Text::translate("create.package_port.too_far", Vec::new())
                .with_style(style),
        );
        return;
    }
    let dim = lv.dim;
    with(dim, |pk| {
        if let Some(p) = pk.ports.get_mut(&pos) {
            p.station = Some(s);
        }
    });
    super::mark_unsaved(dim, &[pos]);
    attach(dim, pos);
}

/// `StationBlockEntity.attachPackagePort` for the postbox at `pos` (loaded, with a station): a
/// new join takes its address; an old one fills it from its offline buffer if that has news.
pub(super) fn attach(dim: usize, pos: [i32; 3]) {
    let Some((station, address, took)) = with(dim, |pk| {
        let p = pk.ports.get(&pos)?;
        Some((p.station?, p.filter.clone(), p.news))
    }) else {
        return;
    };
    let restore = PORTS.with_borrow_mut(|m| {
        let list = m.entry((dim, station)).or_default();
        match list.iter_mut().find(|p| p.pos == pos) {
            None => {
                list.push(StationPort {
                    pos,
                    address,
                    buffer: vec![None; SLOTS],
                    primed: false,
                    news: Some(took),
                    traded: 0,
                    taken: None,
                });
                None
            }
            // Its column can be on disk with what it took and this file not, as the game dies.
            Some(p) => {
                let new = p.primed && p.news.is_none_or(|n| n > took);
                let news = p.news.map_or(took + i32::from(new), |n| n.max(took));
                (p.primed, p.news) = (false, Some(news));
                if new {
                    p.taken = Some(p.news());
                }
                new.then(|| (p.buffer.clone(), news, p.traded))
            }
        }
    });
    DIRTY.set(true);
    if let Some((buffer, news, traded)) = restore {
        with(dim, |pk| {
            if let Some(port) = pk.ports.get_mut(&pos) {
                port.news = news;
                for (slot, s) in port.items.iter_mut().zip(buffer) {
                    *slot = s.map(parcel);
                }
                pk.touch(pos);
                pk.wake(pos);
            }
        });
        super::mark_unsaved(dim, &[pos]);
        if traded != 0 {
            crate::glue::contraptions::log::names(dim, column(pos), traded);
        }
    }
}

/// `filterChanged`: the postbox at `pos` (joined to a station) joins it again with its address
/// now (`deregister`, `register`: a new join, its offline buffer empty).
pub(super) fn filter_changed(dim: usize, pos: [i32; 3]) {
    let Some((station, filter)) = with(dim, |pk| {
        pk.ports
            .get(&pos)
            .and_then(|p| Some((p.station?, p.filter.clone())))
    }) else {
        return;
    };
    let same = PORTS.with_borrow(|m| {
        m.get(&(dim, station))
            .and_then(|l| l.iter().find(|p| p.pos == pos))
            .is_some_and(|p| p.address == filter)
    });
    if same {
        return;
    }
    let old = PORTS.with_borrow(|m| {
        let list = m.get(&(dim, station))?;
        let old = list.iter().find(|p| p.pos == pos)?;
        Some((old.traded, old.taken.clone()))
    });
    detach(dim, pos);
    attach(dim, pos);
    PORTS.with_borrow_mut(|m| {
        let mut list = m.get_mut(&(dim, station)).into_iter().flatten();
        if let Some((p, old)) = list.find(|p| p.pos == pos).zip(old) {
            (p.traded, p.taken) = old;
        }
    });
}

/// `removePackagePort`: the postbox at `pos` went.
pub(super) fn detach(dim: usize, pos: [i32; 3]) {
    PORTS.with_borrow_mut(|m| {
        for (k, list) in m.iter_mut() {
            if k.0 == dim {
                list.retain(|p| p.pos != pos);
            }
        }
        m.retain(|_, l| !l.is_empty());
    });
    DIRTY.set(true);
}

#[cfg(test)]
pub(in crate::glue) fn joined(dim: usize, station: [i32; 3]) -> Vec<[i32; 3]> {
    PORTS.with_borrow(|m| {
        m.get(&(dim, station))
            .into_iter()
            .flatten()
            .map(|p| p.pos)
            .collect()
    })
}

/// `saveOfflineBuffer`: the postbox at `pos` holds `items` now.
pub(super) fn save_buffer(dim: usize, pos: [i32; 3], items: &[Option<ItemStack>]) {
    PORTS.with_borrow_mut(|m| {
        for (k, list) in m.iter_mut() {
            if k.0 != dim {
                continue;
            }
            for p in list.iter_mut().filter(|p| p.pos == pos) {
                if p.buffer != items {
                    p.buffer = items.to_vec();
                    DIRTY.set(true);
                }
            }
        }
    });
}

/// A postbox's slots: its own while it is loaded, else its offline buffer.
fn slots_of(dim: usize, port: &StationPort) -> (Vec<Option<ItemStack>>, bool) {
    let loaded = with(dim, |pk| {
        pk.ports.get(&port.pos).map(|p| {
            p.items
                .iter()
                .map(|s| s.as_ref().map(|b| b.stack.clone()))
                .collect()
        })
    });
    match loaded {
        Some(items) => (items, true),
        None => (port.buffer.clone(), false),
    }
}

/// Writes a postbox's slots back: into it while loaded, else into its buffer (primed).
fn put_slots(
    dim: usize,
    station: [i32; 3],
    pos: [i32; 3],
    items: Vec<Option<ItemStack>>,
    loaded: bool,
) {
    let news = PORTS.with_borrow_mut(|m| {
        let p = m.get_mut(&(dim, station))?;
        let p = p.iter_mut().find(|p| p.pos == pos)?;
        p.buffer.clone_from(&items);
        p.primed = true;
        p.news = p.news.map(|n| n.wrapping_add(1));
        p.news
    });
    if loaded {
        with(dim, |pk| {
            if let Some(port) = pk.ports.get_mut(&pos) {
                port.news = news.unwrap_or(port.news);
                for (slot, s) in port.items.iter_mut().zip(items) {
                    *slot = s.map(parcel);
                }
                pk.touch(pos);
                pk.wake(pos);
            }
        });
        super::mark_unsaved(dim, &[pos]);
    }
    DIRTY.set(true);
}

fn is_package(lv: &ServerLevel<'_>, s: &ItemStack) -> bool {
    package::is_package(&body::item_id(&*lv.host, s))
}

/// `insertItemStacked` into `slots` (one package a slot here: packages don't stack): what is
/// left.
fn insert_stacked(slots: &mut [Option<ItemStack>], stack: ItemStack) -> Option<ItemStack> {
    let Some(empty) = slots.iter_mut().find(|s| s.is_none()) else {
        return Some(stack);
    };
    *empty = Some(stack);
    None
}

/// `GlobalStation.runMailTransfer` for the train `train` (its `cars`) at `station`: each
/// carriage takes the postboxes' packages not for them, then gives its packages to the first
/// postbox whose address takes each. The postbox at a loaded place puts out its particles.
fn mail_transfer(lv: &mut ServerLevel<'_>, station: [i32; 3], train: u32, cars: usize) {
    let dim = lv.dim;
    let Some(ports) = PORTS.with_borrow(|m| m.get(&(dim, station)).cloned()) else {
        return;
    };
    let mut touched: Vec<[i32; 3]> = Vec::new();
    for car in 0..cars {
        let key = crate::glue::trains::cargo_key(train, car);
        let mut storage = actors::carried_storage(dim, key).unwrap_or_default();
        let shared = mounted_items::carried(dim, key);
        if shared.is_empty() && !storage.iter().any(|(_, s)| s.exposed()) {
            continue;
        }
        let before = storage.clone();
        let mut traded = Traded::new();
        // Import from the station.
        for port in &ports {
            // Its slots as they are now (an earlier carriage may have traded).
            let now = PORTS.with_borrow(|m| {
                m.get(&(dim, station))
                    .and_then(|l| l.iter().find(|p| p.pos == port.pos).cloned())
            });
            let Some(now) = now else { continue };
            let (mut slots, loaded) = slots_of(dim, &now);
            let mut changed = false;
            let mut got = Vec::new();
            for slot in slots.iter_mut() {
                let Some(stack) = slot.clone() else { continue };
                if !is_package(lv, &stack)
                    || package::match_address(&body::address(&stack), &port.address)
                {
                    continue;
                }
                let mut left = Some(stack.clone());
                let mut kept = true;
                for (_, s) in storage.iter_mut().filter(|(_, s)| actors::takes_any(s)) {
                    let endless = s.endless();
                    if let Some(free) = s.iter_mut().find(|x| x.is_none()) {
                        let put = left.take();
                        kept = !endless;
                        if !endless {
                            *free = put;
                        }
                        break;
                    }
                }
                if let Some(stack) = left.take() {
                    left = mounted_items::insert(&mut *lv.host, &shared, stack);
                }
                if left.as_ref() != Some(&stack) {
                    let count = stack.count() - left.as_ref().map_or(0, ItemStack::count);
                    if kept {
                        got.extend(good(lv, &stack).map(|g| (g, i64::from(count))));
                    }
                    *slot = left;
                    changed = true;
                }
            }
            if changed {
                put_slots(dim, station, port.pos, slots, loaded);
                traded.push((port.pos, loaded, got));
                if loaded {
                    touched.push(port.pos);
                }
            }
        }
        // Export to the station.
        for (_, s) in storage.iter_mut().filter(|(_, s)| s.exposed()) {
            let endless = s.endless();
            for slot in s.iter_mut() {
                let Some(stack) = slot.clone() else { continue };
                if !is_package(lv, &stack) {
                    continue;
                }
                let to = give(dim, station, &ports, &stack, &mut touched);
                if let Some((pos, loaded)) = to.filter(|_| !endless) {
                    *slot = None;
                    let gave = good(lv, &stack).map(|g| (g, -i64::from(stack.count())));
                    traded.push((pos, loaded, gave.into_iter().collect()));
                }
            }
        }
        if storage != before {
            actors::set_carried_storage(dim, key, storage);
            actors::depots_changed(dim, key, &before);
        }
        for handler in &shared {
            use crate::platform::ResourceHandler as _;
            for index in 0..handler.size(&mut *lv.host) {
                let gave = give_shared(lv, station, &ports, handler, index, &mut touched);
                traded.extend(gave);
            }
        }
        for (pos, loaded, goods) in traded {
            let Some(id) = trades::mail(dim, key, pos, loaded, goods) else {
                continue;
            };
            PORTS.with_borrow_mut(|m| {
                let ports = m.get_mut(&(dim, station)).into_iter().flatten();
                ports.filter(|p| p.pos == pos).for_each(|p| p.traded = id);
            });
        }
    }
    touched.sort_unstable();
    touched.dedup();
    TRADED.with_borrow_mut(|t| t.extend(touched.into_iter().map(|pos| (dim, pos))));
}

/// What a carriage got from the postbox at a place, or gave it, and whether that is loaded.
type Traded = Vec<([i32; 3], bool, Vec<(Good, i64)>)>;

fn good(lv: &ServerLevel<'_>, stack: &ItemStack) -> Option<Good> {
    Good::item(&*lv.host, &ItemResource::of(stack))
}

/// `stack`, a package of a carriage at `station`, put into the first of `ports` whose address
/// takes it and which has room: that, and whether it is loaded.
fn give(
    dim: usize,
    station: [i32; 3],
    ports: &[StationPort],
    stack: &ItemStack,
    touched: &mut Vec<[i32; 3]>,
) -> Option<([i32; 3], bool)> {
    let (pos, slots, loaded) = room(dim, station, ports, stack)?;
    put_slots(dim, station, pos, slots, loaded);
    if loaded {
        touched.push(pos);
    }
    Some((pos, loaded))
}

/// The postbox [`give`] puts `stack` into, its slots with it and whether it is loaded.
fn room(
    dim: usize,
    station: [i32; 3],
    ports: &[StationPort],
    stack: &ItemStack,
) -> Option<([i32; 3], Vec<Option<ItemStack>>, bool)> {
    let address = body::address(stack);
    for port in ports {
        if !package::match_address(&address, &port.address) {
            continue;
        }
        // Its slots as they are now (an earlier package may have gone in).
        let now = PORTS.with_borrow(|m| {
            m.get(&(dim, station))
                .and_then(|l| l.iter().find(|p| p.pos == port.pos).cloned())
        });
        let Some(now) = now else { continue };
        let (mut slots, loaded) = slots_of(dim, &now);
        if insert_stacked(&mut slots, stack.clone()).is_some() {
            continue;
        }
        return Some((port.pos, slots, loaded));
    }
    None
}

/// [`give`] for the packages of slot `index` of a storage an addon keeps, one at a time: each
/// leaves it only with a postbox to go to, which gets it once it has left.
fn give_shared(
    lv: &mut ServerLevel<'_>,
    station: [i32; 3],
    ports: &[StationPort],
    handler: &mounted_items::Carried,
    index: usize,
    touched: &mut Vec<[i32; 3]>,
) -> Traded {
    let mut gave = Traded::new();
    use crate::platform::{HostTransaction as _, ResourceHandler as _};
    let Some(resource) = handler.resource(&mut *lv.host, index) else {
        return gave;
    };
    let amount = handler.amount(&mut *lv.host, index);
    let Some(stack) = resource.to_stack(1).filter(|_| amount > 0) else {
        return gave;
    };
    if !is_package(lv, &stack) {
        return gave;
    }
    let dim = lv.dim;
    for _ in 0..amount {
        if room(dim, station, ports, &stack).is_none() {
            return gave;
        }
        let took = lv.host.transaction(|host, tx| {
            match handler.extract_at(host, tx, index, &resource, 1) {
                Ok(1) => Ok(()),
                _ => Err(()),
            }
        });
        if took.is_err() {
            return gave;
        }
        let Some((pos, loaded)) = give(dim, station, ports, &stack, touched) else {
            return gave;
        };
        let one = good(lv, &stack).map(|g| (g, -1));
        gave.push((pos, loaded, one.into_iter().collect()));
    }
    gave
}

/// `PostboxBlockEntity.spawnParticles`: a few happy villager sparks over it.
fn spawn_particles(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(&key) = super::HAPPY.get() else {
        return;
    };
    let options = crate::platform::ParticleOptions::simple(key);
    let at = [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 0.5,
        f64::from(pos[2]) + 0.5,
    ];
    let _ = lv
        .level
        .send_particles(&mut *lv.host, &options, None, at, [0.3; 3], 0.0, 5);
}

/// Reads the joins once, as the world opens: before the postboxes' columns load, which take what
/// was delivered meanwhile (`attach`).
fn open(lv: &mut ServerLevel<'_>) {
    if lv.dimension == "minecraft:overworld" && !LOADED.get() {
        LOADED.set(load(lv));
    }
}

/// The overworld's turn, in every level: each train standing at a station with postboxes trades
/// with them on arrival and every 21 ticks after (`ticksSinceLastMailTransfer > 20`).
fn trade(overworld: &mut ServerLevel<'_>) {
    TRADED.with_borrow_mut(Vec::clear);
    if PORTS.with_borrow(HashMap::is_empty) {
        return;
    }
    for dim in 0..with_world(|w| w.dims.len()).unwrap_or(0) {
        if let Some(id) = level_id(dim)
            && let Some(mut lv) = ServerLevel::new(&mut *overworld.host, &id)
        {
            trade_in(&mut lv);
        }
    }
}

pub(super) fn idle_tick(lv: &mut ServerLevel<'_>) {
    if lv.dim == 0 {
        open(lv);
        trade(lv);
    }
}

/// The level's tick: every second the loaded postboxes' buffers follow them.
pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    idle_tick(lv);
    let traded = TRADED.with_borrow_mut(|t| {
        let mine: Vec<_> = t.iter().filter(|t| t.0 == dim).map(|t| t.1).collect();
        t.retain(|t| t.0 != dim);
        mine
    });
    for pos in traded {
        spawn_particles(lv, pos);
    }
    settle(dim);
    if lv.game_time() % 20 == 0 && PORTS.with_borrow(|m| m.keys().any(|k| k.0 == dim)) {
        let loaded: Vec<([i32; 3], Vec<Option<ItemStack>>)> = PORTS.with_borrow(|m| {
            m.iter()
                .filter(|(k, _)| k.0 == dim)
                .flat_map(|(_, l)| l.iter().map(|p| p.pos))
                .filter_map(|pos| {
                    with(dim, |pk| {
                        let port = pk.ports.get(&pos)?;
                        Some((
                            pos,
                            port.items
                                .iter()
                                .map(|s| s.as_ref().map(|b| b.stack.clone()))
                                .collect(),
                        ))
                    })
                })
                .collect()
        });
        for (pos, items) in loaded {
            save_buffer(dim, pos, &items);
        }
    }
}

/// The level ticks, so its loaded postboxes are saved with their columns: their buffers have no
/// news for them.
fn settle(dim: usize) {
    let primed: Vec<At> = PORTS.with_borrow(|m| {
        m.iter()
            .filter(|(k, _)| k.0 == dim)
            .flat_map(|(_, l)| l.iter().filter(|p| p.primed).map(|p| (dim, p.pos)))
            .collect()
    });
    for (dim, pos) in primed {
        if !with(dim, |pk| pk.ports.contains_key(&pos)) {
            continue;
        }
        PORTS.with_borrow_mut(|m| {
            for (_, l) in m.iter_mut().filter(|(k, _)| k.0 == dim) {
                for p in l.iter_mut().filter(|p| p.pos == pos) {
                    p.primed = false;
                }
            }
        });
        DIRTY.set(true);
    }
}

fn trade_in(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if PORTS.with_borrow(|m| m.keys().any(|k| k.0 == dim)) {
        let standing: Vec<(u32, usize, [i32; 3])> = with_world(|w| {
            w.railway
                .homed_in(dim)
                .filter_map(|t| {
                    // `GlobalStation.runMailTransfer` trades with `getPresentTrain` only.
                    let station = t.train.at_station?;
                    (w.railway.present_train(station)?.id == t.id).then_some((
                        t.id,
                        t.cars.len(),
                        station.pos,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
        AT.with_borrow_mut(|a| {
            a.retain(|k, _| k.0 != dim || standing.iter().any(|s| s.0 == k.1));
        });
        for (train, cars, station) in standing {
            let due = AT.with_borrow_mut(|a| {
                let e = a.entry((dim, train)).or_insert((station, u32::MAX));
                if e.0 != station || e.1 == u32::MAX {
                    // `arriveAt`.
                    *e = (station, 0);
                    return true;
                }
                e.1 += 1;
                if e.1 > 20 {
                    e.1 = 0;
                    return true;
                }
                false
            });
            if due {
                mail_transfer(lv, station, train, cars);
            }
        }
    }
}

/// The joins are written when they changed, as the server starts a world save.
pub(in crate::glue) fn world_save_start(lv: &mut ServerLevel<'_>) {
    open(lv);
    if LOADED.get() && DIRTY.get() {
        save(lv);
    }
    taken(|t| t.saves.0 = true);
}

/// `f` on what postboxes took that their columns may not have on disk.
fn taken(mut f: impl FnMut(&mut Taken)) {
    PORTS.with_borrow_mut(|m| {
        let ports = m.values_mut().flatten().filter(|p| !p.primed);
        ports.filter_map(|p| p.taken.as_mut()).for_each(&mut f);
    });
}

/// A world save ended, `flushed` when all of it is on the disk.
pub(super) fn world_saved(flushed: bool) {
    taken(|t| t.saves.1 += u8::from(t.saves.0));
    PORTS.with_borrow_mut(|m| {
        for p in m.values_mut().flatten().filter(|p| !p.primed) {
            let done = |t: &mut Taken| t.saves.1 > u8::from(!flushed);
            if p.taken.take_if(done).is_some() {
                DIRTY.set(true);
            }
        }
    });
}

/// The last trade with a train that the postbox at `pos` has, or gets as it comes, by the file as
/// the world opened. None before that was read.
pub(in crate::glue) fn on_disk(dim: usize, pos: [i32; 3]) -> Option<i64> {
    let here = |r: &HashMap<_, i64>| r.get(&(dim, pos)).copied().unwrap_or(0);
    LOADED.get().then(|| READ.with_borrow(here))
}

/// The stations a package instruction may go to (`DeliverPackagesInstruction.start`,
/// `FetchPackagesInstruction.start`): for a delivery (`fetch` None), those with a postbox whose
/// address takes a package in `aboard`; for a retrieval, those whose postboxes hold a package to
/// send (not for the postbox's own address) whose address matches the filter (blank: any). In
/// every level: a train's track goes on through portals.
pub(crate) fn package_stations(
    lv: &ServerLevel<'_>,
    fetch: Option<&str>,
    aboard: &[ItemStack],
) -> Vec<Place> {
    let ports: Vec<(Place, StationPort)> = PORTS.with_borrow(|m| {
        m.iter()
            .flat_map(|(&(dim, pos), l)| l.iter().map(move |p| (Place { dim, pos }, p.clone())))
            .collect()
    });
    let stations: Vec<Place> =
        with_world(|w| w.railway.stations.keys().copied().collect()).unwrap_or_default();
    let mut out: Vec<Place> = Vec::new();
    for (station, port) in ports {
        if !stations.contains(&station) || out.contains(&station) {
            continue;
        }
        let found = match fetch {
            None => aboard.iter().any(|s| {
                is_package(lv, s) && package::match_address(&body::address(s), &port.address)
            }),
            Some(filter) => {
                let filter = if filter.trim().is_empty() {
                    "*"
                } else {
                    filter
                };
                slots_of(station.dim, &port).0.iter().flatten().any(|s| {
                    let address = body::address(s);
                    is_package(lv, s)
                        && !package::match_address(&address, &port.address)
                        && create_engine::schedule::station_matches(filter, &address)
                })
            }
        };
        if found {
            out.push(station);
        }
    }
    out
}

fn stack_tag(lv: &ServerLevel<'_>, s: &ItemStack) -> Option<Tag> {
    s.to_nbt(&*lv.host).map(Tag::Compound)
}

fn save(lv: &ServerLevel<'_>) -> bool {
    let waiting: Vec<_> = PORTS.with_borrow_mut(|m| {
        let mut waiting = Vec::new();
        for ((dim, _), list) in m.iter_mut() {
            for p in list.iter_mut() {
                if p.primed {
                    p.taken = Some(p.news());
                }
                waiting.extend(p.taken.is_some().then_some((*dim, p.pos)));
            }
        }
        waiting
    });
    trades::mail_written(waiting);
    let list: Vec<Tag> = PORTS.with_borrow(|m| {
        m.iter()
            .flat_map(|(k, l)| l.iter().map(move |p| (k, p)))
            .map(|((dim, station), p)| {
                let now = p.news();
                let of = p.taken.as_ref().unwrap_or(&now);
                let items: Vec<Tag> = of
                    .buffer
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let Tag::Compound(mut c) = stack_tag(lv, s.as_ref()?)? else {
                            return None;
                        };
                        c.insert("Slot".into(), Tag::Int(i as i32));
                        Some(Tag::Compound(c))
                    })
                    .collect();
                let level = crate::glue::world::level_id(*dim).unwrap_or_default();
                Tag::compound([
                    ("Level", Tag::String(level.as_str().into())),
                    ("Station", Tag::IntArray(station.to_vec())),
                    ("Pos", Tag::IntArray(p.pos.to_vec())),
                    ("Address", Tag::String(p.address.as_str().into())),
                    ("Primed", Tag::Byte(p.taken.is_some().into())),
                    ("OfflineBuffer", Tag::List(items)),
                    ("News", Tag::Int(of.news.unwrap_or(NOT_COUNTED))),
                    ("Traded", Tag::Long(of.traded)),
                ])
            })
            .collect()
    });
    let data = Compound::from([("Ports".into(), Tag::List(list))]);
    let saved = SAVED.save(&*lv.host, data);
    if saved {
        DIRTY.set(false);
    }
    saved
}

/// The postboxes Create for Java kept with its stations (`GlobalStation.connectedPorts`), as
/// [`save`] has them. The railway tells of a file that can't be read.
fn javas_ports(host: &dyn ServerHost) -> Option<Compound> {
    let (_, railway) = crate::glue::world_data::javas_railway(host)?;
    let (_, railway) = railway.ok()?;
    if railway.too_large > 0 {
        log::warn!(
            "create: what waited for {} postboxes of Create for Java's railway is too large and left out",
            railway.too_large
        );
    }
    let mut list = Vec::new();
    let port = |level: &str, station: [i32; 3], p: &Port| {
        let (buffer, _) = Tag::from_network_bytes(&p.buffer, Some(MOST_OF_A_BUFFER)).ok()?;
        Some(javas_port(host, level, station, p, &buffer))
    };
    for s in &railway.stations {
        let Some(level) = railway.level(s) else {
            continue;
        };
        list.extend(s.ports.iter().filter_map(|p| port(level, s.pos, p)));
    }
    Some(Compound::from([("Ports".into(), Tag::List(list))]))
}

fn javas_port(
    host: &dyn ServerHost,
    level: &str,
    station: [i32; 3],
    port: &Port,
    buffer: &Tag,
) -> Tag {
    let buffer = crate::glue::schematics::javas_buffer(host, buffer);
    Tag::compound([
        ("Level", Tag::String(level.into())),
        ("Station", Tag::IntArray(station.to_vec())),
        ("Pos", Tag::IntArray(port.pos.to_vec())),
        ("Address", Tag::String(port.address.as_str().into())),
        ("Primed", Tag::Byte(i8::from(port.primed))),
        ("OfflineBuffer", buffer),
        ("News", Tag::Int(i32::from(port.primed))),
    ])
}

/// The postboxes in `point`, what the block of the station at `station` kept of it as its track
/// broke. One joined here already is as it is.
pub(in crate::glue) fn migrated(lv: &mut ServerLevel<'_>, station: [i32; 3], point: &Compound) {
    let Some(Tag::List(ports)) = point.get(&"Ports".into()) else {
        return;
    };
    let host = &*lv.host;
    let (mut list, mut came) = (Vec::new(), Vec::new());
    for t in ports.iter().take(MOST_OF_A_STATION) {
        let Tag::Compound(c) = t else { continue };
        let pos = c
            .get(&"Pos".into())
            .map(crate::glue::schematics::body::to_engine);
        let Some(pos) = pos.and_then(|p| create_engine::schematic_java::place(&p)) else {
            continue;
        };
        let joined = PORTS.with_borrow(|m| {
            let list = m.get(&(lv.dim, station)).into_iter().flatten();
            // One that came with its column just before joined with nothing yet.
            list.into_iter()
                .any(|p| p.pos == pos && (p.primed || p.news != Some(0)))
        });
        let Some(buffer) = c.get(&"OfflineBuffer".into()).filter(|_| !joined) else {
            continue;
        };
        let port = Port {
            pos,
            address: match c.get(&"Address".into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            },
            primed: matches!(c.get(&"Primed".into()), Some(Tag::Byte(1))),
            buffer: Vec::new(),
        };
        list.push(javas_port(host, lv.dimension, station, &port, buffer));
        came.push(pos);
    }
    if !list.is_empty() {
        take_in(host, &list);
        DIRTY.set(true);
    }
    for pos in came {
        attach(lv.dim, pos);
    }
}

/// Writes the joins before the world is saved. What a postbox took since the last save stays news
/// there, as its column may not be on disk. False when they weren't written.
pub(in crate::glue) fn save_now(lv: &ServerLevel<'_>) -> bool {
    LOADED.get() && (!DIRTY.get() || save(lv))
}

/// False while the joins can't be read.
fn load(lv: &mut ServerLevel<'_>) -> bool {
    let data = match SAVED.load(lv) {
        Some(Some(data)) => data,
        Some(None) => match javas_ports(&*lv.host) {
            Some(data) => {
                // The port's own file is what tells that Java's was read.
                DIRTY.set(true);
                data
            }
            None => return true,
        },
        None => return false,
    };
    if let Some(Tag::List(list)) = data.get(&"Ports".into()) {
        take_in(&*lv.host, list);
    }
    true
}

/// The postboxes in `list`, as [`save`] has them.
fn take_in(host: &dyn crate::platform::Host, list: &[Tag]) {
    let ints = |c: &Compound, k: &str| -> Option<[i32; 3]> {
        match c.get(&k.into()) {
            Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        }
    };
    PORTS.with_borrow_mut(|m| {
        for t in list {
            let Tag::Compound(c) = t else { continue };
            let level = match c.get(&"Level".into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => continue,
            };
            let Some(dim) = crate::glue::world::level_index(&level) else {
                continue;
            };
            let (Some(station), Some(pos)) = (ints(c, "Station"), ints(c, "Pos")) else {
                continue;
            };
            let mut buffer = vec![None; SLOTS];
            if let Some(Tag::List(items)) = c.get(&"OfflineBuffer".into()) {
                for i in items {
                    let Tag::Compound(i) = i else { continue };
                    let slot = match i.get(&"Slot".into()) {
                        Some(Tag::Int(v)) => *v as usize,
                        _ => continue,
                    };
                    if let (Some(b), Some(s)) = (buffer.get_mut(slot), ItemStack::from_nbt(host, i))
                    {
                        *b = Some(s);
                    }
                }
            }
            let entry = m.entry((dim, station)).or_default();
            entry.retain(|p| p.pos != pos);
            let primed = matches!(c.get(&"Primed".into()), Some(Tag::Byte(1)));
            let traded = match c.get(&"Traded".into()) {
                Some(Tag::Long(id)) if primed => *id,
                _ => 0,
            };
            crate::glue::contraptions::kept::known(traded);
            READ.with_borrow_mut(|r| r.insert((dim, pos), traded));
            entry.push(StationPort {
                pos,
                address: match c.get(&"Address".into()) {
                    Some(Tag::String(s)) => s.to_string_lossy(),
                    _ => String::new(),
                },
                buffer,
                primed,
                news: match c.get(&"News".into()) {
                    Some(Tag::Int(n)) if *n != NOT_COUNTED => Some(*n),
                    _ => None,
                },
                traded,
                taken: None,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::actors::{Stored, carried_storage, lend_storage};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    const STATION: [i32; 3] = [0, 64, 0];
    const POSTBOX: [i32; 3] = [2, 64, 0];

    #[test]
    fn mail_skips_a_carriage_s_dispensers_droppers_and_toolboxes() {
        isolated_assembly(
            "glue::packages::station_ports::tests::mail_skips_a_carriage_s_dispensers_droppers_and_toolboxes",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let mut outgoing = s.package();
                body::set_address(&mut outgoing, Some("elsewhere"));
                let mut home = s.package();
                body::set_address(&mut home, Some("home"));
                let key = crate::glue::trains::cargo_key(7, 0);
                let dispenser = |slots: Vec<Option<ItemStack>>| Stored {
                    slots,
                    internal: true,
                    ..Stored::default()
                };
                let port = |buffer| StationPort {
                    pos: POSTBOX,
                    address: "home".into(),
                    buffer,
                    primed: false,
                    news: Some(0),
                    traded: 0,
                    taken: None,
                };
                let postbox = || PORTS.with_borrow(|m| m[&(0, STATION)][0].buffer.clone());

                let mut held = vec![None; 9];
                held[0] = Some(home.clone());
                PORTS.with_borrow_mut(|m| {
                    m.insert((0, STATION), vec![port(vec![Some(outgoing.clone())])])
                });
                lend_storage(0, key, vec![([0, 1, 0], dispenser(held.clone()))]);
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(postbox(), vec![Some(outgoing.clone())]);
                assert_eq!(
                    carried_storage(0, key),
                    Some(vec![([0, 1, 0], dispenser(held.clone()))])
                );

                PORTS.with_borrow_mut(|m| {
                    m.insert((0, STATION), vec![port(vec![Some(outgoing.clone()), None])])
                });
                let barrel: Stored = vec![None; 27].into();
                let toolbox: Stored = vec![None; create_engine::toolbox::SLOTS].into();
                lend_storage(
                    0,
                    key,
                    vec![
                        ([0, 1, 0], dispenser(held.clone())),
                        ([2, 1, 0], toolbox.clone()),
                        ([1, 1, 0], barrel),
                    ],
                );
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(postbox(), vec![None, None]);
                let after = carried_storage(0, key).unwrap();
                assert_eq!(after[0].1, dispenser(held));
                assert_eq!(after[1].1, toolbox);
                assert_eq!(after[2].1.slots[0], Some(outgoing));
            },
        );
    }

    /// `runMailTransfer`: a package the first postbox has no room for goes to the next that takes
    /// its address, and stays on the train when none has room.
    /// `Train.graph` goes on through portals, and so does the look for a postbox.
    #[test]
    fn a_train_finds_the_postboxes_of_another_level() {
        isolated_assembly(
            "glue::packages::station_ports::tests::a_train_finds_the_postboxes_of_another_level",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let mut parcel = s.package();
                body::set_address(&mut parcel, Some("Nether 7"));
                let port = |address: &str, buffer| StationPort {
                    pos: POSTBOX,
                    address: address.into(),
                    buffer,
                    primed: false,
                    news: Some(0),
                    traded: 0,
                    taken: None,
                };
                let far = Place {
                    dim: 1,
                    pos: STATION,
                };
                PORTS.with_borrow_mut(|m| {
                    m.insert((0, STATION), vec![port("home", vec![Some(parcel.clone())])]);
                    m.insert((1, STATION), vec![port("Nether*", vec![None])]);
                });
                crate::glue::world::with_test_world(world, || {
                    with_world(|w| {
                        w.railway.add_station(Place { dim: 0, ..far });
                        w.railway.add_station(far);
                    });
                    let lv = s.level();
                    let parcels = [parcel];
                    assert_eq!(package_stations(&lv, None, &parcels), [far]);
                    let here = [Place { dim: 0, ..far }];
                    for (filter, found) in [
                        ("", &here[..]),
                        ("Nether ?", &here[..]),
                        ("{Nether,End} [1-7]", &here[..]),
                        ("Nether [1-6]", &[]),
                    ] {
                        assert_eq!(package_stations(&lv, Some(filter), &[]), found, "{filter}");
                    }
                });
            },
        );
    }

    #[test]
    fn mail_a_full_postbox_can_t_take_stays_on_the_train() {
        isolated_assembly(
            "glue::packages::station_ports::tests::mail_a_full_postbox_can_t_take_stays_on_the_train",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let mut home = s.package();
                body::set_address(&mut home, Some("home"));
                let key = crate::glue::trains::cargo_key(7, 0);
                let full = StationPort {
                    pos: POSTBOX,
                    address: "home".into(),
                    buffer: vec![Some(home.clone())],
                    primed: false,
                    news: Some(0),
                    traded: 0,
                    taken: None,
                };
                let free = StationPort {
                    pos: [4, 64, 0],
                    buffer: vec![None],
                    ..full.clone()
                };
                let postboxes = |ports: &[&StationPort]| {
                    let ports = ports.iter().map(|&p| p.clone()).collect();
                    PORTS.with_borrow_mut(|m| m.insert((0, STATION), ports));
                };
                let barrel: Stored = vec![Some(home.clone())].into();
                let carried = vec![([0, 1, 0], barrel)];

                postboxes(&[&full]);
                lend_storage(0, key, carried.clone());
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(carried_storage(0, key), Some(carried));
                let primed = |i: usize| PORTS.with_borrow(|m| m[&(0, STATION)][i].primed);
                assert!(!primed(0), "nothing came");

                postboxes(&[&full, &free]);
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(carried_storage(0, key).unwrap()[0].1.slots, [None]);
                let second = PORTS.with_borrow(|m| m[&(0, STATION)][1].buffer.clone());
                assert_eq!(second, [Some(home)]);
                assert!(!primed(0) && primed(1));
            },
        );
    }

    #[test]
    fn mail_goes_in_and_out_of_a_storage_an_addon_keeps() {
        use crate::glue::contraptions::mounted_items::tests as chest;
        chest::with_chest(
            "glue::packages::station_ports::tests::mail_goes_in_and_out_of_a_storage_an_addon_keeps",
            |s| {
                let addressed = |s: &TestServer, to| {
                    let mut package = s.package();
                    body::set_address(&mut package, Some(to));
                    package
                };
                let (away, home) = (addressed(s, "elsewhere"), addressed(s, "home"));
                chest::take_chest(s, crate::glue::trains::cargo_key(7, 0));
                let port = |buffer| StationPort {
                    pos: POSTBOX,
                    address: "home".into(),
                    buffer,
                    primed: false,
                    news: Some(0),
                    traded: 0,
                    taken: None,
                };
                let postbox = || PORTS.with_borrow(|m| m[&(0, STATION)][0].buffer.clone());

                // A full postbox gives its outgoing package and takes the carriage's.
                chest::fill([Some(home.clone()), None]);
                PORTS.with_borrow_mut(|m| {
                    m.insert((0, STATION), vec![port(vec![Some(away.clone())])])
                });
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(postbox(), vec![Some(home.clone())]);
                assert_eq!(chest::counts(1), [0, 1]);

                // With no room at either end, all stays.
                chest::fill([Some(home.clone()), Some(home.clone())]);
                PORTS.with_borrow_mut(|m| {
                    m.insert((0, STATION), vec![port(vec![Some(away.clone())])])
                });
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(postbox(), vec![Some(away)]);
                assert_eq!(chest::counts(1), [1, 1]);
            },
        );
    }

    /// A carriage with a depot, an addon's chest and then a creative crate too.
    #[test]
    fn mail_reaches_a_depot_a_crate_and_an_addons_chest() {
        use crate::glue::contraptions::mounted_items::tests as chest;
        chest::with_chest(
            "glue::packages::station_ports::tests::mail_reaches_a_depot_a_crate_and_an_addons_chest",
            |s| {
                let addressed = |s: &TestServer, to| {
                    let mut package = s.package();
                    body::set_address(&mut package, Some(to));
                    package
                };
                let (away, home) = (addressed(s, "elsewhere"), addressed(s, "home"));
                for (car, supplied) in [(0, false), (1, true)] {
                    let key = crate::glue::trains::cargo_key(7, car);
                    chest::place_chest(s, [5, 64, 5]);
                    chest::fill([Some(home.clone()), None]);
                    chest::take_with_depot(s, key, &home, supplied);
                    let port = StationPort {
                        pos: POSTBOX,
                        address: "home".into(),
                        buffer: vec![Some(away.clone()), None],
                        primed: false,
                        news: Some(0),
                        traded: 0,
                        taken: None,
                    };
                    PORTS.with_borrow_mut(|m| m.insert((0, STATION), vec![port]));
                    mail_transfer(&mut s.level(), STATION, 7, car + 1);
                    let postbox = PORTS.with_borrow(|m| m[&(0, STATION)][0].buffer.clone());
                    assert_eq!(postbox, vec![Some(home.clone()); 2]);
                    // The crate swallows what the depot has no room for.
                    assert_eq!(chest::counts(1), [0, u32::from(!supplied)]);
                    // Its supply is all the crate has.
                    let own = actors::own_stacks(0, key);
                    assert_eq!(own.len(), usize::from(supplied), "{own:?}");
                    assert!(actors::lent_back(0, key).is_empty());
                    let _ = actors::held_to_nbt(&s.level(), key);
                }
            },
        );
    }

    /// A slot of many packages gives them one by one; of a postbox's slot of many, those with no
    /// room aboard stay.
    #[test]
    fn mail_moves_each_package_once() {
        use crate::glue::contraptions::mounted_items::tests as chest;
        chest::with_chest(
            "glue::packages::station_ports::tests::mail_moves_each_package_once",
            |s| {
                let addressed = |s: &TestServer, to, n| {
                    let mut package = s.package();
                    body::set_address(&mut package, Some(to));
                    let _ = package.set_count(n);
                    package
                };
                let home = addressed(s, "home", 1);
                chest::take_chest(s, crate::glue::trains::cargo_key(7, 0));
                let port = |buffer| StationPort {
                    pos: POSTBOX,
                    address: "home".into(),
                    buffer,
                    primed: false,
                    news: Some(0),
                    traded: 0,
                    taken: None,
                };
                let postbox = || PORTS.with_borrow(|m| m[&(0, STATION)][0].buffer.clone());
                chest::fill([Some(addressed(s, "home", 5)), None]);
                PORTS.with_borrow_mut(|m| m.insert((0, STATION), vec![port(vec![None; 3])]));
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(postbox(), vec![Some(home); 3]);
                assert_eq!(chest::counts(1), [2, 0]);

                let coal = s.stack("minecraft:coal", 64);
                chest::fill([Some(addressed(s, "away", 62)), Some(coal)]);
                let sent = vec![Some(addressed(s, "away", 5)), None, None];
                PORTS.with_borrow_mut(|m| m.insert((0, STATION), vec![port(sent)]));
                mail_transfer(&mut s.level(), STATION, 7, 1);
                assert_eq!(postbox()[0], Some(addressed(s, "away", 3)));
                assert_eq!(chest::counts(1), [64, 64]);
            },
        );
    }

    /// The game can die with a postbox's column on disk and its station's file not.
    #[test]
    fn a_postbox_takes_its_station_s_news_once() {
        isolated_assembly(
            "glue::packages::station_ports::tests::a_postbox_takes_its_station_s_news_once",
            || {
                let (s, _world) = TestServer::with_carts(&[], |_| {});
                let package = s.package();
                let put = |news| {
                    let mut buffer = vec![None; SLOTS];
                    buffer[0] = Some(package.clone());
                    let port = StationPort {
                        pos: POSTBOX,
                        address: String::new(),
                        buffer,
                        primed: true,
                        news,
                        traded: 0,
                        taken: None,
                    };
                    PORTS.with_borrow_mut(|m| m.insert((0, STATION), vec![port]));
                };
                let comes = || {
                    attach(0, POSTBOX);
                    with(0, |pk| {
                        let port = pk.port(POSTBOX, false);
                        (port.items[0].take().is_some(), port.news)
                    })
                };
                with(0, |pk| pk.port(POSTBOX, false).station = Some(STATION));
                put(Some(1));
                assert_eq!(comes(), (true, 1));
                put(Some(1));
                assert_eq!(comes(), (false, 1), "it was taken out since");
                with(0, |pk| pk.port(POSTBOX, false).news = 0);
                put(Some(1));
                assert_eq!(comes(), (true, 1), "its column wasn't saved");
                put_slots(0, STATION, POSTBOX, vec![Some(package.clone())], false);
                assert_eq!(comes(), (true, 2));
                put(None);
                assert_eq!(comes(), (true, 3), "from a version that didn't count");
            },
        );
    }

    /// Its station's copy of what a postbox holds (`offlineBuffer`) goes with the postbox: a
    /// train standing there while it rides takes nothing.
    #[test]
    fn a_postbox_taken_leaves_no_copy_at_its_station() {
        use crate::glue::subsystem::Subsystem as _;
        use create_engine::Block;
        use create_engine::contraption::Transform;
        isolated_assembly(
            "glue::packages::station_ports::tests::a_postbox_taken_leaves_no_copy_at_its_station",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                crate::glue::world::with_test_world(world, || {
                    let package = s.package();
                    with(0, |pk| {
                        let port = pk.port(POSTBOX, false);
                        port.items[0] = Some(parcel(package.clone()));
                        port.station = Some(STATION);
                    });
                    attach(0, POSTBOX);
                    save_buffer(0, POSTBOX, &[Some(package)]);
                    let mut data = Compound::new();
                    let (packages, block) = (super::super::Packages, Block::WhitePostbox);
                    packages.carry_out(&mut s.level(), POSTBOX, block, &mut data);
                    assert!(PORTS.with_borrow(HashMap::is_empty));
                    packages.carry_in(&mut s.level(), POSTBOX, block, &data, Transform::NONE);
                    let joined = PORTS.with_borrow(|m| m[&(0, STATION)].clone());
                    assert_eq!(joined.len(), 1);
                    assert!(!joined[0].primed && joined[0].buffer.iter().all(Option::is_none));
                    let held = with(0, |pk| pk.ports[&POSTBOX].items.iter().flatten().count());
                    assert_eq!(held, 1);
                });
            },
        );
    }

    #[test]
    fn two_carriages_trade_once_at_a_postbox_that_is_not_loaded() {
        isolated_assembly(
            "glue::packages::station_ports::tests::two_carriages_trade_once_at_a_postbox_that_is_not_loaded",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let mut home = s.package();
                    body::set_address(&mut home, Some("home"));
                    let mut away = s.package();
                    body::set_address(&mut away, Some("away"));
                    let train = 77;
                    for (car, first) in [(0, Some(home.clone())), (1, None)] {
                        lend_storage(
                            0,
                            crate::glue::trains::cargo_key(train, car),
                            vec![([1, 1, 0], vec![first, None, None].into())],
                        );
                    }
                    let mut buffer = vec![None; SLOTS];
                    buffer[0] = Some(away.clone());
                    PORTS.with_borrow_mut(|m| {
                        let port = StationPort {
                            pos: POSTBOX,
                            address: "home".into(),
                            buffer,
                            primed: false,
                            news: Some(0),
                            traded: 0,
                            taken: None,
                        };
                        m.insert((0, STATION), vec![port])
                    });
                    mail_transfer(&mut s.level(), STATION, train, 2);
                    let mut held = Vec::new();
                    for car in 0..2 {
                        let key = crate::glue::trains::cargo_key(train, car);
                        for (_, s) in crate::glue::contraptions::actors::lent_back(0, key) {
                            for k in s.iter().flatten() {
                                held.push((car, body::address(k)));
                            }
                        }
                    }
                    let port = PORTS.with_borrow(|m| m[&(0, STATION)][0].clone());
                    let post: Vec<_> = port.buffer.iter().flatten().map(body::address).collect();
                    assert_eq!(held, [(0, "away".into())]);
                    assert_eq!(post, ["home"]);
                });
            },
        );
    }

    /// `GlobalStation.runMailTransfer` runs with the railway's tick: while the game leaves the
    /// overworld out, a train there still trades, and what it left stays news for the postbox
    /// until its level ticks.
    #[test]
    fn mail_changes_hands_in_a_level_that_does_not_tick() {
        isolated_assembly(
            "glue::packages::station_ports::tests::mail_changes_hands_in_a_level_that_does_not_tick",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                s.nether = true;
                s.unloaded.extend((-3..3).map(|x| [x, 0]));
                crate::glue::world::with_test_world(world, || {
                    let mut letter = s.package();
                    body::set_address(&mut letter, Some("home"));
                    let train = crate::glue::trains::test_train(0.0);
                    with_world(|w| {
                        let place = Place {
                            dim: 0,
                            pos: STATION,
                        };
                        w.railway.stations.insert(place, "Home".into());
                        w.railway.trains[0].train.at_station = Some(place);
                    });
                    lend_storage(
                        0,
                        crate::glue::trains::cargo_key(train, 0),
                        vec![([1, 1, 0], vec![Some(letter.clone()), None].into())],
                    );
                    LOADED.set(true);
                    PORTS.with_borrow_mut(|m| {
                        let port = StationPort {
                            pos: POSTBOX,
                            address: "home".into(),
                            buffer: vec![None; SLOTS],
                            primed: false,
                            news: Some(0),
                            traded: 0,
                            taken: None,
                        };
                        m.insert((0, STATION), vec![port])
                    });
                    with(0, |pk| {
                        pk.port(POSTBOX, false).station = Some(STATION);
                    });
                    let port = || PORTS.with_borrow(|m| m[&(0, STATION)][0].clone());
                    s.server_tick(true, &["minecraft:the_nether"]);
                    assert_eq!(port().buffer[0], Some(letter.clone()));
                    assert!(
                        port().primed,
                        "its column is not saved while it does not tick"
                    );
                    let held = with(0, |pk| pk.ports[&POSTBOX].items[0].is_some());
                    assert!(held);
                    s.server_tick(true, &["minecraft:overworld"]);
                    assert!(!port().primed);
                    assert_eq!(port().buffer[0], Some(letter.clone()));
                });
            },
        );
    }

    /// A train leaves a letter at a postbox whose column isn't loaded, or takes one: it is there
    /// once whichever of the files is on disk as the game dies, also after the postbox came and
    /// its column wasn't saved since.
    #[test]
    fn mail_is_there_once_whenever_the_game_dies() {
        use crate::glue::trains::trades_tests::{AT, aboard, car, dies, load, run, turn, write};
        let test =
            "glue::packages::station_ports::tests::mail_is_there_once_whenever_the_game_dies";
        run(test, |s| {
            let mut letter = s.package();
            body::set_address(&mut letter, Some("home"));
            s.server_tick(true, &["minecraft:overworld"]);
            open(&mut s.level());
            assert!(LOADED.get());
            load(Some(letter));
            let come = || {
                with(0, |pk| {
                    let port = pk.port(POSTBOX, false);
                    (port.station, port.filter) = (Some(STATION), "home".into());
                });
                attach(0, POSTBOX);
            };
            let there = || with(0, |pk| pk.ports[&POSTBOX].items.iter().flatten().count());
            assert_eq!(column(POSTBOX), column(AT));
            crate::glue::trains::mark_railway_unsaved();
            crate::glue::trains::flush_railway(&mut s.level());
            let port = StationPort {
                pos: POSTBOX,
                address: "home".into(),
                buffer: vec![None; SLOTS],
                primed: false,
                news: Some(0),
                traded: 0,
                taken: None,
            };
            PORTS.with_borrow_mut(|m| m.insert((0, STATION), vec![port]));
            DIRTY.set(true);
            assert!(save_now(&s.level()));
            let old = write(s);
            let folder = crate::glue::world_data::folder(s).unwrap();
            let files = || -> Vec<_> {
                let all = std::fs::read_dir(&folder).unwrap();
                let all = all.map(|f| f.unwrap().path()).filter(|f| f.is_file());
                all.map(|f| (std::fs::read(&f).unwrap(), f)).collect()
            };
            let before = files();
            // Which files are written after the trade, in turn.
            for plan in [
                "", "r", "p", "rp", "pr", "pc", "prc", "rpc", "pcr", "c", "cp", "cpr",
            ] {
                for (_, f) in files() {
                    std::fs::remove_file(f).unwrap();
                }
                for (bytes, f) in &before {
                    std::fs::write(f, bytes).unwrap();
                }
                dies(s, &old);
                open(&mut s.level());
                turn(s);
                let (train, _) = crate::glue::trains::carriage_of(car()).unwrap();
                mail_transfer(&mut s.level(), STATION, train, 1);
                assert_eq!(aboard(), 0, "{plan}");
                for what in plan.chars() {
                    match what {
                        'r' => crate::glue::trains::flush_railway(&mut s.level()),
                        'p' => assert!(save_now(&s.level())),
                        // The postbox comes, and its column is never saved.
                        _ => come(),
                    }
                }
                for again in 0..2 {
                    dies(s, &old);
                    open(&mut s.level());
                    turn(s);
                    come();
                    assert_eq!(there() as i64 + aboard(), 1, "{plan} {again}");
                }
            }
        });
    }
}
