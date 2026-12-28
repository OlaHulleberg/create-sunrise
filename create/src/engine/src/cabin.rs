//! `StabilizedContraption`: what a mechanical bearing on a moving structure holds is a structure
//! of its own that rides along and stays upright, a Ferris wheel's cabin.

use crate::actors::{Carried, Turns, one_turn, turn_vec};
use crate::collider::Pose;
use crate::kinetics::{Axis, Dir};

/// A cabin riding on a structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Cabin {
    /// What it carries, its collider, its picture and its clicks go by ([`fresh_key`]).
    pub key: [i32; 3],
    pub on: Mount,
    /// Offsets from the block in front of its bearing, and states.
    pub blocks: Vec<([i32; 3], u32)>,
    pub carried: Carried,
}

/// The bearing that holds a cabin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mount {
    /// The key of the structure the bearing is on, and which of a clock's hands that is.
    pub parent: [i32; 3],
    pub hand: u8,
    /// The offset of the block in front of the bearing on that structure.
    pub front: [i32; 3],
    /// The way the bearing faces.
    pub facing: Dir,
}

/// The x of every cabin's key: no block, cart or train has it.
const KEY: i32 = i32::MIN + 1;

/// Whether `key` is a cabin's.
pub fn is_key(key: [i32; 3]) -> bool {
    key[0] == KEY
}

/// A key for the cabin on `mount` that starts at tick `now`, which none of those `taken` has. Cabins
/// in columns that aren't loaded can't be asked, so it is drawn from all that tells one from another.
pub fn fresh_key(mount: Mount, now: i64, taken: impl Fn([i32; 3]) -> bool) -> [i32; 3] {
    let [px, py, pz] = mount.parent.map(i64::from);
    let [fx, fy, fz] = mount.front.map(i64::from);
    let words = [now, px, py, pz, i64::from(mount.hand), fx, fy, fz];
    let mut hash = words.into_iter().fold(0, |h, v| mix(h ^ v as u64));
    loop {
        let key = [KEY, (hash >> 32) as i32, hash as i32];
        if !taken(key) {
            return key;
        }
        hash = mix(hash);
    }
}

/// SplitMix64's step.
fn mix(v: u64) -> u64 {
    let v = v.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ (v >> 31)
}

impl Mount {
    /// Where its cabin stands while the structure it is on stands at `parent` (`positionRider`,
    /// `StabilizedBearingMovementBehaviour`, `OrientedContraptionEntity.tick`): the block in front of
    /// the bearing goes where the structure takes it, and the cabin keeps upright. On a cart
    /// (`on_cart`) one whose bearing lies on its side turns round with the cart, but doesn't tip.
    pub fn pose(&self, parent: &Pose, on_cart: bool) -> Pose {
        let centre = parent.to_world(self.front.map(|v| f64::from(v) + 0.5));
        let yaw = if on_cart && self.facing.axis() != Axis::Y {
            // `mounted::pose`: a turn about up on each side of the tilt.
            let about_up = parent.turns.iter().filter(|(axis, _)| *axis == Axis::Y);
            about_up.map(|(_, degrees)| degrees).sum()
        } else {
            0.0
        };
        Pose {
            centre,
            turns: one_turn(Axis::Y, yaw),
        }
    }
}

/// `getCounterRotationAngle` of the mechanical bearing facing `facing` at offset `local` of a
/// structure turned `angle` about `axis` by a bearing: how far its top is turned about the same axis.
pub fn top_on_wheel(local: [i32; 3], facing: Dir, axis: Axis, angle: f64) -> f64 {
    // One that faces the bearing turning it, from right in front of it.
    let faces_it = facing.opposite().offset() == local;
    if facing.axis() == axis && !faces_it {
        -angle
    } else {
        0.0
    }
}

/// [`top_on_wheel`] of one on the clock's hand that starts at offset `start`: neither the first block
/// nor one that faces it holds anything upright.
pub fn top_on_clock(start: [i32; 3], local: [i32; 3], facing: Dir, axis: Axis, angle: f64) -> f64 {
    let front = crate::pos::saturating_add(local, facing.offset());
    if facing.axis() == axis && local != start && front != start {
        -angle
    } else {
        0.0
    }
}

/// [`top_on_wheel`] of one on a cart whose structure is turned by `turns` (`mounted::pose`: about up,
/// the tilt, about up). Its tilt is undone whichever way the cart was assembled, which Create does
/// only for two of the four.
pub fn top_on_cart(facing: Dir, turns: &Turns) -> f64 {
    let axis = facing.axis();
    if axis == Axis::Y {
        let about_up = turns.iter().filter(|(axis, _)| *axis == Axis::Y);
        return -about_up.map(|(_, degrees)| degrees).sum::<f64>();
    }
    let (first, tilt) = (turns[0], turns[1]);
    let about = Dir::from_axis(tilt.0, true).offset().map(f64::from);
    let about = turn_vec(about, first.0, -first.1);
    let own = Dir::from_axis(axis, true).offset().map(f64::from);
    -tilt.1 * (0..3).map(|i| about[i] * own[i]).sum::<f64>().round()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(facing: Dir) -> Mount {
        Mount {
            parent: [0, 70, 0],
            hand: 0,
            front: [4, 0, 1],
            facing,
        }
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
    }

    #[test]
    fn a_cabin_goes_round_with_the_wheel_and_stays_upright() {
        let on = mount(Dir::South);
        for (degrees, centre) in [
            (0.0, [4.5, 70.5, 1.5]),
            (90.0, [0.5, 74.5, 1.5]),
            (180.0, [-3.5, 70.5, 1.5]),
        ] {
            let pose = on.pose(&Pose::turned([0, 70, 0], Axis::Z, degrees), false);
            assert!(close(pose.centre, centre), "{degrees}: {:?}", pose.centre);
            let over = pose.to_world([0.5, 2.5, 0.5]);
            assert!(close(over, [centre[0], centre[1] + 2.0, centre[2]]));
        }
    }

    #[test]
    fn a_cabin_on_a_cart_turns_with_it_but_does_not_tip() {
        let cart = crate::mounted::posed_at([10.5, 64.5, 0.5], 0.0, -90.0, 30.0);
        let level = crate::mounted::posed_at([10.5, 64.5, 0.5], 0.0, -90.0, 0.0);
        let turned = mount(Dir::South).pose(&cart, true);
        assert!(close(turned.centre, cart.to_world([4.5, 0.5, 1.5])));
        for o in [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]] {
            let way = |p: &Pose| {
                let (from, to) = (p.to_world([0.5; 3]), p.to_world(o.map(|v| v + 0.5)));
                [0, 1, 2].map(|i| to[i] - from[i])
            };
            assert!(close(way(&turned), way(&level)), "{o:?}");
            assert!(close(way(&mount(Dir::Up).pose(&cart, true)), o), "{o:?}");
        }
    }

    #[test]
    fn a_bearings_top_stands_as_its_cabin_does() {
        let top = |local, facing| top_on_wheel(local, facing, Axis::Z, 30.0);
        assert_eq!(top([4, 0, 1], Dir::South), -30.0);
        assert_eq!(top([4, 0, 1], Dir::North), -30.0);
        assert_eq!(top([4, 0, 1], Dir::Up), 0.0);
        assert_eq!(top([0, 0, 1], Dir::North), 0.0, "it faces what turns it");
        assert_eq!(top([0, 0, 1], Dir::South), -30.0);
        let hand = |local, facing| top_on_clock([0, 0, 1], local, facing, Axis::Z, 30.0);
        assert_eq!(hand([0, 0, 1], Dir::South), 0.0);
        assert_eq!(hand([0, 3, 1], Dir::South), -30.0);
        for initial in [Dir::North, Dir::South, Dir::West, Dir::East] {
            let base = f64::from(crate::mounted::y_rot(initial));
            let turns = crate::mounted::posed_at([0.5; 3], base, base, 25.0).turns;
            for facing in [Dir::North, Dir::East] {
                let undone = |v| turn_vec(v, facing.axis(), top_on_cart(facing, &turns));
                let up = crate::actors::turn_all(undone([0.0, 1.0, 0.0]), &turns);
                let level = facing.axis() == initial.axis();
                assert_eq!(close(up, [0.0, 1.0, 0.0]), level, "{initial:?} {facing:?}");
            }
            let turns = crate::mounted::posed_at([0.5; 3], base, 40.0, 0.0).turns;
            let east = turn_vec([1.0, 0.0, 0.0], Axis::Y, top_on_cart(Dir::Up, &turns));
            let east = crate::actors::turn_all(east, &turns);
            assert!(close(east, [1.0, 0.0, 0.0]), "{initial:?}");
        }
    }

    #[test]
    fn keys_are_no_blocks_and_differ() {
        let key = fresh_key(mount(Dir::Up), 7, |_| false);
        assert!(is_key(key) && !is_key([0, 70, 0]));
        assert_ne!(key, fresh_key(mount(Dir::Up), 8, |_| false));
        let next = fresh_key(mount(Dir::Up), 7, |k| k == key);
        assert!(is_key(next) && next != key);
    }
}
