//! The trains a client knows (`CarriageContraptionEntity` on the client): each carriage's
//! blocks and where it stands, a step each client tick along the motion the server last sent
//! (`create_engine::trains::Drawn`), for clicks on carriages, the train HUD's arrow and the carriage renderer
//! (`structure_renderer`), which poses what it draws from [`carriage_now`].

use super::super::states;
use super::bogeys::{Look, STOCK_COUPLING};
use super::portal_cubes::Cut;
use super::railway::{Changed, decode_state_names};
use crate::glue::config;
use crate::platform::HostBlockStates as _;
use crate::platform::{BlockState, ClientHost};
use create_engine::train_controls::{Frame, Target, ray_trace};
use create_engine::trains::{
    BogeySize, Clock, Course, Drawn, LocalRange, Motion, On, Pace, Paces, Part, Pose, Rolling,
    Slice, Stance, Way, block_coord, derail_angle, derail_smoke, has_room,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

/// A train a client knows: each carriage's blocks (as assembled, from its leading bogey, in the
/// server's numbering), the way it faced then, where each carriage is in this client's level
/// with what of it shows (none while it is not in that level), each bogey's size and place
/// there, which bogeys each carriage stands on, and the server's tick its motion is as of, with
/// the ticks since.
struct ClientTrain {
    cars: Vec<Vec<([i32; 3], u32)>>,
    heading: [i32; 2],
    cars_at: Vec<Option<(Drawn, LocalRange)>>,
    bogeys: Vec<Option<(BogeySize, Drawn)>>,
    shapes: Vec<(u8, bool)>,
    /// Which bogeys no cutoff hides.
    shown: Vec<bool>,
    /// The gaps between the carriages (`Train.carriageSpacing`).
    spacing: Vec<i32>,
    /// Each bogey's `CarriageBogey.wheelAngle` (degrees) last tick and now.
    wheels: Vec<[f64; 2]>,
    /// Each bogey's wheels and model, as its blocks came (none told: Create's small bogey's).
    kinds: Vec<Kind>,
    clock: Clock,
    /// Its newest motion, taken at the next tick.
    heard: Option<Motion>,
    /// The track ahead, whether it came since the last tick, and where on it the train was as of its
    /// motion.
    way: Option<Arc<Way>>,
    way_new: bool,
    course: Option<Course>,
    /// `hasSchedule`.
    scheduled: bool,
    /// `Train.derailed`.
    off_track: bool,
    /// It has fuel left (`fuelTicks`).
    powered: bool,
    /// Which carriages an actor holds (`isStalled`).
    stalled: Vec<bool>,
}

/// What a client draws a bogey as, taken once as its train's blocks come: its wheels' radius
/// and wheel point spacing, and for another mod's bogey the state its style draws for it, drawn
/// rigid at the bogey's pose, and the cell of its placed block in its carriage's blocks.
#[derive(Clone, Debug)]
struct Kind {
    radius: f64,
    spacing: f64,
    addon: bool,
    model: Option<BlockState>,
    cell: [f32; 3],
    look: Option<Arc<Look>>,
}

impl Kind {
    fn of(k: &create_engine::trains::BogeyKind) -> Kind {
        Kind {
            radius: f64::from(k.radius),
            spacing: f64::from(k.spacing),
            addon: k.block.is_some(),
            model: k.block.and_then(state_of),
            cell: k.cell.map(|v| v as f32),
            look: k.look.as_deref().map(|l| Arc::new(super::bogeys::look(l))),
        }
    }
}

/// The trains are read by the carriage renderer, whose `submit` the game may call
/// off the hook thread.
static TRAINS: Mutex<BTreeMap<u32, ClientTrain>> = Mutex::new(BTreeMap::new());

fn trains() -> MutexGuard<'static, BTreeMap<u32, ClientTrain>> {
    TRAINS.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// The server's numbers of the states its trains carry that are not Create's.
    static STATES: RefCell<HashMap<u32, BlockState>> = RefCell::new(HashMap::new());
}

/// The client left its world.
pub fn reset() {
    trains().clear();
    super::aloud::reset();
    STATES.with_borrow_mut(HashMap::clear);
}

/// A client tick: the trains move on, and their bogeys' wheels turn.
pub fn tick(host: &mut dyn ClientHost) {
    let frozen = |r: crate::platform::ClientTickRate| r.frozen && r.frozen_ticks_to_run <= 0;
    let stands = host.is_paused() || host.tick_rate().is_some_and(frozen);
    for t in trains().values_mut() {
        t.settle();
        if !stands {
            t.clock.tick();
        }
        t.step();
        if !stands {
            t.roll_wheels();
        }
    }
    super::aloud::tick(host, stands);
    if !stands {
        super::portal_cubes::tick(host);
    }
}

/// The carriages a portal cuts off here.
pub fn cuts() -> Vec<Cut> {
    let trains = trains();
    let all = trains.values().flat_map(|t| {
        let cars = t.cars_at.iter().zip(&t.cars);
        cars.filter_map(|(at, blocks)| {
            let (drawn, range) = at.as_ref().filter(|(_, r)| *r != LocalRange::WHOLE)?;
            let coord = |o: &[i32; 3]| block_coord(t.heading, *o);
            let f = frame(&drawn.at(1.0), t.heading);
            let seam: Vec<[i32; 3]> = (blocks.iter().map(|(o, _)| *o))
                .filter(|o| range.slice(coord(o)) == Slice::Seam)
                .collect();
            let along = f64::from(coord(seam.first()?));
            let [x, z] = t.heading.map(|h| f64::from(h) * along + 0.5);
            Some(Cut {
                seam: (seam.iter())
                    .map(|o| f.to_world(o.map(|v| f64::from(v) + 0.5)))
                    .collect(),
                rail: f.to_world([x, -0.5, z]),
                along: forward(&f),
                speed: drawn.per_tick().iter().map(|v| v * v).sum::<f64>().sqrt(),
            })
        })
    });
    all.collect()
}

/// The trains' carriages in this tick, by train, as they sound ([`super::aloud`]).
pub fn rolling() -> Vec<(u32, Vec<Option<Rolling>>)> {
    (trains().iter())
        .map(|(id, t)| (*id, (0..t.cars_at.len()).map(|c| t.rolling(c)).collect()))
        .collect()
}

/// What another mod's bogey of carriage `car` of train `train` looks and sounds as: the trailing
/// one if `trailing` and there is one, else the leading one. None for one of Create's.
pub(super) fn look_of(train: u32, car: usize, trailing: bool) -> Option<Arc<Look>> {
    let trains = trains();
    let t = trains.get(&train)?;
    let (first, two) = *t.shapes.get(car)?;
    t.kinds
        .get(usize::from(first) + usize::from(two && trailing))?
        .look
        .clone()
}

/// Where a puff of smoke comes from in this tick, for each carriage of a train off the track that
/// has one.
pub fn smoke(random: &mut dyn FnMut() -> f32) -> Vec<[f64; 3]> {
    let mut puffs = Vec::new();
    for (id, t) in trains().iter().filter(|(_, t)| t.off_track) {
        for (c, car) in t.cars_at.iter().enumerate() {
            let at = car.as_ref().map(|(drawn, _)| drawn.at(1.0).at);
            puffs.extend(at.and_then(|at| derail_smoke(*id, c, at, random())));
        }
    }
    puffs
}

/// The way a frame's train runs: `heading` turned and tilted as the frame is.
fn forward(f: &Frame) -> [f64; 3] {
    f.axes()[2]
}

fn on(course: Option<&Course>, part: Option<Part>) -> On<'_> {
    Some((course?, part?))
}

/// Carriage `c` on the bogeys `shapes` has it on.
fn carriage(shapes: &[(u8, bool)], c: usize) -> Option<Part> {
    let (first, two) = *shapes.get(c)?;
    Some(Part::Carriage(usize::from(first), two))
}

impl ClientTrain {
    /// The motion and the way that came since the last tick: of the motions that a stalled connection
    /// brings at once only the newest says where the train is.
    fn settle(&mut self) {
        let way_new = std::mem::take(&mut self.way_new);
        if let Some(m) = self.heard.take() {
            self.take(m);
        } else if way_new {
            self.take_way();
        }
    }

    fn step(&mut self) {
        let elapsed = self.clock.elapsed();
        let course = self.course.as_ref();
        for (c, car) in self.cars_at.iter_mut().enumerate() {
            if let Some((car, _)) = car {
                car.tick(elapsed, on(course, carriage(&self.shapes, c)));
            }
        }
        for (b, bogey) in self.bogeys.iter_mut().enumerate() {
            if let Some((_, bogey)) = bogey {
                bogey.tick(elapsed, on(course, Some(Part::Bogey(b))));
            }
        }
    }

    fn take(&mut self, m: Motion) {
        let moving = |d: &Drawn| d.pose().steps[0].by != [0.0; 3];
        let moves = self.cars_at.iter().flatten().any(|(d, _)| moving(d));
        self.clock.hear(m.tick, moves);
        let elapsed = self.clock.elapsed();
        let poses: Vec<Option<Pose>> = m.bogeys.iter().map(|b| b.map(|b| b.pose)).collect();
        let course = self.course(&poses);
        let from = std::mem::replace(&mut self.course, course);
        let (from, to) = (from.as_ref(), self.course.as_ref());
        let next = |was: Option<Drawn>, pose, was_part, part| match was {
            Some(mut d) => {
                d.correct(pose, elapsed, on(from, was_part), on(to, part));
                d
            }
            None => Drawn::new(pose, elapsed, on(to, part)),
        };
        self.cars_at.resize(m.cars.len(), None);
        self.stalled = (m.cars.iter())
            .map(|c| c.as_ref().is_some_and(|c| c.stalled))
            .collect();
        for (i, (slot, car)) in self.cars_at.iter_mut().zip(m.cars).enumerate() {
            let (was, part) = (carriage(&self.shapes, i), carriage(&m.shapes, i));
            *slot = car.map(|c| (next(slot.map(|s| s.0), c.pose, was, part), c.range));
        }
        self.shown = (m.bogeys.iter())
            .map(|b| b.is_some_and(|b| b.shown))
            .collect();
        self.bogeys.resize(m.bogeys.len(), None);
        for (i, (slot, bogey)) in self.bogeys.iter_mut().zip(m.bogeys).enumerate() {
            let part = Some(Part::Bogey(i));
            *slot = bogey.map(|b| (b.size, next(slot.map(|s| s.1), b.pose, part, part)));
        }
        self.wheels.resize(self.bogeys.len(), [0.0; 2]);
        self.shapes = m.shapes;
        self.scheduled = m.scheduled;
        self.off_track = m.off_track;
        self.powered = m.powered;
    }

    /// Its course on the way it has, with its `bogeys` as its last message has them, each with
    /// its own wheel spacing.
    fn course(&self, bogeys: &[Option<Pose>]) -> Option<Course> {
        let spacings: Vec<f64> = self.kinds.iter().map(|k| k.spacing).collect();
        Course::spaced(
            self.way.as_ref()?,
            self.heading,
            bogeys,
            &spacings,
            self.pace(),
        )
    }

    /// How it runs, as the server's settings and its fuel have it (`Train.maxSpeed`).
    fn pace(&self) -> Pace {
        Paces::from(&*config::told()).of(self.powered)
    }

    /// Told of the track ahead, the train goes on along it from where it is.
    fn take_way(&mut self) {
        let poses: Vec<Option<Pose>> = (self.bogeys.iter())
            .map(|b| b.as_ref().map(|(_, d)| *d.pose()))
            .collect();
        let course = self.course(&poses);
        let from = std::mem::replace(&mut self.course, course);
        let (from, to) = (from.as_ref(), self.course.as_ref());
        for (c, car) in self.cars_at.iter_mut().enumerate() {
            if let Some((car, _)) = car {
                let part = carriage(&self.shapes, c);
                car.redirect(on(from, part), on(to, part));
            }
        }
        for (b, bogey) in self.bogeys.iter_mut().enumerate() {
            if let Some((_, bogey)) = bogey {
                let part = Some(Part::Bogey(b));
                bogey.redirect(on(from, part), on(to, part));
            }
        }
    }

    /// Carriage `car` in this tick, none while it is not in this client's level.
    fn rolling(&self, car: usize) -> Option<Rolling> {
        let drawn = &self.cars_at.get(car)?.as_ref()?.0;
        let (first, two) = *self.shapes.get(car)?;
        let first = usize::from(first);
        let last = first + usize::from(two);
        let bogey = |b: usize, partial| {
            let (_, drawn) = self.bogeys.get(b)?.as_ref()?;
            Some(frame(&drawn.at(partial), self.heading))
        };
        let [from, to] = [0.0, 1.0].map(|p| frame(&drawn.at(p), self.heading).anchor());
        let end = |b: usize| bogey(b, 1.0).map_or(to, |f| f.anchor());
        Some(Rolling {
            motion: std::array::from_fn(|i| to[i] - from[i]),
            anchors: [end(first), end(last)],
            bogeys: [bogey(first, 0.0), if two { bogey(last, 0.0) } else { None }],
            stalled: self.stalled.get(car).copied().unwrap_or(false),
        })
    }

    /// `CarriageBogey.updateAngles`, a tick: the wheels turn backward by the distance the bogey
    /// moved forward over the wheels' circumference.
    fn roll_wheels(&mut self) {
        for (b, (bogey, wheel)) in self.bogeys.iter().zip(&mut self.wheels).enumerate() {
            let Some((size, drawn)) = bogey else {
                continue;
            };
            let radius = self.kinds.get(b).map_or(size.wheel_radius(), |k| k.radius);
            let ahead = forward(&frame(&drawn.at(1.0), self.heading));
            let per_tick = drawn.per_tick();
            let along: f64 = (0..3).map(|i| per_tick[i] * ahead[i]).sum();
            wheel[0] = wheel[1];
            wheel[1] -= (along / radius).to_degrees();
            // A whole number of turns, so the angle stays small and its phase does not change.
            if wheel[1].abs() > 7200.0 {
                let turns = (wheel[1] / 360.0).trunc() * 360.0;
                wheel[0] -= turns;
                wheel[1] -= turns;
            }
        }
    }
}

/// The state the server numbers `id`.
fn state_of(id: u32) -> Option<BlockState> {
    if id >= states::FIRST {
        return states::state(id);
    }
    STATES.with_borrow(|s| s.get(&id).copied())
}

/// The states the server's next trains name.
pub fn states_from_server(host: &dyn ClientHost, data: &[u8]) {
    for (id, text) in decode_state_names(data) {
        if let Some(state) = host.block_state_id(&text) {
            STATES.with_borrow_mut(|s| s.insert(id, state));
        }
    }
}

/// A train's motion from the server (`create_engine::trains::Motion`), or its id alone: it is
/// gone.
pub fn trains_from_server(d: &[u8]) {
    let mut m = match Motion::decode(d) {
        Ok(m) => m,
        Err(id) => {
            if let Some(id) = id {
                trains().remove(&id);
            }
            return;
        }
    };
    let mut trains = trains();
    let cars = m.blocks.take().filter(|cars| {
        let blocks = |cars: &[Vec<_>]| cars.iter().map(Vec::len).sum::<usize>();
        let others = trains.iter().filter(|(id, _)| **id != m.id);
        let known = others.clone().map(|(_, t)| blocks(&t.cars)).sum();
        // Over it the train stays as it is known, or unknown.
        has_room(others.count(), known, blocks(cars))
    });
    if let Some(cars) = cars {
        let t = trains.entry(m.id).or_insert_with(|| ClientTrain {
            cars: Vec::new(),
            heading: m.heading,
            cars_at: Vec::new(),
            bogeys: Vec::new(),
            shapes: Vec::new(),
            shown: Vec::new(),
            spacing: Vec::new(),
            wheels: Vec::new(),
            kinds: Vec::new(),
            clock: Clock::new(m.tick),
            heard: None,
            way: None,
            way_new: false,
            course: None,
            scheduled: m.scheduled,
            off_track: m.off_track,
            powered: m.powered,
            stalled: Vec::new(),
        });
        t.cars = cars;
        t.heading = m.heading;
        t.spacing = std::mem::take(&mut m.spacing);
        // Each bogey's state resolved once here, not as it is drawn.
        t.kinds = m.kinds.iter().map(Kind::of).collect();
    }
    if let Some(t) = trains.get_mut(&m.id) {
        if t.cars_at.is_empty() {
            t.take(m);
        } else {
            t.heard = Some(m);
        }
    }
}

/// The track ahead of a train.
pub fn way_from_server(d: &[u8]) {
    let Some(way) = Way::decode(d) else {
        return;
    };
    if let Some(t) = trains().get_mut(&way.id) {
        t.way = (!way.is_none()).then(|| Arc::new(way));
        t.way_new = true;
    }
}

/// Whether this client knows any train (a click has carriages to look at).
pub fn knows_trains() -> bool {
    !trains().is_empty()
}

/// The frame of a carriage or a bogey that stands at `at`.
fn frame(at: &Stance, heading: [i32; 2]) -> Frame {
    Frame {
        pivot: at.at,
        yaw: at.yaw,
        pitch: at.pitch,
        heading,
    }
}

/// A bogey of a carriage as it stands now.
#[derive(Clone)]
pub struct Bogey {
    pub size: BogeySize,
    /// The state another mod's bogey's style draws for it: drawn as that state's model, not
    /// Create's parts.
    pub model: Option<BlockState>,
    /// What another mod's bogey is drawn by.
    pub(super) look: Option<Arc<Look>>,
    pub frame: Frame,
    /// Its wheels' turn (`CarriageBogey.wheelAngle`), degrees, between the last tick's and
    /// now's by the partial tick.
    pub wheel: f64,
}

/// A carriage as it stands now, for drawing it.
#[derive(Clone)]
pub struct Standing {
    pub frame: Frame,
    /// What of it shows (`portalCutoffMin`, `portalCutoffMax`).
    pub range: LocalRange,
    /// Blocks a tick it moves, in the world.
    pub per_tick: [f64; 3],
    /// As it stood a tick ago and stands after this one.
    pub step: [Frame; 2],
    /// `CarriageContraptionEntity.movingBackwards`: it moves against the way it faces.
    pub backwards: bool,
    /// `CarriageContraptionEntity.hasSchedule`.
    pub scheduled: bool,
    /// Its bogeys, the leading one first; none where its cutoff hides one.
    pub bogeys: [Option<Bogey>; 2],
}

/// Carriage `car` of train `train` at `partial` into the frames after the client's last tick, none
/// while this client does not know it in its level.
pub fn carriage_now(train: u32, car: usize, partial: f32) -> Option<Standing> {
    let trains = trains();
    let t = trains.get(&train)?;
    let partial = f64::from(partial);
    let (drawn, range) = t.cars_at.get(car)?.as_ref()?;
    let frame = frame(&drawn.at(partial), t.heading);
    let per_tick = drawn.per_tick();
    let ahead = forward(&frame);
    let backwards = (0..3).map(|i| per_tick[i] * ahead[i]).sum::<f64>() < 0.0;
    let (first, two) = *t.shapes.get(car)?;
    let carriage_yaw = drawn.at(partial).yaw;
    let stands = |i: usize, at: Stance| match t.off_track {
        true => Stance {
            yaw: carriage_yaw + derail_angle(train, i),
            pitch: 0.0,
            ..at
        },
        false => at,
    };
    let bogey = |i: usize| {
        let (size, drawn) = t.bogeys.get(i)?.as_ref().filter(|_| t.shown[i])?;
        let [was, is] = *t.wheels.get(i)?;
        Some(Bogey {
            size: *size,
            model: t.kinds.get(i).and_then(|k| k.model),
            look: t.kinds.get(i).and_then(|k| k.look.clone()),
            frame: self::frame(&stands(i, drawn.at(partial)), t.heading),
            wheel: was + (is - was) * partial,
        })
    };
    let first = usize::from(first);
    Some(Standing {
        frame,
        range: *range,
        per_tick,
        step: [0.0, 1.0].map(|at| self::frame(&drawn.at(at), t.heading)),
        backwards,
        scheduled: t.scheduled,
        bogeys: [bogey(first), if two { bogey(first + 1) } else { None }],
    })
}

/// The cells of the bogeys of carriage `car` of train `train` that are other mods' (their placed
/// blocks), in the carriage's block space from its leading bogey's cell, which the carriage's
/// blocks don't draw where they ride: the bogeys draw their styles' models instead.
pub fn addon_bogey_cells(train: u32, car: usize) -> Vec<[f32; 3]> {
    let trains = trains();
    let Some(t) = trains.get(&train) else {
        return Vec::new();
    };
    let Some(&(first, two)) = t.shapes.get(car) else {
        return Vec::new();
    };
    let first = usize::from(first);
    (first..=first + usize::from(two))
        .filter_map(|b| {
            let kind = t.kinds.get(b)?;
            kind.addon.then_some(kind.cell)
        })
        .collect()
}

/// The coupling between two carriages: its ends and the gap they were assembled with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coupling {
    pub ends: [[f64; 3]; 2],
    pub spacing: f64,
    /// How far out of their bogeys its two ends are, together.
    pub out: f64,
}

impl ClientTrain {
    /// The couplings behind its carriages at `partial`, where both are in this client's level
    /// (`CarriageBogey.updateCouplingAnchor`): from the trailing bogey of one to the leading bogey
    /// of the next, each end as far out and up as its bogey has it.
    fn couplings(&self, partial: f64) -> impl Iterator<Item = Coupling> + '_ {
        let hangs = move |bogey: usize| {
            let look = self.kinds.get(bogey).and_then(|k| k.look.as_ref());
            look.map_or(STOCK_COUPLING, |l| l.coupling)
        };
        let end = move |bogey: usize, side: f64| {
            let [up, out] = hangs(bogey);
            let (_, drawn) = self.bogeys.get(bogey)?.as_ref()?;
            let f = frame(&drawn.at(partial), self.heading);
            let [_, over, way] = f.axes();
            let at = |i: usize| f.pivot[i] + way[i] * out * side + over[i] * up;
            Some(std::array::from_fn::<f64, 3, _>(at))
        };
        self.spacing.iter().enumerate().filter_map(move |(i, gap)| {
            let (first, two) = *self.shapes.get(i)?;
            let (next, _) = *self.shapes.get(i + 1)?;
            let (from, to) = (usize::from(first) + usize::from(two), usize::from(next));
            Some(Coupling {
                ends: [end(from, -1.0)?, end(to, 1.0)?],
                spacing: f64::from(*gap),
                out: hangs(from)[1] + hangs(to)[1],
            })
        })
    }
}

/// The couplings of the trains this client sees, at `partial` into the frames after its last tick.
pub fn couplings(partial: f32) -> Vec<Coupling> {
    trains()
        .values()
        .flat_map(|t| t.couplings(f64::from(partial)))
        .collect()
}

/// Where carriage `car` of train `train` is drawn at `partial` into the frames after the client's
/// last tick, none while this client does not know it in its level.
pub fn standing(train: u32, car: usize, partial: f32) -> Option<create_engine::collider::Pose> {
    let now = carriage_now(train, car, partial)?;
    let (centre, turns) = now.frame.actor_pose();
    Some(create_engine::collider::Pose { centre, turns })
}

/// `ContraptionHandlerClient.rightClickingOnContraptionsGetsHandledLocally`'s search: the
/// carriage block of the trains this client knows that the segment from `origin` to `target`
/// hits first (`rayTraceContraption`, each carriage where it is drawn at `partial` into the frames
/// after the client's last tick, each block by its outline), with how far along.
pub fn carriage_hit(
    host: &dyn ClientHost,
    origin: [f64; 3],
    target: [f64; 3],
    partial: f32,
) -> Option<(Target, f64)> {
    if !knows_trains() {
        return None;
    }
    let shape = |s: u32| -> Vec<[f64; 6]> {
        state_of(s)
            .and_then(|st| st.outline(&host.block_states()).map(<[_]>::to_vec))
            .unwrap_or_default()
    };
    let trains = trains();
    let mut best: Option<(Target, f64)> = None;
    for (&train, t) in trains.iter() {
        for (c, (car, blocks)) in t.cars_at.iter().zip(&t.cars).enumerate() {
            let Some((drawn, range)) = car else {
                continue;
            };
            let f = frame(&drawn.at(f64::from(partial)), t.heading);
            // `ContraptionHandlerClient`: a block hidden by the portal is not hit.
            let shown: Vec<([i32; 3], u32)>;
            let blocks = if *range == LocalRange::WHOLE {
                blocks
            } else {
                shown = blocks
                    .iter()
                    .filter(|(o, _)| !range.hides(block_coord(t.heading, *o)))
                    .copied()
                    .collect();
                &shown
            };
            if let Some((local, along)) = ray_trace(&f, blocks, origin, target, shape)
                && best.is_none_or(|(_, b)| along < b)
            {
                let car = c as u16;
                best = Some((Target { train, car, local }, along));
            }
        }
    }
    best
}

/// The blocks of carriage `car` of train `train` with their states, as this client has them.
pub fn carriage_states(train: u32, car: usize) -> Vec<([i32; 3], BlockState)> {
    let trains = trains();
    let blocks = trains.get(&train).and_then(|t| t.cars.get(car));
    (blocks.into_iter().flatten())
        .filter_map(|(o, s)| Some((*o, state_of(*s)?)))
        .collect()
}

/// Blocks of a carriage changed (`ContraptionBlockChangedPacket`).
pub fn blocks_from_server(d: &[u8]) {
    let Some(Changed { train, car, blocks }) = Changed::decode(d) else {
        return;
    };
    let mut trains = trains();
    let car = trains
        .get_mut(&train)
        .and_then(|t| t.cars.get_mut(usize::from(car)));
    if let Some(car) = car {
        for (at, state) in blocks {
            if let Some(b) = car.iter_mut().find(|(o, _)| *o == at) {
                b.1 = state;
            }
        }
    }
}

/// The train the player's look meets (`TrainRelocator.hoveredEntity`).
pub(crate) fn looked_at(host: &dyn ClientHost) -> Option<u32> {
    if !knows_trains() {
        return None;
    }
    let (_, eye, target) = crate::glue::contraptions::draw::ray_inputs(host)?;
    let partial = host.camera().map_or(1.0, |c| c.partial_tick);
    carriage_hit(host, eye, target, partial).map(|(t, _)| t.train)
}

/// Whether train `train`, as this client knows it, carries a steam whistle
/// (`Train.determineHonk` finding one).
pub fn has_whistle(train: u32) -> bool {
    trains().get(&train).is_some_and(|t| {
        t.cars.iter().flatten().any(|(_, s)| {
            state_of(*s).is_some_and(|st| states::acts_as(st, create_engine::Block::SteamWhistle))
        })
    })
}

/// The point of train `train` nearest `to` (`CarriageSounds`' sound location: the nearest of
/// its carriages' pivots, as each glides now).
pub fn nearest_point(train: u32, to: [f64; 3]) -> Option<[f64; 3]> {
    let trains = trains();
    let t = trains.get(&train)?;
    t.cars_at
        .iter()
        .flatten()
        .map(|(drawn, _)| drawn.at(1.0).at)
        .min_by(|a, b| {
            let d = |p: &[f64; 3]| (0..3).map(|i| (p[i] - to[i]).powi(2)).sum::<f64>();
            d(a).total_cmp(&d(b))
        })
}

/// For the train HUD's arrow, the carriage `at` points into as this client has it: its
/// entity's `yaw` now (`Carriage.alignEntity`: the leading bogey's way, `atan2(dz, dx) + 180`),
/// the way it faced when assembled, and the block state at the controls.
pub fn carriage_view(at: Target) -> Option<(f32, [i32; 2], BlockState)> {
    let trains = trains();
    let t = trains.get(&at.train)?;
    let car = usize::from(at.car);
    let drawn = &t.cars_at.get(car)?.as_ref()?.0;
    let id = t.cars.get(car)?.iter().find(|(o, _)| *o == at.local)?.1;
    // The pose's yaw turns counterclockwise from the heading; `angle` is the same measure
    // of the heading, and `atan2(dz, dx)` its negative.
    let heading = (-t.heading[1] as f32)
        .atan2(t.heading[0] as f32)
        .to_degrees();
    let turned = drawn.at(1.0).yaw as f32;
    Some((180.0 - (turned + heading), t.heading, state_of(id)?))
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::*;
    use create_engine::trains::{BogeyPose, CarPose, MOTION_UPDATE_TICKS, Pose, Step};

    fn train(tick: u32) -> ClientTrain {
        ClientTrain {
            scheduled: false,
            off_track: false,
            powered: false,
            stalled: Vec::new(),
            cars: Vec::new(),
            heading: [1, 0],
            cars_at: Vec::new(),
            bogeys: Vec::new(),
            shapes: Vec::new(),
            shown: Vec::new(),
            spacing: Vec::new(),
            wheels: Vec::new(),
            kinds: Vec::new(),
            clock: Clock::new(tick),
            heard: None,
            way: None,
            way_new: false,
            course: None,
        }
    }

    /// A train the client knows, a carriage at each of `at`, going `by` a tick.
    pub(in crate::glue) fn knows(id: u32, at: &[[f64; 3]], by: [f32; 3]) {
        let pose = |at| Pose {
            at,
            steps: along(by),
            yaw: 90.0,
            ..Pose::default()
        };
        let mut t = train(100);
        t.take(Motion {
            id,
            tick: 100,
            heading: [1, 0],
            cars: at
                .iter()
                .map(|&at| {
                    Some(CarPose {
                        pose: pose(at),
                        range: LocalRange::WHOLE,
                        stalled: false,
                    })
                })
                .collect(),
            bogeys: Vec::new(),
            shapes: vec![(0, false); at.len()],
            blocks: None,
            spacing: Vec::new(),
            kinds: Vec::new(),
            scheduled: false,
            off_track: false,
            powered: false,
        });
        trains().insert(id, t);
    }

    /// The bogeys of train `id`, which the client knows: its carriages' (`shapes`), each another
    /// mod's with its block in the cell given, or one of Create's.
    pub(in crate::glue) fn rides_on(id: u32, shapes: &[(u8, bool)], cells: &[Option<[i32; 3]>]) {
        let mut trains = trains();
        let t = trains.get_mut(&id).unwrap();
        t.shapes = shapes.to_vec();
        t.kinds = cells
            .iter()
            .map(|cell| {
                Kind::of(&create_engine::trains::BogeyKind {
                    radius: 0.5,
                    spacing: 2.0,
                    block: cell.map(|_| 0),
                    cell: cell.unwrap_or_default(),
                    look: None,
                })
            })
            .collect();
    }

    pub(in crate::glue) fn goes_on(id: u32) {
        let mut trains = trains();
        let t = trains.get_mut(&id).unwrap();
        t.clock.tick();
        t.step();
    }

    fn along(by: [f32; 3]) -> [Step; MOTION_UPDATE_TICKS as usize] {
        [Step {
            by,
            ..Step::default()
        }; MOTION_UPDATE_TICKS as usize]
    }

    fn train_with_bogey(per_tick: [f32; 3]) -> ClientTrain {
        let pose = Pose {
            steps: along(per_tick),
            ..Pose::default()
        };
        ClientTrain {
            bogeys: vec![Some((BogeySize::Small, Drawn::new(pose, 0.0, None)))],
            wheels: vec![[0.0; 2]],
            ..train(0)
        }
    }

    /// A client's clicks go by the blocks as they are now.
    #[test]
    fn a_changed_block_reaches_the_clicks_of_a_client() {
        let (at, other) = ([0, 1, 0], [0, 1, 1]);
        let mut t = train(0);
        t.cars = vec![vec![(at, 1)], vec![(at, 1), (other, 1)]];
        trains().insert(9, t);
        let m = Changed {
            train: 9,
            car: 1,
            blocks: vec![(at, 5)],
        };
        assert_eq!(Changed::decode(&m.encode()), Some(m));
        assert_eq!(Changed::decode(&[0; 7]), None);
        let m = |car| Changed {
            train: 9,
            car,
            blocks: vec![(at, 5), ([7; 3], 5)],
        };
        blocks_from_server(&m(1).encode());
        blocks_from_server(&m(8).encode());
        let cars = trains().remove(&9).unwrap().cars;
        assert_eq!(cars, [vec![(at, 1)], vec![(at, 5), (other, 1)]]);
    }

    #[test]
    fn wheels_turn_backward_by_the_distance_rolled_over_their_circumference() {
        let mut t = train_with_bogey([1.0, 0.0, 0.0]);
        t.roll_wheels();
        let expected = -(1.0 / BogeySize::Small.wheel_radius()).to_degrees();
        assert!((t.wheels[0][1] - expected).abs() < 1e-9);
        assert_eq!(t.wheels[0][0], 0.0);
        t.roll_wheels();
        assert!((t.wheels[0][0] - expected).abs() < 1e-9);
        assert!((t.wheels[0][1] - 2.0 * expected).abs() < 1e-9);
    }

    #[test]
    fn each_bogey_rolls_its_wheels_by_its_own_radius_as_its_kind_came() {
        let mut t = train_with_bogey([1.0, 0.0, 0.0]);
        t.bogeys.push(t.bogeys[0]);
        t.wheels.push([0.0; 2]);
        // Another mod's bogey of wheels 0.5 in radius, and Create's small one, as the server
        // told them with the carriage's blocks.
        let told = [
            create_engine::trains::BogeyKind {
                radius: 0.5,
                spacing: 3.0,
                block: None,
                cell: [0; 3],
                look: None,
            },
            create_engine::trains::BogeyKind {
                radius: BogeySize::Small.wheel_radius() as f32,
                spacing: 2.0,
                block: None,
                cell: [0; 3],
                look: None,
            },
        ];
        t.kinds = told.iter().map(Kind::of).collect();
        assert_eq!(t.kinds[0].spacing, 3.0);
        assert!(t.kinds.iter().all(|k| k.model.is_none()));
        t.roll_wheels();
        assert!((t.wheels[0][1] + 1f64.to_degrees() / 0.5).abs() < 1e-9);
        let small = -(1.0 / f64::from(BogeySize::Small.wheel_radius() as f32)).to_degrees();
        assert!((t.wheels[1][1] - small).abs() < 1e-9);
        // None told (a motion without blocks before any with them): Create's.
        t.kinds.clear();
        t.roll_wheels();
        let stock = -(1.0 / BogeySize::Small.wheel_radius()).to_degrees();
        assert!((t.wheels[0][1] - t.wheels[0][0] - stock).abs() < 1e-9);
    }

    /// Told of the track ahead, a train stops by its bogeys' own wheel spacing, as the server's
    /// (`Train.tick`, `CarriageBogey.type.getWheelPointSpacing`).
    #[test]
    fn a_train_told_of_its_way_stops_by_its_own_bogey_s_wheel_spacing() {
        let mut way = 7u32.to_le_bytes().to_vec();
        way.push(0);
        way.extend_from_slice(&[0; 24]);
        way.extend([50.0f32, 0.0, 0.0].iter().flat_map(|v| v.to_le_bytes()));
        let way = Arc::new(Way::decode(&way).unwrap());
        let stops = |spacing: f32| {
            let mut t = train_with_bogey([1.0, 0.0, 0.0]);
            t.kinds = vec![Kind::of(&create_engine::trains::BogeyKind {
                radius: 0.5,
                spacing,
                block: Some(0),
                cell: [0; 3],
                look: None,
            })];
            t.way = Some(way.clone());
            t.take_way();
            assert!(t.course.is_some(), "it runs on its way");
            let part = Some(Part::Bogey(0));
            let pose = *t.bogeys[0].unwrap().1.pose();
            Drawn::new(pose, 1000.0, on(t.course.as_ref(), part))
                .at(0.0)
                .at[0]
        };
        // Its anchor stands half the spacing short of the end.
        assert!((stops(2.0) - stops(5.0) - 1.5).abs() < 1.0e-6);
    }

    /// A carriage on one bogey is heard and thrown from as that one, whichever is asked for.
    #[test]
    fn a_bogeys_look_is_found_by_its_carriage() {
        let kind = |style: &str| {
            Kind::of(&create_engine::trains::BogeyKind {
                radius: 0.5,
                spacing: 2.0,
                block: None,
                cell: [0; 3],
                look: Some(Arc::new(create_engine::trains::BogeyLook {
                    data: style.as_bytes().to_vec(),
                    ..Default::default()
                })),
            })
        };
        let mut t = train_with_bogey([1.0, 0.0, 0.0]);
        t.shapes = vec![(0, false), (1, true)];
        t.kinds = ["a", "b", "c"].map(kind).to_vec();
        let looks: Vec<_> = t.kinds.iter().map(|k| k.look.clone().unwrap()).collect();
        trains().insert(1551, t);
        for (car, trailing, is) in [(0, false, 0), (0, true, 0), (1, false, 1), (1, true, 2)] {
            let look = look_of(1551, car, trailing).unwrap();
            assert!(Arc::ptr_eq(&look, &looks[is]), "{car} {trailing}");
        }
        assert!(look_of(1551, 2, false).is_none());
        trains().remove(&1551);
    }

    #[test]
    fn wheels_turn_the_other_way_when_the_bogey_runs_backward() {
        let mut t = train_with_bogey([-1.0, 0.0, 0.0]);
        t.roll_wheels();
        assert!(t.wheels[0][1] > 0.0);
    }

    #[test]
    fn a_carriage_rolls_by_its_own_motion_between_its_bogeys() {
        let pose = |x: f64| Pose {
            at: [x, 64.0, 0.0],
            steps: along([0.5, 0.0, 0.0]),
            yaw: 90.0,
            ..Pose::default()
        };
        let bogey = |x| Some((BogeySize::Small, Drawn::new(pose(x), 0.0, None)));
        let mut t = ClientTrain {
            stalled: vec![false, true],
            cars_at: vec![
                None,
                Some((Drawn::new(pose(12.0), 0.0, None), LocalRange::WHOLE)),
            ],
            bogeys: vec![bogey(0.0), bogey(14.0), bogey(10.0)],
            shapes: vec![(0, false), (1, true)],
            ..train(0)
        };
        t.clock.tick();
        t.step();
        assert!(t.rolling(0).is_none());
        let car = t.rolling(1).unwrap();
        assert!((car.motion[0] - 0.5).abs() < 1e-6, "{:?}", car.motion);
        assert!((car.anchors[0][0] - car.anchors[1][0] - 4.0).abs() < 1e-6);
        let before = car.bogeys.map(|b| b.unwrap().anchor()[0]);
        assert!((car.anchors[0][0] - before[0] - 0.5).abs() < 1e-6);
        assert!(car.stalled);
    }

    #[test]
    fn a_carriage_over_a_portal_stands_with_its_cutoff_and_only_the_bogeys_it_shows() {
        let pose = |x: f64| Pose {
            at: [x, 64.0, 0.0],
            steps: along([1.0, 0.0, 0.0]),
            yaw: 90.0,
            ..Pose::default()
        };
        let range = LocalRange {
            min: i32::MIN,
            max: -1,
        };
        let bogey = |x: f64, shown| {
            Some(BogeyPose {
                size: BogeySize::Large,
                pose: pose(x),
                shown,
            })
        };
        let id = 0x00C0_FFEE;
        let mut t = train(100);
        t.take(Motion {
            id,
            tick: 100,
            heading: [1, 0],
            cars: vec![Some(CarPose {
                pose: pose(10.0),
                range,
                stalled: false,
            })],
            // The leading bogey is over the seam and hidden (`CarriageContraptionVisual`), the
            // trailing one shows.
            bogeys: vec![bogey(10.0, false), bogey(7.0, true)],
            shapes: vec![(0, true)],
            blocks: None,
            spacing: Vec::new(),
            kinds: Vec::new(),
            scheduled: false,
            off_track: false,
            powered: false,
        });
        t.wheels[1] = [-10.0, -30.0];
        // Ten ticks on, at a block a tick, and halfway to the last.
        for _ in 0..10 {
            t.clock.tick();
            t.step();
        }
        trains().insert(id, t);
        let standing = carriage_now(id, 0, 0.5);
        trains().remove(&id);
        let standing = standing.expect("the carriage is known");
        assert_eq!(standing.range, range);
        assert_eq!(standing.frame.pivot, [19.5, 64.0, 0.0]);
        assert_eq!(standing.per_tick, [1.0, 0.0, 0.0]);
        assert!(!standing.backwards);
        assert!(standing.bogeys[0].is_none());
        let trailing = standing.bogeys[1]
            .clone()
            .expect("the trailing bogey shows");
        assert_eq!(trailing.size, BogeySize::Large);
        assert_eq!(trailing.frame.pivot, [16.5, 64.0, 0.0]);
        assert_eq!(trailing.wheel, -20.0);
    }

    #[test]
    fn a_train_off_the_track_stands_on_askew_bogeys_and_smokes() {
        let id = 0x00C0_FFED;
        let pose = |x: f64, pitch: f32| Pose {
            at: [x, 64.0, 0.0],
            steps: along([1.0, 0.0, 0.0]),
            yaw: 90.0,
            pitch,
        };
        let stand = |off_track: bool| {
            let mut t = train(100);
            let bogey = |x| {
                Some(BogeyPose {
                    size: BogeySize::Large,
                    pose: pose(x, 20.0),
                    shown: true,
                })
            };
            t.take(Motion {
                id,
                tick: 100,
                heading: [1, 0],
                cars: vec![Some(CarPose {
                    pose: pose(10.0, 0.0),
                    range: LocalRange::WHOLE,
                    stalled: false,
                })],
                bogeys: vec![bogey(10.0), bogey(7.0)],
                shapes: vec![(0, true)],
                blocks: None,
                spacing: Vec::new(),
                kinds: Vec::new(),
                scheduled: false,
                off_track,
                powered: false,
            });
            t.step();
            trains().insert(id, t);
            let standing = carriage_now(id, 0, 1.0).expect("the carriage is known");
            let puffs = smoke(&mut || 0.0);
            trains().remove(&id);
            let yaws = [0, 1].map(|i| {
                let ahead = forward(&standing.bogeys[i].as_ref().unwrap().frame);
                (ahead[2].atan2(ahead[0]).to_degrees(), ahead[1])
            });
            (yaws, puffs)
        };
        let (on, none) = stand(false);
        let (off, puffs) = stand(true);
        assert!(none.is_empty());
        assert_eq!(puffs.len(), 1);
        for i in 0..2 {
            let turned = (off[i].0 - on[i].0).abs();
            let askew = derail_angle(id, i).abs();
            assert!((turned - askew).abs() < 1e-3, "{turned} {askew}");
            assert!(askew > 1.0);
            assert!(on[i].1.abs() > 0.1 && off[i].1.abs() < 1e-6);
        }
    }

    #[test]
    fn of_the_motions_a_stall_held_up_only_the_newest_moves_a_train() {
        let id = 0x00C0_FFEF;
        let message = |tick: u32, blocks| {
            let pose = Pose {
                at: [f64::from(tick), 64.0, 0.0],
                steps: along([1.0, 0.0, 0.0]),
                ..Pose::default()
            };
            Motion {
                id,
                tick,
                heading: [1, 0],
                cars: vec![Some(CarPose {
                    pose,
                    range: LocalRange::WHOLE,
                    stalled: false,
                })],
                bogeys: vec![None],
                shapes: vec![(0, false)],
                blocks,
                spacing: Vec::new(),
                kinds: Vec::new(),
                scheduled: false,
                off_track: false,
                powered: false,
            }
            .encode()
        };
        let tick = || {
            let mut trains = trains();
            let t = trains.get_mut(&id).unwrap();
            t.settle();
            t.clock.tick();
            t.step();
            t.cars_at[0].unwrap().0.at(1.0).at[0]
        };
        trains_from_server(&message(0, Some(vec![Vec::new()])));
        for n in 1..=50 {
            assert_eq!(tick(), f64::from(n));
        }
        (3..=48).for_each(|n| trains_from_server(&message(n, None)));
        let after: Vec<f64> = (0..4).map(|_| tick()).collect();
        trains().remove(&id);
        assert!(
            after.is_sorted() && after[0] > 50.0 && after[3] < 54.1,
            "{after:?}"
        );
    }

    /// A server may name any number of trains; those known keep going, and so does the one ridden.
    #[test]
    fn trains_over_the_room_are_not_kept_and_known_ones_still_move() {
        use crate::glue::trains::test_server::isolated_assembly;

        isolated_assembly(
            "glue::trains::client::tests::trains_over_the_room_are_not_kept_and_known_ones_still_move",
            || {
                let message = |id: u32, x: f64, blocks: Option<usize>| {
                    let pose = Pose {
                        at: [x, 64.0, 0.0],
                        ..Pose::default()
                    };
                    Motion {
                        id,
                        tick: 1,
                        heading: [1, 0],
                        cars: vec![Some(CarPose {
                            pose,
                            range: LocalRange::WHOLE,
                            stalled: false,
                        })],
                        bogeys: vec![None],
                        shapes: vec![(0, false)],
                        blocks: blocks.map(|n| vec![vec![([0, 1, 0], 7); n]]),
                        spacing: Vec::new(),
                        kinds: Vec::new(),
                        scheduled: false,
                        off_track: false,
                        powered: false,
                    }
                    .encode()
                };
                let kept = || {
                    let t = trains();
                    let blocks = t
                        .values()
                        .flat_map(|t| &t.cars)
                        .map(Vec::len)
                        .sum::<usize>();
                    (t.len(), blocks)
                };
                let of = |id: u32| {
                    let mut t = trains();
                    let t = t.get_mut(&id)?;
                    t.settle();
                    let at = t.cars_at[0].map(|c| c.0.at(1.0).at[0]);
                    Some((t.cars[0].len(), at))
                };
                for id in 0..5000 {
                    trains_from_server(&message(id, 5.0, Some(1)));
                }
                assert_eq!(kept(), (2048, 2048));
                trains_from_server(&message(7, 500.0, Some(2)));
                assert_eq!(of(7), Some((2, Some(500.0))));
                trains_from_server(&4u32.to_le_bytes());
                trains_from_server(&message(4999, 5.0, Some(1)));
                assert_eq!((of(4), of(4999)), (None, Some((1, Some(5.0)))));

                reset();
                for id in 0..60 {
                    trains_from_server(&message(id, 5.0, Some(40_000)));
                }
                let (n, blocks) = kept();
                assert_eq!((n, blocks), (26, 26 * 40_000));
                // Over it with more blocks, the train keeps those it has and runs on.
                trains_from_server(&message(3, 5.0, Some(1)));
                trains_from_server(&message(40, 5.0, Some(30_000)));
                trains_from_server(&message(3, 600.0, Some(40_000)));
                assert_eq!(of(3), Some((1, Some(600.0))));

                // What is refused takes no train away.
                let whole = message(3, 700.0, Some(1));
                trains_from_server(&whole[..whole.len() - 1]);
                trains_from_server(&message(3, f64::NAN, Some(1)));
                assert_eq!(of(3), Some((1, Some(600.0))));
            },
        );
    }

    #[test]
    fn has_whistle_finds_create_and_addon_whistles() {
        use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};

        isolated_assembly(
            "glue::trains::client::tests::has_whistle_finds_create_and_addon_whistles",
            || {
                const EXTRA: [(&str, u16); 2] = [
                    (
                        "create:steam_whistle[facing=north,powered=false,size=medium,wall=false,waterlogged=false]",
                        0,
                    ),
                    (
                        "addon:whistle[facing=north,powered=false,size=medium,wall=false,waterlogged=false]",
                        0,
                    ),
                ];
                let (s, _world) = TestServer::with_extra_states(&[], &EXTRA, |r| {
                    states::add_alias(r, "addon:whistle", create_engine::Block::SteamWhistle)
                        .unwrap();
                });
                let stone_id = 1;
                STATES.with_borrow_mut(|st| st.insert(stone_id, s.state(STONE)));
                let create_id = states::id(s.state(EXTRA[0].0)).unwrap();
                let addon_id = states::id(s.state(EXTRA[1].0)).unwrap();
                let with_block = |id: u32| ClientTrain {
                    cars: vec![vec![([0, 0, 0], id)]],
                    ..train(0)
                };
                let (t_stone, t_create, t_addon) = (0x1100, 0x1101, 0x1102);
                {
                    let mut map = trains();
                    map.insert(t_stone, with_block(stone_id));
                    map.insert(t_create, with_block(create_id));
                    map.insert(t_addon, with_block(addon_id));
                }
                let got = (
                    has_whistle(t_stone),
                    has_whistle(t_create),
                    has_whistle(t_addon),
                );
                {
                    let mut map = trains();
                    map.remove(&t_stone);
                    map.remove(&t_create);
                    map.remove(&t_addon);
                }
                STATES.with_borrow_mut(|st| st.remove(&stone_id));
                assert_eq!(got, (false, true, true));
            },
        );
    }

    #[test]
    fn couplings_hang_between_the_carriages_this_client_sees_and_follow_their_bogeys() {
        let pose = |x: f64| Pose {
            at: [x, 64.0, 0.0],
            steps: along([1.0, 0.0, 0.0]),
            ..Pose::default()
        };
        let car = |x: f64| {
            Some(CarPose {
                pose: pose(x),
                range: LocalRange::WHOLE,
                stalled: false,
            })
        };
        // The bogey the cutoff hides still holds its end.
        let bogey = |x: f64, shown| {
            Some(BogeyPose {
                size: BogeySize::Small,
                pose: pose(x),
                shown,
            })
        };
        let motion = Motion {
            id: 1,
            tick: 100,
            heading: [1, 0],
            cars: vec![car(20.0), car(12.0)],
            bogeys: vec![bogey(20.0, true), bogey(16.0, false), bogey(12.0, true)],
            shapes: vec![(0, true), (2, false)],
            blocks: None,
            spacing: Vec::new(),
            kinds: Vec::new(),
            scheduled: false,
            off_track: false,
            powered: false,
        };
        let mut t = ClientTrain {
            spacing: vec![4],
            ..train(100)
        };
        t.take(motion.clone());
        t.clock.tick();
        t.step();
        let up = 64.0 + 7.0 / 32.0;
        let all: Vec<Coupling> = t.couplings(0.5).collect();
        assert_eq!(
            all,
            [Coupling {
                ends: [[15.5, up, 0.0], [13.5, up, 0.0]],
                spacing: 4.0,
                out: 2.0,
            }]
        );
        // Another mod's bogey hangs it where it says (`getConnectorAnchorOffset`).
        let stock = Kind {
            radius: 0.5,
            spacing: 2.0,
            addon: false,
            model: None,
            cell: [0.0; 3],
            look: None,
        };
        let mut look = super::super::bogeys::look(&create_engine::trains::BogeyLook::default());
        look.coupling = [0.5, 1.5];
        let other = Kind {
            look: Some(Arc::new(look)),
            ..stock.clone()
        };
        t.kinds = vec![stock.clone(), other, stock];
        let all: Vec<Coupling> = t.couplings(0.5).collect();
        assert_eq!(all[0].ends, [[15.0, 64.5, 0.0], [13.5, up, 0.0]]);
        assert_eq!(all[0].out, 2.5);
        // On a slope an end hangs along the bogey's own up and way (`updateCouplingAnchor`).
        let mut climbs = motion.clone();
        for bogey in climbs.bogeys.iter_mut().flatten() {
            bogey.pose.pitch = 30.0;
        }
        let kinds = std::mem::take(&mut t.kinds);
        t.take(climbs);
        t.kinds = kinds;
        t.clock.tick();
        t.step();
        let all: Vec<Coupling> = t.couplings(1.0).collect();
        let (_, drawn) = t.bogeys[1].as_ref().unwrap();
        let drawn = drawn.at(1.0);
        assert!(drawn.pitch > 5.0, "{drawn:?}");
        let (foot, (sin, cos)) = (drawn.at, drawn.pitch.to_radians().sin_cos());
        let hangs = [-1.5 * cos - 0.5 * sin, 0.5 * cos - 1.5 * sin, 0.0];
        for (i, by) in hangs.into_iter().enumerate() {
            assert!(
                (all[0].ends[0][i] - foot[i] - by).abs() < 1e-6,
                "{all:?} {foot:?}"
            );
        }
        t.take(motion.clone().unseen());
        assert_eq!(t.couplings(0.5).count(), 0);
        // It runs at the pace the server says it has.
        let Paces { plain, powered } = Paces::default();
        assert!(t.pace() == plain && plain != powered);
        t.take(Motion {
            powered: true,
            ..motion.clone()
        });
        assert_eq!(t.pace(), powered);
        t.take(motion);
        assert_eq!(t.pace(), plain);
    }
}
