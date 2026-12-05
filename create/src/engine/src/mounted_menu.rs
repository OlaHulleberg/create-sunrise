//! The item storage a vanilla block rides as on a moving structure (`AllMountedStorageTypes`),
//! and a player's click on it (`MountedItemStorage.handleInteraction`): a generic menu over the
//! items the structure carries for it, titled `create.contraptions.moving_container` with the
//! block's name, open while the structure lasts and the player stays within 8 blocks of the
//! block's centre (`isMenuValid`). A double chest shows both halves
//! (`ChestMountedStorage.getHandlerForMenu`); a dispenser or dropper shows its 3x3
//! (`DispenserMountedStorage`). Create's toolbox, vault and depot refuse the click (their
//! `handleInteraction` overrides).

use crate::kinetics::Dir;

/// `MountedItemStorage.isMenuValid`: the player within 8 blocks of the block's centre.
pub const REACH_SQ: f64 = 8.0 * 8.0;

/// `CreateLang.translateDirect("contraptions.moving_container", blockName)`.
pub const TITLE: &str = "create.contraptions.moving_container";

/// `MountedStorageMenus.createGeneric`'s `GENERIC_9xN` for N rows of 9.
pub const ROW: usize = 9;

/// The sound a carried container plays as it opens and as it closes, with its volume and pitch.
pub type Sound = (&'static str, f32, f32);

/// `AllBlockTags.CHEST_MOUNTED_STORAGE`.
pub const CHEST_TAG: &str = "create:chest_mounted_storage";

/// `AllBlockTags.SIMPLE_MOUNTED_STORAGE`.
pub const SIMPLE_TAG: &str = "create:simple_mounted_storage";

/// The item storage type a vanilla block rides as (`AllMountedStorageTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    /// `CHEST`: a chest or trapped chest.
    Chest,
    /// `SIMPLE`: a barrel or shulker box.
    Simple,
    /// `DISPENSER`: a dispenser or dropper.
    Dispenser,
}

/// The storage type of the block named `name` (`in_tag` tells its block tags), as
/// `MountedItemStorageType.REGISTRY` finds it: the blocks registered to a type first
/// (`DISPENSER`'s), then the tags, the last registered first (`CHEST`'s, then `SIMPLE`'s).
pub fn storage(name: &str, in_tag: impl Fn(&str) -> bool) -> Option<Storage> {
    if matches!(name, "minecraft:dispenser" | "minecraft:dropper") {
        Some(Storage::Dispenser)
    } else if in_tag(CHEST_TAG) {
        Some(Storage::Chest)
    } else if in_tag(SIMPLE_TAG) {
        Some(Storage::Simple)
    } else {
        None
    }
}

/// The menu a carried storage block opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    /// `createGeneric`: `GENERIC_9xN` for N rows of 9.
    Rows(usize),
    /// `createGeneric9x9`: the dispenser's 3x3.
    Dispenser,
}

/// `createGeneric9x9`'s slots.
pub const DISPENSER_SLOTS: usize = 9;

impl Storage {
    /// `AllMountedItemStorageTypeTags.INTERNAL` (`DISPENSER`): kept out of the structure's shared
    /// inventory (`MountedStorageManager.isExposed`), so actors, interfaces and fuel never reach
    /// it; it still opens when clicked.
    pub fn internal(self) -> bool {
        self == Storage::Dispenser
    }

    /// The menu over `slots` slots (`createMenuProvider`), none for a shape it has no menu for.
    pub fn menu(self, slots: usize) -> Option<Menu> {
        match self {
            Storage::Dispenser => (slots == DISPENSER_SLOTS).then_some(Menu::Dispenser),
            Storage::Chest | Storage::Simple => rows(slots).map(Menu::Rows),
        }
    }

    /// `playOpeningSound` and `playClosingSound`: a chest's are `CHEST_OPEN` and `CHEST_CLOSE`;
    /// a dispenser is silent; other storage opens with `BARREL_OPEN` and closes silently.
    pub fn sounds(self) -> (Option<Sound>, Option<Sound>) {
        match self {
            Storage::Chest => (
                Some(("minecraft:block.chest.open", 0.75, 1.0)),
                Some(("minecraft:block.chest.close", 0.75, 1.0)),
            ),
            Storage::Simple => (Some(("minecraft:block.barrel.open", 0.75, 1.0)), None),
            Storage::Dispenser => (None, None),
        }
    }
}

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

/// The rows of the chest menu over `slots` slots: 1 to 6 full rows, else none
/// (`MountedStorageMenus.createGeneric`).
pub fn rows(slots: usize) -> Option<usize> {
    (slots.is_multiple_of(ROW) && (1..=6).contains(&(slots / ROW))).then_some(slots / ROW)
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

/// A carried block as the menu reads it: its offset, id, storage type, and a chest's facing and
/// half.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Carried<'a> {
    pub at: [i32; 3],
    pub name: &'a str,
    pub storage: Option<Storage>,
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
    if clicked.storage != Some(Storage::Chest) {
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
            storage: Some(Storage::Chest),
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
        assert_eq!(Storage::Simple.menu(27), Some(Menu::Rows(3)));
        assert_eq!(Storage::Dispenser.menu(9), Some(Menu::Dispenser));
        assert_eq!(Storage::Dispenser.menu(27), None);
        assert_eq!(Storage::Chest.menu(9), Some(Menu::Rows(1)));
    }

    #[test]
    fn storage_types_by_block_then_tag() {
        let tags = |tags: &'static [&'static str]| move |t: &str| tags.contains(&t);
        assert_eq!(
            storage("minecraft:chest", tags(&[CHEST_TAG])),
            Some(Storage::Chest)
        );
        assert_eq!(
            storage("minecraft:red_shulker_box", tags(&[SIMPLE_TAG])),
            Some(Storage::Simple)
        );
        assert_eq!(
            storage("minecraft:odd", tags(&[CHEST_TAG, SIMPLE_TAG])),
            Some(Storage::Chest)
        );
        assert_eq!(
            storage("minecraft:dropper", tags(&[SIMPLE_TAG])),
            Some(Storage::Dispenser)
        );
        assert_eq!(storage("create:item_vault", tags(&[])), None);
        assert!(Storage::Dispenser.internal());
        assert!(!Storage::Simple.internal() && !Storage::Chest.internal());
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
    fn chests_sound_on_close_barrels_do_not_and_dispensers_are_silent() {
        assert!(Storage::Chest.sounds().1.is_some());
        assert!(Storage::Simple.sounds().1.is_none());
        assert_eq!(
            Storage::Simple.sounds().0.map(|s| s.0),
            Some("minecraft:block.barrel.open")
        );
        assert_eq!(Storage::Dispenser.sounds(), (None, None));
    }
}
