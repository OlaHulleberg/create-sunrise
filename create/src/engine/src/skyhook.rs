//! The pose of a player hanging from a chain conveyor (`PlayerSkyhookRenderer`).

use crate::place::{mth_cos, mth_sin};
use std::f64::consts::PI;

/// One model part's local position (texels) and rotation (radians).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

/// The six humanoid parts the pose writes. The hat follows the head it is a child of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    pub head: Pose,
    pub body: Pose,
    pub left_arm: Pose,
    pub right_arm: Pose,
    pub left_leg: Pose,
    pub right_leg: Pose,
}

/// Catnip's `AngleHelper.rad`.
fn rad(degrees: f32) -> f32 {
    if degrees == 0.0 {
        return 0.0;
    }
    degrees / 180.0 * std::f32::consts::PI
}

/// `PlayerSkyhookRenderer.setHangingPose` at `time` (`AnimationTickHolder.getTicks(true)` plus the
/// partial tick): `parts` holds the head as vanilla posed it and every other part at its bind
/// pose (`resetPose`).
pub fn hanging_pose(time: f32, is_left_arm_main: bool, mut parts: Parts) -> Parts {
    parts.head.pos[0] = 0.0;

    let main_cycle = mth_sin((f64::from((time + 10.0) * 0.3) / PI) as f32);
    let limb_cycle = mth_sin((f64::from(time * 0.3) / PI) as f32);
    let mut body_swing = rad(15.0 + main_cycle * 10.0);
    let limb_swing = rad(limb_cycle * 15.0);
    if is_left_arm_main {
        body_swing = -body_swing;
    }
    parts.body.rot[2] = body_swing;
    parts.head.rot[2] = body_swing;

    let side = if is_left_arm_main { -1.0 } else { 1.0 };
    let (cos, sin) = (mth_cos(body_swing), mth_sin(body_swing));
    let turn = |pos: &mut [f32; 3]| {
        let (x, y) = (pos[0], pos[1]);
        pos[0] = x * cos - y * sin;
        pos[1] = x * sin + y * cos;
    };

    let (hanging_arm, other_arm, leading_leg, trailing_leg) = if is_left_arm_main {
        (
            &mut parts.left_arm,
            &mut parts.right_arm,
            &mut parts.left_leg,
            &mut parts.right_leg,
        )
    } else {
        (
            &mut parts.right_arm,
            &mut parts.left_arm,
            &mut parts.right_leg,
            &mut parts.left_leg,
        )
    };

    hanging_arm.pos[1] -= 3.0;
    let (offset_x, offset_y) = (hanging_arm.pos[0], hanging_arm.pos[1]);
    let pivot_x = offset_x * cos - offset_y * sin + side * 4.5;
    let pivot_y = offset_x * sin + offset_y * cos + 2.0;
    hanging_arm.rot[0] = -rad(150.0);
    hanging_arm.rot[2] = side * rad(15.0);

    turn(&mut other_arm.pos);
    other_arm.rot[2] = side * -rad(20.0) + 0.5 * body_swing + limb_swing;

    leading_leg.pos[1] -= 0.2;
    turn(&mut leading_leg.pos);
    leading_leg.rot[0] = -rad(25.0);
    leading_leg.rot[2] = side * rad(10.0) + 0.5 * body_swing + limb_swing;

    trailing_leg.pos[1] -= 0.8;
    turn(&mut trailing_leg.pos);
    trailing_leg.rot[0] = rad(10.0);
    trailing_leg.rot[2] = side * -rad(10.0) + 0.5 * body_swing + limb_swing;

    for part in [
        &mut parts.head,
        &mut parts.body,
        other_arm,
        trailing_leg,
        leading_leg,
    ] {
        part.pos[0] -= pivot_x;
        part.pos[1] -= pivot_y;
    }
    parts
}

/// `ClientboundChainConveyorRidingPacket`: the hanging players' UUIDs, 16 bytes each.
pub fn decode_hanging(data: &[u8]) -> Option<Vec<u128>> {
    if data.len() % 16 != 0 {
        return None;
    }
    Some(
        data.chunks_exact(16)
            .map(|c| u128::from_be_bytes(c.try_into().unwrap()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Pose {
        Pose {
            pos: [x, y, 0.0],
            rot: [0.0; 3],
        }
    }

    fn bind() -> Parts {
        Parts {
            head: Pose {
                pos: [0.0, 0.0, 0.0],
                rot: [0.3, 0.2, 0.0],
            },
            body: at(0.0, 0.0),
            left_arm: at(5.0, 2.0),
            right_arm: at(-5.0, 2.0),
            left_leg: at(1.9, 12.0),
            right_leg: at(-1.9, 12.0),
        }
    }

    fn near(a: f32, b: f64) {
        assert!((f64::from(a) - b).abs() < 2e-3, "{a} vs {b}");
    }

    #[test]
    fn a_right_handed_rider_swings_about_the_hanging_arm_at_time_zero() {
        let swing = (15.0 + 10.0 * (3.0 / PI).sin()).to_radians();
        let out = hanging_pose(0.0, false, bind());

        near(out.body.rot[2], swing);
        near(out.head.rot[2], swing);
        near(out.head.rot[0], 0.3);
        near(out.right_arm.rot[0], -150f64.to_radians());
        near(out.right_arm.rot[2], 15f64.to_radians());
        // The hanging arm only drops 3 texels; the rest hang from it.
        assert_eq!(out.right_arm.pos, [-5.0, -1.0, 0.0]);

        let (c, s) = (swing.cos(), swing.sin());
        let pivot_x = -5.0 * c + 1.0 * s + 4.5;
        let pivot_y = -5.0 * s - 1.0 * c + 2.0;
        near(out.head.pos[0], -pivot_x);
        near(out.head.pos[1], -pivot_y);
        near(out.body.pos[0], -pivot_x);
        near(out.left_arm.pos[0], 5.0 * c - 2.0 * s - pivot_x);
        near(out.left_arm.pos[1], 5.0 * s + 2.0 * c - pivot_y);
        near(out.left_arm.rot[2], -20f64.to_radians() + 0.5 * swing);
        near(out.right_leg.rot[0], -25f64.to_radians());
        near(out.left_leg.rot[0], 10f64.to_radians());
        near(out.right_leg.pos[1], -1.9 * s + 11.8 * c - pivot_y);
        near(out.left_leg.pos[1], 1.9 * s + 11.2 * c - pivot_y);
    }

    #[test]
    fn a_left_main_arm_mirrors_the_swing_and_hangs_the_left_arm() {
        let swing = (15.0 + 10.0 * (3.0 / PI).sin()).to_radians();
        let out = hanging_pose(0.0, true, bind());

        near(out.body.rot[2], -swing);
        near(out.left_arm.rot[0], -150f64.to_radians());
        near(out.left_arm.rot[2], -15f64.to_radians());
        near(out.left_leg.rot[0], -25f64.to_radians());
        near(out.right_leg.rot[0], 10f64.to_radians());
        assert_eq!(out.left_arm.pos, [5.0, -1.0, 0.0]);
    }

    #[test]
    fn the_limbs_sway_with_the_clock() {
        let time = 7.0_f32;
        let limb = (15.0 * (f64::from(time) * 0.3 / PI).sin()).to_radians();
        let swing = (15.0 + 10.0 * ((f64::from(time) + 10.0) * 0.3 / PI).sin()).to_radians();
        let out = hanging_pose(time, false, bind());

        near(out.body.rot[2], swing);
        near(
            out.left_arm.rot[2],
            -20f64.to_radians() + 0.5 * swing + limb,
        );
        near(
            out.left_leg.rot[2],
            -10f64.to_radians() + 0.5 * swing + limb,
        );
        near(
            out.right_leg.rot[2],
            10f64.to_radians() + 0.5 * swing + limb,
        );
    }

    #[test]
    fn the_riding_list_is_whole_uuids() {
        let mut bytes = 5u128.to_be_bytes().to_vec();
        bytes.extend(u128::MAX.to_be_bytes());
        assert_eq!(decode_hanging(&bytes), Some(vec![5, u128::MAX]));
        assert_eq!(decode_hanging(&[]), Some(vec![]));
        assert_eq!(decode_hanging(&bytes[..17]), None);
    }
}
