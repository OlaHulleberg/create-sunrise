//! Players who leave on a moving structure and come back (`create_engine::rejoin`): their structure
//! and place on it, standing or on a seat, are kept in their own data as they log out. Back in the
//! world, their client holds them where they are until it has the structure and puts them on it as
//! it is drawn; the server takes them along if it went on, and seats them once the client says they
//! are there. Create forgets both. A cart's structure is not kept: the game sends the cart itself.

use super::super::server::ServerLevel;
use super::super::world::{level_id, with_world};
use super::colliders::{self, Owner};
use super::contacts::Placing;
use super::{footing, moving_seats};
use crate::glue::names::Named as _;
use crate::glue::trains::riding;
use crate::platform::{
    Compound, Dist, EntityRef, HostBlockStates as _, PlayerRef, ServerHost, Tag,
};
use create_engine::collider::Aabb;
use create_engine::rejoin::{self, Cell, Found, Lanes, Stands, Step, Waiting};
use create_engine::train_controls::Target;
use std::cell::RefCell;
use std::collections::HashMap;

/// The server to a client: its player's place on a structure they come back to
/// ([`super::contacts::comes_back`]).
pub const PLACE: &str = "create:contraption_place";
/// A client to the server: its player is there.
pub const PLACED: &str = "create:contraption_placed";
/// A client to the server: its player's place on the structure that carries them, as it draws it,
/// or that none does any more.
pub const STANDS: &str = "create:contraption_stands";

/// The player's data key.
const KEY: &str = "CreateContraptionPlace";

const WIDTH: f64 = 0.6;
const BODY: [f64; 2] = [WIDTH / 2.0, 1.8];

/// How far a player who waits may be from where they were put: farther, and something else took
/// them elsewhere.
const ELSEWHERE: f64 = 16.0;

/// A structure as it is found again after a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum On {
    Anchor([i32; 3], u8),
    Gantry([i32; 3]),
    /// The train's durable key and the carriage.
    Carriage(u128, u16),
}

/// A player's place on a structure.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    on: On,
    /// Their feet, in the structure's blocks' space.
    at: [f64; 3],
    seat: Option<[i32; 3]>,
    /// Where that was in the world.
    left: [f64; 3],
}

struct Back {
    place: Place,
    waiting: Waiting,
    /// Where the server put them last.
    put: [f64; 3],
    answered: bool,
    footing: Option<EntityRef>,
    /// It was logged why they can't be put where they respawn yet.
    refused: bool,
}

thread_local! {
    /// The structure's carrier and the place in its blocks' space each player's client last told.
    static SAID: RefCell<HashMap<u128, (u32, [f64; 3])>> = RefCell::new(HashMap::new());
    /// Where the structures stood of late, by carrier.
    static STOOD: RefCell<HashMap<u32, Stood>> = RefCell::new(HashMap::new());
    /// The players on structures, and how many ticks ago one last carried them.
    static ON: RefCell<HashMap<u128, (Place, u32)>> = RefCell::new(HashMap::new());
    static BACK: RefCell<HashMap<u128, Back>> = RefCell::new(HashMap::new());
    /// The players' entities who are back, and for how many ticks more no fall counts: the one
    /// they left in, or the way to where their client has the structure by now.
    static SPARED: RefCell<HashMap<u32, u8>> = RefCell::new(HashMap::new());
}

const SPARES: u8 = 40;

/// Whether the player `entity` comes back to a structure, or did just now.
pub fn spares_fall(entity: u32) -> bool {
    SPARED.with_borrow(|s| s.contains_key(&entity))
}

struct Stood {
    dim: usize,
    stands: Stands,
    /// From its blocks' space to its carrier's frame.
    shift: [f64; 3],
}

pub fn world_closed() {
    SAID.with_borrow_mut(HashMap::clear);
    STOOD.with_borrow_mut(HashMap::clear);
    ON.with_borrow_mut(HashMap::clear);
    BACK.with_borrow_mut(HashMap::clear);
    SPARED.with_borrow_mut(HashMap::clear);
}

impl On {
    fn of(owner: Owner) -> Option<On> {
        Some(match owner {
            Owner::Anchor(at, n) => On::Anchor(at, n),
            Owner::Gantry(key) => On::Gantry(key),
            Owner::Carriage(train, car) => On::Carriage(
                with_world(|w| {
                    let t = w.railway.trains.iter().find(|t| t.id == train)?;
                    Some(t.key)
                })
                .flatten()?,
                u16::try_from(car).ok()?,
            ),
            Owner::Cart(_) => return None,
        })
    }
}

fn doubles(v: [f64; 3]) -> Tag {
    Tag::List(v.map(|v| Tag::Double(v.to_bits())).to_vec())
}

fn save(p: &Place) -> Tag {
    let (kind, id) = match p.on {
        On::Anchor([x, y, z], n) => (0, vec![x, y, z, i32::from(n)]),
        On::Gantry([x, y, z]) => (1, vec![x, y, z, 0]),
        On::Carriage(key, car) => {
            let key = [96, 64, 32, 0].map(|by| (key >> by) as u32 as i32);
            (2, [&key[..], &[i32::from(car)]].concat())
        }
    };
    let mut c = Compound::new();
    c.insert("Kind".into(), Tag::Int(kind));
    c.insert("Structure".into(), Tag::IntArray(id));
    c.insert("Place".into(), doubles(p.at));
    c.insert("Left".into(), doubles(p.left));
    if let Some(seat) = p.seat {
        c.insert("Seat".into(), Tag::IntArray(seat.to_vec()));
    }
    Tag::Compound(c)
}

fn load(tag: &Tag) -> Option<Place> {
    let Tag::Compound(c) = tag else {
        return None;
    };
    let ints = |key: &str| match c.get(&key.into()) {
        Some(Tag::IntArray(v)) => Some(v.as_slice()),
        _ => None,
    };
    let doubles = |key: &str| {
        let Some(Tag::List(v)) = c.get(&key.into()) else {
            return None;
        };
        let v: Vec<f64> = v
            .iter()
            .filter_map(|t| match t {
                Tag::Double(v) => Some(f64::from_bits(*v)),
                _ => None,
            })
            .filter(|v| v.is_finite())
            .collect();
        <[f64; 3]>::try_from(v).ok()
    };
    let on = match (c.get(&"Kind".into())?, ints("Structure")?) {
        (Tag::Int(0), &[x, y, z, n]) => On::Anchor([x, y, z], u8::try_from(n).ok()?),
        (Tag::Int(1), &[x, y, z, _]) => On::Gantry([x, y, z]),
        (Tag::Int(2), &[a, b, c, d, car]) => {
            let key = [a, b, c, d];
            let key = key.iter().fold(0, |k, v| k << 32 | u128::from(*v as u32));
            On::Carriage(key, u16::try_from(car).ok()?)
        }
        _ => return None,
    };
    Some(Place {
        on,
        at: doubles("Place")?,
        seat: ints("Seat").and_then(|v| v.try_into().ok()),
        left: doubles("Left")?,
    })
}

/// The place of a player who sits on the seat at `seat`: on top of it.
fn on_seat(seat: [i32; 3]) -> [f64; 3] {
    seat.map(|v| f64::from(v) + 0.5)
}

/// The bytes of a structure's carrier and a place in its blocks' space.
pub fn encode(carrier: u32, at: [f64; 3]) -> Vec<u8> {
    let mut data = carrier.to_le_bytes().to_vec();
    data.extend(at.map(f64::to_le_bytes).concat());
    data
}

pub fn decode(data: &[u8]) -> Option<(u32, [f64; 3])> {
    let (carrier, at) = data.split_first_chunk::<4>()?;
    let (&[x, y, z], []) = at.as_chunks::<8>() else {
        return None;
    };
    let at = [x, y, z].map(f64::from_le_bytes);
    let sound = at.iter().all(|v| v.is_finite());
    sound.then_some((u32::from_le_bytes(*carrier), at))
}

/// The client of `player` told of their place on a structure.
pub fn said(player: u128, data: &[u8]) {
    SAID.with_borrow_mut(|s| match decode(data) {
        Some(place) => s.insert(player, place),
        None => s.remove(&player),
    });
}

/// The place `player` has on a structure as their client says, the server having them at `left`:
/// only one the structure had there of late.
fn stands(player: u128, left: [f64; 3]) -> Option<Place> {
    let (carrier, at) = SAID.with_borrow(|s| s.get(&player).copied())?;
    let there = STOOD.with_borrow(|s| {
        s.get(&carrier).is_some_and(|s| {
            let place = [0, 1, 2].map(|i| at[i] - 0.5 + s.shift[i]);
            s.stands.had(place, left)
        })
    });
    Some(Place {
        on: On::of(colliders::owner_of(carrier).filter(|_| there)?.1)?,
        at,
        seat: None,
        left,
    })
}

/// Where `player` is on a structure, if one carries or seats them.
fn place(lv: &ServerLevel<'_>, player: PlayerRef) -> Option<Place> {
    let host = &*lv.host;
    let e = player.entity();
    let left = e.position(host)?;
    if e.is_passenger(host) == Some(true) {
        let (owner, seat) = match riding::seat_of(host, e) {
            Some(t) => (Owner::Carriage(t.train, usize::from(t.car)), t.local),
            None => moving_seats::seat_of(player.uuid())?,
        };
        return Some(Place {
            on: On::of(owner)?,
            at: on_seat(seat),
            seat: Some(seat),
            left,
        });
    }
    stands(player.uuid(), left)
}

/// Keeps where the structures of level `dim` stand now.
fn stood(dim: usize, placed: &[Placing]) {
    STOOD.with_borrow_mut(|stood| {
        let here = placed.iter().filter(|p| p.held.is_none());
        let here: HashMap<_, _> = here.map(|p| (p.carrier.id(), p)).collect();
        stood.retain(|carrier, s| s.dim != dim || here.contains_key(carrier));
        for (carrier, p) in here {
            let s = stood.entry(carrier).or_insert_with(|| Stood {
                dim,
                stands: Stands::default(),
                shift: [0.0; 3],
            });
            s.shift = p.shape.shift;
            s.stands.stood(p.at, p.rotation.map(f64::from));
        }
    });
}

/// After a level's structures moved: who is on them, and those who come back to them.
pub fn tick(lv: &mut ServerLevel<'_>, placed: &[Placing]) {
    if placed.is_empty()
        && ON.with_borrow(HashMap::is_empty)
        && BACK.with_borrow(HashMap::is_empty)
        && SPARED.with_borrow(HashMap::is_empty)
    {
        return;
    }
    stood(lv.dim, placed);
    for player in lv.players() {
        let uuid = player.uuid();
        if let Some(back) = BACK.with_borrow_mut(|b| b.remove(&uuid)) {
            if let Some(back) = comes_back(lv, player, back) {
                BACK.with_borrow_mut(|b| b.insert(uuid, back));
            }
            continue;
        }
        let e = player.entity();
        SPARED.with_borrow_mut(|s| {
            if let Some(ticks) = s.get_mut(&e.id()) {
                *ticks -= 1;
                if *ticks == 0 {
                    s.remove(&e.id());
                }
            }
        });
        let there =
            e.is_alive(&*lv.host) == Some(true) && player.is_spectator(&*lv.host) != Some(true);
        let now = place(lv, player).filter(|_| there);
        let in_air = || {
            e.on_ground(&*lv.host) != Some(true)
                && !player.abilities(&*lv.host).is_some_and(|a| a.flying)
        };
        ON.with_borrow_mut(|on| {
            if let Some(now) = now {
                on.insert(uuid, (now, 0));
            } else if let Some((place, ago)) = on.get_mut(&uuid) {
                *ago += 1;
                match e.position(&*lv.host).filter(|_| there) {
                    Some(at) if rejoin::still_on(*ago, in_air()) => place.left = at,
                    _ => {
                        on.remove(&uuid);
                    }
                }
            }
        });
    }
}

/// A player logs out: their place on a structure goes with them.
pub fn logged_out(host: &mut dyn ServerHost, player: u128) {
    let on = ON.with_borrow_mut(|on| on.remove(&player)).map(|on| on.0);
    // Their last moves may have come since the level's last tick.
    let now = host
        .player(player)
        .and_then(|p| p.entity().position(&*host));
    let on = on.map(|on| match now {
        Some(now) => stands(player, now).unwrap_or(Place {
            left: if rejoin::came_back_there(on.left, now) {
                now
            } else {
                on.left
            },
            ..on
        }),
        None => on,
    });
    SAID.with_borrow_mut(|s| s.remove(&player));
    if let Some(p) = host.player(player) {
        SPARED.with_borrow_mut(|s| s.remove(&p.entity().id()));
    }
    let back = BACK.with_borrow_mut(|b| b.remove(&player));
    if let Some(footing) = back.as_ref().and_then(|b| b.footing) {
        footing::remove(host, footing);
    }
    let back = back.map(|b| Place {
        left: b.put,
        ..b.place
    });
    if let (Some(place), Some(player)) = (back.or(on), host.player(player)) {
        let _ = player.set_persistent_data_key(host, &KEY.into(), Some(&save(&place)));
    }
}

/// A player is back: they wait for the structure they left on.
pub fn logged_in(host: &mut dyn ServerHost, player: PlayerRef) {
    let kept = player
        .persistent_data(&*host)
        .and_then(|d| d.get(&KEY.into()).cloned());
    let Some(kept) = kept else {
        return;
    };
    let _ = player.set_persistent_data_key(host, &KEY.into(), None);
    let there = player.entity().position(&*host);
    if let (Some(place), Some(at)) = (load(&kept), there)
        && rejoin::came_back_there(place.left, at)
    {
        waits(host, player, place, at);
    }
}

/// A train saved `player` on its seat `at`, as they were seated when the game last saved and never
/// logged out, or in a version that kept no places: they sit down again.
pub fn seated_on(host: &mut dyn ServerHost, player: PlayerRef, at: Target) {
    let owner = Owner::Carriage(at.train, usize::from(at.car));
    if BACK.with_borrow(|b| b.contains_key(&player.uuid())) {
        return;
    }
    if let (Some(on), Some(left)) = (On::of(owner), player.entity().position(&*host)) {
        let place = Place {
            on,
            at: on_seat(at.local),
            seat: Some(at.local),
            left,
        };
        waits(host, player, place, left);
    }
}

fn waits(host: &mut dyn ServerHost, player: PlayerRef, place: Place, put: [f64; 3]) {
    tell(host, player, 0, place.at);
    let back = Back {
        place,
        waiting: Waiting::default(),
        put,
        answered: false,
        footing: None,
        refused: false,
    };
    BACK.with_borrow_mut(|b| b.insert(player.uuid(), back));
    let e = player.entity();
    let _ = e.reset_fall_distance(host);
    SPARED.with_borrow_mut(|s| s.insert(e.id(), SPARES));
}

/// A client's player is on the structure they come back to.
pub fn answered(player: u128) {
    BACK.with_borrow_mut(|b| {
        if let Some(b) = b.get_mut(&player) {
            b.answered = true;
        }
    });
}

/// Tells a client to hold its player until it has `carrier`'s structure (none yet: 0), and to put
/// them at the place `at` on it.
fn tell(host: &mut dyn ServerHost, player: PlayerRef, carrier: u32, at: [f64; 3]) {
    crate::glue::net::send_to_player(host, player, PLACE, &encode(carrier, at));
}

/// Where the structure is, and the place on it.
struct There {
    owner: Owner,
    dim: usize,
    at: [f64; 3],
}

fn find(lv: &ServerLevel<'_>, place: &mut Place, player: EntityRef) -> (Found, Option<There>) {
    let there = match place.on {
        On::Anchor(at, n) => standing(lv, Owner::Anchor(at, n), place),
        On::Gantry(key) => standing(lv, Owner::Gantry(key), place),
        On::Carriage(key, car) => {
            if !crate::glue::trains::railway_loaded() {
                return (Found::Missing { ticking: false }, None);
            }
            let train = with_world(|w| {
                let t = w.railway.trains.iter().find(|t| t.key == key)?;
                Some(t.id)
            });
            let Some(train) = train.flatten() else {
                return (Found::Gone, None);
            };
            let local = place.at.map(|v| v.floor() as i32);
            let Some((dim, at)) = riding::place_in(Target { train, car, local }, place.at) else {
                return (Found::Away, None);
            };
            let owner = Owner::Carriage(train, usize::from(car));
            Some(There { owner, dim, at })
        }
    };
    let Some(there) = there else {
        let cell = player
            .position(&*lv.host)
            .map(|p| p.map(|v| v.floor() as i32));
        let ticking = cell.and_then(|c| lv.level.entity_ticking(&*lv.host, c)) == Some(true);
        return (Found::Missing { ticking }, None);
    };
    if there.dim != lv.dim || colliders::carrier(there.dim, there.owner).is_none() {
        return (Found::Away, Some(there));
    }
    let free = place.seat.is_some_and(|seat| match there.owner {
        Owner::Carriage(train, car) => riding::is_free(Target {
            train,
            car: car as u16,
            local: seat,
        }),
        owner => moving_seats::is_free(lv, owner, seat),
    });
    let fits = if free {
        Some(place.at)
    } else {
        colliders::fits(there.dim, there.owner, place.at, BODY)
    };
    place.at = fits.unwrap_or(place.at);
    let fits = fits.is_some();
    (Found::Stands { fits }, Some(there))
}

fn standing(lv: &ServerLevel<'_>, owner: Owner, place: &Place) -> Option<There> {
    let at = colliders::pose(lv.dim, owner)?.to_world(place.at);
    Some(There {
        owner,
        dim: lv.dim,
        at,
    })
}

/// A tick of a player who comes back; none once they are there or on the ground.
fn comes_back(lv: &mut ServerLevel<'_>, player: PlayerRef, mut back: Back) -> Option<Back> {
    let e = player.entity();
    let last = back.footing.take();
    let done = |lv: &mut ServerLevel<'_>| {
        if let Some(footing) = last {
            footing::remove(&mut *lv.host, footing);
        }
        crate::glue::net::send_to_player(&mut *lv.host, player, PLACE, &[]);
    };
    let Some(at) = e.position(&*lv.host) else {
        done(lv);
        return None;
    };
    let (found, there) = find(lv, &mut back.place, e);
    let step = back.waiting.step(found, back.answered);
    let moved = (0..3).any(|i| (at[i] - back.put[i]).abs() > ELSEWHERE);
    // The game saved the stand of their seat too: a few ticks in, it has them on it again, where
    // they left.
    let again = moved && rejoin::came_back_there(back.place.left, at);
    if moved && !again && !back.answered || e.is_alive(&*lv.host) != Some(true) {
        done(lv);
        return None;
    }
    if step == Step::Down {
        if put_down(lv, player, at, &mut back.refused) {
            done(lv);
            return None;
        }
        tell(&mut *lv.host, player, 0, back.place.at);
    }
    if back.waiting.lands() {
        back.footing = held(lv, last, back.put);
        return Some(back);
    }
    if let Some(there) = &there
        && there.dim != lv.dim
    {
        done(lv);
        if let Some(id) = level_id(there.dim) {
            let turned = e.rotation(&*lv.host);
            e.teleport_to_level(&mut *lv.host, &id, there.at, turned);
            tell(&mut *lv.host, player, 0, back.place.at);
        }
        back.put = there.at;
        return Some(back);
    }
    let put = there.as_ref().map_or(back.put, |t| t.at);
    let late = step == Step::Done && !back.answered;
    if late || (!back.answered && rejoin::fell_behind(at, put)) {
        e.teleport_to(&mut *lv.host, put, None);
        back.put = put;
    }
    if step == Step::Done {
        done(lv);
        if let (Some(seat), Some(there)) = (back.place.seat, &there) {
            match there.owner {
                Owner::Carriage(train, car) => {
                    let at = Target {
                        train,
                        car: car as u16,
                        local: seat,
                    };
                    riding::sit_entity(&mut *lv.host, lv.dim, e, at);
                }
                owner => {
                    moving_seats::sit_back(lv, owner, seat, e);
                }
            }
        }
        return None;
    }
    if (step == Step::Tell || again)
        && let Some(carrier) = there.and_then(|t| colliders::carrier(t.dim, t.owner))
    {
        tell(&mut *lv.host, player, carrier.id(), back.place.at);
    }
    back.footing = held(lv, last, back.put);
    Some(back)
}

/// The footing under a player who waits: a dedicated server disconnects who hangs in the air.
fn held(lv: &mut ServerLevel<'_>, last: Option<EntityRef>, at: [f64; 3]) -> Option<EntityRef> {
    let kicks = lv.host.dist() == Dist::DedicatedServer;
    kicks.then(|| footing::hold(lv, last, at)).flatten()
}

/// The player's structure is no more: they stand on the ground below `at`, or go to where they
/// would respawn if there is none. False if that can't be yet: the chunks there still load.
fn put_down(lv: &mut ServerLevel<'_>, player: PlayerRef, at: [f64; 3], refused: &mut bool) -> bool {
    let e = player.entity();
    match ground(lv, at) {
        Some(to) if to == at => return true,
        Some(to) => return e.teleport_to(&mut *lv.host, to, None),
        None => {}
    }
    let why = match player.respawn_target(&mut *lv.host) {
        Ok(to) => {
            let id = to.level.dimension().id(&*lv.host).map(str::to_owned);
            let turned = Some([to.yaw, to.pitch]);
            // There may be no ground there either: who stands on nothing falls into the void.
            let here = id.is_some() && id == level_id(lv.dim);
            match if here {
                ground(lv, to.position)
            } else {
                Some(to.position)
            } {
                Some(at)
                    if id.is_some_and(|id| e.teleport_to_level(&mut *lv.host, &id, at, turned)) =>
                {
                    return true;
                }
                Some(_) => "the game refused to take them there".to_owned(),
                None => "no ground there".to_owned(),
            }
        }
        Err(why) => format!("{why:?}"),
    };
    if !std::mem::replace(refused, true) {
        crate::create_log!(
            "[create] a player whose structure is gone waits to go to their respawn point: {why}"
        );
    }
    false
}

/// Where a player at `at` in level `lv` stands: on the ground below, out of harm and of the way
/// of trains ([`rejoin::ground`]).
fn ground(lv: &mut ServerLevel<'_>, at: [f64; 3]) -> Option<[f64; 3]> {
    let lanes = with_world(|w| {
        let r = &w.railway;
        let reach = f64::from(rejoin::AROUND) + 1.0;
        let cars = r
            .trains
            .iter()
            .flat_map(|t| t.cars.iter().map(|c| (t.heading, c)));
        Lanes::near(&r.net.graph, cars, lv.dim, at, reach)
    });
    rejoin::ground(&mut Blocks { lv, lanes }, at, BODY)
}

struct Blocks<'l, 'a> {
    lv: &'l ServerLevel<'a>,
    lanes: Option<Lanes>,
}

impl rejoin::Ground for Blocks<'_, '_> {
    fn boxes(&mut self, bounds: Aabb) -> Vec<Aabb> {
        crate::glue::collision_boxes(self.lv.level, &*self.lv.host, bounds).unwrap_or_default()
    }

    fn cell(&mut self, at: [i32; 3]) -> Cell {
        let host = &*self.lv.host;
        let Some(state) = self.lv.block_state(at) else {
            return Cell::Open;
        };
        let fluid = state.fluid_state(&host.block_states());
        let fluid = fluid.map(|f| f.fluid.name(host)).unwrap_or_default();
        if fluid.ends_with("water") {
            return Cell::Water;
        }
        if fluid.ends_with("lava") {
            return Cell::Harm;
        }
        let burns = ["minecraft:fire", "minecraft:campfires"];
        if burns.iter().any(|tag| super::in_tag(host, state, tag)) {
            Cell::Harm
        } else {
            Cell::Open
        }
    }

    fn bottom(&self) -> i32 {
        self.lv.level.height(&*self.lv.host).map_or(-64, |h| h.0)
    }

    fn in_the_way(&self, feet: [f64; 3], body: [f64; 2]) -> bool {
        self.lanes.as_ref().is_some_and(|l| l.hit(feet, body))
    }
}

#[cfg(test)]
mod tests {
    use super::super::contacts;
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::trains::{railway_loaded_for_test, riding::tests::one_car_train};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::PlayersHost as _;
    use create_engine::collider::Pose;

    const TRAIN: u128 = 7 << 100 | 5;

    fn there(on: On) -> Place {
        Place {
            on,
            at: [0.25, 1.0, -3.5],
            seat: None,
            left: [1.0e7 / 3.0, 64.0, -0.1],
        }
    }

    #[test]
    fn a_place_on_a_structure_is_saved_with_its_player() {
        let anchor = there(On::Anchor([-3, 70, 1_000_000], 1));
        let seat = Place {
            seat: Some([-2, 1, 0]),
            ..there(On::Carriage(u128::MAX - 3, 2))
        };
        for place in [anchor, there(On::Gantry([1, -2, 3])), seat] {
            assert_eq!(load(&save(&place)), Some(place));
        }
        let Tag::Compound(mut broken) = save(&anchor) else {
            unreachable!()
        };
        broken.insert("Place".into(), Tag::Int(1));
        assert_eq!(load(&Tag::Compound(broken)), None);
    }

    /// A one-carriage train of a floor of stone, its carriage standing at `at`, and player 1 on
    /// it.
    struct Ride {
        s: TestServer,
        train: u32,
    }

    impl Ride {
        fn stands(&mut self, at: [f64; 3]) {
            let owner = Owner::Carriage(self.train, 0);
            let carrier = colliders::Carrier::Own(colliders::CARRIAGE);
            let stone = super::super::num(self.s.state(crate::glue::trains::test_server::STONE));
            let floor = || vec![([0, 0, 0], stone), ([1, 0, 0], stone)];
            let pose = Pose::translated(at);
            let mut lv = self.s.level();
            colliders::place(&mut lv, owner, carrier, pose, 0, floor, super::super::unnum);
        }

        fn tick(&mut self) {
            let carrier = colliders::carrier(0, Owner::Carriage(self.train, 0));
            let placed: Vec<Placing> = carrier
                .map(colliders::placing_for_test)
                .into_iter()
                .collect();
            contacts::server_pass(&mut self.s.level(), &placed);
            tick(&mut self.s.level(), &placed);
        }

        /// The player's client tells of their place on the train.
        fn says(&self, at: [f64; 3]) {
            let carrier = colliders::carrier(0, Owner::Carriage(self.train, 0)).unwrap();
            said(1, &encode(carrier.id(), at));
        }

        fn kept(&mut self) -> Option<Place> {
            logged_out(&mut self.s, 1);
            self.s
                .player_data
                .remove(&KEY.into())
                .and_then(|k| load(&k))
        }

        fn told(&mut self) -> Option<Vec<u8>> {
            let sent = std::mem::take(&mut self.s.sent);
            sent.into_iter()
                .filter(|(_, c, _)| c == PLACE)
                .map(|(.., data)| data)
                .next_back()
        }

        fn at(&self) -> [f64; 3] {
            self.s.standing[0].1
        }
    }

    fn riding(test: impl FnOnce(&mut Ride)) {
        let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
        let train = one_car_train(&mut world);
        world.railway.trains[0].key = TRAIN;
        s.fake.join(1, 101);
        s.online = vec![1];
        s.in_reach = vec![s.player(1).unwrap().entity()];
        contacts::players_for_test(&s, s.in_reach[0]);
        with_test_world(world, || {
            railway_loaded_for_test();
            // Where the track has the carriage's blocks.
            let block = Target {
                train,
                car: 0,
                local: [0; 3],
            };
            let (_, at) = riding::place_in(block, [0.0; 3]).unwrap();
            s.standing
                .push((1, [at[0] + 0.5, at[1] + 1.0, at[2] + 0.5]));
            let mut ride = Ride { s, train };
            ride.stands(at);
            // The fake finds a stand-in by its id only as one of its players.
            ride.s.fake.join(9, 10);
            test(&mut ride);
        });
        world_closed();
        crate::glue::Subsystem::world_closed(&colliders::Colliders);
        riding::forget();
    }

    #[test]
    fn who_leaves_on_a_train_is_told_their_place_on_it_as_they_come_back() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_leaves_on_a_train_is_told_their_place_on_it_as_they_come_back",
            || {
                riding(|r| {
                    let on = r.at();
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    let falls = || {
                        let mut distance = 10.0;
                        contacts::fall(crate::platform::LoopSide::Server, 101, &mut distance);
                        distance > 0.0
                    };
                    assert!(falls());
                    logged_out(&mut r.s, 1);
                    assert!(r.s.player_data.contains_key(&KEY.into()), "kept");
                    // The train went on meanwhile.
                    let left = [on[0] + 3.0, on[1], on[2]];
                    r.s.standing[0].1 = left;
                    let kept = r.s.player_data.get(&KEY.into()).and_then(load).unwrap();
                    let kept = save(&Place { left, ..kept });
                    r.s.player_data.insert(KEY.into(), kept);
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    assert!(!r.s.player_data.contains_key(&KEY.into()), "taken");
                    assert_eq!(r.told().unwrap()[..4], [0; 4], "held till it is there");
                    r.tick();
                    let told = r.told().unwrap();
                    let carrier = colliders::carrier(0, Owner::Carriage(r.train, 0)).unwrap();
                    assert_eq!(told[..4], carrier.id().to_le_bytes());
                    assert_eq!(told[4..], [0.5f64, 1.0, 0.5].map(f64::to_le_bytes).concat());
                    answered(1);
                    r.tick();
                    assert_eq!(r.told(), Some(Vec::new()), "let go");
                    assert!(BACK.with_borrow(HashMap::is_empty));
                    for _ in 0..SPARES {
                        assert!(!falls(), "on their way to it");
                        r.tick();
                    }
                    assert!(falls());
                });
            },
        );
    }

    #[test]
    fn the_place_kept_is_the_one_their_client_shows_them_at() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::the_place_kept_is_the_one_their_client_shows_them_at",
            || {
                riding(|r| {
                    // Their client has it six ticks later than the server, going up a block a tick
                    // or down, or a tick ahead.
                    let (feet, at) = (r.at(), [0.5, 1.0, 0.5]);
                    for (way, late) in [(1.0, 6), (-1.0, 6), (1.0, -1), (-1.0, -1)] {
                        let stands = |tick: i32| {
                            let up = way * f64::from(tick);
                            [feet[0] - 0.5, feet[1] - 1.0 + up, feet[2] - 0.5]
                        };
                        for tick in 0..20 {
                            r.stands(stands(tick));
                            r.says(at);
                            let up = way * f64::from((tick - late).max(0));
                            r.s.standing[0].1 = [feet[0], feet[1] + up, feet[2]];
                            r.tick();
                        }
                        let left = r.at();
                        let kept = r.kept().unwrap_or_else(|| panic!("{way} {late}"));
                        assert_eq!((kept.at, kept.left), (at, left), "{way} {late}");
                    }
                    // Their last step and word come after the level's last tick.
                    r.stands([feet[0] - 0.5, feet[1] - 1.0, feet[2] - 0.5]);
                    r.s.standing[0].1 = feet;
                    r.says(at);
                    r.tick();
                    let stepped = [feet[0] + 0.4, feet[1], feet[2]];
                    r.s.standing[0].1 = stepped;
                    r.says([0.9, 1.0, 0.5]);
                    let kept = r.kept().map(|k| (k.at, k.left));
                    assert_eq!(kept, Some(([0.9, 1.0, 0.5], stepped)));
                    // Not where it never had them, and none once they are off it.
                    r.stands([feet[0] - 0.5, feet[1] - 1.0, feet[2] - 0.5]);
                    r.s.standing[0].1 = feet;
                    r.says([9.5, 1.0, 0.5]);
                    r.tick();
                    assert_eq!(r.kept(), None);
                    r.says(at);
                    said(1, &[]);
                    r.tick();
                    assert_eq!(r.kept(), None);
                });
            },
        );
    }

    #[test]
    fn who_has_no_ground_waits_until_they_can_go_where_they_respawn() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_has_no_ground_waits_until_they_can_go_where_they_respawn",
            || {
                riding(|r| {
                    let left = [400.5, 90.0, 400.5];
                    r.s.standing[0].1 = left;
                    let place = Place {
                        left,
                        ..there(On::Carriage(TRAIN + 1, 0))
                    };
                    r.s.player_data.insert(KEY.into(), save(&place));
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    for _ in 0..60 {
                        r.tick();
                        assert!(BACK.with_borrow(|b| b.contains_key(&1)), "held");
                        assert_ne!(r.told(), Some(Vec::new()), "not let go");
                        assert_eq!(r.at(), left);
                    }
                    // Their respawn point over nothing as well.
                    r.s.respawn = Some([8.5, 70.0, 8.5]);
                    (0..20).for_each(|_| r.tick());
                    assert!(r.s.level_teleports.is_empty(), "not into the void");
                    assert!(BACK.with_borrow(|b| b.contains_key(&1)), "held");
                    let stone = r.s.state("minecraft:stone");
                    r.s.blocks.insert([8, 66, 8], stone);
                    (0..10).for_each(|_| r.tick());
                    let went = r.s.level_teleports.last().unwrap();
                    assert_eq!(went.2, [8.5, 67.0, 8.5], "on the ground there");
                    assert_eq!(r.told(), Some(Vec::new()), "let go");
                    assert!(BACK.with_borrow(HashMap::is_empty));
                });
            },
        );
    }

    #[test]
    fn who_comes_back_to_a_train_far_on_is_taken_to_it() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_comes_back_to_a_train_far_on_is_taken_to_it",
            || {
                riding(|r| {
                    let on = r.at();
                    let left = on.map(|v| v - 30.0);
                    r.s.standing[0].1 = left;
                    let place = Place {
                        on: On::Carriage(TRAIN, 0),
                        at: [0.5, 1.0, 0.5],
                        seat: None,
                        left,
                    };
                    r.s.player_data.insert(KEY.into(), save(&place));
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    r.tick();
                    assert_eq!(r.at(), on);
                    r.tick();
                    // The game has them on the stand it saved with them.
                    r.s.standing[0].1 = [left[0], left[1] + 0.6, left[2]];
                    r.s.sent.clear();
                    r.tick();
                    assert_eq!(r.at(), on);
                    let carrier = colliders::carrier(0, Owner::Carriage(r.train, 0)).unwrap();
                    assert_eq!(r.told().unwrap()[..4], carrier.id().to_le_bytes(), "again");
                });
            },
        );
    }

    #[test]
    fn who_left_seated_sits_down_once_their_client_is_there() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_left_seated_sits_down_once_their_client_is_there",
            || {
                riding(|r| {
                    let player = r.s.player(1).unwrap();
                    let at = Target {
                        train: r.train,
                        car: 0,
                        local: [1, 0, 0],
                    };
                    let left = r.at();
                    let on = On::Carriage(TRAIN, 0);
                    let seat = Some(at.local);
                    let place = Place {
                        on,
                        at: on_seat(at.local),
                        seat,
                        left,
                    };
                    r.s.player_data.insert(KEY.into(), save(&place));
                    logged_in(&mut r.s, player);
                    r.tick();
                    assert!(riding::is_free(at), "not before");
                    answered(1);
                    r.tick();
                    assert!(!riding::is_free(at));
                    // Leaving again frees it, and the train saves nothing of them.
                    riding::logged_out(&mut r.s, 1);
                    assert!(riding::is_free(at));
                    assert!(riding::riders_of(r.train).is_empty());
                });
            },
        );
    }

    #[test]
    fn who_left_on_a_train_taken_apart_stands_on_the_ground() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_left_on_a_train_taken_apart_stands_on_the_ground",
            || {
                riding(|r| {
                    let left = [40.5, 90.0, 40.5];
                    r.s.place([40, 69, 40], crate::glue::trains::test_server::STONE);
                    r.s.standing[0].1 = left;
                    let place = Place {
                        left,
                        ..there(On::Carriage(TRAIN + 1, 0))
                    };
                    r.s.player_data.insert(KEY.into(), save(&place));
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    r.tick();
                    assert_eq!(r.at(), [40.5, 70.0, 40.5]);
                    assert_eq!(r.told(), Some(Vec::new()), "let go");
                });
            },
        );
    }

    #[test]
    fn who_comes_back_elsewhere_stays_there() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_comes_back_elsewhere_stays_there",
            || {
                riding(|r| {
                    let place = Place {
                        left: r.at().map(|v| v + 5.0),
                        ..there(On::Carriage(TRAIN, 0))
                    };
                    r.s.player_data.insert(KEY.into(), save(&place));
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    assert!(BACK.with_borrow(HashMap::is_empty));
                    assert_eq!(r.told(), None);
                });
            },
        );
    }
}
