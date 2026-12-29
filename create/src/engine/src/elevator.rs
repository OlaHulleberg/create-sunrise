//! Create's elevator (`ElevatorPulleyBlockEntity`, `ElevatorContraption`, `ElevatorColumn`,
//! `ElevatorContactBlock`): a structure hanging from an elevator pulley with one redstone
//! contact on its side; the elevator contacts in the column that contact faces are its floors,
//! and a contact given a redstone signal calls it there. It speeds up and slows down on its
//! own, at most twice a rope pulley's speed, and settles level with the floor.

use crate::contraption::Refused;
use crate::kinetics::Dir;

/// An elevator column (`ColumnCoords`): the x and z the contraption's contact faces into, and
/// the way the floors' contacts face (toward the elevator).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColumnKey {
    pub x: i32,
    pub z: i32,
    pub side: Dir,
}

/// `ElevatorColumn`: its contacts' heights (sorted), the floor it is called to and whether an
/// elevator runs in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Column {
    pub contacts: Vec<i32>,
    /// `targetedYLevel` once `targetAvailable`.
    pub target: Option<i32>,
    pub active: bool,
}

impl Column {
    /// `add`: kept sorted, once each.
    pub fn add(&mut self, y: i32) {
        if let Err(i) = self.contacts.binary_search(&y) {
            self.contacts.insert(i, y);
        }
    }

    pub fn remove(&mut self, y: i32) {
        self.contacts.retain(|c| *c != y);
    }

    /// `checkEmpty`: a column with no contacts and no elevator is forgotten.
    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty() && !self.active
    }
}

/// `ElevatorContactBlock.getColumnCoords`: a contact's column is its own x and z and facing.
pub fn column_of(pos: [i32; 3], facing: Dir) -> ColumnKey {
    ColumnKey {
        x: pos[0],
        z: pos[2],
        side: facing,
    }
}

/// `ElevatorContraption.capture` of the contraption's redstone contact (facing sideways) at
/// `local` (from the anchor): the column it faces into (the floors face back at it) and its
/// height in the structure (`contactYOffset`).
pub fn contraption_column(anchor: [i32; 3], local: [i32; 3], facing: Dir) -> (ColumnKey, i32) {
    let o = facing.offset();
    let front = [local[0] + o[0], local[1] + o[1], local[2] + o[2]];
    (
        ColumnKey {
            x: anchor[0] + front[0],
            z: anchor[2] + front[2],
            side: facing.opposite(),
        },
        front[1],
    )
}

/// `ElevatorContraption.assemble`'s checks once its structure is gathered: exactly one
/// horizontal redstone contact on it, and no elevator already active in its column. None when
/// it may start.
pub fn assemble_refused(contacts: usize, column_active: bool) -> Option<Refused> {
    match contacts {
        0 => Some(Refused::NoContacts),
        1 if column_active => Some(Refused::ColumnConflict),
        1 => None,
        _ => Some(Refused::TooManyContacts),
    }
}

/// `RedstoneContactBlock.hasValidContact`: the block a contact faces is a contact facing back.
pub fn faces_back(facing: Dir, other: Option<Dir>) -> bool {
    other == Some(facing.opposite())
}

/// `ElevatorContactBlock.getSignal`: 15 while powering, none into another elevator contact.
pub fn contact_signal(powering: bool, reader_is_contact: bool) -> i32 {
    if powering && !reader_is_contact {
        15
    } else {
        0
    }
}

/// `RedstoneContactBlock.getSignal` toward `side` (from the reader to the contact): 15 while
/// powered, none back into the contact it faces.
pub fn redstone_contact_signal(powered: bool, facing: Dir, side: Dir) -> i32 {
    if powered && side != facing.opposite() {
        15
    } else {
        0
    }
}

/// `getMovementSpeed`: toward `target` from `offset`, no faster than `speed × 2 / 512`
/// (at most 1.99 a tick), changing by at most `lerp(that, 0.0075, 0.0175)` a tick, and slowing
/// down to stop there (`sqrt(2 × distance × acceleration)`). Whether it has arrived (within
/// half a block).
pub fn movement(target: i32, offset: f32, rpm: f32, prev: f32) -> (f32, bool) {
    let diff = target as f32 - offset;
    let movement = (rpm * 2.0 / 512.0).clamp(-1.99, 1.99);
    let limit = movement.abs();
    let acceleration = 0.0075 + limit * (0.0175 - 0.0075);
    let deceleration = (2.0 * diff.abs() * acceleration).sqrt();
    let speed = diff
        .clamp(-limit, limit)
        .clamp(prev - acceleration, prev + acceleration)
        .clamp(-deceleration, deceleration);
    (speed, diff.abs() < 0.5)
}

/// A running elevator: where it was put together, its offset below the pulley (`offset`), its
/// structure's height in the world (the entity's y, apart from the offset while it settles),
/// its last speed, whether it has arrived, and its contact's column.
#[derive(Clone, Debug, PartialEq)]
pub struct Elevator {
    pub anchor: [i32; 3],
    pub initial: i32,
    pub offset: f32,
    pub y: f64,
    pub prev: f32,
    pub arrived: bool,
    pub range: i32,
    pub column: ColumnKey,
    /// `contactYOffset`, `minContactY`, `maxContactY`.
    pub contact_y: i32,
    pub min_contact: i32,
    pub max_contact: i32,
    pub blocks: Vec<([i32; 3], u32)>,
    /// `LinearActuatorBlockEntity`'s lazy tick (`setLazyTickRate(3)`): once at initialize, then
    /// every 4 ticks.
    pub lazy: crate::block_entity::SmartBlockEntity,
}

/// `LinearActuatorBlockEntity`: `setLazyTickRate(3)`.
pub const LAZY_TICK_RATE: i32 = 3;

/// More ticks than the slowest elevator travels its longest rope in.
const MOST_TICKS: i64 = 200_000;

/// What a tick did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tick {
    /// It arrived: the contact at this height in its column lights up (`triggerContact`).
    pub reached: Option<i32>,
    /// Its height changed by this much.
    pub moved: f64,
}

impl Elevator {
    /// `ElevatorPulleyBlockEntity.assemble`'s bookkeeping: anchored `initial` blocks under the
    /// pulley at `pulley_y`, its contact `contact_y` up in it.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pulley_y: i32,
        anchor: [i32; 3],
        initial: i32,
        range: i32,
        column: ColumnKey,
        contact_y: i32,
        blocks: Vec<([i32; 3], u32)>,
        longest_rope: i32,
    ) -> Elevator {
        let max_contact = pulley_y + contact_y - 1;
        Elevator {
            anchor,
            initial,
            offset: initial as f32,
            y: anchor[1] as f64,
            prev: 0.0,
            arrived: true,
            range,
            column,
            contact_y,
            min_contact: max_contact.saturating_sub(longest_rope),
            max_contact,
            blocks,
            lazy: crate::block_entity::SmartBlockEntity::new(LAZY_TICK_RATE),
        }
    }

    /// The floor (contact height) the column calls it to that it can reach
    /// (`getCurrentTargetY`).
    pub fn reachable(&self, target: Option<i32>) -> Option<i32> {
        target.filter(|y| (self.min_contact..=self.max_contact).contains(y))
    }

    /// `assemble`'s first target: the floor level with its contact now.
    pub fn floor_now(&self, pulley_y: i32) -> i32 {
        pulley_y + self.contact_y - 1 - self.offset as i32
    }

    /// `toPosition`.
    pub fn base(&self, offset: f32) -> f64 {
        f64::from(self.anchor[1] + self.initial) - f64::from(offset)
    }

    /// One call of `getMovementSpeed`: it keeps the speed (`prevSpeed`) and whether it arrived.
    fn speed(&mut self, target_offset: i32, rpm: f32) -> f32 {
        let (s, arrived) = movement(target_offset, self.offset, rpm, self.prev);
        self.prev = s;
        self.arrived = arrived;
        s
    }

    /// One tick (`LinearActuatorBlockEntity.tick`, then `ElevatorPulleyBlockEntity.tick`),
    /// called to `target` (the column's floor, if it can reach it). `getMovementSpeed` runs as
    /// often as Create calls it: once, or three times while it travels.
    pub fn tick(&mut self, pulley_y: i32, rpm: f32, target: Option<i32>) -> Tick {
        let was_arrived = self.arrived;
        let before = self.y;
        let target = self.reachable(target);
        let target_offset =
            target.map_or(self.offset as i32, |t| pulley_y - t + self.contact_y - 1);
        let first = self.speed(target_offset, rpm);
        let new = self.offset + first;
        // `moveAndCollideContraption`: no collisions for an elevator, and no move once there.
        if !self.arrived {
            let s = self.speed(target_offset, rpm);
            self.speed(target_offset, rpm);
            self.y -= f64::from(s);
        }
        self.offset = new;
        if self.offset <= 0.0 || self.offset >= self.range as f32 {
            self.offset = self.offset.clamp(0.0, self.range as f32);
            if !self.arrived {
                self.speed(target_offset, rpm);
                self.speed(target_offset, rpm);
            }
            self.y = self.base(self.offset);
        }
        let mut reached = None;
        if self.arrived {
            let level = target.unwrap_or((0.5 + self.y).floor() as i32 + self.contact_y);
            if !was_arrived {
                reached = Some(level);
            }
            let mut diff = f64::from(level) - self.y - f64::from(self.contact_y);
            if diff.abs() > 1.0 / 128.0 {
                diff *= 0.25;
            }
            self.y += diff;
        }
        Tick {
            reached,
            moved: self.y - before,
        }
    }

    /// `tick` while an actor stalls it: it takes up speed and stays where it is.
    pub fn hold(&mut self, pulley_y: i32, rpm: f32, target: Option<i32>) {
        let target_offset = self
            .reachable(target)
            .map_or(self.offset as i32, |t| pulley_y - t + self.contact_y - 1);
        self.speed(target_offset, rpm);
    }

    /// Runs it on by `ticks` ticks, or until it stands at its floor: a client that comes to see it
    /// hears where it was as it was last told of, `ticks` ago.
    pub fn run_on(&mut self, ticks: i64, pulley_y: i32, rpm: f32, target: Option<i32>) {
        for _ in 0..ticks.min(MOST_TICKS) {
            if self.settled(target) || (rpm == 0.0 && self.prev == 0.0 && !self.arrived) {
                break;
            }
            self.tick(pulley_y, rpm, target);
        }
    }

    /// `SmartBlockEntity.tick`'s lazy tick, then `ElevatorPulleyBlockEntity.lazyTick`: standing
    /// at its floor (arrived, with its target offset its own), it lights the contact at the
    /// height its contact is at (`triggerContact(ec, floor(0.5 + y))`). Called once a tick
    /// before `tick`, while it runs.
    pub fn lazy_tick(&mut self, pulley_y: i32, target: Option<i32>) -> Option<i32> {
        if !self.lazy.tick() || !self.arrived {
            return None;
        }
        let target_offset = self
            .reachable(target)
            .map_or(self.offset as i32, |t| pulley_y - t + self.contact_y - 1);
        if target_offset != self.offset as i32 {
            return None;
        }
        Some((0.5 + self.y).floor() as i32 + self.contact_y)
    }

    /// Nothing more to do until it is called elsewhere: there, level with its floor, still.
    pub fn settled(&self, target: Option<i32>) -> bool {
        let Some(level) = self.reachable(target) else {
            return self.arrived && self.prev.abs() < 1.0 / 1024.0;
        };
        self.arrived
            && self.prev.abs() < 1.0 / 1024.0
            && (self.y + f64::from(self.contact_y) - f64::from(level)).abs() < 1e-6
    }

    /// Where it goes back into the world (`disassemble`: at the whole offset nearest).
    pub fn placed_at(&self) -> [i32; 3] {
        let grid = crate::pulley::grid_offset(self.offset, self.range);
        [
            self.anchor[0],
            self.anchor[1] + self.initial - grid,
            self.anchor[2],
        ]
    }
}

/// How far an elevator's client may be off the clock: a message comes a tick sooner or later.
const NEAR: i64 = 1;

/// The server sets its clients' clock every so many of its ticks.
const SETS: i64 = 20;

/// How far that sets it back at once on a server that can't keep up: less may be messages that come
/// late.
const SLOW: i64 = 5;

/// How long an elevator's client may be ahead of its clock. The clock runs on while the server
/// stands still, and the server then runs most of the ticks it missed at once.
const AHEAD: u32 = 20;

/// The most of what it is off by that a client's elevator makes up for in a tick. The server takes
/// a rider's move that far as one.
const MAKES_UP: f64 = 4.0;

/// How much slower a client's elevator gets in a tick, of its own speed. Who rides it up slows down
/// by no more than falling does, and would leave its floor.
const BRAKES: f64 = 0.08;

/// An elevator as a client has it, which runs its ticks on from where the server told of it. The
/// game drops the ticks a client missed in a freeze and sets its clock on instead, so the elevator
/// goes by that clock. As a client in Create closes in on a linear actuator (`clientOffsetDiff`),
/// what it is off by shrinks by half a tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub e: Elevator,
    /// The clock's tick it has run up to.
    ran: i64,
    /// For how many ticks it has been ahead of its clock.
    ahead: u32,
    /// Its clock a tick ago, and for how many ticks that has stood still.
    clock: (i64, i64),
    /// The server's clock as it seems, how much of a tick it goes on in one of the client's, the
    /// ticks since the client's own was last set by it, by how much, and whether that was back for the
    /// second time in a row.
    server: f64,
    pace: f64,
    since: i64,
    set: i64,
    again: bool,
    /// How much of a tick it goes on in one of the client's, how far its last tick took it, and how
    /// much of that way it has gone.
    speed: f64,
    way: f64,
    gone: f64,
    /// How far from where it is it is drawn.
    off: f64,
    /// Where it was drawn a tick ago, and where its own motion in the last tick began.
    last: f64,
    from: f64,
}

impl Seen {
    /// An elevator the server told of as it was at `since`.
    pub fn told(e: Elevator, since: i64) -> Seen {
        let y = e.y;
        Seen {
            e,
            ran: since,
            ahead: 0,
            clock: (since, 0),
            server: since as f64,
            pace: 1.0,
            since: 0,
            set: 0,
            again: false,
            speed: 1.0,
            way: 0.0,
            gone: 1.0,
            off: 0.0,
            last: y,
            from: y,
        }
    }

    /// Runs it on to `now`, and has it drawn on from where `last`, the same one before the server
    /// told of it anew, is drawn.
    pub fn comes_upon(
        &mut self,
        now: i64,
        (pulley_y, rpm, target): (i32, f32, Option<i32>),
        last: Option<&Seen>,
    ) {
        self.e.run_on(now - self.ran, pulley_y, rpm, target);
        self.ran = self.ran.max(now);
        (self.clock, self.server) = ((now, 0), now as f64);
        (self.last, self.from) = (self.e.y, self.e.y);
        // Its blocks come with where it last set off from, and only then the rest: nobody has seen it
        // there, nor stands on it.
        let known = |l: &Seen| l.set != 0 || l.since > SETS;
        let same =
            |l: &&Seen| (l.e.anchor, l.e.initial) == (self.e.anchor, self.e.initial) && known(l);
        if let Some(l) = last.filter(same) {
            self.off = l.y() - self.e.y;
            (self.last, self.from) = (l.last, l.from);
            (self.pace, self.since) = (l.pace, l.since);
            (self.set, self.again, self.speed) = (l.set, l.again, l.speed);
        }
    }

    /// A client tick, its clock at `now`.
    pub fn tick(&mut self, now: i64, pulley_y: i32, rpm: f32, target: Option<i32>) {
        self.last = self.y();
        // `/tick freeze`: the server's stands still, with the clock.
        let stood = if self.clock.0 == now {
            self.clock.1 + 1
        } else {
            0
        };
        let set = now - self.clock.0 - 1;
        self.clock = (now, stood);
        if stood > NEAR {
            self.from = self.last;
            return;
        }
        let now = self.paced(now, set);
        let behind = now - self.ran - 1;
        self.ahead = if behind < -NEAR { self.ahead + 1 } else { 0 };
        if behind > NEAR {
            let y = self.y();
            self.e.run_on(behind, pulley_y, rpm, target);
            (self.off, self.gone) = (y - self.e.y, 1.0);
            self.ran += behind;
        }
        let waits = self.ahead > if self.is_slow() { 0 } else { AHEAD };
        let pace = if self.is_slow() { self.pace } else { 1.0 };
        // It never goes back along its way: that would leave its riders in the air.
        let speed = if waits { pace / 8.0 } else { pace };
        self.speed = speed.max(self.speed - BRAKES);
        let y = self.along();
        if self.e.settled(target) {
            self.ran = now;
        } else {
            self.gone += self.speed;
            if self.gone > 1.0 {
                self.way = self.e.tick(pulley_y, rpm, target).moved;
                self.gone -= 1.0;
                self.ran += 1;
            }
        }
        let own = self.along() - y;
        if self.speed == 1.0 || self.e.settled(target) {
            self.off += self.along() - self.e.y;
            self.gone = 1.0;
        }
        self.off -= (self.off / 2.0).clamp(-MAKES_UP, MAKES_UP);
        if self.off.abs() < 1.0 / 128.0 {
            self.off = 0.0;
        }
        self.from = self.y() - own;
    }

    /// The tick the server is at, the client's clock at `now` after it was `set` on by so much. That
    /// runs ahead of a server that can't keep up and is set back every [`SETS`] of its ticks.
    fn paced(&mut self, now: i64, set: i64) -> i64 {
        self.since += 1;
        if set > NEAR && self.again {
            // The client's own ticks were held up: that says nothing of the server's.
            (self.since, self.server) = (0, now as f64);
        } else if set.abs() > NEAR {
            let ran = self.since + set;
            let again = set < 0 && self.set < 0 && (SETS / 2..2 * SETS).contains(&ran);
            let ran = if again { ran } else { SETS };
            self.pace = if again || set <= -SLOW {
                (ran as f64 / (ran - set) as f64).max(0.1)
            } else {
                1.0
            };
            (self.since, self.set, self.again, self.server) = (0, set, again, now as f64);
        } else if self.since as f64 > SETS as f64 / self.pace + 10.0 {
            self.pace = 1.0;
        }
        self.server = (self.server + self.pace).min(now as f64);
        if self.is_slow() {
            self.server as i64
        } else {
            now
        }
    }

    /// Whether the server can't keep up. One that hitched and ran the ticks it missed at once sets the
    /// clock on again sooner, and so does the next message after one that came late.
    fn is_slow(&self) -> bool {
        self.pace < 1.0 && (self.again || self.since > SETS + self.set + 2)
    }

    /// How far along its way it is.
    fn along(&self) -> f64 {
        self.e.y - self.way * (1.0 - self.gone)
    }

    /// Where it is drawn as of the last tick.
    pub fn y(&self) -> f64 {
        self.along() + self.off
    }

    /// Where it is drawn `partial` of the way there from the tick before.
    pub fn between(&self, partial: f64) -> f64 {
        self.last + (self.y() - self.last) * partial
    }

    /// Where its own motion in the last tick began: what it made up for besides takes who stands on
    /// it along, but gives them no speed.
    pub fn from(&self) -> f64 {
        self.from
    }
}

/// One floor of an elevator's column as its contraption controls list it
/// (`ElevatorColumn.compileNamesList`): its contact's height and names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Floor {
    pub y: i32,
    pub short: String,
    pub long: String,
}

/// What an elevator's contraption controls show (`ElevatorFloorSelection` after
/// `tickFloorSelection`): the floor picked, its names, and whether it is the floor the elevator
/// is called to. `unreachable`: the long name is `contraption.controls.floor_unreachable`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub target_y: i32,
    pub short: String,
    pub long: String,
    pub unreachable: bool,
    pub matches_target: bool,
}

/// `ContraptionControlsMovement.tickFloorSelection`: the picked `index` kept within the floors
/// (`X`, `No Floors` without any), read against the floor the elevator is called to
/// (`clientYTarget`) and the contacts it can reach (`isTargetUnreachable`).
pub fn select_floor(
    index: &mut i32,
    floors: &[Floor],
    client_target: i32,
    min_contact: i32,
    max_contact: i32,
) -> Selection {
    if floors.is_empty() {
        *index = 0;
        return Selection {
            target_y: 0,
            short: "X".into(),
            long: "No Floors".into(),
            unreachable: false,
            matches_target: true,
        };
    }
    *index = (*index).clamp(0, floors.len() as i32 - 1);
    let f = &floors[*index as usize];
    Selection {
        target_y: f.y,
        short: f.short.clone(),
        long: f.long.clone(),
        unreachable: f.y < min_contact || f.y > max_contact,
        matches_target: f.y == client_target,
    }
}

/// `syncControlDisplays`: the index of the floor the elevator is called to, which every one of
/// its controls shows when the floors or the call change.
pub fn floor_index(floors: &[Floor], client_target: i32) -> Option<i32> {
    floors
        .iter()
        .rposition(|f| f.y == client_target)
        .map(|i| i as i32)
}

/// Catnip's `LerpedFloat`, as contraption controls' animations use it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lerped {
    pub previous: f32,
    pub value: f32,
    pub target: f32,
    pub speed: f32,
    /// The chaser: none (`null`), `LINEAR` or `EXP`.
    pub chaser: Option<bool>,
    pub angular: bool,
}

/// `AngleHelper.getShortestAngleDiff`.
fn shortest_angle_diff(current: f64, target: f64) -> f32 {
    let (c, t) = (current % 360.0, target % 360.0);
    (((((t - c) % 360.0) + 540.0) % 360.0) - 180.0) as f32
}

/// `Mth.equal`.
fn equal(a: f64, b: f64) -> bool {
    (b - a).abs() < 1.0e-5
}

impl Lerped {
    /// `setValue`.
    pub fn set(&mut self, v: f32) {
        self.previous = self.value;
        self.value = v;
    }

    /// `updateChaseTarget`: an angular one takes the shortest way.
    pub fn update_target(&mut self, target: f32) {
        self.target = if self.angular {
            self.value + shortest_angle_diff(f64::from(self.value), f64::from(target))
        } else {
            target
        };
    }

    /// `chase(value, speed, LINEAR or EXP)`.
    pub fn chase(&mut self, target: f32, speed: f32, linear: bool) {
        self.update_target(target);
        self.speed = speed;
        self.chaser = Some(linear);
    }

    /// `tickChaser`.
    pub fn tick(&mut self) {
        self.previous = self.value;
        let Some(linear) = self.chaser else {
            return;
        };
        if equal(f64::from(self.value), f64::from(self.target)) {
            self.value = self.target;
            return;
        }
        let (c, s, t) = (
            f64::from(self.value),
            f64::from(self.speed),
            f64::from(self.target),
        );
        self.value = if linear {
            (c + (t - c).clamp(-s, s)) as f32
        } else {
            (c + (t - c) * s) as f32
        };
    }

    /// `settled`: still, and at what it chases.
    pub fn settled(&self) -> bool {
        let (p, v) = (f64::from(self.previous), f64::from(self.value));
        equal(p, v) && (self.chaser.is_none() || equal(v, f64::from(self.target)))
    }

    /// `getValue(partialTicks)`: linear, or `AngleHelper.angleLerp` for an angular one.
    pub fn at(&self, partial: f32) -> f32 {
        let (p, c, t) = (
            f64::from(partial),
            f64::from(self.previous),
            f64::from(self.value),
        );
        if self.angular {
            (c + f64::from(shortest_angle_diff(c, t)) * p) as f32
        } else {
            (c + (t - c) * p) as f32
        }
    }
}

/// A contraption controls block's animations on a moving contraption as its client runs them
/// (`ContraptionControlsBlockEntity.button` and `indicator`), and on an elevator the floor it
/// shows (`ElevatorFloorSelection.currentIndex`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlsAnim {
    pub button: Lerped,
    pub indicator: Lerped,
    pub index: i32,
}

impl Default for ControlsAnim {
    fn default() -> Self {
        ControlsAnim {
            // `LerpedFloat.linear().startWithValue(0).chase(0, 0.125f, Chaser.EXP)`.
            button: Lerped {
                speed: 0.125,
                chaser: Some(false),
                ..Lerped::default()
            },
            // `LerpedFloat.angular().startWithValue(0)`.
            indicator: Lerped {
                angular: true,
                ..Lerped::default()
            },
            index: 0,
        }
    }
}

impl ControlsAnim {
    /// `pressButton`.
    pub fn press(&mut self) {
        self.button.set(1.0);
    }

    /// `tickAnimations`.
    pub fn tick(&mut self) {
        self.button.tick();
        self.indicator.tick();
    }

    /// `ContraptionControlsMovement.tick` on an elevator after `tickFloorSelection`: the
    /// animations, then the indicator turning in eighths toward the floor the elevator is called
    /// to (`clientYTarget`) from the height its contact is at (`currentY`), settling at 0 there.
    pub fn tick_elevator(&mut self, client_target: i32, current_y: i32) {
        self.tick();
        let at_target = client_target == current_y;
        let indicator = &mut self.indicator;
        let current = indicator.target;
        let below = if at_target {
            current > 0.0
        } else {
            client_target <= current_y
        };
        if current == 0.0 && !at_target {
            let start = if below { 181.0 } else { -181.0 };
            indicator.set(start);
            indicator.update_target(start);
            self.tick();
            return;
        }
        let stage = (((current % 360.0) + 360.0) % 360.0).floor() as i32;
        if !at_target || stage / 45 != 0 {
            let increment = if stage / 45 == if below { 4 } else { 3 } {
                2.25
            } else {
                33.75
            };
            let step = if below { increment } else { -increment };
            indicator.chase(current + step, 45.0, true);
            return;
        }
        indicator.set(0.0);
        indicator.update_target(0.0);
    }

    /// `ContraptionControlsRenderer`: the indicator's partial (`CONTRAPTION_CONTROLS_INDICATOR`
    /// 0 to 7) this frame.
    pub fn indicator_part(&self, partial: f32) -> usize {
        let v = self.indicator.at(partial) as i32;
        (((v / 45) % 8 + 8) % 8) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_elevator_needs_one_contact_and_an_inactive_column() {
        assert_eq!(assemble_refused(0, false), Some(Refused::NoContacts));
        assert_eq!(assemble_refused(0, true), Some(Refused::NoContacts));
        assert_eq!(assemble_refused(2, false), Some(Refused::TooManyContacts));
        assert_eq!(assemble_refused(2, true), Some(Refused::TooManyContacts));
        assert_eq!(assemble_refused(1, true), Some(Refused::ColumnConflict));
        assert_eq!(assemble_refused(1, false), None);
    }

    fn elevator() -> Elevator {
        // A pulley at y 20; the car's top under 4 free blocks (anchor y 15), its contact one
        // block down in it facing east (contact y offset -1, column at x 1).
        let (column, contact_y) = contraption_column([0, 15, 0], [0, -1, 0], Dir::East);
        assert_eq!(
            column,
            ColumnKey {
                x: 1,
                z: 0,
                side: Dir::West
            }
        );
        assert_eq!(contact_y, -1);
        Elevator::new(
            20,
            [0, 15, 0],
            4,
            crate::pulley::extension_range(384, 20, -64),
            column,
            contact_y,
            vec![([0, 0, 0], 1), ([0, -1, 0], 2)],
            384,
        )
    }

    #[test]
    fn who_comes_to_see_it_later_has_it_where_it_is() {
        for ticks in [0, 1, 30, 100_000] {
            let mut seen = elevator();
            seen.arrived = false;
            let mut on = seen.clone();
            for _ in 0..ticks {
                on.tick(20, 64.0, Some(4));
            }
            seen.run_on(ticks, 20, 64.0, Some(4));
            assert!((seen.y - on.y).abs() < 1.0e-6, "{ticks}");
        }
    }

    /// An elevator called to the floor at y 4 at the clock's tick 100, as the server and a client
    /// that heard of it then have it.
    fn called() -> (Elevator, Seen) {
        let mut e = elevator();
        e.arrived = false;
        (e.clone(), Seen::told(e, 100))
    }

    #[test]
    fn after_a_freeze_the_client_s_elevator_is_soon_where_the_server_s_is() {
        let (mut server, mut seen) = called();
        let mut ticks = 0;
        // The client runs ten ticks, and with the next its clock goes on by thirty.
        for now in (101..=110).chain(140..=152) {
            while ticks < now - 100 {
                server.tick(20, 64.0, Some(4));
                ticks += 1;
            }
            let (was, own) = (seen.y(), seen.e.prev);
            seen.tick(now, 20, 64.0, Some(4));
            assert_eq!([0.0, 1.0].map(|p| seen.between(p)), [was, seen.y()]);
            let step = seen.y() - was;
            assert!(step.abs() < MAKES_UP + 0.3, "{now}: {step}");
            // Whoever stands on it has the speed it goes at by itself.
            assert!((seen.y() - seen.from()).abs() < 0.3, "{now} {own}");
            if now <= 110 {
                assert_eq!((seen.y(), seen.from()), (server.y, was), "{now}");
            }
        }
        assert_eq!(seen.y(), server.y);
        assert!(
            (5.0..9.0).contains(&server.y),
            "still under way: {}",
            server.y
        );
    }

    #[test]
    fn a_clock_a_tick_off_leaves_the_client_s_elevator_alone() {
        let (mut on, mut seen) = called();
        for now in [101, 101, 103, 104, 106, 106, 107] {
            on.tick(20, 64.0, Some(4));
            seen.tick(now, 20, 64.0, Some(4));
            assert_eq!((seen.y(), seen.off), (on.y, 0.0), "{now}");
        }
    }

    /// `/tick freeze`: the client's ticks go on, its clock doesn't.
    #[test]
    fn while_the_clock_stands_the_elevator_does() {
        let (mut on, mut seen) = called();
        for now in 101..=115 {
            on.tick(20, 64.0, Some(4));
            seen.tick(now, 20, 64.0, Some(4));
        }
        for tick in 1..=200 {
            let was = seen.y();
            seen.tick(115, 20, 64.0, Some(4));
            assert!(seen.y() == was || tick <= NEAR, "{tick}");
        }
        for now in 116..=130 {
            on.tick(20, 64.0, Some(4));
            seen.tick(now, 20, 64.0, Some(4));
        }
        assert!((seen.y() - on.y).abs() < 0.3, "{} {}", seen.y(), on.y);
    }

    #[test]
    fn an_elevator_ahead_of_a_slow_server_waits_for_it_and_never_goes_back() {
        // The client's clock runs by itself, and the server sets it every 20 of its own ticks.
        for runs in [0.3, 0.5, 0.8] {
            let mut server = high_up();
            let mut seen = Seen::told(server.clone(), 100);
            let (mut clock, mut now, mut ran) = (100, 100, 0.0);
            let (mut ahead, mut most) = (0, 0);
            for tick in 1..=4500 {
                ran += runs;
                now += 1;
                if ran >= 1.0 {
                    ran -= 1.0;
                    clock += 1;
                    server.tick(305, 64.0, Some(4));
                    if clock % 20 == 0 {
                        now = clock;
                    }
                    // The server lets who is that far ahead of it float for 80 ticks.
                    ahead = if seen.y() < server.y - 0.3 {
                        ahead + 1
                    } else {
                        0
                    };
                    most = most.max(ahead);
                }
                let was = seen.y();
                seen.tick(now, 305, 64.0, Some(4));
                assert!(seen.y() <= was, "{runs} {tick}: from {was} to {}", seen.y());
            }
            assert!(most < 80, "{runs}: {most}");
            assert_eq!(seen.y(), server.y, "{runs}");
        }
        // One that stands at its floor stays there.
        let mut stands = Seen::told(elevator(), 100);
        (0..50).for_each(|_| stands.tick(60, 20, 64.0, Some(14)));
        assert_eq!((stands.y(), stands.off), (15.0, 0.0));
    }

    /// One called down over 280 blocks, under a pulley at 305.
    fn high_up() -> Elevator {
        let e = called().0;
        Elevator {
            anchor: [0, 300, 0],
            initial: 5,
            offset: 5.0,
            y: 300.0,
            range: 400,
            min_contact: -500,
            max_contact: 500,
            ..e
        }
    }

    /// A client whose elevator goes down at 256 rpm, against a server that runs `runs` ticks in each of
    /// the client's and sets its clock every 20 of its own. It is told of the elevator `into` ticks
    /// after the clock was set. The most ticks it went ahead of the server or behind, and the farthest
    /// it went in a tick.
    fn against(runs: impl Fn(i64) -> f64, into: i64) -> (i64, i64, f64) {
        let mut server = high_up();
        let mut seen = None;
        let (mut clock, mut now, mut ran) = (1000, 1000, 0.0);
        let (mut ahead, mut behind, mut farthest) = (0, 0, 0.0_f64);
        let mut was = std::collections::VecDeque::from([server.y]);
        for tick in -200..900 {
            now += 1;
            ran += runs(tick.max(0));
            while ran >= 1.0 {
                ran -= 1.0;
                clock += 1;
                if (clock - into) % 20 == 0 {
                    now = clock;
                }
                if seen.is_some() {
                    server.tick(305, 256.0, Some(4));
                    was.push_front(server.y);
                }
            }
            if tick == 0 {
                let mut told = Seen::told(server.clone(), clock);
                told.comes_upon(now, (305, 256.0, Some(4)), None);
                seen = Some(told);
            }
            let Some(seen) = &mut seen else { continue };
            let y = seen.y();
            seen.tick(now, 305, 256.0, Some(4));
            farthest = farthest.max(y - seen.y());
            if server.y > 60.0 {
                let off = was.iter().position(|y| *y <= seen.y() + 0.01);
                if let Some(off) = off {
                    behind = behind.max(off as i64);
                } else {
                    ahead = ahead.max((server.y - seen.y()).ceil() as i64);
                }
            }
        }
        assert!((seen.unwrap().y() - server.y).abs() < 0.01, "at its floor");
        (ahead, behind, farthest)
    }

    #[test]
    fn a_hitch_the_server_makes_up_for_is_not_seen_on_the_client_s_elevator() {
        for (into, long) in (0..20).flat_map(|into| [(into, 4), (into, 10), (into, 18)]) {
            let hitch = |tick| match tick - 50 {
                t if (0..long).contains(&t) => 0.0,
                t if t == long => long as f64 + 1.0,
                _ => 1.0,
            };
            let (_, behind, farthest) = against(hitch, into);
            assert!(
                behind <= 1 && farthest < 1.01,
                "{into} {long}: {behind}, {farthest}"
            );
        }
    }

    #[test]
    fn an_elevator_first_seen_on_a_slow_server_goes_as_it_does() {
        for (into, runs) in (0..20).flat_map(|i| [0.95, 0.9, 0.8, 0.65, 0.5].map(|r| (i, r))) {
            let (ahead, behind, farthest) = against(|_| runs, into);
            assert!(
                ahead <= 25 && behind <= 6,
                "{into} {runs}: {ahead} {behind}"
            );
            assert!(farthest < 2.5, "{into} {runs}: {farthest}");
        }
    }

    #[test]
    fn who_rides_up_on_a_slow_server_is_not_thrown_off() {
        for runs in [0.9, 0.65, 0.5] {
            let mut seen = Seen::told(high_up(), 1000);
            seen.e.y = 0.0;
            seen.e.offset = 305.0;
            let (mut clock, mut now, mut ran, mut goes) = (1000, 1000, 0.0, 0.0);
            for tick in 0..150 {
                now += 1;
                ran += runs;
                if ran >= 1.0 {
                    ran -= 1.0;
                    clock += 1;
                    if clock % 20 == 0 {
                        now = clock;
                    }
                }
                seen.tick(now, 305, 256.0, Some(300));
                let speed = seen.y() - seen.from();
                // Who it no longer pushes falls by as much.
                assert!(speed >= goes - 0.081, "{runs} {tick}: {goes} to {speed}");
                goes = speed;
            }
            assert!(seen.e.y > 60.0 && goes > 0.0, "{runs}: {}", seen.e.y);
        }
    }

    #[test]
    fn an_elevator_just_come_into_view_is_at_once_where_it_is() {
        for (seen_for, eases) in [(1, false), (100, true)] {
            let mut old = Seen::told(high_up(), 0);
            old.comes_upon(1000, (305, 0.0, Some(4)), None);
            (0..seen_for).for_each(|t| old.tick(1001 + t, 305, 0.0, Some(4)));
            let mut new = Seen::told(high_up(), 900);
            new.comes_upon(1000 + seen_for, (305, 256.0, Some(4)), Some(&old));
            assert_eq!(new.y() == old.y(), eases, "{seen_for}");
            assert_eq!(new.y() == new.e.y, !eases, "{seen_for}");
        }
    }

    #[test]
    fn once_the_server_keeps_up_again_the_elevator_soon_does() {
        for (into, slow) in (0..20).flat_map(|into| [(into, 20), (into, 100), (into, 160)]) {
            let runs = |tick| if tick < slow { 0.5 } else { 1.0 };
            let (ahead, behind, _) = against(runs, into);
            // The server knows where a structure stood in its last 40 ticks.
            assert!(
                ahead <= 25 && behind < 40,
                "{into} {slow}: {ahead} {behind}"
            );
        }
    }

    /// The client's clock before the server first sets it, or in another world's time.
    #[test]
    fn an_elevator_seen_with_the_clock_far_off_still_gets_to_its_floor() {
        for far in [-100_000, 100_000] {
            let mut seen = called().1;
            seen.comes_upon(100 + far, (20, 64.0, Some(4)), None);
            for now in (101 + far..110 + far).chain(110..1500) {
                seen.tick(now, 20, 64.0, Some(4));
            }
            assert_eq!(seen.y(), 5.0, "{far}");
        }
    }

    #[test]
    fn an_elevator_told_of_anew_goes_on_from_where_it_is_drawn() {
        let (mut there, mut last) = called();
        there.run_on(1000, 20, 64.0, Some(4));
        (101..=130).for_each(|now| last.tick(now, 20, 64.0, Some(4)));
        // It arrived while the client was frozen.
        let mut seen = Seen::told(there.clone(), 180);
        seen.comes_upon(181, (20, 64.0, Some(4)), Some(&last));
        assert_eq!(seen.y(), last.y());
        let mut y = seen.y();
        for now in 182..=195 {
            seen.tick(now, 20, 64.0, Some(4));
            assert!(seen.y() <= y && seen.from() == seen.y(), "{now}");
            y = seen.y();
        }
        assert_eq!(y, there.y);
        // Another one, put together elsewhere since, is where it is.
        let mut other = Seen::told(there.clone(), 180);
        other.e.anchor[1] += 1;
        other.comes_upon(181, (20, 64.0, Some(4)), Some(&last));
        assert_eq!(other.y(), there.y);
    }

    #[test]
    fn it_accelerates_and_slows_down_to_its_floor() {
        // 64 rpm: 0.25 blocks a tick at most, 0.01 a tick more each time.
        let (s, arrived) = movement(10, 0.0, 64.0, 0.0);
        assert!((s - 0.01).abs() < 1e-6 && !arrived, "{s}");
        let (s, _) = movement(10, 0.0, 64.0, 0.25);
        assert_eq!(s, 0.25);
        // Near the floor it slows: sqrt(2 × 0.1 × 0.01).
        let (s, arrived) = movement(10, 9.9, 64.0, 0.25);
        assert!((s - 0.044_721).abs() < 1e-5 && arrived, "{s}");
        // Down or up: the speed's sign doesn't matter.
        assert_eq!(
            movement(10, 0.0, -64.0, 0.0).0,
            movement(10, 0.0, 64.0, 0.0).0
        );
    }

    #[test]
    fn a_called_elevator_goes_to_its_floor_and_stops_level() {
        let mut e = elevator();
        // Assembled level with the floor at y 14 (the pulley's y + contact y - 1 - offset).
        assert_eq!(e.floor_now(20), 14);
        let start = e.floor_now(20);
        // Called down to the floor at y 3: it travels, arrives once, and settles level.
        let mut reached = Vec::new();
        let mut ticks = 0;
        while !e.settled(Some(3)) {
            let t = e.tick(20, 64.0, Some(3));
            reached.extend(t.reached);
            ticks += 1;
            assert!(ticks < 1000, "settles");
        }
        assert_eq!(reached, vec![3]);
        // Its contact level with the floor: the car's anchor at y 4, contact at 3.
        assert!((e.y - 4.0).abs() < 1e-6, "{}", e.y);
        assert_eq!(e.placed_at(), [0, 4, 0]);
        // And back up to where it started.
        let mut back = Vec::new();
        while !e.settled(Some(start)) {
            back.extend(e.tick(20, 64.0, Some(start)).reached);
        }
        assert_eq!(back, vec![start]);
        assert_eq!(e.placed_at(), [0, 15, 0]);
        // A floor out of its reach (above the pulley) is ignored: it stays.
        let before = e.clone();
        e.tick(20, 64.0, Some(40));
        assert_eq!(e.y, before.y);
    }

    #[test]
    fn a_standing_elevator_lights_its_contact_on_each_lazy_tick() {
        let mut e = elevator();
        // Level with the floor at y 14, its contact (1 up from the car's origin).
        let lit: Vec<i32> = (1..=12)
            .filter_map(|t| e.lazy_tick(20, None).map(|_| t))
            .collect();
        assert_eq!(
            lit,
            [1, 4, 8, 12],
            "once on its first tick, then every 4 ticks (LinearActuatorBlockEntity rate 3)"
        );
        // The floor it stands at: its contact's height, `floor(0.5 + y) + contactYOffset`.
        let mut e = elevator();
        assert_eq!(e.lazy_tick(20, None), Some(14));
        assert_eq!(e.lazy_tick(20, Some(14)), None, "between lazy ticks");
        // Called elsewhere, it is not at its target offset: nothing lights.
        let mut e = elevator();
        assert_eq!(e.lazy_tick(20, Some(3)), None);
        // Moving (not arrived): nothing lights even on a lazy tick.
        let mut e = elevator();
        e.arrived = false;
        assert_eq!(e.lazy_tick(20, None), None);
    }

    #[test]
    fn contacts_signal_and_columns_keep_floors_sorted() {
        let mut c = Column::default();
        for y in [10, 3, 7, 3] {
            c.add(y);
        }
        assert_eq!(c.contacts, vec![3, 7, 10]);
        c.remove(7);
        assert_eq!(c.contacts, vec![3, 10]);
        assert!(!c.is_empty());
        assert_eq!(contact_signal(true, false), 15);
        assert_eq!(contact_signal(true, true), 0);
        assert_eq!(redstone_contact_signal(true, Dir::East, Dir::West), 0);
        assert_eq!(redstone_contact_signal(true, Dir::East, Dir::Up), 15);
        assert!(faces_back(Dir::East, Some(Dir::West)));
        assert_eq!(
            column_of([1, 5, 0], Dir::West),
            ColumnKey {
                x: 1,
                z: 0,
                side: Dir::West
            }
        );
    }

    #[test]
    fn floor_selection_follows_tick_floor_selection() {
        let floors = vec![
            Floor {
                y: 10,
                short: "0".into(),
                long: "Ground".into(),
            },
            Floor {
                y: 20,
                short: "1".into(),
                long: String::new(),
            },
        ];
        let mut i = 5;
        let s = select_floor(&mut i, &floors, 20, 10, 15);
        assert_eq!(i, 1, "clamped to the last floor");
        assert_eq!(s.short, "1");
        assert!(s.matches_target);
        assert!(s.unreachable, "above the highest contact it can reach");
        let mut i = -1;
        let s = select_floor(&mut i, &floors, 20, 10, 20);
        assert_eq!((i, s.target_y, s.matches_target), (0, 10, false));
        let mut i = 3;
        let s = select_floor(&mut i, &[], 0, 0, 0);
        assert_eq!(
            (i, s.short.as_str(), s.long.as_str()),
            (0, "X", "No Floors")
        );
        assert_eq!(floor_index(&floors, 20), Some(1));
        assert_eq!(floor_index(&floors, 30), None);
    }

    #[test]
    fn indicator_turns_toward_the_called_floor_and_settles() {
        let mut a = ControlsAnim::default();
        // Called up from y 0 to y 10: it starts at -181 and steps back, slowly through the
        // eighth it starts in (stage 3), then an eighth a step.
        a.tick_elevator(10, 0);
        assert_eq!(a.indicator.value, -181.0);
        a.tick_elevator(10, 0);
        assert_eq!(a.indicator.target, -181.0 - 2.25);
        for _ in 0..20 {
            a.tick_elevator(10, 0);
        }
        assert_eq!(a.indicator.target, -181.0 - 2.25 * 20.0 - 33.75);
        // Arrived: it runs on until it is back at a whole turn, then rests at 0.
        for _ in 0..40 {
            a.tick_elevator(10, 10);
        }
        assert_eq!(a.indicator.target, 0.0);
        assert_eq!(a.indicator_part(1.0), 0);
        // The button pressed comes back out (EXP at 1/8 a tick).
        a.press();
        assert_eq!(a.button.at(1.0), 1.0);
        a.tick();
        assert_eq!(a.button.value, 0.875);
    }
}
