//! Create's mechanical crafter (`MechanicalCrafterBlock`, `MechanicalCrafterBlockEntity`,
//! `RecipeGridHandler`, `MechanicalCraftingInput`, `MechanicalCraftingRecipe`): crafters facing
//! the same way, each pointing at the next, pass their items along their chain as one grid; the
//! last one crafts what the grid makes (a crafting recipe, else a mechanical crafting one) and
//! puts the result into what it points at, or throws everything out.

use crate::kinetics::{Axis, Dir};
use crate::processing::can_be_automated;

/// Catnip's `Pointing`, with its `xRotation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointing {
    Up,
    Left,
    Down,
    Right,
}

impl Pointing {
    pub fn read(name: &str) -> Option<Pointing> {
        Some(match name {
            "up" => Pointing::Up,
            "left" => Pointing::Left,
            "down" => Pointing::Down,
            "right" => Pointing::Right,
            _ => return None,
        })
    }

    /// `GroupedItems.mergeOnto`: where a crafter's grid lands in its target's.
    pub fn merge_offset(self) -> (i32, i32) {
        match self {
            Pointing::Left => (1, 0),
            Pointing::Right => (-1, 0),
            Pointing::Down => (0, 1),
            Pointing::Up => (0, -1),
        }
    }
}

/// `MechanicalCrafterBlock.getTargetDirection`: up turned by `-xRotation` about z (left 270,
/// down 180, right 90), then by `horizontalAngle(facing)` about y.
pub fn target(facing: Dir, pointing: Pointing) -> Dir {
    // (x, y) after the turn about z.
    let (x, y) = match pointing {
        Pointing::Up => (0, 1),
        Pointing::Down => (0, -1),
        Pointing::Left => (-1, 0),
        Pointing::Right => (1, 0),
    };
    if y != 0 {
        return if y > 0 { Dir::Up } else { Dir::Down };
    }
    // `VecHelper.rotate` about y by south 0, west -90, north 180, east -270 (x' = x cos + z sin,
    // z' = -x sin).
    let (s, c): (i32, i32) = match facing {
        Dir::South => (0, 1),
        Dir::West => (-1, 0),
        Dir::North => (0, -1),
        _ => (1, 0),
    };
    let (nx, nz) = (x * c, -x * s);
    match (nx, nz) {
        (1, _) => Dir::East,
        (-1, _) => Dir::West,
        (_, 1) => Dir::South,
        _ => Dir::North,
    }
}

/// `p` moved one block toward `d`.
fn step(p: [i32; 3], d: Dir) -> [i32; 3] {
    let o = d.offset();
    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
}

/// `RecipeGridHandler.getTargetingCrafter`: the crafter `p` points at, facing the same way. `at`
/// gives the facing and pointing of the crafter at a place (None: no crafter there).
pub fn target_of(
    p: [i32; 3],
    at: impl Fn([i32; 3]) -> Option<(Dir, Pointing)>,
) -> Option<[i32; 3]> {
    let (f, pointing) = at(p)?;
    let t = step(p, target(f, pointing));
    (at(t)?.0 == f).then_some(t)
}

/// `RecipeGridHandler.getPrecedingCrafters`: crafters beside `p` in its plane, facing the same
/// way, pointing at it.
pub fn preceding(p: [i32; 3], at: impl Fn([i32; 3]) -> Option<(Dir, Pointing)>) -> Vec<[i32; 3]> {
    let Some((f, pointing)) = at(p) else {
        return Vec::new();
    };
    let own = target(f, pointing);
    Dir::ALL
        .into_iter()
        .filter(|d| d.axis() != f.axis() && *d != own)
        .filter_map(|d| {
            let n = step(p, d);
            let (nf, np) = at(n)?;
            (nf == f && target(nf, np) == d.opposite()).then_some(n)
        })
        .collect()
}

/// `RecipeGridHandler.getAllCraftersOfChainIf`: the chain through `root`, following targets and
/// preceding crafters; None for a loop, or (unless `all`) when one of them fails `test`, or when
/// all do.
pub fn chain(
    root: [i32; 3],
    at: impl Fn([i32; 3]) -> Option<(Dir, Pointing)>,
    mut test: impl FnMut([i32; 3]) -> bool,
    all: bool,
) -> Option<Vec<[i32; 3]>> {
    let mut frontier = std::collections::VecDeque::from([(root, None)]);
    let mut chain: Vec<[i32; 3]> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut empty, mut all_empty) = (false, true);
    while let Some((current, last)) = frontier.pop_front() {
        if !seen.insert(current) {
            return None;
        }
        if test(current) {
            all_empty = false;
        } else {
            empty = true;
        }
        chain.push(current);
        if let Some(t) = target_of(current, &at)
            && Some(t) != last
        {
            frontier.push_back((t, Some(current)));
        }
        for p in preceding(current, &at) {
            if Some(p) != last {
                frontier.push_back((p, Some(current)));
            }
        }
    }
    (!(empty && !all || all_empty)).then_some(chain)
}

/// Where a chain was thrown out and the cell beside one of its crafters was not loaded: what of the
/// chain is there goes the same way once it is ([`crate::world::CreateWorld::cut_chains_came`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cut {
    pub from: [i32; 3],
    /// From `from` to the cell beside it.
    pub toward: Dir,
    pub facing: Dir,
    /// `from` pointed at that cell; else a crafter there is of the chain if it points at `from`.
    pub points: bool,
    /// What waits in the slots goes too.
    pub slots: bool,
}

impl Cut {
    pub fn next(&self) -> [i32; 3] {
        step(self.from, self.toward)
    }

    /// Whether the crafter in the other cell, facing and pointing so, is of the chain.
    pub fn joins(&self, (facing, pointing): (Dir, Pointing)) -> bool {
        facing == self.facing && (self.points || target(facing, pointing) == self.toward.opposite())
    }

    pub fn to_ints(self) -> [i32; 4] {
        let index = |d: Dir| Dir::ALL.iter().position(|a| *a == d).unwrap_or(0) as i32;
        let flags = index(self.toward)
            | index(self.facing) << 3
            | i32::from(self.points) << 6
            | i32::from(self.slots) << 7;
        let [x, y, z] = self.from;
        [x, y, z, flags]
    }

    pub fn from_ints([x, y, z, flags]: [i32; 4]) -> Option<Cut> {
        Some(Cut {
            from: [x, y, z],
            toward: *Dir::ALL.get((flags & 7) as usize)?,
            facing: *Dir::ALL.get((flags >> 3 & 7) as usize)?,
            points: flags & 64 != 0,
            slots: flags & 128 != 0,
        })
    }
}

/// `MechanicalCrafterBlockEntity.Phase`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Accepting,
    Assembling,
    Exporting,
    Waiting,
    Crafting,
    Inserting,
}

/// `Inventory.insertItem` as an item goes into a crafter.
pub const INSERT: (&str, f32, f32) = ("minecraft:entity.item_frame.add_item", 0.25, 0.5);
/// `AllSoundEvents.CRAFTER_CLICK`'s events, at their relative volumes and pitches.
pub const CLICK: [(&str, f32, f32); 2] = [
    ("minecraft:block.netherite_block.hit", 0.25, 1.0),
    ("minecraft:block.wooden_trapdoor.open", 0.125, 1.0),
];
/// `AllSoundEvents.CRAFTER_CRAFT`'s events.
pub const CRAFT: [(&str, f32, f32); 1] = [("minecraft:entity.item.break", 0.125, 0.75)];

/// `MechanicalCrafterBlockEntity.tick` when the grid is passed on: `CRAFTER_CLICK` at the size
/// the target holds after the merge, `.5` to `1.5` (`grid.size() * 1/16 + .5`), only when the
/// grid had an item.
pub fn export_sound(target_grid: usize) -> Vec<crate::sound::Played> {
    let pitch = target_grid as f32 / 16.0 + 0.5;
    crate::sound::entry(&CLICK, 1.0, pitch)
}

/// `MechanicalCrafterBlockEntity.tick` at the middle of a craft: `CRAFTER_CLICK` at pitch 2 and
/// `CRAFTER_CRAFT`.
pub fn craft_sound() -> Vec<crate::sound::Played> {
    let mut all = crate::sound::entry(&CLICK, 1.0, 2.0);
    all.extend(crate::sound::entry(&CRAFT, 1.0, 1.0));
    all
}

/// `tick` halfway through a craft: the countdown crossed below 1000 this tick.
pub fn craft_sound_due(phase: Phase, before: i32, after: i32) -> bool {
    phase == Phase::Crafting && before >= 1000 && after < 1000
}

/// One cell's stack as a crafter's grid keeps it: its item id, its count and, for a stack with
/// components (a name, an enchantment, damage, custom data...), the rest of the stack as the
/// glue serialized it. The engine never reads `data`: it only keeps it, moves it and compares
/// it, so a stack goes out of the grid exactly as it went in. A plain stack has no `data`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Stack {
    pub id: String,
    pub count: u8,
    pub data: Option<Vec<u8>>,
}

impl Stack {
    /// `count` of item `id`, with no components.
    pub fn plain(id: impl Into<String>, count: u8) -> Stack {
        Stack {
            id: id.into(),
            count,
            data: None,
        }
    }

    /// `ItemStack.isSameItemSameComponents`: the same item and data, whatever the counts.
    pub fn same_kind(&self, other: &Stack) -> bool {
        self.id == other.id && self.data == other.data
    }
}

/// A cell of a grid: its place (`x` along, `y` up) and its stack.
pub type Cell = ((i32, i32), Stack);

/// A crafter's typed state: its phase, `countDown`, the grid it holds (`groupedItems`), and its
/// lazy tick (`setLazyTickRate(20)`).
#[derive(Clone, Debug, PartialEq)]
pub struct Crafter {
    pub phase: Phase,
    pub count_down: i32,
    pub grid: Vec<Cell>,
    pub lazy: crate::block_entity::SmartBlockEntity,
}

impl Default for Crafter {
    /// Idle and empty, with the lazy tick rate 20 (not `SmartBlockEntity`'s default, 10).
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            count_down: 0,
            grid: Vec::new(),
            lazy: crate::block_entity::SmartBlockEntity::new(20),
        }
    }
}

/// `getCountDownSpeed`: the speed held between 4 and 250 (0 when still).
pub fn count_down_speed(rpm: f32) -> i32 {
    if rpm == 0.0 {
        0
    } else {
        (rpm.abs() as i32).clamp(4, 250)
    }
}

/// The crafter's `countDown` a client works out `elapsed` ticks after it was told `told`, as the
/// client's own `tick` runs it on by `step` ([`count_down_speed`]) each tick; a still one stands.
pub fn shown_count_down(told: i32, step: i32, elapsed: i64) -> i32 {
    (i64::from(told) - i64::from(step) * elapsed.max(0)).max(0) as i32
}

/// `MechanicalCraftingInput.of`: the grid cut to its items, row by row from the top, as the
/// index in `grid` of the cell in each place.
pub fn layout<T>(grid: &[((i32, i32), T)]) -> (usize, usize, Vec<Option<usize>>) {
    if grid.is_empty() {
        return (0, 0, Vec::new());
    }
    let min_x = grid.iter().map(|g| g.0.0).min().unwrap_or(0);
    let max_x = grid.iter().map(|g| g.0.0).max().unwrap_or(0);
    let min_y = grid.iter().map(|g| g.0.1).min().unwrap_or(0);
    let max_y = grid.iter().map(|g| g.0.1).max().unwrap_or(0);
    let (w, h) = ((max_x - min_x + 1) as usize, (max_y - min_y + 1) as usize);
    let mut cells = vec![None; w * h];
    for (i, ((x, y), _)) in grid.iter().enumerate() {
        let col = (x - min_x) as usize;
        let row = (max_y - y) as usize;
        cells[row * w + col] = Some(i);
    }
    (w, h, cells)
}

/// [`layout`] with each cell's item id, as recipes match it.
pub fn input(grid: &[Cell]) -> (usize, usize, Vec<Option<String>>) {
    let (w, h, cells) = layout(grid);
    let ids = cells
        .into_iter()
        .map(|c| c.map(|i| grid[i].1.id.clone()))
        .collect();
    (w, h, ids)
}

/// `RecipeGridHandler`'s grid after a craft: the result where the grid was (`new
/// GroupedItems(result)`), then each crafting remainder merged on to its left in turn
/// (`container.mergeOnto(groupedItems, Pointing.LEFT)`: one place to the right of the last).
pub fn crafted(result: Stack, containers: Vec<Stack>) -> Vec<Cell> {
    let mut grid = vec![((0, 0), result)];
    grid.extend(
        containers
            .into_iter()
            .enumerate()
            .map(|(i, s)| ((i as i32 + 1, 0), s)),
    );
    grid
}

/// Why a `create:mechanical_crafting` file is not a recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    /// No rows, or nothing but spaces.
    Empty,
    /// A symbol of the pattern its key doesn't name, or names no items of.
    UnknownSymbol(char),
    /// `copy_from` is not one symbol other than a space.
    CopySymbol(String),
    /// `copy_from`'s symbol is not in the key.
    CopyNotInKey(char),
    /// `copy_from`'s symbol is in the pattern `n` times, not once.
    CopyCount(char, usize),
    /// A recipe that copies makes `n` items, not one.
    CopyResultCount(u8),
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatternError::Empty => f.write_str("the pattern is empty"),
            PatternError::UnknownSymbol(c) => write!(f, "symbol '{c}' is not in the key"),
            PatternError::CopySymbol(s) => {
                write!(
                    f,
                    "copy_from must be one symbol other than a space, not {s:?}"
                )
            }
            PatternError::CopyNotInKey(c) => write!(f, "copy_from symbol '{c}' is not in the key"),
            PatternError::CopyCount(c, n) => write!(
                f,
                "copy_from symbol '{c}' must be in the pattern once, not {n} times"
            ),
            PatternError::CopyResultCount(n) => write!(
                f,
                "a recipe with copy_from must make a single item, not {n}"
            ),
        }
    }
}

/// A `create:mechanical_crafting` recipe: its pattern's cells (each the items it takes), whether
/// it also fits mirrored (`acceptMirrored`), its result, and the cell (row by row from the top)
/// whose stack's components its result takes, if it names one (`copy_from`).
#[derive(Clone, Debug, PartialEq)]
pub struct Shaped {
    pub width: usize,
    pub height: usize,
    pub cells: Vec<Option<Vec<String>>>,
    pub mirrored: bool,
    pub result: (String, u8),
    pub copy_from: Option<usize>,
}

/// Which recipe a grid makes ([`find`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// None of them.
    None,
    /// Recipe `index`; when it copies, from the cell of the grid at `source`.
    Recipe { index: usize, source: Option<usize> },
    /// Recipe `index` fits both ways round, and the two ways name different stacks to copy
    /// from: the grid makes nothing, rather than one of them picked.
    Ambiguous(usize),
}

fn copy_symbol(copy_from: Option<&str>) -> Result<Option<char>, PatternError> {
    let Some(s) = copy_from else {
        return Ok(None);
    };
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c != ' ' => Ok(Some(c)),
        _ => Err(PatternError::CopySymbol(s.to_owned())),
    }
}

fn check_copy_rules(
    symbol: char,
    in_key: bool,
    occurrences: usize,
    result_count: u8,
) -> Result<(), PatternError> {
    if !in_key {
        return Err(PatternError::CopyNotInKey(symbol));
    }
    if occurrences != 1 {
        return Err(PatternError::CopyCount(symbol, occurrences));
    }
    if result_count != 1 {
        return Err(PatternError::CopyResultCount(result_count));
    }
    Ok(())
}

impl Shaped {
    /// Checks `copy_from` against the pattern and key before a result is resolved: one symbol
    /// other than a space, in the key, in the pattern once, and with a result count of one.
    /// `key` answers whether the key names a symbol.
    pub fn check_copy_from(
        pattern: &[&str],
        key: impl Fn(char) -> bool,
        copy_from: Option<&str>,
        result_count: u8,
    ) -> Result<(), PatternError> {
        let Some(symbol) = copy_symbol(copy_from)? else {
            return Ok(());
        };
        let occurrences = pattern
            .iter()
            .flat_map(|l| l.chars())
            .filter(|&c| c == symbol)
            .count();
        check_copy_rules(symbol, key(symbol), occurrences, result_count)
    }

    /// `ShapedRecipePattern.of` from a recipe file's `pattern` rows: the pattern cut to its
    /// symbols (`shrink`: rows and columns of spaces round it go), each symbol's items from
    /// `key` (None: the key doesn't name it), and the `copy_from` symbol, which must be one
    /// symbol other than a space, in the key, in the pattern exactly once, with a result of
    /// one item.
    pub fn parse(
        pattern: &[&str],
        key: impl Fn(char) -> Option<Vec<String>>,
        mirrored: bool,
        result: (String, u8),
        copy_from: Option<&str>,
    ) -> Result<Shaped, PatternError> {
        // A shorter row reads as ending in spaces, as the port always read it.
        let width = pattern.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let rows: Vec<Vec<char>> = pattern
            .iter()
            .map(|l| {
                let mut r: Vec<char> = l.chars().collect();
                r.resize(width, ' ');
                r
            })
            .collect();
        let filled = |c: &char| *c != ' ';
        let used_rows: Vec<usize> = (0..rows.len())
            .filter(|&r| rows[r].iter().any(filled))
            .collect();
        let used_cols: Vec<usize> = (0..width)
            .filter(|&c| rows.iter().any(|r| filled(&r[c])))
            .collect();
        let (Some(&r0), Some(&r1), Some(&c0), Some(&c1)) = (
            used_rows.first(),
            used_rows.last(),
            used_cols.first(),
            used_cols.last(),
        ) else {
            return Err(PatternError::Empty);
        };
        let copy = copy_symbol(copy_from)?;
        let (width, height) = (c1 - c0 + 1, r1 - r0 + 1);
        let mut cells = Vec::with_capacity(width * height);
        let mut source = Vec::new();
        for row in &rows[r0..=r1] {
            for &ch in &row[c0..=c1] {
                if ch == ' ' {
                    cells.push(None);
                    continue;
                }
                if copy == Some(ch) {
                    source.push(cells.len());
                }
                cells.push(Some(key(ch).ok_or(PatternError::UnknownSymbol(ch))?));
            }
        }
        let copy_from = match copy {
            None => None,
            Some(c) => {
                check_copy_rules(c, key(c).is_some(), source.len(), result.1)?;
                Some(source[0])
            }
        };
        Ok(Shaped {
            width,
            height,
            cells,
            mirrored,
            result,
            copy_from,
        })
    }

    /// `ShapedRecipePattern.matches` on the cut grid, each way round it may be read: whether it
    /// fits as it is, and whether it fits mirrored (only when allowed).
    pub fn fits(&self, w: usize, h: usize, cells: &[Option<String>]) -> (bool, bool) {
        if (w, h) != (self.width, self.height) || cells.len() != w * h {
            return (false, false);
        }
        let fits = |mirror: bool| {
            (0..h).all(|r| {
                (0..w).all(|c| {
                    let p = &self.cells[r * w + if mirror { w - 1 - c } else { c }];
                    match (p, &cells[r * w + c]) {
                        (None, None) => true,
                        (Some(items), Some(i)) => items.iter().any(|x| x == i),
                        _ => false,
                    }
                })
            })
        };
        (fits(false), self.mirrored && fits(true))
    }

    /// Whether the cut grid makes this recipe, either way round it may be read.
    pub fn matches(&self, w: usize, h: usize, cells: &[Option<String>]) -> bool {
        let (direct, mirrored) = self.fits(w, h, cells);
        direct || mirrored
    }

    /// The place in the cut grid (row by row from the top) of the cell this recipe copies
    /// from, read `mirror`ed or not.
    pub fn source_cell(&self, mirror: bool) -> Option<usize> {
        let i = self.copy_from?;
        let (r, c) = (i / self.width, i % self.width);
        Some(r * self.width + if mirror { self.width - 1 - c } else { c })
    }
}

/// `MechanicalCraftingRecipe` lookup on a grid: the first of `recipes` it makes, and the cell
/// of the grid that recipe copies from, through the way round it fits. When it fits both ways
/// round and the two cells hold different stacks, the grid makes nothing ([`Found::Ambiguous`]):
/// no other cell is taken in their place.
pub fn find<'a>(recipes: impl IntoIterator<Item = &'a Shaped>, grid: &[Cell]) -> Found {
    let (w, h, places) = layout(grid);
    let ids: Vec<Option<String>> = places
        .iter()
        .map(|c| c.map(|i| grid[i].1.id.clone()))
        .collect();
    for (index, recipe) in recipes.into_iter().enumerate() {
        let (direct, mirrored) = recipe.fits(w, h, &ids);
        if !direct && !mirrored {
            continue;
        }
        if recipe.copy_from.is_none() {
            return Found::Recipe {
                index,
                source: None,
            };
        }
        let at = |mirror: bool| recipe.source_cell(mirror).and_then(|p| places[p]);
        let source = match (direct, mirrored) {
            (true, true) => {
                let (a, b) = (at(false), at(true));
                match (a, b) {
                    (Some(a), Some(b)) if grid[a].1.same_kind(&grid[b].1) => Some(a),
                    _ => return Found::Ambiguous(index),
                }
            }
            (true, false) => at(false),
            _ => at(true),
        };
        let Some(source) = source else {
            return Found::Ambiguous(index);
        };
        return Found::Recipe {
            index,
            source: Some(source),
        };
    }
    Found::None
}

/// The rotation axis of a crafter facing `facing` (its cog's).
pub fn axis(facing: Dir) -> Axis {
    facing.axis()
}

/// `maxFireworkIngredientsInCrafter` at its default (`CRecipes`): the port reads no server config.
pub const MAX_FIREWORK_INGREDIENTS: usize = 9;

/// `CrafterUnpackingHandler.unpack`: how a package of `counts` (each stack's count) fills `slots`
/// crafters in their group's order, one item each: crafter and stack, by index. The first stack a
/// crafter `takes` (its place in the ordered recipe names it, and it has room) goes in. None when
/// something of the package is left.
pub fn unpack_order(
    slots: usize,
    counts: &[u32],
    takes: impl Fn(usize, usize) -> bool,
) -> Option<Vec<(usize, usize)>> {
    let mut left = counts.to_vec();
    let mut placed = Vec::new();
    for slot in 0..slots {
        if let Some(stack) = (0..left.len()).find(|&i| left[i] > 0 && takes(slot, i)) {
            left[stack] -= 1;
            placed.push((slot, stack));
        }
    }
    left.iter().all(|&n| n == 0).then_some(placed)
}

/// `RecipeGridHandler.isRecipeAllowed`: whether a crafter may use the crafting recipe `id` the
/// grid matched, `items` its filled cells. A firework rocket of more ingredients than allowed is
/// refused, as is a recipe for hands only.
pub fn crafting_allowed(
    id: &str,
    firework_rocket: bool,
    items: usize,
    max_firework: usize,
) -> bool {
    !(firework_rocket && items > max_firework) && can_be_automated(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordered_recipe_fills_its_own_slots() {
        // A pickaxe: three ingots, a stick below, another below that; the package holds the
        // sticks first.
        let recipe = ["iron", "iron", "iron", "", "stick", "", "", "stick", ""];
        let package = ["stick", "iron"];
        let fits = |slot: usize, i: usize| recipe[slot] == package[i];
        assert_eq!(
            unpack_order(9, &[2, 3], fits),
            Some(vec![(0, 1), (1, 1), (2, 1), (4, 0), (7, 0)])
        );
        // One item too many, a crafter too few, or one that is taken.
        assert_eq!(unpack_order(9, &[2, 4], fits), None);
        assert_eq!(unpack_order(7, &[2, 3], fits), None);
        assert_eq!(unpack_order(9, &[2, 3], |s, i| s != 4 && fits(s, i)), None);
        // Fewer items than the recipe names go in as far as they reach.
        assert_eq!(unpack_order(9, &[0, 1], fits), Some(vec![(0, 1)]));
    }

    #[test]
    fn a_crafter_skips_hand_only_recipes_and_fireworks_of_too_many_ingredients() {
        let max = MAX_FIREWORK_INGREDIENTS;
        assert!(crafting_allowed("minecraft:stick", false, 2, max));
        assert!(!crafting_allowed("x:stick_manual_only", false, 2, max));
        assert!(crafting_allowed(
            "minecraft:firework_rocket",
            true,
            max,
            max
        ));
        assert!(!crafting_allowed(
            "minecraft:firework_rocket",
            true,
            max + 1,
            max
        ));
        assert!(!crafting_allowed("minecraft:firework_rocket", true, 4, 3));
        assert!(crafting_allowed("minecraft:stick", false, 4, 3));
    }

    #[test]
    fn crafters_lazy_tick_fires_every_twenty_one_ticks() {
        let mut lazy = Crafter::default().lazy;
        let fired: Vec<i32> = (1..=42).filter(|_| lazy.tick()).collect();
        assert_eq!(fired, [1, 21, 42]);
    }

    #[test]
    fn a_still_crafter_s_shown_countdown_stands() {
        assert_eq!(shown_count_down(2000, 64, 10), 1360);
        assert_eq!(shown_count_down(900, 0, 10_000), 900);
        assert_eq!(shown_count_down(2000, 250, 100), 0);
    }

    #[test]
    fn crafters_point_by_their_facing_and_grids_read_from_the_top() {
        // Facing south: left is west, right east; facing north the other way round.
        assert_eq!(target(Dir::South, Pointing::Left), Dir::West);
        assert_eq!(target(Dir::South, Pointing::Right), Dir::East);
        assert_eq!(target(Dir::North, Pointing::Left), Dir::East);
        assert_eq!(target(Dir::East, Pointing::Left), Dir::South);
        assert_eq!(target(Dir::West, Pointing::Down), Dir::Down);
        // A coal above a stick: the top row first.
        let grid = vec![
            ((0, 0), Stack::plain("stick", 1)),
            ((0, 1), Stack::plain("coal", 1)),
        ];
        let (w, h, cells) = input(&grid);
        assert_eq!((w, h), (1, 2));
        assert_eq!(cells, vec![Some("coal".into()), Some("stick".into())]);
        let torch = Shaped {
            width: 1,
            height: 2,
            cells: vec![Some(vec!["coal".into()]), Some(vec!["stick".into()])],
            mirrored: true,
            result: ("torch".into(), 4),
            copy_from: None,
        };
        assert!(torch.matches(w, h, &cells));
        assert!(!torch.matches(1, 2, &[Some("stick".into()), Some("coal".into())]));
        assert_eq!(
            (
                count_down_speed(16.0),
                count_down_speed(1.0),
                count_down_speed(-999.0)
            ),
            (16, 4, 250)
        );
    }

    /// Passing a grid on clicks at the size the target then holds `.5` to `1.5`; the middle of
    /// a craft clicks at pitch 2 and crafts.
    #[test]
    fn a_crafter_clicks_passing_a_grid_on_and_twice_as_it_crafts() {
        assert_eq!(
            export_sound(0),
            vec![
                ("minecraft:block.netherite_block.hit", 0.25, 0.5),
                ("minecraft:block.wooden_trapdoor.open", 0.125, 0.5),
            ]
        );
        assert_eq!(export_sound(16)[0].2, 1.5);
        assert_eq!(
            craft_sound(),
            vec![
                ("minecraft:block.netherite_block.hit", 0.25, 2.0),
                ("minecraft:block.wooden_trapdoor.open", 0.125, 2.0),
                ("minecraft:entity.item.break", 0.125, 0.75),
            ]
        );
    }

    /// The click and craft happen the one tick the countdown crosses 1000, even over it.
    #[test]
    fn a_craft_sounds_once_as_its_countdown_crosses_the_middle() {
        assert!(!craft_sound_due(Phase::Crafting, 1016, 1000));
        assert!(craft_sound_due(Phase::Crafting, 1016, 900));
        assert!(craft_sound_due(Phase::Crafting, 1000, 984));
        assert!(!craft_sound_due(Phase::Exporting, 1016, 900));
        assert!(!craft_sound_due(Phase::Crafting, 900, 884));
    }

    /// Two crafters pointing at a third, which points on at a fourth: the chain is all four from
    /// any of them; a loop is none; one beside them, pointing away, is not in it.
    #[test]
    fn a_chain_follows_targets_and_preceding_crafters() {
        use std::collections::HashMap;
        // Facing south: right is east, left west.
        let mut at: HashMap<[i32; 3], (Dir, Pointing)> = HashMap::from([
            ([0, 0, 0], (Dir::South, Pointing::Right)),
            ([2, 0, 0], (Dir::South, Pointing::Left)),
            ([1, 0, 0], (Dir::South, Pointing::Up)),
            ([1, 1, 0], (Dir::South, Pointing::Up)),
            ([0, 1, 0], (Dir::South, Pointing::Up)),
        ]);
        let look = |m: &HashMap<[i32; 3], (Dir, Pointing)>| {
            let m = m.clone();
            move |p: [i32; 3]| m.get(&p).copied()
        };
        assert_eq!(target_of([0, 0, 0], look(&at)), Some([1, 0, 0]));
        let mut before = preceding([1, 0, 0], look(&at));
        before.sort();
        assert_eq!(before, [[0, 0, 0], [2, 0, 0]]);
        for root in [[0, 0, 0], [1, 1, 0], [2, 0, 0]] {
            let mut c = chain(root, look(&at), |_| true, true).unwrap();
            c.sort();
            assert_eq!(c, [[0, 0, 0], [1, 0, 0], [1, 1, 0], [2, 0, 0]], "{root:?}");
        }
        // One failing the test: no chain unless all are asked for.
        assert!(chain([0, 0, 0], look(&at), |p| p != [2, 0, 0], false).is_none());
        assert!(chain([0, 0, 0], look(&at), |p| p != [2, 0, 0], true).is_some());
        assert!(chain([0, 0, 0], look(&at), |_| false, true).is_none());
        // Facing another way, a crafter is no part of it.
        at.insert([1, 1, 0], (Dir::North, Pointing::Up));
        assert_eq!(
            chain([1, 0, 0], look(&at), |_| true, true).unwrap().len(),
            3
        );
        // A loop.
        let ring = HashMap::from([
            ([0, 0, 0], (Dir::South, Pointing::Right)),
            ([1, 0, 0], (Dir::South, Pointing::Up)),
            ([1, 1, 0], (Dir::South, Pointing::Left)),
            ([0, 1, 0], (Dir::South, Pointing::Down)),
        ]);
        assert!(chain([0, 0, 0], look(&ring), |_| true, true).is_none());
    }

    fn named(id: &str, data: &[u8]) -> Stack {
        Stack {
            id: id.into(),
            count: 1,
            data: Some(data.to_vec()),
        }
    }

    /// A key of single items: each symbol the item of its own lowercase name.
    fn key(symbols: &'static str) -> impl Fn(char) -> Option<Vec<String>> {
        move |c| {
            symbols
                .contains(c)
                .then(|| vec![c.to_ascii_lowercase().to_string()])
        }
    }

    #[test]
    fn a_pattern_is_cut_to_its_symbols() {
        let s = Shaped::parse(
            &["     ", " ABX ", " C   ", "     "],
            key("ABCX"),
            true,
            ("r".into(), 1),
            None,
        )
        .unwrap();
        assert_eq!((s.width, s.height), (3, 2));
        assert_eq!(s.cells[3], Some(vec!["c".to_owned()]));
        assert_eq!(s.cells[4], None);
        // A shorter row ends in spaces.
        let plain = Shaped::parse(&["AB", "C"], key("ABC"), false, ("r".into(), 4), None).unwrap();
        assert_eq!(
            (plain.width, plain.height, plain.cells[3].clone()),
            (2, 2, None)
        );
        assert_eq!(
            Shaped::parse(&["AQ"], key("A"), true, ("r".into(), 1), None),
            Err(PatternError::UnknownSymbol('Q'))
        );
        assert_eq!(
            Shaped::parse(&["  ", ""], key("A"), true, ("r".into(), 1), None),
            Err(PatternError::Empty)
        );
    }

    /// A grid from rows read from the top, each symbol its own lowercase item, plain unless
    /// `data` gives it some.
    fn grid(rows: &[&str], data: &[((i32, i32), &[u8])]) -> Vec<Cell> {
        let h = rows.len() as i32;
        let mut g = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, ch) in row.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                let at = (c as i32, h - 1 - r as i32);
                let id = ch.to_ascii_lowercase().to_string();
                g.push(match data.iter().find(|(p, _)| *p == at) {
                    Some((_, d)) => (at, named(&id, d)),
                    None => (at, Stack::plain(id, 1)),
                });
            }
        }
        g
    }

    #[test]
    fn a_pattern_is_cut_to_its_symbols_and_keeps_its_copy_cell() {
        let s = Shaped::parse(
            &["     ", " ABX ", " C   ", "     "],
            key("ABCX"),
            true,
            ("r".into(), 1),
            Some("X"),
        )
        .unwrap();
        assert_eq!((s.width, s.height), (3, 2));
        assert_eq!(s.copy_from, Some(2));
        assert_eq!(s.cells[3], Some(vec!["c".to_owned()]));
        assert_eq!(s.cells[4], None);
        // Read mirrored, the copy cell is the first of its row.
        assert_eq!(
            (s.source_cell(false), s.source_cell(true)),
            (Some(2), Some(0))
        );
        // A shorter row ends in spaces; without copy_from nothing is copied.
        let plain = Shaped::parse(&["AB", "C"], key("ABC"), false, ("r".into(), 4), None);
        assert_eq!(
            plain.as_ref().map(|s| (s.copy_from, s.cells[3].clone())),
            Ok((None, None))
        );
    }

    #[test]
    fn a_copy_symbol_must_be_one_keyed_symbol_once_with_one_result() {
        let parse = |rows: &[&str], copy: &str, n: u8| {
            Shaped::parse(rows, key("ABX"), true, ("r".into(), n), Some(copy)).map(|_| ())
        };
        assert_eq!(
            parse(&["AX"], "", 1),
            Err(PatternError::CopySymbol(String::new()))
        );
        assert_eq!(
            parse(&["AX"], " ", 1),
            Err(PatternError::CopySymbol(" ".into()))
        );
        assert_eq!(
            parse(&["AX"], "XA", 1),
            Err(PatternError::CopySymbol("XA".into()))
        );
        assert_eq!(parse(&["AX"], "Z", 1), Err(PatternError::CopyNotInKey('Z')));
        assert_eq!(
            parse(&["XAX"], "X", 1),
            Err(PatternError::CopyCount('X', 2))
        );
        assert_eq!(parse(&["AA"], "X", 1), Err(PatternError::CopyCount('X', 0)));
        assert_eq!(
            parse(&["AX"], "X", 2),
            Err(PatternError::CopyResultCount(2))
        );
        assert_eq!(parse(&["AX"], "X", 1), Ok(()));
        assert_eq!(
            Shaped::parse(&["AQ"], key("A"), true, ("r".into(), 1), None).map(|_| ()),
            Err(PatternError::UnknownSymbol('Q'))
        );
        assert_eq!(
            Shaped::parse(&["  ", ""], key("A"), true, ("r".into(), 1), None).map(|_| ()),
            Err(PatternError::Empty)
        );
    }

    #[test]
    fn an_asymmetric_recipe_copies_from_the_cell_of_the_way_it_fits() {
        // "AX" over "B ": its mirror is "XA" over " B".
        let r = Shaped::parse(&["AX", "B "], key("ABX"), true, ("r".into(), 1), Some("X")).unwrap();
        let direct = grid(&["AX", "B "], &[((1, 1), b"tank")]);
        let mirrored = grid(&["XA", " B"], &[((0, 1), b"tank")]);
        for g in [&direct, &mirrored] {
            let Found::Recipe {
                index: 0,
                source: Some(i),
            } = find([&r], g)
            else {
                panic!("{g:?}");
            };
            assert_eq!(g[i].1, named("x", b"tank"));
        }
        // Not allowed mirrored: the mirrored grid makes nothing.
        let strict = Shaped {
            mirrored: false,
            ..r.clone()
        };
        assert_eq!(find([&strict], &mirrored), Found::None);
    }

    #[test]
    fn a_grid_fitting_both_ways_copies_only_when_both_cells_agree() {
        // "XAX" with copy_from the first X: both ways fit, from different cells.
        let r = Shaped::parse(
            &["YAX"],
            |c| match c {
                'Y' | 'X' => Some(vec!["x".to_owned()]),
                'A' => Some(vec!["a".to_owned()]),
                _ => None,
            },
            true,
            ("r".into(), 1),
            Some("Y"),
        )
        .unwrap();
        let same = grid(&["XAX"], &[((0, 0), b"t"), ((2, 0), b"t")]);
        assert_eq!(
            find([&r], &same),
            Found::Recipe {
                index: 0,
                source: Some(0)
            }
        );
        let differ = grid(&["XAX"], &[((0, 0), b"full"), ((2, 0), b"empty")]);
        assert_eq!(find([&r], &differ), Found::Ambiguous(0));
        // A later recipe is not tried in its place.
        let other = Shaped::parse(&["XAX"], key("AX"), true, ("o".into(), 1), None).unwrap();
        assert_eq!(find([&r, &other], &differ), Found::Ambiguous(0));
        // Without copy_from it is no question.
        assert_eq!(
            find([&other], &differ),
            Found::Recipe {
                index: 0,
                source: None
            }
        );
    }

    #[test]
    fn a_crafted_grid_is_the_result_then_its_remainders_to_its_right() {
        let g = crafted(
            named("r", b"n"),
            vec![Stack::plain("bucket", 1), Stack::plain("bucket", 1)],
        );
        let places: Vec<(i32, i32)> = g.iter().map(|c| c.0).collect();
        assert_eq!(places, [(0, 0), (1, 0), (2, 0)]);
        assert_eq!(g[0].1, named("r", b"n"));
        // Cells of different data are different stacks, whatever their item.
        assert!(!named("r", b"n").same_kind(&Stack::plain("r", 1)));
        assert!(Stack::plain("r", 1).same_kind(&Stack::plain("r", 5)));
    }
}
