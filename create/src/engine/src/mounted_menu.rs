//! A player's click on a carried chest or barrel (`MountedItemStorage.handleInteraction`): a
//! generic chest menu over the items the structure carries for it, titled
//! `create.contraptions.moving_container` with the block's name, open while the structure lasts
//! and the player stays within 8 blocks of the block's centre (`isMenuValid`). A double chest
//! shows both halves (`ChestMountedStorage.getHandlerForMenu`). Create's toolbox, vault and depot
//! refuse the click (their `handleInteraction` overrides).

use crate::kinetics::Dir;

/// `MountedItemStorage.isMenuValid`: the player within 8 blocks of the block's centre.
pub const REACH_SQ: f64 = 8.0 * 8.0;

/// `CreateLang.translateDirect("contraptions.moving_container", blockName)`.
pub const TITLE: &str = "create.contraptions.moving_container";

/// `MountedStorageMenus.createGeneric`'s `GENERIC_9xN` for N rows of 9.
pub const ROW: usize = 9;

/// The sound a carried container plays as it opens and as it closes, with its volume and pitch.
pub type Sound = (&'static str, f32, f32);

/// The chest's half (`ChestBlock.TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChestType {
    Single,
    Left,
    Right,
}

impl ChestType {
    pub fn from_name(name: &str) -> Option<ChestType> {
        match name {
            "single" => Some(ChestType::Single),
            "left" => Some(ChestType::Left),
            "right" => Some(ChestType::Right),
            _ => None,
        }
    }

    fn opposite(self) -> ChestType {
        match self {
            ChestType::Single => ChestType::Single,
            ChestType::Left => ChestType::Right,
            ChestType::Right => ChestType::Left,
        }
    }
}

/// Whether a carried storage block named `name` opens a menu when clicked: a chest, trapped
/// chest or barrel (`AllMountedStorageTypes`' chest and simple storage); not Create's toolbox,
/// vault or depot.
pub fn opens(name: &str) -> bool {
    matches!(
        name,
        "minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel"
    )
}

/// The rows of the chest menu over `slots` slots: 1 to 6 full rows, else none
/// (`MountedStorageMenus.createGeneric`).
pub fn rows(slots: usize) -> Option<usize> {
    (slots.is_multiple_of(ROW) && (1..=6).contains(&(slots / ROW))).then_some(slots / ROW)
}

/// `playOpeningSound` and `playClosingSound`: a chest's are `CHEST_OPEN` and `CHEST_CLOSE`;
/// other storage opens with `BARREL_OPEN` and closes silently.
pub fn sounds(name: &str) -> (Sound, Option<Sound>) {
    if chest(name) {
        (
            ("minecraft:block.chest.open", 0.75, 1.0),
            Some(("minecraft:block.chest.close", 0.75, 1.0)),
        )
    } else {
        (("minecraft:block.barrel.open", 0.75, 1.0), None)
    }
}

fn chest(name: &str) -> bool {
    matches!(name, "minecraft:chest" | "minecraft:trapped_chest")
}

/// `ChestBlock.getConnectedDirection`: where the other half of a double chest facing `facing`
/// is, from its `kind` half.
pub fn connected(facing: Dir, kind: ChestType) -> Option<Dir> {
    let cw = match facing {
        Dir::North => Dir::East,
        Dir::East => Dir::South,
        Dir::South => Dir::West,
        Dir::West => Dir::North,
        Dir::Up | Dir::Down => return None,
    };
    match kind {
        ChestType::Single => None,
        ChestType::Left => Some(cw),
        ChestType::Right => Some(cw.opposite()),
    }
}

/// A carried block as the menu reads it: its offset, id, and a chest's facing and half.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Carried<'a> {
    pub at: [i32; 3],
    pub name: &'a str,
    pub facing: Option<Dir>,
    pub kind: Option<ChestType>,
}

/// The blocks whose slots the menu of `clicked` shows, in order (`getHandlerForMenu`): the block
/// alone, or a double chest's halves, the right one first (`CombinedInvWrapper`). The other half
/// counts only if `block_at` finds the same block at the connected offset, facing the same way
/// as the opposite half.
pub fn halves<'a>(
    clicked: Carried<'a>,
    block_at: impl Fn([i32; 3]) -> Option<Carried<'a>>,
) -> Vec<[i32; 3]> {
    let alone = vec![clicked.at];
    let (Some(facing), Some(kind)) = (clicked.facing, clicked.kind) else {
        return alone;
    };
    if !chest(clicked.name) {
        return alone;
    }
    let Some(dir) = connected(facing, kind) else {
        return alone;
    };
    let o = dir.offset();
    let at = [0, 1, 2].map(|i| clicked.at[i] + o[i]);
    let other = block_at(at).filter(|b| {
        b.name == clicked.name && b.facing == Some(facing) && b.kind == Some(kind.opposite())
    });
    match (other, kind) {
        (None, _) => alone,
        (Some(_), ChestType::Right) => vec![clicked.at, at],
        (Some(_), _) => vec![at, clicked.at],
    }
}

/// `isMenuValid`'s distance: the player's position from the block's centre, squared, under 64.
pub fn in_reach(player: [f64; 3], centre: [f64; 3]) -> bool {
    (0..3).map(|i| (player[i] - centre[i]).powi(2)).sum::<f64>() < REACH_SQ
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chest_at(at: [i32; 3], facing: Dir, kind: ChestType) -> Carried<'static> {
        Carried {
            at,
            name: "minecraft:chest",
            facing: Some(facing),
            kind: Some(kind),
        }
    }

    #[test]
    fn only_full_rows_up_to_six_open() {
        assert_eq!(rows(27), Some(3));
        assert_eq!(rows(54), Some(6));
        assert_eq!(rows(9), Some(1));
        assert_eq!(rows(0), None);
        assert_eq!(rows(20), None);
        assert_eq!(rows(63), None);
        assert!(opens("minecraft:barrel"));
        assert!(!opens("create:item_vault"));
        assert!(!opens("create:depot"));
        assert!(!opens("create:brown_toolbox"));
    }

    #[test]
    fn a_double_chest_shows_its_right_half_first() {
        let left = chest_at([0, 0, 0], Dir::North, ChestType::Left);
        let right = chest_at([1, 0, 0], Dir::North, ChestType::Right);
        let at = |p: [i32; 3]| [left, right].into_iter().find(|c| c.at == p);
        assert_eq!(halves(left, at), vec![[1, 0, 0], [0, 0, 0]]);
        assert_eq!(halves(right, at), vec![[1, 0, 0], [0, 0, 0]]);
    }

    #[test]
    fn a_half_without_its_match_opens_alone() {
        let left = chest_at([0, 0, 0], Dir::North, ChestType::Left);
        let turned = chest_at([1, 0, 0], Dir::South, ChestType::Right);
        assert_eq!(
            halves(left, |p| (p == turned.at).then_some(turned)),
            vec![[0, 0, 0]]
        );
        let trapped = Carried {
            name: "minecraft:trapped_chest",
            ..chest_at([1, 0, 0], Dir::North, ChestType::Right)
        };
        assert_eq!(
            halves(left, |p| (p == trapped.at).then_some(trapped)),
            vec![[0, 0, 0]]
        );
        assert_eq!(halves(left, |_| None), vec![[0, 0, 0]]);
    }

    #[test]
    fn reach_is_under_eight_blocks_from_the_centre() {
        assert!(in_reach([0.5, 0.0, 7.9], [0.5, 0.0, 0.0]));
        assert!(!in_reach([0.5, 0.0, 8.5], [0.5, 0.0, 0.5]));
    }

    #[test]
    fn chests_sound_on_close_and_barrels_do_not() {
        assert!(sounds("minecraft:chest").1.is_some());
        assert!(sounds("minecraft:barrel").1.is_none());
        assert_eq!(
            sounds("minecraft:barrel").0.0,
            "minecraft:block.barrel.open"
        );
    }
}
