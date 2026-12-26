//! The Crafting Blueprint's rules (`BlueprintEntity`, `BlueprintMenu`, `BlueprintItem`,
//! `BlueprintOverlayRenderer.rebuild`): where a plate hangs and what holds it, which section a
//! point is in, and what one craft from a section takes.

use crate::collider::Aabb;
use crate::kinetics::{Axis, Dir};
use crate::mounted::y_rot;
use crate::place::clockwise;

pub const ENTITY: &str = "create:crafting_blueprint";

/// A section's slots: nine ingredients, the shown result and the second shown item.
pub const SLOTS: usize = 11;
pub const RESULT: usize = 9;
pub const SECOND: usize = 10;
/// The most a sneaking click makes.
pub const MOST: u32 = 64;
/// How often a plate looks whether it still hangs (`HangingEntity.tick`).
pub const CHECK_TICKS: u32 = 100;
/// `canPlayerUse`: how far past the entity reach the menu stays open.
pub const MENU_REACH: f64 = 8.0;

const HALF_THICK: f64 = 1.0 / 32.0;

/// A blueprint's place: the cell it hangs in, the way it faces, which way is down on a floor or
/// ceiling (`verticalOrientation`) and its sections a side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plate {
    pub pos: [i32; 3],
    pub facing: Dir,
    pub orientation: Dir,
    pub size: u8,
}

fn vertical(d: Dir) -> bool {
    d.axis() == Axis::Y
}

impl Plate {
    /// A plate as saved; None for one that can't be.
    pub fn new(pos: [i32; 3], facing: Dir, orientation: Dir, size: u8) -> Option<Plate> {
        let fits = vertical(facing) != vertical(orientation) && (1..=3).contains(&size);
        fits.then_some(Plate {
            pos,
            facing,
            orientation,
            size,
        })
    }

    /// `BlueprintItem.useOn`: hung in `pos` on the face `facing` by a player looking `toward`
    /// (`getHorizontalDirection`), the largest size `hangs` allows.
    pub fn placed(
        pos: [i32; 3],
        facing: Dir,
        toward: Dir,
        mut hangs: impl FnMut(&Plate) -> bool,
    ) -> Option<Plate> {
        let orientation = if vertical(facing) { toward } else { Dir::Down };
        (1..=3)
            .rev()
            .filter_map(|size| Plate::new(pos, facing, orientation, size))
            .find(|p| hangs(p))
    }

    /// Its rotation (`updateFacingWithBoundingBox`): yaw and pitch.
    pub fn rotation(&self) -> [f32; 2] {
        match self.facing {
            Dir::Up => [180.0 + y_rot(self.orientation), -90.0],
            Dir::Down => [180.0 + y_rot(self.orientation), 90.0],
            d => [y_rot(d), 0.0],
        }
    }

    /// The way a section's column counts.
    fn right(&self) -> [i32; 3] {
        let d = if vertical(self.facing) {
            clockwise(self.orientation)
        } else {
            clockwise(self.facing).opposite()
        };
        d.offset()
    }

    /// The way a section's row counts.
    fn up(&self) -> [i32; 3] {
        let d = match self.facing {
            Dir::Up => self.orientation,
            Dir::Down => self.orientation.opposite(),
            _ => Dir::Up,
        };
        d.offset()
    }

    /// The middle of the cell's part of the plate: the entity's position.
    pub fn at(&self) -> [f64; 3] {
        let n = self.facing.offset();
        [0, 1, 2].map(|i| f64::from(self.pos[i]) + 0.5 - f64::from(n[i]) * (0.5 - HALF_THICK))
    }

    /// The first column and row, from the plate's own cell.
    fn first(&self) -> i32 {
        -i32::from(self.size == 3)
    }

    /// `calculateBoundingBox`.
    pub fn bounds(&self) -> Aabb {
        let (at, right, up, n) = (self.at(), self.right(), self.up(), self.facing.offset());
        let middle = if self.size == 2 { 0.5 } else { 0.0 };
        let half = f64::from(self.size) / 2.0;
        let mut b = [0.0; 6];
        for i in 0..3 {
            let c = at[i] + f64::from(right[i] + up[i]) * middle;
            let h = if n[i] == 0 { half } else { HALF_THICK };
            b[i] = c - h;
            b[i + 3] = c + h;
        }
        b
    }

    /// The blocks that hold it, one behind each section.
    pub fn supports(&self) -> Vec<[i32; 3]> {
        let (right, up, n) = (self.right(), self.up(), self.facing.offset());
        let from = self.first();
        let to = from + i32::from(self.size);
        (from..to)
            .flat_map(|y| (from..to).map(move |x| (x, y)))
            .map(|(x, y)| {
                [0, 1, 2].map(|i| {
                    let along = right[i] * x + up[i] * y - n[i];
                    self.pos[i].saturating_add(along)
                })
            })
            .collect()
    }

    /// `getSectionAt`: the section `rel`, a point from the entity's position, is in.
    pub fn section_at(&self, rel: [f64; 3]) -> usize {
        let size = i32::from(self.size);
        let along = |d: [i32; 3]| {
            let v: f64 = (0..3).map(|i| rel[i] * f64::from(d[i])).sum();
            ((v + 0.5).floor() as i32 - self.first()).clamp(0, size - 1) as usize
        };
        along(self.right()) + along(self.up()) * usize::from(self.size)
    }

    pub fn sections(&self) -> usize {
        usize::from(self.size) * usize::from(self.size)
    }

    /// The plate as a schematic lays it, its middle now `at` and each direction what `turn` gives.
    /// Mirrored, a plate of two by two would reach the other way from its cell (it does in
    /// Create, off the blocks that hold it): its cell is the other one then.
    pub fn laid(&self, at: [f64; 3], turn: impl Fn(Dir) -> Option<Dir>) -> Option<Plate> {
        let pos = at.map(|v| v.floor() as i32);
        let mut laid = Plate::new(pos, turn(self.facing)?, turn(self.orientation)?, self.size)?;
        let right = Dir::from_offset(self.right()).and_then(turn)?.offset();
        if self.size == 2 && right != laid.right() {
            laid.pos = [0, 1, 2].map(|i| pos[i].saturating_add(right[i]));
        }
        Some(laid)
    }
}

/// `AABB.clip`: where the line `from`..`to` enters `b`, `from` itself inside it.
pub fn clip(b: &Aabb, from: [f64; 3], to: [f64; 3]) -> Option<[f64; 3]> {
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for i in 0..3 {
        let d = to[i] - from[i];
        if d.abs() < 1.0e-12 {
            if from[i] < b[i] || from[i] > b[i + 3] {
                return None;
            }
            continue;
        }
        let (a, c) = ((b[i] - from[i]) / d, (b[i + 3] - from[i]) / d);
        enter = enter.max(a.min(c));
        leave = leave.min(a.max(c));
    }
    (enter <= leave).then(|| [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * enter))
}

/// Where a client keeps its copies of the plates: before a camera at `eye`, near enough the middle
/// for a spyglass, and beside the look's line, on which their box would be met before anything else.
pub fn in_view(eye: [f64; 3], yaw: f32, pitch: f32) -> [f64; 3] {
    let look = crate::place::look_angle(yaw, pitch);
    let right = crate::place::look_angle(yaw + 90.0, 0.0);
    [0, 1, 2].map(|i| eye[i] + look[i] * 2.0 + right[i] * 0.15)
}

/// What moved a plate that is no longer where it hung.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moved {
    No,
    /// A piston's push, which breaks it (`HangingEntity.move`).
    Pushed,
    /// Set elsewhere: it hangs in that cell now (`HangingEntity.setPos`).
    Put([i32; 3]),
}

/// A push goes part of a block along one axis in a tick; anything else is a teleport.
pub fn moved(plate: &Plate, at: [f64; 3]) -> Moved {
    let home = plate.at();
    let by = [0, 1, 2].map(|i| at[i] - home[i]);
    if by.iter().all(|d| d.abs() < 1.0e-4) {
        return Moved::No;
    }
    let along: Vec<f64> = by.into_iter().filter(|d| d.abs() >= 1.0e-4).collect();
    if let [d] = along[..]
        && d.abs() < 0.99
    {
        return Moved::Pushed;
    }
    Moved::Put(at.map(|v| v.floor() as i32))
}

/// What one craft made.
#[derive(Clone, Debug, PartialEq)]
pub struct Made<M> {
    /// The recipe's id: a sneaking click goes on with the first one only.
    pub recipe: String,
    pub count: u32,
    pub what: M,
}

/// Why a pass made nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// These cells found no item.
    Missing(Vec<usize>),
    /// The items make nothing.
    NoRecipe,
    /// They no longer make what the first ones did, or more than a click makes.
    Enough,
}

/// One pass of `interactAt`: for each of the nine cells the inventory slot one item of it is taken
/// from.
#[derive(Clone, Debug, PartialEq)]
pub struct Pass<M> {
    pub from: [Option<usize>; 9],
    pub made: Result<Made<M>, Stop>,
}

/// Goes through the nine cells: one that `asks` takes one from the first slot of `counts` that
/// `fits` it. `before` is the recipe and the amount of the passes already made. With `made` an
/// error, `counts` still has what the pass found taken off.
pub fn pass<M>(
    asks: [bool; 9],
    counts: &mut [u32],
    before: Option<(&str, u32)>,
    mut fits: impl FnMut(usize, usize) -> bool,
    craft: impl FnOnce(&[Option<usize>; 9]) -> Option<Made<M>>,
) -> Pass<M> {
    let mut from = [None; 9];
    let mut missing = Vec::new();
    for cell in (0..9).filter(|c| asks[*c]) {
        let slot = (0..counts.len()).find(|&s| counts[s] > 0 && fits(cell, s));
        match slot {
            Some(s) => {
                counts[s] -= 1;
                from[cell] = Some(s);
            }
            None => missing.push(cell),
        }
    }
    let made = if missing.is_empty() {
        match (craft(&from), before) {
            (None, None) => Err(Stop::NoRecipe),
            (None, Some(_)) => Err(Stop::Enough),
            (Some(m), Some((recipe, _))) if m.recipe != recipe => Err(Stop::Enough),
            (Some(m), b) if m.count + b.map_or(0, |b| b.1) > MOST => Err(Stop::Enough),
            (Some(m), _) => Ok(m),
        }
    } else {
        Err(Stop::Missing(missing))
    };
    Pass { from, made }
}

/// What the overlay shows of a section (`rebuild`).
#[derive(Clone, Debug, PartialEq)]
pub struct Shown<M> {
    /// Slots of the inventory items come from, one entry an item.
    pub available: Vec<usize>,
    /// Cells nothing is there for.
    pub missing: Vec<usize>,
    /// What each pass makes; empty when it can't be made.
    pub made: Vec<Made<M>>,
    /// The items there make nothing at all.
    pub invalid: bool,
}

/// `BlueprintOverlayRenderer.rebuild`: the passes a click would make now, `repeat` for a sneaking
/// one, without the results going back in.
pub fn rebuild<M>(
    asks: [bool; 9],
    counts: &mut [u32],
    repeat: bool,
    mut fits: impl FnMut(usize, usize) -> bool,
    mut craft: impl FnMut(&[Option<usize>; 9]) -> Option<Made<M>>,
) -> Shown<M> {
    let mut out = Shown {
        available: Vec::new(),
        missing: Vec::new(),
        made: Vec::new(),
        invalid: false,
    };
    loop {
        let first = out.made.first().map(|m: &Made<M>| m.recipe.clone());
        let so_far: u32 = out.made.iter().map(|m| m.count).sum();
        let before = first.as_deref().map(|r| (r, so_far));
        let p = pass(asks, counts, before, &mut fits, &mut craft);
        let first_pass = out.made.is_empty();
        if p.made.is_ok() || first_pass {
            out.available.extend(p.from.into_iter().flatten());
        }
        match p.made {
            Ok(m) => out.made.push(m),
            Err(stop) => {
                if first_pass {
                    out.invalid = stop == Stop::NoRecipe;
                    if let Stop::Missing(cells) = stop {
                        out.missing = cells;
                    }
                }
                return out;
            }
        }
        if !repeat {
            return out;
        }
    }
}

/// `BlueprintMenu`'s shown result after the slots went from `before` to `now`: what the matrix
/// makes, marked as inferred, unless the player set an own one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Result9 {
    Keep,
    /// The recipe's result, or none.
    Infer,
    /// The player's own.
    Own,
}

/// Which slots of a section changed, and so what becomes of its result (`setChanged`,
/// `onCraftMatrixChanged`).
pub fn result_after(matrix_changed: bool, result_changed: bool, has_result: bool) -> Result9 {
    if matrix_changed {
        Result9::Infer
    } else if result_changed && has_result {
        Result9::Own
    } else {
        Result9::Keep
    }
}

/// `assignCompleteRecipe`'s cells of a shaped recipe's pattern, row by row without its blank
/// edges (`ShapedRecipePattern.shrink`): the cell and the letter there. None for one bigger than
/// three by three.
pub fn pattern_cells(rows: &[&str]) -> Option<Vec<(usize, char)>> {
    let filled: Vec<(usize, usize, char)> = rows
        .iter()
        .enumerate()
        .flat_map(|(y, row)| row.chars().enumerate().map(move |(x, c)| (x, y, c)))
        .filter(|(_, _, c)| *c != ' ')
        .collect();
    let left = filled.iter().map(|f| f.0).min()?;
    let top = filled.iter().map(|f| f.1).min()?;
    filled
        .into_iter()
        .map(|(x, y, c)| (x - left < 3 && y - top < 3).then(|| ((y - top) * 3 + x - left, c)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `VecHelper.rotate(vec, deg, axis)`.
    fn rotate(v: [f64; 3], deg: f64, axis: Axis) -> [f64; 3] {
        let (s, c) = deg.to_radians().sin_cos();
        let [x, y, z] = v;
        match axis {
            Axis::X => [x, y * c - z * s, z * c + y * s],
            Axis::Y => [x * c + z * s, y, z * c - x * s],
            Axis::Z => [x * c - y * s, y * c + x * s, z],
        }
    }

    fn plates() -> Vec<Plate> {
        let level = [Dir::North, Dir::South, Dir::West, Dir::East];
        let mut out = Vec::new();
        for size in 1..=3 {
            for d in level {
                out.push(Plate::new([3, 4, 5], d, Dir::Down, size).unwrap());
                for f in [Dir::Up, Dir::Down] {
                    out.push(Plate::new([3, 4, 5], f, d, size).unwrap());
                }
            }
        }
        out
    }

    #[test]
    fn a_point_is_in_the_section_creates_turn_gives() {
        for p in plates() {
            let b = p.bounds();
            let at = p.at();
            for step in 0..125 {
                let t = [step % 5, step / 5 % 5, step / 25].map(|v| f64::from(v) * 0.19 + 0.07);
                let rel = [0, 1, 2].map(|i| b[i] + (b[i + 3] - b[i]) * t[i] - at[i]);
                let [yaw, pitch] = p.rotation().map(f64::from);
                let v = rotate(rotate(rel, yaw, Axis::Y), -pitch, Axis::X);
                let more = if p.size == 3 { 1.5 } else { 0.5 };
                let cell = |v: f64| ((v + more).floor() as i32).clamp(0, i32::from(p.size) - 1);
                let java = if p.size == 1 {
                    0
                } else {
                    cell(v[0]) + cell(v[1]) * i32::from(p.size)
                };
                assert_eq!(p.section_at(rel) as i32, java, "{p:?} {rel:?}");
            }
        }
    }

    #[test]
    fn a_plate_laid_turned_or_mirrored_hangs_on_the_same_blocks() {
        // A quarter turn about the origin, and a mirror over x.
        let quarter = |v: [i32; 3]| [-v[2], v[1], v[0]];
        let mirror = |v: [i32; 3]| [-v[0], v[1], v[2]];
        for turn in [quarter as fn([i32; 3]) -> [i32; 3], mirror] {
            for p in plates() {
                let cell = turn(p.pos).map(f64::from);
                let n = turn(p.facing.offset()).map(f64::from);
                let at = [0, 1, 2].map(|i| cell[i] + 0.5 - n[i] * (0.5 - HALF_THICK));
                let laid = p.laid(at, |d| Dir::from_offset(turn(d.offset()))).unwrap();
                let sorted = |mut v: Vec<[i32; 3]>| {
                    v.sort_unstable();
                    v
                };
                let held = p.supports().into_iter().map(turn).collect();
                assert_eq!(sorted(laid.supports()), sorted(held), "{p:?}");
            }
        }
    }

    #[test]
    fn each_section_has_the_block_behind_it() {
        for p in plates() {
            let supports = p.supports();
            assert_eq!(supports.len(), p.sections());
            let n = p.facing.offset();
            for (i, s) in supports.iter().enumerate() {
                let front = [0, 1, 2].map(|a| f64::from(s[a] + n[a]) + 0.5 - p.at()[a]);
                assert_eq!(p.section_at(front), i, "{p:?}");
                let normal = (0..3).find(|a| n[*a] != 0).unwrap();
                assert_eq!(s[normal] + n[normal], p.pos[normal], "{p:?}");
                let b = p.bounds();
                for a in (0..3).filter(|a| n[*a] == 0) {
                    let c = f64::from(s[a]) + 0.5;
                    assert!(b[a] < c && c < b[a + 3], "{p:?} {s:?}");
                }
            }
        }
    }

    #[test]
    fn a_plate_lies_a_sixteenth_thick_on_its_support() {
        let p = Plate::new([0, 0, 0], Dir::Up, Dir::North, 1).unwrap();
        assert_eq!(p.bounds(), [0.0, 0.0, 0.0, 1.0, 0.0625, 1.0]);
        let p = Plate::new([0, 0, 0], Dir::South, Dir::Down, 3).unwrap();
        assert_eq!(p.bounds(), [-1.0, -1.0, 0.0, 2.0, 2.0, 0.0625]);
        let p = Plate::new([0, 0, 0], Dir::South, Dir::Down, 2).unwrap();
        assert_eq!(p.bounds(), [0.0, 0.0, 0.0, 2.0, 2.0, 0.0625]);
    }

    #[test]
    fn the_largest_that_hangs_is_placed() {
        let at = |most: u8| {
            Plate::placed([0; 3], Dir::Up, Dir::East, |p| p.size <= most)
                .map(|p| (p.size, p.orientation))
        };
        assert_eq!(at(3), Some((3, Dir::East)));
        assert_eq!(at(2), Some((2, Dir::East)));
        assert_eq!(at(0), None);
        let wall = Plate::placed([0; 3], Dir::West, Dir::East, |_| true).unwrap();
        assert_eq!(wall.orientation, Dir::Down);
        assert_eq!(Plate::new([0; 3], Dir::Up, Dir::Down, 1), None);
        assert_eq!(Plate::new([0; 3], Dir::Up, Dir::East, 4), None);
    }

    #[test]
    fn a_push_breaks_a_plate_and_a_teleport_moves_it() {
        let p = Plate::new([0, 0, 0], Dir::Up, Dir::North, 1).unwrap();
        let at = p.at();
        assert_eq!(moved(&p, at), Moved::No);
        assert_eq!(moved(&p, [at[0] + 0.51, at[1], at[2]]), Moved::Pushed);
        assert_eq!(
            moved(&p, [at[0], at[1] + 5.0, at[2]]),
            Moved::Put([0, 5, 0])
        );
        assert_eq!(moved(&p, [2.2, 3.4, 4.9]), Moved::Put([2, 3, 4]));
    }

    #[test]
    fn a_clients_copy_is_in_view_and_never_on_the_look() {
        let eye = [1.5, 70.0, -3.5];
        for yaw in (0..360).step_by(15) {
            for pitch in (-90..=90).step_by(15) {
                let (yaw, pitch) = (yaw as f32, pitch as f32);
                let look = crate::place::look_angle(yaw, pitch);
                let at = in_view(eye, yaw, pitch);
                // The row's box, a sixteenth.
                let [x, y, z] = at;
                let b = [x - 0.032, y, z - 0.032, x + 0.032, y + 0.0625, z + 0.032];
                let far = [0, 1, 2].map(|i| eye[i] + look[i] * 6.0);
                assert_eq!(clip(&b, eye, far), None, "{yaw} {pitch}");
                let ahead: f64 = (0..3).map(|i| (at[i] - eye[i]) * look[i]).sum();
                let off: f64 = (0..3).map(|i| (at[i] - eye[i]).powi(2)).sum();
                assert!(
                    ahead / off.sqrt() > 5f64.to_radians().cos(),
                    "{yaw} {pitch}"
                );
            }
        }
    }

    #[test]
    fn a_line_meets_the_plate_where_it_enters() {
        let b = [0.0, 0.0, 0.0, 1.0, 0.0625, 1.0];
        assert_eq!(
            clip(&b, [0.5, 2.0, 0.5], [0.5, -2.0, 0.5]),
            Some([0.5, 0.0625, 0.5])
        );
        assert_eq!(clip(&b, [0.5, 2.0, 0.5], [0.5, 1.0, 0.5]), None);
        assert_eq!(clip(&b, [2.0, 2.0, 0.5], [2.0, -2.0, 0.5]), None);
    }

    fn made(recipe: &str, count: u32) -> Option<Made<()>> {
        Some(Made {
            recipe: recipe.to_owned(),
            count,
            what: (),
        })
    }

    fn cells(n: usize) -> [bool; 9] {
        std::array::from_fn(|i| i < n)
    }

    #[test]
    fn a_pass_takes_one_for_each_cell_from_the_first_slot_that_fits() {
        let mut counts = [1, 0, 5];
        let p = pass(cells(3), &mut counts, None, |_, _| true, |_| made("a", 1));
        assert_eq!(p.from[..4], [Some(0), Some(2), Some(2), None]);
        assert_eq!(counts, [0, 0, 3]);
        assert!(p.made.is_ok());
        let mut counts = [1];
        let p = pass(cells(3), &mut counts, None, |_, _| true, |_| made("a", 1));
        assert_eq!(p.made, Err(Stop::Missing(vec![1, 2])));
    }

    #[test]
    fn a_pass_stops_at_another_recipe_and_past_a_stack() {
        let go = |before, now| pass(cells(1), &mut [9], before, |_, _| true, |_| now).made;
        assert_eq!(go(None, None), Err(Stop::NoRecipe));
        assert_eq!(go(Some(("a", 1)), made("b", 1)), Err(Stop::Enough));
        assert_eq!(go(Some(("a", 61)), made("a", 4)), Err(Stop::Enough));
        assert!(go(Some(("a", 60)), made("a", 4)).is_ok());
    }

    #[test]
    fn the_overlay_counts_what_a_click_takes() {
        let one = rebuild(cells(2), &mut [10], false, |_, _| true, |_| made("a", 1));
        assert_eq!((one.available.len(), one.made.len()), (2, 1));
        let many = rebuild(cells(2), &mut [11], true, |_, _| true, |_| made("a", 4));
        assert_eq!((many.available.len(), many.made.len()), (10, 5));
        assert!(many.missing.is_empty() && !many.invalid);
        let most = rebuild(cells(1), &mut [64], true, |_, _| true, |_| made("a", 4));
        assert_eq!(most.made.len(), 16);
        let short = rebuild(cells(3), &mut [2], true, |_, _| true, |_| made("a", 4));
        assert_eq!((short.available, short.missing), (vec![0, 0], vec![2]));
        let none = rebuild(cells(1), &mut [2], true, |_, _| true, |_| None::<Made<()>>);
        assert!(none.invalid && none.made.is_empty());
    }

    #[test]
    fn a_recipes_ingredients_lie_as_its_pattern() {
        let cells = |rows: &[&str]| pattern_cells(rows);
        assert_eq!(
            cells(&["AB", " C"]),
            Some(vec![(0, 'A'), (1, 'B'), (4, 'C')])
        );
        assert_eq!(
            cells(&["   ", " A ", " B "]),
            Some(vec![(0, 'A'), (3, 'B')])
        );
        assert_eq!(cells(&["AAAA"]), None);
        assert_eq!(cells(&["  "]), None);
    }

    #[test]
    fn a_result_is_inferred_until_the_player_sets_one() {
        assert_eq!(result_after(true, false, false), Result9::Infer);
        assert_eq!(result_after(false, true, true), Result9::Own);
        assert_eq!(result_after(false, true, false), Result9::Keep);
        assert_eq!(result_after(false, false, true), Result9::Keep);
    }
}
