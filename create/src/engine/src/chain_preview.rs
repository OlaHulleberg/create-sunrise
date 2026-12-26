//! Joining two chain conveyors by hand (`ChainConveyorConnectionHandler`): whether the second
//! can be joined to the first, and the lines that show it.

use crate::chain_conveyor::{chain_cost, refused};
use crate::config::Server;
use crate::track_preview::Line;

type Pos = [i32; 3];

/// `lineWidth(1 / 16f)`.
const WIDTH: f32 = 1.0 / 16.0;

/// `validateAndConnect`'s answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Joining {
    /// The chains it takes, once nothing but them is in the way; none for who pays none.
    pub cost: Option<u32>,
    /// Why it can't be joined, by the key of what it says.
    pub refused: Option<&'static str>,
}

/// `validateAndConnect` of a conveyor `diff` from the first one chosen: `connections` are its
/// own, None when it isn't there, `first` whether the first still is, and `chains` what the
/// player has, None for one who pays none.
pub fn joining(
    diff: Pos,
    connections: Option<&[Pos]>,
    first: bool,
    chains: Option<u32>,
    rules: &Server,
) -> Joining {
    let no = |why| Joining {
        cost: None,
        refused: Some(why),
    };
    if let Some(why) = refused(diff, rules) {
        return no(why);
    }
    if let Some(connections) = connections {
        if connections.len() >= rules.max_chain_conveyor_connections as usize {
            return no("create.chain_conveyor.cannot_add_more_connections");
        }
        if connections.contains(&diff.map(|v| -v)) {
            return no("create.chain_conveyor.already_connected");
        }
    }
    if connections.is_none() || !first {
        return no("create.chain_conveyor.blocks_invalid");
    }
    let cost = chains.map(|_| chain_cost(diff).unsigned_abs());
    Joining {
        cost,
        refused: (chains < cost).then_some("create.chain_conveyor.not_enough_chains"),
    }
}

fn line(from: [f64; 3], to: [f64; 3]) -> Line {
    Line {
        from,
        to,
        width: WIDTH,
    }
}

/// `highlightConveyor`: the eight-sided rings under and over the wheel at `pos`.
pub fn rings(pos: Pos) -> Vec<Line> {
    let corner = |y: f64, i: i32| {
        let (sin, cos) = (-22.5 + 45.0 * f64::from(i)).to_radians().sin_cos();
        [
            f64::from(pos[0]) + 0.5 + 1.25 * sin,
            f64::from(pos[1]) + y,
            f64::from(pos[2]) + 0.5 + 1.25 * cos,
        ]
    };
    [0.125, 0.875]
        .into_iter()
        .flat_map(|y| (0..8).map(move |i| line(corner(y, i), corner(y, i + 1))))
        .collect()
}

/// The two chains between the conveyors at `first` and `pos` (`chain_connect_line`).
pub fn chains(first: Pos, pos: Pos) -> Vec<Line> {
    let diff = [0, 1, 2].map(|i| f64::from(pos[i]) - f64::from(first[i]));
    let length = diff.iter().map(|v| v * v).sum::<f64>().sqrt();
    let flat = diff[0].hypot(diff[2]);
    if length < 1.0 {
        return Vec::new();
    }
    let side = if flat < 1.0e-4 {
        [0.0; 3]
    } else {
        [-diff[2] / flat * 0.875, 0.0, diff[0] / flat * 0.875]
    };
    [1.0, -1.0]
        .into_iter()
        .map(|s| {
            let end = |at: Pos, inward: f64| {
                [0, 1, 2]
                    .map(|i| f64::from(at[i]) + 0.5 + inward * diff[i] / length * 0.5 + s * side[i])
            };
            line(end(pos, -1.0), end(first, 1.0))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_is_refused_for_the_first_reason_create_looks_for() {
        let full = [[1, 0, 0], [2, 0, 0], [3, 0, 0], [4, 0, 0]];
        let free: &[Pos] = &[[9, 0, 0]];
        for (diff, connections, first, chains, want) in [
            ([32, 0, 0], Some(&full[..]), true, Some(0), "too_far"),
            ([1, 0, 2], Some(&full), true, Some(0), "too_close"),
            (
                [1, 9, 0],
                Some(&full),
                true,
                Some(0),
                "cannot_connect_vertically",
            ),
            ([5, 4, 0], Some(&full), true, Some(0), "too_steep"),
            (
                [-4, 0, 0],
                Some(&full),
                true,
                Some(0),
                "cannot_add_more_connections",
            ),
            ([-9, 0, 0], Some(free), true, Some(0), "already_connected"),
            ([10, 0, 0], None, true, Some(0), "blocks_invalid"),
            ([10, 0, 0], Some(free), false, Some(0), "blocks_invalid"),
            ([10, 0, 0], Some(free), true, Some(3), "not_enough_chains"),
        ] {
            let got = joining(
                diff,
                connections,
                first,
                chains,
                &crate::config::Server::default(),
            );
            assert_eq!(got.refused, Some(&*format!("create.chain_conveyor.{want}")));
            let cost = (want == "not_enough_chains").then_some(4);
            assert_eq!(got.cost, cost, "{want}");
        }
        let joined = |chains| {
            joining(
                [10, 0, 0],
                Some(free),
                true,
                chains,
                &crate::config::Server::default(),
            )
        };
        let paid = Joining {
            cost: Some(4),
            refused: None,
        };
        assert_eq!(joined(Some(4)), paid);
        assert_eq!(joined(None), Joining { cost: None, ..paid });
    }

    #[test]
    fn the_chains_run_beside_each_other_between_the_wheels() {
        let [a, b] = chains([0, 64, 0], [10, 64, 0]).try_into().unwrap();
        assert_eq!((a.from, a.to), ([10.0, 64.5, 1.375], [1.0, 64.5, 1.375]));
        assert_eq!((b.from, b.to), ([10.0, 64.5, -0.375], [1.0, 64.5, -0.375]));
        assert!(chains([0; 3], [0; 3]).is_empty());
    }

    #[test]
    fn the_rings_close_round_the_wheel() {
        let rings = rings([4, 64, 4]);
        assert_eq!(rings.len(), 16);
        for ring in rings.chunks(8) {
            for (i, l) in ring.iter().enumerate() {
                let next = ring[(i + 1) % 8];
                assert!((0..3).all(|k| (l.to[k] - next.from[k]).abs() < 1.0e-9));
                let out = (l.from[0] - 4.5).hypot(l.from[2] - 4.5);
                assert!((out - 1.25).abs() < 1.0e-9);
            }
        }
        assert_eq!((rings[0].from[1], rings[8].from[1]), (64.125, 64.875));
        // Flat toward each side of the block.
        assert!((rings[0].from[2] - rings[0].to[2]).abs() < 1.0e-9);
    }
}
