//! The bearing block entities (`MechanicalBearingBlockEntity`, and `WindmillBearingBlockEntity`
//! on top of it): the angle their structure has turned to and how it advances (`tick`), what a
//! speed change does (`onSpeedChanged`), the speed it turns at (`getAngularSpeed`), and what a
//! tick with `assembleNextTick` set decides. A tick decides by the `speed` field
//! (`getTheoreticalSpeed`), which overstress leaves, and turns by `getSpeed`, which overstress
//! zeroes.

/// `IControlContraption.RotationMode`: the movement mode on a mechanical bearing's value box, by
/// the option's index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RotationMode {
    /// `ROTATE_PLACE`: a stopped bearing puts its structure back, wherever it has turned to.
    #[default]
    RotatePlace,
    /// `ROTATE_PLACE_RETURNED`: it puts it back only near the angle it started from.
    RotatePlaceReturned,
    /// `ROTATE_NEVER_PLACE`: it keeps it together until its speed changes again.
    RotateNeverPlace,
}

impl RotationMode {
    /// `ScrollOptionBehaviour.get`: the option at `index`, the first for any other.
    pub fn from_index(index: u8) -> Self {
        match index {
            1 => Self::RotatePlaceReturned,
            2 => Self::RotateNeverPlace,
            _ => Self::RotatePlace,
        }
    }
}

/// `MechanicalBearingBlockEntity.isNearInitialAngle`.
pub fn is_near_initial_angle(angle: f32) -> bool {
    angle.abs() < 22.5 || angle.abs() > 360.0 - 22.5
}

/// `MechanicalBearingBlockEntity.tick`'s `canDisassemble`: by its movement mode, whether a
/// running bearing at speed 0 puts its structure back at `angle`.
pub fn can_disassemble(mode: RotationMode, angle: f32) -> bool {
    mode == RotationMode::RotatePlace
        || (is_near_initial_angle(angle) && mode == RotationMode::RotatePlaceReturned)
}

/// What a bearing's `tick` does first, with `assembleNextTick` set
/// (`MechanicalBearingBlockEntity.tick`, `ClockworkBearingBlockEntity.tick`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assembly {
    /// `disassemble`: a running bearing whose `speed` field is 0 puts its structure back
    /// (`canDisassemble`).
    Disassemble,
    /// `assemble`: a bearing not running takes what is in front of it.
    Assemble,
    /// Neither: a running one turns on where it is, one not running at `speed` 0 stays apart.
    Keep,
}

/// `MechanicalBearingBlockEntity.tick` with `assembleNextTick` set, for a mechanical bearing
/// (`isWindmill()` false): a running one (`running`) whose `speed` field (`theoretical`,
/// `getTheoreticalSpeed`) is 0 comes apart where its movement mode `mode` says so at `angle`;
/// one not running assembles what is in front of it unless that field is 0. The field is not
/// `getSpeed` ([`angular_speed`]), which overstress zeroes: an overstressed bearing keeps its
/// structure, standing still.
pub fn assemble_next_tick(
    running: bool,
    theoretical: f32,
    mode: RotationMode,
    angle: f32,
) -> Assembly {
    if running {
        if theoretical == 0.0 && can_disassemble(mode, angle) {
            Assembly::Disassemble
        } else {
            Assembly::Keep
        }
    } else if theoretical == 0.0 {
        Assembly::Keep
    } else {
        Assembly::Assemble
    }
}

/// `MechanicalBearingBlockEntity.getAngularSpeed`, in the rpm a [`Turn`] runs at: a mechanical
/// bearing turns at its network's `speed` (`getSpeed`), a windmill (`windmill`) at what its
/// sails `generate` (`WindmillBearingBlockEntity.getGeneratedSpeed`); neither while `speed`
/// is 0.
pub fn angular_speed(windmill: bool, generated: f32, speed: f32) -> f32 {
    if speed == 0.0 {
        0.0
    } else if windmill {
        generated
    } else {
        speed
    }
}

/// `MechanicalBearingBlockEntity.onSpeedChanged`: the speed changed sign from a turning one
/// (`Math.signum(prevSpeed) != Math.signum(getSpeed()) && prevSpeed != 0`; Java's `signum` of
/// zero is zero, so a stop counts).
pub fn sign_changed(previous: f32, speed: f32) -> bool {
    let signum = |v: f32| if v == 0.0 { 0.0 } else { v.signum() };
    previous != 0.0 && signum(previous) != signum(speed)
}

/// `Math.round(float)`, `floor(a + 1/2)` summed in `f64`: the sum in `f32` can round past a half.
fn java_round(a: f32) -> f32 {
    (f64::from(a) + 0.5).floor() as f32
}

/// `MechanicalBearingBlockEntity.angle` (`write`'s `Angle`): the field as it stands after the
/// bearing's tick at `since`, and the speed the structure turns at from there, for a windmill as
/// much as a mechanical bearing. Each tick steps it ([`Turn::settle`]), so a speed change finds
/// it where Java's `onSpeedChanged` does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub angle: f32,
    pub since: i64,
    pub rpm: f32,
    /// `sequencedAngleLimit`: the degrees it may still turn from `since` (a sequenced
    /// gearshift's or valve handle's turn), none for no limit.
    pub limit: Option<f32>,
}

impl Turn {
    /// The angle after the bearing's tick at `now`: `angle += convertToAngular(speed)` each
    /// tick, `% 360`, each tick's turn held to the limit left, which it uses up.
    pub fn angle_at(&self, now: i64) -> f32 {
        (self.angle + self.turned(now)) % 360.0
    }

    /// The degrees turned from `since` to `now`. A limit that is NaN or below zero leaves no
    /// turn (`clamp` panics on both).
    fn turned(&self, now: i64) -> f32 {
        let d =
            crate::kinetics::convert_to_angular(self.rpm) * now.saturating_sub(self.since) as f32;
        match self.limit {
            Some(l) => {
                let l = l.max(0.0);
                d.clamp(-l, l)
            }
            None => d,
        }
    }

    /// `MechanicalBearingBlockEntity.tick`'s step, each tick of the bearing: the angle goes on one
    /// tick's turn, however long the bearing had no tick (its chunk away or not ticking), as
    /// Java's `angle` field does.
    pub fn step(&mut self, now: i64) {
        self.since = self.since.max(now - 1);
        self.settle(now);
    }

    /// The angle, and what is left of the limit, as they are at `now`.
    pub fn settle(&mut self, now: i64) {
        let rpm = self.rpm;
        self.rebase(now, rpm);
    }

    /// `MechanicalBearingBlockEntity.onSpeedChanged(prevSpeed)`, at the change: the bearing's
    /// speed went from `previous` to `speed`. Where that changed sign from a turning one
    /// ([`sign_changed`]) and the structure is not stalled (`isStalled`), `angle` is rounded to
    /// whole degrees (`angle = Math.round(angle)`); a stalled one holds it, as it holds its
    /// turn. From here the structure turns at `angular` ([`angular_speed`]).
    pub fn speed_changed(&mut self, previous: f32, speed: f32, angular: f32, stalled: bool) {
        self.rpm = if stalled { 0.0 } else { angular };
        if !stalled && sign_changed(previous, speed) {
            self.angle = java_round(self.angle);
        }
    }

    /// `isStalled` began or ended at `now`: from then the structure turns at `rpm`. What is left
    /// of the limit goes on.
    pub fn rebase(&mut self, now: i64, rpm: f32) {
        let now = now.max(self.since);
        let turned = self.turned(now);
        self.angle = (self.angle + turned) % 360.0;
        self.limit = self.limit.map(|l| (l - turned.abs()).max(0.0));
        self.since = now;
        self.rpm = rpm;
    }

    /// Whether an addon hinge, last asked to turn at the signed speed `asked`, needs no change to
    /// head for `target` at `rpm`: it heads or stands there already, or `rpm` is 0 and it is at
    /// rest.
    pub fn heads_already(&self, now: i64, asked: f32, target: f32, rpm: f32) -> bool {
        /// How close two angles are to be the same target, in degrees.
        const SAME: f32 = 1e-4;
        let mut at = *self;
        at.rebase(now, at.rpm);
        let left = at.limit.unwrap_or(0.0);
        if asked == 0.0 || left == 0.0 {
            return rpm == 0.0 || shortest_turn(at.angle, target).abs() <= SAME;
        }
        let end = at.angle + left.copysign(asked);
        asked.abs() == rpm && shortest_turn(end, target).abs() <= SAME
    }

    /// An addon hinge heads for `target` degrees (`create::api::contraptions::hinge::turn_to`):
    /// from where it stands at `now`, the short way round, at `rpm` (a magnitude), as a sequenced
    /// gearshift's turn does: its speed signed toward the target and its limit the degrees to
    /// go, so it stops there by itself, on its clients too. Its angle is kept in `(-180, 180]`.
    /// The signed speed it turns at, 0 when it is there or `rpm` is 0.
    pub fn head_for(&mut self, now: i64, target: f32, rpm: f32) -> f32 {
        self.rebase(now, 0.0);
        self.angle = normalize_angle(self.angle);
        let delta = shortest_turn(self.angle, target);
        let signed = if delta == 0.0 || rpm == 0.0 {
            0.0
        } else {
            rpm.abs().copysign(delta)
        };
        self.rpm = signed;
        self.limit = Some(delta.abs());
        signed
    }
}

/// `angle` degrees brought into `(-180, 180]`, the same way round.
pub fn normalize_angle(angle: f32) -> f32 {
    let a = angle % 360.0;
    let a = if a > 180.0 {
        a - 360.0
    } else if a <= -180.0 {
        a + 360.0
    } else {
        a
    };
    // No negative zero.
    a + 0.0
}

/// The turn from `from` to `to` degrees the short way round, in `(-180, 180]`: half a turn
/// goes the positive way.
pub fn shortest_turn(from: f32, to: f32) -> f32 {
    normalize_angle(to - from)
}

/// What an addon hinge's structure keeps of its own (`create::api::contraptions::hinge`) beside
/// a mechanical bearing's: the way its block faced as it assembled, which it turns about and
/// lands by (an addon block has no Create state to read it from), and the signed speed it turns
/// toward its target at while no actor holds it, so it goes on after a stall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hinge {
    pub facing: crate::kinetics::Dir,
    pub rpm: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_normalize_into_a_half_turn_either_way() {
        for (a, n) in [
            (0.0, 0.0),
            (-0.0, 0.0),
            (180.0, 180.0),
            (-180.0, 180.0),
            (190.0, -170.0),
            (-190.0, 170.0),
            (360.0, 0.0),
            (540.0, 180.0),
            (-725.0, -5.0),
        ] {
            let got = normalize_angle(a);
            assert_eq!(got, n, "{a}");
            assert!(got.is_sign_positive() || got != 0.0, "{a}");
        }
        assert_eq!(shortest_turn(170.0, -170.0), 20.0);
        assert_eq!(shortest_turn(-170.0, 170.0), -20.0);
        assert_eq!(shortest_turn(0.0, 180.0), 180.0);
        assert_eq!(shortest_turn(0.0, -180.0), 180.0);
        assert_eq!(shortest_turn(10.0, 370.0), 0.0);
    }

    #[test]
    fn a_hinge_heads_for_its_target_the_short_way_and_stops_there() {
        let mut t = Turn::default();
        // 10 rpm, 3 degrees a tick, 90 degrees to go.
        assert_eq!(t.head_for(0, 90.0, 10.0), 10.0);
        assert_eq!(t.limit, Some(90.0));
        assert!((t.angle_at(10) - 30.0).abs() < 1e-4);
        assert_eq!(t.angle_at(30), 90.0);
        assert_eq!(t.angle_at(1000), 90.0, "holds there");
        // Again on the way: from where it stands, the other way.
        assert_eq!(t.head_for(10, -30.0, 20.0), -20.0);
        assert!((t.angle - 30.0).abs() < 1e-4);
        assert!((t.limit.unwrap() - 60.0).abs() < 1e-4);
        assert!((t.angle_at(1000) + 30.0).abs() < 1e-4);
        // Across the half turn: 170 to -170 is 20 the positive way.
        let mut t = Turn {
            angle: 170.0,
            ..Default::default()
        };
        assert_eq!(t.head_for(0, -170.0, 10.0), 10.0);
        assert_eq!(t.limit, Some(20.0));
        assert_eq!(normalize_angle(t.angle_at(100)), -170.0);
        // There already, or at no speed: it holds.
        assert_eq!(t.head_for(100, 190.0, 10.0), 0.0);
        assert_eq!(t.head_for(100, 0.0, 0.0), 0.0);
        assert_eq!(t.angle_at(200), t.angle);
    }

    #[test]
    fn a_hinge_asked_again_changes_only_for_another_target_or_speed() {
        let mut t = Turn::default();
        assert!(t.heads_already(0, 0.0, 70.0, 0.0), "held at rest");
        assert!(t.heads_already(0, 0.0, 360.0, 8.0), "stands there");
        assert!(!t.heads_already(0, 0.0, 90.0, 10.0));
        let asked = t.head_for(0, 90.0, 10.0);
        assert!(t.heads_already(10, asked, 90.0, 10.0));
        assert!(!t.heads_already(10, asked, 90.0, 20.0), "another speed");
        assert!(!t.heads_already(10, asked, 80.0, 10.0), "another target");
        assert!(!t.heads_already(10, asked, 90.0, 0.0), "held on its way");
        for rpm in [0.0, 10.0, 20.0] {
            assert!(t.heads_already(30, asked, 90.0, rpm), "arrived, {rpm}");
        }
        assert!(t.heads_already(30, asked, 0.0, 0.0), "at rest anywhere");
        let asked = t.head_for(10, 0.0, 0.0);
        assert!(t.heads_already(40, asked, -20.0, 0.0), "held, asked again");
        assert!(!t.heads_already(40, asked, 90.0, 10.0));
        // Stalled on its way: it still heads there.
        let asked = t.head_for(40, 90.0, 10.0);
        t.rebase(42, 0.0);
        assert!(t.heads_already(50, asked, 90.0, 10.0));
        assert!(!t.heads_already(50, asked, 90.0, 0.0));
    }

    #[test]
    fn stopping_a_turning_bearing_is_a_sign_change() {
        assert!(sign_changed(16.0, 0.0));
        assert!(sign_changed(-16.0, 0.0));
        assert!(sign_changed(16.0, -8.0));
        assert!(!sign_changed(16.0, 8.0));
        assert!(!sign_changed(0.0, 16.0));
    }

    #[test]
    fn a_sequenced_turn_stops_at_its_limit() {
        // 32 rpm (9.6° a tick) held to 45°: stops after 4.7 ticks, at 45.
        let mut t = Turn {
            angle: 10.0,
            since: 0,
            rpm: -32.0,
            limit: Some(45.0),
        };
        assert!((t.angle_at(2) - (10.0 - 19.2)).abs() < 1e-3);
        assert!((t.angle_at(7) + 35.0).abs() < 1e-3);
        // A stall part way keeps what is left.
        t.rebase(2, 0.0);
        assert!((t.limit.unwrap() - 25.8).abs() < 1e-3);
        t.rebase(5, -32.0);
        assert!((t.angle_at(9) + 35.0).abs() < 1e-3);
    }

    #[test]
    fn a_turn_advances_at_its_rpm_and_goes_on_at_a_new_one() {
        let mut t = Turn {
            angle: 0.0,
            since: 0,
            rpm: 16.0,
            limit: None,
        };
        // 16 rpm: 4.8° a tick; after 20 ticks 96°.
        assert!((t.angle_at(20) - 96.0).abs() < 1e-3);
        t.rebase(20, -16.0);
        assert!((t.angle_at(30) - 48.0).abs() < 1e-3);
    }

    #[test]
    fn a_turn_with_an_unusable_limit_or_extreme_times_never_panics() {
        let turn = |limit| Turn {
            angle: 0.0,
            since: 0,
            rpm: 16.0,
            limit,
        };
        for limit in [f32::NAN, -5.0, f32::NEG_INFINITY, 0.0] {
            assert_eq!(turn(Some(limit)).angle_at(10).abs(), 0.0, "{limit}");
            let mut t = turn(Some(limit));
            t.rebase(10, 8.0);
            assert_eq!((t.angle.abs(), t.limit), (0.0, Some(0.0)), "{limit}");
        }
        // No upper bound to hold it to.
        assert!((turn(Some(f32::INFINITY)).angle_at(2) - 9.6).abs() < 1e-3);
        for (since, now) in [(i64::MIN, i64::MAX), (i64::MAX, i64::MIN), (i64::MIN, 0)] {
            for limit in [None, Some(45.0), Some(f32::NAN)] {
                let t = Turn {
                    since,
                    ..turn(limit)
                };
                assert!(!t.angle_at(now).is_nan(), "{since} {now} {limit:?}");
            }
        }
        let mut t = Turn {
            since: i64::MIN,
            ..turn(Some(30.0))
        };
        t.rebase(i64::MAX, 4.0);
        assert_eq!((t.angle, t.limit, t.since), (30.0, Some(0.0), i64::MAX));
    }

    #[test]
    fn a_turn_steps_as_javas_angle_field_does() {
        // 16 rpm: `angle += 4.8f` ten times over in f32, as Java's `tick` leaves it, and
        // `Math.round` of that is 48.
        let mut t = Turn {
            rpm: 16.0,
            ..Default::default()
        };
        for now in 1..=10 {
            t.settle(now);
            assert_eq!(t.since, now);
        }
        assert_eq!(t.angle, 47.999_996);
        assert_eq!(java_round(t.angle), 48.0);
        // A step is `convertToAngular`, not `speed × 0.3`: 3 rpm gives 0.9 as Java computes it.
        let mut t = Turn {
            rpm: 3.0,
            ..Default::default()
        };
        t.settle(1);
        assert_eq!(t.angle, 0.9);
        // `Math.round` rounds a tie up, and its sum does not round past in f32.
        assert_eq!(
            (java_round(4.5), java_round(-4.5), java_round(-4.6)),
            (5.0, -4.0, -5.0)
        );
        assert_eq!(java_round(0.499_999_97), 0.0);
        assert_eq!((0.499_999_97f32 + 0.5).floor(), 1.0);
    }

    /// `onSpeedChanged`: reversed, the angle as its tick left it is rounded to a whole degree
    /// and the turn goes on the other way; stopped, it holds its angle.
    #[test]
    fn a_reversed_or_stopped_bearing_rounds_its_angle_and_goes_on_at_the_new_speed() {
        let mut t = Turn {
            angle: 0.0,
            since: 0,
            rpm: 16.0,
            limit: None,
        };
        // 16 rpm is 4.8° a tick: 57 ticks give 273.6.
        assert!((t.angle_at(57) - 273.6).abs() < 1e-3);
        // Told of the change after its tick at 57, before the one at 58: 273.6 rounds to 274.
        t.settle(57);
        t.speed_changed(16.0, -16.0, -16.0, false);
        assert_eq!((t.angle, t.since, t.rpm), (274.0, 57, -16.0));
        assert!((t.angle_at(67) - 226.0).abs() < 1e-3);
        // Told of the change after its tick at 70, before the one at 71: 211.6 rounds to 212.
        t.settle(70);
        t.speed_changed(-16.0, 0.0, 0.0, false);
        assert_eq!((t.angle, t.since, t.rpm), (212.0, 70, 0.0));
        assert_eq!(t.angle_at(1000), 212.0);
        // Told before a tick of its own, the angle is the one its last tick left.
        let mut t = Turn {
            angle: 211.6,
            since: 70,
            rpm: -16.0,
            limit: None,
        };
        t.speed_changed(-16.0, 16.0, 16.0, false);
        assert_eq!((t.angle, t.since, t.rpm), (212.0, 70, 16.0));
        // A change of speed that keeps its sign rounds nothing.
        let mut t = Turn {
            angle: 276.00012,
            since: 0,
            rpm: 16.0,
            limit: None,
        };
        t.speed_changed(16.0, 8.0, 8.0, false);
        assert_eq!((t.angle, t.rpm), (276.00012, 8.0));
        // A stalled structure is neither rounded nor set turning.
        let mut t = Turn {
            angle: 276.00012,
            since: 0,
            rpm: 0.0,
            limit: None,
        };
        t.speed_changed(16.0, -16.0, -16.0, true);
        assert_eq!((t.angle, t.rpm), (276.00012, 0.0));
        // A windmill whose network a 16 rpm source took over the other way: rounded, and it
        // goes on at its sails' 2 rpm.
        let mut t = Turn {
            angle: 10.4,
            since: 0,
            rpm: 2.0,
            limit: None,
        };
        t.speed_changed(16.0, -16.0, angular_speed(true, 2.0, -16.0), false);
        assert_eq!((t.angle, t.rpm), (10.0, 2.0));
    }

    #[test]
    fn a_tick_with_assemble_next_tick_decides_by_speed_mode_and_angle() {
        use Assembly::{Assemble, Disassemble, Keep};
        use RotationMode::{RotateNeverPlace, RotatePlace, RotatePlaceReturned};
        // `ROTATE_PLACE` comes apart at any angle.
        for angle in [0.0, 90.0, 180.0, -45.0, 337.5] {
            assert_eq!(
                assemble_next_tick(true, 0.0, RotatePlace, angle),
                Disassemble
            );
        }
        // `ROTATE_PLACE_RETURNED` only near the initial angle.
        assert_eq!(
            assemble_next_tick(true, 0.0, RotatePlaceReturned, 22.0),
            Disassemble
        );
        assert_eq!(
            assemble_next_tick(true, 0.0, RotatePlaceReturned, -22.0),
            Disassemble
        );
        assert_eq!(
            assemble_next_tick(true, 0.0, RotatePlaceReturned, 338.0),
            Disassemble
        );
        for angle in [22.5, 90.0, 180.0, -22.5, 337.5, f32::NAN] {
            assert_eq!(
                assemble_next_tick(true, 0.0, RotatePlaceReturned, angle),
                Keep,
                "{angle}"
            );
        }
        // `ROTATE_NEVER_PLACE` keeps it together.
        assert_eq!(assemble_next_tick(true, 0.0, RotateNeverPlace, 0.0), Keep);
        // Turning, a running bearing stays assembled whatever its mode; overstressed too, where
        // `getSpeed` is 0 and the `speed` field is not.
        for mode in [RotatePlace, RotatePlaceReturned, RotateNeverPlace] {
            assert_eq!(assemble_next_tick(true, 16.0, mode, 90.0), Keep);
            assert_eq!(assemble_next_tick(true, -16.0, mode, 0.0), Keep);
        }
        // Not running: it assembles when its network turns it, overstressed or not, and stays
        // apart at `speed` 0.
        assert_eq!(assemble_next_tick(false, 16.0, RotatePlace, 0.0), Assemble);
        assert_eq!(
            assemble_next_tick(false, -16.0, RotateNeverPlace, 0.0),
            Assemble
        );
        assert_eq!(assemble_next_tick(false, 0.0, RotatePlace, 0.0), Keep);
        assert_eq!(RotationMode::from_index(0), RotatePlace);
        assert_eq!(RotationMode::from_index(1), RotatePlaceReturned);
        assert_eq!(RotationMode::from_index(2), RotateNeverPlace);
        assert_eq!(RotationMode::from_index(3), RotatePlace);
    }

    #[test]
    fn a_windmill_turns_at_its_sails_speed_unless_its_network_stands_still() {
        assert_eq!(angular_speed(false, 0.0, 16.0), 16.0);
        assert_eq!(angular_speed(false, 0.0, 0.0), 0.0);
        assert_eq!(angular_speed(true, 2.0, 2.0), 2.0);
        // Overpowered by a 16 rpm source: still its sails' 2 rpm.
        assert_eq!(angular_speed(true, 2.0, 16.0), 2.0);
        assert_eq!(angular_speed(true, -3.0, -16.0), -3.0);
        assert_eq!(angular_speed(true, 2.0, 0.0), 0.0);
    }
}
