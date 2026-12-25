//! What shows that a train is off the track: its bogeys askew (`CarriageBogey.derailAngle`) and
//! smoke over its carriages (`CarriageContraptionEntity.spawnDerailParticles`). Create's client picks
//! both at random once for a carriage; here they follow from the train's number.

use crate::bezier::Vec3;
use crate::processing::Rng;

/// The motion of a puff of smoke.
pub const SMOKE_MOTION: Vec3 = [0.0, 0.04, 0.0];

fn rng(train: u32, part: usize) -> Rng {
    let mixed = (u64::from(train) << 16 | part as u64).wrapping_add(1);
    Rng::new(mixed.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// The degrees bogey `bogey` of `train` is turned from its carriage's way (`nextInt(60) - 30`).
pub fn derail_angle(train: u32, bogey: usize) -> f64 {
    f64::from(rng(train, bogey).next_float() * 60.0).floor() - 30.0
}

/// Where a puff of smoke comes of carriage `car` of `train`, which stands `at`, in a tick with this
/// `roll` of 0..1: one tick in twenty, about the carriage's place.
pub fn derail_smoke(train: u32, car: usize, at: Vec3, roll: f32) -> Option<Vec3> {
    if roll >= 1.0 / 20.0 {
        return None;
    }
    let mut rng = rng(!train, car);
    let off = [1.0, 0.25, 1.0].map(|s| f64::from(rng.next_float() - 0.5) * 2.0 * 1.5 * s);
    Some(std::array::from_fn(|i| at[i] + off[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bogeys_stand_every_way_up_to_thirty_degrees() {
        let angles: Vec<f64> = (0..200)
            .flat_map(|t| [0, 1].map(|b| derail_angle(t, b)))
            .collect();
        assert!(angles.iter().all(|a| (-30.0..=29.0).contains(a)));
        assert!(angles.iter().any(|a| *a < -25.0) && angles.iter().any(|a| *a > 24.0));
        let small = angles.iter().filter(|a| a.abs() < 3.0).count();
        assert!(small < 60, "{small}");
        assert_eq!(derail_angle(7, 1), derail_angle(7, 1));
    }

    #[test]
    fn smoke_comes_one_tick_in_twenty_from_one_place() {
        let at = [10.0, 64.0, -3.0];
        assert_eq!(derail_smoke(1, 0, at, 0.05), None);
        let from = derail_smoke(1, 0, at, 0.04).unwrap();
        assert_eq!(derail_smoke(1, 0, at, 0.0), Some(from));
        let off: Vec3 = std::array::from_fn(|i| (from[i] - at[i]).abs());
        assert!(off[0] <= 1.5 && off[1] <= 0.375 && off[2] <= 1.5, "{off:?}");
        assert_ne!(derail_smoke(1, 1, at, 0.0), Some(from));
    }
}
