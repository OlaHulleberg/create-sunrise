//! Coming back to a structure. Create keeps nothing of who stood or sat on one as they left
//! (`AbstractContraptionEntity.removePassenger`, `hasExactlyOnePlayerPassenger`): they come back to
//! where they were in the world, the structure gone on or not there yet, and fall. Here they come
//! back to their place on it: the server takes them to where it is now and waits for their client
//! to have it, which puts them there. If it is no more, they are put on the ground below.

use crate::collider::Aabb;

type V = [f64; 3];

/// How long after a structure last carried a player in the air, as they jump on it, they still
/// belong to it.
const JUMP: u32 = 20;

/// Whether a player whom a structure last carried `ago` ticks ago is still on it: `in_air`, neither
/// on the ground nor flying.
pub fn still_on(ago: u32, in_air: bool) -> bool {
    ago == 0 || (ago <= JUMP && in_air)
}

/// How far from where they left a player may come back to be taken to their structure: the game
/// saves them within a tick of the server's last look at them.
const LEFT_AT: f64 = 4.0;

/// How far from their structure's place the server's idea of them may fall behind before it takes
/// them along: well within what it lets a client move at once.
const BEHIND: f64 = 4.0;

pub fn came_back_there(left: V, at: V) -> bool {
    distance(left, at) <= LEFT_AT
}

pub fn fell_behind(at: V, place: V) -> bool {
    distance(at, place) > BEHIND
}

fn distance(a: V, b: V) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// The structure of a player who came back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    /// It stands in their level, with their place on it still there or not.
    Stands { fits: bool },
    /// It is there, but stands in no ticking chunk or another level.
    Away,
    /// Not here, where the chunk ticks or doesn't.
    Missing { ticking: bool },
    /// It was taken apart.
    Gone,
}

/// What happens to them this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// They stay where they are.
    Wait,
    /// Their client is told their place on it.
    Tell,
    /// They are on it.
    Done,
    /// They are put on the ground.
    Down,
}

/// Ticks a structure is waited for, its chunks loading.
const WAIT: u32 = 200;
/// Ticks one may be missing from a chunk that ticks.
const MISSING: u32 = 20;
/// Ticks a client has to answer, and between tellings.
const ANSWER: u32 = 200;
const TELL: u32 = 10;

/// A player waiting for their structure.
#[derive(Clone, Copy, Debug, Default)]
pub struct Waiting {
    waited: u32,
    missing: u32,
    told: u32,
}

impl Waiting {
    /// A tick. `answered`: their client has put them on it.
    pub fn step(&mut self, found: Found, answered: bool) -> Step {
        self.waited += 1;
        match found {
            Found::Gone | Found::Stands { fits: false } => Step::Down,
            Found::Stands { .. } if answered || self.told >= ANSWER => Step::Done,
            Found::Stands { .. } => {
                self.told += 1;
                if self.told % TELL == 1 {
                    Step::Tell
                } else {
                    Step::Wait
                }
            }
            Found::Missing { ticking } => {
                self.missing += u32::from(ticking);
                if self.missing >= MISSING || self.waited >= WAIT {
                    Step::Down
                } else {
                    Step::Wait
                }
            }
            Found::Away if self.waited >= WAIT => Step::Down,
            Found::Away => Step::Wait,
        }
    }
}

/// How far under a player's feet the top of what bears them may be, or over them.
const UNDER: f64 = 1.5;
const SUNK: f64 = 0.0625;

/// Whether a player `[half their width, height]` has their place `at` on a structure, in the frame
/// of its boxes: a box to stand on, and none in the way.
pub fn fits(boxes: &[Aabb], at: V, [half, height]: [f64; 2]) -> bool {
    let over = |b: &Aabb, half: f64| {
        at[0] + half > b[0] && at[0] - half < b[3] && at[2] + half > b[2] && at[2] - half < b[5]
    };
    let bears = |b: &Aabb| over(b, half) && b[4] <= at[1] + SUNK && b[4] >= at[1] - UNDER;
    // Turned, a player's box is not the structure's way round.
    let blocks =
        |b: &Aabb| over(b, half * 0.5) && b[1] < at[1] + height - SUNK && b[4] > at[1] + SUNK;
    boxes.iter().any(bears) && !boxes.iter().any(blocks)
}

/// A block a player may land in or on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Open,
    Water,
    /// Lava, fire, a track: nobody is put there.
    Harm,
}

/// The world a player is put on the ground of: the collision boxes in some bounds, the
/// block at a cell, and its lowest block.
pub trait Ground {
    fn boxes(&mut self, bounds: Aabb) -> Vec<Aabb>;
    fn cell(&mut self, at: [i32; 3]) -> Cell;
    fn bottom(&self) -> i32;
}

/// How far around a player is looked for ground, and how far they are lifted out of blocks.
const AROUND: i32 = 8;
const LIFT: i32 = 4;

/// Where a player `[half their width, height]` at `feet` is put on the ground: on the first floor
/// under them, or under the nearest place around with one, without harm. None over nothing.
pub fn ground(world: &mut dyn Ground, feet: V, body: [f64; 2]) -> Option<V> {
    if let Some(at) = below(world, feet, body) {
        return Some(at);
    }
    let cell = [feet[0], feet[2]].map(|v| v.floor() as i32);
    let mut around: Vec<[i32; 2]> = (-AROUND..=AROUND)
        .flat_map(|x| (-AROUND..=AROUND).map(move |z| [x, z]))
        .filter(|&o| o != [0, 0])
        .collect();
    around.sort_by_key(|[x, z]| x * x + z * z);
    around.into_iter().find_map(|[x, z]| {
        let at = [
            f64::from(cell[0] + x) + 0.5,
            feet[1],
            f64::from(cell[1] + z) + 0.5,
        ];
        below(world, at, body)
    })
}

fn bounds(at: V, [half, height]: [f64; 2]) -> Aabb {
    [
        at[0] - half,
        at[1],
        at[2] - half,
        at[0] + half,
        at[1] + height,
        at[2] + half,
    ]
}

fn below(world: &mut dyn Ground, feet: V, body: [f64; 2]) -> Option<V> {
    let free = |world: &mut dyn Ground, at: V| {
        let [x0, y0, z0, x1, y1, z1] = bounds(at, body);
        let e = 1.0e-4;
        world
            .boxes([x0 + e, y0 + e, z0 + e, x1 - e, y1 - e, z1 - e])
            .is_empty()
    };
    let mut at = feet;
    for up in 0..=LIFT {
        at = [feet[0], feet[1] + f64::from(up), feet[2]];
        if free(world, at) {
            break;
        }
        if up == LIFT {
            return None;
        }
    }
    let cell = |at: V| at.map(|v| (v + 1.0e-4).floor() as i32);
    while at[1] > f64::from(world.bottom()) {
        match world.cell(cell(at)) {
            Cell::Open => {}
            Cell::Water => return Some(at),
            Cell::Harm => return None,
        }
        let to = (at[1] - 1.0e-4).floor();
        let [x0, _, z0, x1, _, z1] = bounds(at, body);
        let e = 1.0e-4;
        let under = [x0 + e, to, z0 + e, x1 - e, at[1], z1 - e];
        let top = world
            .boxes(under)
            .iter()
            .map(|b| b[4])
            .filter(|top| *top <= at[1] + e)
            .reduce(f64::max);
        if let Some(top) = top.filter(|top| *top >= to) {
            at[1] = top;
            let on = world.cell(cell(at));
            let harm =
                on == Cell::Harm || world.cell(cell([at[0], at[1] - 0.01, at[2]])) == Cell::Harm;
            return (!harm).then_some(at);
        }
        at[1] = to;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: [f64; 2] = [0.3, 1.8];

    #[test]
    fn who_jumps_on_a_structure_is_on_it_and_who_steps_off_is_not() {
        assert!(still_on(0, false));
        assert!(still_on(8, true));
        assert!(!still_on(1, false));
        assert!(!still_on(21, true));
    }

    #[test]
    fn a_client_is_told_its_players_place_until_it_answers() {
        let mut w = Waiting::default();
        let on = Found::Stands { fits: true };
        for _ in 0..150 {
            assert_eq!(w.step(Found::Away, false), Step::Wait);
        }
        assert_eq!(w.step(on, false), Step::Tell);
        for _ in 1..TELL {
            assert_eq!(w.step(on, false), Step::Wait);
        }
        assert_eq!(w.step(on, false), Step::Tell);
        assert_eq!(w.step(on, true), Step::Done);
    }

    #[test]
    fn who_has_no_structure_to_come_back_to_goes_to_the_ground() {
        let first = |found| Waiting::default().step(found, false);
        assert_eq!(first(Found::Gone), Step::Down);
        assert_eq!(first(Found::Stands { fits: false }), Step::Down);
        let after = |found| {
            let mut w = Waiting::default();
            (1..).find(|_| w.step(found, false) == Step::Down).unwrap()
        };
        assert_eq!(after(Found::Missing { ticking: true }), MISSING);
        assert_eq!(after(Found::Missing { ticking: false }), WAIT);
        assert_eq!(after(Found::Away), WAIT);
    }

    #[test]
    fn a_place_needs_a_floor_and_room() {
        let floor = [-1.0, -0.5, -1.0, 2.0, 0.5, 2.0];
        assert!(fits(&[floor], [0.0, 0.5, 0.0], BODY));
        assert!(fits(&[floor], [0.0, 1.6, 0.0], BODY), "in a jump");
        assert!(!fits(&[floor], [4.0, 0.5, 0.0], BODY), "beside it");
        assert!(!fits(&[], [0.0, 0.5, 0.0], BODY));
        let wall = [-0.5, 0.5, -0.5, 0.5, 1.5, 0.5];
        assert!(!fits(&[floor, wall], [0.0, 0.5, 0.0], BODY));
    }

    struct Blocks(Vec<[i32; 3]>, Vec<([i32; 3], Cell)>);

    impl Ground for Blocks {
        fn boxes(&mut self, b: Aabb) -> Vec<Aabb> {
            self.0
                .iter()
                .map(|c| c.map(f64::from))
                .map(|[x, y, z]| [x, y, z, x + 1.0, y + 1.0, z + 1.0])
                .filter(|c| (0..3).all(|i| c[i] < b[i + 3] && c[i + 3] > b[i]))
                .collect()
        }

        fn cell(&mut self, at: [i32; 3]) -> Cell {
            let cell = self.1.iter().find(|c| c.0 == at);
            cell.map_or(Cell::Open, |c| c.1)
        }

        fn bottom(&self) -> i32 {
            -64
        }
    }

    #[test]
    fn they_stand_on_the_first_floor_below_however_deep() {
        let mut w = Blocks(vec![[0, 10, 0], [0, 3, 0]], vec![]);
        assert_eq!(
            ground(&mut w, [0.4, 80.3, 0.5], BODY),
            Some([0.4, 11.0, 0.5])
        );
        assert_eq!(
            ground(&mut w, [0.4, 11.0, 0.5], BODY),
            Some([0.4, 11.0, 0.5])
        );
        assert_eq!(ground(&mut w, [0.4, 3.9, 0.5], BODY), Some([0.4, 4.0, 0.5]));
    }

    #[test]
    fn who_is_in_a_block_comes_out_on_top_of_it() {
        let mut w = Blocks(vec![[0, 10, 0], [0, 11, 0]], vec![]);
        assert_eq!(
            ground(&mut w, [0.5, 10.5, 0.5], BODY),
            Some([0.5, 12.0, 0.5])
        );
    }

    #[test]
    fn nobody_is_put_in_harm_or_over_nothing() {
        let floor = vec![[0, 10, 0], [2, 10, 0]];
        let mut w = Blocks(floor.clone(), vec![([0, 11, 0], Cell::Harm)]);
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([2.5, 11.0, 0.5])
        );
        let mut w = Blocks(floor.clone(), vec![([0, 15, 0], Cell::Harm)]);
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([2.5, 11.0, 0.5]),
            "through lava"
        );
        let mut w = Blocks(floor, vec![([0, 15, 0], Cell::Water)]);
        assert_eq!(
            ground(&mut w, [0.5, 20.0, 0.5], BODY),
            Some([0.5, 15.0, 0.5])
        );
        assert_eq!(
            ground(&mut Blocks(vec![], vec![]), [0.5, 20.0, 0.5], BODY),
            None
        );
    }
}
