//! The engine's item stores in the host's transactions: one [`SnapshotJournal`] a store
//! (`create_engine::journal`), so a transaction keeps one snapshot of it however many of its
//! slots, or a belt's segments, it writes.

use super::world::with_world;
use crate::platform::{
    Overanswered, ServerHost, SnapshotJournal, TransactionContext, TransactionError,
};
use create_engine::journal::{Snapshot, Store};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

pub struct StoreJournal {
    dim: usize,
    store: Store,
    pos: [i32; 3],
}

type Journals = HashMap<(usize, Store, [i32; 3]), Arc<StoreJournal>>;

thread_local! {
    static JOURNALS: RefCell<Journals> = RefCell::new(HashMap::new());
}

impl StoreJournal {
    /// The journal of `store` at `pos`; those no transaction holds are dropped.
    pub(crate) fn of(dim: usize, store: Store, pos: [i32; 3]) -> Arc<StoreJournal> {
        JOURNALS.with_borrow_mut(|m| {
            m.retain(|_, j| Arc::strong_count(j) > 1);
            Arc::clone(
                m.entry((dim, store, pos))
                    .or_insert_with(|| Arc::new(StoreJournal { dim, store, pos })),
            )
        })
    }

    /// Joins `tx` before a write to `store` at `pos`.
    pub(crate) fn enlist(
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        dim: usize,
        store: Store,
        pos: [i32; 3],
    ) -> Result<(), TransactionError<Overanswered>> {
        Self::of(dim, store, pos).update_snapshots(host, tx)?;
        Ok(())
    }
}

/// The engine's snapshot, with a cutting saw's `recipeDuration`, which the glue keeps.
#[derive(Debug, Default)]
pub struct StoreSnapshot {
    world: Snapshot,
    saw_duration: Option<f32>,
}

impl SnapshotJournal for StoreJournal {
    type Snapshot = StoreSnapshot;

    fn create_snapshot(&self) -> StoreSnapshot {
        StoreSnapshot {
            world: with_world(|w| w.tx_snapshot(self.dim, self.store, self.pos))
                .unwrap_or_default(),
            saw_duration: (self.store == Store::Saw)
                .then(|| super::processing::saw::duration(self.dim, self.pos))
                .flatten(),
        }
    }

    fn revert_to_snapshot(&self, snapshot: StoreSnapshot) {
        with_world(|w| w.tx_revert(self.dim, self.store, self.pos, snapshot.world));
        if self.store == Store::Saw {
            super::processing::saw::set_duration(self.dim, self.pos, snapshot.saw_duration);
        }
    }

    fn on_root_commit(&self, original: StoreSnapshot, host: &mut dyn ServerHost) {
        let changed = with_world(|w| w.tx_commit(self.dim, self.store, self.pos, original.world))
            .unwrap_or(false);
        if changed && self.store == Store::Saw {
            super::processing::saw::committed(host, self.dim, self.pos);
        }
    }
}
