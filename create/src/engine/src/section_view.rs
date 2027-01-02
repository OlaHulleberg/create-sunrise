//! The signal sections a player with a signal in hand sees along the track
//! (`TrackGraphVisualizer.visualiseSignalEdgeGroups`), and each section's colour
//! (`EdgeGroupColor`, `SignalEdgeGroup.resolveColor`).

use crate::bezier::Vec3;
use crate::graph::Graph;
use crate::network::{Mark, Network};

/// `EdgeGroupColor`, `0xRRGGBB`: the last is for a section whose neighbours have all the others.
pub const COLORS: [u32; 9] = [
    0xEB_C255, 0x51_C054, 0x53_91E1, 0xE3_6E36, 0xCB_92BA, 0xA4_3538, 0x6E_DAD9, 0xA1_7C58,
    0xE5_E1DC,
];

/// How far from the eye an end of a piece of track is still shown.
const RANGE: f64 = 50.0;
/// How thick the lines are, and how high above the track's foot they lie.
pub const WIDTH: f32 = 1.0 / 8.0;
const UP: f64 = 5.0 / 64.0;

/// A stretch of track within one section: its colour (of [`COLORS`]) and the points along it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    pub color: u8,
    pub points: Vec<Vec3>,
}

impl Network {
    /// Each section's colour (of [`COLORS`]): the first none of the sections across its signals
    /// has (`findNextAvailable`), sections that cross all one. Create gives them out as signals are placed; here they are given
    /// in the track's order, so the same track always has the same ones.
    fn section_colors(&self) -> Vec<Option<u8>> {
        let mut beside: Vec<Vec<usize>> = vec![Vec::new(); self.section_slots()];
        for b in 0..self.signals.len() {
            let [one, other] = [0, 1].map(|side| self.beyond(b, side));
            if one != other {
                beside[one].push(other);
                beside[other].push(one);
            }
        }
        let mut colors: Vec<Option<u8>> = vec![None; beside.len()];
        for section in self.sections_in_order() {
            if colors[section].is_none() {
                let taken: Vec<u8> = (self.crossing(section))
                    .flat_map(|s| &beside[s])
                    .filter_map(|&o| colors[o])
                    .collect();
                let last = COLORS.len() as u8 - 1;
                let color = (0..last).find(|c| !taken.contains(c)).unwrap_or(last);
                for s in self.crossing(section) {
                    colors[s] = Some(color);
                }
            }
        }
        colors
    }

    /// The stretches of track in level `dim` near `eye`, with a gap at each signal.
    pub fn section_view(&self, dim: usize, eye: Vec3) -> Vec<Stretch> {
        let g = &self.graph;
        let near = |n: usize| {
            let p = g.nodes[n];
            let d: f64 = (0..3).map(|i| (p[i] - eye[i]).powi(2)).sum();
            g.dims[n] == dim && d <= RANGE * RANGE
        };
        // Each piece of track once, by its even edge.
        let shown: Vec<usize> = (0..g.edges.len())
            .step_by(2)
            .filter(|&e| {
                let edge = &g.edges[e];
                !edge.interdimensional && (near(edge.from) || near(edge.to))
            })
            .collect();
        if shown.is_empty() {
            return Vec::new();
        }
        let colors = self.section_colors();
        shown
            .into_iter()
            .flat_map(|e| self.stretches(e, &colors))
            .collect()
    }

    fn stretches(&self, edge: usize, colors: &[Option<u8>]) -> Vec<Stretch> {
        let g: &Graph = &self.graph;
        let length = g.length(edge);
        if length <= 0.0 {
            return Vec::new();
        }
        let turn = g.edges[edge].turn.as_ref();
        // Create leaves a line's width on a curve, half of one on a straight.
        let gap = f64::from(WIDTH) * if turn.is_some() { 1.0 } else { 0.5 };
        let mut cuts = vec![0.0];
        cuts.extend((self.marks[edge].iter()).filter_map(|(at, mark)| {
            let signal = matches!(mark, Mark::Signal(_));
            signal.then_some(*at)
        }));
        cuts.push(length);
        let last = cuts.len() - 2;
        let mut out = Vec::new();
        for (i, ends) in cuts.windows(2).enumerate() {
            let from = ends[0] + if i == 0 { 0.0 } else { gap };
            let to = ends[1] - if i == last { 0.0 } else { gap };
            let Some(color) = colors[self.stretch_section(edge, i)].filter(|_| from < to) else {
                continue;
            };
            let segments = turn.map_or(0, |t| t.segments);
            let steps = (1..segments).map(|s| length * s as f64 / segments as f64);
            let between = steps.filter(|at| from < *at && *at < to);
            let points = (std::iter::once(from).chain(between))
                .chain(std::iter::once(to))
                .map(|at| {
                    let [x, y, z] = g.position(edge, at / length);
                    [x, y + UP, z]
                })
                .collect();
            out.push(Stretch { color, points });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::{l_shape, line};
    use crate::network::{Laid, Place, SignalType};
    use crate::track::TrackShape;
    use std::collections::HashMap;

    fn network(tracks: &HashMap<Place, TrackShape>, signals: &[[i32; 3]]) -> Network {
        let signals: Vec<_> = (signals.iter())
            .map(|&pos| (Place { dim: 0, pos }, SignalType::Entry))
            .collect();
        let none = HashMap::new();
        Network::build_world(
            tracks,
            &Laid::default(),
            [],
            &HashMap::new(),
            &[],
            &signals,
            &none,
        )
    }

    fn straight(n: i32) -> HashMap<Place, TrackShape> {
        let mut tracks = HashMap::new();
        line(&mut tracks, [0, 64, 0], [1, 0, 0], n, TrackShape::Xo);
        tracks
    }

    #[test]
    fn a_line_without_signals_is_one_colour() {
        let net = network(&straight(32), &[]);
        let view = net.section_view(0, [16.0, 65.0, 0.0]);
        assert_eq!(view.len(), net.graph.edges.len() / 2);
        assert!(view.iter().all(|s| s.color == 0));
        assert!(net.section_view(1, [16.0, 65.0, 0.0]).is_empty());
        assert!(net.section_view(0, [16.0, 165.0, 0.0]).is_empty());
    }

    #[test]
    fn a_signal_parts_the_line_with_a_gap_and_another_colour() {
        let net = network(&straight(16), &[[8, 64, 1]]);
        let mut view = net.section_view(0, [8.0, 65.0, 0.0]);
        view.sort_by(|a, b| a.points[0][0].total_cmp(&b.points[0][0]));
        let [before, after] = &view[..] else {
            panic!("{view:?}");
        };
        assert_ne!(before.color, after.color);
        let xs = [before, after].map(|s| [s.points[0][0], s.points[1][0]]);
        assert_eq!(xs, [[0.0, 8.4375], [8.5625, 16.0]]);
    }

    #[test]
    fn a_curve_is_followed_point_by_point() {
        let (tracks, curves) = l_shape();
        let none = HashMap::new();
        let net = Network::build_world(
            &tracks,
            &Laid::default(),
            [(0, &curves)],
            &HashMap::new(),
            &[],
            &[],
            &none,
        );
        let view = net.section_view(0, [0.0, 65.0, 0.0]);
        let turn = net.graph.edges.iter().find_map(|e| e.turn.as_ref());
        let segments = turn.expect("a curve").segments;
        assert!(view.iter().any(|s| s.points.len() == segments + 1));
    }

    #[test]
    fn sections_across_a_signal_never_share_a_colour() {
        let at: Vec<[i32; 3]> = (0..12).map(|i| [2 + 3 * i, 64, 1]).collect();
        let net = network(&straight(40), &at);
        let colors = net.section_colors();
        assert_eq!(net.signals.len(), at.len());
        for b in 0..net.signals.len() {
            let [one, other] = [0, 1].map(|side| colors[net.beyond(b, side)]);
            assert!(one.is_some() && one != other);
        }
    }
}
