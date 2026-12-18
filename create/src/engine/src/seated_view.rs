//! What sitting on a moving structure does to its rider's view: it turns with the structure
//! (`ContraptionPlayerPassengerRotation`), and on a train the third-person camera moves away
//! (`CameraDistanceModifier`). Create has settings for both; here they are its defaults, turning
//! (`CClient.rotateWhenSeated`) and [`MOUNTED_ZOOM`].

use crate::arm::angle_lerp;
use crate::collider::Pose;
use crate::kinetics::Axis;
use crate::mounted::shortest_angle_diff;
use crate::train_controls::Frame;
use crate::train_hud::Lerped;

/// `CClient.mountedZoomMultiplier`'s default.
pub const MOUNTED_ZOOM: f32 = 3.0;

/// How a structure is turned, as its rider's view follows it, in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facing {
    pub yaw: f64,
    pub pitch: f64,
}

impl Facing {
    /// A carriage's `getViewYRot` and `getViewXRot`. `Carriage.alignEntity` has it turned half
    /// round and tilted down as its front climbs.
    pub fn carriage(frame: &Frame) -> Facing {
        let [x, z] = frame.heading.map(f64::from);
        Facing {
            yaw: frame.yaw + (-z).atan2(x).to_degrees() - 180.0,
            pitch: -frame.pitch,
        }
    }

    /// `ControlledContraptionEntity.getRotationState().yRotation`: only a turn about up counts.
    pub fn anchored(pose: &Pose) -> Facing {
        let about_up = pose.turns.iter().filter(|(axis, _)| *axis == Axis::Y);
        Facing {
            yaw: about_up.map(|(_, deg)| deg).sum(),
            pitch: 0.0,
        }
    }

    /// `OrientedContraptionEntity.getRotationState().yRotation`, `partial` of the way from the last
    /// tick's `yaw` and `pitch` to this one's. One that is tilted as well as turned has its turn
    /// in `secondYRotation`, which the view does not follow.
    pub fn cart(yaw: [f32; 2], pitch: [f32; 2], initial: f32, partial: f32) -> Facing {
        let turn = |i: usize| {
            if pitch[i] != 0.0 && yaw[i] != 0.0 {
                initial
            } else {
                initial - yaw[i]
            }
        };
        Facing {
            yaw: f64::from(angle_lerp(partial, turn(0), turn(1))),
            pitch: 0.0,
        }
    }
}

/// `ContraptionPlayerPassengerRotation`: the seat its player is on and how that was turned in the
/// last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SeatedView {
    last: Option<(u32, Facing)>,
}

impl SeatedView {
    /// The player is on no seat.
    pub fn left(&mut self) {
        self.last = None;
    }

    /// A frame on seat `seat`, whose structure is turned `now`. `look` is the player's yaw and
    /// pitch; the answer is what they become, none while they stay.
    pub fn frame(&mut self, seat: u32, now: Facing, look: [f32; 2]) -> Option<[f32; 2]> {
        let (_, was) = self.last.replace((seat, now)).filter(|(s, _)| *s == seat)?;
        let yaw = shortest_angle_diff(now.yaw, was.yaw);
        let mut pitch = shortest_angle_diff(now.pitch, was.pitch);
        let from_behind = shortest_angle_diff(f64::from(look[0]), -now.yaw - 90.0).abs();
        if from_behind > 120.0 {
            pitch = -pitch;
        } else if from_behind > 60.0 {
            pitch = 0.0;
        }
        (yaw != 0.0 || pitch != 0.0).then_some([look[0] + yaw, look[1] + pitch])
    }
}

/// `CameraDistanceModifier`, with the vehicle that set it (`ClientEvents.onMount`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraZoom {
    multiplier: Lerped,
    target: f32,
    speed: f32,
    /// The player's vehicle, and whether it is known to be a carriage's seat.
    vehicle: Option<(u32, bool)>,
}

impl Default for CameraZoom {
    fn default() -> CameraZoom {
        CameraZoom {
            multiplier: Lerped::resting(1.0),
            target: 1.0,
            speed: 0.1,
            vehicle: None,
        }
    }
}

impl CameraZoom {
    pub fn zoom_out(&mut self, multiplier: f32) {
        (self.target, self.speed) = (multiplier, 0.075);
    }

    pub fn reset(&mut self) {
        (self.target, self.speed) = (1.0, 0.1);
    }

    /// A tick with the player on `vehicle`, and whether that is a carriage's seat, which may come
    /// to be known after they are on it.
    pub fn tick(&mut self, vehicle: Option<(u32, bool)>) {
        let was = self.vehicle;
        let same = was.filter(|w| vehicle.is_some_and(|v| v.0 == w.0));
        if was.is_some() && same.is_none() {
            self.reset();
        }
        let boarded = same.is_some_and(|w| w.1);
        self.vehicle = vehicle.map(|(id, on_carriage)| (id, on_carriage || boarded));
        if !boarded && self.vehicle.is_some_and(|v| v.1) {
            self.zoom_out(MOUNTED_ZOOM);
        }
        self.multiplier.chase(self.target, self.speed);
    }

    /// The player leaves the world. The camera eases back once there is one again.
    pub fn logged_out(&mut self) {
        self.vehicle = None;
        self.reset();
    }

    /// `getMultiplier`.
    pub fn multiplier(&self, partial: f32) -> f32 {
        self.multiplier.get(partial)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EAST: [i32; 2] = [1, 0];

    fn carriage(yaw: f64, pitch: f64, heading: [i32; 2]) -> Facing {
        Facing::carriage(&Frame {
            pivot: [0.0; 3],
            yaw,
            pitch,
            heading,
        })
    }

    /// The player's yaw that looks along `v`.
    fn looking(v: [f64; 3]) -> f32 {
        (-v[0]).atan2(v[2]).to_degrees() as f32
    }

    fn off(a: f32, b: f32) -> f32 {
        shortest_angle_diff(f64::from(a), f64::from(b)).abs()
    }

    /// The look after a ride through `frames`.
    fn ride(frames: impl IntoIterator<Item = Facing>, mut look: [f32; 2]) -> [f32; 2] {
        let mut view = SeatedView::default();
        for f in frames {
            look = view.frame(1, f, look).unwrap_or(look);
        }
        look
    }

    #[test]
    fn a_look_stays_where_it_was_on_the_carriage_round_bends_both_ways() {
        for heading in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
            for bend in [90.0, -90.0, 360.0, -450.0] {
                for side in [0.0, 37.0, 90.0, 180.0, -120.0] {
                    let frame = |yaw| Frame {
                        pivot: [0.0; 3],
                        yaw,
                        pitch: 0.0,
                        heading,
                    };
                    let front = |yaw| looking(frame(yaw).axes()[2]);
                    let turns = (0..=200).map(|i| bend * f64::from(i) / 200.0);
                    let end = ride(
                        turns.map(|yaw| Facing::carriage(&frame(yaw))),
                        [front(0.0) + side, 10.0],
                    );
                    let kept = off(end[0], front(bend) + side);
                    assert!(kept < 0.01, "{heading:?} {bend} {side}: {kept}");
                    assert_eq!(end[1], 10.0);
                }
            }
        }
    }

    #[test]
    fn a_turn_past_half_round_goes_the_short_way() {
        for (from, to) in [(179.0, -179.0), (-179.0, 179.0), (359.0, 361.0)] {
            let end = ride([from, to].map(|y| carriage(y, 0.0, EAST)), [170.0, 0.0]);
            let by = if from < to && to < 180.0 { 2.0 } else { -2.0 };
            assert!((end[0] - 170.0 - by).abs() < 1.0e-4, "{from} {to}: {end:?}");
        }
    }

    #[test]
    fn a_climb_tips_a_look_ahead_up_one_behind_down_and_one_aside_not_at_all() {
        let front = looking([1.0, 0.0, 0.0]);
        let climb = || (0..=45).map(|p| carriage(0.0, f64::from(p), EAST));
        for (side, pitch) in [
            (0.0, -45.0),
            (59.0, -45.0),
            (-59.0, -45.0),
            (61.0, 0.0),
            (-90.0, 0.0),
            (119.0, 0.0),
            (121.0, 45.0),
            (180.0, 45.0),
        ] {
            let end = ride(climb(), [front + side, 0.0]);
            assert!((end[1] - pitch).abs() < 1.0e-3, "{side}: {end:?}");
            assert_eq!(end[0], front + side);
            let back = ride(climb().chain(climb().rev()), [front + side, 5.0]);
            assert!((back[1] - 5.0).abs() < 1.0e-3, "{side}: {back:?}");
        }
    }

    #[test]
    fn nothing_turns_on_a_straight_line_or_at_a_standstill() {
        let mut view = SeatedView::default();
        for _ in 0..10_000 {
            let still = carriage(33.3, 12.1, EAST);
            assert_eq!(view.frame(1, still, [71.7, 3.0]), None);
        }
        // A carriage that shakes by what a message rounds leaves the look where it was.
        let shaken = (0..=10_000).map(|i| carriage(f64::from(i % 2) * 1.0e-3, 0.0, EAST));
        assert!(off(ride(shaken, [71.7, 3.0])[0], 71.7) < 0.01);
    }

    #[test]
    fn the_mouse_turns_the_look_as_well() {
        let mut view = SeatedView::default();
        let mut look = [0.0, 0.0];
        for i in 0..=90 {
            look = view
                .frame(1, carriage(f64::from(i), 0.0, EAST), look)
                .unwrap_or(look);
            look[0] += 0.5;
        }
        assert!((look[0] - (45.5 - 90.0)).abs() < 1.0e-3, "{look:?}");
    }

    #[test]
    fn another_seat_or_sitting_down_again_starts_from_how_that_one_is_turned() {
        let mut view = SeatedView::default();
        let look = [10.0, 0.0];
        assert_eq!(view.frame(1, carriage(0.0, 0.0, EAST), look), None);
        assert_eq!(view.frame(2, carriage(90.0, 0.0, EAST), look), None);
        view.left();
        assert_eq!(view.frame(2, carriage(-90.0, 20.0, EAST), look), None);
        assert!(view.frame(2, carriage(-91.0, 20.0, EAST), look).is_some());
    }

    #[test]
    fn a_bearing_turns_the_look_only_about_up() {
        let turned = |axis, deg| Facing::anchored(&Pose::turned([0; 3], axis, deg));
        let end = ride((0..=30).map(|d| turned(Axis::Y, f64::from(d))), [5.0, 0.0]);
        assert!((end[0] + 25.0).abs() < 1.0e-3, "{end:?}");
        for axis in [Axis::X, Axis::Z] {
            let turns = (0..=30).map(|d| turned(axis, f64::from(d)));
            assert_eq!(ride(turns, [5.0, 0.0]), [5.0, 0.0]);
        }
        let slid = Facing::anchored(&Pose::translated([3.0, 4.0, 5.0]));
        assert_eq!(slid, Facing::default());
    }

    #[test]
    fn a_cart_turns_the_look_between_ticks_and_not_by_its_tilt() {
        let cart = |yaw, pitch, partial| Facing::cart(yaw, pitch, 90.0, partial);
        assert_eq!(cart([350.0, 10.0], [0.0; 2], 0.5).yaw, -270.0);
        let end = ride(
            [0.0, 0.5, 1.0].map(|p| cart([90.0, 102.0], [0.0; 2], p)),
            [5.0, 0.0],
        );
        assert!((end[0] - 17.0).abs() < 1.0e-3, "{end:?}");
        assert_eq!(cart([40.0; 2], [20.0; 2], 1.0).yaw, 90.0);
        assert_eq!(cart([0.0; 2], [20.0; 2], 1.0).yaw, 90.0);
    }

    fn ticks(zoom: &mut CameraZoom, n: usize, vehicle: Option<(u32, bool)>) -> f32 {
        (0..n).for_each(|_| zoom.tick(vehicle));
        zoom.multiplier(1.0)
    }

    #[test]
    fn the_camera_eases_out_on_a_carriage_and_back_off_it() {
        let mut zoom = CameraZoom::default();
        assert_eq!(ticks(&mut zoom, 5, None), 1.0);
        let out = ticks(&mut zoom, 1, Some((7, true)));
        assert!((out - 1.15).abs() < 1.0e-6);
        assert!((zoom.multiplier(0.5) - 1.075).abs() < 1.0e-6);
        let out = ticks(&mut zoom, 9, Some((7, true)));
        assert!((out - (3.0 - 2.0 * 0.925_f32.powi(10))).abs() < 1.0e-5);
        assert_eq!(ticks(&mut zoom, 300, Some((7, true))), 3.0);
        assert!((ticks(&mut zoom, 1, None) - 2.8).abs() < 1.0e-6);
        assert_eq!(ticks(&mut zoom, 300, None), 1.0);
    }

    #[test]
    fn a_seat_known_late_zooms_then_and_another_vehicle_does_not() {
        let mut zoom = CameraZoom::default();
        assert_eq!(ticks(&mut zoom, 50, Some((7, false))), 1.0);
        assert!(ticks(&mut zoom, 1, Some((7, true))) > 1.1);
        // Its seat unheard of for a while, it is still the one.
        zoom.zoom_out(5.0);
        ticks(&mut zoom, 3, Some((7, false)));
        assert_eq!(ticks(&mut zoom, 300, Some((7, true))), 5.0);
        assert_eq!(ticks(&mut zoom, 300, Some((8, false))), 1.0);
        ticks(&mut zoom, 1, Some((9, true)));
        assert_eq!(ticks(&mut zoom, 300, Some((10, true))), 3.0);
    }

    #[test]
    fn leaving_the_world_eases_back_from_where_the_camera_was() {
        let mut zoom = CameraZoom::default();
        ticks(&mut zoom, 300, Some((7, true)));
        zoom.logged_out();
        assert_eq!(zoom.multiplier(1.0), 3.0);
        assert!((ticks(&mut zoom, 1, None) - 2.8).abs() < 1.0e-6);
        assert_eq!(ticks(&mut zoom, 300, Some((7, true))), 3.0);
    }
}
