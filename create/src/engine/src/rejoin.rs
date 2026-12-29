//! Coming back to a structure. Create keeps nothing of who stood or sat on one as they left
//! (`AbstractContraptionEntity.removePassenger`, `hasExactlyOnePlayerPassenger`): they come back to
//! where they were in the world, the structure gone on or not there yet, and fall. Here they come
//! back to their place on it: the server takes them to where it is now and waits for their client
//! to have it, which puts them there. If it is no more, they are put on the ground below.

use crate::collider::Aabb;
use crate::contact::Matrix;
use crate::graph::Graph;
use crate::trains::CarBlocks;
use std::collections::VecDeque;

type V = [f64; 3];

/// How many ticks late a player's own moves and what their client says of them may come.
pub const LATE: u32 = 40;

/// Where a structure stood in the last ticks: its carrier and unit quaternion `[x, y, z, w]`. A
/// player's client has it where it was some ticks ago, or a tick ahead. So their place on it is
/// not where the server has them against where it is now, but what their client says, if it was
/// so in one of these.
#[derive(Clone, Debug, Default)]
pub struct Stands(VecDeque<(V, [f64; 4])>);

/// How far over a floor a player's feet may be and touch it (`Structure::carries`).
const TOUCH: f64 = 0.25;
/// How far a player may be from the place they say they have: a step and a jump.
const BESIDE: f64 = 1.5;
/// The farthest a place goes in a tick with someone on it: beyond, it was put elsewhere.
const FASTEST: f64 = 4.0;

impl Stands {
    pub fn stood(&mut self, at: V, rotation: [f64; 4]) {
        self.0.truncate(LATE as usize);
        self.0.push_front((at, rotation));
    }

    /// Whether a player at `feet` was at the point `place` of its frame, give or take a tick of its way.
    pub fn had(&self, place: V, feet: V) -> bool {
        let points: Vec<V> = self
            .0
            .iter()
            .map(|&(at, turn)| {
                let p = Matrix::of(turn).transform(place);
                [0, 1, 2].map(|i| at[i] + p[i])
            })
            .collect();
        (0..points.len()).any(|i| {
            // Its way to the next and from the last, as far as it goes in a tick.
            let way = |j: usize| {
                let (a, b) = (points[i], points.get(j).copied().unwrap_or(points[i]));
                let part = FASTEST / distance(a, b).max(FASTEST);
                off_way(feet, a, [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * part))
            };
            way(i + 1).min(way(i.saturating_sub(1))) <= BESIDE
        })
    }

    /// Where a player at `feet` stood on it in one of these ticks, in its frame: the latest point
    /// of a pose with a floor under their feet (`floor`), as close as the floor went in a tick.
    /// Only poses within `reach` of them count: its blocks are no farther from it.
    pub fn under(&self, feet: V, reach: f64, floor: impl Fn(V) -> Option<V>) -> Option<V> {
        self.under_of(self.0.len(), feet, reach, floor)
    }

    /// [`Stands::under`] for who comes to it from elsewhere: only where it stands now, or stood as
    /// they were put there this tick. It may have left that place since.
    pub fn under_now(&self, feet: V, reach: f64, floor: impl Fn(V) -> Option<V>) -> Option<V> {
        self.under_of(2, feet, reach, floor)
    }

    fn under_of(
        &self,
        latest: usize,
        feet: V,
        reach: f64,
        floor: impl Fn(V) -> Option<V>,
    ) -> Option<V> {
        let poses = &self.0;
        let world = |i: usize, p: V| {
            let (at, turn) = poses[i];
            let p = Matrix::of(turn).transform(p);
            [0, 1, 2].map(|k| at[k] + p[k])
        };
        (0..poses.len().min(latest)).find_map(|i| {
            let (at, turn) = poses[i];
            let from = [0, 1, 2].map(|k| feet[k] - at[k]);
            if from.iter().any(|v| v.abs() > reach) {
                return None;
            }
            let local = Matrix::of(turn).transform_transposed(from);
            let on = floor(local)?;
            let went = |j: usize| (j < poses.len()).then(|| distance(world(i, on), world(j, on)));
            let way = [went(i + 1), i.checked_sub(1).and_then(went)];
            let way = way.into_iter().flatten().fold(0.0, f64::max);
            (local[1] - on[1] <= TOUCH + way.min(FASTEST)).then_some(on)
        })
    }
}

/// How far `p` is from the way from `a` to `b`.
fn off_way(p: V, a: V, b: V) -> f64 {
    let ab = [0, 1, 2].map(|i| b[i] - a[i]);
    let length = (0..3).map(|i| ab[i] * ab[i]).sum::<f64>();
    let t = if length == 0.0 {
        0.0
    } else {
        ((0..3).map(|i| (p[i] - a[i]) * ab[i]).sum::<f64>() / length).clamp(0.0, 1.0)
    };
    distance(p, [0, 1, 2].map(|i| a[i] + ab[i] * t))
}

/// What a player's client says of the structure that carries them: its carrier, the place in its
/// blocks' space, and the level the player was in as it was said.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Said {
    pub carrier: u32,
    pub at: V,
    pub dim: usize,
}

/// How long a player must have stood on a structure for their fall to be over. The game takes a
/// landing for one only as their next move is on the ground.
const LANDED: u32 = 5;

/// How long they may be off it and have no fall yet: after a stutter their client has them off it for
/// a tick or two.
const OFF: u32 = 5;

/// How long a client that was silent may take to come back to its structure: it went on without them.
const COMES_BACK: u32 = 40;

/// How long a client may be silent and its player still ride the structure it last said they do. It
/// goes on without them, farther than the server looks for them.
const FROZEN: u32 = 200;

/// How long the server has had a player stand on a structure, as their client says too. On a lift
/// going down fast few of their moves are on the ground, and the server would count its whole way
/// down as one fall. Create zeroes `fallDistance` with each `ClientMotionPacket`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rest {
    ticks: u32,
    /// How many ticks their client was silent, less those it moved in since.
    silent: u32,
    /// How many ticks it was silent since it last was back.
    frozen: u32,
    feet: Option<V>,
}

impl Rest {
    /// A tick on, in which they stood on one or not, their feet there, on the ground or not. None
    /// if the server has them on one and their client says nothing: feet that didn't move are then
    /// of a client not heard from, as one of the two sides stutters, and stand if they did last.
    /// Who falls moves. As long as the last their client said is that it `rides` one, a silence longer
    /// than the server knows where that stood doesn't end their stand, nor does the way after it.
    pub fn tick(&mut self, stands: Option<bool>, rides: bool, feet: Option<(V, bool)>) {
        let at = feet.map(|f| f.0);
        let still = at.is_some() && self.feet == at;
        self.feet = at;
        self.silent = match (rides, still) {
            (false, _) => 0,
            (true, true) => (self.silent + 1).min(COMES_BACK),
            (true, false) => self.silent.saturating_sub(1),
        };
        self.frozen = match (still, self.silent) {
            (_, 0) => 0,
            (true, _) => self.frozen + 1,
            (false, _) => self.frozen,
        };
        if stands == Some(false) && self.silent > 0 {
            return;
        }
        let stands = match stands {
            None if still && feet.is_some_and(|f| !f.1) => return,
            None => still,
            Some(stands) => stands,
        };
        self.ticks = if stands {
            (self.ticks + 1).min(LANDED + OFF)
        } else {
            self.ticks.saturating_sub(1)
        };
    }

    /// The server found them on their structure, at `feet`: if they moved, they came back to it, and
    /// the next silence is one of its own.
    pub fn found(&mut self, feet: V) {
        if self.feet.is_some_and(|was| was != feet) {
            self.frozen = 0;
        }
    }

    /// Whether a client that has its player at `feet` and last said they ride a structure (`rides`)
    /// is not heard from, or is on its way back since: they still ride it.
    pub fn frozen(self, rides: bool, feet: Option<V>) -> bool {
        let silent = self.silent > 0 || self.feet == feet;
        rides && feet.is_some() && silent && self.frozen < FROZEN
    }

    /// Whether nothing is left of it.
    pub fn over(self) -> bool {
        self.ticks == 0
    }

    /// Whether they have no fall.
    pub fn no_fall(self) -> bool {
        self.ticks >= LANDED
    }
}

/// Whether a player put on the ground at `put`, a little over it, came down on it with a move of
/// their own since: `on_ground` alone may be from before.
pub fn landed(put: V, at: V, on_ground: bool) -> bool {
    on_ground && at != put && (at[1] - put[1]).abs() < 0.1
}

/// The server's own record of a player on a structure: its carrier and level, how many ticks ago
/// one of its poses last had a floor under their feet, and the place there in its blocks' space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touched {
    pub carrier: u32,
    pub dim: usize,
    pub ago: u32,
    pub at: V,
}

/// The farthest from its middle a place in a structure's blocks' space is taken from a client.
const FARTHEST: f64 = 4096.0;

/// Whether a place a client tells can be one on a structure at all.
pub fn sound(at: V) -> bool {
    at.iter().all(|v| v.is_finite() && v.abs() <= FARTHEST)
}

/// The place a player in level `dim` has on a structure, by its carrier: only one the server
/// itself had them on there in the last ticks. What their client `said` refines it, if it is of
/// that structure and level and `near` takes it (the structure had it by them, on a floor, with
/// nothing between it and the server's own place). Else the server's own place, while it still
/// has them on it (`ago` 0) and `near` takes that.
pub fn taken(
    touched: Option<Touched>,
    said: Option<Said>,
    dim: usize,
    near: impl Fn(V, V) -> bool,
) -> Option<(u32, V)> {
    let t = touched.filter(|t| t.dim == dim && t.ago <= LATE)?;
    let said = said.filter(|s| s.carrier == t.carrier && s.dim == dim && sound(s.at));
    if let Some(s) = said.filter(|s| near(s.at, t.at)) {
        return Some((t.carrier, s.at));
    }
    (t.ago == 0 && near(t.at, t.at)).then_some((t.carrier, t.at))
}

/// How many words of its place a client may send at once: one a tick, and those its connection
/// held back.
const SAYS: u8 = 10;

/// How many more words a client may send.
#[derive(Clone, Copy, Debug)]
pub struct Budget(u8);

impl Default for Budget {
    fn default() -> Self {
        Budget(SAYS)
    }
}

impl Budget {
    /// A tick: one word more.
    pub fn tick(&mut self) {
        self.0 = (self.0 + 1).min(SAYS);
    }

    /// Whether a word may be heard now.
    pub fn spend(&mut self) -> bool {
        let ok = self.0 > 0;
        self.0 = self.0.saturating_sub(1);
        ok
    }
}

/// How long after a structure last carried a player in the air, as they jump on it, they still
/// belong to it.
const JUMP: u32 = 20;

/// Whether a player whom a structure last carried `ago` ticks ago is still on it: `in_air`, neither
/// on the ground nor flying.
pub fn still_on(ago: u32, in_air: bool) -> bool {
    ago == 0 || (ago <= JUMP && in_air)
}

/// How far from where they left a player may come back to be taken to their structure: the game
/// saves them within a tick of the server's last look at them.
const LEFT_AT: f64 = 4.0;

/// How far from their structure's place the server's idea of them may fall behind before it takes
/// them along: well within what it lets a client move at once.
const BEHIND: f64 = 4.0;

pub fn came_back_there(left: V, at: V) -> bool {
    distance(left, at) <= LEFT_AT
}

pub fn fell_behind(at: V, place: V) -> bool {
    distance(at, place) > BEHIND
}

fn distance(a: V, b: V) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// Ticks a client goes on putting its player on their structure once the server let go of them: the
/// last places it had them at may yet come.
const PUT: u8 = 10;

/// A client's player put on the structure they come back to, tick after tick. As long as the server
/// has not let go it may send them back to where it held them, however many ticks a loaded client
/// makes up for meanwhile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Puts {
    begun: bool,
    /// The ticks left since the server let go.
    left: Option<u8>,
}

impl Puts {
    /// Whether they were put on it.
    pub fn begun(self) -> bool {
        self.begun
    }

    /// The server tells of a structure: after it let go, they come back anew.
    #[must_use]
    pub fn told(self) -> Puts {
        if self.left.is_some() {
            Puts::default()
        } else {
            self
        }
    }

    /// The server lets go; none if they were never put on it.
    pub fn let_go(self) -> Option<Puts> {
        self.begun.then_some(Puts {
            begun: true,
            left: self.left.or(Some(PUT)),
        })
    }

    /// Whether they are on it for good and it takes them along by itself; `walks`: they move by
    /// themselves.
    pub fn over(self, walks: bool) -> bool {
        self.left == Some(0) || (walks && self.begun)
    }

    /// Whether they are put on it this tick.
    pub fn tick(&mut self, walks: bool) -> bool {
        if self.over(walks) {
            return false;
        }
        self.begun = true;
        self.left = self.left.map(|n| n - 1);
        true
    }
}

/// The farthest a player goes in a tick by themselves: beyond, something took them there, and their
/// client may not have what is around them yet.
const BY_THEMSELVES: f64 = 16.0;
/// Ticks a structure may take to load where a player came to.
const LOADS: u32 = 40;
/// How far from where they came to a player still counts as there: a client falls until its own
/// chunks are loaded, but goes nowhere.
const ASIDE: f64 = 0.5;

/// Whether a player came from far away or from another level. In Create too the structure they come
/// to stand on may reach their client after them, and they fall past it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Arrival {
    last: Option<(usize, V)>,
    came: Option<(V, u32)>,
}

impl Arrival {
    /// A tick of a player who is `at` in level `dim`.
    pub fn tick(&mut self, dim: usize, at: V) {
        let far = |(d, last): (usize, V)| d != dim || distance(last, at) > BY_THEMSELVES;
        self.came = if self.last.is_some_and(far) {
            Some((at, 0))
        } else {
            let there = |(to, _): &(V, u32)| {
                (to[0] - at[0]).hypot(to[2] - at[2]) <= ASIDE && at[1] <= to[1] + ASIDE
            };
            let came = self.came.filter(there).map(|(to, ago)| (to, ago + 1));
            came.filter(|(_, ago)| *ago <= LOADS)
        };
        self.last = Some((dim, at));
    }

    /// Where they came to, and whether in this very tick: later, only a structure that loads there
    /// may be the one they came to.
    pub fn came(&self) -> Option<(V, bool)> {
        self.came.map(|(to, ago)| (to, ago == 0))
    }

    /// Their structure is found, or they are on none.
    pub fn done(&mut self) {
        self.came = None;
    }
}

/// The structure of a player who came back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    /// It stands in their level, with their place on it still there or not.
    Stands { fits: bool },
    /// It is there, but stands in no ticking chunk or another level.
    Away,
    /// Not here, where the chunk ticks or doesn't.
    Missing { ticking: bool },
    /// It was taken apart.
    Gone,
}

/// What happens to them this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// They stay where they are.
    Wait,
    /// Their client is told their place on it.
    Tell,
    /// They are on it.
    Done,
    /// They are put on the ground. If that can't be yet, they stay and it is tried again soon.
    Down,
}

/// Ticks a structure is waited for, its chunks loading.
const WAIT: u32 = 200;
/// Ticks one may be missing from a chunk that ticks.
const MISSING: u32 = 20;
/// Ticks a client has to answer, and between tellings.
const ANSWER: u32 = 200;
const TELL: u32 = 10;

/// A player waiting for their structure.
#[derive(Clone, Copy, Debug, Default)]
pub struct Waiting {
    waited: u32,
    missing: u32,
    told: u32,
    /// Their structure is no more.
    down: bool,
}

impl Waiting {
    /// A tick. `answered`: their client has put them on it.
    pub fn step(&mut self, found: Found, answered: bool) -> Step {
        if self.down {
            self.told += 1;
            let again = self.told.is_multiple_of(TELL);
            return if again { Step::Down } else { Step::Wait };
        }
        let step = self.next(found, answered);
        if step == Step::Down {
            (self.down, self.told) = (true, 0);
        }
        step
    }

    /// Whether their structure is no more and they are on their way to the ground.
    pub fn lands(&self) -> bool {
        self.down
    }

    fn next(&mut self, found: Found, answered: bool) -> Step {
        self.waited += 1;
        match found {
            Found::Gone | Found::Stands { fits: false } => Step::Down,
            Found::Stands { .. } if answered || self.told >= ANSWER => Step::Done,
            Found::Stands { .. } => {
                self.told += 1;
                if self.told % TELL == 1 {
                    Step::Tell
                } else {
                    Step::Wait
                }
            }
            Found::Missing { ticking } => {
                self.missing += u32::from(ticking);
                if self.missing >= MISSING || self.waited >= WAIT {
                    Step::Down
                } else {
                    Step::Wait
                }
            }
            Found::Away if self.waited >= WAIT => Step::Down,
            Found::Away => Step::Wait,
        }
    }
}

/// How far under a player's feet the top of what bears them may be.
const UNDER: f64 = 1.5;
/// How deep in a floor their feet may be and still be put on it: a step.
const DEEP: f64 = 0.6;
const SUNK: f64 = 0.0625;

/// Where a player `[half their width, height]` who had the place `at` on a structure, in the frame of
/// its boxes, has it now: there, or on top of the floor their feet are in. None without a
/// floor, or with something built there.
pub fn fits(boxes: &[Aabb], at: V, [half, height]: [f64; 2]) -> Option<V> {
    let over = |b: &Aabb, half: f64| {
        at[0] + half > b[0] && at[0] - half < b[3] && at[2] + half > b[2] && at[2] - half < b[5]
    };
    // Turned, a player's box is not the structure's way round.
    let blocks =
        |b: &&Aabb, y: f64| over(b, half * 0.5) && b[1] < y + height - SUNK && b[4] > y + SUNK;
    let top = boxes
        .iter()
        .filter(|b| blocks(b, at[1]) && b[4] <= at[1] + DEEP)
        .map(|b| b[4])
        .fold(at[1], f64::max);
    let bears = |b: &Aabb| over(b, half) && b[4] <= top + SUNK && b[4] >= top - UNDER;
    let free = !boxes.iter().any(|b| blocks(&b, top));
    (boxes.iter().any(bears) && free).then_some([at[0], top, at[2]])
}

/// Whether a body `[half its width, height]` goes from the place `from` on a structure to `to`, in
/// the frame of its boxes, without going through them: a step's height over its floor.
pub fn clear(boxes: &[Aabb], from: V, to: V, [half, height]: [f64; 2]) -> bool {
    // Turned, a player's box is not the structure's way round, as in `fits`.
    let half = half * 0.5;
    let steps = (distance(from, to) / half).ceil().max(1.0) as u32;
    (0..=steps).all(|n| {
        let t = f64::from(n) / f64::from(steps);
        let p = [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * t);
        let y = p[1] + DEEP;
        !boxes.iter().any(|b| {
            p[0] + half > b[0]
                && p[0] - half < b[3]
                && p[2] + half > b[2]
                && p[2] - half < b[5]
                && b[1] < y + height - DEEP - SUNK
                && b[4] > y + SUNK
        })
    })
}

/// Where a player `[half their width, height]` at `at` in the frame of a structure's boxes stands on
/// it: on its floor a step and a jump under them, where [`fits`] has them.
pub fn floor_under(boxes: &[Aabb], at: V, body: [f64; 2]) -> Option<V> {
    let on = fits(boxes, at, body)?;
    let half = body[0];
    let over = |b: &&Aabb| {
        at[0] + half > b[0] && at[0] - half < b[3] && at[2] + half > b[2] && at[2] - half < b[5]
    };
    let floor = boxes
        .iter()
        .filter(over)
        .map(|b| b[4])
        .filter(|top| *top <= on[1] + SUNK && *top >= on[1] - UNDER)
        .fold(f64::MIN, f64::max);
    fits(boxes, [at[0], floor, at[2]], body)
}

/// Where trains go near a place: the pieces of track there, and the room the widest and tallest
/// train of the world takes over them.
#[derive(Clone, Debug)]
pub struct Lanes {
    /// Each with the room to its sides.
    pieces: Vec<([V; 2], f64)>,
    /// The room down and up from the track.
    down: f64,
    up: f64,
}

/// A train nobody has built yet is as wide and tall as one of plain bogeys with a cabin.
const CABIN: [f64; 3] = [1.5, 0.0, 5.0];
/// How far the middle of a long carriage leaves the track to the side in a turn.
const SWINGS: f64 = 1.5;

impl Lanes {
    /// Those within `reach` sideways of `near` in level `dim`. `cars`: the world's carriages,
    /// each with the way its train ran as it was built.
    pub fn near<'a>(
        graph: &Graph,
        cars: impl Iterator<Item = ([i32; 2], &'a CarBlocks)>,
        dim: usize,
        near: V,
        reach: f64,
    ) -> Lanes {
        let [mut side, mut down, mut up] = CABIN;
        for (heading, blocks) in cars {
            for (o, _) in blocks {
                // From the track's middle, which a bogey's block stands a block over.
                let across = f64::from(o[0] * heading[1].abs() + o[2] * heading[0].abs());
                side = side.max(across.abs() + 0.5);
                down = down.max(-1.0 - f64::from(o[1]));
                up = up.max(f64::from(o[1]) + 2.0);
            }
        }
        let mut pieces = Vec::new();
        // An edge and its reverse are one piece of track.
        for (e, edge) in graph.edges.iter().enumerate().step_by(2) {
            if edge.interdimensional || graph.dims[edge.from] != dim {
                continue;
            }
            let steps = edge
                .turn
                .as_ref()
                .map_or(1, |_| graph.length(e).ceil().max(1.0) as u32);
            let at = |i: u32| graph.position(e, f64::from(i) / f64::from(steps));
            let side = side + if edge.turn.is_some() { SWINGS } else { 0.0 };
            let close = |[a, b]: &[V; 2]| {
                [0, 2].iter().all(|&i| {
                    a[i].min(b[i]) - near[i] < reach + side
                        && near[i] - a[i].max(b[i]) < reach + side
                })
            };
            let here = (0..steps).map(|i| [at(i), at(i + 1)]).filter(close);
            pieces.extend(here.map(|piece| (piece, side)));
        }
        Lanes { pieces, down, up }
    }

    /// Whether a train there would hit a player `[half their width, height]` at `feet`.
    pub fn hit(&self, feet: V, [half, height]: [f64; 2]) -> bool {
        self.pieces.iter().any(|([a, b], side)| {
            let along = [b[0] - a[0], b[2] - a[2]];
            let to = [feet[0] - a[0], feet[2] - a[2]];
            let length = along[0] * along[0] + along[1] * along[1];
            let t = if length == 0.0 {
                0.0
            } else {
                ((to[0] * along[0] + to[1] * along[1]) / length).clamp(0.0, 1.0)
            };
            let track = a[1] + (b[1] - a[1]) * t;
            let beside = (to[0] - along[0] * t).hypot(to[1] - along[1] * t);
            beside < side + half
                && feet[1] < track + self.up
                && feet[1] + height > track - self.down
        })
    }
}

/// A block a player may land in or on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Open,
    Water,
    /// Lava, fire: nobody is put there.
    Harm,
}

/// The world a player is put on the ground of: the collision boxes in some bounds, the
/// block at a cell, and its lowest block.
pub trait Ground {
    fn boxes(&mut self, bounds: Aabb) -> Vec<Aabb>;
    fn cell(&mut self, at: [i32; 3]) -> Cell;
    fn bottom(&self) -> i32;
    /// Whether a train may hit who stands at `feet`.
    fn in_the_way(&self, feet: V, body: [f64; 2]) -> bool;
}

/// How far around a player is looked for ground, and how far they are lifted out of blocks.
pub const AROUND: i32 = 8;
const LIFT: i32 = 4;

/// Where a player `[half their width, height]` at `feet` is put on the ground: on the first floor
/// under them, or under the nearest place around with one, without harm. None over nothing.
pub fn ground(world: &mut dyn Ground, feet: V, body: [f64; 2]) -> Option<V> {
    if let Some(at) = below(world, feet, body) {
        return Some(at);
    }
    let cell = [feet[0], feet[2]].map(|v| v.floor() as i32);
    let mut around: Vec<[i32; 2]> = (-AROUND..=AROUND)
        .flat_map(|x| (-AROUND..=AROUND).map(move |z| [x, z]))
        .filter(|&o| o != [0, 0])
        .collect();
    around.sort_by_key(|[x, z]| x * x + z * z);
    around.into_iter().find_map(|[x, z]| {
        let at = [
            f64::from(cell[0] + x) + 0.5,
            feet[1],
            f64::from(cell[1] + z) + 0.5,
        ];
        below(world, at, body)
    })
}

fn bounds(at: V, [half, height]: [f64; 2]) -> Aabb {
    [
        at[0] - half,
        at[1],
        at[2] - half,
        at[0] + half,
        at[1] + height,
        at[2] + half,
    ]
}

fn below(world: &mut dyn Ground, feet: V, body: [f64; 2]) -> Option<V> {
    let free = |world: &mut dyn Ground, at: V| {
        let [x0, y0, z0, x1, y1, z1] = bounds(at, body);
        let e = 1.0e-4;
        world
            .boxes([x0 + e, y0 + e, z0 + e, x1 - e, y1 - e, z1 - e])
            .is_empty()
    };
    // Out of the block their feet are in; else down from where they are, a ceiling over them or
    // not.
    let [x0, y, z0, x1, _, z1] = bounds(feet, body);
    let e = 1.0e-4;
    let stuck = !world
        .boxes([x0 + e, y + e, z0 + e, x1 - e, y + DEEP, z1 - e])
        .is_empty();
    let mut at = feet;
    if stuck {
        let lifted = (1..=LIFT).map(|up| [feet[0], feet[1] + f64::from(up), feet[2]]);
        at = lifted.into_iter().find(|at| free(world, *at))?;
    }
    let room = |world: &mut dyn Ground, at: V| free(world, at) && !world.in_the_way(at, body);
    let cell = |at: V| at.map(|v| (v + 1.0e-4).floor() as i32);
    let mut wet = None;
    while at[1] > f64::from(world.bottom()) {
        match world.cell(cell(at)) {
            Cell::Open => wet = None,
            Cell::Water => wet = wet.or(Some(at)),
            Cell::Harm => return None,
        }
        let to = (at[1] - 1.0e-4).floor();
        let [x0, _, z0, x1, _, z1] = bounds(at, body);
        let e = 1.0e-4;
        let under = [x0 + e, to, z0 + e, x1 - e, at[1], z1 - e];
        let top = world
            .boxes(under)
            .iter()
            .map(|b| b[4])
            .filter(|top| *top <= at[1] + e)
            .reduce(f64::max);
        if let Some(top) = top.filter(|top| *top >= to) {
            if let Some(wet) = wet {
                return room(world, wet).then_some(wet);
            }
            at[1] = top;
            let on = world.cell(cell(at));
            let harm =
                on == Cell::Harm || world.cell(cell([at[0], at[1] - 0.01, at[2]])) == Cell::Harm;
            return (!harm && room(world, at)).then_some(at);
        }
        at[1] = to;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: [f64; 2] = [0.3, 1.8];

    #[test]
    fn who_stands_on_a_structure_has_no_fall_once_they_landed() {
        let mut rest = Rest::default();
        let mut run = |stands: bool, ticks: u32| {
            let mut had = Vec::new();
            for _ in 0..ticks {
                rest.tick(Some(stands), false, None);
                had.push(rest.no_fall());
            }
            had
        };
        assert_eq!(run(true, 5), [false, false, false, false, true]);
        assert!(run(true, 100).iter().all(|r| *r));
        assert_eq!(run(false, 3), [true; 3], "a stutter");
        assert!(run(true, 100).iter().all(|r| *r));
        let off = run(false, 20);
        assert_eq!(off.iter().filter(|r| **r).count(), 5, "off it");
        assert_eq!(run(true, 5), [false, false, false, false, true]);
    }

    #[test]
    fn who_is_not_heard_from_stands_where_they_stood() {
        let at = |i: u32| [0.5, 70.0 - f64::from(i), 0.5];
        let ticks = |rest: &mut Rest, said, ground, still| {
            for i in 0..14 {
                let feet = at(if still { 0 } else { i });
                rest.tick(said, false, Some((feet, ground)));
            }
            rest.no_fall()
        };
        let stood = || {
            let mut rest = Rest::default();
            assert!(ticks(&mut rest, Some(true), true, true));
            rest
        };
        let new = Rest::default;
        assert!(ticks(&mut new(), None, true, true), "it left as they froze");
        assert!(!ticks(&mut new(), None, false, true), "froze as they land");
        assert!(!ticks(&mut new(), None, true, false), "they fall past it");
        assert!(!ticks(&mut new(), Some(false), true, true), "off it");
        assert!(ticks(&mut stood(), None, false, true), "the server froze");
        assert!(!ticks(&mut stood(), None, false, false), "they fell off");
        let mut gone = stood();
        for _ in 0..14 {
            gone.tick(Some(false), false, Some((at(0), true)));
        }
        assert!(!gone.no_fall());
    }

    #[test]
    fn who_comes_from_far_away_is_waited_with_for_what_loads_there() {
        let to = [30.5, 201.0, 224.5];
        let mut a = Arrival::default();
        a.tick(0, to);
        assert_eq!(a.came(), None, "seen for the first time");
        a.tick(0, [to[0] + 3.0, to[1] - 10.0, to[2]]);
        assert_eq!(a.came(), None, "a fast fall");
        for from in [(1, to), (0, [430.5, 240.0, 224.5])] {
            let mut a = Arrival::default();
            a.tick(from.0, from.1);
            a.tick(0, to);
            assert_eq!(a.came(), Some((to, true)));
            for ago in 1..=LOADS {
                a.tick(0, [to[0], to[1] - 0.3 * f64::from(ago), to[2]]);
                assert_eq!(a.came(), Some((to, false)), "{ago}");
            }
            a.tick(0, to);
            assert_eq!(a.came(), None, "it had its time");
        }
        // Who walks off waits for nothing.
        let mut a = Arrival::default();
        a.tick(1, to);
        a.tick(0, to);
        a.tick(0, [to[0] + 0.6, to[1], to[2]]);
        assert_eq!(a.came(), None);
        a.tick(1, to);
        a.done();
        assert_eq!(a.came(), None);
    }

    #[test]
    fn a_rider_is_frozen_until_their_client_is_heard_again() {
        let (feet, mut rest) = ([1.0, 80.0, 2.0], Rest::default());
        assert!(!rest.frozen(true, Some(feet)), "nothing is known of them");
        rest.tick(Some(true), true, Some((feet, true)));
        assert!(!rest.frozen(false, Some(feet)), "it said they ride none");
        assert!(!rest.frozen(true, Some([1.0, 79.5, 2.0])) && !rest.frozen(true, None));
        for tick in 0..FROZEN {
            assert!(rest.frozen(true, Some(feet)), "{tick}");
            rest.tick(Some(true), true, Some((feet, true)));
        }
        assert!(!rest.frozen(true, Some(feet)), "not for ever");
        // The first of its moves come, and it is on its way back.
        let mut rest = Rest::default();
        (0..60).for_each(|_| rest.tick(Some(true), true, Some((feet, true))));
        for down in 1..COMES_BACK {
            let at = |down: u32| [1.0, 80.0 - f64::from(down), 2.0];
            rest.tick(Some(true), true, Some((at(down), true)));
            assert!(rest.frozen(true, Some(at(down + 1))), "{down}");
        }
        rest.tick(Some(true), true, Some(([1.0, 40.0, 2.0], true)));
        assert!(!rest.frozen(true, Some([1.0, 39.0, 2.0])), "it is back");
    }

    #[test]
    fn who_came_back_from_one_silence_rides_through_the_next() {
        let mut rest = Rest::default();
        for freeze in 0..5 {
            let y = 200.0 - 50.0 * f64::from(freeze);
            for tick in 0..100 {
                let feet = [1.0, y, 2.0];
                if tick == 0 {
                    rest.found(feet);
                }
                rest.tick(Some(true), true, Some((feet, true)));
                assert!(rest.frozen(true, Some(feet)), "{freeze}: {tick}");
            }
            for down in 1..10 {
                let feet = [1.0, y - f64::from(down), 2.0];
                rest.found(feet);
                rest.tick(Some(true), true, Some((feet, true)));
            }
        }
        // Found where they were all the while, they are not back.
        let feet = rest.feet.unwrap();
        for _ in 0..FROZEN {
            rest.found(feet);
            rest.tick(Some(true), true, Some((feet, true)));
        }
        assert!(!rest.frozen(true, Some(feet)));
    }

    #[test]
    fn a_long_silence_and_the_way_back_after_it_are_no_fall() {
        let at = |i: u32| Some(([0.5, 200.0 - 4.0 * f64::from(i), 0.5], false));
        let silent = |rides: bool| {
            let mut rest = Rest::default();
            (0..20).for_each(|i| rest.tick(Some(true), rides, at(i)));
            // The server knows where the structure stood for a while only.
            (0..60).for_each(|_| rest.tick(Some(true), rides, at(20)));
            (0..30).for_each(|_| rest.tick(Some(false), rides, at(20)));
            rest
        };
        let mut rest = silent(true);
        for i in 21..50 {
            rest.tick(Some(false), true, at(i));
            assert!(rest.no_fall(), "{i}");
        }
        let mut never = rest;
        (50..80).for_each(|i| never.tick(Some(false), true, at(i)));
        assert!(!never.no_fall(), "it never gets there");
        (0..10).for_each(|i| rest.tick(Some(false), false, at(50 + i)));
        assert!(!rest.no_fall(), "it says they are off it");
        assert!(!silent(false).no_fall(), "it said nothing");
    }

    #[test]
    fn who_was_put_on_the_ground_landed_with_a_move_of_their_own() {
        let put = [0.5, 64.0625, 0.5];
        assert!(!landed(put, put, true), "on the ground before");
        assert!(!landed(put, [0.5, 64.02, 0.5], false), "on their way down");
        assert!(landed(put, [0.7, 64.0, 0.5], true));
        assert!(!landed(put, [0.7, 52.0, 3.5], true), "beside it");
    }

    #[test]
    fn who_jumps_on_a_structure_is_on_it_and_who_steps_off_is_not() {
        assert!(still_on(0, false));
        assert!(still_on(8, true));
        assert!(!still_on(1, false));
        assert!(!still_on(21, true));
    }

    #[test]
    fn a_client_is_told_its_players_place_until_it_answers() {
        let mut w = Waiting::default();
        let on = Found::Stands { fits: true };
        for _ in 0..150 {
            assert_eq!(w.step(Found::Away, false), Step::Wait);
        }
        assert_eq!(w.step(on, false), Step::Tell);
        for _ in 1..TELL {
            assert_eq!(w.step(on, false), Step::Wait);
        }
        assert_eq!(w.step(on, false), Step::Tell);
        assert_eq!(w.step(on, true), Step::Done);
    }

    #[test]
    fn a_client_puts_its_player_on_their_structure_until_the_server_let_go() {
        let mut puts = Puts::default();
        assert_eq!(puts.let_go(), None, "never put on it");
        assert!(puts.tick(true), "the first time, walking too");
        // A client that loads makes up for many ticks before the server hears of it.
        assert!((0..100).all(|_| puts.tick(false)));
        assert_eq!(puts.told(), puts, "told again");
        puts = puts.let_go().unwrap();
        assert!(puts.begun());
        assert_eq!(puts.told(), Puts::default(), "another one");
        let left = (0..100).take_while(|_| !puts.over(false) && puts.tick(false));
        assert_eq!(left.count(), usize::from(PUT));
        assert!(puts.over(false));
        let mut puts = Puts::default();
        assert!(puts.tick(false) && !puts.tick(true), "walks");
    }

    #[test]
    fn who_has_no_structure_to_come_back_to_goes_to_the_ground() {
        let first = |found| Waiting::default().step(found, false);
        assert_eq!(first(Found::Gone), Step::Down);
        assert_eq!(first(Found::Stands { fits: false }), Step::Down);
        let after = |found| {
            let mut w = Waiting::default();
            (1..).find(|_| w.step(found, false) == Step::Down).unwrap()
        };
        assert_eq!(after(Found::Gone), 1);
        assert_eq!(after(Found::Missing { ticking: true }), MISSING);
        assert_eq!(after(Found::Missing { ticking: false }), WAIT);
        assert_eq!(after(Found::Away), WAIT);
    }

    #[test]
    fn who_cannot_be_put_down_yet_waits_and_it_is_tried_again() {
        let mut w = Waiting::default();
        assert!(!w.lands());
        assert_eq!(w.step(Found::Gone, false), Step::Down);
        for _ in 0..3 {
            assert!(w.lands());
            for _ in 1..TELL {
                assert_eq!(w.step(Found::Stands { fits: true }, true), Step::Wait);
            }
            assert_eq!(w.step(Found::Stands { fits: true }, true), Step::Down);
        }
    }

    #[test]
    fn a_place_needs_a_floor_and_room() {
        let floor = [-1.0, -0.5, -1.0, 2.0, 0.5, 2.0];
        let same = |boxes: &[Aabb], at| assert_eq!(fits(boxes, at, BODY), Some(at));
        same(&[floor], [0.0, 0.5, 0.0]);
        same(&[floor], [0.0, 1.6, 0.0]);
        same(&[floor], [2.2, 0.5, 0.0]);
        assert_eq!(fits(&[floor], [4.0, 0.5, 0.0], BODY), None, "beside it");
        assert_eq!(fits(&[], [0.0, 0.5, 0.0], BODY), None);
        let wall = [-0.5, 0.5, -0.5, 0.5, 1.5, 0.5];
        assert_eq!(fits(&[floor, wall], [0.0, 0.5, 0.0], BODY), None);
        // A stair's upper half beside their feet is none.
        let half = [0.3, 0.5, -0.5, 0.8, 1.0, 0.5];
        same(&[floor, half], [0.0, 0.5, 0.0]);
    }

    #[test]
    fn who_was_over_a_floor_stood_on_it() {
        let floor = [-1.0, -0.5, -1.0, 2.0, 0.5, 2.0];
        let on = Some([0.0, 0.5, 0.0]);
        for y in [0.0, 0.5, 1.2, 1.9] {
            assert_eq!(floor_under(&[floor], [0.0, y, 0.0], BODY), on, "{y}");
        }
        assert_eq!(floor_under(&[floor], [0.0, 2.1, 0.0], BODY), None);
        let step = [-1.0, 0.5, -1.0, 2.0, 1.0, 2.0];
        let on = Some([0.0, 1.0, 0.0]);
        assert_eq!(floor_under(&[floor, step], [0.0, 1.9, 0.0], BODY), on);
    }

    #[test]
    fn who_is_a_little_in_the_floor_is_put_on_top_of_it() {
        let floor = [-1.0, -0.5, -1.0, 2.0, 0.5, 2.0];
        let on = Some([0.0, 0.5, 0.0]);
        assert_eq!(fits(&[floor], [0.0, 0.0, 0.0], BODY), on);
        assert_eq!(fits(&[floor], [0.0, 0.375, 0.0], BODY), on);
        let low = [-0.5, 1.8, -0.5, 0.5, 2.5, 0.5];
        assert_eq!(fits(&[floor, low], [0.0, 0.0, 0.0], BODY), None, "no room");
    }

    const LEVEL: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

    #[test]
    fn a_place_is_theirs_if_the_structure_had_it_there_of_late() {
        // Up a block a tick, as an elevator at 256 rpm.
        let mut s = Stands::default();
        for y in 0..100 {
            s.stood([0.0, f64::from(y), 0.0], LEVEL);
        }
        let place = [0.5, 1.0, 0.5];
        let feet = |y: f64| [0.5, y + 1.0, 0.5];
        for y in [100.0, 99.0, 93.0, 60.0] {
            assert!(s.had(place, feet(y)), "{y}");
        }
        assert!(!s.had(place, feet(50.0)), "long ago");
        assert!(!s.had(place, feet(110.0)), "ahead of it");
        assert!(!s.had([4.5, 1.0, 0.5], feet(93.0)), "another place on it");
        assert!(!s.had([2.9, 1.0, 0.5], feet(93.0)), "beside its way");
        // Standing still, no more than a step away.
        let mut s = Stands::default();
        (0..5).for_each(|_| s.stood([0.0; 3], LEVEL));
        assert!(s.had(place, feet(0.0)));
        assert!(!s.had(place, feet(2.0)));
        assert!(!Stands::default().had(place, feet(0.0)));
        // Put 60 blocks up at once: nothing between was theirs.
        let mut s = Stands::default();
        s.stood([0.0; 3], LEVEL);
        s.stood([0.0, 60.0, 0.0], LEVEL);
        assert!(!s.had(place, feet(30.0)));
    }

    #[test]
    fn a_place_on_one_that_turned_is_theirs_too() {
        let mut s = Stands::default();
        for tick in 0..10 {
            let half = (f64::from(tick) * 76.8 / 2.0).to_radians();
            s.stood([0.0; 3], [0.0, half.sin(), 0.0, half.cos()]);
        }
        // Six ticks late: turned by three.
        let (sin, cos) = (3.0f64 * 76.8).to_radians().sin_cos();
        let feet = [2.5 * cos, 1.0, -2.5 * sin];
        assert!(s.had([2.5, 1.0, 0.0], feet));
        assert!(!s.had([2.5, 8.0, 0.0], feet));
        // Drawn between two ticks' places, 2.3 from each.
        let (sin, cos) = 280.8f64.to_radians().sin_cos();
        assert!(s.had([5.0, 1.0, 0.0], [5.0 * cos, 1.0, -5.0 * sin]));
    }

    fn floor_fits(at: V) -> Option<V> {
        floor_under(&[[-1.0, -0.5, -1.0, 2.0, 0.5, 2.0]], at, BODY)
    }

    #[test]
    fn the_server_finds_where_it_had_a_player_late_on_a_structure() {
        // Up a block a tick; the server has their feet six ticks late.
        let mut s = Stands::default();
        for y in 0..20 {
            s.stood([0.0, f64::from(y), 0.0], LEVEL);
        }
        assert_eq!(
            s.under([0.5, 14.5, 0.5], 20.0, floor_fits),
            Some([0.5, 0.5, 0.5])
        );
        assert_eq!(
            s.under([0.5, 13.9, 0.5], 20.0, floor_fits),
            Some([0.5, 0.5, 0.5])
        );
        assert_eq!(
            s.under([4.5, 14.5, 0.5], 20.0, floor_fits),
            None,
            "beside it"
        );
        assert_eq!(s.under([0.5, 30.5, 0.5], 20.0, floor_fits), None, "over it");
        // Over a floor that stands still, a jump's height up: not on it.
        let mut s = Stands::default();
        (0..5).for_each(|_| s.stood([0.0; 3], LEVEL));
        assert_eq!(
            s.under([0.5, 0.7, 0.5], 20.0, floor_fits),
            Some([0.5, 0.5, 0.5])
        );
        assert_eq!(
            s.under([0.5, 1.7, 0.5], 20.0, floor_fits),
            None,
            "a jump over it"
        );
        // Left behind by one that goes down a block a tick: it passed their feet.
        let mut s = Stands::default();
        for y in 0..10 {
            s.stood([0.0, -f64::from(y), 0.0], LEVEL);
        }
        for y in [-5.0, -5.2] {
            let on = s.under([0.5, y, 0.5], 20.0, floor_fits);
            assert_eq!(on, Some([0.5, 0.5, 0.5]), "{y}");
        }
        // Turned a quarter: what was its x is now its -z.
        let mut s = Stands::default();
        let quarter = std::f64::consts::FRAC_1_SQRT_2;
        s.stood([10.0, 0.0, 0.0], [0.0, quarter, 0.0, quarter]);
        let at = s.under([10.0, 0.5, -1.5], 20.0, floor_fits).unwrap();
        assert!(distance(at, [1.5, 0.5, 0.0]) < 1.0e-9, "{at:?}");
    }

    const FLOOR: u32 = 7;

    fn touched(ago: u32) -> Option<Touched> {
        Some(Touched {
            carrier: FLOOR,
            dim: 0,
            ago,
            at: [0.5, 0.5, 0.5],
        })
    }

    fn said(carrier: u32, at: V, dim: usize) -> Option<Said> {
        Some(Said { carrier, at, dim })
    }

    #[test]
    fn a_client_is_taken_at_its_word_only_on_a_structure_the_server_had_it_on() {
        let here = [1.5, 0.5, 0.5];
        let near = |at: V, _| at[0] < 2.0;
        let take = |t, s, dim| taken(t, s, dim, near);
        assert_eq!(
            take(touched(0), said(FLOOR, here, 0), 0),
            Some((FLOOR, here))
        );
        assert_eq!(
            take(touched(LATE), said(FLOOR, here, 0), 0),
            Some((FLOOR, here))
        );
        assert_eq!(take(None, said(FLOOR, here, 0), 0), None, "never on it");
        let late = touched(LATE + 1);
        assert_eq!(take(late, said(FLOOR, here, 0), 0), None, "long ago");
        assert_eq!(
            take(touched(0), said(FLOOR, here, 0), 1),
            None,
            "another level now"
        );
        // Refused, the server's own place stands while it has them on it.
        let own = Some((FLOOR, [0.5, 0.5, 0.5]));
        assert_eq!(
            take(touched(0), said(FLOOR + 1, here, 0), 0),
            own,
            "another structure"
        );
        assert_eq!(
            take(touched(0), said(FLOOR, here, 1), 0),
            own,
            "said in another level"
        );
        assert_eq!(
            take(touched(0), said(FLOOR, [3.5, 0.5, 0.5], 0), 0),
            own,
            "not by them"
        );
        for wild in [f64::NAN, f64::INFINITY, 1.0e9] {
            let said = said(FLOOR, [wild, 0.5, 0.5], 0);
            assert_eq!(taken(touched(0), said, 0, |_, _| true), own, "{wild}");
        }
        assert_eq!(take(touched(0), None, 0), own, "the client says nothing");
        assert_eq!(take(touched(1), None, 0), None, "off it");
        assert_eq!(
            taken(touched(0), None, 0, |_, _| false),
            None,
            "not by them either"
        );
    }

    #[test]
    fn a_client_says_its_place_a_word_a_tick_and_a_few_held_back() {
        let mut b = Budget::default();
        assert_eq!((0..20).filter(|_| b.spend()).count(), usize::from(SAYS));
        b.tick();
        assert!(b.spend());
        assert!(!b.spend());
        (0..100).for_each(|_| b.tick());
        assert_eq!((0..20).filter(|_| b.spend()).count(), usize::from(SAYS));
    }

    #[test]
    fn nobody_goes_through_a_wall_to_a_place() {
        let floor = [-4.0, -0.5, -4.0, 4.0, 0.5, 4.0];
        let wall = [1.0, 0.5, -4.0, 2.0, 3.5, 4.0];
        let slab = [-3.0, 0.5, -4.0, -2.0, 1.0, 4.0];
        let boxes = [floor, wall, slab];
        let (inside, outside) = ([0.0, 0.5, 0.0], [2.6, 0.5, 0.0]);
        assert!(!clear(&boxes, outside, inside, BODY), "through the wall");
        assert!(clear(&boxes, inside, [-0.5, 0.5, 1.0], BODY));
        assert!(
            clear(&boxes, inside, [-2.5, 1.0, 0.0], BODY),
            "onto the slab"
        );
        assert!(clear(&boxes, inside, inside, BODY));
    }

    /// Track along x at y 10, z 0.5.
    fn track() -> Graph {
        let mut g = Graph::default();
        let a = g.node(0, [-50.0, 10.0, 0.5]);
        let b = g.node(0, [50.0, 10.0, 0.5]);
        g.connect(a, b, None);
        g
    }

    #[test]
    fn beside_a_track_is_ground_but_not_where_a_train_passes() {
        let g = track();
        let lanes = Lanes::near(&g, std::iter::empty(), 0, [0.5, 12.0, 0.5], 9.0);
        assert!(lanes.hit([0.5, 10.0, 0.5], BODY), "on the rails");
        assert!(lanes.hit([0.5, 10.0, 2.0], BODY));
        assert!(!lanes.hit([0.5, 10.0, 2.5], BODY), "beside them");
        assert!(!lanes.hit([0.5, 15.0, 0.5], BODY), "over them");
        assert!(!lanes.hit([0.5, 8.0, 0.5], BODY), "under the bridge");
        let other = Lanes::near(&g, std::iter::empty(), 1, [0.5, 12.0, 0.5], 9.0);
        assert!(!other.hit([0.5, 10.0, 0.5], BODY), "another level's");
        // A tunnel 5 wide, and one of only its track.
        for (width, to) in [(2, Some(2)), (1, None)] {
            let floor = (-9..=9).flat_map(|x| (-width..=width).map(move |z| [x, 9, z]));
            let mut w = Blocks {
                lanes: Some(lanes.clone()),
                ..Blocks::of(floor.collect())
            };
            let wall = (-9..=9)
                .flat_map(|x| [-width - 1, width + 1].map(|z| (9..30).map(move |y| [x, y, z])));
            w.solid.extend(wall.flatten());
            let at = ground(&mut w, [0.5, 12.0, 0.5], BODY);
            assert_eq!(
                at.map(|at| (at[1], (at[2] - 0.5).abs() as i32)),
                to.map(|z| (10.0, z))
            );
        }
    }

    #[test]
    fn a_wide_train_and_a_turn_take_more_room() {
        let car = vec![([0, 0, 0], 1), ([3, 5, -3], 1), ([0, -2, 0], 1)];
        let cars = [([1, 0], &car)];
        let g = track();
        let lanes = Lanes::near(&g, cars.into_iter(), 0, [0.5, 12.0, 0.5], 9.0);
        assert!(lanes.hit([0.5, 10.0, 4.0], BODY));
        assert!(!lanes.hit([0.5, 10.0, 4.5], BODY));
        assert!(lanes.hit([0.5, 16.5, 0.5], BODY), "tall");
        assert!(lanes.hit([0.5, 8.0, 0.5], BODY), "hangs down");
        let mut g = Graph::default();
        let a = g.node(0, [0.0, 10.0, 0.0]);
        let b = g.node(0, [20.0, 10.0, 20.0]);
        let up = [0.0, 1.0, 0.0];
        let axes = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]];
        let turn = crate::bezier::Curve::new([[0.0, 10.0, 0.0], [20.0, 10.0, 20.0]], axes, [up; 2]);
        let mid = turn.position(0.5);
        g.connect(a, b, Some(turn));
        let lanes = Lanes::near(&g, std::iter::empty(), 0, mid, 9.0);
        let side = std::f64::consts::FRAC_1_SQRT_2;
        let off = |d: f64| [mid[0] + d * side, mid[1], mid[2] - d * side];
        assert!(lanes.hit(off(0.0), BODY));
        assert!(lanes.hit(off(3.0), BODY));
        assert!(!lanes.hit(off(4.0), BODY));
    }

    #[derive(Default)]
    struct Blocks {
        solid: Vec<[i32; 3]>,
        cells: Vec<([i32; 3], Cell)>,
        lanes: Option<Lanes>,
    }

    impl Blocks {
        fn of(solid: Vec<[i32; 3]>) -> Blocks {
            Blocks {
                solid,
                ..Blocks::default()
            }
        }

        fn with(solid: &[[i32; 3]], at: [i32; 3], cell: Cell) -> Blocks {
            Blocks {
                cells: vec![(at, cell)],
                ..Blocks::of(solid.to_vec())
            }
        }
    }

    impl Ground for Blocks {
        fn boxes(&mut self, b: Aabb) -> Vec<Aabb> {
            self.solid
                .iter()
                .map(|c| c.map(f64::from))
                .map(|[x, y, z]| [x, y, z, x + 1.0, y + 1.0, z + 1.0])
                .filter(|c| (0..3).all(|i| c[i] < b[i + 3] && c[i + 3] > b[i]))
                .collect()
        }

        fn cell(&mut self, at: [i32; 3]) -> Cell {
            let cell = self.cells.iter().find(|c| c.0 == at);
            cell.map_or(Cell::Open, |c| c.1)
        }

        fn bottom(&self) -> i32 {
            -64
        }

        fn in_the_way(&self, feet: V, body: [f64; 2]) -> bool {
            self.lanes.as_ref().is_some_and(|l| l.hit(feet, body))
        }
    }

    #[test]
    fn who_sat_under_a_low_ceiling_comes_down_to_the_floor_beside_the_track() {
        let lanes = Lanes::near(&track(), std::iter::empty(), 0, [0.5, 12.0, 0.5], 9.0);
        // A tunnel 6 wide, its ceiling 4 over its floor, and a seat's height 2.5 over it.
        let floor = (-9..=9).flat_map(|x| (-2..=3).map(move |z| [x, 9, z]));
        let ceiling = (-9..=9).flat_map(|x| (-2..=3).map(move |z| [x, 14, z]));
        let mut w = Blocks {
            lanes: Some(lanes),
            ..Blocks::of(floor.chain(ceiling).collect())
        };
        let walls = (-9..=9).flat_map(|x| [-3, 4].map(|z| (9..15).map(move |y| [x, y, z])));
        w.solid.extend(walls.flatten());
        assert_eq!(
            ground(&mut w, [0.5, 12.5, 1.5], BODY),
            Some([0.5, 10.0, 2.5])
        );
        // A floor with no room over it: none.
        let mut w = Blocks::of(vec![[0, 9, 0], [0, 11, 0]]);
        assert_eq!(below(&mut w, [0.5, 10.2, 0.5], BODY), None);
        // Inside a block with no room over it: none.
        let mut w = Blocks::of((9..20).map(|y| [0, y, 0]).collect());
        assert_eq!(ground(&mut w, [0.5, 12.5, 0.5], BODY).map(|at| at[1]), None);
    }

    #[test]
    fn they_stand_on_the_first_floor_below_however_deep() {
        let mut w = Blocks::of(vec![[0, 10, 0], [0, 3, 0]]);
        assert_eq!(
            ground(&mut w, [0.4, 80.3, 0.5], BODY),
            Some([0.4, 11.0, 0.5])
        );
        assert_eq!(
            ground(&mut w, [0.4, 11.0, 0.5], BODY),
            Some([0.4, 11.0, 0.5])
        );
        assert_eq!(ground(&mut w, [0.4, 3.9, 0.5], BODY), Some([0.4, 4.0, 0.5]));
    }

    #[test]
    fn who_is_in_a_block_comes_out_on_top_of_it() {
        let mut w = Blocks::of(vec![[0, 10, 0], [0, 11, 0]]);
        assert_eq!(
            ground(&mut w, [0.5, 10.5, 0.5], BODY),
            Some([0.5, 12.0, 0.5])
        );
    }

    #[test]
    fn nobody_is_put_in_harm_or_over_nothing() {
        let floor = [[0, 10, 0], [2, 10, 0]];
        let mut w = Blocks::with(&floor, [0, 11, 0], Cell::Harm);
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([2.5, 11.0, 0.5])
        );
        let mut w = Blocks::with(&floor, [0, 15, 0], Cell::Harm);
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([2.5, 11.0, 0.5]),
            "through lava"
        );
        assert_eq!(ground(&mut Blocks::default(), [0.5, 20.0, 0.5], BODY), None);
    }

    #[test]
    fn water_is_landed_in_only_where_it_reaches_a_floor() {
        let floor = [[0, 10, 0], [2, 10, 0]];
        let mut w = Blocks::with(&floor, [0, 15, 0], Cell::Water);
        w.cells.extend((11..15).map(|y| ([0, y, 0], Cell::Water)));
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([0.5, 15.0, 0.5])
        );
        let mut w = Blocks::with(&floor, [0, 15, 0], Cell::Water);
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([0.5, 11.0, 0.5]),
            "through water hanging over air"
        );
        let mut w = Blocks::with(&[], [0, 15, 0], Cell::Water);
        assert_eq!(ground(&mut w, [0.5, 20.0, 0.5], BODY), None, "over nothing");
    }
}
