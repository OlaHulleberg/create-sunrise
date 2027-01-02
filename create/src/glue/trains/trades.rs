//! What trains trade at a stop (`create_engine::trade_log`), a part of the log's file
//! (`contraptions::log`): mail, what goes through an interface, what players take out of a
//! carriage or put into it, and the schedules they give a train or take back. Java writes nothing
//! of the kind: its trains can lose or double what they traded as the game dies.

use super::{cargo, conductor, railway_data, saved};
use crate::glue::contraptions::{actors, kept, log};
use crate::glue::logistics::{items, names};
use crate::glue::packages::station_ports;
use crate::glue::server::ServerLevel;
use crate::glue::world::{level_id, level_index, with_world};
use crate::platform::{Compound, Host, ItemResource, ItemStack, PlayerRef, ServerHost, Tag};
use create_engine::kept::column;
use create_engine::tank::Fluid;
use create_engine::trade_log::{File, Owed, Trade, TradeLog, UNKNOWN};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The key in the railway's file of the last trade its trains have.
pub(super) const LAST: &str = "traded";
/// The key in a player's own data of the last trade with a train they have.
const PLAYERS: &str = "create:traded";

const ID: &str = "id";
const TRAIN: &str = "train";
const CAR: &str = "car";
const LEVEL: &str = "level";
const AT: &str = "at";
const MAIL: &str = "mail";
const WITH: &str = "players";
const ABOARD: &str = "aboard";
const GOODS: &str = "goods";
const ITEM: &str = "item";
const FLUID: &str = "fluid";
const SCHEDULE: &str = "schedule";
const COUNT: &str = "count";
const HELD: &str = "held";

#[derive(Clone, PartialEq)]
pub(crate) enum Good {
    /// One of it, as saved: the log is written where the world can't be asked.
    Item(Compound),
    /// In millibuckets.
    Fluid(Fluid),
    /// As saved.
    Schedule(Compound),
}

type Goods = Vec<(Good, i64)>;

impl Good {
    pub(crate) fn item(host: &dyn Host, of: &ItemResource) -> Option<Self> {
        of.as_stack().to_nbt(host).map(Self::Item)
    }
}

thread_local! {
    static LOG: RefCell<TradeLog<Good>> = RefCell::new(TradeLog::default());
}

fn with<R>(f: impl FnOnce(&mut TradeLog<Good>) -> R) -> R {
    LOG.with_borrow_mut(f)
}

pub(crate) fn forget() {
    LOG.take();
}

pub(crate) fn is_empty() -> bool {
    with(|l| l.is_empty())
}

pub(crate) fn is_unfiled() -> bool {
    with(|l| l.is_unfiled())
}

pub(crate) fn filed() {
    with(TradeLog::filed);
}

/// The lasting key of the train mounted storage key `key` is of, and the carriage.
fn carriage(key: [i32; 3]) -> Option<(u128, usize)> {
    let (train, car) = cargo::carriage_of(key)?;
    let of = with_world(|w| Some(w.railway.trains.iter().find(|t| t.id == train)?.key));
    Some((of.flatten()?, car))
}

fn traded(
    key: [i32; 3],
    at: Option<(usize, [i32; 3])>,
    files: Vec<File>,
    goods: Goods,
) -> Option<i64> {
    let on = carriage(key).filter(|_| !goods.is_empty())?;
    railway_data::mark_unsaved();
    let trade = Trade::new(kept::new_id(), on, at, files, goods);
    Some(with(|l| l.traded(trade)))
}

/// The carriage with mounted storage key `key`, if that is one, got `count` of `good` through the
/// interface at `pos`, or gave it where that is below 0.
pub(crate) fn through(dim: usize, key: [i32; 3], pos: [i32; 3], good: Good, count: i64) {
    let c = column(pos);
    let files = vec![File::Column(dim, c)];
    if let Some(id) = traded(key, Some((dim, pos)), files, vec![(good, count)]) {
        log::names(dim, c, id);
    }
}

/// The carriage got `goods` from the postbox at `pos`, or gave it them: the number of that. A
/// `loaded` one is saved with its column.
pub(crate) fn mail(
    dim: usize,
    key: [i32; 3],
    pos: [i32; 3],
    loaded: bool,
    goods: Goods,
) -> Option<i64> {
    let c = column(pos);
    let files = vec![File::Column(dim, c), File::Mail(dim, pos)];
    let id = traded(key, Some((dim, pos)), files, goods)?;
    if loaded {
        log::names(dim, c, id);
    }
    Some(id)
}

/// The carriage got `count` of `good` from who clicked in it: one of `players`, if that isn't known.
pub(crate) fn by_hand(key: [i32; 3], players: &[u128], good: Good, count: i64) {
    if !players.is_empty() {
        let files = players.iter().map(|p| File::Player(*p)).collect();
        traded(key, None, files, vec![(good, count)]);
    }
}

/// `player` gave train `train` the schedule `s`, or got it back.
pub(super) fn schedule(
    player: PlayerRef,
    train: u32,
    s: &create_engine::schedule::Schedule,
    given: bool,
) {
    let good = Good::Schedule(saved::schedule_to_nbt(s));
    let count = if given { 1 } else { -1 };
    by_hand(cargo::key(train, 0), &[player.uuid()], good, count);
}

/// Column `c` of level `dim` is written. Whether the log has to be on disk first.
pub(crate) fn column_written(dim: usize, c: [i32; 2]) -> bool {
    with(|l| l.written(File::Column(dim, c)))
}

/// The stations' file is about to be written with what the postboxes `waiting` are to get.
pub(crate) fn mail_written(waiting: impl IntoIterator<Item = (usize, [i32; 3])>) {
    let mut first = false;
    for (dim, pos) in waiting {
        first |= with(|l| l.written(File::Mail(dim, pos)));
    }
    if first {
        log::file();
    }
}

/// How much of `good` `player` has in their inventory.
fn holds(host: &dyn Host, player: PlayerRef, good: &Good) -> i64 {
    let Good::Item(one) = good else {
        return UNKNOWN;
    };
    let Some(resource) = ItemStack::from_nbt(host, one).map(|s| ItemResource::of(&s)) else {
        return UNKNOWN;
    };
    let count = player.with_inventory(host, |view| {
        let stacks = view.iter().filter_map(|(_, held)| held.project());
        let same = stacks.filter(|s| resource.matches(s));
        same.map(|s| i64::from(s.count())).sum()
    });
    count.unwrap_or(UNKNOWN)
}

/// What players still have of what the train they traded with has without it, or is to have as the
/// railway's file is `written`, goes in the log. Whether that changed.
pub(super) fn look(host: &dyn ServerHost, written: bool) -> bool {
    with(|l| {
        l.look(written, |player, good| {
            host.player(player)
                .map_or(UNKNOWN, |p| holds(host, p, good))
        })
    })
}

/// The log on disk says so before a column with what they put down can.
pub(super) fn tick(lv: &ServerLevel<'_>) {
    if lv.dim == 0 && !is_empty() && look(&*lv.host, false) {
        log::file();
    }
}

/// The railway's file was written.
pub(super) fn railway_written() {
    with(TradeLog::railway_written);
}

/// The number the railway's file is to have, once there was a trade.
pub(super) fn to_railway(data: &mut Compound) {
    let last = with(|l| l.last());
    if last != 0 {
        data.insert(LAST.into(), Tag::Long(last));
    }
}

pub(crate) fn saved(flushed: bool) {
    with(|l| l.saved(flushed));
}

/// The game is about to write the players, or the `one` who leaves: each names the last trade
/// they have.
pub(crate) fn players_save(host: &mut dyn ServerHost, one: Option<u128>) {
    if is_empty() {
        return;
    }
    for player in host.players().server_players() {
        let uuid = player.uuid();
        if one.is_none_or(|one| one == uuid)
            && let Some(id) = with(|l| l.name(File::Player(uuid)))
        {
            let _ = player.set_persistent_data_key(host, &PLAYERS.into(), Some(&Tag::Long(id)));
        }
    }
    log::file_first();
}

/// `player`'s own file was written.
pub(crate) fn player_saved(player: u128) {
    with(|l| l.written(File::Player(player)));
}

/// `player` came with what their file has.
pub(crate) fn player_joined(host: &mut dyn ServerHost, player: PlayerRef) {
    let uuid = player.uuid();
    let file = File::Player(uuid);
    if !with(|l| l.unread().any(|f| f == file)) {
        return;
    }
    let data = player.persistent_data(&*host);
    let name = match data.and_then(|d| d.get(&PLAYERS.into())) {
        Some(Tag::Long(id)) => *id,
        _ => 0,
    };
    kept::known(name);
    with(|l| {
        l.player_came(uuid, name, |good| holds(&*host, player, good));
        l.on_disk(file, name);
    });
    if let Some(mut lv) = ServerLevel::new(host, "minecraft:overworld") {
        settle(&mut lv);
    }
}

/// The postboxes of level `dim` the train saved as `train`, which is taken apart, traded with.
pub(super) fn mail_of(dim: usize, train: &Compound) -> Vec<[i32; 3]> {
    let Some(key) = saved::key_of(train) else {
        return Vec::new();
    };
    with(|l| {
        let all = l.mail_of(key).filter(|at| at.0 == dim);
        all.map(|at| at.1).collect()
    })
}

/// The columns of level `dim` whose names tell what trains have, not told yet.
pub(crate) fn telling(dim: usize) -> Vec<[i32; 2]> {
    if is_empty() {
        return Vec::new();
    }
    with(|l| {
        let mail: Vec<_> = l.unread().filter(|f| matches!(f, File::Mail(..))).collect();
        for file in mail {
            if let File::Mail(level, pos) = file
                && let Some(name) = station_ports::on_disk(level, pos)
            {
                l.on_disk(file, name);
            }
        }
        l.unread()
            .filter_map(|f| match f {
                File::Column(level, c) if level == dim => Some(c),
                _ => None,
            })
            .collect()
    })
}

/// The columns of level `dim` name `names` as their last changes on disk; those that couldn't be
/// loaded have none. The blocks of `brought_up` are as they were after a change.
pub(crate) fn told(
    dim: usize,
    names: &BTreeMap<[i32; 2], i64>,
    brought_up: impl IntoIterator<Item = ([i32; 3], i64)>,
) {
    for c in telling(dim) {
        let name = names.get(&c).copied().unwrap_or(0);
        with(|l| l.on_disk(File::Column(dim, c), name));
    }
    with(|l| {
        for (pos, id) in brought_up {
            l.brought_up((dim, pos), id);
        }
    });
}

/// Trains get and lose what they have to for the files that were told of to fit together, and are
/// written at once with the log that says so no more.
pub(crate) fn settle(lv: &mut ServerLevel<'_>) {
    if is_empty() || !railway_data::loaded() {
        return;
    }
    let before = with(|l| l.trades().len());
    let owed = with(TradeLog::settle);
    if with(|l| l.trades().len()) == before {
        return;
    }
    log::filed_is_old();
    // First what goes, which makes room.
    owed.iter()
        .filter(|o| o.count < 0)
        .for_each(|o| take(lv, o));
    owed.iter()
        .filter(|o| o.count > 0)
        .for_each(|o| give(lv, o));
    railway_data::mark_unsaved();
    if !railway_data::flush_change(lv) {
        ::log::error!("create: what trains traded can't be saved yet");
    }
}

/// The train's number now, and its carriages' mounted storage keys, that of `o` first.
fn cars(o: &Owed<Good>) -> Option<(u32, Vec<[i32; 3]>)> {
    let (train, cars) = with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.key == o.train)?;
        Some((t.id, t.cars.len()))
    })
    .flatten()?;
    let others = (0..cars).filter(|c| *c != o.car);
    let all = std::iter::once(o.car).chain(others);
    Some((train, all.map(|c| cargo::key(train, c)).collect()))
}

fn take(lv: &mut ServerLevel<'_>, o: &Owed<Good>) {
    let Some((train, cars)) = cars(o) else {
        return;
    };
    let mut left = u32::try_from(-o.count).unwrap_or(u32::MAX);
    match &o.good {
        Good::Item(one) => {
            let Some(resource) = ItemStack::from_nbt(&*lv.host, one).map(|s| ItemResource::of(&s))
            else {
                return;
            };
            for key in cars {
                while left > 0 {
                    let is = |_: &dyn Host, s: &ItemStack| resource.matches(s);
                    match actors::extract(&mut *lv.host, lv.dim, key, left, false, is) {
                        Some(s) => left = left.saturating_sub(s.count()),
                        None => break,
                    }
                }
            }
        }
        Good::Fluid(fluid) => {
            for key in cars {
                left -= actors::change_fluid(lv, key, *fluid, left, false);
            }
        }
        Good::Schedule(s) => {
            let s = saved::schedule_from_nbt(s);
            let has = with_world(|w| {
                let t = w.railway.trains.iter().find(|t| t.id == train)?;
                let now = t.schedule.as_ref()?;
                Some(super::changes::same_schedule(now, &s))
            });
            if has.flatten() == Some(true) {
                conductor::take_schedule(train);
                left = 0;
            }
        }
    }
    let lacks = i64::from(left);
    with(|l| l.lacks(o.train, &o.good, lacks));
}

fn give(lv: &mut ServerLevel<'_>, o: &Owed<Good>) {
    let on = cars(o);
    let count = u32::try_from(o.count).unwrap_or(u32::MAX);
    let stacks = match &o.good {
        Good::Item(one) => {
            let one = ItemStack::from_nbt(&*lv.host, one);
            let all = one.and_then(|s| ItemResource::of(&s).to_stack(count));
            all.into_iter()
                .flat_map(|s| items::full_stacks(&*lv.host, &s))
                .collect()
        }
        Good::Fluid(fluid) => {
            let mut left = count;
            for key in on.into_iter().flat_map(|on| on.1) {
                left -= actors::change_fluid(lv, key, *fluid, left, true);
            }
            return;
        }
        Good::Schedule(s) => {
            let s = saved::schedule_from_nbt(s);
            if let Some((train, _)) = on
                && with_world(|w| {
                    let t = w.railway.trains.iter().find(|t| t.id == train);
                    t.is_some_and(|t| t.schedule.is_none())
                }) == Some(true)
            {
                conductor::set_schedule(train, s, false);
                return;
            }
            conductor::schedule_stack(&*lv.host, &s)
                .into_iter()
                .collect::<Vec<_>>()
        }
    };
    let keys = on.map(|on| on.1).unwrap_or_default();
    for stack in stacks {
        let mut left = Some(stack);
        for key in &keys {
            left = left.and_then(|s| actors::store_except(lv, *key, s, actors::Fill::Stacked, &[]));
        }
        if let Some(stack) = left {
            lies(lv, o, stack);
        }
    }
}

/// `stack`, which the train has no room for or which is taken apart since, goes to the player it
/// was traded with, or lies where it was.
fn lies(lv: &mut ServerLevel<'_>, o: &Owed<Good>, stack: ItemStack) {
    if let Some(player) = o.player.and_then(|p| lv.host.player(p)) {
        crate::glue::items::give_back(&mut *lv.host, player, stack);
        return;
    }
    let there = o.at.and_then(|(dim, pos)| Some((level_id(dim)?, pos)));
    let fell = there.and_then(|(level, p)| {
        let at = ServerLevel::new(&mut *lv.host, &level)?;
        let [x, y, z] = p.map(|v| f64::from(v) + 0.5);
        at.level
            .spawn_item(&mut *at.host, x, y + 0.6, z, stack, 10)
            .ok()?
    });
    if fell.is_none() {
        ::log::warn!("create: what a train gave back found no place");
    }
}

fn goods_nbt(goods: &Goods) -> Tag {
    let one = |(good, count): &(Good, i64)| {
        let (key, what) = match good {
            Good::Item(one) => (ITEM, Tag::Compound(one.clone())),
            Good::Fluid(f) => (FLUID, names::saved_fluid(&f.key())),
            Good::Schedule(s) => (SCHEDULE, Tag::Compound(s.clone())),
        };
        Tag::Compound(Compound::from([
            (key.into(), what),
            (COUNT.into(), Tag::Long(*count)),
        ]))
    };
    Tag::List(goods.iter().map(one).collect())
}

fn good_from_nbt(tag: &Tag) -> Option<(Good, i64)> {
    let Tag::Compound(c) = tag else { return None };
    let Tag::Long(count) = c.get(&COUNT.into())? else {
        return None;
    };
    let good = match (c.get(&ITEM.into()), c.get(&SCHEDULE.into())) {
        (Some(Tag::Compound(one)), _) => Good::Item(one.clone()),
        (_, Some(Tag::Compound(s))) => Good::Schedule(s.clone()),
        _ => Good::Fluid(Fluid::of_key(&names::read_fluid(c.get(&FLUID.into()))?)?),
    };
    Some((good, *count))
}

pub(crate) fn to_nbt() -> Tag {
    let one = |t: &Trade<Good>| {
        let mut c = Compound::from([
            (ID.into(), Tag::Long(t.id)),
            (TRAIN.into(), uuid_nbt(t.train)),
            (CAR.into(), Tag::Int(i32::try_from(t.car).ok()?)),
            (GOODS.into(), goods_nbt(&t.goods)),
        ]);
        if let Some((dim, at)) = t.at {
            c.insert(LEVEL.into(), Tag::String(level_id(dim)?.as_str().into()));
            c.insert(AT.into(), Tag::IntArray(at.to_vec()));
        }
        let mut players = Vec::new();
        for file in &t.files {
            match file {
                File::Column(..) => {}
                File::Mail(..) => drop(c.insert(MAIL.into(), Tag::Byte(1))),
                File::Player(player) => players.push(uuid_nbt(*player)),
            }
        }
        if !players.is_empty() {
            c.insert(WITH.into(), Tag::List(players));
        }
        if !t.held.is_empty() {
            c.insert(HELD.into(), Tag::LongArray(t.held.clone()));
        }
        if let Some(aboard) = t.aboard.filter(|_| !t.unsure) {
            c.insert(ABOARD.into(), Tag::Byte(aboard.into()));
        }
        Some(Tag::Compound(c))
    };
    with(|l| Tag::List(l.trades().iter().filter_map(one).collect()))
}

fn from_nbt(tag: &Tag) -> Option<Trade<Good>> {
    let Tag::Compound(c) = tag else { return None };
    let (Tag::Long(id), Tag::Int(car), Tag::List(goods)) = (
        c.get(&ID.into())?,
        c.get(&CAR.into())?,
        c.get(&GOODS.into())?,
    ) else {
        return None;
    };
    let on = (
        uuid_from_nbt(c.get(&TRAIN.into())?)?,
        usize::try_from(*car).ok()?,
    );
    let goods = goods.iter().map(good_from_nbt).collect::<Option<_>>()?;
    let mut files = Vec::new();
    let at = match (c.get(&LEVEL.into()), c.get(&AT.into())) {
        (Some(Tag::String(level)), Some(Tag::IntArray(at))) => {
            let dim = level_index(&level.to_string_lossy())?;
            let pos: [i32; 3] = at.as_slice().try_into().ok()?;
            files.push(File::Column(dim, column(pos)));
            if c.contains_key(&MAIL.into()) {
                files.push(File::Mail(dim, pos));
            }
            Some((dim, pos))
        }
        _ => None,
    };
    if let Some(Tag::List(players)) = c.get(&WITH.into()) {
        files.extend(players.iter().filter_map(uuid_from_nbt).map(File::Player));
    }
    let mut trade = Trade::new(*id, on, at, files, goods);
    if let Some(Tag::LongArray(held)) = c.get(&HELD.into()) {
        trade.held.clone_from(held);
    }
    if let Some(Tag::Byte(aboard)) = c.get(&ABOARD.into()) {
        trade.aboard = Some(*aboard != 0);
    }
    Some(trade)
}

/// The railway's file was read.
pub(super) fn railway_read(railway: &Compound) {
    let last = match railway.get(&LAST.into()) {
        Some(Tag::Long(last)) => *last,
        _ => 0,
    };
    kept::known(last);
    with(|l| l.railway_read(last));
}

/// The log read back.
pub(crate) fn read_back(list: Option<&Tag>) {
    let Some(Tag::List(list)) = list else { return };
    for tag in list {
        match from_nbt(tag) {
            Some(trade) => {
                kept::known(trade.id);
                with(|l| l.read(trade));
            }
            None => crate::create_log!("[create] skipped a damaged trade of the log"),
        }
    }
}

/// A trade's files and its goods, by name.
#[cfg(test)]
type Told = (Vec<File>, Vec<(String, i64)>);

/// What the train whose carriage has mounted storage key `key` traded that a file may lack: with
/// which files, and of what, by name.
#[cfg(test)]
pub(crate) fn told_of(key: [i32; 3]) -> Vec<Told> {
    let name = |good: &Good| match good {
        Good::Item(one) => match one.get(&"id".into()) {
            Some(Tag::String(id)) => id.to_string_lossy(),
            _ => String::new(),
        },
        Good::Fluid(f) => f.key(),
        Good::Schedule(_) => SCHEDULE.to_owned(),
    };
    let Some((on, _)) = carriage(key) else {
        return Vec::new();
    };
    with(|l| {
        let goods = |t: &Trade<Good>| t.goods.iter().map(|g| (name(&g.0), g.1)).collect();
        let all = l.trades().iter().filter(|t| t.train == on);
        all.map(|t| (t.files.clone(), goods(t))).collect()
    })
}

fn uuid_nbt(uuid: u128) -> Tag {
    Tag::LongArray(vec![(uuid >> 64) as i64, uuid as i64])
}

fn uuid_from_nbt(tag: &Tag) -> Option<u128> {
    let Tag::LongArray(l) = tag else { return None };
    let &[high, low] = l.as_slice() else {
        return None;
    };
    Some((u128::from(high as u64) << 64) | u128::from(low as u64))
}
