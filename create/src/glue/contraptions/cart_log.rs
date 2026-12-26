//! Where the structures of carts are (`create_engine::cart_log`), a part of the log's file: which
//! of the game's files have a cart or its item, told as they are written, and looked at as a world
//! opens that a crash ended.

use super::log;
use crate::glue::server::ServerLevel;
use crate::glue::world::{level_id, level_index};
use crate::platform::{
    Compound, LoadingValidationCallback, Registrar, ServerHost, Tag, TicketController, TicketOwner,
};
use create_engine::cart_log::{CartLog, Entry, Found, Place};
use create_engine::kept::column;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

/// After how many ticks in a column that ticks its entities have come.
pub(crate) const COMES: u32 = 100;

/// The key in a structure's saved data of the change it is there since, on a cart or in an item.
pub(crate) const CHANGE: &str = "Change";

const LEVEL: &str = "level";
const CART: &str = "cart";
const CARRIED: &str = "carried";
const ID: &str = "id";
const AT: &str = "at";
const PICKED_UP: &str = "picked_up";
const ITEM: &str = "item";
const ITEM_IN: &str = "item_in";
const PLACES: &str = "places";
const PLAYER: &str = "player";
const BLOCKS: &str = "blocks";

#[derive(Default)]
struct State {
    log: CartLog<Compound>,
    /// The places looked at since the world opened, while carts are still to be compared.
    looked: BTreeSet<Place>,
    /// The carts whose places are held loaded to be looked at, and for how many ticks they were.
    held: BTreeMap<(u128, Place), u32>,
    /// The items each player had as they were last given to the game to write.
    given: BTreeMap<u128, BTreeSet<i64>>,
    /// The columns the game wrote that weren't looked into for items since.
    written: BTreeSet<(usize, [i32; 2])>,
}

static TICKETS: OnceLock<TicketController> = OnceLock::new();

/// The tickets a stopped server left are dropped: the log says again what to look at.
pub(super) fn register(r: &mut dyn Registrar) {
    let validate: Arc<LoadingValidationCallback> = Arc::new(|_, _, tickets| {
        let held: Vec<_> = tickets.entity_tickets().keys().copied().collect();
        for cart in held {
            tickets.remove_entity_tickets(cart);
        }
    });
    let _ = TICKETS.set(r.register_ticket_controller("cart_log", Some(validate)));
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

pub(super) fn forget() {
    STATE.take();
}

pub(super) fn is_empty() -> bool {
    with(|s| s.log.is_empty())
}

pub(super) fn filed() {
    with(|s| s.log.filed());
}

pub(super) fn is_unfiled() -> bool {
    with(|s| s.log.is_unfiled())
}

/// A save ended: whether the log on disk has a cart too many.
pub(super) fn saved(flushed: bool) -> bool {
    with(|s| s.log.saved(flushed))
}

/// The cart `cart` took what `carried` says at the assembler `at`, or put down what it had: the
/// change that is, in the saved data and the log at once.
pub(crate) fn changed(
    lv: &mut ServerLevel<'_>,
    cart: u128,
    at: [i32; 3],
    carried: Option<Compound>,
) -> i64 {
    let id = log::cart_change(lv);
    with(|s| s.log.changed(cart, Entry::new(id, (lv.dim, at), carried)));
    id
}

/// The cart `cart` at `pos` and what it carries became the item of change `item`.
pub(crate) fn picked_up(dim: usize, cart: u128, pos: [i32; 3], item: i64, carried: Compound) {
    with(|s| {
        let at = s.log.entry(cart).map_or((dim, pos), |on| on.at);
        let mut on = Entry::new(super::kept::new_id(), at, Some(carried));
        on.picked_up = true;
        on.item = item;
        s.log.changed(cart, on);
    });
}

/// The item of change `item` was set down as `cart`, which carries `carried` since change `id`.
pub(crate) fn set_down(item: i64, cart: u128, id: i64, carried: Compound) {
    with(|s| s.log.set_down(item, cart, id, carried));
}

/// The game wrote the cart `cart`, which has a structure, at `place`, or is about to.
pub(crate) fn is_at(cart: u128, place: Place) {
    with(|s| s.log.is_at(cart, place));
}

/// The game is about to write entities or players: what it writes is older than the log then.
pub(crate) fn file_first() {
    if is_unfiled() {
        log::file();
    }
}

/// The carts still to be compared with the game's files.
pub(crate) fn unread() -> Vec<u128> {
    with(|s| s.log.unread().collect())
}

/// Holds the columns loaded whose entities are still to be looked at for a cart, and lets go of
/// the others: a chunk loaded without that goes before its entities come.
pub(crate) fn hold_places(lv: &mut ServerLevel<'_>) {
    let (hold, let_go) = with(|s| {
        let mut hold = BTreeMap::new();
        for cart in s.log.unread() {
            let places = s.log.places(cart).iter();
            let places = places.filter(|p| matches!(p, Place::Entities(..)));
            let places = places.filter(|p| !s.looked.contains(p));
            for place in places.chain(s.log.unchecked(cart)) {
                let on = (cart, *place);
                hold.insert(on, s.held.get(&on).copied().unwrap_or(0));
            }
        }
        let held = std::mem::replace(&mut s.held, hold.clone());
        let let_go: Vec<_> = held
            .into_keys()
            .filter(|on| !hold.contains_key(on))
            .collect();
        (hold, let_go)
    });
    for (cart, place) in let_go {
        ticket(&mut *lv.host, cart, place, false);
    }
    for ((cart, place), held) in hold {
        ticket(&mut *lv.host, cart, place, true);
        let (Place::Entities(dim, c) | Place::Blocks(dim, c)) = place else {
            continue;
        };
        let at = [c[0] << 4, 0, c[1] << 4];
        if dim != lv.dim || lv.level.entity_ticking(&*lv.host, at) != Some(true) {
            continue;
        }
        // The game doesn't tell of what came as the server prepared its levels.
        if held == COMES {
            looked_at(place);
        }
        with(|s| s.held.insert((cart, place), held + 1));
        if with(|s| s.log.unchecked(cart).contains(&place)) {
            let wanted = wanted();
            let has = match place {
                Place::Blocks(..) => in_blocks(lv, c, &wanted),
                _ if with(|s| s.looked.contains(&place)) => in_entities(lv, c, &wanted),
                _ => continue,
            };
            with(|s| s.log.checked(place, &has));
        }
    }
}

fn ticket(host: &mut dyn ServerHost, cart: u128, place: Place, on: bool) {
    if let Place::Entities(dim, chunk) | Place::Blocks(dim, chunk) = place
        && let Some(&controller) = TICKETS.get()
        && let Some(level) = level_id(dim).and_then(|id| host.level(&id))
        && let Some(chunk) = level.chunk_ref(&*host, chunk)
    {
        chunk.set_mod_forced(host, controller, TicketOwner::Entity(cart), on, false);
    }
}

/// What came with `place` is in its level.
pub(crate) fn looked_at(place: Place) {
    with(|s| {
        if s.log.unread().next().is_some() {
            s.looked.insert(place);
        }
    });
}

#[cfg(test)]
pub(crate) fn held() -> Vec<(u128, Place)> {
    with(|s| s.held.keys().copied().collect())
}

#[cfg(test)]
pub(crate) fn places(cart: u128) -> Vec<Place> {
    with(|s| s.log.places(cart).to_vec())
}

#[cfg(test)]
pub(crate) fn entry(cart: u128) -> Option<Entry<Compound>> {
    with(|s| s.log.entry(cart).cloned())
}

#[cfg(test)]
pub(crate) fn item_seen(place: Place, item: i64) {
    seen(place, &BTreeSet::from([item]));
}

/// Whether what came on `cart`, there since change `id`, is older than the log, and whether the
/// cart is too.
pub(crate) fn is_stale(cart: u128, id: i64) -> Option<bool> {
    with(|s| {
        let stale = s.log.is_stale(cart, id);
        let on = s.log.entry(cart).filter(|_| stale)?;
        Some(on.picked_up)
    })
}

/// Compares the cart `cart` with the game's files, `there` with its structure or not: what is to
/// be put down, and the level and assembler where.
pub(crate) fn compare(cart: u128, there: bool) -> Option<((usize, [i32; 3]), Compound)> {
    with(|s| {
        let at = s.log.entry(cart)?.at;
        let found = s.log.compare(cart, there, |p| s.looked.contains(p));
        if s.log.unread().next().is_none() {
            s.looked.clear();
        }
        match found {
            Found::PutDown(carried) => Some((at, carried)),
            Found::Wait | Found::Right => None,
        }
    })
}

/// The changes of `wanted` that something in `data` names.
fn named(data: &Compound, wanted: &[i64], found: &mut BTreeSet<i64>) {
    for (key, tag) in data {
        match tag {
            Tag::Long(id) if wanted.contains(id) && &*key.to_string_lossy() == CHANGE => {
                found.insert(*id);
            }
            _ => named_in(tag, wanted, found),
        }
    }
}

fn named_in(tag: &Tag, wanted: &[i64], found: &mut BTreeSet<i64>) {
    match tag {
        Tag::Compound(c) => named(c, wanted, found),
        Tag::List(l) => l.iter().for_each(|t| named_in(t, wanted, found)),
        _ => {}
    }
}

/// The items of carts the log follows.
fn wanted() -> Vec<i64> {
    with(|s| s.log.items())
}

/// The items of `wanted` in the block entities of column `c`.
fn in_blocks(lv: &mut ServerLevel<'_>, c: [i32; 2], wanted: &[i64]) -> BTreeSet<i64> {
    let [x, z] = c.map(|v| v << 4);
    let (min, max) = ([x, i32::MIN, z], [x + 16, i32::MAX, z + 16]);
    let all = lv.level.block_entities(&*lv.host, min, max);
    let mut found = BTreeSet::new();
    for e in all.into_iter().flatten() {
        let entity = lv.host.block_entity(lv.level, e.pos);
        if let Some(data) = entity.and_then(|e| e.data(&*lv.host)) {
            named(&data, wanted, &mut found);
        }
    }
    found
}

/// The items of `wanted` that lie in column `c` or that its entities have.
fn in_entities(lv: &mut ServerLevel<'_>, c: [i32; 2], wanted: &[i64]) -> BTreeSet<i64> {
    use crate::glue::owned::LevelLists;
    let [x, z] = c.map(|v| f64::from(v << 4));
    let (min, max) = ([x, -1e4, z], [x + 16.0, 1e4, z + 16.0]);
    let all = lv.level.entities_in(&*lv.host, min, max);
    let mut found = BTreeSet::new();
    for e in all.into_iter().flatten() {
        let at = e.position(&*lv.host);
        if at.is_some_and(|p| column(p.map(|v| v.floor() as i32)) == c)
            && let Some(data) = e.nbt(lv.host)
        {
            named(&data, wanted, &mut found);
        }
    }
    found
}

/// `place` was seen with the items `has` as it was written.
fn seen(place: Place, has: &BTreeSet<i64>) {
    if with(|s| s.log.items_seen(place, has)) {
        log::file();
    }
}

/// Column `c` of level `lv` is about to leave with its entities: the items in it.
pub(super) fn chunk_left_ticking(lv: &mut ServerLevel<'_>, c: [i32; 2]) {
    let wanted = wanted();
    if !wanted.is_empty() {
        seen(Place::Blocks(lv.dim, c), &in_blocks(lv, c, &wanted));
        seen(Place::Entities(lv.dim, c), &in_entities(lv, c, &wanted));
    }
}

/// Column `c` of level `dim` is about to be written.
pub(crate) fn column_written(dim: usize, c: [i32; 2]) {
    with(|s| {
        if !s.log.items().is_empty() {
            s.written.insert((dim, c));
        }
    });
}

/// The columns of level `lv` written since its last tick, which couldn't be looked into then.
pub(crate) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let written: Vec<_> = with(|s| s.written.extract_if(.., |w| w.0 == dim).collect());
    if written.is_empty() {
        return;
    }
    let wanted = wanted();
    for (_, c) in written {
        if lv.is_loaded([c[0] << 4, 0, c[1] << 4]) {
            seen(Place::Blocks(dim, c), &in_blocks(lv, c, &wanted));
        }
    }
}

/// The game is about to write the players, or the `one` who leaves, with the items they have.
pub(crate) fn players_save(host: &mut dyn ServerHost, one: Option<u128>) {
    let wanted = wanted();
    if wanted.is_empty() {
        return;
    }
    let players = host.players().server_players();
    for player in players
        .into_iter()
        .filter(|p| one.is_none_or(|one| one == p.uuid()))
    {
        let mut found = BTreeSet::new();
        if let Some(data) = player.entity().nbt(host) {
            named(&data, &wanted, &mut found);
        }
        with(|s| s.given.insert(player.uuid(), found));
    }
}

/// `player`'s own data was written.
pub(crate) fn player_saved(player: u128) {
    if let Some(has) = with(|s| s.given.remove(&player)) {
        seen(Place::Player(player), &has);
    }
}

fn place_nbt(place: Place) -> Option<Tag> {
    let of = |dim: usize, c: [i32; 2]| {
        Some(Compound::from([
            (LEVEL.into(), Tag::String(level_id(dim)?.as_str().into())),
            (AT.into(), Tag::IntArray(c.to_vec())),
        ]))
    };
    Some(Tag::Compound(match place {
        Place::Player(player) => Compound::from([(PLAYER.into(), uuid_nbt(player))]),
        Place::Entities(dim, c) => of(dim, c)?,
        Place::Blocks(dim, c) => {
            let mut at = of(dim, c)?;
            at.insert(BLOCKS.into(), Tag::Byte(1));
            at
        }
    }))
}

fn place_from_nbt(tag: &Tag) -> Option<Place> {
    let Tag::Compound(c) = tag else { return None };
    if let Some(player) = c.get(&PLAYER.into()) {
        return uuid_from_nbt(player).map(Place::Player);
    }
    let (Some(Tag::String(level)), Some(Tag::IntArray(at))) =
        (c.get(&LEVEL.into()), c.get(&AT.into()))
    else {
        return None;
    };
    let (dim, at) = (
        level_index(&level.to_string_lossy())?,
        at.as_slice().try_into().ok()?,
    );
    Some(match c.contains_key(&BLOCKS.into()) {
        true => Place::Blocks(dim, at),
        false => Place::Entities(dim, at),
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

pub(super) fn to_nbt() -> Tag {
    let entry = |s: &State, cart: u128, on: &Entry<Compound>| {
        let places = s.log.places(cart).iter();
        let mut c = Compound::from([
            (CART.into(), uuid_nbt(cart)),
            (ID.into(), Tag::Long(on.id)),
            (
                LEVEL.into(),
                Tag::String(level_id(on.at.0)?.as_str().into()),
            ),
            (AT.into(), Tag::IntArray(on.at.1.to_vec())),
            (PICKED_UP.into(), Tag::Byte(on.picked_up.into())),
            (ITEM.into(), Tag::Long(on.item)),
            (
                PLACES.into(),
                Tag::List(places.filter_map(|p| place_nbt(*p)).collect()),
            ),
            (
                ITEM_IN.into(),
                Tag::List(on.item_in.iter().filter_map(|p| place_nbt(*p)).collect()),
            ),
        ]);
        if let Some(carried) = &on.carried {
            c.insert(CARRIED.into(), Tag::Compound(carried.clone()));
        }
        Some(Tag::Compound(c))
    };
    with(|s| {
        let all = s.log.entries();
        Tag::List(all.filter_map(|(cart, on)| entry(s, cart, on)).collect())
    })
}

pub(super) fn read_back(list: Option<&Tag>) {
    let Some(Tag::List(list)) = list else { return };
    for tag in list {
        if entry_from_nbt(tag).is_none() {
            crate::create_log!("[create] skipped a damaged cart of the log");
        }
    }
}

fn entry_from_nbt(tag: &Tag) -> Option<()> {
    let Tag::Compound(c) = tag else { return None };
    let long = |key: &str| match c.get(&key.into()) {
        Some(Tag::Long(n)) => Some(*n),
        _ => None,
    };
    let (Some(Tag::String(level)), Some(Tag::IntArray(at))) =
        (c.get(&LEVEL.into()), c.get(&AT.into()))
    else {
        return None;
    };
    let at = (
        level_index(&level.to_string_lossy())?,
        at.as_slice().try_into().ok()?,
    );
    let carried = match c.get(&CARRIED.into()) {
        Some(Tag::Compound(carried)) => Some(carried.clone()),
        _ => None,
    };
    let mut on = Entry::new(long(ID)?, at, carried);
    on.picked_up = matches!(c.get(&PICKED_UP.into()), Some(Tag::Byte(1)));
    on.item = long(ITEM)?;
    let all = |key: &str| match c.get(&key.into()) {
        Some(Tag::List(l)) => l.iter().filter_map(place_from_nbt).collect(),
        _ => Vec::new(),
    };
    on.item_in = all(ITEM_IN);
    let places = all(PLACES);
    super::kept::known(on.id);
    let cart = uuid_from_nbt(c.get(&CART.into())?)?;
    with(|s| s.log.read(cart, on, places));
    Some(())
}
