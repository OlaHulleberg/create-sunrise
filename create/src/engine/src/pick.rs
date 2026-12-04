//! Vanilla's pick into the hotbar (`ServerGamePacketListenerImpl.tryPickItem` with
//! `Inventory.findSlotMatchingItem`, `pickSlot`, `addAndPickItem`, `getSuitableHotbarSlot`), for
//! what Create's entities answer to a pick (`Entity.getPickedResult`). No game types.

/// The hotbar's slots, `0..HOTBAR`.
pub const HOTBAR: usize = 9;
/// The main inventory's slots, hotbar included.
pub const MAIN: usize = 36;

/// One main inventory slot as the pick reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    /// Nothing is in it.
    pub empty: bool,
    /// It holds the picked item with the same components (`ItemStack.isSameItemSameComponents`).
    pub matches: bool,
    /// A pick must leave it where it is (`isNotReplaceableByPickAction`: an enchanted stack).
    pub kept: bool,
    /// Something is in it that can't be read or copied: it is kept, and never written.
    pub opaque: bool,
}

impl Slot {
    /// A filled slot that can't be read.
    pub const OPAQUE: Slot = Slot {
        empty: false,
        matches: false,
        kept: true,
        opaque: true,
    };
}

/// What a pick does to the inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Select the hotbar slot already holding it.
    Select(usize),
    /// Swap the main inventory slot `from` with the hotbar slot `into`, and select `into`.
    Swap { from: usize, into: usize },
    /// With infinite materials: put a copy in the hotbar slot `into` and select it, moving what
    /// was there to the free slot `displaced` (lost when there is none).
    Add {
        into: usize,
        displaced: Option<usize>,
    },
    /// Nothing: not in the inventory, and no infinite materials, or the hotbar slot it would
    /// take holds a stack that can't be read.
    Nothing,
}

/// `Inventory.getSuitableHotbarSlot`: from the selected slot on, the first empty hotbar slot,
/// else the first a pick may replace, else the selected one.
pub fn suitable_hotbar_slot(slots: &[Slot], selected: usize) -> usize {
    let order = (0..HOTBAR).map(|i| (selected + i) % HOTBAR);
    order
        .clone()
        .find(|&j| slots.get(j).is_none_or(|s| s.empty))
        .or_else(|| {
            order
                .clone()
                .find(|&j| slots.get(j).is_none_or(|s| !s.kept))
        })
        .unwrap_or(selected)
}

/// `tryPickItem`: the main inventory `slots` (0 to 35), the hotbar slot held, and whether the
/// player has infinite materials (creative).
pub fn pick(slots: &[Slot], selected: usize, infinite: bool) -> Pick {
    let selected = selected.min(HOTBAR - 1);
    let main = &slots[..slots.len().min(MAIN)];
    if let Some(i) = main.iter().position(|s| !s.empty && s.matches) {
        if i < HOTBAR {
            return Pick::Select(i);
        }
        let into = suitable_hotbar_slot(main, selected);
        return if main[into].opaque {
            Pick::Nothing
        } else {
            Pick::Swap { from: i, into }
        };
    }
    if !infinite {
        return Pick::Nothing;
    }
    let into = suitable_hotbar_slot(main, selected);
    if main.get(into).is_some_and(|s| s.opaque) {
        return Pick::Nothing;
    }
    let displaced = if main.get(into).is_none_or(|s| s.empty) {
        None
    } else {
        main.iter().position(|s| s.empty)
    };
    Pick::Add { into, displaced }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inv(fill: &[(usize, Slot)]) -> Vec<Slot> {
        let mut v = vec![
            Slot {
                empty: true,
                ..Slot::default()
            };
            MAIN
        ];
        for &(i, s) in fill {
            v[i] = s;
        }
        v
    }

    const OTHER: Slot = Slot {
        empty: false,
        matches: false,
        kept: false,
        opaque: false,
    };
    const SAME: Slot = Slot {
        empty: false,
        matches: true,
        kept: false,
        opaque: false,
    };
    const ENCHANTED: Slot = Slot {
        empty: false,
        matches: false,
        kept: true,
        opaque: false,
    };

    #[test]
    fn a_hotbar_match_is_selected() {
        assert_eq!(pick(&inv(&[(4, SAME)]), 0, false), Pick::Select(4));
        assert_eq!(pick(&inv(&[(4, SAME)]), 0, true), Pick::Select(4));
    }

    #[test]
    fn a_match_in_the_main_inventory_swaps_into_the_next_empty_hotbar_slot() {
        let slots = inv(&[(2, OTHER), (3, OTHER), (20, SAME)]);
        assert_eq!(pick(&slots, 2, false), Pick::Swap { from: 20, into: 4 });
    }

    #[test]
    fn a_full_hotbar_gives_up_the_first_stack_that_is_not_enchanted() {
        let mut fill: Vec<_> = (0..HOTBAR).map(|i| (i, OTHER)).collect();
        fill[3] = (3, ENCHANTED);
        fill[4] = (4, ENCHANTED);
        fill.push((30, SAME));
        assert_eq!(
            pick(&inv(&fill), 3, false),
            Pick::Swap { from: 30, into: 5 }
        );
        let all: Vec<_> = (0..HOTBAR).map(|i| (i, ENCHANTED)).collect();
        assert_eq!(suitable_hotbar_slot(&inv(&all), 6), 6);
    }

    #[test]
    fn survival_without_the_item_does_nothing() {
        assert_eq!(pick(&inv(&[]), 0, false), Pick::Nothing);
    }

    #[test]
    fn creative_adds_a_copy_and_moves_the_held_stack_aside() {
        assert_eq!(
            pick(&inv(&[]), 5, true),
            Pick::Add {
                into: 5,
                displaced: None
            }
        );
        let full: Vec<_> = (0..HOTBAR).map(|i| (i, OTHER)).collect();
        assert_eq!(
            pick(&inv(&full), 5, true),
            Pick::Add {
                into: 5,
                displaced: Some(9)
            }
        );
    }

    #[test]
    fn an_unreadable_stack_is_never_written() {
        let mut fill: Vec<_> = (0..HOTBAR).map(|i| (i, ENCHANTED)).collect();
        fill[2] = (2, Slot::OPAQUE);
        fill.push((20, SAME));
        assert_eq!(pick(&inv(&fill), 2, false), Pick::Nothing);
        assert_eq!(pick(&inv(&fill[..HOTBAR]), 2, true), Pick::Nothing);
        let mut fill: Vec<_> = (0..HOTBAR).map(|i| (i, OTHER)).collect();
        fill[0] = (0, Slot::OPAQUE);
        assert_eq!(
            pick(&inv(&fill), 0, true),
            Pick::Add {
                into: 1,
                displaced: Some(9)
            }
        );
    }
}
