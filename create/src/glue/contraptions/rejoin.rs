//! Players who leave on a moving structure and come back (`create_engine::rejoin`): their structure
//! and place on it, standing or on a seat, are kept in their own data as they log out and as the
//! world is saved. Back in the world, their client holds them where they are until it has the
//! structure and puts them on it as it is drawn; the server takes them along if it went on, and
//! seats them once the client says they are there. Create forgets both. On a cart's structure only a
//! seat is kept: the game sends the cart itself. So is a seat block in the world as it is saved: a
//! dedicated server leaves out what its players ride until they leave, and it may be killed first.

use super::super::server::ServerLevel;
use super::super::world::{known_level_index, level_id, with_world};
use super::colliders::{self, Owner};
use super::contacts::{self, Placing};
use super::{footing, moving_seats, seats};
use crate::glue::names::Named as _;
use crate::glue::trains::{self, riding};
use crate::platform::{
    Compound, Dist, EntityRef, HostBlockStates as _, PlayerRef, ServerHost, Tag,
};
use create_engine::collider::Aabb;
use create_engine::rejoin::{
    self, Arrival, Budget, Cell, Found, Lanes, Rest, Said, Stands, Step, Touched, Waiting,
};
use create_engine::train_controls::Target;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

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
pub(super) enum On {
    Anchor([i32; 3], u8),
    Gantry([i32; 3]),
    /// The train's durable key and the carriage.
    Carriage(u128, u16),
    /// The cart's UUID.
    Cart(u128),
    /// No structure: the seat block at this place in the world.
    Seat([i32; 3]),
}

/// A player's place on a structure, or a mob's on its seat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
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
    /// Their client has the level around them: seated before, it would not show them so.
    loaded: bool,
    footing: Option<EntityRef>,
    /// It was logged why they can't be put where they respawn yet.
    refused: bool,
}

thread_local! {
    /// What each player's client last told of their place on a structure.
    static SAID: RefCell<HashMap<u128, Said>> = RefCell::new(HashMap::new());
    /// How many more words of it each client may send.
    static HEARD: RefCell<HashMap<u128, Budget>> = RefCell::new(HashMap::new());
    /// The structure the server itself last had each player on.
    static TOUCHED: RefCell<HashMap<u128, Touched>> = RefCell::new(HashMap::new());
    /// Where the structures stood of late, by carrier.
    static STOOD: RefCell<HashMap<u32, Stood>> = RefCell::new(HashMap::new());
    /// The players on structures, how many ticks ago one last carried them, and their level.
    static ON: RefCell<HashMap<u128, (Place, u32, usize)>> = RefCell::new(HashMap::new());
    static BACK: RefCell<HashMap<u128, Back>> = RefCell::new(HashMap::new());
    /// The seats trains saved players on who have not logged in since, and where each stood.
    static SEATED: RefCell<HashMap<u128, (Target, [f64; 3])>> = RefCell::new(HashMap::new());
    /// The players' entities who are back, and for how many ticks more no fall counts: the one
    /// they left in, or the way to where their client has the structure by now. Those put on its
    /// blocks as it stopped only until they stand there, and where that is.
    static SPARED: RefCell<HashMap<u32, Spared>> = RefCell::new(HashMap::new());
    /// How long each player has stood on a structure, and their entity.
    static RESTS: RefCell<HashMap<u128, (u32, Rest)>> = RefCell::new(HashMap::new());
    /// Where each player was a tick ago, and whether something took them there from far away.
    static ARRIVED: RefCell<HashMap<u128, Arrival>> = RefCell::new(HashMap::new());
    /// The players between their login and their logout. As the game stops they log out before the
    /// last save, which still lists them: what they left with stays.
    static HERE: RefCell<HashSet<u128>> = RefCell::new(HashSet::new());
}

const SPARES: u8 = 40;

struct Spared {
    ticks: u8,
    put: Option<[f64; 3]>,
}

/// Whether the player `entity` comes back to a structure, or did just now, or stands on one. After
/// a stutter their moves come at once, and take them as far down as it went meanwhile.
pub fn spares_fall(entity: u32) -> bool {
    SPARED.with_borrow(|s| s.contains_key(&entity))
        || RESTS.with_borrow(|r| r.values().any(|(e, r)| *e == entity && r.no_fall()))
}

struct Stood {
    dim: usize,
    stands: Stands,
    /// From its blocks' space to its carrier's frame.
    shift: [f64; 3],
}

pub fn world_closed() {
    SAID.with_borrow_mut(HashMap::clear);
    HEARD.with_borrow_mut(HashMap::clear);
    TOUCHED.with_borrow_mut(HashMap::clear);
    STOOD.with_borrow_mut(HashMap::clear);
    ON.with_borrow_mut(HashMap::clear);
    BACK.with_borrow_mut(HashMap::clear);
    SEATED.with_borrow_mut(HashMap::clear);
    SPARED.with_borrow_mut(HashMap::clear);
    RESTS.with_borrow_mut(HashMap::clear);
    ARRIVED.with_borrow_mut(HashMap::clear);
    HERE.with_borrow_mut(HashSet::clear);
}

impl On {
    fn of(dim: usize, owner: Owner) -> Option<On> {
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
            Owner::Cart(cart) => On::Cart(trains::cart_uuid(dim, cart)?),
        })
    }

    /// The structure in level `lv`, not a carriage; none if its cart isn't there.
    fn owner(self, lv: &ServerLevel<'_>) -> Option<Owner> {
        match self {
            On::Anchor(at, n) => Some(Owner::Anchor(at, n)),
            On::Gantry(key) => Some(Owner::Gantry(key)),
            On::Cart(cart) => trains::cart_by_uuid(lv, cart).map(Owner::Cart),
            On::Carriage(..) | On::Seat(_) => None,
        }
    }
}

impl Place {
    /// The seat at `seat` of the structure `owner`, whose rider is at `left`.
    pub(super) fn on_seat(
        dim: usize,
        owner: Owner,
        seat: [i32; 3],
        left: [f64; 3],
    ) -> Option<Place> {
        Some(Place {
            on: On::of(dim, owner)?,
            at: on_seat(seat),
            seat: Some(seat),
            left,
        })
    }

    /// The structure, if it stands in level `lv` now, and the seat; else whether it could: its
    /// anchor's chunk ticks, or its cart's, or the one the rider at `left` is in.
    pub(super) fn seat_now(
        &self,
        lv: &ServerLevel<'_>,
        left: [f64; 3],
    ) -> Result<(Owner, [i32; 3]), Found> {
        let owner = self.on.owner(lv);
        if let (Some(owner), Some(seat)) = (owner, self.seat)
            && colliders::pose(lv.dim, owner).is_some()
        {
            return Ok((owner, seat));
        }
        let cart = match owner {
            Some(Owner::Cart(cart)) => lv.host.entity(cart),
            _ => None,
        };
        let at = cart.and_then(|c| c.position(&*lv.host)).unwrap_or(left);
        let cell = match self.on {
            // A cabin's key is no place.
            On::Anchor(at, _) if !create_engine::cabin::is_key(at) => at,
            _ => at.map(|v| v.floor() as i32),
        };
        let ticking = lv.level.entity_ticking(&*lv.host, cell) == Some(true);
        Err(Found::Missing { ticking })
    }
}

fn doubles(v: [f64; 3]) -> Tag {
    Tag::List(v.map(|v| Tag::Double(v.to_bits())).to_vec())
}

fn ints(uuid: u128) -> [i32; 4] {
    [96, 64, 32, 0].map(|by| (uuid >> by) as u32 as i32)
}

pub(super) fn save(p: &Place) -> Tag {
    let (kind, id) = match p.on {
        On::Anchor([x, y, z], n) => (0, vec![x, y, z, i32::from(n)]),
        On::Gantry([x, y, z]) => (1, vec![x, y, z, 0]),
        On::Carriage(key, car) => (2, [&ints(key)[..], &[i32::from(car)]].concat()),
        On::Cart(cart) => (3, ints(cart).to_vec()),
        On::Seat(at) => (4, at.to_vec()),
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

pub(super) fn load(tag: &Tag) -> Option<Place> {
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
    let uuid = |key: [i32; 4]| key.iter().fold(0, |k, v| k << 32 | u128::from(*v as u32));
    let on = match (c.get(&"Kind".into())?, ints("Structure")?) {
        (Tag::Int(0), &[x, y, z, n]) => On::Anchor([x, y, z], u8::try_from(n).ok()?),
        (Tag::Int(1), &[x, y, z, _]) => On::Gantry([x, y, z]),
        (Tag::Int(2), &[a, b, c, d, car]) => {
            On::Carriage(uuid([a, b, c, d]), u16::try_from(car).ok()?)
        }
        (Tag::Int(3), &[a, b, c, d]) => On::Cart(uuid([a, b, c, d])),
        (Tag::Int(4), &[x, y, z]) => On::Seat([x, y, z]),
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

/// The level `e` is in.
fn dim_of(host: &dyn ServerHost, e: EntityRef) -> Option<usize> {
    known_level_index(e.level(host)?.dimension().id(host)?)
}

/// The client of `player` told of their place on a structure: heard as far as its budget goes.
pub fn said(host: &dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let uuid = player.uuid();
    let heard = HEARD.with_borrow_mut(|h| h.entry(uuid).or_default().spend());
    // Told once, that they got off is always heard.
    if !heard && !data.is_empty() {
        return;
    }
    let dim = dim_of(host, player.entity());
    SAID.with_borrow_mut(|s| match (decode(data), dim) {
        (Some((carrier, at)), Some(dim)) => s.insert(uuid, Said { carrier, at, dim }),
        _ => s.remove(&uuid),
    });
}

/// Whether `player`'s client has them on the structure `carrier` carries. After a stutter the server
/// may still have them on their way back to it.
pub fn says_on(player: u128, carrier: u32) -> bool {
    SAID.with_borrow(|s| s.get(&player).is_some_and(|s| s.carrier == carrier))
}

/// The place in blocks' space `at` of a structure, in the frame of its boxes.
fn framed(at: [f64; 3], shift: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| at[i] - 0.5 + shift[i])
}

/// The place `player` in level `dim` has on a structure, the server having them at `left`
/// ([`rejoin::taken`]): one the server had them on, refined by what their client says.
fn stands(player: u128, dim: usize, left: [f64; 3]) -> Option<Place> {
    let touched = TOUCHED.with_borrow(|t| t.get(&player).copied());
    let said = SAID.with_borrow(|s| s.get(&player).copied());
    let carrier = touched?.carrier;
    let (_, owner) = colliders::owner_of(carrier).filter(|(d, _)| *d == dim)?;
    let near = |at: [f64; 3], own: [f64; 3]| {
        let had = STOOD.with_borrow(|s| {
            let s = s.get(&carrier).filter(|s| s.dim == dim);
            s.is_some_and(|s| s.stands.had(framed(at, s.shift), left))
        });
        had && colliders::fits(dim, owner, at, BODY).is_some()
            && colliders::clear(dim, owner, own, at, BODY)
    };
    let (_, at) = rejoin::taken(touched, said, dim, near)?;
    Some(Place {
        on: On::of(dim, owner)?,
        at,
        seat: None,
        left,
    })
}

/// Where `player` stands on the structure of `carrier`, for all their client says.
pub fn stands_on(lv: &ServerLevel<'_>, player: PlayerRef, carrier: u32) -> Option<[f64; 3]> {
    let (host, e, uuid) = (&*lv.host, player.entity(), player.uuid());
    let on = SAID.with_borrow(|s| s.get(&uuid).is_some_and(|s| s.carrier == carrier))
        && TOUCHED.with_borrow(|t| t.get(&uuid).is_some_and(|t| t.carrier == carrier))
        && e.is_alive(host) == Some(true)
        && e.is_passenger(host) != Some(true)
        && player.is_spectator(host) != Some(true);
    let at = e.position(host).filter(|_| on)?;
    let last = || {
        let frozen =
            RESTS.with_borrow(|r| r.get(&uuid).is_some_and(|r| r.1.frozen(true, Some(at))));
        let (place, _, dim) = ON
            .with_borrow(|o| o.get(&uuid).copied())
            .filter(|_| frozen)?;
        let (_, owner) = colliders::owner_of(carrier).filter(|(d, _)| *d == dim)?;
        (On::of(dim, owner) == Some(place.on)).then_some(place)
    };
    stands(uuid, lv.dim, at).or_else(last).map(|p| p.at)
}

/// The server's own look at whether a player at `feet` in level `lv` stood on one of the
/// structures `placed` in the last ticks (`said` first), and where.
fn touches<'a>(
    dim: usize,
    placed: impl IntoIterator<Item = &'a Placing>,
    feet: [f64; 3],
    said: Option<u32>,
    arrives: bool,
) -> Option<Touched> {
    let mut placed: Vec<_> = placed.into_iter().filter(|p| p.held.is_none()).collect();
    placed.sort_by_key(|p| Some(p.carrier.id()) != said);
    STOOD.with_borrow(|stood| {
        placed.into_iter().find_map(|p| {
            let s = stood.get(&p.carrier.id()).filter(|s| s.dim == dim)?;
            if !colliders::upright(p.rotation) {
                return None;
            }
            let fits = |at| rejoin::floor_under(&p.shape.boxes, at, BODY);
            let reach = p.shape.reach + 2.0;
            let place = if arrives {
                s.stands.under_now(feet, reach, fits)
            } else {
                s.stands.under(feet, reach, fits)
            }?;
            Some(Touched {
                carrier: p.carrier.id(),
                dim,
                ago: 0,
                at: [0, 1, 2].map(|i| place[i] + 0.5 - s.shift[i]),
            })
        })
    })
}

/// The place on a structure a player came to from far away, and where that is, once the structure is
/// there: it is among those `placed`, or, since they came, those `loaded` in this tick. Their client
/// has to get it yet, and the server takes its word for how they fall meanwhile.
fn arrives(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    placed: &[Placing],
    loaded: &[&Placing],
) -> Option<(Place, [f64; 3])> {
    let (host, e) = (&*lv.host, player.entity());
    ARRIVED.with_borrow_mut(|a| {
        let a = a.get_mut(&player.uuid())?;
        let (at, now) = a.came()?;
        // Who crossed a portal on a train's seat sits down on it again by itself.
        if e.is_passenger(host) == Some(true)
            || player.abilities(host).is_some_and(|a| a.flying)
            || riding::crosses_to(player.uuid()).is_some()
        {
            a.done();
            return None;
        }
        let touched = if now {
            touches(lv.dim, placed, at, None, true)
        } else {
            touches(lv.dim, loaded.iter().copied(), at, None, true)
        }?;
        a.done();
        // A stutter's moves come at once, and may take a rider as far on what they ride.
        if says_on(player.uuid(), touched.carrier) {
            return None;
        }
        let place = Place {
            on: On::of(lv.dim, colliders::owner_of(touched.carrier)?.1)?,
            at: touched.at,
            seat: None,
            left: at,
        };
        Some((place, at))
    })
}

/// Forgets what a player's client said and where the server had them: they left their level or
/// died.
fn forget(uuid: u128) {
    SAID.with_borrow_mut(|s| s.remove(&uuid));
    TOUCHED.with_borrow_mut(|t| t.remove(&uuid));
    ON.with_borrow_mut(|o| o.remove(&uuid));
    RESTS.with_borrow_mut(|r| r.remove(&uuid));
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
        return Place::on_seat(lv.dim, owner, seat, left);
    }
    stands(player.uuid(), lv.dim, left)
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
    let players = lv.players();
    for player in &players {
        if let Some(at) = player.entity().position(&*lv.host) {
            ARRIVED.with_borrow_mut(|a| a.entry(player.uuid()).or_default().tick(lv.dim, at));
        }
    }
    if placed.is_empty()
        && ON.with_borrow(HashMap::is_empty)
        && BACK.with_borrow(HashMap::is_empty)
        && SPARED.with_borrow(HashMap::is_empty)
        && SAID.with_borrow(HashMap::is_empty)
        && TOUCHED.with_borrow(HashMap::is_empty)
        && HEARD.with_borrow(HashMap::is_empty)
        && RESTS.with_borrow(HashMap::is_empty)
    {
        return;
    }
    let loads = |p: &&Placing| !STOOD.with_borrow(|s| s.contains_key(&p.carrier.id()));
    let loaded: Vec<_> = placed.iter().filter(loads).collect();
    stood(lv.dim, placed);
    let watched = players.len() > 1;
    let mut standing: HashMap<u32, contacts::Standing> = HashMap::new();
    for player in players {
        let uuid = player.uuid();
        HEARD.with_borrow_mut(|h| h.get_mut(&uuid).map(Budget::tick));
        // Who came from another level stands on nothing of the last one.
        let elsewhere = SAID.with_borrow(|s| s.get(&uuid).is_some_and(|s| s.dim != lv.dim))
            || TOUCHED.with_borrow(|t| t.get(&uuid).is_some_and(|t| t.dim != lv.dim))
            || ON.with_borrow(|o| o.get(&uuid).is_some_and(|o| o.2 != lv.dim));
        if elsewhere {
            forget(uuid);
        }
        if let Some(back) = BACK.with_borrow_mut(|b| b.remove(&uuid)) {
            if let Some(back) = comes_back(lv, player, back) {
                BACK.with_borrow_mut(|b| b.insert(uuid, back));
            }
            continue;
        }
        let e = player.entity();
        SPARED.with_borrow_mut(|s| {
            if let Some(Spared { ticks, put }) = s.get_mut(&e.id()) {
                *ticks -= 1;
                let on_ground = e.on_ground(&*lv.host) == Some(true);
                let lands = put
                    .zip(e.position(&*lv.host))
                    .is_some_and(|(put, at)| rejoin::landed(put, at, on_ground));
                if *ticks == 0 || lands {
                    s.remove(&e.id());
                }
            }
        });
        let there =
            e.is_alive(&*lv.host) == Some(true) && player.is_spectator(&*lv.host) != Some(true);
        if !there {
            forget(uuid);
            continue;
        }
        if let Some((place, at)) = arrives(lv, player, placed, &loaded) {
            waits(&mut *lv.host, player, place, at);
            continue;
        }
        let feet = e.position(&*lv.host);
        let said = SAID.with_borrow(|s| s.get(&uuid).map(|s| s.carrier));
        let seen = feet
            .filter(|_| e.is_passenger(&*lv.host) != Some(true))
            .and_then(|feet| touches(lv.dim, placed, feet, said, false));
        let sees = seen.is_some();
        if let Some(feet) = feet.filter(|_| seen.is_some_and(|s| Some(s.carrier) == said)) {
            RESTS.with_borrow_mut(|r| {
                if let Some((_, rest)) = r.get_mut(&uuid) {
                    rest.found(feet);
                }
            });
        }
        let rides = said.is_some_and(|c| placed.iter().any(|p| p.carrier.id() == c));
        let frozen = RESTS.with_borrow(|r| r.get(&uuid).is_some_and(|r| r.1.frozen(rides, feet)));
        TOUCHED.with_borrow_mut(|t| match seen {
            Some(seen) => {
                t.insert(uuid, seen);
            }
            None => {
                if let Some(last) = t.get_mut(&uuid) {
                    last.ago += 1;
                    if last.ago > rejoin::LATE && !frozen {
                        t.remove(&uuid);
                    }
                }
            }
        });
        // After a stutter their client is ahead of the structure here, or behind it.
        let touched = TOUCHED.with_borrow(|t| t.get(&uuid).map(|t| t.carrier));
        let stands = match said {
            None if sees => None,
            _ => Some(touched.is_some() && touched == said),
        };
        let no_fall = RESTS.with_borrow_mut(|r| {
            let mut rest = r.remove(&uuid).unwrap_or_default().1;
            let feet = feet.map(|at| (at, e.on_ground(&*lv.host) == Some(true)));
            rest.tick(stands, rides, feet);
            if sees || !rest.over() {
                r.insert(uuid, (e.id(), rest));
            }
            rest.no_fall()
        });
        if no_fall {
            let _ = e.reset_fall_distance(&mut *lv.host);
        }
        let now = place(lv, player);
        let in_air = || {
            e.on_ground(&*lv.host) != Some(true)
                && !player.abilities(&*lv.host).is_some_and(|a| a.flying)
        };
        ON.with_borrow_mut(|on| {
            if let Some(now) = now {
                on.insert(uuid, (now, 0, lv.dim));
            } else if let Some((place, ago, _)) = on.get_mut(&uuid) {
                *ago += 1;
                match feet {
                    Some(at) if frozen || rejoin::still_on(*ago, in_air()) => place.left = at,
                    _ => {
                        on.remove(&uuid);
                    }
                }
            }
            // Off its floor for a tick or two, as on a bump, they still go along; not in a jump, of
            // which their client tells at once.
            if let Some((place, ago, _)) = on.get(&uuid)
                && let Some(carrier) = touched.filter(|c| watched && says_on(uuid, *c))
                && place.seat.is_none()
                && *ago < 3
            {
                standing
                    .entry(carrier)
                    .or_default()
                    .push((e.id(), place.at));
            }
        });
    }
    for p in placed.iter().filter(|p| p.held.is_none()) {
        let on = standing.remove(&p.carrier.id()).unwrap_or_default();
        contacts::set_standing(&mut *lv.host, p.carrier, on);
    }
}

/// Where `player` is on a structure as the game writes them, or was to come back to.
fn to_keep(host: &dyn ServerHost, player: PlayerRef) -> Option<Place> {
    let uuid = player.uuid();
    let back = BACK.with_borrow(|b| b.get(&uuid).map(|b| (b.put, b.place)));
    if let Some((left, place)) = back {
        return Some(Place { left, ..place });
    }
    let e = player.entity();
    let dim = dim_of(host, e)?;
    if let Some(at) = riding::crosses_to(uuid)
        && e.is_alive(host) == Some(true)
    {
        let owner = Owner::Carriage(at.train, usize::from(at.car));
        return Place::on_seat(dim, owner, at.local, e.position(host)?);
    }
    if let Some(seat) = seats::under(host, dim, e) {
        return Some(Place {
            on: On::Seat(seat),
            at: on_seat(seat),
            seat: Some([0; 3]),
            left: e.position(host)?,
        });
    }
    let (on, _, _) = ON.with_borrow(|on| on.get(&uuid).copied().filter(|on| on.2 == dim))?;
    let Some(now) = e.position(host) else {
        return Some(on);
    };
    // Their last moves may have come since the level's last tick.
    Some(stands(uuid, dim, now).unwrap_or(Place {
        left: if rejoin::came_back_there(on.left, now) {
            now
        } else {
            on.left
        },
        ..on
    }))
}

/// Puts the place of `player` in the data the game is about to write of them, or takes out the
/// one an earlier save left there. A seat in the world goes with who `leaves` as the game saves
/// what they ride, which a dedicated server does only then.
fn keep(host: &mut dyn ServerHost, player: PlayerRef, leaves: bool) {
    let place = to_keep(&*host, player)
        .filter(|p| !leaves || !matches!(p.on, On::Seat(_)))
        .map(|p| save(&p));
    let _ = player.set_persistent_data_key(host, &KEY.into(), place.as_ref());
}

/// The world is about to be saved, its players with it: each one's place is saved too, as nobody
/// logs out of a game that is killed.
pub fn save_starts(host: &mut dyn ServerHost) {
    for player in host.players().server_players() {
        if HERE.with_borrow(|h| h.contains(&player.uuid())) {
            keep(host, player, false);
        }
    }
}

/// A player logs out: their place on a structure goes with them.
pub fn logged_out(host: &mut dyn ServerHost, player: u128) {
    if let Some(p) = host.player(player) {
        keep(host, p, true);
        SPARED.with_borrow_mut(|s| s.remove(&p.entity().id()));
    }
    forget(player);
    HERE.with_borrow_mut(|h| h.remove(&player));
    ARRIVED.with_borrow_mut(|a| a.remove(&player));
    HEARD.with_borrow_mut(|h| h.remove(&player));
    let back = BACK.with_borrow_mut(|b| b.remove(&player));
    if let Some(footing) = back.and_then(|b| b.footing) {
        footing::remove(host, footing);
    }
}

/// A player is back: they wait for the structure they left on.
pub fn logged_in(host: &mut dyn ServerHost, player: PlayerRef) {
    HERE.with_borrow_mut(|h| h.insert(player.uuid()));
    let kept = player
        .persistent_data(&*host)
        .and_then(|d| d.get(&KEY.into()).cloned());
    let seated = SEATED.with_borrow_mut(|s| s.remove(&player.uuid()));
    let there = player.entity().position(&*host);
    let Some(kept) = kept else {
        // Who got off and left before the game was killed is elsewhere.
        if let (Some((at, stood)), Some(there)) = (seated, there)
            && rejoin::came_back_there(stood, there)
        {
            seated_on(host, player, at);
        }
        return;
    };
    let _ = player.set_persistent_data_key(host, &KEY.into(), None);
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
    let left = player.entity().position(&*host);
    if let Some((left, place)) =
        left.and_then(|left| Some((left, Place::on_seat(0, owner, at.local, left)?)))
    {
        waits(host, player, place, left);
    }
}

/// A train saved a player on its seat `at`, which stands at `stood`, and they are not here yet.
pub fn seat_kept(player: u128, at: Target, stood: [f64; 3]) {
    SEATED.with_borrow_mut(|s| s.insert(player, (at, stood)));
}

fn waits(host: &mut dyn ServerHost, player: PlayerRef, place: Place, put: [f64; 3]) {
    tell(host, player, 0, place.at);
    let back = Back {
        place,
        waiting: Waiting::default(),
        put,
        answered: false,
        loaded: false,
        footing: None,
        refused: false,
    };
    BACK.with_borrow_mut(|b| b.insert(player.uuid(), back));
    spare(host, player.entity());
}

/// No fall counts for a player who comes back to a structure, nor for a while: the last moves of
/// their client are still on their way.
fn spare(host: &mut dyn ServerHost, player: EntityRef) {
    let _ = player.reset_fall_distance(host);
    SPARED.with_borrow_mut(|s| {
        s.insert(
            player.id(),
            Spared {
                ticks: SPARES,
                put: None,
            },
        )
    });
}

/// Nor for one the server put at `at`, on the blocks of the structure they rode, until they stand
/// there.
pub fn docks(host: &mut dyn ServerHost, player: PlayerRef, at: [f64; 3]) {
    let e = player.entity();
    let _ = e.reset_fall_distance(host);
    SPARED.with_borrow_mut(|s| {
        s.insert(
            e.id(),
            Spared {
                ticks: SPARES,
                put: Some(at),
            },
        )
    });
    RESTS.with_borrow_mut(|r| r.remove(&player.uuid()));
}

/// Where a player put at `at` on their `platform`'s boxes is beside the blocks they would be in.
pub fn beside_blocks(lv: &ServerLevel<'_>, platform: &[Aabb], at: [f64; 3]) -> [f64; 3] {
    let [half, height] = BODY;
    let near = [
        at[0] - 3.0 * half,
        at[1],
        at[2] - 3.0 * half,
        at[0] + 3.0 * half,
        at[1] + height,
        at[2] + 3.0 * half,
    ];
    let blocks = crate::glue::collision_boxes(lv.level, &*lv.host, near).unwrap_or_default();
    create_engine::collider::beside(platform, &blocks, at, BODY)
}

/// A player's client finished loading the level around them.
pub fn client_loaded(player: u128) {
    BACK.with_borrow_mut(|b| {
        if let Some(b) = b.get_mut(&player) {
            b.loaded = true;
        }
    });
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

fn find(lv: &mut ServerLevel<'_>, place: &mut Place, player: EntityRef) -> (Found, Option<There>) {
    let there = match place.on {
        On::Anchor(..) | On::Gantry(_) => {
            let owner = place.on.owner(lv);
            owner.and_then(|owner| standing(lv, owner, place))
        }
        On::Cart(_) => match place.on.owner(lv) {
            // It is there, but its structure isn't placed yet.
            Some(cart) => match standing(lv, cart, place) {
                None => return (Found::Away, None),
                there => there,
            },
            None => None,
        },
        On::Seat(at) if lv.level.entity_ticking(&*lv.host, at) == Some(true) => {
            return (Found::Gone, None);
        }
        On::Seat(_) => None,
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
    // The game had them on it still.
    if matches!(back.place.on, On::Seat(_)) && e.is_passenger(&*lv.host) == Some(true) {
        done(lv);
        return None;
    }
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
        let seat = back.place.seat;
        if let Some(block) = seat.and_then(|_| seat_block(lv, back.place.left)) {
            if !back.loaded {
                back.footing = held(lv, last, back.put);
                return Some(back);
            }
            done(lv);
            seats::sit_down(lv, block, e);
            return None;
        }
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

/// The free seat block in the world where the seat a rider `left` on was.
pub(super) fn seat_block(lv: &ServerLevel<'_>, left: [f64; 3]) -> Option<[i32; 3]> {
    let block = [left[0], left[1] + 0.5, left[2]].map(|v| v.floor() as i32);
    (seats::is_seat(lv, block) && !seats::occupied(lv.dim, block)).then_some(block)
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

/// Where a player or mob at `at` in level `lv` stands: on the ground below, out of harm and of the way
/// of trains ([`rejoin::ground`]).
pub(super) fn ground(lv: &mut ServerLevel<'_>, at: [f64; 3]) -> Option<[f64; 3]> {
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
        let cart = there(On::Cart(u128::MAX - 7));
        let block = there(On::Seat([-5, 64, 9]));
        for place in [anchor, there(On::Gantry([1, -2, 3])), seat, cart, block] {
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
        /// The carriage's blocks, of stone.
        blocks: Vec<[i32; 3]>,
    }

    impl Ride {
        fn stands(&mut self, at: [f64; 3]) {
            let owner = Owner::Carriage(self.train, 0);
            let carrier = colliders::Carrier::Own(colliders::CARRIAGE);
            let stone = super::super::num(self.s.state(crate::glue::trains::test_server::STONE));
            let blocks: Vec<_> = self.blocks.iter().map(|b| (*b, stone)).collect();
            let hash = colliders::blocks_hash(&blocks);
            let floor = || blocks.clone();
            let pose = Pose::translated(at);
            let mut lv = self.s.level();
            colliders::place(
                &mut lv,
                owner,
                carrier,
                pose,
                hash,
                floor,
                super::super::unnum,
            );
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
            self.tells(&encode(carrier.id(), at));
        }

        fn tells(&self, data: &[u8]) {
            HEARD.with_borrow_mut(|h| h.remove(&1));
            said(&self.s, self.s.player(1).unwrap(), data);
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

    const BENCH: &str = "example:bench";

    fn riding(test: impl FnOnce(&mut Ride)) {
        let (mut s, mut world) = TestServer::with_extra_states(&[], &[(BENCH, 0)], |r| {
            r.block_key(BENCH);
            crate::api::contraptions::register_seat(r, BENCH).unwrap();
            contacts::register(r);
        });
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
            let blocks = vec![[0, 0, 0], [1, 0, 0]];
            let mut ride = Ride { s, train, blocks };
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
    fn the_others_are_told_where_a_player_stands_on_a_train() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::the_others_are_told_where_a_player_stands_on_a_train",
            || {
                riding(|r| {
                    let carrier = colliders::carrier(0, Owner::Carriage(r.train, 0)).unwrap();
                    let at = [0.75, 1.0, 0.5];
                    r.says(at);
                    r.tick();
                    let told = |r: &mut Ride| contacts::standing_for_test(&mut r.s, carrier);
                    assert_eq!(told(r), [], "nobody else to tell");
                    r.s.fake.join(2, 102);
                    r.s.standing.push((2, [900.0, 64.0, 0.0]));
                    r.s.online = vec![1, 2];
                    r.tick();
                    assert_eq!(told(r), [(101, at)]);
                    // Off its floor for a moment, then for good.
                    let floor = r.at();
                    r.s.standing[0].1[1] += 9.0;
                    let player = r.s.player(1).unwrap().entity();
                    player.set_on_ground(&mut r.s, false).unwrap();
                    r.tick();
                    assert_eq!(told(r), [(101, at)]);
                    (0..4).for_each(|_| r.tick());
                    assert_eq!(told(r), []);
                    // A jump: the server had the train under their feet a tick ago still.
                    r.s.standing[0].1 = floor;
                    r.tick();
                    assert_eq!(told(r), [(101, at)]);
                    r.tells(&[]);
                    r.s.standing[0].1[1] += 0.2;
                    r.tick();
                    assert_eq!(told(r), []);
                });
            },
        );
    }

    #[test]
    fn who_rides_a_structure_goes_onto_its_blocks_however_late_their_client_is() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_rides_a_structure_goes_onto_its_blocks_however_late_their_client_is",
            || {
                riding(|r| {
                    let feet = r.at();
                    let down = |by: f64| [feet[0] - 0.5, feet[1] - 1.0 - by, feet[2] - 0.5];
                    let falls = || {
                        let mut fell = 9.0;
                        contacts::fall(crate::platform::LoopSide::Server, 101, &mut fell);
                        fell > 0.0
                    };
                    for (says, late, lands) in [(true, 0, true), (true, 8, true), (false, 8, false)]
                    {
                        forget(1);
                        for tick in 0..12 {
                            r.stands(down(f64::from(tick) / 2.0));
                            if says {
                                r.says([0.9, 1.0, 0.5]);
                            }
                            let sees = f64::from((tick - late).max(0)) / 2.0;
                            r.s.standing[0].1 = [feet[0] + 0.4, feet[1] - sees, feet[2]];
                            r.tick();
                        }
                        r.s.teleports.clear();
                        let owner = Owner::Carriage(r.train, 0);
                        let placed = Pose::translated(down(6.0));
                        colliders::lift_riders(&mut r.s.level(), owner, placed);
                        let to = [feet[0] + 0.4, feet[1] - 6.0 + 1.0 / 16.0, feet[2]];
                        assert_eq!(!r.s.teleports.is_empty(), lands, "{late}");
                        assert_eq!(r.at() == to, lands, "{late}: {:?} {to:?}", r.at());
                        r.tells(&[]);
                        (0..10).for_each(|_| tick(&mut r.s.level(), &[]));
                        assert_eq!(falls(), !lands, "{late}: their last moves");
                        // They stand there, and walk off.
                        r.s.standing[0].1[1] = feet[1] - 6.0;
                        r.s.grounded = true;
                        tick(&mut r.s.level(), &[]);
                        assert!(falls(), "{late}: a fall after");
                        SPARED.with_borrow_mut(HashMap::clear);
                    }
                });
            },
        );
    }

    #[test]
    fn a_seat_in_the_world_stays_where_it_is_as_a_structure_lands() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::a_seat_in_the_world_stays_where_it_is_as_a_structure_lands",
            || {
                riding(|r| {
                    let (feet, body) = (r.at(), r.s.in_reach[0]);
                    let placed = Pose::translated([feet[0] - 0.5, feet[1] - 7.0, feet[2] - 0.5]);
                    let owner = Owner::Carriage(r.train, 0);
                    r.s.teleports.clear();
                    contacts::seats_for_test(&r.s, body);
                    colliders::lift_riders(&mut r.s.level(), owner, placed);
                    assert_eq!((r.s.teleports.as_slice(), r.at()), (&[][..], feet));
                    contacts::players_for_test(&r.s, body);
                    colliders::lift_riders(&mut r.s.level(), owner, placed);
                    assert_eq!(r.s.teleports, [body], "another body goes with it");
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
                    // Not where it never had them: where the server has them on it. And what
                    // their client says no more is so as long as the server has them on it.
                    r.stands([feet[0] - 0.5, feet[1] - 1.0, feet[2] - 0.5]);
                    r.s.standing[0].1 = feet;
                    r.says([9.5, 1.0, 0.5]);
                    r.tick();
                    assert_eq!(r.kept().map(|k| k.at), Some(at));
                    r.says([0.9, 1.0, 0.5]);
                    r.tells(&[]);
                    r.tick();
                    assert_eq!(r.kept().map(|k| k.at), Some(at));
                    // Off it, none.
                    r.says(at);
                    r.tick();
                    r.s.standing[0].1 = [feet[0], feet[1] - 1.0, feet[2] + 3.0];
                    r.tick();
                    assert_eq!(r.kept(), None);
                });
            },
        );
    }

    #[test]
    fn a_client_is_not_taken_at_its_word_for_a_place_never_stood_on() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::a_client_is_not_taken_at_its_word_for_a_place_never_stood_on",
            || {
                riding(|r| {
                    // On the ground beside the carriage's floor.
                    let on = r.at();
                    r.s.standing[0].1 = [on[0], on[1] - 1.0, on[2] + 1.0];
                    for _ in 0..3 {
                        r.says([0.5, 1.0, 0.5]);
                        r.tick();
                    }
                    assert_eq!(r.kept(), None);
                    // Nor a word past what a client may say in a tick.
                    r.s.standing[0].1 = on;
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    let carrier = colliders::carrier(0, Owner::Carriage(r.train, 0)).unwrap();
                    let player = r.s.player(1).unwrap();
                    for _ in 0..20 {
                        said(&r.s, player, &encode(carrier.id(), [1.5, 1.0, 0.5]));
                    }
                    said(&r.s, player, &encode(carrier.id(), [0.5, 1.0, 0.5]));
                    let last = || SAID.with_borrow(|s| s.get(&1).map(|s| s.at));
                    assert_eq!(last(), Some([1.5, 1.0, 0.5]), "the last word heard");
                    said(&r.s, player, &[]);
                    assert_eq!(last(), None, "they got off");
                });
            },
        );
    }

    #[test]
    fn who_stands_on_a_structure_has_no_fall_once_a_landing_was_counted() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_stands_on_a_structure_has_no_fall_once_a_landing_was_counted",
            || {
                riding(|r| {
                    let on = r.at();
                    let falls = |r: &mut Ride| {
                        r.tick();
                        // What comes next after a stutter, as far as it went.
                        let mut fell = 9.0;
                        contacts::fall(crate::platform::LoopSide::Server, 101, &mut fell);
                        let reset = std::mem::take(&mut r.s.landed);
                        assert_eq!(reset.is_empty(), fell == 9.0);
                        fell == 9.0
                    };
                    let ground = |r: &mut Ride, on| {
                        let player = r.s.player(1).unwrap().entity();
                        player.set_on_ground(&mut r.s, on).unwrap();
                    };
                    ground(r, false);
                    assert!((0..8).all(|_| falls(r)), "their client says nothing");
                    r.says([0.5, 1.0, 0.5]);
                    let first = (0..8).position(|_| !falls(r));
                    assert_eq!(first, Some(4), "their landing comes first");
                    assert!((0..20).all(|_| !falls(r)));
                    r.tells(&[]);
                    assert!((0..20).all(|_| !falls(r)), "not heard from");
                    let jumps = |r: &mut Ride| {
                        r.s.standing[0].1[1] += 0.01;
                        falls(r)
                    };
                    let spared = (0..20).take_while(|_| !jumps(r)).count();
                    assert!((1..=5).contains(&spared), "they jump: {spared}");
                    assert!((0..20).all(|_| jumps(r)));
                    r.s.standing[0].1 = on;
                    ground(r, true);
                    let first = (0..8).position(|_| !falls(r));
                    assert_eq!(first, Some(5), "it left before their client knew");
                    r.tells(&[]);
                    assert!((0..20).map(|_| jumps(r)).last().unwrap());
                    r.says([0.5, 1.0, 0.5]);
                    r.s.standing[0].1 = [on[0], on[1] - 1.0, on[2] + 1.0];
                    assert!((0..4).all(|_| falls(r)), "beside it: a landing");
                    // Who doesn't move doesn't fall, either.
                    (0..100).for_each(|_| r.tick());
                    let ahead = (0..100).take_while(|_| !jumps(r)).count();
                    assert!((20..50).contains(&ahead), "their word alone: {ahead}");
                });
            },
        );
    }

    #[test]
    fn who_was_over_a_floor_but_never_on_it_has_no_place_on_it() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_was_over_a_floor_but_never_on_it_has_no_place_on_it",
            || {
                riding(|r| {
                    // On something a jump's height over the carriage's floor, its client silent.
                    let on = r.at();
                    r.s.standing[0].1 = [on[0], on[1] + 1.2, on[2]];
                    (0..3).for_each(|_| r.tick());
                    assert_eq!(r.kept(), None);
                    // Or telling a place on it.
                    for _ in 0..3 {
                        r.says([0.5, 1.0, 0.5]);
                        r.tick();
                    }
                    assert_eq!(r.kept(), None, "told");
                });
            },
        );
    }

    #[test]
    fn nobody_is_taken_at_their_word_through_a_wall() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::nobody_is_taken_at_their_word_through_a_wall",
            || {
                riding(|r| {
                    // A wall two high on the middle of three blocks; they stand by it.
                    r.blocks = vec![[0, 0, 0], [1, 0, 0], [2, 0, 0], [1, 1, 0], [1, 2, 0]];
                    let at = r.at();
                    let block = [at[0] - 0.5, at[1] - 1.0, at[2] - 0.5];
                    let feet = [block[0] + 0.8, block[1] + 1.0, block[2] + 0.5];
                    r.stands(block);
                    r.s.standing[0].1 = feet;
                    r.says([2.2, 1.0, 0.5]);
                    r.tick();
                    let kept = r
                        .kept()
                        .map(|k| k.at.map(|v| (v * 1000.0).round() / 1000.0));
                    assert_eq!(kept, Some([0.8, 1.0, 0.5]));
                    // On their side of it, their word.
                    r.says([0.6, 1.0, 0.5]);
                    r.tick();
                    assert_eq!(r.kept().map(|k| k.at), Some([0.6, 1.0, 0.5]));
                });
            },
        );
    }

    #[test]
    fn nobody_stands_on_a_structure_of_another_level() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::nobody_stands_on_a_structure_of_another_level",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let train = one_car_train(&mut world);
                world.railway.trains[0].key = TRAIN;
                s.fake.join(1, 101);
                s.online = vec![1];
                s.in_reach = vec![s.player(1).unwrap().entity()];
                contacts::players_for_test(&s, s.in_reach[0]);
                with_test_world(world, || {
                    railway_loaded_for_test();
                    let block = Target {
                        train,
                        car: 0,
                        local: [0; 3],
                    };
                    let (_, at) = riding::place_in(block, [0.0; 3]).unwrap();
                    s.standing
                        .push((1, [at[0] + 0.5, at[1] + 1.0, at[2] + 0.5]));
                    // The carriage stands in level 1 only, where the player stands on it.
                    let owner = Owner::Carriage(train, 0);
                    let carrier = colliders::Carrier::Own(colliders::CARRIAGE);
                    let stone = super::super::num(s.state(crate::glue::trains::test_server::STONE));
                    let floor = || vec![([0, 0, 0], stone), ([1, 0, 0], stone)];
                    let nether = "minecraft:the_nether";
                    let pose = Pose::translated(at);
                    let mut lv = s.level_as(1, nether);
                    colliders::place(&mut lv, owner, carrier, pose, 0, floor, super::super::unnum);
                    s.fake.join(9, 10);
                    let there = colliders::carrier(1, owner).unwrap();
                    let placed = vec![colliders::placing_for_test(there)];
                    tick(&mut s.level_as(1, nether), &placed);
                    assert!(ON.with_borrow(|o| o.get(&1).is_some_and(|o| o.2 == 1)));
                    // A command takes them to the same place in level 0, and their client tells
                    // of their place on it there.
                    let player = s.player(1).unwrap();
                    said(&s, player, &encode(there.id(), [0.5, 1.0, 0.5]));
                    tick(&mut s.level(), &[]);
                    assert!(ON.with_borrow(|o| !o.contains_key(&1)));
                    assert!(TOUCHED.with_borrow(|t| !t.contains_key(&1)));
                    logged_out(&mut s, 1);
                    assert!(!s.player_data.contains_key(&KEY.into()), "kept");
                    // Gone before a tick of level 0: none either.
                    tick(&mut s.level_as(1, nether), &placed);
                    assert!(ON.with_borrow(|o| o.contains_key(&1)));
                    logged_out(&mut s, 1);
                    assert!(!s.player_data.contains_key(&KEY.into()), "kept at once");
                });
                world_closed();
                crate::glue::Subsystem::world_closed(&colliders::Colliders);
                riding::forget();
            },
        );
    }

    /// Nobody logs out of a game that is killed: the save before it kept their place, as leaving
    /// does, and the next one takes it back if they got off.
    #[test]
    fn a_save_keeps_the_place_of_who_is_on_a_structure() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::a_save_keeps_the_place_of_who_is_on_a_structure",
            || {
                riding(|r| {
                    // The fake keeps one player's data.
                    r.s.everyone_leaves();
                    r.s.fake.join(1, 101);
                    let saved = |r: &mut Ride| {
                        save_starts(&mut r.s);
                        r.s.player_data.get(&KEY.into()).and_then(load)
                    };
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    assert_eq!(saved(r), None);
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    let place = saved(r).expect("kept");
                    assert_eq!((place.on, place.seat), (On::Carriage(TRAIN, 0), None));
                    assert_eq!(saved(r), Some(place), "they are on it still");
                    // The game is killed and they come back; saved again while they wait.
                    forget(1);
                    logged_in(&mut r.s, player);
                    let waits = saved(r).expect("kept while they wait");
                    assert_eq!((waits.on, waits.at), (place.on, place.at));
                    assert!(BACK.with_borrow(|b| b.contains_key(&1)), "they wait on");
                    BACK.with_borrow_mut(HashMap::clear);
                    forget(1);
                    assert_eq!(saved(r), None, "they got off");
                    // The game stops: they log out, and its last save still lists them.
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    logged_out(&mut r.s, 1);
                    let left = r.s.player_data.get(&KEY.into()).and_then(load);
                    assert!(left.is_some());
                    assert_eq!(saved(r), left, "what they left with stays");
                });
            },
        );
    }

    #[test]
    fn who_dies_on_a_structure_has_no_place_on_it() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_dies_on_a_structure_has_no_place_on_it",
            || {
                riding(|r| {
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    let me = r.s.player(1).unwrap().entity();
                    r.s.dead.push(me);
                    r.tick();
                    r.s.dead.clear();
                    assert_eq!(r.kept(), None);
                    // Nor what their client said before.
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    r.s.spectators.push(me);
                    r.tick();
                    r.s.spectators.clear();
                    assert_eq!(r.kept(), None, "spectating");
                });
            },
        );
    }

    #[test]
    fn who_falls_behind_a_structure_going_down_fast_keeps_their_place_on_it() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_falls_behind_a_structure_going_down_fast_keeps_their_place_on_it",
            || {
                riding(|r| {
                    let feet = r.at();
                    let block = [feet[0] - 0.5, feet[1] - 1.0, feet[2] - 0.5];
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    // It goes down a block a tick; they fall behind it, and their client says
                    // it carries them no more.
                    r.tells(&[]);
                    for tick in 1..=25 {
                        r.stands([block[0], block[1] - f64::from(tick), block[2]]);
                        r.s.standing[0].1 = [feet[0], feet[1] - 0.6 * f64::from(tick), feet[2]];
                        r.tick();
                    }
                    let kept = r.kept().map(|k| (k.at, k.left));
                    assert_eq!(kept, Some(([0.5, 1.0, 0.5], r.at())));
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
    fn who_leaves_before_they_sit_down_across_a_portal_comes_back_to_their_seat() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_leaves_before_they_sit_down_across_a_portal_comes_back_to_their_seat",
            || {
                riding(|r| {
                    let at = Target {
                        train: r.train,
                        car: 0,
                        local: [1, 0, 0],
                    };
                    riding::tests::crossing(1, at, true);
                    r.s.standing[0].1 = [40.5, 64.0, 0.5];
                    let kept = r.kept().expect("their seat");
                    assert_eq!((kept.seat, kept.left), (Some(at.local), r.at()));
                    riding::logged_out(&mut r.s, 1);
                    r.s.player_data.insert(KEY.into(), save(&kept));
                    let player = r.s.player(1).unwrap();
                    logged_in(&mut r.s, player);
                    r.tick();
                    answered(1);
                    r.tick();
                    assert!(!riding::is_free(at));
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
    fn who_left_seated_on_a_train_taken_apart_sits_on_the_seat_block() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_left_seated_on_a_train_taken_apart_sits_on_the_seat_block",
            || {
                for (seat, sits) in [(None, false), (Some([0; 3]), true)] {
                    riding(|r| {
                        let left = [40.5, 71.9, 40.5];
                        r.s.place([40, 69, 40], crate::glue::trains::test_server::STONE);
                        r.s.place([40, 72, 40], BENCH);
                        r.s.rider = None;
                        r.s.standing[0].1 = left;
                        let place = Place {
                            left,
                            seat,
                            ..there(On::Carriage(TRAIN + 1, 0))
                        };
                        r.s.player_data.insert(KEY.into(), save(&place));
                        let player = r.s.player(1).unwrap();
                        logged_in(&mut r.s, player);
                        r.tick();
                        assert!(!seats::occupied(0, [40, 72, 40]), "not in the level yet");
                        client_loaded(1);
                        (0..10).for_each(|_| r.tick());
                        assert_eq!(seats::occupied(0, [40, 72, 40]), sits);
                        assert_eq!(r.told(), Some(Vec::new()), "let go");
                    });
                }
            },
        );
    }

    /// `save-all` and a crash of a dedicated server, which leaves out of its players what they ride.
    #[test]
    fn who_sat_on_a_seat_as_the_server_died_sits_on_it_again() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_sat_on_a_seat_as_the_server_died_sits_on_it_again",
            || {
                for (taken, rides) in [(false, false), (false, true), (true, false)] {
                    riding(|r| {
                        let block = [40, 72, 40];
                        r.s.place([40, 69, 40], crate::glue::trains::test_server::STONE);
                        r.s.place([40, 71, 40], crate::glue::trains::test_server::STONE);
                        r.s.place(block, BENCH);
                        r.s.rider = None;
                        r.s.standing[0].1 = [40.5, 71.81, 40.5];
                        let player = r.s.player(1).unwrap();
                        HERE.with_borrow_mut(|h| h.insert(1));
                        assert!(seats::sit_down(&mut r.s.level(), block, player.entity()));
                        save_starts(&mut r.s);
                        let kept = r.s.player_data.get(&KEY.into()).cloned();
                        logged_out(&mut r.s, 1);
                        assert!(
                            !r.s.player_data.contains_key(&KEY.into()),
                            "the game keeps it"
                        );
                        r.s.player_data
                            .insert(KEY.into(), kept.expect("kept in a save"));
                        if !rides {
                            r.s.mounted = None;
                            seats::forget_for_test();
                            r.s.rider = None;
                        }
                        logged_in(&mut r.s, player);
                        if taken {
                            r.s.place(block, crate::glue::trains::test_server::STONE);
                        }
                        client_loaded(1);
                        (0..10).for_each(|_| r.tick());
                        assert_eq!(seats::occupied(0, block), !taken, "{rides}");
                        assert!(!BACK.with_borrow(|b| b.contains_key(&1)));
                        assert_eq!(r.told(), Some(Vec::new()), "let go");
                        let feet = if taken { 73.0 } else { 71.81 };
                        assert_eq!(r.at()[1], feet, "on top of what is there, or on it");
                    });
                }
            },
        );
    }

    #[test]
    fn who_is_teleported_onto_a_structure_waits_for_their_client_to_have_it() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_is_teleported_onto_a_structure_waits_for_their_client_to_have_it",
            || {
                riding(|r| {
                    let on = r.at();
                    let waits = || BACK.with_borrow(|b| b.get(&1).map(|b| b.place.at));
                    r.tick();
                    assert_eq!(waits(), None, "it was put together under them");
                    r.s.standing[0].1 = [on[0] + 400.0, on[1], on[2]];
                    r.tick();
                    assert_eq!(waits(), None, "nothing is there");
                    r.s.standing[0].1 = on;
                    r.tick();
                    assert_eq!(waits(), Some([0.5, 1.0, 0.5]));
                    r.told();
                    // Their client has not said it has them there: they are held where they are.
                    r.tick();
                    let carrier = colliders::carrier(0, Owner::Carriage(r.train, 0)).unwrap();
                    assert_eq!(r.told(), Some(encode(carrier.id(), [0.5, 1.0, 0.5])));
                    answered(1);
                    r.tick();
                    assert_eq!((waits(), r.told()), (None, Some(Vec::new())));
                    r.tick();
                    assert_eq!(waits(), None);
                });
            },
        );
    }

    #[test]
    fn who_is_teleported_onto_a_structure_that_loads_after_them_waits_for_it() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_is_teleported_onto_a_structure_that_loads_after_them_waits_for_it",
            || {
                riding(|r| {
                    let on = r.at();
                    let from = [on[0] - 0.5, on[1] - 1.0, on[2] - 0.5];
                    for loads in [true, false] {
                        r.stands([from[0], from[1] + 300.0, from[2]]);
                        r.s.standing[0].1 = [on[0] + 400.0, on[1], on[2]];
                        (0..3).for_each(|_| r.tick());
                        // They fall meanwhile: nothing holds them there.
                        for down in 0..3 {
                            r.s.standing[0].1 = [on[0], on[1] - f64::from(down), on[2]];
                            r.tick();
                        }
                        assert!(BACK.with_borrow(HashMap::is_empty));
                        r.stands(from);
                        if loads {
                            STOOD.with_borrow_mut(HashMap::clear);
                        }
                        r.tick();
                        let at = BACK.with_borrow_mut(|b| b.remove(&1).map(|b| b.place.at));
                        assert_eq!(at, loads.then_some([0.5, 1.0, 0.5]));
                    }
                });
            },
        );
    }

    #[test]
    fn who_is_teleported_to_where_a_structure_was_or_rides_it_already_is_left_alone() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_is_teleported_to_where_a_structure_was_or_rides_it_already_is_left_alone",
            || {
                riding(|r| {
                    let on = r.at();
                    let away = [on[0] + 400.0, on[1], on[2]];
                    let goes = |r: &mut Ride, by: f64| {
                        r.stands([on[0] - 0.5 + by, on[1] - 1.0, on[2] - 0.5]);
                    };
                    let waits = || BACK.with_borrow_mut(|b| b.remove(&1).is_some());
                    for (ago, taken) in [(0, true), (1, true), (2, false), (20, false)] {
                        goes(r, 0.0);
                        r.s.standing[0].1 = away;
                        (0..3).for_each(|_| r.tick());
                        for tick in 1..=ago {
                            goes(r, 3.0 * f64::from(tick));
                            if tick < ago {
                                r.tick();
                            }
                        }
                        r.s.standing[0].1 = on;
                        r.tick();
                        assert_eq!(waits(), taken, "it left {ago} ticks ago");
                    }
                    // A stutter: twenty blocks of its way at once.
                    goes(r, 0.0);
                    (0..3).for_each(|_| r.tick());
                    r.says([0.5, 1.0, 0.5]);
                    r.tick();
                    goes(r, 20.0);
                    r.s.standing[0].1 = [on[0] + 20.0, on[1], on[2]];
                    r.tick();
                    assert!(!waits(), "they ride it");
                    r.tells(&[]);
                    r.s.standing[0].1 = away;
                    r.tick();
                    let seat = Target {
                        train: r.train,
                        car: 0,
                        local: [0; 3],
                    };
                    riding::tests::crossing(1, seat, true);
                    r.s.standing[0].1 = [on[0] + 20.0, on[1], on[2]];
                    r.tick();
                    assert!(!waits(), "they sit down again by themselves");
                });
            },
        );
    }

    /// Walking off it as the connection stutters: more words at once than are heard.
    #[test]
    fn who_said_they_got_off_is_not_put_on_its_blocks() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::who_said_they_got_off_is_not_put_on_its_blocks",
            || {
                riding(|r| {
                    let feet = r.at();
                    let from = [feet[0] - 0.5, feet[1] - 1.0, feet[2] - 0.5];
                    r.says([0.5, 1.0, 0.5]);
                    (0..10).for_each(|_| r.tick());
                    let carrier = colliders::carrier(0, Owner::Carriage(r.train, 0)).unwrap();
                    let player = r.s.player(1).unwrap();
                    for step in 0..12 {
                        let at = [0.5, 1.0, 0.5 + 0.05 * f64::from(step)];
                        said(&r.s, player, &encode(carrier.id(), at));
                    }
                    said(&r.s, player, &[]);
                    let off = [feet[0], feet[1], feet[2] + 1.6];
                    r.s.standing[0].1 = off;
                    for tick in 1..=90 {
                        r.stands([from[0] + f64::from(tick) / 2.0, from[1], from[2]]);
                        r.tick();
                    }
                    let owner = Owner::Carriage(r.train, 0);
                    let placed = Pose::translated([from[0] + 45.0, from[1], from[2]]);
                    colliders::lift_riders(&mut r.s.level(), owner, placed);
                    assert_eq!(r.at(), off);
                });
            },
        );
    }

    #[test]
    fn whose_game_is_frozen_goes_onto_the_blocks_of_what_they_rode() {
        isolated_assembly(
            "glue::contraptions::rejoin::tests::whose_game_is_frozen_goes_onto_the_blocks_of_what_they_rode",
            || {
                riding(|r| {
                    let feet = r.at();
                    let down = |by: f64| [feet[0] - 0.5, feet[1] - 1.0 - by, feet[2] - 0.5];
                    for (rides, ticks) in [(true, 90), (false, 90), (true, 260)] {
                        forget(1);
                        r.s.standing[0].1 = feet;
                        r.stands(down(0.0));
                        r.says([0.5, 1.0, 0.5]);
                        r.tick();
                        r.tick();
                        if !rides {
                            r.tells(&[]);
                        }
                        for tick in 1..=ticks {
                            r.stands(down(f64::from(tick) / 2.0));
                            r.tick();
                        }
                        // The last move from before it comes in just now.
                        r.s.standing[0].1[1] -= 0.5;
                        let last = r.at();
                        r.tick();
                        let by = f64::from(ticks) / 2.0;
                        let owner = Owner::Carriage(r.train, 0);
                        let placed = Pose::translated(down(by));
                        colliders::lift_riders(&mut r.s.level(), owner, placed);
                        let lands = rides && ticks < 200;
                        let to = [feet[0], feet[1] - by + 1.0 / 16.0, feet[2]];
                        let to = if lands { to } else { last };
                        assert_eq!(r.at(), to, "{rides}, {ticks}");
                        SPARED.with_borrow_mut(HashMap::clear);
                    }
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
