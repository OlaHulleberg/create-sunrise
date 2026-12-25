//! A carriage in each level it is in (`Carriage.DimensionalCarriageEntity`): its anchors, the portal it
//! crosses by, what of it shows (`CarriageContraptionEntity` cutoffs) and who rides it.

use super::carriage::WHEEL_SPACING;
use super::geometry::{add, distance, length, mid, scale, sub, unit};
use super::navigation::follow;
use super::train::Train;
use crate::bezier::Vec3;
use crate::graph::{Graph, NodeAt};

/// A carriage in one level (`Carriage.DimensionalCarriageEntity`): its anchors there, in Create's
/// coordinates (a block over the track, as `TravellingPoint.getPosition`), the portal node it
/// crosses by, and how much of it shows (`cutoff`: 0 whole, 0 to 1 fading out at the front, -1 to
/// 0 fading in at the back). Its anchors beyond a portal are on the line from the wheel to the
/// portal.
///
/// Create has no upside-down bogey (`AbstractBogeyBlock.canBeUpsideDown` is false and nothing
/// overrides it; `CarriageBogey`'s constructor keeps `type.canBeUpsideDown() && upsideDown`), so
/// `pivoted`'s +-1 for one and the stress of a flipped pair are not needed here.
#[derive(Clone, Debug, PartialEq)]
pub struct Dimensional {
    pub dim: usize,
    pub position_anchor: Option<Vec3>,
    pub rotation_anchors: [Option<Vec3>; 2],
    pub pivot: Option<NodeAt>,
    /// Ticks since no point of the carriage was in this level (`discardTicks`).
    pub discard_ticks: i32,
    pub cutoff: f32,
    /// The range of the carriage that shows here changed in this tick's moves, which is when
    /// `updatePassengerLoadout` runs.
    pub range_changed: bool,
    /// The display for this level exists (`entity != null`); the glue sets it once it has made
    /// the display group and clears it when the group goes.
    pub shown: bool,
}

impl Dimensional {
    fn new(dim: usize) -> Dimensional {
        Dimensional::across(dim, None)
    }

    /// As saved (`DimensionalCarriageEntity.read`): the portal's node it crosses by; the rest
    /// is worked out from the wheels.
    pub fn across(dim: usize, pivot: Option<NodeAt>) -> Dimensional {
        Dimensional {
            dim,
            position_anchor: None,
            rotation_anchors: [None, None],
            pivot,
            discard_ticks: 0,
            cutoff: 0.0,
            range_changed: false,
            shown: false,
        }
    }

    /// `leadingAnchor`.
    pub fn leading_anchor(&self, two: bool) -> Option<Vec3> {
        if two {
            self.rotation_anchors[0]
        } else {
            self.position_anchor
        }
    }

    /// `trailingAnchor`.
    pub fn trailing_anchor(&self, two: bool) -> Option<Vec3> {
        if two {
            self.rotation_anchors[1]
        } else {
            self.position_anchor
        }
    }

    /// `updateCutoff`: how much of the carriage is across the portal, from how far its anchors
    /// are from the pivot against its length. `leading_is_current`: the update is for the level
    /// its leading point is in.
    /// `lead_half` and `trail_half`: half the wheel spacing of its leading and trailing bogeys.
    fn update_cutoff(
        &mut self,
        leading_is_current: bool,
        two: bool,
        bogey_spacing: i32,
        [lead_half, trail_half]: [f64; 2],
    ) {
        let [Some(mut leading), Some(mut trailing)] = self.rotation_anchors else {
            return;
        };
        let Some(pivot) = self.pivot else {
            self.cutoff = 0.0;
            return;
        };
        let portal = [pivot.at[0], pivot.at[1] + 1.0, pivot.at[2]];
        let anchor_spacing = lead_half + f64::from(bogey_spacing) + trail_half;
        if two {
            let d = sub(trailing, leading);
            let l = length(d);
            let along = if l < 1.0e-5 {
                [0.0; 3]
            } else {
                scale(d, 1.0 / l)
            };
            trailing = add(trailing, scale(along, trail_half));
            leading = add(leading, scale(along, -lead_half));
        }
        let leading_diff = distance(leading, portal) / anchor_spacing;
        let trailing_diff = distance(trailing, portal) / anchor_spacing;
        let current = leading_is_current;
        self.cutoff = if current && leading_diff > trailing_diff && leading_diff > 1.0 {
            0.0
        } else if current && leading_diff < trailing_diff && trailing_diff > 1.0 {
            1.0
        } else if !current && leading_diff > trailing_diff && leading_diff > 1.0 {
            -1.0
        } else if !current && leading_diff < trailing_diff && trailing_diff > 1.0 {
            0.0
        } else if current {
            (1.0 - leading_diff).clamp(0.0, 1.0) as f32
        } else {
            -((1.0 - trailing_diff).clamp(0.0, 1.0) as f32)
        };
    }

    /// `minAllowedLocalCoord`: the lowest local coordinate of the carriage's blocks still shown.
    pub fn min_allowed_local_coord(&self, bogey_spacing: i32) -> i32 {
        if self.cutoff <= 0.0 {
            i32::MIN
        } else if self.cutoff >= 1.0 {
            i32::MAX
        } else {
            ((-bogey_spacing - 1) as f32 + (2 + bogey_spacing) as f32 * self.cutoff).floor() as i32
        }
    }

    /// The range that shows (`updateRenderedCutoff`).
    pub fn range(&self, bogey_spacing: i32) -> LocalRange {
        LocalRange {
            min: self.min_allowed_local_coord(bogey_spacing),
            max: self.max_allowed_local_coord(bogey_spacing),
        }
    }

    /// `maxAllowedLocalCoord`: the highest.
    pub fn max_allowed_local_coord(&self, bogey_spacing: i32) -> i32 {
        if self.cutoff >= 0.0 {
            i32::MAX
        } else if self.cutoff <= -1.0 {
            i32::MIN
        } else {
            ((-bogey_spacing - 1) as f32 + (2 + bogey_spacing) as f32 * (self.cutoff + 1.0)).ceil()
                as i32
        }
    }
}

/// Which local coordinates along a carriage show in a level (`portalCutoffMin`, `portalCutoffMax`):
/// those strictly between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalRange {
    pub min: i32,
    pub max: i32,
}

impl LocalRange {
    /// The whole carriage shows (`notInPortal`).
    pub const WHOLE: LocalRange = LocalRange {
        min: i32::MIN,
        max: i32::MAX,
    };

    /// `CarriageContraptionEntity.isLocalCoordWithin`: the coordinate is in the range, its ends included
    /// (`hides` takes them for the seam).
    pub fn contains(self, coord: i32) -> bool {
        coord >= self.min && coord <= self.max
    }

    /// `CarriageContraption.isHiddenInPortal(int)`: outside the range or on its edge (`atSeam`).
    pub fn hides(self, coord: i32) -> bool {
        self.slice(coord) != Slice::Shown
    }

    /// How a block at `coord` is drawn (`CarriageClientContraption.getRenderedBlocks`): itself
    /// within the range, the portal's seam on its edge, nothing outside.
    pub fn slice(self, coord: i32) -> Slice {
        if self == Self::WHOLE || (coord > self.min && coord < self.max) {
            Slice::Shown
        } else if coord == self.min || coord == self.max {
            Slice::Seam
        } else {
            Slice::Hidden
        }
    }
}

/// What a carriage's block shows as in a level it is partly in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slice {
    Shown,
    /// Drawn as purple stained glass, `CarriageClientContraption.getRenderedBlocks`' mark of the
    /// portal's plane (its block entity and actors are not drawn).
    Seam,
    Hidden,
}

/// The local coordinate along the carriage of the block at offset `o` in a train assembled
/// facing `heading` (`CarriageContraption.isHiddenInPortal(BlockPos)`: its axis's coordinate times
/// minus the assembly direction's step, and the assembly direction is the way back).
pub fn block_coord(heading: [i32; 2], o: [i32; 3]) -> i32 {
    o[0] * heading[0] + o[2] * heading[1]
}

/// The coordinate the Flywheel visual hides a bogey by (`CarriageContraptionVisual.checkCarriage`:
/// 0 for the leading bogey, else `bogeySpacing` times the step of the assembly direction's
/// counterclockwise side). That side's step is the opposite of the heading's along z, so the
/// sign is as Create has it, not the block coordinate's.
pub fn bogey_coord(heading: [i32; 2], bogey_spacing: i32, leading: bool) -> i32 {
    if leading {
        return 0;
    }
    let step = if heading[0] != 0 {
        heading[0]
    } else {
        -heading[1]
    };
    bogey_spacing * step
}

impl Train {
    /// The pose of carriage `c` in level `dim` (its pivot as `carriage_pose` has it, and its front):
    /// that of `carriage_pose` while it is in one level, else from its anchors there
    /// (`alignEntity`). None while it is not in `dim`.
    pub fn level_pose(
        &self,
        g: &Graph,
        c: usize,
        dim: usize,
        heading: [i32; 2],
    ) -> Option<(Vec3, Vec3)> {
        let d = self.presence.get(c)?.iter().find(|d| d.dim == dim)?;
        if !self.present_in_multiple_dimensions(c) {
            return Some(self.carriage_pose(g, c));
        }
        let (anchor, [Some(a), Some(b)]) = (d.position_anchor?, d.rotation_anchors) else {
            return None;
        };
        let front = unit(sub(a, b));
        Some((
            crate::train_controls::Frame::at_anchor(anchor, front, heading).pivot,
            front,
        ))
    }

    /// Bogey `b` of carriage `c` in level `dim`: where it is when it is in that level itself, else
    /// carried with the carriage (`CarriageContraptionEntityRenderer.translateBogey`: its place
    /// in the carriage, flat). None while the carriage is not in `dim`.
    pub fn level_bogey_pose(
        &self,
        g: &Graph,
        c: usize,
        b: usize,
        dim: usize,
        heading: [i32; 2],
    ) -> Option<(Vec3, Vec3)> {
        let (pivot, front) = self.level_pose(g, c, dim, heading)?;
        if self.bogey_dim(g, b) == Some(dim) {
            return Some(self.bogey_pose(g, b));
        }
        let s = self.carriages[c];
        let back = if b == s.first {
            0.0
        } else {
            f64::from(s.bogey_spacing)
        };
        Some((
            sub(pivot, scale(front, back)),
            unit([front[0], 0.0, front[2]]),
        ))
    }

    /// What of carriage `c` shows in level `dim` (`updateRenderedCutoff`).
    pub fn level_range(&self, c: usize, dim: usize) -> LocalRange {
        self.presence
            .get(c)
            .and_then(|l| l.iter().find(|d| d.dim == dim))
            .map_or(LocalRange::WHOLE, |d| {
                d.range(self.carriages[c].bogey_spacing)
            })
    }

    /// Whether a player on carriage `c`'s seat at local coordinate `coord` is let off in level `dim`
    /// (`updatePassengerLoadout`: the range there changed this tick and no longer holds the seat;
    /// `removeAndSaveEntity`: the carriage has left the level).
    pub fn rider_leaves(&self, c: usize, dim: usize, coord: i32) -> bool {
        match self
            .presence
            .get(c)
            .and_then(|l| l.iter().find(|d| d.dim == dim))
        {
            Some(d) => d.range_changed && !d.range(self.carriages[c].bogey_spacing).contains(coord),
            None => true,
        }
    }

    /// `dismountPlayer`: where a player let off carriage `c` in level `dim` is taken: the first
    /// other level the carriage is in, at its pivot there, else its position anchor. A carriage is in
    /// two levels at most, so Create's loop over them is one step.
    pub fn across_to(&self, c: usize, dim: usize) -> Option<(usize, Vec3)> {
        self.presence
            .get(c)?
            .iter()
            .filter(|d| d.dim != dim)
            .find_map(|d| {
                let at = d.pivot.map_or(d.position_anchor, |p| Some(p.at))?;
                Some((d.dim, at))
            })
    }

    /// The levels the train's carriages are in (a level once for each carriage in it).
    pub fn in_levels(&self) -> impl Iterator<Item = usize> + '_ {
        self.presence.iter().flatten().map(|d| d.dim)
    }

    /// `presentInMultipleDimensions`.
    pub fn present_in_multiple_dimensions(&self, c: usize) -> bool {
        self.presence.get(c).is_some_and(|d| d.len() > 1)
    }

    /// Works out every carriage's anchors and levels again, as after it was put on the track.
    pub fn manage(&mut self, g: &Graph) {
        for c in 0..self.carriages.len() {
            self.update_anchors(g, c);
        }
        self.manage_entities(g);
    }

    /// `Carriage.manageEntities`: a level no point of the carriage is in any more is dropped at
    /// once while it has no display (`entity == null`), else after a few ticks (`discardTicks`).
    pub fn manage_entities(&mut self, g: &Graph) {
        for c in 0..self.carriages.len().min(self.presence.len()) {
            let (lead, trail) = self.ends(c);
            let wheels: Vec<usize> = (lead..=trail).map(|i| self.wheel(g, i).dim).collect();
            self.presence[c].retain_mut(|d| {
                if wheels.contains(&d.dim) {
                    d.discard_ticks = 0;
                    return true;
                }
                if !d.shown {
                    return false;
                }
                d.discard_ticks += 1;
                d.discard_ticks <= 4
            });
        }
    }

    /// Carriage `c`'s level `dim` (`getDimensional`), made when it is not there yet.
    fn dimensional(&mut self, c: usize, dim: usize) -> &mut Dimensional {
        let list = &mut self.presence[c];
        let i = list.iter().position(|d| d.dim == dim).unwrap_or_else(|| {
            list.push(Dimensional::new(dim));
            list.len() - 1
        });
        &mut list[i]
    }

    /// `CarriageBogey.getAnchorPosition`: between its wheels, a block over the track.
    fn lifted_anchor(&self, g: &Graph, b: usize) -> Vec3 {
        mid(self.wheel(g, 2 * b).lifted, self.wheel(g, 2 * b + 1).lifted)
    }

    /// `Carriage.updateContraptionAnchors`: where carriage `c` is in each level its end points
    /// are in, a point in the other level standing a wheel offset from the portal.
    pub(super) fn update_anchors(&mut self, g: &Graph, c: usize) {
        if self.presence.len() < self.carriages.len() {
            self.presence.resize_with(self.carriages.len(), Vec::new);
        }
        let shape = self.carriages[c];
        let (lead_bogey, trail_bogey) = (shape.first, self.last_bogey(c));
        let (lead_point, trail_point) = self.ends(c);
        let (lead_dim, trail_dim) = (
            self.bogey_dim(g, lead_bogey),
            self.bogey_dim(g, trail_bogey),
        );
        let (lead_anchor, trail_anchor) = (
            self.lifted_anchor(g, lead_bogey),
            self.lifted_anchor(g, trail_bogey),
        );
        let spacing = f64::from(shape.bogey_spacing);
        let wheels = |b: usize| self.bogeys.get(b).map_or(WHEEL_SPACING, |k| k.spacing);
        let (lead_wheels, trail_wheels) = (wheels(lead_bogey), wheels(trail_bogey));
        let halves = [lead_wheels / 2.0, trail_wheels / 2.0];
        for leading in [true, false] {
            let (own, other) = if leading {
                (lead_point, trail_point)
            } else {
                (trail_point, lead_point)
            };
            let (dim, other_dim) = (self.wheel(g, own).dim, self.wheel(g, other).dim);
            if dim == other_dim && leading {
                let d = self.dimensional(c, dim);
                let before = d.range(shape.bogey_spacing);
                d.cutoff = 0.0;
                d.pivot = None;
                d.range_changed |= d.range(shape.bogey_spacing) != before;
                continue;
            }
            let (near, far) = if leading {
                (halves[0], halves[0] + spacing)
            } else {
                (spacing + halves[1], halves[1])
            };
            let position = if lead_dim == Some(dim) {
                Some(lead_anchor)
            } else {
                self.pivoted(g, c, dim, leading, near)
            };
            let rotation = if shape.two {
                let first = if lead_dim == Some(dim) {
                    Some(lead_anchor)
                } else {
                    self.pivoted(g, c, dim, leading, near)
                };
                let second = if trail_dim == Some(dim) {
                    Some(trail_anchor)
                } else {
                    self.pivoted(g, c, dim, leading, far)
                };
                [first, second]
            } else if dim == other_dim {
                [
                    Some(self.wheel(g, lead_point).lifted),
                    Some(self.wheel(g, trail_point).lifted),
                ]
            } else {
                let here = Some(self.wheel(g, own).lifted);
                let across = self.pivoted(g, c, dim, leading, lead_wheels);
                if leading {
                    [here, across]
                } else {
                    [across, here]
                }
            };
            let d = self.dimensional(c, dim);
            d.position_anchor = position;
            d.rotation_anchors = rotation;
            let before = d.range(shape.bogey_spacing);
            d.update_cutoff(leading, shape.two, shape.bogey_spacing, halves);
            d.range_changed |= d.range(shape.bogey_spacing) != before;
        }
    }

    /// `Carriage.pivoted`: the place `offset` from carriage `c`'s end point `leading`, on the line
    /// from that point to the portal it crosses by into `dim`.
    fn pivoted(
        &mut self,
        g: &Graph,
        c: usize,
        dim: usize,
        leading: bool,
        offset: f64,
    ) -> Option<Vec3> {
        let pivot = self.find_pivot(g, c, dim, leading)?;
        let (lead_point, trail_point) = self.ends(c);
        let start = self
            .wheel(g, if leading { lead_point } else { trail_point })
            .lifted;
        let portal = [pivot.at[0], pivot.at[1] + 1.0, pivot.at[2]];
        let t = f64::from((offset / distance(start, portal)) as f32);
        Some(add(start, scale(sub(portal, start), t)))
    }

    /// `DimensionalCarriageEntity.findPivot`: the node in `dim` of the portal link nearest the
    /// carriage's end point, found by following the track from it toward the carriage's other end
    /// (backward from the leading one, forward from the trailing one) as far as the carriage is
    /// long and a little more; kept once found.
    fn find_pivot(&mut self, g: &Graph, c: usize, dim: usize, leading: bool) -> Option<NodeAt> {
        if let Some(pivot) = self.dimensional(c, dim).pivot {
            return Some(pivot);
        }
        if !self.bound {
            return None;
        }
        let (lead_point, trail_point) = self.ends(c);
        let (start, end) = if leading {
            (lead_point, trail_point)
        } else {
            (trail_point, lead_point)
        };
        let toward = if leading {
            Graph::reverse(self.points[end].edge)
        } else {
            self.points[end].edge
        };
        let reach = f64::from(self.carriages[c].bogey_spacing + 10);
        let mut scout = self.points[start];
        let mut found = None;
        scout.travel_signed(
            g,
            if leading { -reach } else { reach },
            |_, candidates| follow(g, toward, candidates),
            |nodes| {
                for node in nodes {
                    if node.dim == dim {
                        found = Some(node);
                    }
                }
                true
            },
        );
        self.dimensional(c, dim).pivot = found;
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Network, Place};
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::assembly::layout;
    use crate::trains::carriage::{Bogey, BogeySize};
    use crate::trains::motion::Motion;
    use crate::trains::navigation::Control;
    use crate::trains::test_support::{portal_railway, push, structure};

    fn in_level(dim: usize, x: i32) -> Place {
        Place {
            dim,
            pos: [x, 64, 0],
        }
    }

    /// The train of one carriage on two bogeys 3 apart (wheels 31, 29, 28 and 26 of the first
    /// level, its front east) on `portal_railway`.
    fn straddling_train(net: &Network) -> Train {
        let l = layout(&[0, 3], |_| structure(6, &[0, 3], true)).expect("assembles");
        Train::assembled(
            net,
            0,
            [30.5, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &l,
            &[Bogey::SMALL; 2],
        )
        .expect("on the track")
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        distance(a, b) < 1.0e-4
    }

    #[test]
    fn a_carriage_over_a_portal_is_in_both_levels_with_its_anchors_beyond_the_portal() {
        let r = portal_railway();
        let g = &r.net.graph;
        let mut t = straddling_train(&r.net);
        assert_eq!(t.presence.len(), 1);
        assert_eq!(t.presence[0].len(), 1);
        assert!(!t.present_in_multiple_dimensions(0));
        assert!(t.can_disassemble(g, [1, 0]));
        // 12.25 along: the front bogey's wheels at 102.25 and 100.25 of the second level, the
        // back bogey's at 40.25 and 38.25 of the first, the portal (41 and 100) between them.
        t.travel(g, 12.25, &mut Control::Steer(0), false);
        assert_eq!(t.presence[0].len(), 2);
        assert!(t.present_in_multiple_dimensions(0));
        assert!(!t.can_disassemble(g, [1, 0]));
        let beyond = t.presence[0].iter().find(|d| d.dim == 1).unwrap();
        // The front bogey wholly there: its anchor at 101.25, a block up; the back one's on the
        // line from the front wheel to the portal's node, 4 from the wheel (98.25).
        assert!(near(beyond.position_anchor.unwrap(), [101.25, 65.0, 0.5]));
        assert!(near(
            beyond.rotation_anchors[0].unwrap(),
            [101.25, 65.0, 0.5]
        ));
        assert!(near(
            beyond.rotation_anchors[1].unwrap(),
            [98.25, 65.0, 0.5]
        ));
        assert_eq!(beyond.pivot.unwrap().at, [100.0, 64.0, 0.5]);
        // 2.25 of the 5 between the outer wheels' ends is across: the leading anchor 0.45 of a
        // carriage from the portal, the trailing one 0.55, so 0.55 of it is shown fading out.
        assert!((beyond.cutoff - 0.55).abs() < 1.0e-6);
        assert_eq!(beyond.min_allowed_local_coord(3), -2);
        assert_eq!(beyond.max_allowed_local_coord(3), i32::MAX);
        let behind = t.presence[0].iter().find(|d| d.dim == 0).unwrap();
        assert!(near(behind.position_anchor.unwrap(), [42.25, 65.0, 0.5]));
        assert!(near(
            behind.rotation_anchors[0].unwrap(),
            [42.25, 65.0, 0.5]
        ));
        assert!(near(
            behind.rotation_anchors[1].unwrap(),
            [39.25, 65.0, 0.5]
        ));
        assert_eq!(behind.pivot.unwrap().at, [41.0, 64.0, 0.5]);
        assert!((behind.cutoff + 0.45).abs() < 1.0e-6);
        assert_eq!(behind.min_allowed_local_coord(3), i32::MIN);
        assert_eq!(behind.max_allowed_local_coord(3), -1);
        // The bogeys keep their spacing in the stress: it is the bogey spacing while in two levels.
        assert_eq!(t.anchor_diff(g, 0), 3.0);
    }

    /// Another mod's small bogey with wheels `spacing` apart.
    fn spaced(spacing: f64) -> Bogey {
        use crate::trains::carriage::AddonBogey;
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
    fn a_carriage_over_a_portal_on_bogeys_of_unequal_wheel_spacings_takes_each_half_its_own() {
        use crate::trains::assembly::layout_spaced;
        let r = portal_railway();
        let g = &r.net.graph;
        // Bogeys 4 apart, the leading one's wheels 3 apart, the trailing one's 1: wheels at 31.5,
        // 28.5, 26.5 and 25.5, its front east.
        let l = layout_spaced(&[0, 4], &[3.0, 1.0], |_| structure(6, &[0, 4], true)).unwrap();
        let bogeys = [spaced(3.0), spaced(1.0)];
        let mut t =
            Train::assembled(&r.net, 0, [30.5, 64.0, 0.5], [-1.0, 0.0, 0.0], &l, &bogeys).unwrap();
        // 14 along: the leading bogey's wheels at 104.5 and 101.5 of the second level (its
        // anchor 103), the trailing one's at 40.5 and 39.5 of the first (its anchor 40).
        t.travel(g, 14.0, &mut Control::Steer(0), false);
        assert!(t.present_in_multiple_dimensions(0));
        let beyond = t.presence[0].iter().find(|d| d.dim == 1).unwrap().clone();
        assert!(near(beyond.position_anchor.unwrap(), [103.0, 65.0, 0.5]));
        assert!(near(
            beyond.rotation_anchors[0].unwrap(),
            [103.0, 65.0, 0.5]
        ));
        // The trailing anchor half the leading bogey's spacing and the bogey spacing (1.5 + 4)
        // from the front wheel, toward the portal (100) and past it.
        assert!(near(beyond.rotation_anchors[1].unwrap(), [99.0, 65.0, 0.5]));
        // The anchors pushed out to the outer wheels, the leading 1.5 on, the trailing 0.5 back
        // (104.5 and 98.5), against 1.5 + 4 + 0.5: 0.75 and 0.25 of a carriage from the portal.
        assert!((beyond.cutoff - 0.25).abs() < 1.0e-5, "{}", beyond.cutoff);
        let behind = t.presence[0].iter().find(|d| d.dim == 0).unwrap().clone();
        // The leading anchor the bogey spacing and half the trailing bogey's spacing (4 + 0.5)
        // from the back wheel (39.5), toward the portal (41) and past it.
        assert!(near(behind.position_anchor.unwrap(), [44.0, 65.0, 0.5]));
        assert!(near(behind.rotation_anchors[0].unwrap(), [44.0, 65.0, 0.5]));
        assert!(near(behind.rotation_anchors[1].unwrap(), [40.0, 65.0, 0.5]));
        // 45.5 and 39.5 from the portal at 41: 0.75 and 0.25, so 0.75 of it fades in.
        assert!((behind.cutoff + 0.75).abs() < 1.0e-5, "{}", behind.cutoff);
    }

    #[test]
    fn a_carriage_on_one_bogey_over_a_portal_pivots_by_its_own_wheel_spacing() {
        use crate::trains::assembly::layout_spaced;
        let r = portal_railway();
        let g = &r.net.graph;
        // One bogey whose wheels are 3 apart, at 31.5 and 28.5, its front east.
        let l = layout_spaced(&[0], &[3.0], |_| structure(3, &[0], true)).unwrap();
        let mut t = Train::assembled(
            &r.net,
            0,
            [30.5, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &l,
            &[spaced(3.0)],
        )
        .unwrap();
        // 11 along: its front wheel at 101.5 of the second level, its back one at 39.5 of the
        // first.
        t.travel(g, 11.0, &mut Control::Steer(0), false);
        assert!(t.present_in_multiple_dimensions(0));
        let beyond = t.presence[0].iter().find(|d| d.dim == 1).unwrap().clone();
        // Its anchor half its spacing on from the wheel toward the portal; the wheel across the
        // portal its whole spacing (`pivoted(.., leadingWheelSpacing)`).
        assert!(near(beyond.position_anchor.unwrap(), [100.0, 65.0, 0.5]));
        assert!(near(
            beyond.rotation_anchors[0].unwrap(),
            [101.5, 65.0, 0.5]
        ));
        assert!(near(beyond.rotation_anchors[1].unwrap(), [98.5, 65.0, 0.5]));
        assert!((beyond.cutoff - 0.5).abs() < 1.0e-5, "{}", beyond.cutoff);
        let behind = t.presence[0].iter().find(|d| d.dim == 0).unwrap().clone();
        assert!(near(behind.position_anchor.unwrap(), [41.0, 65.0, 0.5]));
        assert!(near(behind.rotation_anchors[0].unwrap(), [42.5, 65.0, 0.5]));
        assert!(near(behind.rotation_anchors[1].unwrap(), [39.5, 65.0, 0.5]));
        assert!((behind.cutoff + 0.5).abs() < 1.0e-5, "{}", behind.cutoff);
    }

    #[test]
    fn a_level_a_carriage_has_left_is_dropped_after_a_few_ticks() {
        let r = portal_railway();
        let g = &r.net.graph;
        let mut t = straddling_train(&r.net);
        t.travel(g, 16.25, &mut Control::Steer(0), false);
        // Every wheel is in the second level now, the first level still counted. Both have
        // their displays (`entity != null`).
        assert_eq!(t.presence[0].len(), 2);
        assert!(t.points.iter().all(|p| p.dim(g) == 1));
        for d in &mut t.presence[0] {
            d.shown = true;
        }
        for _ in 0..4 {
            t.manage_entities(g);
            assert_eq!(t.presence[0].len(), 2);
        }
        assert!(!t.can_disassemble(g, [1, 0]));
        t.manage_entities(g);
        assert_eq!(t.presence[0].len(), 1);
        assert_eq!(t.presence[0][0].dim, 1);
        assert!(t.can_disassemble(g, [1, 0]));
        // A level a point is in is never dropped.
        for _ in 0..10 {
            t.manage_entities(g);
        }
        assert_eq!(t.presence[0].len(), 1);
    }

    #[test]
    fn a_level_with_no_display_yet_is_dropped_at_once() {
        // `Carriage.manageEntities`: `entity == null && discard` removes the entry at once.
        let r = portal_railway();
        let g = &r.net.graph;
        let mut t = straddling_train(&r.net);
        t.travel(g, 16.25, &mut Control::Steer(0), false);
        assert_eq!(t.presence[0].len(), 2);
        t.presence[0].iter_mut().find(|d| d.dim == 1).unwrap().shown = true;
        t.manage_entities(g);
        // The first level had none: gone. The second has, and no wheel left it.
        assert_eq!(t.presence[0].len(), 1);
        assert_eq!(t.presence[0][0].dim, 1);
    }

    #[test]
    fn the_blocks_a_cutoff_hides_are_those_outside_it_and_on_its_seam() {
        assert!(!LocalRange::WHOLE.hides(0) && !LocalRange::WHOLE.hides(i32::MAX));
        // Fading out at the front (`min` -2 for a spacing of 3 at 0.55): -2 is on the seam.
        let beyond = LocalRange {
            min: -2,
            max: i32::MAX,
        };
        assert_eq!(
            [-3, -2, -1, 0, 5].map(|c| beyond.hides(c)),
            [true, true, false, false, false]
        );
        let behind = LocalRange {
            min: i32::MIN,
            max: -1,
        };
        assert_eq!(
            [-3, -2, -1, 0].map(|c| behind.hides(c)),
            [false, false, true, true]
        );
        // A carriage whole in one level hides nothing; the same range both ways hides all.
        let none = LocalRange {
            min: i32::MAX,
            max: i32::MAX,
        };
        assert!(none.hides(0) && none.hides(i32::MIN));
    }

    #[test]
    fn a_cutoff_draws_its_edges_as_the_seam_and_nothing_beyond_them() {
        let beyond = LocalRange {
            min: -2,
            max: i32::MAX,
        };
        assert_eq!(
            [-3, -2, -1, 5].map(|c| beyond.slice(c)),
            [Slice::Hidden, Slice::Seam, Slice::Shown, Slice::Shown]
        );
        let behind = LocalRange {
            min: i32::MIN,
            max: -1,
        };
        assert_eq!(
            [-3, -2, -1, 0].map(|c| behind.slice(c)),
            [Slice::Shown, Slice::Shown, Slice::Seam, Slice::Hidden]
        );
        assert_eq!(LocalRange::WHOLE.slice(0), Slice::Shown);
    }

    #[test]
    fn each_level_of_a_straddling_carriage_keeps_the_blocks_on_its_side_of_the_portal_plane() {
        // The leading anchor ends `travel - 11` past the second level's portal plane; a block `c`
        // has its centre `c` blocks ahead of that anchor, so it is across the plane when `c` is
        // more than minus that distance.
        for (spacing, travel, beyond, behind) in [
            (3, 12.25, vec![-1, 0, 1], vec![-4, -3, -2]),
            (
                7,
                14.25,
                (-3..=1).collect(),
                (-8..=-4).collect::<Vec<i32>>(),
            ),
        ] {
            let r = portal_railway();
            let g = &r.net.graph;
            let l =
                layout(&[0, spacing], |_| structure(8, &[0, spacing], true)).expect("assembles");
            let mut t = Train::assembled(
                &r.net,
                0,
                [30.5, 64.0, 0.5],
                [-1.0, 0.0, 0.0],
                &l,
                &[Bogey::SMALL; 2],
            )
            .expect("on the track");
            t.travel(g, travel, &mut Control::Steer(0), false);
            assert!(t.present_in_multiple_dimensions(0));
            let kept = |dim: usize| -> Vec<i32> {
                (-spacing - 1..=1)
                    .filter(|c| !t.level_range(0, dim).hides(*c))
                    .collect()
            };
            let (first, second) = (kept(0), kept(1));
            assert_eq!(first, behind, "spacing {spacing}");
            assert_eq!(second, beyond, "spacing {spacing}");
            assert!(first.iter().all(|c| !second.contains(c)));
        }
    }

    #[test]
    fn a_range_holds_its_ends_which_a_cutoff_hides() {
        let beyond = LocalRange {
            min: -2,
            max: i32::MAX,
        };
        assert_eq!(
            [-3, -2, 0, i32::MAX].map(|c| beyond.contains(c)),
            [false, true, true, true]
        );
        assert!(LocalRange::WHOLE.contains(i32::MIN));
    }

    #[test]
    fn a_rider_leaves_a_level_whose_range_no_longer_holds_its_seat_for_the_other_level() {
        let r = portal_railway();
        let g = &r.net.graph;
        let mut t = straddling_train(&r.net);
        t.travel(g, 12.25, &mut Control::Steer(0), false);
        // The second level shows from -2 on, the first up to -1.
        assert_eq!(
            [-3, -2, 0].map(|c| t.rider_leaves(0, 1, c)),
            [true, false, false]
        );
        assert_eq!(
            [-2, -1, 0].map(|c| t.rider_leaves(0, 0, c)),
            [false, false, true]
        );
        // Taken to the portal's node in the other level.
        assert_eq!(t.across_to(0, 0), Some((1, [100.0, 64.0, 0.5])));
        assert_eq!(t.across_to(0, 1), Some((0, [41.0, 64.0, 0.5])));
        // A level the carriage is not in lets every rider off.
        assert!(t.rider_leaves(0, 2, 0));
    }

    #[test]
    fn a_range_that_changed_is_told_only_for_the_tick_it_changed_in() {
        let mut r = portal_railway();
        let train = straddling_train(&r.net);
        let i = push(&mut r, train);
        r.trains[i].train.speed = 0.9;
        let mut events = Vec::new();
        for _ in 0..200 {
            r.tick(&mut events);
            if r.trains[i].train.present_in_multiple_dimensions(0) {
                break;
            }
        }
        assert!(r.trains[i].train.present_in_multiple_dimensions(0));
        assert!(
            r.trains[i].train.presence[0]
                .iter()
                .any(|d| d.range_changed)
        );
        r.trains[i].train.speed = 0.0;
        r.tick(&mut events);
        assert!(
            r.trains[i].train.presence[0]
                .iter()
                .all(|d| !d.range_changed)
        );
    }

    #[test]
    fn a_block_is_along_the_carriage_by_the_way_its_train_faced_and_a_bogey_by_create_s_sign() {
        // `isHiddenInPortal(BlockPos)`: the axis's coordinate times minus the assembly
        // direction's step, the assembly direction being opposite the heading.
        assert_eq!(block_coord([1, 0], [3, 7, 5]), 3);
        assert_eq!(block_coord([-1, 0], [3, 7, 5]), -3);
        assert_eq!(block_coord([0, 1], [3, 7, 5]), 5);
        assert_eq!(block_coord([0, -1], [3, 7, 5]), -5);
        // `CarriageContraptionVisual`: the trailing bogey at spacing times the step of the
        // assembly direction's counterclockwise side (west -> south +1, east -> north -1,
        // north -> west -1, south -> east +1), the leading one at 0.
        assert_eq!(
            [[1, 0], [-1, 0], [0, 1], [0, -1]].map(|h| bogey_coord(h, 3, false)),
            [3, -3, -3, 3]
        );
        assert_eq!(bogey_coord([0, 1], 3, true), 0);
    }

    #[test]
    fn a_carriage_over_a_portal_has_a_pose_in_each_level_it_is_in() {
        let mut r = portal_railway();
        let mut t = straddling_train(&r.net);
        t.travel(&r.net.graph, 12.25, &mut Control::Steer(0), false);
        let g = &r.net.graph;
        let east = [1.0, 0.0, 0.0];
        // Its anchors a block over the track: the pivot is under the leading anchor.
        let (pivot, front) = t.level_pose(g, 0, 1, [1, 0]).unwrap();
        assert!(near(pivot, [101.25, 64.0, 0.5]) && near(front, east));
        let (pivot, front) = t.level_pose(g, 0, 0, [1, 0]).unwrap();
        assert!(near(pivot, [42.25, 64.0, 0.5]) && near(front, east));
        assert_eq!(t.level_pose(g, 0, 2, [1, 0]), None);
        // The leading bogey is in the second level and drawn there where it is; in the first it
        // is carried with the carriage. The trailing one, the other way about.
        let pose = |b, dim| t.level_bogey_pose(g, 0, b, dim, [1, 0]).unwrap();
        assert!(near(pose(0, 1).0, [101.25, 64.0, 0.5]));
        assert!(near(pose(0, 0).0, [42.25, 64.0, 0.5]));
        assert!(near(pose(1, 0).0, [39.25, 64.0, 0.5]));
        assert!(near(pose(1, 1).0, [98.25, 64.0, 0.5]));
        assert_eq!(
            t.level_range(0, 1),
            LocalRange {
                min: -2,
                max: i32::MAX
            }
        );
        assert_eq!(
            t.level_range(0, 0),
            LocalRange {
                min: i32::MIN,
                max: -1
            }
        );
        assert_eq!(t.level_range(0, 2), LocalRange::WHOLE);
        // Both levels have the train; a third does not.
        let i = push(&mut r, t);
        assert!([0, 1].iter().all(|d| r.present_in(*d).count() == 1));
        assert_eq!(r.present_in(2).count(), 0);
        // And clients of each level get its pose there, with what shows, or none.
        r.trains[i].cars = vec![vec![([0, 0, 0], 7)]];
        let [m0, m1, m2] = [0, 1, 2].map(|d| r.trains[i].motion(&r.net, 0, true, d));
        assert_eq!(
            m0.cars[0].unwrap().range,
            LocalRange {
                min: i32::MIN,
                max: -1
            }
        );
        assert_eq!(
            m1.cars[0].unwrap().range,
            LocalRange {
                min: -2,
                max: i32::MAX
            }
        );
        assert!(near(m1.cars[0].unwrap().pose.at, [101.25, 64.0, 0.5]));
        assert!(near(m0.cars[0].unwrap().pose.at, [42.25, 64.0, 0.5]));
        assert_eq!(m2.cars, [None]);
        assert_eq!(m1.shapes, [(0, true)]);
        // Each level's bogeys: the cutoff of level 0 (range max -1) hides the leading bogey
        // (coordinate 0) and the trailing one (+3); level 1 (range min -2) shows both, the
        // leading at its own anchor, the trailing carried with the carriage 3 blocks behind the
        // pivot (`CarriageContraptionEntityRenderer.translateBogey`); level 2 has neither.
        let bogey = |m: &Motion, b: usize| m.bogeys[b].expect("in the level");
        assert!([0, 1].iter().all(|b| !bogey(&m0, *b).shown));
        assert!([0, 1].iter().all(|b| bogey(&m1, *b).shown));
        assert_eq!(m2.bogeys, [None, None]);
        assert_eq!(bogey(&m1, 0).size, BogeySize::Small);
        assert!(near(bogey(&m1, 0).pose.at, [101.25, 64.0, 0.5]));
        assert!(near(bogey(&m1, 1).pose.at, [98.25, 64.0, 0.5]));
        let mut fixed = m1.clone();
        fixed.bogeys[1] = None;
        assert_eq!(Motion::decode(&fixed.encode()), Ok(fixed));
        for m in [m0, m1, m2] {
            assert_eq!(Motion::decode(&m.encode()), Ok(m));
        }
    }

    #[test]
    fn a_carriage_in_two_levels_cannot_go_on_over_a_second_portal() {
        // Level 0 to 40, level 1 only 3 blocks long (100 to 103), then level 2 from 200.
        let mut r = portal_railway();
        for x in 103..141 {
            r.remove(in_level(1, x));
        }
        r.set_track(in_level(1, 102), TrackShape::Te);
        let b = in_level(2, 200);
        for x in 201..240 {
            r.set_track(in_level(2, x), TrackShape::Xo);
        }
        r.set_track(b, TrackShape::Tw);
        r.set_portal(in_level(1, 102), Some(b));
        r.set_portal(b, Some(in_level(1, 102)));
        let curves = Curves::default();
        r.ensure([(0, &curves), (1, &curves), (2, &curves)].into_iter());
        let g = &r.net.graph;
        let mut t = straddling_train(&r.net);
        t.travel(g, 10.5, &mut Control::Steer(0), false);
        assert_eq!(t.presence[0].len(), 2);
        // The front wheel comes to the end of the second level at 103 and is held there, the
        // carriage being in two levels already.
        assert!(t.status.take().is_empty());
        let (_, blocked, _) = t.travel(g, 5.0, &mut Control::Steer(0), false);
        assert!(blocked);
        let told = crate::trains::Said::Bad("double_portal");
        assert_eq!(t.status.take(), [told]);
        assert_eq!(t.points[0].dim(g), 1);
        assert!((t.points[0].at(g)[0] - 103.0).abs() < 1.0e-9);
        assert_eq!(t.presence[0].len(), 2);
        // Alone in one level, it goes on over the same portal.
        let mut lone = Train::on_bogeys(&r.net, &[in_level(1, 101)], [1.0, 0.0, 0.0]).unwrap();
        lone.travel(g, 3.0, &mut Control::Steer(0), false);
        assert_eq!(lone.points[0].dim(g), 2);
    }
}
