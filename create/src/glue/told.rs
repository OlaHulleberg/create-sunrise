//! The update tags of Create's block entities: what their clients' copies are to hold
//! (`getUpdateTag`), and what they were told and is gone (`create_engine::told`).

use super::kinetics::{absent, synced};
use crate::platform::Compound;
use create_engine::told::Told;
use std::cell::RefCell;

thread_local! {
    /// What the clients were told of each block entity. The game names no level as it asks for an
    /// update tag, so two levels' blocks at one position share theirs: at worst one is told that a
    /// key it never had is gone.
    static TOLD: RefCell<Told> = RefCell::default();
}

/// What the clients of the block entity at `pos` are sent of `keys` in its data `nbt`: those it
/// holds, and `absent()` for one they were sent before and it holds no more. None for nothing.
pub(crate) fn update_tag(
    pos: [i32; 3],
    nbt: &Compound,
    keys: impl Iterator<Item = &'static str>,
) -> Option<Compound> {
    let values = keys.map(|k| (k, synced(nbt, k).cloned()));
    let tag: Compound = if super::world::is_open() {
        TOLD.with_borrow_mut(|t| t.update(pos, values))
            .into_iter()
            .map(|(k, v)| (k.into(), v.unwrap_or_else(absent)))
            .collect()
    } else {
        // A saved chunk sent past the view distance, on its own thread: its clients get it whole.
        values.filter_map(|(k, v)| Some((k.into(), v?))).collect()
    };
    (!tag.is_empty()).then_some(tag)
}

/// Column `chunk` left a level: its clients let go of it, unless another level has it loaded.
pub(crate) fn column_unloaded(chunk: [i32; 2]) {
    if !super::column_loaded(chunk) {
        TOLD.with_borrow_mut(|t| t.column_unloaded(chunk));
    }
}

/// The world closed.
pub(super) fn forget() {
    TOLD.take();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use crate::platform::Tag;
    use create_engine::world::{CreateWorld, StateTable};

    const AT: [i32; 3] = [20, 64, -3];
    const COLUMN: [i32; 2] = [1, -1];

    fn empty() -> CreateWorld {
        let none = std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>();
        CreateWorld::new(StateTable::new(1, none))
    }

    fn sent(held: &[&str]) -> Compound {
        let nbt = held.iter().map(|k| ((*k).into(), Tag::Int(1))).collect();
        update_tag(AT, &nbt, ["Speeds", "Mixer"].into_iter()).unwrap_or_default()
    }

    fn idle() -> Compound {
        Compound::from([("Speeds".into(), Tag::Int(1))])
    }

    fn stopped() -> Compound {
        Compound::from([("Speeds".into(), Tag::Int(1)), ("Mixer".into(), absent())])
    }

    #[test]
    fn a_key_is_taken_back_until_its_column_leaves_every_level() {
        with_test_world(empty(), || {
            assert_eq!(sent(&["Speeds"]), idle());
            assert!(sent(&["Speeds", "Mixer"]).contains_key(&"Mixer".into()));
            assert_eq!(sent(&["Speeds"]), stopped());
            // The Nether has the same column loaded.
            crate::glue::COLUMNS.with_borrow_mut(|c| c.extend([(0, COLUMN), (1, COLUMN)]));
            for (dim, then) in [(0, stopped()), (1, idle())] {
                crate::glue::forget_column(dim, COLUMN);
                column_unloaded(COLUMN);
                assert_eq!(sent(&["Speeds"]), then);
            }
        });
    }

    #[test]
    fn data_that_says_a_key_is_gone_is_sent_only_after_a_value() {
        with_test_world(empty(), || {
            let gone = Compound::from([("Mixer".into(), absent())]);
            assert_eq!(update_tag(AT, &gone, ["Mixer"].into_iter()), None);
            sent(&["Mixer"]);
            assert_eq!(update_tag(AT, &gone, ["Mixer"].into_iter()), Some(gone));
        });
    }
}
