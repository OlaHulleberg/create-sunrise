//! Create's mechanical crafter (`MechanicalCrafterBlock`, `MechanicalCrafterBlockEntity`,
//! `RecipeGridHandler`, `MechanicalCraftingInput`, `MechanicalCraftingRecipe`): crafters facing
//! the same way, each pointing at the next, pass their items along their chain as one grid; the
//! last one crafts what the grid makes (a crafting recipe, else a mechanical crafting one) and
//! puts the result into what it points at, or throws everything out.

use crate::kinetics::{Axis, Dir};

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
    let (mut empty, mut all_empty) = (false, true);
    while let Some((current, last)) = frontier.pop_front() {
        if chain.contains(&current) {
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
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatternError::Empty => f.write_str("the pattern is empty"),
            PatternError::UnknownSymbol(c) => write!(f, "symbol '{c}' is not in the key"),
        }
    }
}

/// A `create:mechanical_crafting` recipe: its pattern's cells (each the items it takes), whether
/// it also fits mirrored (`acceptMirrored`), and its result.
#[derive(Clone, Debug, PartialEq)]
pub struct Shaped {
    pub width: usize,
    pub height: usize,
    pub cells: Vec<Option<Vec<String>>>,
    pub mirrored: bool,
    pub result: (String, u8),
}

impl Shaped {
    /// `ShapedRecipePattern.of` from a recipe file's `pattern` rows: the pattern cut to its
    /// symbols (`shrink`: rows and columns of spaces round it go), each symbol's items from
    /// `key` (None: the key doesn't name it).
    pub fn parse(
        pattern: &[&str],
        key: impl Fn(char) -> Option<Vec<String>>,
        mirrored: bool,
        result: (String, u8),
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
        let (width, height) = (c1 - c0 + 1, r1 - r0 + 1);
        let mut cells = Vec::with_capacity(width * height);
        for row in &rows[r0..=r1] {
            for &ch in &row[c0..=c1] {
                if ch == ' ' {
                    cells.push(None);
                    continue;
                }
                cells.push(Some(key(ch).ok_or(PatternError::UnknownSymbol(ch))?));
            }
        }
        Ok(Shaped {
            width,
            height,
            cells,
            mirrored,
            result,
        })
    }

    /// `ShapedRecipe.matches` on the cut grid: the same size, each cell's item taken by the
    /// pattern (mirrored too, when allowed).
    pub fn matches(&self, w: usize, h: usize, cells: &[Option<String>]) -> bool {
        if (w, h) != (self.width, self.height) || cells.len() != w * h {
            return false;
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
        fits(false) || self.mirrored && fits(true)
    }
}

/// The rotation axis of a crafter facing `facing` (its cog's).
pub fn axis(facing: Dir) -> Axis {
    facing.axis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crafters_lazy_tick_fires_every_twenty_one_ticks() {
        let mut lazy = Crafter::default().lazy;
        let fired: Vec<i32> = (1..=42).filter(|_| lazy.tick()).collect();
        assert_eq!(fired, [1, 21, 42]);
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
        )
        .unwrap();
        assert_eq!((s.width, s.height), (3, 2));
        assert_eq!(s.cells[3], Some(vec!["c".to_owned()]));
        assert_eq!(s.cells[4], None);
        // A shorter row ends in spaces.
        let plain = Shaped::parse(&["AB", "C"], key("ABC"), false, ("r".into(), 4)).unwrap();
        assert_eq!(
            (plain.width, plain.height, plain.cells[3].clone()),
            (2, 2, None)
        );
        assert_eq!(
            Shaped::parse(&["AQ"], key("A"), true, ("r".into(), 1)),
            Err(PatternError::UnknownSymbol('Q'))
        );
        assert_eq!(
            Shaped::parse(&["  ", ""], key("A"), true, ("r".into(), 1)),
            Err(PatternError::Empty)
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
