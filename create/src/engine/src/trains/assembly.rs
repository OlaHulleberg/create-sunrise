//! Assembling a train at a station (`StationBlockEntity.assemble`, `AssemblyException`,
//! `CarriageContraption.assemble`).

use super::carriage::{Bogey, CarriageShape, WHEEL_SPACING};
use super::train::{Paces, Train};
use crate::bezier::Vec3;
use crate::config::Server;
use crate::network::Network;

/// The highest `maxBogeyCount` can be set to.
pub const MOST_BOGEYS: usize = 200;

/// `maxAssemblyLength`: how long a station's track may be, and how far off a train looks for others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AssemblyLength(pub i32);

impl Default for AssemblyLength {
    fn default() -> AssemblyLength {
        AssemblyLength(Server::default().max_assembly_length)
    }
}

/// Why a station can't assemble a train (`AssemblyException`), by Create's message key
/// (`create.train_assembly.<key>`) and its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssemblyError {
    FrontmostBogeyAtStation,
    BogeysTooClose(usize, usize),
    NothingAttached(usize),
    TooManyBogeys(usize),
    SidewaysControls,
    NotConnectedInOrder,
    NoControls,
    SingleBogeyCarriage,
    NoBogeys,
}

impl AssemblyError {
    pub fn key(self) -> &'static str {
        match self {
            AssemblyError::FrontmostBogeyAtStation => "frontmost_bogey_at_station",
            AssemblyError::BogeysTooClose(..) => "bogeys_too_close",
            AssemblyError::NothingAttached(_) => "nothing_attached",
            AssemblyError::TooManyBogeys(_) => "too_many_bogeys",
            AssemblyError::SidewaysControls => "sideways_controls",
            AssemblyError::NotConnectedInOrder => "not_connected_in_order",
            AssemblyError::NoControls => "no_controls",
            AssemblyError::SingleBogeyCarriage => "single_bogey_carriage",
            AssemblyError::NoBogeys => "no_bogeys",
        }
    }

    /// The message's arguments.
    pub fn args(self) -> Vec<String> {
        match self {
            AssemblyError::BogeysTooClose(a, b) => vec![a.to_string(), b.to_string()],
            AssemblyError::NothingAttached(n) | AssemblyError::TooManyBogeys(n) => {
                vec![n.to_string()]
            }
            _ => Vec::new(),
        }
    }

    /// Whether the station names the carriage refused (`exception(e, contraptions.size() + 1)`).
    pub fn names_carriage(self) -> bool {
        matches!(
            self,
            AssemblyError::TooManyBogeys(_)
                | AssemblyError::SidewaysControls
                | AssemblyError::NotConnectedInOrder
                | AssemblyError::SingleBogeyCarriage
        )
    }
}

/// What a carriage's structure holds (`CarriageContraption.assemble` from one bogey): how many
/// blocks, the bogeys in it (their places along the station's track), and its train controls
/// facing the assembly direction (forward), against it (backward) or across (sideways).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Structure {
    pub blocks: usize,
    pub bogeys: Vec<i32>,
    pub forward: bool,
    pub backward: bool,
    pub sideways: bool,
    /// Its bogey can't carry a carriage alone (`allowsSingleBogeyCarriage`).
    pub needs_two: bool,
}

/// A train's layout as a station assembles it (`StationBlockEntity.assemble`): its carriages,
/// the spacing between them, where each wheel point goes (blocks from the end of the station's
/// track toward the assembly direction), and whether it can be driven both ways.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub carriages: Vec<CarriageShape>,
    pub spacing: Vec<i32>,
    pub offsets: Vec<f64>,
    pub double_ended: bool,
}

/// `StationBlockEntity.assemble`'s rules over the bogeys found along the station's track
/// (`refreshAssemblyInfo`: their places, 0 the block next to the station's, nearest first),
/// with `structure(i)` gathering what bogey `i` carries: the frontmost bogey stands at the
/// station, bogeys are at least 3 apart, a carriage holds more than its bogey, one or two bogeys
/// (the second the next one along), no controls sideways, and some controls face forward. Every
/// bogey is one of Create's, its wheel points [`WHEEL_SPACING`] apart ([`layout_spaced`]).
pub fn layout(
    bogeys: &[i32],
    structure: impl FnMut(usize) -> Structure,
) -> Result<Layout, AssemblyError> {
    layout_spaced(bogeys, &[], structure)
}

/// [`layout`] for bogeys whose wheel points are `spacings[i]` apart (`getWheelPointSpacing`;
/// [`WHEEL_SPACING`] for one past its end): each bogey's wheels half that before and behind the
/// middle of its block. Bogeys whose wheels would meet or pass the next bogey's are too close too,
/// beyond Create, whose bogeys' wheels never reach so far.
pub fn layout_spaced(
    bogeys: &[i32],
    spacings: &[f64],
    mut structure: impl FnMut(usize) -> Structure,
) -> Result<Layout, AssemblyError> {
    if bogeys.first() != Some(&0) {
        return Err(AssemblyError::FrontmostBogeyAtStation);
    }
    let spacing_of = |i: usize| spacings.get(i).copied().unwrap_or(WHEEL_SPACING);
    let mut offsets: Vec<f64> = Vec::with_capacity(bogeys.len() * 2);
    let mut previous = -100;
    for (i, &loc) in bogeys.iter().enumerate() {
        let half = spacing_of(i) / 2.0;
        let front = f64::from(loc) + 0.5 - half;
        if loc - previous < 3 || offsets.last().is_some_and(|&back| front <= back) {
            return Err(AssemblyError::BogeysTooClose(i, i + 1));
        }
        offsets.push(front);
        offsets.push(f64::from(loc) + 0.5 + half);
        previous = loc;
    }
    if offsets.is_empty() {
        return Err(AssemblyError::NoBogeys);
    }
    let mut carriages = Vec::new();
    let mut spacing = Vec::new();
    let (mut forward, mut backward) = (false, false);
    let mut i = 0;
    while i < bogeys.len() {
        if i > 0 {
            spacing.push(bogeys[i] - bogeys[i - 1]);
        }
        let s = structure(i);
        let count = s.bogeys.len().max(1);
        if s.blocks <= 1 {
            return Err(AssemblyError::NothingAttached(i + 1));
        }
        if count > 2 {
            return Err(AssemblyError::TooManyBogeys(count));
        }
        if s.sideways {
            return Err(AssemblyError::SidewaysControls);
        }
        forward |= s.forward;
        backward |= s.backward;
        let second = s.bogeys.iter().copied().find(|&b| b != bogeys[i]);
        let shape = match second {
            Some(b) => {
                if i == bogeys.len() - 1 || b != bogeys[i + 1] {
                    return Err(AssemblyError::NotConnectedInOrder);
                }
                let shape = CarriageShape {
                    first: i,
                    two: true,
                    bogey_spacing: bogeys[i + 1] - bogeys[i],
                };
                i += 1;
                shape
            }
            None if s.needs_two => return Err(AssemblyError::SingleBogeyCarriage),
            None => CarriageShape {
                first: i,
                two: false,
                bogey_spacing: 0,
            },
        };
        carriages.push(shape);
        i += 1;
    }
    if !forward {
        return Err(AssemblyError::NoControls);
    }
    Ok(Layout {
        carriages,
        spacing,
        offsets,
        double_ended: backward,
    })
}

impl Train {
    /// A train of `layout` assembled at a station whose track ends at `origin` (the end of the
    /// station's track block toward `direction`, the assembly direction, a unit along x or z):
    /// each wheel point its offset along `direction` from there, facing back toward the station
    /// (its front). None when a point would be off the track.
    pub fn assembled(
        net: &Network,
        dim: usize,
        origin: Vec3,
        direction: Vec3,
        layout: &Layout,
        bogeys: &[Bogey],
    ) -> Option<Train> {
        if bogeys.len() * 2 != layout.offsets.len() {
            return None;
        }
        let back = [-direction[0], -direction[1], -direction[2]];
        let mut points = Vec::with_capacity(layout.offsets.len());
        for &o in &layout.offsets {
            let at = [
                origin[0] + direction[0] * o,
                origin[1] + direction[1] * o,
                origin[2] + direction[2] * o,
            ];
            points.push(net.locate(dim, at, back)?);
        }
        let mut t = Train {
            paces: Paces::default(),
            points,
            bogeys: bogeys.to_vec(),
            carriages: layout.carriages.clone(),
            spacing: layout.spacing.clone(),
            double_ended: layout.double_ended,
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
            fuel: Default::default(),
            backwards: false,
            ran_red: false,
            presence: Vec::new(),
        };
        t.remember(net);
        t.manage(&net.graph);
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track_curves::Curves;
    use crate::trains::geometry::distance;
    use crate::trains::test_support::{straight, structure, three_carriage_layout};

    #[test]
    fn a_station_assembles_carriages_by_create_s_rules() {
        // The frontmost bogey stands right beside the station's track block; bogeys at least
        // three apart.
        let any = |_: usize| structure(5, &[], true);
        assert_eq!(
            layout(&[1, 5], any),
            Err(AssemblyError::FrontmostBogeyAtStation)
        );
        assert_eq!(
            layout(&[], any),
            Err(AssemblyError::FrontmostBogeyAtStation)
        );
        assert_eq!(
            layout(&[0, 2], any),
            Err(AssemblyError::BogeysTooClose(1, 2))
        );
        // A bogey alone is nothing attached; three bogeys in one structure are too many; the
        // second must be the next bogey; controls across the track are refused; some must face
        // the way it was assembled.
        assert_eq!(
            layout(&[0], |_| structure(1, &[0], true)),
            Err(AssemblyError::NothingAttached(1))
        );
        assert_eq!(
            layout(&[0, 3, 6], |_| structure(9, &[0, 3, 6], true)),
            Err(AssemblyError::TooManyBogeys(3))
        );
        assert_eq!(
            layout(&[0, 3, 6], |_| structure(9, &[0, 6], true)),
            Err(AssemblyError::NotConnectedInOrder)
        );
        assert_eq!(
            layout(&[0], |_| Structure {
                sideways: true,
                ..structure(4, &[0], true)
            }),
            Err(AssemblyError::SidewaysControls)
        );
        assert_eq!(
            layout(&[0, 4], |_| structure(4, &[], false)),
            Err(AssemblyError::NoControls)
        );
        // A bogey that can't carry a carriage alone does with a second one.
        let pair = |bogeys: &'static [i32]| {
            move |_| Structure {
                needs_two: true,
                ..structure(4, bogeys, true)
            }
        };
        assert_eq!(
            layout(&[0], pair(&[0])),
            Err(AssemblyError::SingleBogeyCarriage)
        );
        for named in [
            AssemblyError::SingleBogeyCarriage,
            AssemblyError::TooManyBogeys(3),
            AssemblyError::SidewaysControls,
            AssemblyError::NotConnectedInOrder,
        ] {
            assert!(named.names_carriage(), "{named:?}");
        }
        for unnamed in [
            AssemblyError::NoControls,
            AssemblyError::NothingAttached(1),
            AssemblyError::BogeysTooClose(1, 2),
        ] {
            assert!(!unnamed.names_carriage(), "{unnamed:?}");
        }
        assert!(layout(&[0, 4], pair(&[0, 4])).is_ok());
        let both = layout(&[0], |_| Structure {
            backward: true,
            ..structure(4, &[0], true)
        })
        .unwrap();
        assert!(both.double_ended, "controls facing back drive it backwards");
        assert_eq!(AssemblyError::BogeysTooClose(1, 2).args(), ["1", "2"]);

        let l = three_carriage_layout();
        assert_eq!(
            l.carriages,
            vec![
                CarriageShape {
                    first: 0,
                    two: true,
                    bogey_spacing: 3
                },
                CarriageShape {
                    first: 2,
                    two: false,
                    bogey_spacing: 0
                },
                CarriageShape {
                    first: 3,
                    two: false,
                    bogey_spacing: 0
                },
            ]
        );
        // `carriageSpacing`: from each carriage's last bogey to the next one's first.
        assert_eq!(l.spacing, vec![5, 5]);
        assert_eq!(l.offsets[..4], [-0.5, 1.5, 2.5, 4.5]);
        assert!(!l.double_ended);

        // On the track, the station's track block at x = 30, assembled toward -x: the wheels
        // where Create puts them (front toward the station), the anchors as far apart as the
        // bogeys were.
        let mut r = straight(40);
        r.ensure(std::iter::once((0, &Curves::default())));
        let sizes = [Bogey::SMALL, Bogey::LARGE, Bogey::SMALL, Bogey::SMALL];
        let t = Train::assembled(&r.net, 0, [30.0, 64.0, 0.5], [-1.0, 0.0, 0.0], &l, &sizes)
            .expect("on the track");
        let g = &r.net.graph;
        let xs: Vec<f64> = t.points.iter().map(|p| p.at(g)[0]).collect();
        assert_eq!(xs, [30.5, 28.5, 27.5, 25.5, 22.5, 20.5, 17.5, 15.5]);
        assert!(t.points.iter().all(|p| p.at(g)[2] == 0.5));
        let (pivot, front) = t.carriage_pose(g, 0);
        assert!(front[0] > 0.99 && pivot[0] == 29.5);
        let d = |a: usize, b: usize| distance(t.anchor(g, a), t.anchor(g, b));
        assert!((d(0, 1) - 3.0).abs() < 1e-9);
        assert!((d(1, 2) - 5.0).abs() < 1e-9);
        assert!((d(2, 3) - 5.0).abs() < 1e-9);
        assert_eq!(Bogey::LARGE.radius, 12.5 / 16.0);
        // Off the end of the track: no train.
        assert!(
            Train::assembled(&r.net, 0, [8.0, 64.0, 0.5], [-1.0, 0.0, 0.0], &l, &sizes).is_none()
        );
    }
}
