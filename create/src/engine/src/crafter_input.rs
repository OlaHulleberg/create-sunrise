//! Create's connected crafter inputs (`ConnectedInputHandler`, `ConnectedInput`): crafters
//! facing the same way, side by side, joined with the wrench share one inventory, filled in
//! reading order (top row first). A group's controller holds the offsets of all its crafters
//! (its own first); the others hold the offset to their controller.

use crate::kinetics::{Axis, Dir};
// Saturating: offsets are read from saved data, so they may be extreme.
use crate::pos::{saturating_add as add, saturating_sub as sub};
use std::collections::HashMap;

/// One crafter's `ConnectedInput`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub controller: bool,
    pub data: Vec<[i32; 3]>,
}

impl Default for Input {
    /// `new ConnectedInput()`: its own controller, alone.
    fn default() -> Input {
        Input {
            controller: true,
            data: vec![[0, 0, 0]],
        }
    }
}

impl Input {
    /// `attachTo`: no longer a controller, pointing at `controller` from `me`.
    fn attach_to(&mut self, controller: [i32; 3], me: [i32; 3]) {
        self.controller = false;
        self.data = vec![sub(controller, me)];
    }

    /// The group's controller.
    pub fn controller_of(&self, me: [i32; 3]) -> [i32; 3] {
        add(me, self.data.first().copied().unwrap_or([0, 0, 0]))
    }
}

/// The inputs of the crafters at hand, by position (a crafter not in it has its own).
pub type Inputs = HashMap<[i32; 3], Input>;

fn input(inputs: &Inputs, p: [i32; 3]) -> Input {
    inputs.get(&p).cloned().unwrap_or_default()
}

/// `initAndAddAll`: `crafter` the controller of a new group of itself and `positions`.
fn init_and_add_all(inputs: &mut Inputs, crafter: [i32; 3], positions: &[[i32; 3]]) {
    let mut own = Input::default();
    for &p in positions {
        let mut i = input(inputs, p);
        i.attach_to(crafter, p);
        inputs.insert(p, i);
        own.data.push(sub(p, crafter));
    }
    inputs.insert(crafter, own);
}

/// `toggleConnection` between the crafters at `a` and `b`: in one group, it splits there (`b`
/// and what still joins it from `a`'s); else `b`'s group joins `a`'s.
pub fn toggle(inputs: &mut Inputs, a: [i32; 3], b: [i32; 3]) {
    let (ca, cb) = (
        input(inputs, a).controller_of(a),
        input(inputs, b).controller_of(b),
    );
    if ca == cb {
        let mut positions: Vec<[i32; 3]> = input(inputs, ca)
            .data
            .iter()
            .map(|o| add(ca, *o))
            .filter(|p| *p != a && *p != b)
            .collect();
        let mut frontier = vec![b];
        let mut split = Vec::new();
        while !frontier.is_empty() {
            let current = frontier.remove(0);
            for d in Dir::ALL {
                let next = add(current, d.offset());
                if let Some(i) = positions.iter().position(|p| *p == next) {
                    positions.remove(i);
                    split.push(next);
                    frontier.push(next);
                }
            }
        }
        init_and_add_all(inputs, a, &positions);
        init_and_add_all(inputs, b, &split);
        return;
    }
    // `connectControllers`: every crafter of `b`'s group, then its controller, under `a`'s.
    let mut one = input(inputs, ca);
    for o in input(inputs, cb).data {
        if o == [0, 0, 0] {
            continue;
        }
        let p = add(cb, o);
        let mut i = input(inputs, p);
        i.attach_to(ca, p);
        one.data.push(sub(p, ca));
        inputs.insert(p, i);
    }
    let mut c2 = input(inputs, cb);
    c2.attach_to(ca, cb);
    inputs.insert(cb, c2);
    one.data.push(sub(cb, ca));
    inputs.insert(ca, one);
}

/// The crafters of the group of the one at `pos`, that one among them.
pub fn members(inputs: &Inputs, pos: [i32; 3]) -> Vec<[i32; 3]> {
    let controller = input(inputs, pos).controller_of(pos);
    let group = input(inputs, controller).data;
    let mut out: Vec<_> = group.into_iter().map(|o| add(controller, o)).collect();
    if !out.contains(&pos) {
        out.push(pos);
    }
    out
}

/// `CrafterHelper.areCraftersConnected` and `CrafterCTBehaviour.connectsTo`, for connected
/// textures: the crafter at `pos`, facing `facing`, joins those with the same number, none for
/// one alone.
pub fn casing_group(inputs: &Inputs, pos: [i32; 3], facing: Dir) -> Option<u64> {
    let [x, y, z] = inputs.get(&pos)?.controller_of(pos).map(i64::from);
    let place = (x & 0x3FF_FFFF) << 38 | (z & 0x3FF_FFFF) << 12 | (y & 0xFFF);
    // One turned away stays in its group and shows no join.
    let turn = match facing {
        Dir::North => 0,
        Dir::South => 1,
        Dir::West => 2,
        _ => 3,
    };
    Some(place.cast_unsigned() ^ turn << 62)
}

/// `getInventories`: the crafters whose slots a group's inventory is, for the crafter at `pos`
/// facing `facing`: top row first, then along the row as a player in front reads it. None of
/// them for a crafter whose controller doesn't lead a group.
pub fn inventories(inputs: &Inputs, pos: [i32; 3], facing: Dir) -> Vec<[i32; 3]> {
    let own = input(inputs, pos);
    if !own.controller {
        let c = own.controller_of(pos);
        let ci = input(inputs, c);
        if c == pos || !ci.controller {
            return Vec::new();
        }
        return inventories(inputs, c, facing);
    }
    let compare = crate::wrench::clockwise(facing, Axis::Y).axis();
    let step = if facing.positive() { 1 } else { -1 };
    let modifier = step * if compare == Axis::Z { -1 } else { 1 };
    let along = |p: &[i32; 3]| match compare {
        Axis::X => p[0],
        Axis::Y => p[1],
        Axis::Z => p[2],
    };
    let mut data = own.data.clone();
    data.sort_by(|p1, p2| {
        p2[1].cmp(&p1[1]).then_with(|| {
            let o = along(p1).cmp(&along(p2));
            if modifier < 0 { o.reverse() } else { o }
        })
    });
    data.into_iter().map(|o| add(pos, o)).collect()
}

/// `MechanicalCrafterBlock.onRemove`: a crafter broken leaves its group, which splits where it
/// stood (each neighbour across its facing axis in the same group is toggled away from it).
pub fn remove(inputs: &mut Inputs, pos: [i32; 3], facing: Dir) {
    for d in Dir::ALL {
        if d.axis() == facing.axis() {
            continue;
        }
        let other = add(pos, d.offset());
        if !inputs.contains_key(&pos) || !inputs.contains_key(&other) {
            continue;
        }
        if input(inputs, pos).controller_of(pos) == input(inputs, other).controller_of(other) {
            toggle(inputs, pos, other);
        }
    }
    inputs.remove(&pos);
}

/// `shouldConnect`: from the crafter at `pos` facing `facing`, clicked on `face`, the
/// neighbour toward `direction` (facing the same way) may join; never along its facing axis or
/// on its front.
pub fn should_connect(facing: Dir, face: Dir, direction: Dir, neighbour: Option<Dir>) -> bool {
    direction.axis() != facing.axis() && face != facing && neighbour == Some(facing)
}

/// `EdgeInteractionHandler.getBB`: the strip across the edge of the block at `pos` toward
/// `direction` (3/8 wide, half on each side of the edge), where a click joins or parts it from
/// the neighbour there.
pub fn edge_box(pos: [i32; 3], direction: Dir) -> ([f64; 3], [f64; 3]) {
    let v = direction.offset();
    let margin = 10.0 / 16.0;
    let mut min = [0.0; 3];
    let mut max = [0.0; 3];
    for k in 0..3 {
        // contract(a) takes `a` off the far side; then move(a / 2 + v / 2), inflate(1/256).
        let a = f64::from(v[k].abs()) * margin;
        let shift = a / 2.0 + f64::from(v[k]) / 2.0;
        min[k] = f64::from(pos[k]) + shift - 1.0 / 256.0;
        max[k] = f64::from(pos[k]) + 1.0 - a + shift + 1.0 / 256.0;
    }
    (min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_crafters_that_face_one_way_share_a_casing() {
        let row = [[0, 64, 0], [1, 64, 0], [2, 64, 0], [3, 64, 0]];
        let mut inputs = Inputs::new();
        toggle(&mut inputs, row[0], row[1]);
        toggle(&mut inputs, row[1], row[2]);
        let casing = |inputs: &Inputs, i: usize, facing| casing_group(inputs, row[i], facing);
        let one = casing(&inputs, 0, Dir::South);
        assert!(one.is_some());
        assert_eq!(casing(&inputs, 1, Dir::South), one);
        assert_eq!(casing(&inputs, 2, Dir::South), one);
        assert_ne!(casing(&inputs, 2, Dir::North), one);
        assert_eq!(casing(&inputs, 3, Dir::South), None);
        for p in &row[..3] {
            let mut all = members(&inputs, *p);
            all.sort_unstable();
            assert_eq!(all, row[..3]);
        }
        assert_eq!(members(&inputs, row[3]), [row[3]]);
        toggle(&mut inputs, row[1], row[2]);
        assert_ne!(
            casing(&inputs, 1, Dir::South),
            casing(&inputs, 2, Dir::South)
        );
    }

    #[test]
    fn crafters_join_read_top_first_and_split_where_parted() {
        // Four crafters facing south in a 2×2: x 0..1, y 0..1, z 0.
        let mut inputs = Inputs::new();
        let (tl, tr, bl, br) = ([0, 1, 0], [1, 1, 0], [0, 0, 0], [1, 0, 0]);
        toggle(&mut inputs, bl, br);
        toggle(&mut inputs, bl, tl);
        toggle(&mut inputs, tl, tr);
        let all = inventories(&inputs, tr, Dir::South);
        // The top row first; facing south (`modifier` 1, along x), west to east: left to right
        // for a player in front, looking north.
        assert_eq!(all, vec![tl, tr, bl, br]);
        assert_eq!(
            inventories(&inputs, br, Dir::South),
            all,
            "the same group from any"
        );
        // Parting the bottom pair: the bottom right leads what still joins it (the top row).
        toggle(&mut inputs, bl, br);
        assert_eq!(inventories(&inputs, bl, Dir::South), vec![bl]);
        assert_eq!(inventories(&inputs, br, Dir::South), vec![tl, tr, br]);
        // A broken crafter leaves its group.
        remove(&mut inputs, tl, Dir::South);
        assert!(!inventories(&inputs, bl, Dir::South).contains(&tl));
    }

    #[test]
    fn extreme_offsets_saturate_instead_of_overflowing() {
        let max = i32::MAX;
        let min = i32::MIN;
        assert_eq!(add([max, min, 1], [1, -1, 2]), [max, min, 3]);
        assert_eq!(sub([min, max, 1], [1, -1, 2]), [min, max, -1]);
        let far = Input {
            controller: false,
            data: vec![[max, min, 5]],
        };
        assert_eq!(far.controller_of([1, -1, 5]), [max, min, 10]);
        assert_eq!(far.controller_of([0, 0, 0]), [max, min, 5]);
        let mut attached = Input::default();
        attached.attach_to([min, min, min], [max, max, max]);
        assert_eq!(attached.data, vec![[min, min, min]]);
    }

    #[test]
    fn the_edge_strip_straddles_the_edge() {
        let (min, max) = edge_box([0, 0, 0], Dir::East);
        assert!((min[0] - (0.8125 - 1.0 / 256.0)).abs() < 1e-9);
        assert!((max[0] - (1.1875 + 1.0 / 256.0)).abs() < 1e-9);
        assert!(min[1] < 0.0 && max[1] > 1.0);
        let (min, max) = edge_box([0, 0, 0], Dir::Down);
        assert!(
            (min[1] + 0.1875 + 1.0 / 256.0).abs() < 1e-9
                && (max[1] - 0.1875 - 1.0 / 256.0).abs() < 1e-9
        );
    }
}
