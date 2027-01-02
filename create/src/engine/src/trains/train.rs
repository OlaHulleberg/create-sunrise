//! The train and its tick (`Train`, `Train.tick`, `Train.getNavigationPenalty`): its wheel points on the
//! graph, its speed, what it was assembled facing and its schedule.

use super::ahead::WaySent;
use super::carriage::{Bogey, CarriageShape, WHEEL_SPACING};
use super::controls::Manual;
use super::dimensional::Dimensional;
use super::geometry::{add, distance, length, scale, sub};
use super::motion::Sent;
use super::motion::yaw_pitch;
use super::navigation::{
    ANY_TRAIN, ARRIVING_TRAIN, Control, IDLE_TRAIN, MANUAL_TRAIN, Nav, WAITING_TRAIN,
};
use super::signals::Occupancy;
use super::status::Status;
use crate::bezier::Vec3;
use crate::config::Server;
use crate::graph::{Graph, Point};
use crate::network::{Mark, Network, NodeKey, Place, key_position, side_of};
use crate::schedule::{Probes, Runtime, Schedule};

/// How fast a server lets trains run (`CTrains.trainStats`), in blocks a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    /// `trainTopSpeed`
    pub top: f64,
    /// `trainTurningTopSpeed`
    pub turn: f64,
    /// `trainAcceleration`
    pub acceleration: f64,
    /// `manualTrainSpeedModifier`: the share of the top speed it has driven by hand.
    pub manual: f64,
}

impl From<&Server> for Pace {
    fn from(s: &Server) -> Pace {
        Pace {
            top: f64::from(s.train_top_speed) / 20.0,
            turn: f64::from(s.train_turning_top_speed) / 20.0,
            acceleration: f64::from(s.train_acceleration) / 400.0,
            manual: f64::from(s.manual_train_speed_modifier),
        }
    }
}

impl Default for Pace {
    fn default() -> Pace {
        Pace::from(&Server::default())
    }
}

/// A train's pace without fuel (`trainStats`) and with (`poweredTrainStats`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paces {
    pub plain: Pace,
    pub powered: Pace,
}

impl From<&Server> for Paces {
    fn from(s: &Server) -> Paces {
        let plain = Pace::from(s);
        let powered = Pace {
            top: f64::from(s.powered_train_top_speed) / 20.0,
            turn: f64::from(s.powered_train_turning_top_speed) / 20.0,
            acceleration: f64::from(s.powered_train_acceleration) / 400.0,
            ..plain
        };
        Paces { plain, powered }
    }
}

impl Default for Paces {
    fn default() -> Paces {
        Paces::from(&Server::default())
    }
}

impl Paces {
    /// The one of a train that has fuel left or not.
    pub fn of(&self, powered: bool) -> Pace {
        if powered { self.powered } else { self.plain }
    }
}

impl Pace {
    /// How far a train at `speed` runs until it stands.
    pub fn braking(&self, speed: f64) -> f64 {
        if speed == 0.0 {
            return 0.0;
        }
        speed * speed / (2.0 * self.acceleration)
    }
}

/// How far before a signal it waits at a train stops.
pub(super) const SHORT_OF_SIGNAL: f64 = 0.5;

/// A point as saved and found again when the graph is built anew: its edge by its nodes, how
/// far along, and where it was in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub from: NodeKey,
    pub to: NodeKey,
    pub position: f64,
    pub at: Vec3,
}

impl Placed {
    /// Where it is on a graph: on its own edge, or on straight track that runs there now.
    pub fn on(&self, net: &Network) -> Option<Point> {
        let g = &net.graph;
        let same = (net.edges_between(self.from, self.to))
            .find(|&e| self.position <= g.length(e) + 1.0e-6);
        match same {
            Some(edge) => Some(Point {
                edge,
                position: self.position,
                blocked: false,
            }),
            None => net.migrate(
                self.from.dim,
                self.at,
                sub(key_position(self.to.key), key_position(self.from.key)),
            ),
        }
    }
}

/// Where a wheel stands: on the track, and a block over it (`TravellingPoint.getPosition`); the
/// level it is in, and whether it is on a portal's link.
pub(super) struct Wheel {
    pub at: Vec3,
    pub lifted: Vec3,
    pub dim: usize,
    pub crossing: bool,
}

/// A train's motion: its wheel points (two per bogey, the front bogey's first, all facing its
/// front), its bogeys and carriages and the spacing between carriages (`carriageSpacing`), its
/// speed (blocks a tick, positive toward its front), where it is going and the station it
/// stands at.
#[derive(Clone, Debug, PartialEq)]
pub struct Train {
    pub points: Vec<Point>,
    pub bogeys: Vec<Bogey>,
    pub carriages: Vec<CarriageShape>,
    pub spacing: Vec<i32>,
    /// Controls face both ways (`doubleEnded`): it may drive backwards to a station.
    pub double_ended: bool,
    pub speed: f64,
    pub nav: Option<Nav>,
    pub announce: super::Announce,
    pub status: Status,
    pub at_station: Option<Place>,
    pub manual: Option<Manual>,
    /// The share of its top speed it may take (`throttle`: set by a schedule, or by the HUD's
    /// wheel in 1/18 steps; 1 at first).
    pub throttle: f64,
    /// The server's, as its last tick had them ([`Railway::paces`]).
    pub paces: Paces,
    /// The signals (a block of each) whose sections it holds past a cross signal until it enters
    /// them (`reservedSignalBlocks`).
    pub reserved: Vec<Place>,
    /// The points by their nodes, to find them on a graph built anew; `bound` while `points`
    /// are on the current graph. Off it (`graph` null) the train stands where `placed` has it,
    /// and `points` are the wheels still over track.
    pub placed: Vec<Placed>,
    pub bound: bool,
    /// A carriage's actor holds it (`Carriage.stalled`, set by its contraption's actors each
    /// tick), and the speed it had when it stalled (`speedBeforeStall`).
    pub stalled: bool,
    pub speed_before_stall: Option<f64>,
    /// The chunks ahead of a carriage with a player on it don't tick yet: the train stands until
    /// they do and keeps its speed (`carriageWaitingForChunks`). Set by the glue before each tick.
    pub waiting: bool,
    /// Off the track (`derailed`): it stands where it is until a wrench puts it back on the
    /// track (`TrainRelocator`).
    pub derailed: bool,
    /// Crashed into another train (`Train.crash`: `graph = null`), the one derailment here that
    /// leaves the graph; a train derailed by stress keeps it. Saved beside `derailed`.
    pub crashed: bool,
    /// What it burns to run at the powered pace.
    pub fuel: Fuel,
    /// Driven this tick against the way its controls face, not to brake (`backwardsDriver`).
    pub backwards: bool,
    /// Its front passed a signal into a section another train holds (`frontSignalListener`'s
    /// `isOccupiedUnless`), until the glue takes it; not saved.
    pub ran_red: bool,
    /// Where each carriage is in each level it is in (`Carriage.entities`), parallel to
    /// `carriages`. Worked out again from the points, not saved.
    pub presence: Vec<Vec<Dimensional>>,
}

/// A train's fuel (`Train.burnFuel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fuel {
    /// Ticks of it left (`fuelTicks`).
    pub left: i32,
    /// How long the next item of its cargo that burns would last, for a tick that looks for fuel
    /// ([`Train::looks_for_fuel`]); set by the glue before the tick, not saved.
    pub offered: i32,
    /// What the last tick's look for fuel came to, not saved.
    pub look: Refuelled,
    /// A driver held the forward or the back key this tick ([`super::Railway::control`]), which
    /// burns fuel whatever else the controls did; not saved.
    pub(super) keyed: bool,
}

impl Fuel {
    /// `left` ticks of it, as it was saved.
    pub fn of(left: i32) -> Fuel {
        Fuel {
            left,
            ..Fuel::default()
        }
    }
}

/// What a tick's look for fuel came to (`Train.burnFuel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Refuelled {
    /// It didn't look: it stands, or has fuel left.
    #[default]
    No,
    /// It burns the item offered, for the glue to take.
    Burnt,
    /// It carries nothing that burns.
    Nothing,
}

/// What a tick did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Still,
    Moving,
    Arrived,
    /// Came to the end of the track (`status.endOfTrack`).
    Blocked,
    /// Stopped by stress (`status.highStress`): it cancels its navigation and derails.
    Derailed,
}

impl Train {
    /// A train of single-bogey carriages on the track blocks `under` (front first), facing
    /// `front` (a unit along the track), driven both ways: each bogey's wheels a wheel spacing
    /// apart about its block's centre. None when a wheel would be off the track.
    pub fn on_bogeys(net: &Network, under: &[Place], front: Vec3) -> Option<Train> {
        let g = &net.graph;
        let mut points = Vec::with_capacity(under.len() * 2);
        let mut spacing = Vec::new();
        for (i, b) in under.iter().enumerate() {
            let loc = net.blocks.get(b)?;
            let centre = Point {
                edge: loc.edge,
                position: loc.position,
                blocked: false,
            };
            let at = centre.at(g);
            let p = net.locate(b.dim, at, front)?;
            let mut lead = p;
            let mut trail = p;
            lead.travel_signed(g, WHEEL_SPACING / 2.0, |_, _| 0, Point::ignore_portals);
            trail.travel_signed(g, -WHEEL_SPACING / 2.0, |_, _| 0, Point::ignore_portals);
            if lead.blocked || trail.blocked {
                return None;
            }
            points.push(lead);
            points.push(trail);
            if i > 0 {
                let a = under[i - 1];
                spacing.push((a.pos[0] - b.pos[0]).abs() + (a.pos[2] - b.pos[2]).abs());
            }
        }
        let mut t = Train {
            paces: Paces::default(),
            points,
            bogeys: vec![Bogey::SMALL; under.len()],
            carriages: (0..under.len())
                .map(|first| CarriageShape {
                    first,
                    two: false,
                    bogey_spacing: 0,
                })
                .collect(),
            spacing,
            double_ended: true,
            speed: 0.0,
            nav: None,
            announce: Default::default(),
            status: Default::default(),
            at_station: None,
            manual: None,
            throttle: 1.0,
            reserved: Vec::new(),
            placed: Vec::new(),
            bound: true,
            stalled: false,
            speed_before_stall: None,
            waiting: false,
            derailed: false,
            crashed: false,
            fuel: Fuel::default(),
            backwards: false,
            ran_red: false,
            presence: Vec::new(),
        };
        t.remember(net);
        t.manage(&net.graph);
        Some(t)
    }

    /// Keeps where the points are, its path and what it holds by their nodes and signals (before the
    /// graph is built anew, and to save).
    pub fn remember(&mut self, net: &Network) {
        if !self.bound {
            return;
        }
        let g = &net.graph;
        self.placed = self
            .points
            .iter()
            .map(|p| {
                let e = &g.edges[p.edge];
                Placed {
                    from: net.keys[e.from],
                    to: net.keys[e.to],
                    position: p.position,
                    at: p.at(g),
                }
            })
            .collect();
        if let Some(nav) = &mut self.nav {
            let nodes = |&e: &usize| [g.edges[e].from, g.edges[e].to].map(|n| net.keys[n]);
            nav.route = nav.path.iter().map(nodes).collect();
        }
        // A section it holds goes by every signal block that leads into it there: one of them
        // broken doesn't let go of it (Create keeps the section's own id).
        let sides = |p: &Place| {
            net.signal_side(*p)
                .map(|(b, side)| &net.signals[b].blocks[side])
        };
        let mut held: Vec<Place> = self
            .reserved
            .iter()
            .filter_map(sides)
            .flatten()
            .copied()
            .collect();
        held.sort_unstable();
        held.dedup();
        self.reserved = held;
    }

    /// `ChangeThrottleInstruction`: `train.throttle`, in percent.
    pub(super) fn set_throttle(&mut self, percent: i32) {
        self.throttle = f64::from(percent.clamp(5, 100) as f32 / 100.0);
    }

    /// Finds the points on `net` again (`reattachToTracks`): on the edge between the same nodes,
    /// else at the same place in the world, all on track that joins. Its path is found again by
    /// the caller. Not found, it stands where it is (`detachFromTracks`) until it can be.
    pub fn bind(&mut self, net: &Network) -> bool {
        let g = &net.graph;
        self.points = self.placed.iter().filter_map(|p| p.on(net)).collect();
        let found = !self.points.is_empty()
            && self.points.len() == self.bogeys.len() * 2
            && g.joins(&self.points);
        if self.bound && !found {
            self.nav = None;
            self.manual = None;
            self.reserved.clear();
            // Back on track it is derailed no more (`reattachToTracks`), but for a crashed one,
            // which has no graph to go back to.
            self.derailed = self.crashed;
        }
        if found && !self.bound {
            self.status.successful_migration();
        } else if !found && !self.crashed {
            self.status.failed_migration();
        }
        self.bound = found;
        if found || self.placed.len() == self.bogeys.len() * 2 {
            self.manage(g);
        }
        found
    }

    /// Off the track: derailed, or the track under it is gone.
    pub fn off_track(&self) -> bool {
        self.derailed || !self.bound
    }

    /// How it runs now: `Train.maxSpeed`, `maxTurnSpeed` and `acceleration`, by its fuel.
    pub fn pace(&self) -> Pace {
        self.paces.of(self.fuel.left > 0)
    }

    /// Whether its driver burns fuel this tick (`CarriageContraptionEntity.control`), moving or not.
    fn keyed(&self) -> bool {
        self.fuel.keyed || self.manual.is_some_and(|m| m.throttle != 0.0)
    }

    /// It has left for its station and isn't there yet, as `Navigation.tick` burns fuel: also where
    /// it waits at a signal.
    fn under_way(&self) -> bool {
        let Some(nav) = self.nav.as_ref().filter(|_| self.at_station.is_none()) else {
            return false;
        };
        let stop = nav.signal.map(|d| d - SHORT_OF_SIGNAL);
        stop.is_some_and(|s| s <= 0.0)
            || stop.unwrap_or(nav.distance) + 0.25 - self.speed.abs() >= 1.0 / 32.0
    }

    /// Whether its next tick may look for fuel, for the glue to say what it carries
    /// ([`Fuel::offered`]).
    pub fn looks_for_fuel(&self) -> bool {
        // Both burn where a driver holds the keys of a train on its way.
        let burns = i32::from(self.nav.is_some()) + i32::from(self.keyed());
        self.fuel.left < burns && !self.off_track()
    }

    /// `Train.burnFuel`: a tick of what it burns, or else the next item it carries.
    fn burn_fuel(&mut self) {
        let fuel = &mut self.fuel;
        if fuel.left > 0 {
            fuel.left -= 1;
            return;
        }
        fuel.left = std::mem::take(&mut fuel.offered).max(0);
        fuel.look = if fuel.left > 0 {
            Refuelled::Burnt
        } else {
            Refuelled::Nothing
        };
    }

    /// A bogey's geometry is not known (another mod's bogey whose block is not registered now):
    /// it stands where it is, keeping what it was saved with, until it is.
    pub fn immobile(&self) -> bool {
        self.bogeys.iter().any(|b| !b.physical())
    }

    /// The speed it really moves at: off the track, or with a bogey of unknown geometry, it
    /// stands, whatever `speed` it has left.
    pub fn running_speed(&self) -> f64 {
        if self.off_track() || self.immobile() {
            0.0
        } else {
            self.speed
        }
    }

    /// The speed clients are to draw it at: none while it waits for chunks.
    pub(super) fn shown_speed(&self) -> f64 {
        if self.waiting {
            0.0
        } else {
            self.running_speed()
        }
    }

    /// Wheel `i` in the world.
    pub(super) fn wheel(&self, g: &Graph, i: usize) -> Wheel {
        if self.bound {
            let p = self.points[i];
            Wheel {
                at: p.at(g),
                lifted: p.lifted(g),
                dim: p.dim(g),
                crossing: g.edges[p.edge].interdimensional,
            }
        } else {
            let p = self.placed[i];
            Wheel {
                at: p.at,
                lifted: [p.at[0], p.at[1] + 1.0, p.at[2]],
                dim: p.from.dim,
                crossing: p.from.dim != p.to.dim,
            }
        }
    }

    /// The leading point the way it moves (`forward`: toward its front), facing that way.
    pub fn leading(&self, g: &Graph, forward: bool) -> Point {
        if forward {
            self.points[0]
        } else {
            self.points[self.points.len() - 1].flipped(g)
        }
    }

    /// `Train.getCurrentStation`: the station it stands at, none once it is off the graph
    /// (`graph` null: not found on it, or crashed); a train derailed by stress keeps it.
    pub fn current_station(&self) -> Option<Place> {
        if self.bound && !self.crashed {
            self.at_station
        } else {
            None
        }
    }

    /// `Train.tick`'s `maxStress > 4`: the train stops, drops its navigation and derails, keeping
    /// its graph (and so its station, unlike `crash`). Whether it did.
    pub(super) fn derail_by_stress(&mut self, stress: f64) -> bool {
        if stress <= 4.0 {
            return false;
        }
        self.speed = 0.0;
        self.nav = None;
        self.reserved.clear();
        self.derailed = true;
        true
    }

    /// `cancelStall`: no actor holds it any more, and it doesn't go on at the speed it had.
    pub(super) fn cancel_stall(&mut self) {
        self.stalled = false;
        self.speed_before_stall = None;
    }

    /// `Train.crash`: it stops navigating; not derailed yet, it bounces back at up to half a
    /// block a tick and leaves the track.
    pub fn crash(&mut self) {
        self.nav = None;
        self.manual = None;
        self.reserved.clear();
        if self.off_track() {
            return;
        }
        self.speed = -self.speed.clamp(-0.5, 0.5);
        self.derailed = true;
        self.crashed = true;
        let anchors = (self.presence.iter().flatten())
            .filter_map(|d| d.position_anchor.map(|at| (d.dim, at)));
        self.status.crash(anchors);
    }

    /// `Train.canDisassemble`: no carriage is across a portal, and each is level and square to
    /// the grid (its yaw a multiple of 90 degrees) for a train that faced `heading` when
    /// assembled.
    pub fn can_disassemble(&self, g: &Graph, heading: [i32; 2]) -> bool {
        // A bogey whose block is not registered could not be put back: the train keeps it.
        !self.immobile()
            && (0..self.carriages.len()).all(|c| {
                let (_, front) = self.carriage_pose(g, c);
                let (yaw, pitch) = yaw_pitch(front, heading);
                !self.present_in_multiple_dimensions(c)
                    && pitch.abs() < 1.0e-3
                    && ((yaw.rem_euclid(90.0) + 1.0e-3) % 90.0) < 2.0e-3
            })
    }

    /// Where `Train.disassemble` puts each carriage back, by carriage: the cell of its leading
    /// bogey's block, counted in whole blocks from the station's track block `track` (a block over
    /// it), not from where the bogey's wheels stand. The carriage at the station's end of the train
    /// is a block on from the track (`offset = 1`), each carriage after it its bogey spacing and the
    /// gap after it (`carriageSpacing`) further along. With its back to the station
    /// (`currentlyBackwards`) the train is counted from its last carriage, whose leading bogey is
    /// its bogey spacing past its trailing one. The way along is the station-end carriage's own
    /// direction, from its end at the station to its other end, so a tail round a corner doesn't
    /// turn the layout; which end of the train is the station's is the one nearer the middle of
    /// `track`. A train of one carriage with both ends on that block, on wheels that close, has
    /// driven there (one assembled stands a block on) and may have stopped a little past the
    /// middle: it lies along `way`, the unit along x and z the station assembles trains in
    /// (`getAssemblyDirection`), if it has one. The others of a longer train tell its ends apart.
    pub fn disassembly_cells(
        &self,
        g: &Graph,
        track: [i32; 3],
        way: Option<[i32; 2]>,
    ) -> Vec<[i32; 3]> {
        let n = self.carriages.len();
        if n == 0 || self.points.is_empty() {
            return Vec::new();
        }
        let station = [f64::from(track[0]) + 0.5, f64::from(track[2]) + 0.5];
        let flat = |p: Vec3| [p[0], p[2]];
        let off = |p: [f64; 2]| (p[0] - station[0]).hypot(p[1] - station[1]);
        let front = flat(self.carriage_ends(g, 0).0);
        let back = flat(self.carriage_ends(g, n - 1).1);
        let backwards = off(back) < off(front);
        let (near, far) = if backwards {
            (back, flat(self.carriage_ends(g, n - 1).0))
        } else {
            (front, flat(self.carriage_ends(g, 0).1))
        };
        let (dx, dz) = (far[0] - near[0], far[1] - near[1]);
        let step = |v: f64| if v < 0.0 { -1 } else { 1 };
        let on_block = n == 1 && off(near).max(off(far)) < 0.5;
        let dir = match way.filter(|_| on_block) {
            Some(way) => way,
            None if dx.abs() >= dz.abs() => [step(dx), 0],
            None => [0, step(dz)],
        };
        let mut cells = vec![[0; 3]; n];
        let mut offset = 1;
        for i in 0..n {
            let c = if backwards { n - 1 - i } else { i };
            let bogey_spacing = self.carriages[c].bogey_spacing;
            let along = if backwards {
                offset + bogey_spacing
            } else {
                offset
            };
            cells[c] = [
                track[0] + dir[0] * along,
                track[1] + 1,
                track[2] + dir[1] * along,
            ];
            offset += bogey_spacing;
            if i + 1 < n {
                let gap = if backwards { n - 2 - i } else { i };
                offset += self.spacing.get(gap).copied().unwrap_or(0);
            }
        }
        cells
    }

    /// Moves the train `distance` along (`Train.tick`'s carriage loop): each carriage (from the
    /// back when running backwards) moves the distance the first moved, plus the coupling
    /// stress to the carriages beside it (spacing less how far apart their facing anchors
    /// are), halved toward the front and an eighth toward the back (three quarters and none when
    /// `approaching` a station). The distance moved, whether the track ended, and the most stress
    /// any carriage or bogey is under (`maxStress`).
    pub fn travel(
        &mut self,
        g: &Graph,
        distance: f64,
        control: &mut Control,
        approaching: bool,
    ) -> (f64, bool, f64) {
        let n = self.carriages.len();
        if self.points.is_empty() || n == 0 {
            return (0.0, false, 0.0);
        }
        let stress: Vec<f64> = (1..n)
            .map(|i| {
                let target = f64::from(self.spacing.get(i - 1).copied().unwrap_or(0));
                // `Train.tick`: the anchors of the facing ends in the level both are in, none
                // (no stress) where they are in two.
                let dim = self.points[self.ends(i).0].dim(g);
                let actual = (dim == self.points[self.ends(i - 1).1].dim(g))
                    .then(|| {
                        let anchor = |c: usize| self.presence.get(c)?.iter().find(|d| d.dim == dim);
                        let lead = anchor(i)?.leading_anchor(self.carriages[i].two)?;
                        let trail = anchor(i - 1)?.trailing_anchor(self.carriages[i - 1].two)?;
                        Some(super::geometry::distance(lead, trail))
                    })
                    .flatten();
                target - actual.unwrap_or(target)
            })
            .collect();
        // `maxStress` starts from the couplings (`Train.tick`: the most any is off its spacing),
        // before any carriage moves.
        let mut max_stress = stress.iter().fold(0.0_f64, |m, s| m.max(s.abs()));
        if distance == 0.0 || self.waiting {
            return (0.0, self.on_other_track(g), max_stress);
        }
        let (leading_mod, trailing_mod) = if approaching {
            (0.75, 0.0)
        } else {
            (0.5, 0.125)
        };
        let from_back = distance < 0.0;
        let mut distance = distance;
        let mut blocked = false;
        let mut first_moved = 0.0;
        for index in 0..n {
            let i = if from_back { n - 1 - index } else { index };
            let leading_stress = if i == 0 {
                0.0
            } else {
                stress[i - 1] * -(if from_back { trailing_mod } else { leading_mod })
            };
            let trailing_stress = if i == n - 1 {
                0.0
            } else {
                stress[i] * if from_back { leading_mod } else { trailing_mod }
            };
            let ahead = (i > 0).then(|| self.ends(i - 1).1);
            let behind = (i + 1 < n).then(|| self.ends(i + 1).0);
            let (moved, stopped) = self.carriage_travel(
                g,
                i,
                distance + leading_stress + trailing_stress,
                ahead,
                behind,
                control,
            );
            blocked |= stopped || self.carriage_on_other_track(g, i);
            max_stress = max_stress.max(self.carriage_stress(g, i));
            if index == 0 {
                distance = moved;
                first_moved = moved;
            }
        }
        (first_moved, blocked, max_stress)
    }

    /// `frontSignalListener`: a signal the front passed reserves the section beyond for it, which
    /// it now occupies (`occupy`).
    fn passed(&mut self, net: &Network, occ: &mut Occupancy, me: u32, before: Point, after: Point) {
        let mut on = |edge: usize, from: f64, to: f64| {
            for &(pos, mark) in &net.marks[edge] {
                if let Mark::Signal(b) = mark
                    && pos > from
                    && pos <= to
                {
                    let entered = net.beyond(b, side_of(edge));
                    self.ran_red |= occ.occupied_unless(entered, me);
                    occ.reserve(entered, b);
                    self.reserved.retain(|p| {
                        net.signal_side(*p)
                            .is_some_and(|(b, side)| net.beyond(b, side) != entered)
                    });
                }
            }
        };
        if before.edge == after.edge {
            on(after.edge, before.position, after.position);
        } else {
            on(before.edge, before.position, f64::MAX);
            on(after.edge, f64::MIN, after.position);
        }
        // A fast train crosses a short edge whole within a tick, its signals with it.
        let here = net.section(after.edge, after.position);
        self.reserved.retain(|p| {
            net.signal_side(*p)
                .is_some_and(|(b, side)| net.beyond(b, side) != here)
        });
    }

    /// `Train.tick` with `Navigation.tick`: by hand while its controls are held, else the speed
    /// toward the destination, else coasting to a stop; then the move. Arrived when its leading
    /// point passes the station.
    pub fn tick(&mut self, net: &Network, occ: &mut Occupancy, me: u32) -> Run {
        for d in self.presence.iter_mut().flatten() {
            d.range_changed = false;
        }
        self.fuel.look = Refuelled::No;
        if self.off_track() {
            return Run::Still;
        }
        let keyed = self.keyed();
        self.fuel.keyed = false;
        if keyed {
            self.burn_fuel();
        }
        // A bogey of unknown geometry: no wheel can be moved by it, so the train stands.
        if self.immobile() {
            self.speed = 0.0;
            return Run::Still;
        }
        // `Train.tick`: a stalled carriage holds the train where it is, its speed kept for when
        // the actor lets go (no faster than a block a tick).
        if self.stalled {
            // `Navigation.tick` comes before that, and burns for it.
            if self.under_way() {
                self.burn_fuel();
            }
            self.speed_before_stall.get_or_insert(self.speed);
            self.speed = 0.0;
            let (_, _, stress) = self.travel(&net.graph, 0.0, &mut Control::Steer(0), false);
            return if self.derail_by_stress(stress) {
                Run::Derailed
            } else {
                Run::Still
            };
        }
        if let Some(s) = self.speed_before_stall.take() {
            self.speed = s.clamp(-1.0, 1.0);
        }
        let g = &net.graph;
        let steer = self.manual.map_or(0, |m| m.steer);
        if let Some(m) = self.manual.filter(|m| m.throttle != 0.0) {
            // The controls cancel its navigation.
            self.nav = None;
            self.reserved.clear();
            self.drive(g, m);
            let before = self.leading(g, self.speed >= 0.0);
            let (_, blocked, stress) =
                self.travel(g, self.speed, &mut Control::Steer(steer), false);
            self.passed(net, occ, me, before, self.leading(g, self.speed >= 0.0));
            if blocked {
                self.speed = 0.0;
                return Run::Blocked;
            }
            if self.derail_by_stress(stress) {
                return Run::Derailed;
            }
            return if self.speed == 0.0 {
                Run::Still
            } else {
                Run::Moving
            };
        }
        let Some(mut nav) = self.nav.take() else {
            // `tickPassiveSlowdown`.
            self.reserved.clear();
            if self.speed == 0.0 {
                return Run::Still;
            }
            self.speed = if self.speed > 0.0 {
                (self.speed - self.pace().acceleration).max(0.0)
            } else {
                (self.speed + self.pace().acceleration).min(0.0)
            };
            let before = self.leading(g, self.speed >= 0.0);
            let (_, blocked, stress) =
                self.travel(g, self.speed, &mut Control::Steer(steer), false);
            self.passed(net, occ, me, before, self.leading(g, self.speed >= 0.0));
            if blocked {
                self.speed = 0.0;
                return Run::Blocked;
            }
            if self.derail_by_stress(stress) {
                return Run::Derailed;
            }
            return Run::Moving;
        };
        let dir = if nav.behind { -1.0 } else { 1.0 };
        // `Navigation.tick` reckons the way to a stop with the pace it begins with.
        let begun = self.pace();
        let braking = begun.braking(self.speed);
        let look_ahead = if self.at_station.is_some() { 4.5 } else { 0.0 };
        let seen = self.scout(net, occ, me, &nav);
        (nav.signal, nav.cross, nav.at_signal) = (seen.signal, seen.cross, seen.at_signal);
        let stop = seen.signal.map(|d| d - SHORT_OF_SIGNAL);
        if let Some(s) = stop
            && s <= 0.0
        {
            nav.ticks_waiting += 1;
            // `Navigation.tick` burns on at the signal, but not at a station before one.
            if self.at_station.is_none() {
                self.burn_fuel();
            }
            self.speed = 0.0;
            self.nav = Some(nav);
            return Run::Still;
        }
        if seen.signal.is_none() {
            nav.ticks_waiting = 0;
        }
        // Always overshoots a little, so the point crosses the target.
        let target = stop.unwrap_or(nav.distance) + 0.25;
        if nav.gone.is_some() && target < -10.0 {
            self.reserved.clear();
            return Run::Moving;
        }
        if target > 1.0 / 32.0 && self.at_station.is_some() {
            // Doesn't leave until the signal ahead is green.
            if seen.signal.is_some_and(|d| d < look_ahead) {
                nav.ticks_waiting += 1;
                self.nav = Some(nav);
                return Run::Still;
            }
            self.at_station = None;
        }
        if target - self.speed.abs() < 1.0 / 32.0 {
            self.speed = target.max(1.0 / 32.0) * dir;
        } else {
            self.burn_fuel();
            let pace = self.pace();
            let max_approach = pace.top * (target / 10.0);
            if target < 10.0 && self.speed * dir > max_approach {
                self.speed += (max_approach - self.speed.abs()) * 0.5 * dir;
            } else {
                // `topSpeed *= train.throttle`, after the approach's full top speed.
                let top = pace.top * self.throttle;
                let turn_top = top.min(pace.turn);
                let mut target_speed = if target > braking { top * dir } else { 0.0 };
                if let Some(curve) = seen.curve {
                    let slowing = braking - begun.braking(turn_top);
                    let turn = if curve > slowing { top } else { turn_top } * dir;
                    if turn.abs() < target_speed.abs() {
                        target_speed = turn;
                    }
                }
                // `approachTargetSpeed`.
                if (target_speed - self.speed).abs() >= 1.0e-5 {
                    self.speed = if self.speed < target_speed {
                        (self.speed + pace.acceleration).min(target_speed)
                    } else {
                        (self.speed - pace.acceleration).max(target_speed)
                    };
                }
            }
        }
        let approaching = nav.distance < 5.0;
        let before = self.leading(g, !nav.behind);
        let (moved, blocked, stress) = self.travel(
            g,
            self.speed,
            &mut Control::Path(&mut nav.path),
            approaching,
        );
        self.passed(net, occ, me, before, self.leading(g, !nav.behind));
        nav.distance -= moved * dir;
        // The stress check comes before the arrival, which a cancelled navigation does not reach.
        if !blocked && self.derail_by_stress(stress) {
            return Run::Derailed;
        }
        if let Some(station) = nav.bound_for().filter(|_| nav.distance <= 0.0) {
            self.speed = 0.0;
            self.at_station = Some(station);
            self.reserved.clear();
            return Run::Arrived;
        }
        if blocked {
            self.speed = 0.0;
            self.reserved.clear();
            return Run::Blocked;
        }
        self.nav = Some(nav);
        Run::Moving
    }
}

/// `DimensionalCarriageEntity.alignEntity`: the point 16 blocks on from `anchor`, where a carriage
/// goes from where it `stands`, that has to tick entities before it goes there with a player on it
/// at `player`. None for one more than 32 blocks from it.
pub fn chunk_ahead(stands: Vec3, anchor: Vec3, player: Vec3) -> Option<Vec3> {
    if distance(player, stands) > 32.0 {
        return None;
    }
    let step = sub(anchor, stands);
    // `Vec3.normalize`: none for next to no step.
    let long = length(step);
    let ahead = if long < 1.0e-4 { 0.0 } else { 16.0 / long };
    Some(add(anchor, scale(step, ahead)))
}

/// A carriage's blocks: offsets from its leading bogey's block, and states.
pub type CarBlocks = Vec<([i32; 3], u32)>;

/// An assembled train: its motion, each carriage's blocks (offset from its leading bogey's
/// block, state), the way its front faced when assembled (a unit along x or z) and its schedule.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainOnTrack {
    pub id: u32,
    /// Durable identity of this train (`Train.id`), persisted across reloads. `0` marks a legacy
    /// train that has not been assigned one yet (assigned once on load by [`Railway::load_trains`]).
    pub key: u128,
    pub train: Train,
    pub cars: Vec<CarBlocks>,
    pub heading: [i32; 2],
    pub schedule: Option<Schedule>,
    pub runtime: Runtime,
    /// Ticks since it last arrived (no cargo moves: `IdleCargoCondition` counts them all).
    pub idle: i32,
    /// For the glue: what clients were last told of it, and whether they must get its blocks.
    pub sent: Sent,
    pub way: WaySent,
    pub fresh: bool,
    /// Its name (`Train.name`; empty: `train.unnamed`) and icon (`TrainIconType`: 0
    /// traditional, 1 electric, 2 modern).
    pub name: String,
    pub icon: u8,
    /// Players seated on it (`countPlayerPassengers`), as the glue last counted them.
    pub players: i32,
    /// What the glue measured for its schedule before this tick (taken by the tick).
    pub probes: Probes,
    /// Per carriage, whether a conductor drives it toward its front and toward its back
    /// (`Carriage.presentConductors`): a lit blaze burner or a mob seated behind controls
    /// facing that way. The glue counts them while it can see the carriage and keeps them
    /// (saved) while it cannot.
    pub conductors: Vec<[bool; 2]>,
    /// Per carriage, the conductors its blocks give (a lit blaze burner beside controls),
    /// worked out when it is assembled or loaded, as `CarriageContraption.blockConductors` is.
    /// [`TrainOnTrack::conductors`] adds the seated mobs each tick.
    pub block_conductors: Vec<[bool; 2]>,
}

impl TrainOnTrack {
    /// A train with no blocks, schedule or name, heading east, for the glue to fill in.
    pub fn new(id: u32, train: Train) -> Self {
        let cars = vec![Vec::new(); train.carriages.len()];
        Self {
            id,
            key: u128::from(id),
            train,
            cars,
            heading: [1, 0],
            schedule: None,
            runtime: Runtime::new(),
            idle: 0,
            sent: Default::default(),
            way: Default::default(),
            fresh: true,
            name: String::new(),
            icon: 0,
            players: 0,
            probes: Default::default(),
            conductors: Vec::new(),
            block_conductors: Vec::new(),
        }
    }

    /// `ScheduleRuntime.setSchedule`: it runs `schedule` from its saved progress; a station's is
    /// an `auto` one.
    pub fn set_schedule(&mut self, schedule: Schedule, auto: bool) {
        self.runtime = Runtime::for_schedule(&schedule, auto);
        self.train.status.new_schedule();
        self.schedule = Some(schedule);
    }

    /// `Navigation.cancelNavigation`: its way is given up, and a schedule on it looks for one again.
    pub fn cancel_navigation(&mut self) {
        if self.train.nav.take().is_some() {
            self.train.reserved.clear();
            self.runtime.interrupted();
        }
    }

    /// `hasForwardConductor` (`forward`) or `hasBackwardConductor`.
    pub fn has_conductor(&self, forward: bool) -> bool {
        let side = if forward { 0 } else { 1 };
        self.conductors.iter().any(|c| c[side])
    }

    /// No schedule drives it, for its navigation penalty (`ScheduleRuntime.paused`, which a
    /// runtime without a schedule is: `reset` sets it). The path search checks only
    /// `runtime.paused`, as Create's `findPathTo` does.
    pub fn paused(&self) -> bool {
        self.schedule.is_none() || self.runtime.paused
    }

    /// `Train.getNavigationPenalty`; any held key makes a `manualTick`.
    pub fn navigation_penalty(&self) -> i32 {
        if (self.train.manual).is_some_and(|m| m.throttle != 0.0 || m.steer != 0) {
            return MANUAL_TRAIN;
        }
        if self.paused() {
            return IDLE_TRAIN;
        }
        if let Some(nav) = &self.train.nav {
            if nav.signal.is_some() && nav.ticks_waiting > 0 {
                return WAITING_TRAIN + (nav.ticks_waiting / 20).min(1000);
            }
            if nav.distance < 50.0 || nav.signal.is_some_and(|d| d < 20.0) {
                return ARRIVING_TRAIN;
            }
        }
        ANY_TRAIN
    }

    /// Where its first carriage is (its leading bogey's anchor).
    pub fn position(&self, net: &Network) -> Vec3 {
        if self.train.bound || self.train.placed.len() > 1 {
            self.train.anchor(&net.graph, 0)
        } else {
            [0.0; 3]
        }
    }

    /// The level of its first wheel.
    pub fn level(&self, net: &Network) -> usize {
        let dim = if self.train.bound {
            self.train
                .points
                .first()
                .map(|p| net.keys[net.graph.edges[p.edge].from].dim)
        } else {
            self.train.placed.first().map(|p| p.from.dim)
        };
        dim.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::SignalType;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::railway::Railway;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, line, portal_railway, straight,
    };
    use std::collections::HashMap;

    /// Another mod's small bogey with wheels `spacing` apart.
    fn spaced(spacing: f64) -> Bogey {
        use crate::trains::carriage::{AddonBogey, BogeySize};
        let record = AddonBogey {
            block: "mymod:b".into(),
            style: "mymod:s".into(),
            state: "mymod:b".into(),
            carried: None,
            model: "mymod:b".into(),
            shown: None,
            data: Vec::new(),
            physical: true,
        };
        Bogey::addon(BogeySize::Small, 0.5, spacing, record).unwrap()
    }

    #[test]
    fn a_train_lands_counted_in_whole_blocks_from_the_station_whatever_its_wheel_spacing() {
        use crate::trains::assembly::layout_spaced;
        use crate::trains::test_support::structure;
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let g = &r.net.graph;
        // The station's track block at x 40, the train east of it: a carriage on bogeys 0 and 9
        // along, then one on a bogey at 20 (11 on), each bogey's wheels `s` apart.
        let track = [40, 64, 0];
        for s in [1.0, 2.0, 3.0, 4.0, 8.0] {
            let l = layout_spaced(&[0, 9, 20], &[s; 3], |i| match i {
                0 => structure(10, &[0, 9], true),
                _ => structure(3, &[20], false),
            })
            .unwrap();
            let bogeys = vec![spaced(s); 3];
            let first = l.offsets[0];
            let last = l.offsets[l.offsets.len() - 1];
            // Its front wheel (or its back one, run in backwards) stopped at the middle of the
            // station's track, give or take a little; and as assembled.
            for jitter in [-3.0e-4, 0.0, 3.0e-4] {
                let front = 40.5 + jitter;
                let forwards = [front - first, 64.0, 0.5];
                let t =
                    Train::assembled(&r.net, 0, forwards, [1.0, 0.0, 0.0], &l, &bogeys).unwrap();
                assert!(
                    (t.wheel(g, 0).at[0] - front).abs() < 1.0e-5,
                    "{}",
                    t.wheel(g, 0).at[0]
                );
                assert_eq!(
                    t.disassembly_cells(g, track, None),
                    [[41, 65, 0], [61, 65, 0]],
                    "{s} {jitter}"
                );
                // Its back to the station: its last carriage is a block on, its first carriage's
                // leading bogey its bogey spacing past its trailing one.
                let backwards = [front + last, 64.0, 0.5];
                let t =
                    Train::assembled(&r.net, 0, backwards, [-1.0, 0.0, 0.0], &l, &bogeys).unwrap();
                assert!(
                    (t.wheel(g, 5).at[0] - front).abs() < 1.0e-5,
                    "{}",
                    t.wheel(g, 5).at[0]
                );
                assert_eq!(
                    t.disassembly_cells(g, track, None),
                    [[61, 65, 0], [41, 65, 0]],
                    "{s} {jitter} backwards"
                );
            }
            let t = Train::assembled(&r.net, 0, [41.0, 64.0, 0.5], [1.0, 0.0, 0.0], &l, &bogeys)
                .unwrap();
            assert_eq!(
                t.disassembly_cells(g, track, None),
                [[41, 65, 0], [61, 65, 0]]
            );
        }
        // Three carriages with unequal gaps, forwards and with the back to the station: the
        // gaps count in the train's order from the station end.
        let l = layout_spaced(&[0, 9, 16, 27], &[2.0; 4], |i| match i {
            0 => structure(10, &[0, 9], true),
            _ => structure(2, &[], false),
        })
        .unwrap();
        let bogeys = vec![Bogey::SMALL; 4];
        let t =
            Train::assembled(&r.net, 0, [41.0, 64.0, 0.5], [1.0, 0.0, 0.0], &l, &bogeys).unwrap();
        assert_eq!(
            t.disassembly_cells(g, track, None),
            [[41, 65, 0], [57, 65, 0], [68, 65, 0]]
        );
        let last = l.offsets[l.offsets.len() - 1];
        let t = Train::assembled(
            &r.net,
            0,
            [40.5 + last, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &l,
            &bogeys,
        )
        .unwrap();
        assert_eq!(
            t.disassembly_cells(g, track, None),
            [[68, 65, 0], [52, 65, 0], [41, 65, 0]]
        );
        // Along z, the station's track to the north of the train.
        let mut r = Railway::default();
        let mut tracks = HashMap::new();
        line(&mut tracks, [0, 64, 0], [0, 0, 1], 60, TrackShape::Zo);
        for (p, shape) in tracks {
            r.set_track(at(p), shape);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let l = layout_spaced(&[0], &[4.0], |_| structure(3, &[0], true)).unwrap();
        let origin = [0.5, 64.0, 20.5 - l.offsets[0]];
        let t = Train::assembled(&r.net, 0, origin, [0.0, 0.0, 1.0], &l, &[spaced(4.0)]).unwrap();
        assert_eq!(
            t.disassembly_cells(&r.net.graph, [0, 64, 20], None),
            [[0, 65, 21]]
        );
    }

    /// Stopped a little short of the middle of the station's track or past it, its front to the
    /// station or its back.
    #[test]
    fn a_train_on_very_close_wheels_lands_on_the_side_its_station_assembles_on() {
        use crate::trains::MIN_WHEEL_GEOMETRY;
        use crate::trains::assembly::layout_spaced;
        use crate::trains::test_support::structure;
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let g = &r.net.graph;
        let track = [40, 64, 0];
        for s in [MIN_WHEEL_GEOMETRY, 0.125, 0.25] {
            let l = layout_spaced(&[0], &[s], |_| structure(3, &[0], true)).unwrap();
            for past in [-0.06, -0.04, 0.0, 0.04, 0.06] {
                // The way it lies, and the way its front faces.
                for (way, facing) in [(1, -1.0), (1, 1.0), (-1, 1.0), (-1, -1.0)] {
                    let near = 40.5 - f64::from(way) * past;
                    let back = -facing;
                    let wheel = usize::from(back != f64::from(way));
                    let origin = [near - back * l.offsets[wheel], 64.0, 0.5];
                    let t = Train::assembled(&r.net, 0, origin, [back, 0.0, 0.0], &l, &[spaced(s)])
                        .unwrap();
                    assert!((t.wheel(g, wheel).at[0] - near).abs() < 1.0e-5);
                    assert_eq!(
                        t.disassembly_cells(g, track, Some([way, 0])),
                        [[40 + way, 65, 0]],
                        "{s} {past} {way} {facing}"
                    );
                }
            }
        }
        // One just assembled where its station has another way stays where it stands.
        let l = layout_spaced(&[0], &[MIN_WHEEL_GEOMETRY], |_| structure(3, &[0], true)).unwrap();
        let bogey = [spaced(MIN_WHEEL_GEOMETRY)];
        let t = Train::assembled(&r.net, 0, [41.0, 64.0, 0.5], [1.0, 0.0, 0.0], &l, &bogey);
        let cells = t.unwrap().disassembly_cells(g, track, Some([-1, 0]));
        assert_eq!(cells, [[41, 65, 0]]);
    }

    /// The station broken and put back the other way while the train stands there: turned over, its
    /// carriages would land in each other.
    #[test]
    fn a_longer_train_on_very_close_wheels_lands_where_it_lies() {
        use crate::trains::MIN_WHEEL_GEOMETRY;
        use crate::trains::assembly::layout_spaced;
        use crate::trains::test_support::structure;
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let g = &r.net.graph;
        let s = [MIN_WHEEL_GEOMETRY, 2.0, 2.0];
        let l = layout_spaced(&[0, 5, 8], &s, |i| match i {
            0 => structure(3, &[0], true),
            _ => structure(6, &[5, 8], false),
        })
        .unwrap();
        for past in [-0.04, 0.0, 0.04] {
            let origin = [40.5 - past - l.offsets[0], 64.0, 0.5];
            let bogeys = s.map(spaced);
            let t = Train::assembled(&r.net, 0, origin, [1.0, 0.0, 0.0], &l, &bogeys).unwrap();
            for way in [None, Some([1, 0]), Some([-1, 0])] {
                assert_eq!(
                    t.disassembly_cells(g, [40, 64, 0], way),
                    [[41, 65, 0], [46, 65, 0]],
                    "{past} {way:?}"
                );
            }
        }
        // One carriage on two bogeys tells its ends apart too.
        let l = layout_spaced(&[0, 3], &s[..2], |_| structure(6, &[0, 3], true)).unwrap();
        let origin = [40.5 - l.offsets[0], 64.0, 0.5];
        let bogeys = [spaced(s[0]), spaced(s[1])];
        let t = Train::assembled(&r.net, 0, origin, [1.0, 0.0, 0.0], &l, &bogeys).unwrap();
        let cells = t.disassembly_cells(g, [40, 64, 0], Some([-1, 0]));
        assert_eq!(cells, [[41, 65, 0]]);
    }

    #[test]
    fn a_train_with_a_longer_tail_round_a_corner_lands_along_its_station_carriage() {
        use crate::trains::assembly::layout_spaced;
        use crate::trains::test_support::{push, structure};
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        // Eight single-bogey carriages, 4 blocks apart, front east on the x straight.
        let layout = layout_spaced(&[0, 4, 8, 12, 16, 20, 24, 28], &[2.0; 8], |i| match i {
            0 => structure(3, &[], true),
            _ => structure(2, &[], false),
        })
        .unwrap();
        let train = Train::assembled(
            &r.net,
            0,
            [-10.0, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &layout,
            &[Bogey::SMALL; 8],
        )
        .unwrap();
        let i = push(&mut r, train);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        for _ in 0..500 {
            if r.trains[i].train.wheel(&r.net.graph, 0).at[2] > 10.0 {
                break;
            }
            r.tick(&mut events);
        }
        let t = &r.trains[i].train;
        let g = &r.net.graph;
        let front = t.carriage_ends(g, 0).0;
        let back = t.carriage_ends(g, t.carriages.len() - 1).1;
        assert!(front[2] > 10.0, "front is on the south straight: {front:?}");
        // The tail on the x straight dominates the old front-to-back vector along x.
        assert!(
            (back[0] - front[0]).abs() > (back[2] - front[2]).abs(),
            "tail is the longer side of the corner: {front:?} {back:?}"
        );
        let track = [front[0].floor() as i32, 64, front[2].floor() as i32];
        let cells = t.disassembly_cells(g, track, None);
        // Laid out along the station carriage's direction (z), not from the tail's x.
        assert_eq!(cells.len(), 8);
        for (k, cell) in cells.iter().enumerate() {
            assert_eq!(
                cell,
                &[track[0], 65, track[2] - 1 - 4 * k as i32],
                "{cells:?}"
            );
        }
    }

    #[test]
    fn a_train_runs_the_curve_to_a_station_and_stops_there() {
        let mut r = l_shape();
        // Stations beside x = -30 on the x straight and z = 40 on the z straight.
        r.add_station(at([-30, 64, 1]));
        r.add_station(at([11, 64, 40]));
        let curves = l_curves();
        assert!(r.ensure(std::iter::once((0, &curves))));
        assert_eq!(r.net.stations.len(), 2);
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let nav = r.trains[i].train.nav.clone().unwrap();
        assert!(!nav.behind);
        // Its front wheel is a block east of x = -29.5; the station's track centre is at
        // z = 40.5: 31.5 + 11.78 + 32.5 along the track.
        assert!((nav.distance - 75.75).abs() < 0.1, "{}", nav.distance);
        let mut events = Vec::new();
        let mut ticks = 0;
        let mut top = 0.0f64;
        let mut in_turn = 0.0f64;
        loop {
            r.tick(&mut events);
            ticks += 1;
            let t = &r.trains[i].train;
            top = top.max(t.speed);
            if r.net.graph.edges[t.points[0].edge].turn.is_some() {
                in_turn = in_turn.max(t.speed);
            }
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
            assert!(ticks < 2000, "never arrived");
        }
        let t = &r.trains[i].train;
        assert_eq!(t.at_station, Some(at([11, 64, 40])));
        assert_eq!(t.speed, 0.0);
        let front = t.points[0].at(&r.net.graph);
        assert!(
            (front[0] - 10.5).abs() < 1e-6 && (front[2] - 40.5).abs() < 0.5,
            "stops within half a block: {front:?}"
        );
        // Facing south now: the pose turned a quarter.
        let (_, heading) = t.carriage_pose(&r.net.graph, 0);
        assert!(heading[2] > 0.99, "{heading:?}");
        assert!(top <= Pace::default().top + 1e-9);
        assert!(
            in_turn <= Pace::default().turn + Pace::default().acceleration + 1e-9,
            "slowed for the turn: {in_turn}"
        );
        // And back the other way: it backs out (its front still faces south).
        let west = r.station_index(at([-30, 64, 1])).unwrap();
        assert!(r.navigate(i, &[west]));
        assert!(r.trains[i].train.nav.as_ref().unwrap().behind);
        loop {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
            ticks += 1;
            assert!(ticks < 4000, "never came back");
        }
        let back = r.trains[i].train.points[1].at(&r.net.graph);
        assert!((back[0] + 29.5).abs() < 0.5, "{back:?}");
    }

    #[test]
    fn a_coupling_pulled_past_four_blocks_derails_the_train_moving_or_standing() {
        // `Train.tick`: `maxStress` starts from the couplings, `target - actual` of each.
        let two_carriages = || {
            let mut r = straight(30);
            r.ensure(std::iter::once((0, &Curves::default())));
            let i = assemble(&mut r, &[[12, 64, 0], [9, 64, 0]], [1.0, 0.0, 0.0]);
            let g = &r.net.graph;
            r.trains[i].train.manage(g);
            (r, i)
        };
        let (mut r, i) = two_carriages();
        let (_, _, rest) =
            r.trains[i]
                .train
                .travel(&r.net.graph, 0.0, &mut Control::Steer(0), false);
        assert!(rest <= 4.0, "{rest}");
        r.trains[i].train.spacing[0] += 5;
        let (_, _, stress) =
            r.trains[i]
                .train
                .travel(&r.net.graph, 0.0, &mut Control::Steer(0), false);
        assert!(
            (stress - rest - 4.5).abs() < 1e-6 || stress > 4.0,
            "{stress}"
        );
        // Moving, and standing with a carriage's actor holding it (`stalled`).
        r.trains[i].train.speed = 0.3;
        let mut events = Vec::new();
        r.tick(&mut events);
        assert!(r.trains[i].train.derailed && r.trains[i].train.speed == 0.0);
        assert_eq!(events.last().map(|e| e.run), Some(Run::Derailed));
        let told = crate::trains::Said::Bad("coupling_stress");
        assert_eq!(r.trains[i].train.status.take(), [told]);
        let (mut r, i) = two_carriages();
        r.trains[i].train.spacing[0] += 5;
        r.trains[i].train.stalled = true;
        r.tick(&mut events);
        assert!(r.trains[i].train.derailed);
    }

    #[test]
    fn a_train_with_fuel_runs_faster_and_burns_it_only_while_it_runs() {
        let mut r = Railway::default();
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 700, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_station(at([690, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[9, 64, 0]], [1.0, 0.0, 0.0]);
        let mut events = Vec::new();
        // Standing, it looks for none.
        r.trains[i].train.fuel.offered = 300;
        assert!(!r.trains[i].train.looks_for_fuel());
        r.tick(&mut events);
        let train = &r.trains[i].train;
        assert_eq!((train.fuel.left, train.fuel.look), (0, Refuelled::No));
        let Paces { plain, powered } = train.paces;
        assert_eq!(train.pace(), plain);

        assert!(r.navigate(i, &[0]));
        assert!(r.trains[i].train.looks_for_fuel());
        r.tick(&mut events);
        let train = &r.trains[i].train;
        assert_eq!((train.fuel.left, train.fuel.look), (300, Refuelled::Burnt));
        assert_eq!(train.pace(), powered);
        assert!(r.trains[i].motion(&r.net, 0, false, 0).powered);
        assert_eq!((powered.top, powered.turn), (2.0, 1.0));
        for left in (0..300).rev() {
            r.tick(&mut events);
            assert_eq!(r.trains[i].train.fuel.left, left);
            assert_eq!(r.trains[i].train.fuel.look, Refuelled::No);
            if left == 1 {
                assert!((r.trains[i].train.speed - powered.top).abs() < 1e-9);
            }
        }
        // The tick that burns the last of it has none left (`maxSpeed` after `burnFuel`): it
        // slows down to what any train runs at.
        r.tick(&mut events);
        assert_eq!(r.trains[i].train.fuel.look, Refuelled::Nothing);
        for _ in 0..85 {
            r.tick(&mut events);
        }
        assert!((r.trains[i].train.speed - plain.top).abs() < 1e-9);
    }

    #[test]
    fn a_driver_burns_fuel_with_the_keys_held() {
        let mut r = straight(200);
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[12, 64, 0]], [1.0, 0.0, 0.0]);
        let mut events = Vec::new();
        let hold = |throttle| {
            Some(Manual {
                throttle,
                steer: 0,
                inverted: false,
                car: 0,
            })
        };
        r.trains[i].train.fuel.left = 50;
        r.trains[i].train.manual = hold(1.0);
        r.tick(&mut events);
        assert_eq!(r.trains[i].train.fuel.left, 49);
        // Held by an actor too, as `control` runs before the train's tick.
        r.trains[i].train.stalled = true;
        r.tick(&mut events);
        assert_eq!(r.trains[i].train.fuel.left, 48);
        r.trains[i].train.stalled = false;
        // Let go, it coasts on none.
        r.trains[i].train.manual = hold(0.0);
        r.tick(&mut events);
        assert_eq!(r.trains[i].train.fuel.left, 48);
    }

    #[test]
    fn a_train_an_actor_holds_on_its_way_burns_on() {
        let mut r = straight(300);
        r.add_station(at([290, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[12, 64, 0]], [1.0, 0.0, 0.0]);
        let mut events = Vec::new();
        r.trains[i].train.fuel.left = 50;
        assert!(r.navigate(i, &[0]));
        r.tick(&mut events);
        r.trains[i].train.stalled = true;
        for left in [48, 47] {
            r.tick(&mut events);
            assert_eq!(r.trains[i].train.fuel.left, left);
        }
        let left = |r: &mut Railway, change: &dyn Fn(&mut Train)| {
            change(&mut r.trains[i].train);
            r.tick(&mut Vec::new());
            r.trains[i].train.fuel.left
        };
        // Also where it waits for a signal, but not at a station or where it has arrived.
        let nav = |t: &mut Train, f: &dyn Fn(&mut Nav)| f(t.nav.as_mut().unwrap());
        assert_eq!(left(&mut r, &|t| nav(t, &|n| n.signal = Some(0.1))), 46);
        assert_eq!(left(&mut r, &|t| nav(t, &|n| n.signal = Some(30.0))), 45);
        assert_eq!(left(&mut r, &|t| nav(t, &|n| n.signal = None)), 44);
        assert_eq!(left(&mut r, &|t| t.at_station = Some(at([9, 64, 1]))), 44);
        let away = |t: &mut Train| {
            t.at_station = None;
            nav(t, &|n| n.distance = -0.25);
        };
        assert_eq!(left(&mut r, &away), 44);
    }

    #[test]
    fn with_fuel_a_train_has_the_powered_pace_by_hand_and_in_a_curve() {
        for by_hand in [true, false] {
            let mut r = l_shape();
            r.add_station(at([11, 64, 40]));
            r.ensure(std::iter::once((0, &l_curves())));
            let i = assemble(&mut r, &[[-20, 64, 0]], [1.0, 0.0, 0.0]);
            r.paces.powered.acceleration = 0.4;
            let powered = r.paces.powered;
            r.trains[i].train.fuel.left = 5000;
            if by_hand {
                r.trains[i].train.manual = Some(Manual {
                    throttle: 1.0,
                    steer: -1,
                    inverted: false,
                    car: 0,
                });
            } else {
                assert!(r.navigate(i, &[0]));
            }
            let (mut top, mut first, mut turning) = (0.0f64, None, None);
            for _ in 0..45 {
                r.tick(&mut Vec::new());
                let t = &r.trains[i].train;
                first = first.or(Some(t.speed));
                top = top.max(t.speed);
                if r.net.graph.edges[t.points[0].edge].turn.is_some() {
                    turning = Some(t.speed);
                }
            }
            let share = if by_hand { powered.manual } else { 1.0 };
            assert_eq!(first, Some(powered.acceleration), "{by_hand}");
            assert!((top - powered.top * share).abs() < 1e-9, "{by_hand} {top}");
            assert_eq!(turning, Some(powered.turn), "{by_hand}");
        }
    }

    #[test]
    fn a_train_waiting_at_a_red_signal_burns_on_but_not_at_a_station_before_one() {
        let mut r = straight(300);
        r.add_signal(at([100, 64, 1]), SignalType::Entry, true);
        r.add_station(at([98, 64, 1]));
        r.add_station(at([280, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[12, 64, 0]], [1.0, 0.0, 0.0]);
        let to = |r: &mut Railway, x| {
            let s = r.station_index(at([x, 64, 1])).unwrap();
            assert!(r.navigate(i, &[s]));
        };
        let mut events = Vec::new();
        to(&mut r, 280);
        r.trains[i].train.fuel.left = 5000;
        for _ in 0..1000 {
            r.tick(&mut events);
        }
        let was = r.trains[i].train.fuel.left;
        assert!(r.trains[i].train.nav.as_ref().unwrap().ticks_waiting > 0);
        r.tick(&mut events);
        assert_eq!(r.trains[i].train.speed, 0.0);
        assert_eq!(r.trains[i].train.fuel.left, was - 1);
        r.trains[i].train.at_station = Some(at([98, 64, 1]));
        r.tick(&mut events);
        assert_eq!(r.trains[i].train.fuel.left, was - 1);
    }

    #[test]
    fn fuel_changes_the_acceleration_a_train_stops_with_too() {
        let mut r = straight(700);
        r.add_station(at([690, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[12, 64, 0]], [1.0, 0.0, 0.0]);
        r.paces.powered.acceleration = 4.0 * r.paces.plain.acceleration;
        let Paces { plain, powered } = r.paces;
        let mut events = Vec::new();
        assert!(r.navigate(i, &[0]));
        r.trains[i].train.fuel.offered = 2;
        // The item burns before the train speeds up, and its last tick runs at the plain pace.
        let mut speed = 0.0;
        for gain in [powered, powered, plain] {
            r.tick(&mut events);
            speed += gain.acceleration;
            assert!((r.trains[i].train.speed - speed).abs() < 1e-9, "{speed}");
        }
        // Halfway between where either pace starts to brake: with fuel it runs on, on the tick
        // that burns the last of it too (the way to stop is reckoned before).
        let between = (plain.braking(1.0) + powered.braking(1.0)) / 2.0;
        for (fuel, brakes) in [(5, false), (1, false), (0, true)] {
            let t = &mut r.trains[i].train;
            (t.fuel.left, t.speed) = (fuel, 1.0);
            t.nav.as_mut().unwrap().distance = between;
            r.tick(&mut events);
            assert_eq!(r.trains[i].train.speed < 1.0, brakes, "{fuel}");
        }
        // Coasting burns none and slows at the pace it has.
        r.trains[i].train.nav = None;
        for (fuel, pace) in [(5, powered), (0, plain)] {
            r.trains[i].train.fuel.left = fuel;
            r.trains[i].train.speed = 0.4;
            r.tick(&mut events);
            let t = &r.trains[i].train;
            assert_eq!(t.fuel.left, fuel);
            assert!((t.speed - (0.4 - pace.acceleration)).abs() < 1e-9);
        }
    }

    #[test]
    fn a_long_straight_run_reaches_top_speed() {
        let mut r = Railway::default();
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 500, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_station(at([410, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[9, 64, 0]], [1.0, 0.0, 0.0]);
        assert!(r.navigate(i, &[0]));
        let (mut events, mut ticks, mut top) = (Vec::new(), 0, 0.0f64);
        loop {
            r.tick(&mut events);
            ticks += 1;
            top = top.max(r.trains[i].train.speed);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
            assert!(ticks < 2000, "never arrived");
        }
        assert!(
            (top - Pace::default().top).abs() < 1e-9,
            "reaches 28 m/s: {top}"
        );
        // 187 ticks (131 blocks) to reach top speed, as long to brake, the rest at 1.4 a tick.
        assert!((440..520).contains(&ticks), "{ticks}");
        let front = r.trains[i].train.points[0].at(&r.net.graph);
        assert!((front[0] - 410.5).abs() < 0.5, "{front:?}");
    }

    /// The speed, the distance left and whether the front is on a curve, each tick of a scheduled
    /// trip to `to` at `percent`; it must arrive there.
    fn scheduled_trip(r: &mut Railway, i: usize, to: Place, percent: i32) -> Vec<(f64, f64, bool)> {
        use crate::schedule::{Entry, Instruction};
        r.stations.insert(to, "To".into());
        r.trains[i].schedule = Some(Schedule {
            entries: vec![
                Entry {
                    instruction: Instruction::Throttle(percent),
                    conditions: Vec::new(),
                },
                Entry::station("To", Vec::new()),
            ],
            cyclic: false,
            saved_progress: 0,
        });
        let (mut events, mut seen) = (Vec::new(), Vec::new());
        loop {
            r.tick(&mut events);
            let t = &r.trains[i].train;
            if let Some(nav) = &t.nav {
                let turn = r.net.graph.edges[t.points[0].edge].turn.is_some();
                seen.push((t.speed, nav.distance, turn));
            }
            if events.iter().any(|e| e.run == Run::Arrived) {
                assert_eq!(t.at_station, Some(to));
                assert_eq!(t.throttle, f64::from(percent as f32 / 100.0));
                return seen;
            }
            assert!(seen.len() < 4000, "never arrived");
        }
    }

    #[test]
    fn a_schedule_s_throttle_caps_the_speed_on_the_straight() {
        for percent in [20, 50, 100] {
            let mut r = straight(500);
            let to = at([410, 64, 1]);
            r.add_station(to);
            r.ensure(std::iter::once((0, &Curves::default())));
            let i = assemble(&mut r, &[[9, 64, 0]], [1.0, 0.0, 0.0]);
            let trip = scheduled_trip(&mut r, i, to, percent);
            let capped = Pace::default().top * r.trains[i].train.throttle;
            let top = trip.iter().fold(0.0f64, |m, t| m.max(t.0));
            assert!((top - capped).abs() < 1e-9, "{percent}%: {top}");
            let front = r.trains[i].train.points[0].at(&r.net.graph);
            assert!((front[0] - 410.5).abs() < 0.5, "{percent}%: {front:?}");
        }
    }

    #[test]
    fn the_throttle_does_not_scale_the_last_ten_blocks_approach() {
        // `Navigation.tick` takes the approach's speed from the full top speed: at 20% the train
        // holds its speed past the tenth block until it brakes, 5.2 blocks out.
        let mut r = straight(200);
        let to = at([150, 64, 1]);
        r.add_station(to);
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[9, 64, 0]], [1.0, 0.0, 0.0]);
        let trip = scheduled_trip(&mut r, i, to, 20);
        let capped = Pace::default().top * r.trains[i].train.throttle;
        let near: Vec<f64> = trip
            .iter()
            .filter(|t| (6.0..9.0).contains(&t.1))
            .map(|t| t.0)
            .collect();
        assert!(near.len() > 5);
        assert!(near.iter().all(|v| (v - capped).abs() < 1e-9), "{near:?}");
    }

    #[test]
    fn a_curve_takes_the_lower_of_the_throttle_and_the_turning_speed() {
        for percent in [20, 50, 80, 100] {
            let mut r = l_shape();
            for x in -240..-40 {
                r.set_track(at([x, 64, 0]), TrackShape::Xo);
            }
            let to = at([11, 64, 40]);
            r.add_station(to);
            let curves = l_curves();
            r.ensure(std::iter::once((0, &curves)));
            let i = assemble(&mut r, &[[-230, 64, 0]], [1.0, 0.0, 0.0]);
            let trip = scheduled_trip(&mut r, i, to, percent);
            let capped = Pace::default().top * r.trains[i].train.throttle;
            let top = |turn| {
                trip.iter()
                    .filter(|t| t.2 == turn)
                    .fold(0.0f64, |m, t| m.max(t.0))
            };
            assert!(top(false) <= capped + 1e-9, "{percent}%: {}", top(false));
            assert!(top(false) > 0.9 * capped.min(1.2), "{}", top(false));
            let turning = capped.min(Pace::default().turn);
            assert!(
                (top(true) - turning).abs() <= Pace::default().acceleration + 1e-9,
                "{percent}%: {}",
                top(true)
            );
        }
    }

    #[test]
    fn a_train_runs_over_a_portal_link_into_the_other_level_at_its_speed() {
        let mut r = portal_railway();
        let i = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].train.speed = 0.6;
        let mut events = Vec::new();
        let mut blocked = false;
        for _ in 0..25 {
            r.tick(&mut events);
            blocked |= events.iter().any(|e| e.run == Run::Blocked);
        }
        assert!(!blocked && !r.trains[i].train.derailed);
        // Coasting loses `Pace::default().acceleration` a tick: 25 ticks run 25 · 0.6 − 0.0075 · (1 + … + 25)
        // = 12.5625 blocks, the link with no length in between. The front wheel started at 31.5
        // and the portal is at 41; the back wheel two blocks behind it.
        let t = &r.trains[i].train;
        assert!((t.speed - 0.4125).abs() < 1e-9, "{}", t.speed);
        let g = &r.net.graph;
        let (front, back) = (t.points[0].at(g), t.points[1].at(g));
        assert_eq!(t.points[0].dim(g), 1);
        assert_eq!(t.points[1].dim(g), 1);
        assert!((front[0] - 103.0625).abs() < 1e-4, "{front:?}");
        assert!((back[0] - 101.0625).abs() < 1e-4, "{back:?}");
        assert_eq!((front[1], front[2]), (64.0, 0.5));
        assert_eq!(r.trains[i].level(&r.net), 1);
    }
}
