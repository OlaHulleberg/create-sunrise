//! Create's two crafting recipes without a pattern: a written filter, schedule or clipboard copied
//! onto unwritten ones (`ItemCopyingRecipe`) and a toolbox dyed (`ToolboxDyeingRecipe`).

use crate::dye::DyeColor;

/// The items with something to copy (`SupportsItemCopying`), each with the component that is it
/// (`getComponentType`).
pub const COPIED: [(&str, &str); 5] = [
    (crate::filter::FILTER, crate::filter::ITEMS_KEY),
    (
        crate::filter::ATTRIBUTE_FILTER,
        crate::filter::ATTRIBUTES_KEY,
    ),
    (crate::filter::PACKAGE_FILTER, crate::package::ADDRESS_KEY),
    ("create:schedule", "create:train_schedule"),
    ("create:clipboard", "create:clipboard_content"),
];

/// What `createCopy` takes off a copy.
pub const NOT_COPIED: [&str; 2] = ["minecraft:enchantments", "minecraft:stored_enchantments"];

/// A filled cell of the grid to `copyCheck`: one of [`COPIED`], written or not, or another item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyCell {
    Copied { item: usize, written: bool },
    Other,
}

/// `ItemCopyingRecipe.copyCheck` and `assemble`: the cell copied and how many come out, the one
/// put in and one for each unwritten item beside it. None unless there is one written item and
/// all else is the same item unwritten.
pub fn copied(cells: &[Option<CopyCell>]) -> Option<(usize, u32)> {
    let mut source = None;
    let mut blanks = 0;
    let mut kind = None;
    for (i, cell) in cells.iter().enumerate() {
        let Some(cell) = cell else { continue };
        let CopyCell::Copied { item, written } = *cell else {
            return None;
        };
        if *kind.get_or_insert(item) != item {
            return None;
        }
        if !written {
            blanks += 1;
        } else if source.replace(i).is_some() {
            return None;
        }
    }
    source.filter(|_| blanks > 0).map(|i| (i, blanks + 1))
}

/// A filled cell of the grid to `ToolboxDyeingRecipe.matches`; a dye of no colour the game knows
/// has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DyeCell {
    Toolbox,
    Dye(Option<DyeColor>),
    Other,
}

/// `ToolboxDyeingRecipe.matches` and `assemble`: the toolbox's cell and the colour it gets, for
/// one toolbox and one dye alone. A dye without a colour makes it brown.
pub fn dyed(cells: &[Option<DyeCell>]) -> Option<(usize, DyeColor)> {
    let mut toolbox = None;
    let mut dye = None;
    for (i, cell) in cells.iter().enumerate() {
        let doubled = match cell {
            None => false,
            Some(DyeCell::Toolbox) => toolbox.replace(i).is_some(),
            Some(DyeCell::Dye(colour)) => dye.replace(colour.unwrap_or(DyeColor::Brown)).is_some(),
            Some(DyeCell::Other) => true,
        };
        if doubled {
            return None;
        }
    }
    toolbox.zip(dye)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_written_item_is_copied_onto_unwritten_ones_of_its_kind() {
        let cell = |item, written| Some(CopyCell::Copied { item, written });
        let (written, blank) = (cell(3, true), cell(3, false));
        assert_eq!(copied(&[written, blank]), Some((0, 2)));
        assert_eq!(copied(&[None, blank, blank, written]), Some((3, 3)));
        let mut full = vec![blank; 9];
        full[4] = written;
        assert_eq!(copied(&full), Some((4, 9)));
        for none in [
            vec![],
            vec![None; 4],
            vec![written],
            vec![blank, blank],
            vec![written, written],
            vec![written, blank, written],
            vec![written, cell(4, false)],
            vec![written, blank, cell(4, false)],
            vec![written, blank, Some(CopyCell::Other)],
            vec![Some(CopyCell::Other), written, blank],
        ] {
            assert_eq!(copied(&none), None, "{none:?}");
        }
    }

    #[test]
    fn a_toolbox_and_one_dye_give_a_toolbox_of_its_colour() {
        let (toolbox, red) = (
            Some(DyeCell::Toolbox),
            Some(DyeCell::Dye(Some(DyeColor::Red))),
        );
        assert_eq!(dyed(&[None, red, None, toolbox]), Some((3, DyeColor::Red)));
        assert_eq!(
            dyed(&[toolbox, Some(DyeCell::Dye(None))]),
            Some((0, DyeColor::Brown))
        );
        for none in [
            vec![toolbox],
            vec![red],
            vec![toolbox, red, red],
            vec![toolbox, toolbox, red],
            vec![toolbox, red, Some(DyeCell::Other)],
        ] {
            assert_eq!(dyed(&none), None, "{none:?}");
        }
    }
}
