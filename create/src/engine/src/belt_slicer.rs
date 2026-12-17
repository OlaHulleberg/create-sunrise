//! `BeltSlicer`: what a wrench and a belt connector do with a clicked belt, read the same by the
//! clicking client and by the server, which then changes the belt.

use crate::belt::{Part, Segment};
use crate::belt_connector::MAX_LENGTH;
use crate::kinetics::{Axis, Dir};

/// The clicked segment and where it is in its belt.
#[derive(Clone, Copy, Debug)]
pub struct Clicked {
    pub segment: Segment,
    pub cased: bool,
    pub index: i32,
    /// `BeltBlockEntity.beltLength`.
    pub length: i32,
}

/// `BeltSlicer.useWrench`'s answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrench {
    /// `PASS_TO_DEFAULT_BLOCK_INTERACTION`: the click is the wrench's own (`onWrenched`).
    Pass,
    Fail,
    /// The clicked end comes off.
    Shorten,
    /// The belt is cut between the clicked segment and the one after it (`toward_positive`) or
    /// before it; a survival player needs a belt connector and `shafts`.
    Split {
        toward_positive: bool,
        shafts: u32,
    },
}

/// `BeltSlicer.useWrench` on `belt`, clicked on `face` at `hit` (from the block's centre);
/// `neighbour` reads the segment after the clicked one (true) or before it.
pub fn wrench(
    belt: &Clicked,
    face: Dir,
    hit: [f64; 3],
    neighbour: impl Fn(bool) -> Option<Segment>,
) -> Wrench {
    let Clicked {
        segment: seg,
        cased,
        index,
        length,
    } = *belt;
    if cased && face != Dir::Up || seg.part == Part::Pulley && face.axis() != Axis::Y {
        return Wrench::Pass;
    }
    if length == 2 {
        return Wrench::Fail;
    }
    if seg.hovering_end(hit) {
        return Wrench::Shorten;
    }
    let v = seg.vector();
    let toward_positive = (0..3).map(|i| hit[i] * f64::from(v[i])).sum::<f64>() > 0.0;
    if index == 0
        || index == 1 && !toward_positive
        || index == length - 1
        || index == length - 2 && toward_positive
    {
        return Wrench::Fail;
    }
    let next_middle = neighbour(toward_positive).is_some_and(|n| n.part == Part::Middle);
    Wrench::Split {
        toward_positive,
        shafts: u32::from(!seg.has_pulley()) + u32::from(next_middle),
    }
}

/// `BeltSlicer.useConnector`'s answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector {
    Pass,
    Fail,
    /// The belt grows by one segment at the clicked end.
    Extend,
    /// The belt past the clicked end joins this one.
    Merge,
}

/// What lies past the clicked end of a belt.
#[derive(Clone, Copy, Debug)]
pub enum Past {
    /// `BlockState.canBeReplaced`.
    Free,
    /// A segment of a belt that long.
    Belt(Segment, i32),
    /// Anything else, a segment without a controller too.
    Other,
}

/// `BeltSlicer.useConnector` on `belt`, clicked at `hit` (from the block's centre).
pub fn connector(belt: &Clicked, hit: [f64; 3], past: impl FnOnce() -> Past) -> Connector {
    if belt.length == MAX_LENGTH {
        return Connector::Fail;
    }
    if !belt.segment.hovering_end(hit) {
        return Connector::Pass;
    }
    match past() {
        Past::Free => Connector::Extend,
        Past::Belt(other, length)
            if belt.segment.compatible(&other) && length + belt.length <= MAX_LENGTH =>
        {
            Connector::Merge
        }
        _ => Connector::Fail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::belt::Slope;

    fn at(part: Part, index: i32, length: i32) -> Clicked {
        Clicked {
            segment: Segment {
                facing: Dir::East,
                slope: Slope::Horizontal,
                part,
            },
            cased: false,
            index,
            length,
        }
    }

    const AHEAD: [f64; 3] = [0.3, 0.0, 0.0];
    const BEHIND: [f64; 3] = [-0.3, 0.0, 0.0];

    #[test]
    fn a_wrench_shortens_at_an_end_and_splits_between() {
        let middle = |_| Some(at(Part::Middle, 0, 0).segment);
        let cut = |c: &Clicked, hit| wrench(c, Dir::Up, hit, middle);
        assert_eq!(cut(&at(Part::End, 4, 5), AHEAD), Wrench::Shorten);
        assert_eq!(cut(&at(Part::End, 4, 5), BEHIND), Wrench::Fail);
        assert_eq!(cut(&at(Part::Start, 0, 5), BEHIND), Wrench::Shorten);
        assert_eq!(cut(&at(Part::End, 1, 2), AHEAD), Wrench::Fail);
        assert_eq!(cut(&at(Part::Middle, 1, 5), BEHIND), Wrench::Fail);
        assert_eq!(cut(&at(Part::Middle, 3, 5), AHEAD), Wrench::Fail);
        let split = |toward_positive, shafts| Wrench::Split {
            toward_positive,
            shafts,
        };
        assert_eq!(cut(&at(Part::Middle, 2, 5), AHEAD), split(true, 2));
        assert_eq!(cut(&at(Part::Pulley, 2, 5), BEHIND), split(false, 1));
    }

    /// A casing comes off from any face but the top, a pulley's shaft from any side.
    #[test]
    fn a_wrench_on_a_casing_or_a_pulley_is_the_wrenchs_own() {
        let side = |c: &Clicked| wrench(c, Dir::South, AHEAD, |_| None);
        let mut cased = at(Part::Middle, 2, 5);
        cased.cased = true;
        assert_eq!(side(&cased), Wrench::Pass);
        assert_eq!(side(&at(Part::Pulley, 2, 5)), Wrench::Pass);
        assert_ne!(wrench(&cased, Dir::Up, AHEAD, |_| None), Wrench::Pass);
    }

    #[test]
    fn a_connector_grows_or_joins_a_belt_at_its_end() {
        let end = at(Part::End, 4, 5);
        let other = at(Part::Start, 0, 0).segment;
        assert_eq!(connector(&end, AHEAD, || Past::Free), Connector::Extend);
        assert_eq!(connector(&end, BEHIND, || Past::Free), Connector::Pass);
        assert_eq!(connector(&end, AHEAD, || Past::Other), Connector::Fail);
        let join = |length| connector(&end, AHEAD, || Past::Belt(other, length));
        assert_eq!(join(15), Connector::Merge);
        assert_eq!(join(16), Connector::Fail);
        let full = at(Part::Middle, 4, MAX_LENGTH);
        assert_eq!(connector(&full, BEHIND, || Past::Free), Connector::Fail);
    }
}
