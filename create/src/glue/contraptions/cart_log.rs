//! Where the structures of carts are (`create_engine::cart_log`), a part of the log's file: which
//! of the game's files have a cart or its item, told as they are written, and looked at as a world
//! opens that a crash ended. And what they held as something moved between them and the world
//! (`create_engine::cargo_log`).

use super::log;
use crate::glue::server::ServerLevel;
use crate::glue::world::{level_id, level_index};
use crate::platform::{
    Compound, LoadingValidationCallback, Registrar, ServerHost, Tag, TicketController, TicketOwner,
};
use create_engine::cargo_log::{CargoLog, Contents, State as Held};
use create_engine::cart_log::{CartLog, Entry, Found, Place};
use create_engine::kept::column;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

/// After how many ticks in a column that ticks its entities have come.
pub(crate) const COMES: u32 = 100;

/// After how many ticks a column that doesn't come is taken to have nothing: it can't be loaded, or
/// its level is gone.
pub(crate) const GIVES_UP: u32 = 6000;

/// The key in a structure's saved data of the change it is there since, on a cart or in an item.
pub(crate) const CHANGE: &str = "Change";

/// The key in a structure's saved data on a cart of the last move between it and the world.
pub(crate) const SINCE: &str = "Since";

/// The keys in a structure's saved data of what its storage blocks hold, and its other blocks.
pub(crate) const STORAGE: &str = "Storage";
pub(crate) const HELD: &str = "Held";

const LEVEL: &str = "level";
const CART: &str = "cart";
const CARRIED: &str = "carried";
/// The cart's own data, for one the log has whole.
const WHOLE: &str = "whole";
const STATES: &str = "states";
const WITH: &str = "with";
const HOLDS: &str = "holds";
const ID: &str = "id";
const AT: &str = "at";
const PICKED_UP: &str = "picked_up";
const ITEM: &str = "item";
const ITEM_IN: &str = "item_in";
const PLACES: &str = "places";
const PLAYER: &str = "player";
const BLOCKS: &str = "blocks";

/// A place held loaded to be looked at.
#[derive(Clone, Copy, Default)]
struct Hold {
    /// Its column wasn't loaded yet, so the game tells of its entities.
    told: bool,
    /// The ticks of its level since.
    waited: u32,
    /// Those in which its column ticked.
    ticked: u32,
}

/// What a structure on a cart holds, as saved ([`STORAGE`] and [`HELD`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cargo(pub Compound);

impl Contents for Cargo {
    /// Slot by slot. What blocks without slots hold can't be told apart: it is as in `other`.
    fn least(&self, other: &Self) -> Self {
        let mut both = other.0.clone();
        if let Some(Tag::List(blocks)) = both.get_mut(&STORAGE.into()) {
            for block in blocks {
                let Tag::Compound(block) = block else {
                    continue;
                };
                let was = self.block(block.get(&"Pos".into()));
                if let Some(Tag::List(items)) = block.get_mut(&"Items".into()) {
                    items.retain_mut(|item| least_stack(was, item));
                }
            }
        }
        Self(both)
    }
}

impl Cargo {
    /// The items of the storage block at `pos`.
    fn block(&self, pos: Option<&Tag>) -> &[Tag] {
        let Some(Tag::List(blocks)) = self.0.get(&STORAGE.into()) else {
            return &[];
        };
        let here = blocks.iter().find_map(|b| match b {
            Tag::Compound(b) if b.get(&"Pos".into()) == pos => b.get(&"Items".into()),
            _ => None,
        });
        match here {
            Some(Tag::List(items)) => items,
            _ => &[],
        }
    }
}

/// Leaves in the slot of `item` what `was` has there of the same. Whether that is anything.
fn least_stack(was: &[Tag], item: &mut Tag) -> bool {
    let Tag::Compound(item) = item else {
        return false;
    };
    let count = |c: &Compound| match c.get(&"count".into()) {
        Some(Tag::Int(n)) => *n,
        _ => 1,
    };
    let same = |c: &&Compound| {
        let count = "count".into();
        let mut rest = c.iter().filter(|(key, _)| **key != count);
        c.len() == item.len() && rest.all(|(key, tag)| item.get(key) == Some(tag))
    };
    let stacks = was.iter().filter_map(|t| match t {
        Tag::Compound(c) => Some(c),
        _ => None,
    });
    let Some(there) = stacks.into_iter().find(same).map(count) else {
        return false;
    };
    let least = there.min(count(item));
    item.insert("count".into(), Tag::Int(least));
    true
}

/// Where a cart that is nowhere was, and that.
pub(crate) struct Lost {
    /// The assembler of its structure, and the level.
    pub at: (usize, [i32; 3]),
    pub carried: Compound,
    /// The cart, if its structure goes on it again.
    pub cart: Option<Compound>,
}

#[derive(Default)]
struct State {
    log: CartLog<Compound>,
    cargo: CargoLog<Cargo>,
    /// The structures on carts, by the key what they carry has, that something was moved in or out
    /// of since that was last looked at, and the columns it was with.
    moved: BTreeMap<(usize, [i32; 3]), BTreeSet<[i32; 2]>>,
    /// The places looked at since the world opened, while carts are still to be compared.
    looked: BTreeSet<Place>,
    /// The places held loaded until their carts are compared.
    held: BTreeMap<(u128, Place), Hold>,
    /// The carts that are nowhere, whose structures wait for their assemblers to tick.
    nowhere: BTreeSet<u128>,
    /// The items each player had as they were last given to the game to write.
    given: BTreeMap<u128, BTreeSet<i64>>,
    /// The columns the game wrote that weren't looked into for items since.
    written: BTreeSet<(usize, [i32; 2])>,
}

static TICKETS: OnceLock<TicketController> = OnceLock::new();

/// The tickets a stopped server left are dropped: the log says again what to look at.
pub(crate) fn register(r: &mut dyn Registrar) {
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
    with(|s| s.log.is_empty() && s.cargo.is_empty())
}

pub(super) fn filed() {
    with(|s| {
        s.log.filed();
        s.cargo.filed();
    });
}

pub(super) fn is_unfiled() -> bool {
    with(|s| s.log.is_unfiled() || s.cargo.is_unfiled())
}

/// A save ended: whether the log on disk has a cart too many.
pub(super) fn saved(flushed: bool) -> bool {
    with(|s| {
        s.cargo.saved(flushed);
        s.log.saved(flushed)
    })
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
    with(|s| {
        s.cargo.gone(cart);
        s.log.changed(cart, Entry::new(id, (lv.dim, at), carried));
    });
    id
}

/// The cart `cart` at `pos` and what it carries became the item of change `item`.
pub(crate) fn picked_up(dim: usize, cart: u128, pos: [i32; 3], item: i64, carried: Compound) {
    with(|s| {
        let at = s.log.entry(cart).map_or((dim, pos), |on| on.at);
        let mut on = Entry::new(super::kept::new_id(), at, Some(carried));
        on.picked_up = true;
        on.item = item;
        s.cargo.gone(cart);
        s.log.changed(cart, on);
    });
}

/// The item of change `item` was set down as `cart`, which carries `carried` since change `id`.
pub(crate) fn set_down(item: i64, cart: u128, id: i64, carried: Compound) {
    with(|s| s.log.set_down(item, cart, id, carried));
}

/// The carts whose structure the log has, and the change it is there since.
pub(crate) fn carrying() -> Vec<(u128, i64)> {
    with(|s| s.log.carrying().collect())
}

/// The cart `cart` has `now` on it, there since change `id`.
pub(crate) fn carries(cart: u128, id: i64, now: Compound) {
    with(|s| s.log.carries(cart, id, now));
}

/// Whether the cart `cart`, at `place` now, left the place that has it.
pub(crate) fn has_left(cart: u128, place: Place) -> bool {
    with(|s| s.log.has_left(cart, place))
}

/// The cart `cart`, which is `whole`, left the place that has it with `carried` on it, there since
/// change `id`; `at` is the level and block it is in.
pub(crate) fn left(cart: u128, id: i64, at: (usize, [i32; 3]), whole: Compound, carried: Compound) {
    with(|s| s.log.left(cart, id, at, [whole, carried]));
}

/// The cart `cart` or the structure on it was killed.
pub(crate) fn killed(cart: u128) {
    with(|s| {
        s.log.killed(cart);
        s.cargo.gone(cart);
    });
}

/// The carts the log has whole.
pub(crate) fn travelling() -> Vec<u128> {
    with(|s| s.log.travelling().collect())
}

/// The cart `cart` is `whole` now. Unless `all` of that counts, only what it holds does.
pub(crate) fn is_now(cart: u128, whole: Compound, all: bool) {
    let items = |c: &Compound| c.get(&"Items".into()).cloned();
    with(|s| {
        let has = s.log.entry(cart).and_then(|on| on.cart.as_ref());
        if all || has.is_some_and(|has| items(has) != items(&whole)) {
            s.log.is_now(cart, whole);
        }
    });
}

/// Something was moved between the structure on a cart that `key` is the key of, in level `dim`,
/// and the column of `with`, or cells the log has itself.
pub(crate) fn moving(dim: usize, key: [i32; 3], with_block: Option<[i32; 3]>) {
    if crate::glue::trains::is_cart_key(key) {
        with(|s| {
            let columns = s.moved.entry((dim, key)).or_default();
            columns.extend(with_block.map(column));
        });
    }
}

/// The structures on carts of level `dim` that something was moved in or out of since the last call,
/// and the columns it was with.
pub(crate) fn take_moved(dim: usize) -> Vec<([i32; 3], BTreeSet<[i32; 2]>)> {
    with(|s| {
        let here = s.moved.extract_if(.., |(at, _), _| *at == dim);
        here.map(|((_, key), columns)| (key, columns)).collect()
    })
}

/// Whether something was moved in or out of the structure `key` of level `dim` in this tick.
pub(crate) fn is_moving(dim: usize, key: [i32; 3]) -> bool {
    with(|s| s.moved.contains_key(&(dim, key)))
}

/// Move `since` between the cart `cart` and the columns `columns` of level `dim`, or cells the log
/// has: it holds `now`, and `was.1` before, since move `was.0`.
pub(crate) fn moved(
    dim: usize,
    cart: u128,
    was: (i64, impl FnOnce() -> Compound),
    since: i64,
    columns: &BTreeSet<[i32; 2]>,
    now: Compound,
) {
    let with_columns = columns.iter().map(|c| (dim, *c)).collect();
    let now = Held::new(since, with_columns, Cargo(now));
    let named = with(|s| s.cargo.moved(cart, (was.0, || Cargo(was.1())), now));
    for (at, c) in named {
        log::names(at, c, since);
    }
}

/// The columns of level `dim` whose names tell what carts hold, not told yet.
pub(super) fn telling(dim: usize) -> Vec<[i32; 2]> {
    let all = with(|s| s.cargo.unread());
    all.into_iter()
        .filter(|c| c.0 == dim)
        .map(|c| c.1)
        .collect()
}

/// The columns of level `dim` name `names` as their last changes on disk; those that couldn't be
/// loaded have none. Whether that says of a cart what it holds.
pub(super) fn told(dim: usize, names: &BTreeMap<[i32; 2], i64>) -> bool {
    let wanted = telling(dim);
    with(|s| {
        for c in wanted {
            let name = names.get(&c).copied().unwrap_or(0);
            s.cargo.on_disk((dim, c), name);
        }
        s.cargo.settle(super::kept::new_id)
    })
}

/// Whether what the cart `cart` holds isn't known yet.
pub(crate) fn is_untold(cart: u128) -> bool {
    with(|s| s.cargo.is_unread(cart))
}

/// Whether the cart `cart` didn't come from its file yet, or what it holds then isn't known.
pub(crate) fn is_unmet(cart: u128) -> bool {
    with(|s| s.cargo.is_unmet(cart))
}

/// The cart `cart` came with what it held since move `since`: what it is to hold instead, and the
/// move that is since.
pub(crate) fn met(cart: u128, since: i64) -> Option<(i64, Compound)> {
    let (since, cargo) = with(|s| s.cargo.met(cart, since))?;
    Some((since, cargo.0))
}

/// Whether a column at `c` of level `dim`, or beside it, was written since the level's last tick.
pub(crate) fn written_near(dim: usize, c: [i32; 2]) -> bool {
    let near = |w: &(usize, [i32; 2])| {
        w.0 == dim && w.1[0].abs_diff(c[0]) <= 1 && w.1[1].abs_diff(c[1]) <= 1
    };
    with(|s| s.written.iter().any(near))
}

/// Whether the log has something on cart `cart`.
pub(crate) fn has(cart: u128) -> bool {
    with(|s| s.log.entry(cart).is_some())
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

/// Whether the files of several levels may have the cart `cart`, and weren't all looked at.
pub(crate) fn may_be_twice(cart: u128) -> bool {
    with(|s| s.log.may_be_twice(cart))
}

/// Which of `levels`, all of which have the cart `cart`, keeps it.
pub(crate) fn kept_in(cart: u128, levels: &[usize]) -> Option<usize> {
    with(|s| s.log.kept_in(cart, levels))
}

/// Holds the columns loaded that a cart still to be compared may be in, until it is: one looked at
/// and let go of would take its cart with it before the last one came.
pub(crate) fn hold_places(lv: &mut ServerLevel<'_>) {
    let (hold, let_go) = with(|s| {
        let mut hold = BTreeMap::new();
        for cart in s.log.unread().filter(|cart| !s.nowhere.contains(cart)) {
            let places = s.log.places(cart).iter();
            let places = places.filter(|p| matches!(p, Place::Entities(..)));
            for place in places.chain(s.log.unchecked(cart)) {
                let on = (cart, *place);
                hold.insert(on, s.held.get(&on).copied());
            }
        }
        let held = std::mem::take(&mut s.held);
        let let_go: Vec<_> = held
            .into_keys()
            .filter(|on| !hold.contains_key(on))
            .collect();
        (hold, let_go)
    });
    for (cart, place) in let_go {
        ticket(&mut *lv.host, cart, place, false);
    }
    for ((cart, place), before) in hold {
        let (Place::Entities(dim, c) | Place::Blocks(dim, c)) = place else {
            continue;
        };
        let mut held = before.unwrap_or_else(|| Hold {
            told: !is_there(&*lv.host, dim, c),
            ..Hold::default()
        });
        ticket(&mut *lv.host, cart, place, true);
        let at = [c[0] << 4, 0, c[1] << 4];
        let ticks = dim == lv.dim && lv.level.entity_ticking(&*lv.host, at) == Some(true);
        let gone = || level_id(dim).is_none_or(|id| lv.host.level(&id).is_none());
        held.waited += u32::from(dim == lv.dim || lv.dim == 0 && gone());
        held.ticked += u32::from(ticks);
        with(|s| s.held.insert((cart, place), held));
        let given_up = held.waited == GIVES_UP;
        // The game doesn't tell of what came as the server prepared its levels.
        if !held.told && ticks && held.ticked == COMES || given_up {
            looked_at(place);
        }
        if (ticks || given_up) && with(|s| s.log.unchecked(cart).contains(&place)) {
            let wanted = wanted();
            let has = match place {
                _ if !ticks => BTreeSet::new(),
                Place::Blocks(..) => in_blocks(lv, c, &wanted),
                _ if with(|s| s.looked.contains(&place)) => in_entities(lv, c, &wanted),
                _ => continue,
            };
            with(|s| s.log.checked(place, &has));
        }
    }
}

/// Whether column `c` of level `dim` is loaded.
fn is_there(host: &dyn ServerHost, dim: usize, c: [i32; 2]) -> bool {
    let level = level_id(dim).and_then(|id| host.level(&id));
    let chunk = level.and_then(|level| level.chunk_ref(host, c));
    chunk.is_some_and(|chunk| chunk.loaded(host))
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

/// Whether the last the log has of `cart` is that it became an item.
pub(crate) fn was_picked_up(cart: u128) -> bool {
    with(|s| s.log.entry(cart).is_some_and(|on| on.picked_up))
}

/// Compares the cart `cart` with the game's files, `there` with its structure or not: what is to
/// be put down or on its cart again, if it is nowhere.
pub(crate) fn compare(cart: u128, there: bool) -> Option<Lost> {
    with(|s| {
        let at = s.log.entry(cart)?.at;
        let found = s.log.compare(cart, there, |p| s.looked.contains(p));
        if s.log.unread().next().is_none() {
            s.looked.clear();
            s.nowhere.clear();
        }
        let (carried, cart_too) = match found {
            Found::PutDown(carried) => (carried, None),
            Found::PutOn(carried, whole) => (carried, Some(whole)),
            Found::Wait | Found::Right => return None,
        };
        s.nowhere.insert(cart);
        Some(Lost {
            at,
            carried,
            cart: cart_too,
        })
    })
}

/// The cart `cart`, which was nowhere, is in its level again with its structure.
pub(crate) fn put_on(cart: u128) {
    with(|s| {
        s.nowhere.remove(&cart);
        s.log.compare(cart, true, |_| true);
    });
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
        Tag::ByteArray(raw) => {
            found.extend(crate::glue::nested::longs(raw, CHANGE).filter(|id| wanted.contains(id)))
        }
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

/// Column `c` of level `dim` is about to be written. Whether the log has to be on disk first.
pub(crate) fn column_written(dim: usize, c: [i32; 2]) -> bool {
    with(|s| {
        if s.log.carrying().next().is_some() || !s.log.items().is_empty() {
            s.written.insert((dim, c));
        }
        s.cargo.column_written((dim, c))
    })
}

/// The columns of level `lv` written since its last tick, which couldn't be looked into then.
pub(crate) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let written: Vec<_> = with(|s| s.written.extract_if(.., |w| w.0 == dim).collect());
    if written.is_empty() {
        return;
    }
    let wanted = wanted();
    if wanted.is_empty() {
        return;
    }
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
        if let Some(cart) = &on.cart {
            c.insert(WHOLE.into(), Tag::Compound(cart.clone()));
        }
        Some(Tag::Compound(c))
    };
    with(|s| {
        let all = s.log.entries();
        Tag::List(all.filter_map(|(cart, on)| entry(s, cart, on)).collect())
    })
}

/// What carts held as something was moved ([`create_engine::cargo_log`]).
pub(super) fn cargo_to_nbt() -> Tag {
    let state = |state: &Held<Cargo>| {
        let with_columns = state.with.iter();
        let columns = with_columns.filter_map(|c| place_nbt(Place::Blocks(c.0, c.1)));
        Tag::Compound(Compound::from([
            (ID.into(), Tag::Long(state.since)),
            (WITH.into(), Tag::List(columns.collect())),
            (HOLDS.into(), Tag::Compound(state.held.0.clone())),
        ]))
    };
    with(|s| {
        let all = s.cargo.carts().map(|(cart, states)| {
            Tag::Compound(Compound::from([
                (CART.into(), uuid_nbt(cart)),
                (STATES.into(), Tag::List(states.iter().map(state).collect())),
            ]))
        });
        Tag::List(all.collect())
    })
}

pub(super) fn read_cargo_back(list: Option<&Tag>) {
    let state = |tag: &Tag| {
        let Tag::Compound(c) = tag else { return None };
        let (Tag::Long(since), Tag::List(columns), Tag::Compound(held)) = (
            c.get(&ID.into())?,
            c.get(&WITH.into())?,
            c.get(&HOLDS.into())?,
        ) else {
            return None;
        };
        super::kept::known(*since);
        let columns = columns.iter().map(|t| match place_from_nbt(t) {
            Some(Place::Blocks(dim, c)) => Some((dim, c)),
            _ => None,
        });
        Some(Held::new(
            *since,
            columns.collect::<Option<_>>()?,
            Cargo(held.clone()),
        ))
    };
    let cargo = |tag: &Tag| {
        let Tag::Compound(c) = tag else { return None };
        let Tag::List(states) = c.get(&STATES.into())? else {
            return None;
        };
        let states = states.iter().map(state).collect::<Option<Vec<_>>>()?;
        Some((uuid_from_nbt(c.get(&CART.into())?)?, states))
    };
    let Some(Tag::List(list)) = list else { return };
    for tag in list {
        match cargo(tag) {
            Some((cart, states)) => with(|s| s.cargo.read(cart, states)),
            None => crate::create_log!("[create] skipped a damaged cart's cargo of the log"),
        }
    }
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
    if let Some(Tag::Compound(cart)) = c.get(&WHOLE.into()) {
        on.cart = Some(cart.clone());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::nested;

    /// Or a cart picked up before a crash would be there beside its item.
    #[test]
    fn an_item_whose_structure_is_kept_as_bytes_is_found() {
        let mut data = nested::tests::boxes(60);
        data.insert(CHANGE.into(), Tag::Long(77));
        let item = nested::in_item(data, "a test");
        assert!(matches!(item, Tag::ByteArray(_)));
        let mut found = BTreeSet::new();
        named(
            &Compound::from([("item".into(), item)]),
            &[5, 77],
            &mut found,
        );
        assert_eq!(found, BTreeSet::from([77]));
    }
}
