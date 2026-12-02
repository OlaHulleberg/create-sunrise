//! Portal tracks' rules: which sides of a straight track a portal can stand on, where the track on
//! the far side goes, what a failed try destroys and says, and when a portal end is left without
//! its portal (`TrackBlock.connectToPortal`, `TrackBlock.updateShape`, `AllPortalTracks.fromPortal`).
//! The glue reads the levels and writes the blocks; this decides.

use crate::kinetics::{Axis, Dir};
use crate::place::clockwise;
use crate::track::TrackShape;

/// `Iterate.directionsInAxis` of the way a straight track runs (`TrackBlock.connectToPortal`):
/// the sides a portal can stand on, positive first. Empty for any other shape.
pub fn sides(shape: TrackShape) -> &'static [Dir] {
    match shape {
        TrackShape::Xo => &[Dir::East, Dir::West],
        TrackShape::Zo => &[Dir::South, Dir::North],
        _ => &[],
    }
}

/// The Nether's level id.
pub const NETHER: &str = "minecraft:the_nether";

/// `AllPortalTracks.fromPortal` with the nether portal's pair: the Nether leads to the Overworld
/// and any other level to the Nether. The Aether and BetterEnd portals Create also registers are
/// not ported.
pub fn destination(dimension: &str) -> &'static str {
    if dimension == NETHER {
        "minecraft:overworld"
    } else {
        "minecraft:the_nether"
    }
}

/// The chunks `PortalForcer` reads around the portal's twin
/// (`PoiManager.ensureLoadedAndValid`: the chunk of the scaled position and
/// `radius / 16 + 1` around it), by chunk x then z. A portal in the Nether has its exit 8 times
/// out, found within 128 blocks; into the Nether it is an eighth in and found within 16. The
/// world border's clamp and other levels' coordinate scales are not applied.
pub fn exit_chunks(from: &str, portal: [i32; 3]) -> impl Iterator<Item = [i32; 2]> {
    let (scale, radius) = if from == NETHER {
        (8.0, 128)
    } else {
        (0.125, 16)
    };
    // `NetherPortalBlock.getPortalDestination`: the probe stands at the portal block's centre.
    let at = |c: i32| ((f64::from(c) + 0.5) * scale).floor() as i32 >> 4;
    let (cx, cz) = (at(portal[0]), at(portal[2]));
    let reach = radius / 16 + 1;
    (cx - reach..=cx + reach).flat_map(move |x| (cz - reach..=cz + reach).map(move |z| [x, z]))
}

/// `BlockPos.containing`.
pub fn containing(pos: [f64; 3]) -> [i32; 3] {
    pos.map(|c| c.floor() as i32)
}

/// Where the track on the far side goes (`AllPortalTracks.fromPortal`): beside the exit portal,
/// turned a quarter when the way in runs along the portal's own plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exit {
    pub pos: [i32; 3],
    /// The side of the track its portal is on (the `BlockFace` the exit names).
    pub facing: Dir,
}

/// `inbound` is the side of the first track its portal stands on, `portal_axis` the exit portal's
/// `axis` property.
pub fn exit_track(inbound: Dir, portal: [i32; 3], portal_axis: Axis) -> Exit {
    let toward = if inbound.axis() == portal_axis {
        clockwise(inbound)
    } else {
        inbound
    };
    let o = toward.offset();
    Exit {
        pos: [portal[0] + o[0], portal[1] + o[1], portal[2] + o[2]],
        facing: toward.opposite(),
    }
}

/// What trying one side did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Both ends were laid and bound.
    Linked,
    /// No exit portal on the far side (`fail = "missing"`).
    Missing,
    /// The far track's block cannot be replaced, at this position (`fail = "blocked"`).
    Blocked([i32; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Blocked,
}

impl Reason {
    /// The suffix of `create.portal_track.*`.
    pub fn key(self) -> &'static str {
        match self {
            Reason::Missing => "missing",
            Reason::Blocked => "blocked",
        }
    }
}

/// What `connectToPortal` tells the player: the reason, and the far block that was in the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub reason: Reason,
    pub at: Option<[i32; 3]>,
}

/// `connectToPortal`'s `pop`, `fail` and `failPos`, kept across the sides as Java keeps them.
#[derive(Default)]
pub struct Attempt {
    pop: bool,
    reason: Option<Reason>,
    at: Option<[i32; 3]>,
}

/// What is left of the track once every side was tried.
#[derive(Debug, PartialEq, Eq)]
pub enum Finish {
    /// Linked, or no portal beside it.
    Stay,
    /// The last portal side failed: `destroyBlock(pos, true)`, and the failure to tell.
    Destroy(Option<Failure>),
}

impl Attempt {
    /// A portal stands on this side, and what came of it.
    pub fn tried(&mut self, outcome: Outcome) {
        self.pop = true;
        match outcome {
            Outcome::Linked => self.pop = false,
            Outcome::Missing => self.reason = Some(Reason::Missing),
            Outcome::Blocked(at) => {
                self.reason = Some(Reason::Blocked);
                self.at = Some(at);
            }
        }
    }

    pub fn finish(self) -> Finish {
        if !self.pop {
            return Finish::Stay;
        }
        Finish::Destroy(self.reason.map(|reason| Failure {
            reason,
            at: self.at,
        }))
    }
}

/// `TrackBlock.updateShape`: a portal end whose portal went (`portal_there` false for the
/// neighbour that changed) turns to air; only the side its portal is on counts.
pub fn is_gone(shape: TrackShape, changed: Dir, portal_there: bool) -> bool {
    shape.is_portal()
        && !portal_there
        && matches!(changed, Dir::North | Dir::South | Dir::West | Dir::East)
        && TrackShape::as_portal(changed) == shape
}

/// `Level.getNearestPlayer(x, y, z, range, alwaysTrue)`: the closest of the positions to `to`
/// within `range` (`distanceToSqr < range²`, the first of two equally near), as an index.
pub fn nearest(players: &[[f64; 3]], to: [f64; 3], range: f64) -> Option<usize> {
    let mut best = range * range;
    let mut found = None;
    for (i, p) in players.iter().enumerate() {
        let d = (0..3).map(|k| (p[k] - to[k]) * (p[k] - to[k])).sum::<f64>();
        if d < best {
            best = d;
            found = Some(i);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_straight_track_has_two_sides_positive_first() {
        assert_eq!(sides(TrackShape::Xo), [Dir::East, Dir::West]);
        assert_eq!(sides(TrackShape::Zo), [Dir::South, Dir::North]);
        assert!(sides(TrackShape::Pd).is_empty() && sides(TrackShape::Te).is_empty());
    }

    #[test]
    fn the_nether_leads_to_the_overworld_and_the_rest_to_the_nether() {
        assert_eq!(destination(NETHER), "minecraft:overworld");
        assert_eq!(destination("minecraft:overworld"), "minecraft:the_nether");
        assert_eq!(destination("minecraft:the_end"), "minecraft:the_nether");
    }

    #[test]
    fn the_exit_track_turns_when_the_way_in_runs_along_the_portal() {
        // A portal in the x axis plane (axis x) is crossed along z.
        let e = exit_track(Dir::East, [10, 64, 10], Axis::X);
        assert_eq!((e.pos, e.facing), ([10, 64, 11], Dir::North));
        // A portal across the way in: the track sits straight beside it.
        let e = exit_track(Dir::East, [10, 64, 10], Axis::Z);
        assert_eq!((e.pos, e.facing), ([11, 64, 10], Dir::West));
    }

    #[test]
    fn the_exit_chunks_surround_the_scaled_portal() {
        // From the Nether: 8 times out, radius 128 = 8 chunks, plus one.
        let far: Vec<_> = exit_chunks(NETHER, [20, 64, -9]).collect();
        // (20.5 * 8, -8.5 * 8) = (164, -68): chunk (10, -5).
        assert_eq!(far.len(), 19 * 19);
        assert!(far.contains(&[10, -5]) && far.contains(&[1, -14]) && far.contains(&[19, 4]));
        assert!(!far.contains(&[0, -5]));
        // Into the Nether: an eighth, radius 16 = 1 chunk, plus one.
        let near: Vec<_> = exit_chunks("minecraft:overworld", [100, 64, 100]).collect();
        // (100.5 / 8) = 12: chunk 0.
        assert_eq!(near.len(), 25);
        assert!(near.contains(&[-2, -2]) && near.contains(&[2, 2]) && !near.contains(&[3, 0]));
    }

    #[test]
    fn a_position_is_in_the_block_it_floors_to() {
        assert_eq!(containing([-0.5, 64.0, 3.99]), [-1, 64, 3]);
    }

    #[test]
    fn a_failure_keeps_what_the_sides_before_it_left() {
        // No portal beside it: nothing tried, nothing destroyed.
        assert_eq!(Attempt::default().finish(), Finish::Stay);
        let mut a = Attempt::default();
        a.tried(Outcome::Blocked([1, 2, 3]));
        a.tried(Outcome::Missing);
        // `failPos` stays from the first side while `fail` is the last.
        assert_eq!(
            a.finish(),
            Finish::Destroy(Some(Failure {
                reason: Reason::Missing,
                at: Some([1, 2, 3])
            }))
        );
        // A side that links after a failed one saves the track, whichever came first.
        let mut a = Attempt::default();
        a.tried(Outcome::Missing);
        a.tried(Outcome::Linked);
        assert_eq!(a.finish(), Finish::Stay);
        let mut a = Attempt::default();
        a.tried(Outcome::Linked);
        a.tried(Outcome::Missing);
        assert_eq!(
            a.finish(),
            Finish::Destroy(Some(Failure {
                reason: Reason::Missing,
                at: None
            }))
        );
    }

    #[test]
    fn a_portal_end_goes_when_the_portal_on_its_own_side_does() {
        assert!(is_gone(TrackShape::Te, Dir::East, false));
        assert!(!is_gone(TrackShape::Te, Dir::East, true));
        assert!(!is_gone(TrackShape::Te, Dir::West, false));
        assert!(!is_gone(TrackShape::Te, Dir::Up, false));
        assert!(!is_gone(TrackShape::Xo, Dir::East, false));
        assert!(is_gone(TrackShape::Tn, Dir::North, false));
    }

    #[test]
    fn the_nearest_player_is_within_range_and_first_on_a_tie() {
        let at = [0.0, 64.0, 0.0];
        let players = [[10.0, 64.0, 0.0], [0.0, 64.0, 3.0], [0.0, 61.0, 0.0]];
        assert_eq!(nearest(&players, at, 10.0), Some(1));
        assert_eq!(nearest(&players[..1], at, 10.0), None);
        assert_eq!(nearest(&[], at, 10.0), None);
    }
}
