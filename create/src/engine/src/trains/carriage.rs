//! A train's carriages and their bogeys (`Carriage`, `CarriageBogey`, `AbstractBogeyBlock`): how the
//! wheel points move together (`Carriage.travel`) and where each carriage and bogey stands.

use super::dimensional::Dimensional;
use super::geometry::{distance, distance_between, mid, sub, unit};
use super::navigation::{Control, follow};
use super::train::Train;
use crate::bezier::Vec3;
use crate::graph::Graph;
use crate::track::TrackType;
use std::sync::Arc;

/// `StandardBogeyBlock.getWheelPointSpacing` (both sizes).
pub const WHEEL_SPACING: f64 = 2.0;

/// The smallest wheel radius or wheel point spacing another mod's bogey may have, in blocks: a
/// pixel.
pub const MIN_WHEEL_GEOMETRY: f64 = 1.0 / 16.0;

/// The largest wheel radius another mod's bogey may have, in blocks: a wheel 8 blocks across.
pub const MAX_WHEEL_RADIUS: f64 = 4.0;

/// The largest wheel point spacing another mod's bogey may have, in blocks.
pub const MAX_WHEEL_SPACING: f64 = 8.0;

/// `BogeySizes`: a bogey's size, by its block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BogeySize {
    #[default]
    Small,
    Large,
}

impl BogeySize {
    /// `StandardBogeyBlock.getWheelRadius`.
    pub const fn wheel_radius(self) -> f64 {
        match self {
            BogeySize::Small => 6.5 / 16.0,
            BogeySize::Large => 12.5 / 16.0,
        }
    }

    /// `BogeySize.nextBySize`: from the smallest up, and round.
    pub const fn next(self) -> Self {
        match self {
            BogeySize::Small => BogeySize::Large,
            BogeySize::Large => BogeySize::Small,
        }
    }
}

/// Whether `radius` and `spacing` (blocks) can be a bogey's wheel radius and wheel point
/// spacing: finite, at least [`MIN_WHEEL_GEOMETRY`] and no more than [`MAX_WHEEL_RADIUS`] and
/// [`MAX_WHEEL_SPACING`].
pub fn valid_geometry(radius: f64, spacing: f64) -> bool {
    radius.is_finite()
        && spacing.is_finite()
        && radius >= MIN_WHEEL_GEOMETRY
        && spacing >= MIN_WHEEL_GEOMETRY
        && radius <= MAX_WHEEL_RADIUS
        && spacing <= MAX_WHEEL_SPACING
}

/// A train's bogey (`CarriageBogey`): its size, its wheels' radius (`getWheelRadius`) and the
/// spacing of its two wheel points (`getWheelPointSpacing`), in blocks, and for another mod's
/// bogey what the glue keeps of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bogey {
    pub size: BogeySize,
    pub radius: f64,
    pub spacing: f64,
    pub addon: Option<Arc<AddonBogey>>,
    /// The track it runs on; none for `create:standard` alone, as Create's own do.
    pub runs_on: Option<Arc<RunsOn>>,
}

/// The track types of another mod's bogey: the one it runs on (`getTrackType`) and any others it
/// does too, where all the rest stop its train (`isOnIncompatibleTrack`), and those its train looks
/// for its way over (`getValidPathfindingTypes`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunsOn {
    pub track: TrackType,
    pub also: Vec<TrackType>,
    pub routes: Vec<TrackType>,
}

/// What a train keeps of another mod's bogey (`CarriageBogey.type` and `bogeyData`), opaque to
/// the engine but for whether its geometry is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddonBogey {
    /// The placed block (`CarriageBogey.type`): the carriage carries it, the train takes its
    /// geometry and it lands back when the train is taken apart.
    pub block: String,
    /// The style its `BogeyData` selects (`BogeyStyle`), kept as saved, registered or not.
    pub style: String,
    /// The placed block's state as assembled, as `/setblock` writes it.
    pub state: String,
    /// The glue's number for `state` on this side, none while this side can't name it.
    pub carried: Option<u32>,
    /// The state drawn for it (`BogeyStyle.getBlockForSize`): its style's block for its size,
    /// with the properties it shares with the placed state, or the placed state when its style
    /// is not registered or names the placed block.
    pub model: String,
    /// The glue's number for `model` on this side, none while this side can't name it.
    pub shown: Option<u32>,
    /// Its `BogeyData` compound, as the glue encodes it.
    pub data: Vec<u8>,
    /// Whether its block is registered with its geometry now: a train with a bogey whose block
    /// is not (its mod is gone) stands still.
    pub physical: bool,
}

impl Bogey {
    /// Create's small bogey.
    pub const SMALL: Bogey = Bogey::stock(BogeySize::Small);
    /// Create's large bogey.
    pub const LARGE: Bogey = Bogey::stock(BogeySize::Large);

    /// One of Create's own bogeys of `size`.
    pub const fn stock(size: BogeySize) -> Bogey {
        Bogey {
            size,
            radius: size.wheel_radius(),
            spacing: WHEEL_SPACING,
            addon: None,
            runs_on: None,
        }
    }

    /// This bogey running on `runs_on`.
    pub fn running_on(mut self, runs_on: RunsOn) -> Bogey {
        let standard =
            runs_on.track.is_none() && runs_on.also.is_empty() && runs_on.routes == [None];
        self.runs_on = (!standard).then(|| Arc::new(runs_on));
        self
    }

    /// Whether it runs on track of type `track`.
    fn takes(&self, track: &TrackType) -> bool {
        self.runs_on.as_ref().map_or(track.is_none(), |r| {
            r.track == *track || r.also.contains(track)
        })
    }

    /// The types of track its train looks for its way over.
    fn routes(&self) -> &[TrackType] {
        self.runs_on.as_ref().map_or(&[None], |r| &r.routes)
    }

    /// Another mod's bogey of `size` with wheels of `radius` and `spacing`, none when they can't
    /// be ([`valid_geometry`]). A bogey whose geometry is not known (`addon.physical` false)
    /// keeps the geometry it was saved with, or a stock one of its size when that is not valid.
    pub fn addon(size: BogeySize, radius: f64, spacing: f64, addon: AddonBogey) -> Option<Bogey> {
        if valid_geometry(radius, spacing) {
            Some(Bogey {
                size,
                radius,
                spacing,
                addon: Some(Arc::new(addon)),
                runs_on: None,
            })
        } else if !addon.physical {
            let stock = Bogey::stock(size);
            Some(Bogey {
                addon: Some(Arc::new(addon)),
                ..stock
            })
        } else {
            None
        }
    }

    /// Whether the train may move on it: false for another mod's bogey whose geometry is not
    /// known.
    pub fn physical(&self) -> bool {
        self.addon.as_ref().is_none_or(|a| a.physical)
    }

    /// Half its wheel point spacing: how far each wheel is from its anchor.
    pub fn half(&self) -> f64 {
        self.spacing / 2.0
    }
}

impl From<BogeySize> for Bogey {
    fn from(size: BogeySize) -> Bogey {
        Bogey::stock(size)
    }
}

/// A carriage (`Carriage`): its first bogey (by index into the train's bogeys), whether it
/// stands on a second one right behind it, and how far apart the two are (`bogeySpacing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CarriageShape {
    pub first: usize,
    pub two: bool,
    pub bogey_spacing: i32,
}

impl Train {
    /// Bogey `i`'s anchor (`getAnchorPosition`: between its wheels).
    pub fn anchor(&self, g: &Graph, i: usize) -> Vec3 {
        mid(self.wheel(g, 2 * i).at, self.wheel(g, 2 * i + 1).at)
    }

    /// Carriage `c`'s last bogey (`trailingBogey`).
    pub fn last_bogey(&self, c: usize) -> usize {
        let s = self.carriages[c];
        s.first + usize::from(s.two)
    }

    /// `Carriage.isOnIncompatibleTrack`: carriage `c`'s leading or trailing point is on a type of
    /// track its bogey there doesn't run on.
    pub(super) fn carriage_on_other_track(&self, g: &Graph, c: usize) -> bool {
        let (lead, trail) = self.ends(c);
        [(self.carriages[c].first, lead), (self.last_bogey(c), trail)]
            .into_iter()
            .any(|(b, p)| {
                let (Some(bogey), Some(point)) = (self.bogeys.get(b), self.points.get(p)) else {
                    return false;
                };
                g.edges
                    .get(point.edge)
                    .is_some_and(|e| !bogey.takes(&e.track))
            })
    }

    /// Whether the train, on the graph, stands on a type of track one of its bogeys doesn't run on.
    pub(super) fn on_other_track(&self, g: &Graph) -> bool {
        !self.off_track()
            && !self.immobile()
            && (0..self.carriages.len()).any(|c| self.carriage_on_other_track(g, c))
    }

    /// The types of track the train looks for its way over (`Navigation.search`): those every one of
    /// its bogeys does. None: it finds no way.
    pub fn routes(&self) -> Vec<TrackType> {
        let mut bogeys = self.bogeys.iter().map(Bogey::routes);
        let mut types = bogeys.next().unwrap_or(&[None]).to_vec();
        for routes in bogeys {
            types.retain(|t| routes.contains(t));
        }
        types
    }

    /// Carriage `c`'s leading and trailing points (`getLeadingPoint`, `getTrailingPoint`).
    pub(super) fn ends(&self, c: usize) -> (usize, usize) {
        (2 * self.carriages[c].first, 2 * self.last_bogey(c) + 1)
    }

    /// The pose of carriage `c` (`alignEntity`): its leading bogey's anchor (`positionAnchor`),
    /// and its front's direction from its rotation anchors (its two bogeys' anchors, or its one
    /// bogey's wheels).
    pub fn carriage_pose(&self, g: &Graph, c: usize) -> (Vec3, Vec3) {
        let s = self.carriages[c];
        let (a, b) = if s.two {
            (self.anchor(g, s.first), self.anchor(g, s.first + 1))
        } else {
            (
                self.wheel(g, 2 * s.first).at,
                self.wheel(g, 2 * s.first + 1).at,
            )
        };
        (self.anchor(g, s.first), unit(sub(a, b)))
    }

    /// Carriage `c`'s leading and trailing wheel points where they are
    /// (`getLeadingPoint`, `getTrailingPoint`).
    pub fn carriage_ends(&self, g: &Graph, c: usize) -> (Vec3, Vec3) {
        let s = self.carriages[c];
        let last = s.first + usize::from(s.two);
        (
            self.wheel(g, 2 * s.first).at,
            self.wheel(g, 2 * last + 1).at,
        )
    }

    /// Bogey `b`'s anchor and the way its wheels line up (front first).
    pub fn bogey_pose(&self, g: &Graph, b: usize) -> (Vec3, Vec3) {
        let (a, c) = (self.wheel(g, 2 * b).at, self.wheel(g, 2 * b + 1).at);
        (mid(a, c), unit(sub(a, c)))
    }

    /// The level bogey `b` is in (`CarriageBogey.getDimension`): none while its wheels are in
    /// two levels or one is on a portal link.
    pub fn bogey_dim(&self, g: &Graph, b: usize) -> Option<usize> {
        let (lead, trail) = (self.wheel(g, 2 * b), self.wheel(g, 2 * b + 1));
        (!lead.crossing && !trail.crossing && lead.dim == trail.dim).then_some(lead.dim)
    }

    /// `CarriageBogey.getStress`: its wheel spacing less how far apart the wheels are, none while
    /// the bogey is in no one level.
    fn bogey_stress(&self, g: &Graph, b: usize) -> f64 {
        if self.bogey_dim(g, b).is_none() {
            return 0.0;
        }
        let spacing = self.bogeys.get(b).map_or(WHEEL_SPACING, |k| k.spacing);
        spacing - distance_between(self.points[2 * b].at(g), self.points[2 * b + 1].at(g))
    }

    /// What `Train.tick` takes the carriage's `maxStress` from once it has moved: its bogey
    /// spacing less its anchors' distance when it is on two bogeys, and its bogeys' own stress.
    pub(super) fn carriage_stress(&self, g: &Graph, c: usize) -> f64 {
        let shape = self.carriages[c];
        let mut stress = self.bogey_stress(g, shape.first);
        if shape.two {
            stress = stress
                .max(f64::from(shape.bogey_spacing) - self.anchor_diff(g, c))
                .max(self.bogey_stress(g, shape.first + 1));
        }
        stress
    }

    /// The level both ends of carriage `c` are in (`collideWithOtherTrains`), if they are.
    pub(super) fn ends_dim(&self, g: &Graph, c: usize) -> Option<usize> {
        let (lead, trail) = self.ends(c);
        let dim = self.wheel(g, lead).dim;
        (dim == self.wheel(g, trail).dim).then_some(dim)
    }

    /// `Carriage.getAnchorDiff`: how far apart carriage `c`'s bogey anchors are, its bogey spacing
    /// while its ends are in two levels.
    pub(super) fn anchor_diff(&self, g: &Graph, c: usize) -> f64 {
        let s = self.carriages[c];
        let (mut total, mut entries) = (0.0, 0);
        if self.ends_dim(g, c).is_some() {
            for d in self.presence.get(c).into_iter().flatten() {
                if let (Some(a), Some(b)) = (d.leading_anchor(s.two), d.trailing_anchor(s.two)) {
                    total += distance(a, b);
                    entries += 1;
                }
            }
        }
        if entries == 0 {
            f64::from(s.bogey_spacing)
        } else {
            total / f64::from(entries)
        }
    }

    /// Carriage `c`'s travel (`Carriage.travel`): each wheel of each bogey (from the back when
    /// running backwards) moves what the one before it moved, corrected by its bogey's stress
    /// (`getStress`: wheel spacing less how far apart its wheels are) and the carriage's (bogey
    /// spacing less how far apart its anchors are), so the wheels and bogeys keep their
    /// distance; the front wheel the way of the carriage ahead (or the train's control), the
    /// back wheel the way of the carriage behind. The distance its last wheel moved.
    pub(super) fn carriage_travel(
        &mut self,
        g: &Graph,
        c: usize,
        distance: f64,
        ahead: Option<usize>,
        behind: Option<usize>,
        control: &mut Control,
    ) -> (f64, bool) {
        let shape = self.carriages[c];
        let mut blocked = false;
        let two = shape.two;
        let stress = if two {
            f64::from(shape.bogey_spacing) - self.anchor_diff(g, c)
        } else {
            0.0
        };
        let mut moved = distance;
        let from_back = distance < 0.0;
        let mut twice = false;
        let presence: &[Dimensional] = self.presence.get(c).map_or(&[][..], |v| v.as_slice());
        for first_bogey in [true, false] {
            if !first_bogey && !two {
                continue;
            }
            let actually_first = !two || (first_bogey ^ from_back);
            let b = if actually_first {
                shape.first
            } else {
                shape.first + 1
            };
            let bogey_correction = stress * if actually_first { 0.5 } else { -0.5 };
            let bogey_stress = self.bogey_stress(g, b);
            for first_wheel in [true, false] {
                let actually_first_wheel = first_wheel ^ from_back;
                let p = if actually_first_wheel {
                    2 * b
                } else {
                    2 * b + 1
                };
                let prev = if !actually_first_wheel {
                    Some(2 * b)
                } else if !actually_first && two {
                    Some(2 * shape.first + 1)
                } else {
                    None
                };
                let next = if actually_first_wheel {
                    Some(2 * b + 1)
                } else if actually_first && two {
                    Some(2 * (shape.first + 1))
                } else {
                    None
                };
                let correction = bogey_stress * if actually_first_wheel { 0.5 } else { -0.5 };
                let to_move = moved + correction + bogey_correction;
                let lead = if to_move > 0.0 {
                    prev.or(ahead)
                } else {
                    next.or(behind)
                };
                let target = lead.map(|k| {
                    if to_move > 0.0 {
                        self.points[k].edge
                    } else {
                        Graph::reverse(self.points[k].edge)
                    }
                });
                let point = &mut self.points[p];
                moved = point.travel_signed(
                    g,
                    to_move,
                    |from, cands| match target {
                        Some(t) => follow(g, t, cands),
                        None => control.select(g, from, cands, to_move < 0.0),
                    },
                    // A carriage in two levels may not go on over a second portal, but over the
                    // one it already crosses by (`Carriage.travel`'s portal listener).
                    |nodes| {
                        if presence
                            .iter()
                            .any(|d| d.pivot.is_some_and(|p| nodes.iter().any(|n| n.at == p.at)))
                        {
                            return false;
                        }
                        twice |= presence.len() > 1;
                        presence.len() > 1
                    },
                );
                blocked |= point.blocked;
            }
        }
        if twice {
            self.status.double_portal();
        }
        self.update_anchors(g, c);
        (moved, blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::{TrackShape, track_type};
    use crate::track_curves::Curves;
    use crate::trains::assembly::{AssemblyError, layout_spaced};
    use crate::trains::chunk_ahead;
    use crate::trains::motion::Motion;
    use crate::trains::railway::Railway;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, portal_railway, push, straight, structure,
        three_carriage_layout,
    };
    use crate::trains::train::Run;
    use std::collections::HashMap;

    /// No curves, for [`Railway::ensure`].
    fn none() -> std::iter::Once<(usize, &'static Curves)> {
        static NONE: std::sync::OnceLock<Curves> = std::sync::OnceLock::new();
        std::iter::once((0, NONE.get_or_init(Curves::default)))
    }

    #[test]
    fn carriages_follow_a_curve_without_drifting_apart() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        // Three carriages on the x straight, assembled toward -x from x = -10: front east.
        let train = Train::assembled(
            &r.net,
            0,
            [-10.0, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &three_carriage_layout(),
            &[Bogey::SMALL; 4],
        )
        .unwrap();
        let i = push(&mut r, train);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        let (mut worst_coupling, mut worst_bogey, mut worst_wheels) = (0.0f64, 0.0f64, 0.0f64);
        let mut most_on_curve = 0;
        for _ in 0..3000 {
            r.tick(&mut events);
            let t = &r.trains[i].train;
            let g = &r.net.graph;
            let d = |a: usize, b: usize| distance(t.anchor(g, a), t.anchor(g, b));
            // Straight-line distances, as Create measures them.
            worst_bogey = worst_bogey.max((d(0, 1) - 3.0).abs());
            worst_coupling = worst_coupling
                .max((d(1, 2) - 5.0).abs())
                .max((d(2, 3) - 5.0).abs());
            for b in 0..4 {
                let w = distance(t.points[2 * b].at(g), t.points[2 * b + 1].at(g));
                worst_wheels = worst_wheels.max((w - WHEEL_SPACING).abs());
            }
            most_on_curve = most_on_curve.max(
                t.points
                    .iter()
                    .filter(|p| g.edges[p.edge].turn.is_some())
                    .count(),
            );
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let t = &r.trains[i].train;
        assert_eq!(t.at_station, Some(at([11, 64, 40])), "arrived");
        assert!(
            most_on_curve >= 4,
            "it ran through the turn: {most_on_curve}"
        );
        assert!(
            worst_bogey < 0.15,
            "bogeys kept their spacing: {worst_bogey}"
        );
        assert!(
            worst_coupling < 0.25,
            "carriages kept theirs: {worst_coupling}"
        );
        assert!(worst_wheels < 0.05, "wheels kept theirs: {worst_wheels}");
        // All of it on the south straight now, every carriage facing south.
        let g = &r.net.graph;
        for c in 0..3 {
            let (at, front) = t.carriage_pose(g, c);
            assert!((at[0] - 10.5).abs() < 1e-6, "{at:?}");
            assert!(front[2] > 0.999, "{front:?}");
        }
        let d = |a: usize, b: usize| distance(t.anchor(g, a), t.anchor(g, b));
        assert!((d(0, 1) - 3.0).abs() < 0.05 && (d(2, 3) - 5.0).abs() < 0.05);
        // Each carriage and bogey is its own part for clients.
        let m = r.trains[i].motion(&r.net, 0, true, 0);
        assert_eq!((m.cars.len(), m.bogeys.len()), (3, 4));
        assert_eq!(Motion::decode(&m.encode()), Ok(m));
    }

    /// Another mod's large bogey with wheels `spacing` apart, `radius` round.
    fn addon(radius: f64, spacing: f64, physical: bool) -> Bogey {
        let record = AddonBogey {
            block: "mymod:wide_bogey".into(),
            style: "mymod:wide".into(),
            state: "mymod:wide_bogey[axis=x]".into(),
            carried: None,
            model: "mymod:wide_bogey[axis=x]".into(),
            shown: None,
            data: Vec::new(),
            physical,
        };
        Bogey::addon(BogeySize::Large, radius, spacing, record).unwrap()
    }

    #[test]
    fn a_bogey_s_geometry_is_finite_and_in_bounds() {
        assert!(valid_geometry(6.5 / 16.0, 2.0));
        assert!(valid_geometry(MIN_WHEEL_GEOMETRY, MIN_WHEEL_GEOMETRY));
        assert!(valid_geometry(MAX_WHEEL_RADIUS, MAX_WHEEL_SPACING));
        for (radius, spacing) in [
            (0.0, 2.0),
            (-1.0, 2.0),
            (0.5, 0.0),
            (0.5, -3.0),
            (1.0e-3, 2.0),
            (f64::NAN, 2.0),
            (0.5, f64::INFINITY),
            (MAX_WHEEL_RADIUS * 2.0, 2.0),
            (0.5, MAX_WHEEL_SPACING + 0.01),
        ] {
            assert!(!valid_geometry(radius, spacing), "{radius} {spacing}");
        }
        let record = |physical| AddonBogey {
            block: "mymod:b".into(),
            style: "mymod:s".into(),
            state: "mymod:b".into(),
            carried: None,
            model: "mymod:b".into(),
            shown: None,
            data: Vec::new(),
            physical,
        };
        assert!(Bogey::addon(BogeySize::Small, f64::NAN, 2.0, record(true)).is_none());
        // One whose block is gone keeps a stock geometry of its size in place of a bad one.
        let gone = Bogey::addon(BogeySize::Small, f64::NAN, 2.0, record(false)).unwrap();
        assert_eq!((gone.radius, gone.spacing), (6.5 / 16.0, WHEEL_SPACING));
        assert!(!gone.physical() && Bogey::SMALL.physical() && addon(1.0, 3.0, true).physical());
        assert_eq!(Bogey::from(BogeySize::Large), Bogey::LARGE);
    }

    #[test]
    fn bogeys_of_mixed_wheel_spacings_assemble_and_keep_their_own_on_a_curve() {
        let spacings = [2.0, 3.0, 1.0, 2.5];
        let structures = |i| match i {
            0 => structure(6, &[0, 3], true),
            2 => structure(3, &[8], false),
            _ => structure(2, &[13], false),
        };
        let l = layout_spaced(&[0, 3, 8, 13], &spacings, structures).unwrap();
        assert_eq!(l.offsets, [-0.5, 1.5, 2.0, 5.0, 8.0, 9.0, 12.25, 14.75]);
        // Wheels that would meet the next bogey's are too close, as well as bogeys closer than 3.
        let any = |_: usize| structure(5, &[], true);
        assert_eq!(
            layout_spaced(&[0, 3], &[2.0, 6.0], any),
            Err(AssemblyError::BogeysTooClose(1, 2))
        );
        assert!(layout_spaced(&[0, 4], &[3.0, 3.0], any).is_ok());

        let bogeys = [
            Bogey::SMALL,
            addon(0.75, 3.0, true),
            addon(0.25, 1.0, true),
            addon(1.0, 2.5, true),
        ];
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let train =
            Train::assembled(&r.net, 0, [-10.0, 64.0, 0.5], [-1.0, 0.0, 0.0], &l, &bogeys).unwrap();
        // Each bogey's wheels its own spacing apart, its anchor where its block was.
        let g = &r.net.graph;
        for (b, s) in spacings.iter().enumerate() {
            let w = distance(train.points[2 * b].at(g), train.points[2 * b + 1].at(g));
            assert!((w - s).abs() < 1.0e-9, "{b}: {w}");
        }
        let anchors: Vec<f64> = (0..4).map(|b| train.anchor(g, b)[0]).collect();
        assert_eq!(anchors, [-10.5, -13.5, -18.5, -23.5]);
        let i = push(&mut r, train);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        let mut worst = [0.0f64; 4];
        for _ in 0..3000 {
            r.tick(&mut events);
            let t = &r.trains[i].train;
            let g = &r.net.graph;
            for (b, s) in spacings.iter().enumerate() {
                let w = distance(t.points[2 * b].at(g), t.points[2 * b + 1].at(g));
                worst[b] = worst[b].max((w - s).abs());
            }
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let t = &r.trains[i].train;
        assert_eq!(t.at_station, Some(at([11, 64, 40])), "arrived");
        assert!(!t.derailed);
        assert!(
            worst.iter().all(|w| *w < 0.05),
            "wheels kept theirs: {worst:?}"
        );
        // Clients are told each bogey's own wheels.
        let m = r.trains[i].motion(&r.net, 0, true, 0);
        let told: Vec<(f32, f32)> = m.kinds.iter().map(|k| (k.radius, k.spacing)).collect();
        assert_eq!(
            told,
            [(6.5 / 16.0, 2.0), (0.75, 3.0), (0.25, 1.0), (1.0, 2.5)]
        );
        // The leading bogey's block is its carriage's origin, the trailing one's cell as far
        // behind it as their blocks stand.
        let heading = r.trains[i].heading;
        let first = r.trains[i].train.carriages[0];
        assert_eq!(m.kinds[0].cell, [0; 3]);
        assert_eq!(
            m.kinds[1].cell,
            [
                -heading[0] * first.bogey_spacing,
                0,
                -heading[1] * first.bogey_spacing
            ]
        );
        assert!(m.kinds[2..].iter().all(|k| k.cell == [0; 3]));
        assert_eq!(Motion::decode(&m.encode()), Ok(m));
    }

    #[test]
    fn a_train_on_a_bogey_of_unknown_geometry_stands_and_stays_together() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let l = crate::trains::test_support::three_carriage_layout();
        let bogeys = [
            Bogey::SMALL,
            addon(0.75, 2.0, false),
            Bogey::SMALL,
            Bogey::SMALL,
        ];
        let train =
            Train::assembled(&r.net, 0, [-10.0, 64.0, 0.5], [-1.0, 0.0, 0.0], &l, &bogeys).unwrap();
        let i = push(&mut r, train);
        let kept = r.trains[i].train.points.clone();
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        r.trains[i].train.speed = 0.5;
        let mut events = Vec::new();
        for _ in 0..40 {
            r.tick(&mut events);
        }
        let t = &r.trains[i].train;
        assert!(t.immobile());
        assert_eq!(t.points, kept, "it stands");
        assert_eq!((t.speed, t.running_speed()), (0.0, 0.0));
        assert!(!t.can_disassemble(&r.net.graph, r.trains[i].heading));
        let m = r.trains[i].motion(&r.net, 0, false, 0);
        let steps = m.cars[0].unwrap().pose.steps;
        assert!(steps.iter().all(|s| s.by == [0.0; 3]));
    }

    /// `Train.tick`: `carriageWaitingForChunks` takes the distance, not the speed.
    #[test]
    fn a_train_waiting_for_chunks_stands_and_keeps_its_speed() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        assert!(r.ensure(std::iter::once((0, &l_curves()))));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        for _ in 0..30 {
            r.tick(&mut events);
        }
        let points = r.trains[i].train.points.clone();
        let left = r.trains[i].train.nav.as_ref().unwrap().distance;
        let m = r.trains[i].motion(&r.net, 30, false, 0);
        r.trains[i].sent(30, &m);
        r.trains[i].train.waiting = true;
        events.clear();
        for _ in 0..20 {
            r.tick(&mut events);
        }
        let t = &r.trains[i].train;
        assert_eq!(t.points, points, "it stands");
        assert_eq!(t.nav.as_ref().unwrap().distance, left);
        assert!(t.speed > 0.2, "{}", t.speed);
        // Its clients hear that it stands, and at once when it goes on.
        assert!(r.trains[i].due(&r.net, 31, &events[0]));
        let m = r.trains[i].motion(&r.net, 31, false, 0);
        let steps = m.cars[0].unwrap().pose.steps;
        assert!(steps.iter().all(|s| s.by == [0.0; 3]));
        r.trains[i].sent(31, &m);
        assert!(!r.trains[i].due(&r.net, 32, &events[0]), "told once");
        r.trains[i].train.waiting = false;
        events.clear();
        r.tick(&mut events);
        assert!(r.trains[i].due(&r.net, 32, &events[0]));
        assert_ne!(r.trains[i].train.points, points, "it goes on");
    }

    #[test]
    fn the_chunk_a_ridden_carriage_waits_for_is_16_blocks_on() {
        let (stands, anchor) = ([10.0, 64.0, 0.0], [11.0, 64.0, 0.0]);
        assert_eq!(chunk_ahead(stands, anchor, stands), Some([27.0, 64.0, 0.0]));
        assert_eq!(chunk_ahead(anchor, anchor, stands), Some(anchor));
        assert_eq!(chunk_ahead(stands, anchor, [43.0, 64.0, 0.0]), None);
    }

    #[test]
    fn a_bogey_over_a_portal_is_in_no_level_and_is_not_stressed() {
        let mut r = portal_railway();
        let i = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        let mut t = r.trains[i].train.clone();
        let g = &r.net.graph;
        // The front wheel 1 block into level 1, the back wheel 1 block short of the portal.
        t.travel(g, 10.5, &mut Control::Steer(0), false);
        assert_eq!((t.points[0].dim(g), t.points[1].dim(g)), (1, 0));
        assert_eq!(t.bogey_dim(g, 0), None);
        assert_eq!(t.bogey_stress(g, 0), 0.0);
        let (front, back) = (t.points[0].at(g), t.points[1].at(g));
        assert!((front[0] - 101.0).abs() < 1e-4 && (back[0] - 40.0).abs() < 1e-4);
        // Both wheels keep moving what the train does, with no correction for their distance.
        let (moved, blocked, stress) = t.travel(g, 0.5, &mut Control::Steer(0), false);
        assert_eq!((moved, blocked, stress), (0.5, false, 0.0));
        let (front, back) = (t.points[0].at(g), t.points[1].at(g));
        assert!((front[0] - 101.5).abs() < 1e-4 && (back[0] - 40.5).abs() < 1e-4);
        // Its level is the first wheel's, not the middle of two levels.
        r.trains[i].train = t;
        assert_eq!(r.trains[i].level(&r.net), 1);
    }

    /// A straight of 100 along x, laid from `material` from x 48 to 63, with stations by x 30 and
    /// 90, in a game that has the material as narrow track.
    fn narrow_stretch(material: &str) -> Railway {
        let mut r = straight(100);
        r.set_materials(HashMap::from([(
            "mymod:thin".into(),
            track_type("mymod:narrow"),
        )]));
        for x in 48..64 {
            r.lay_track(at([x, 64, 0]), TrackShape::Xo, Some(material.into()));
        }
        r.add_station(at([30, 64, 1]));
        r.add_station(at([90, 64, 1]));
        r.ensure(none());
        r
    }

    fn running_on(track: &str, routes: &[&str]) -> RunsOn {
        RunsOn {
            track: track_type(track),
            also: Vec::new(),
            routes: routes.iter().map(|id| track_type(id)).collect(),
        }
    }

    const STANDARD: &str = crate::track::STANDARD_TRACK_TYPE;
    const NARROW: &str = "mymod:narrow";

    #[test]
    fn a_train_finds_its_way_only_over_the_track_every_bogey_takes() {
        // Its bogeys' routes, and whether it gets over the narrow stretch.
        let cases: [(&[&[&str]], bool); 6] = [
            (&[&[STANDARD]], false),
            (&[&[NARROW]], false),
            (&[&[STANDARD, NARROW]], true),
            (&[&[STANDARD, NARROW], &[NARROW, STANDARD]], true),
            (&[&[STANDARD, NARROW], &[STANDARD]], false),
            (&[&[]], false),
        ];
        for (routes, goes) in cases {
            let mut r = narrow_stretch("mymod:thin");
            let under: Vec<_> = (0..routes.len() as i32)
                .map(|i| [20 - 5 * i, 64, 0])
                .collect();
            let i = assemble(&mut r, &under, [1.0, 0.0, 0.0]);
            for (b, routes) in r.trains[i].train.bogeys.iter_mut().zip(routes) {
                *b = b.clone().running_on(running_on(STANDARD, routes));
            }
            let far = r.station_index(at([90, 64, 1])).unwrap();
            assert_eq!(r.navigate(i, &[far]), goes, "{routes:?}");
        }
        // Track of a material this game doesn't have is Create's own.
        let mut r = narrow_stretch("mymod:gone");
        let i = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let far = r.station_index(at([90, 64, 1])).unwrap();
        assert!(r.navigate(i, &[far]));
        // It is what it was again once the game has it.
        r.set_materials(HashMap::from([(
            "mymod:gone".into(),
            track_type("mymod:narrow"),
        )]));
        r.trains[i].train.nav = None;
        assert!(r.ensure(none()));
        assert!(!r.navigate(i, &[far]));
    }

    /// `findNearestApproachable` searches as `findPathTo` does.
    #[test]
    fn a_driver_is_offered_no_station_over_track_its_train_takes_no_way_over() {
        let mut r = narrow_stretch("mymod:thin");
        r.add_station(at([62, 64, 1]));
        r.ensure(none());
        let i = assemble(&mut r, &[[44, 64, 0]], [1.0, 0.0, 0.0]);
        assert_eq!(r.nearest_approachable(i, true), None);
        let bogey = &mut r.trains[i].train.bogeys[0];
        *bogey = bogey
            .clone()
            .running_on(running_on(STANDARD, &[STANDARD, NARROW]));
        let near = r.station_index(at([62, 64, 1]));
        assert!(near.is_some());
        assert_eq!(r.nearest_approachable(i, true), near);
    }

    #[test]
    fn every_carriage_s_bogeys_are_asked_and_track_laid_anew_changes_its_type() {
        let mut r = narrow_stretch("mymod:thin");
        let i = assemble(&mut r, &[[72, 64, 0], [56, 64, 0]], [1.0, 0.0, 0.0]);
        assert_eq!(r.trains[i].train.carriages.len(), 2);
        assert!(!r.trains[i].train.carriage_on_other_track(&r.net.graph, 0));
        assert!(r.trains[i].train.on_other_track(&r.net.graph));
        // The same shape, of Create's own material.
        for x in 48..64 {
            r.lay_track(at([x, 64, 0]), TrackShape::Xo, None);
        }
        r.ensure(none());
        assert!(!r.trains[i].train.on_other_track(&r.net.graph));
        // Track that is gone leaves no material behind.
        r.lay_track(at([99, 64, 0]), TrackShape::Xo, Some("mymod:thin".into()));
        r.remove(at([99, 64, 0]));
        assert!(r.track_materials().is_empty());
    }

    #[test]
    fn a_train_stops_where_its_bogey_doesn_t_run() {
        let mut r = narrow_stretch("mymod:thin");
        let i = assemble(&mut r, &[[40, 64, 0]], [1.0, 0.0, 0.0]);
        // It looks for its way over both, but runs on Create's alone.
        let bogey = &mut r.trains[i].train.bogeys[0];
        *bogey = bogey
            .clone()
            .running_on(running_on(STANDARD, &[STANDARD, NARROW]));
        let far = r.station_index(at([90, 64, 1])).unwrap();
        assert!(r.navigate(i, &[far]));
        let mut blocked = 0;
        for _ in 0..400 {
            let mut events = Vec::new();
            r.tick(&mut events);
            blocked += events.iter().filter(|e| e.run == Run::Blocked).count();
        }
        let t = &r.trains[i].train;
        assert_eq!(blocked, 1);
        assert!(t.nav.is_none() && t.speed == 0.0 && !t.derailed);
        // Its leading point is over the edge of the narrow track, at x 48.
        let front = t.wheel(&r.net.graph, 0).at[0];
        assert!((48.0..49.5).contains(&front), "{front}");
        assert!(t.on_other_track(&r.net.graph));
        // Standing there it takes a way again, and loses it in the same tick.
        assert!(r.navigate(i, &[far]));
        r.trains[i].train.waiting = true;
        let mut events = Vec::new();
        r.tick(&mut events);
        assert!(events.iter().any(|e| e.run == Run::Blocked), "{events:?}");
        assert!(r.trains[i].train.nav.is_none());
        // By hand it creeps, stopped after each tick, further on or back to its own track.
        let id = r.trains[i].id;
        r.trains[i].train.waiting = false;
        let creep = |r: &mut Railway, throttle, ticks| {
            let from = r.trains[i].train.wheel(&r.net.graph, 0).at[0];
            let manual = super::super::controls::Manual {
                throttle,
                ..Default::default()
            };
            r.drive(id, manual).unwrap();
            for _ in 0..ticks {
                r.tick(&mut Vec::new());
            }
            r.trains[i].train.wheel(&r.net.graph, 0).at[0] - from
        };
        let on = creep(&mut r, 1.0, 40);
        assert!(on > 0.1 && on < 0.5, "{on}");
        assert!(creep(&mut r, -1.0, 120) < -2.0);
        assert!(!r.trains[i].train.on_other_track(&r.net.graph));
        // It drives on it again, to the same edge.
        let mut ticks = 0;
        while !r.trains[i].train.on_other_track(&r.net.graph) && ticks < 200 {
            creep(&mut r, 1.0, 1);
            ticks += 1;
        }
        assert_eq!(r.trains[i].train.speed, 0.0);
        assert!(r.trains[i].train.on_other_track(&r.net.graph));
        r.trains[i].train.manual = None;
        // A bogey for the narrow track stands well there.
        let t = &mut r.trains[i].train;
        t.bogeys[0] = t.bogeys[0]
            .clone()
            .running_on(running_on(NARROW, &[NARROW]));
        assert!(t.on_other_track(&r.net.graph), "its back is on Create's");
        let i = assemble(&mut r, &[[56, 64, 0]], [1.0, 0.0, 0.0]);
        let t = &mut r.trains[i].train;
        assert!(t.on_other_track(&r.net.graph), "Create's own bogey");
        t.bogeys[0] = t.bogeys[0]
            .clone()
            .running_on(running_on(NARROW, &[NARROW]));
        assert!(!t.on_other_track(&r.net.graph));
    }

    /// `isOnIncompatibleTrack` overridden, as a bogey for several types does.
    #[test]
    fn a_bogey_of_several_track_types_runs_over_each_and_stops_on_others() {
        let mut r = narrow_stretch("mymod:thin");
        for x in 70..=74 {
            r.lay_track(at([x, 64, 0]), TrackShape::Xo, Some("mymod:rack".into()));
        }
        r.set_materials(HashMap::from([
            ("mymod:thin".into(), track_type(NARROW)),
            ("mymod:rack".into(), track_type("mymod:rack")),
        ]));
        r.ensure(none());
        let i = assemble(&mut r, &[[20, 64, 0], [15, 64, 0]], [1.0, 0.0, 0.0]);
        let both = |also: &[&str]| RunsOn {
            also: also.iter().map(|id| track_type(id)).collect(),
            ..running_on(STANDARD, &[STANDARD, NARROW, "mymod:rack"])
        };
        for bogey in &mut r.trains[i].train.bogeys {
            *bogey = bogey.clone().running_on(both(&[NARROW]));
        }
        let far = r.station_index(at([90, 64, 1])).unwrap();
        assert!(r.navigate(i, &[far]));
        let mut runs = Vec::new();
        for _ in 0..1000 {
            let mut events = Vec::new();
            r.tick(&mut events);
            runs.extend(events.iter().map(|e| e.run));
        }
        // Over the narrow stretch, to the edge of the rack track it doesn't run on.
        assert!(runs.contains(&Run::Blocked) && !runs.contains(&Run::Arrived));
        let front = r.trains[i].train.wheel(&r.net.graph, 0).at[0];
        assert!((70.0..71.5).contains(&front), "{front}");
        // With that type too it gets there. Its other bogey is asked as well.
        let take = |r: &mut Railway, b: usize| {
            let bogey = &mut r.trains[i].train.bogeys[b];
            *bogey = bogey.clone().running_on(both(&[NARROW, "mymod:rack"]));
            assert!(r.navigate(i, &[far]));
            let mut runs = Vec::new();
            for _ in 0..1000 {
                let mut events = Vec::new();
                r.tick(&mut events);
                runs.extend(events.iter().map(|e| e.run));
            }
            (runs.contains(&Run::Blocked), runs.contains(&Run::Arrived))
        };
        assert_eq!(take(&mut r, 0), (true, false));
        assert_eq!(take(&mut r, 1), (false, true));
        // Create's own type is one it may lack.
        let bogey = Bogey::SMALL.running_on(running_on(NARROW, &[NARROW]));
        assert!(!bogey.takes(&None) && bogey.takes(&track_type(NARROW)));
        // Create's own bogey with nothing more is as it was; with another type it isn't.
        assert!(
            Bogey::SMALL
                .running_on(running_on(STANDARD, &[STANDARD]))
                .runs_on
                .is_none()
        );
        let more = RunsOn {
            also: vec![track_type(NARROW)],
            ..running_on(STANDARD, &[STANDARD])
        };
        assert!(Bogey::SMALL.running_on(more).takes(&track_type(NARROW)));
    }
}
