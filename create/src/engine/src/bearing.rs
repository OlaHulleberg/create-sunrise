//! The bearing block entities (`MechanicalBearingBlockEntity`, and `WindmillBearingBlockEntity`
//! on top of it): the angle their structure has turned to and how it advances (`tick`), what a
//! speed change does (`onSpeedChanged`), the speed it turns at (`getAngularSpeed`), and what a
//! tick with `assembleNextTick` set decides.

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

/// What `MechanicalBearingBlockEntity.tick` does first, with `assembleNextTick` set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assembly {
    /// `disassemble`: a running bearing at speed 0 puts its structure back (`canDisassemble`).
    Disassemble,
    /// `assemble`: a bearing not running takes what is in front of it.
    Assemble,
    /// Neither: a running one turns on where it is, one not running at speed 0 stays apart.
    Keep,
}

/// `MechanicalBearingBlockEntity.tick` with `assembleNextTick` set, for a mechanical bearing
/// (`isWindmill()` false): a running one (`running`) at `speed` 0 comes apart where its
/// movement mode `mode` says so at `angle`; one not running assembles what is in front of it
/// unless it stands still.
pub fn assemble_next_tick(running: bool, speed: f32, mode: RotationMode, angle: f32) -> Assembly {
    if running {
        if speed == 0.0 && can_disassemble(mode, angle) {
            Assembly::Disassemble
        } else {
            Assembly::Keep
        }
    } else if speed == 0.0 {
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

/// `MechanicalBearingBlockEntity.angle` (`write`'s `Angle`): where the structure has turned
/// to and the speed it turns at, kept from `since`, for a windmill as much as a mechanical
/// bearing.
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
    /// `tick`: `angle += convertToAngular(speed)` (`speed × 0.3`° a tick) each tick, `% 360`.
    /// Each tick's turn is held to the limit left, which it uses up.
    pub fn angle_at(&self, now: i64) -> f32 {
        (self.angle + self.turned(now)) % 360.0
    }

    /// The degrees turned from `since` to `now`. A limit that is NaN or below zero leaves no
    /// turn (`clamp` panics on both).
    fn turned(&self, now: i64) -> f32 {
        let d = self.rpm * 0.3 * now.saturating_sub(self.since) as f32;
        match self.limit {
            Some(l) => {
                let l = l.max(0.0);
                d.clamp(-l, l)
            }
            None => d,
        }
    }

    /// `onSpeedChanged(prevSpeed)`, as the tick after it finds the turn: the bearing's speed went
    /// from `previous` to `speed`, and where that changed sign from a turning one
    /// ([`sign_changed`]) and the structure was not stalled (`isStalled`), its angle at `now` is
    /// first rounded to whole degrees (`angle = Math.round(angle)`). From `now` it turns at
    /// `angular` ([`angular_speed`]), or not at all while an actor stalls it. What is left of the
    /// limit goes on.
    pub fn speed_changed(
        &mut self,
        now: i64,
        previous: f32,
        speed: f32,
        angular: f32,
        stalled: bool,
    ) {
        self.rebase(now, if stalled { 0.0 } else { angular });
        if !stalled && sign_changed(previous, speed) {
            self.angle = (self.angle + 0.5).floor();
        }
    }

    /// `isStalled` began or ended at `now`: from then the structure turns at `rpm`. What is left
    /// of the limit goes on.
    pub fn rebase(&mut self, now: i64, rpm: f32) {
        let turned = self.turned(now);
        self.angle = (self.angle + turned) % 360.0;
        self.limit = self.limit.map(|l| (l - turned.abs()).max(0.0));
        self.since = now;
        self.rpm = rpm;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// `onSpeedChanged`: reversed, the angle is rounded to a whole degree and the turn goes on
    /// the other way; stopped, it holds its angle.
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
        t.speed_changed(57, 16.0, -16.0, -16.0, false);
        assert_eq!((t.angle, t.rpm), (274.0, -16.0));
        assert!((t.angle_at(67) - 226.0).abs() < 1e-3);
        t.speed_changed(70, -16.0, 0.0, 0.0, false);
        assert_eq!((t.angle, t.rpm), (212.0, 0.0));
        assert_eq!(t.angle_at(1000), 212.0);
        // A change of speed that keeps its sign rounds nothing.
        let mut t = Turn {
            angle: 276.00012,
            since: 0,
            rpm: 16.0,
            limit: None,
        };
        t.speed_changed(0, 16.0, 8.0, 8.0, false);
        assert_eq!((t.angle, t.rpm), (276.00012, 8.0));
        // A stalled structure is neither rounded nor set turning.
        let mut t = Turn {
            angle: 276.00012,
            since: 0,
            rpm: 0.0,
            limit: None,
        };
        t.speed_changed(10, 16.0, -16.0, -16.0, true);
        assert_eq!((t.angle, t.rpm), (276.00012, 0.0));
        // A windmill whose network a 16 rpm source took over the other way: rounded, and it
        // goes on at its sails' 2 rpm.
        let mut t = Turn {
            angle: 10.4,
            since: 0,
            rpm: 2.0,
            limit: None,
        };
        t.speed_changed(5, 16.0, -16.0, angular_speed(true, 2.0, -16.0), false);
        assert_eq!((t.angle, t.rpm), (13.0, 2.0));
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
        // Turning, a running bearing stays assembled whatever its mode.
        for mode in [RotatePlace, RotatePlaceReturned, RotateNeverPlace] {
            assert_eq!(assemble_next_tick(true, 16.0, mode, 90.0), Keep);
            assert_eq!(assemble_next_tick(true, -16.0, mode, 0.0), Keep);
        }
        // Not running: it assembles when it turns, and stays apart at speed 0.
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
