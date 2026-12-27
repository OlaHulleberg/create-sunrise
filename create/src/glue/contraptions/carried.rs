//! What a moving structure carries (`MountedStorageManager`), in the host's transactions: one
//! journal a structure's items and one its tanks, whichever handler writes them, so an abort
//! undoes every write and a commit saves them once.

use super::actors::{self, CarriedTank, Mounted};
use crate::platform::{
    EntityRef, Host, Overanswered, ServerHost, SnapshotJournal, TransactionContext,
    TransactionError,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// Where a structure keeps what it carries: with its anchor in the level, on its cart's rider,
/// or with its train (one storage per carriage, whichever levels it is in).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Anchored { dim: usize, key: [i32; 3] },
    Cart { rider: EntityRef },
    Carriage { train: u32, car: usize },
}

impl Source {
    /// The structure `key` names in level `dim`; None for a cart that is gone.
    pub(crate) fn of(dim: usize, key: [i32; 3]) -> Option<Source> {
        if let Some((train, car)) = crate::glue::trains::carriage_of(key) {
            return Some(Source::Carriage { train, car });
        }
        if crate::glue::trains::is_cart_key(key) {
            let rider = crate::glue::trains::cart_rider(dim, key)?;
            return Some(Source::Cart { rider });
        }
        Some(Source::Anchored { dim, key })
    }

    /// The key its items and tanks are under now; None for a cart, which keeps its own unless
    /// they are lent to the tick's logistics.
    pub(super) fn key(self) -> Option<(usize, [i32; 3])> {
        match self {
            Source::Anchored { dim, key } => Some((dim, key)),
            Source::Cart { rider } => crate::glue::trains::cart_lent(rider),
            Source::Carriage { train, car } => {
                Some((0, crate::glue::trains::cargo_key(train, car)))
            }
        }
    }
}

thread_local! {
    /// A cart's items and tanks as a transaction left them, until the outermost one commits them
    /// to the rider.
    static ITEMS: RefCell<HashMap<EntityRef, Mounted>> = RefCell::new(HashMap::new());
    static TANKS: RefCell<HashMap<EntityRef, Vec<CarriedTank>>> = RefCell::new(HashMap::new());
    static ITEM_JOURNALS: RefCell<HashMap<Source, Arc<ItemJournal>>> = RefCell::new(HashMap::new());
    static TANK_JOURNALS: RefCell<HashMap<Source, Arc<TankJournal>>> = RefCell::new(HashMap::new());
}

pub(super) fn forget() {
    ITEMS.with_borrow_mut(HashMap::clear);
    TANKS.with_borrow_mut(HashMap::clear);
    ITEM_JOURNALS.with_borrow_mut(HashMap::clear);
    TANK_JOURNALS.with_borrow_mut(HashMap::clear);
}

/// The journal of `source` in `journals`; those no transaction holds are dropped.
fn journal<J>(
    journals: &RefCell<HashMap<Source, Arc<J>>>,
    source: Source,
    new: impl FnOnce() -> J,
) -> Arc<J> {
    let mut m = journals.borrow_mut();
    m.retain(|_, j| Arc::strong_count(j) > 1);
    Arc::clone(m.entry(source).or_insert_with(|| Arc::new(new())))
}

/// `f` on the items `source` carries now; None when it carries no storage.
pub(crate) fn with_items<R>(
    host: &mut dyn ServerHost,
    source: Source,
    f: impl FnOnce(&Mounted) -> R,
) -> Option<R> {
    if let Some((dim, key)) = source.key() {
        return actors::with_carried_storage(dim, key, |s| f(s));
    }
    let Source::Cart { rider } = source else {
        return None;
    };
    ITEMS.with_borrow(|p| match p.get(&rider) {
        Some(pending) => Some(f(pending)),
        None => crate::glue::trains::with_cart_storage(host, rider, f),
    })
}

/// `f` changes the items `source` carries, journalled in `tx`; None when it carries no storage.
pub(crate) fn change_items<R>(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    source: Source,
    f: impl FnOnce(&mut Mounted) -> R,
) -> Result<Option<R>, TransactionError<Overanswered>> {
    journal_items(source).update_snapshots(host, tx)?;
    if let Some((dim, key)) = source.key() {
        return Ok(actors::with_carried_storage(dim, key, f));
    }
    let Source::Cart { rider } = source else {
        return Ok(None);
    };
    if !ITEMS.with_borrow(|p| p.contains_key(&rider)) {
        let Some(own) = crate::glue::trains::with_cart_storage(host, rider, Mounted::clone) else {
            return Ok(None);
        };
        ITEMS.with_borrow_mut(|p| p.insert(rider, own));
    }
    Ok(ITEMS.with_borrow_mut(|p| p.get_mut(&rider).map(f)))
}

/// The tanks `source` carries now, controller by controller (`MountedStorageManager.getFluids`).
pub(crate) fn tanks(host: &mut dyn ServerHost, source: Source) -> Vec<CarriedTank> {
    if let Some((dim, key)) = source.key() {
        return actors::carried_tanks(dim, key);
    }
    let Source::Cart { rider } = source else {
        return Vec::new();
    };
    TANKS
        .with_borrow(|p| p.get(&rider).cloned())
        .or_else(|| crate::glue::trains::cart_tanks(host, rider))
        .unwrap_or_default()
}

/// `f` changes tank `index` of `source`, journalled in `tx`; None when it has no such tank.
pub(crate) fn change_tank<R>(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    source: Source,
    index: usize,
    f: impl FnOnce(&dyn Host, &mut CarriedTank) -> R,
) -> Result<Option<R>, TransactionError<Overanswered>> {
    let mut now = tanks(host, source);
    let Some(tank) = now.get_mut(index) else {
        return Ok(None);
    };
    journal_tanks(source).update_snapshots(host, tx)?;
    let r = f(&*host, tank);
    match (source.key(), source) {
        (Some((dim, key)), _) => actors::set_carried_tanks(dim, key, &now),
        (None, Source::Cart { rider }) => {
            TANKS.with_borrow_mut(|p| p.insert(rider, now));
        }
        (None, _) => {}
    }
    Ok(Some(r))
}

/// The items `source` carries: an aborted transaction puts them back; the outermost commit
/// saves them (an anchored structure's with its anchor's column, a cart's on its rider, a
/// carriage's with the railway).
struct ItemJournal {
    source: Source,
}

fn journal_items(source: Source) -> Arc<ItemJournal> {
    ITEM_JOURNALS.with(|m| journal(m, source, || ItemJournal { source }))
}

fn put_back<T>(m: &RefCell<HashMap<EntityRef, T>>, source: Source, was: Option<T>) {
    let Source::Cart { rider } = source else {
        return;
    };
    match was {
        Some(was) => m.borrow_mut().insert(rider, was),
        None => m.borrow_mut().remove(&rider),
    };
}

pub(super) fn mark_unsaved(source: Source) {
    match source {
        Source::Anchored { dim, key } => crate::glue::persist::mark_pos_unsaved(dim, key),
        Source::Carriage { .. } => crate::glue::trains::mark_railway_unsaved(),
        Source::Cart { .. } => {}
    }
}

impl SnapshotJournal for ItemJournal {
    type Snapshot = Option<Mounted>;

    fn create_snapshot(&self) -> Option<Mounted> {
        match (self.source.key(), self.source) {
            (Some((dim, key)), _) => actors::carried_storage(dim, key),
            (None, Source::Cart { rider }) => ITEMS.with_borrow(|p| p.get(&rider).cloned()),
            (None, _) => None,
        }
    }

    fn revert_to_snapshot(&self, snapshot: Option<Mounted>) {
        match (self.source.key(), snapshot) {
            (Some((dim, key)), Some(s)) => actors::set_carried_storage(dim, key, s),
            (Some(_), None) => {}
            (None, s) => ITEMS.with(|m| put_back(m, self.source, s)),
        }
    }

    fn on_root_commit(&self, original: Option<Mounted>, host: &mut dyn ServerHost) {
        mark_unsaved(self.source);
        if let Some(((dim, key), was)) = self.source.key().zip(original) {
            actors::depots_changed(dim, key, &was);
        }
        if let Source::Cart { rider } = self.source
            && let Some(s) = ITEMS.with_borrow_mut(|p| p.remove(&rider))
        {
            crate::glue::trains::set_cart_storage(host, rider, s);
        }
    }
}

/// The same for the tanks it carries.
struct TankJournal {
    source: Source,
}

fn journal_tanks(source: Source) -> Arc<TankJournal> {
    TANK_JOURNALS.with(|m| journal(m, source, || TankJournal { source }))
}

impl SnapshotJournal for TankJournal {
    type Snapshot = Option<Vec<CarriedTank>>;

    fn create_snapshot(&self) -> Option<Vec<CarriedTank>> {
        match (self.source.key(), self.source) {
            (Some((dim, key)), _) => Some(actors::carried_tanks(dim, key)),
            (None, Source::Cart { rider }) => TANKS.with_borrow(|p| p.get(&rider).cloned()),
            (None, _) => None,
        }
    }

    fn revert_to_snapshot(&self, snapshot: Option<Vec<CarriedTank>>) {
        match (self.source.key(), snapshot) {
            (Some((dim, key)), Some(t)) => actors::set_carried_tanks(dim, key, &t),
            (Some(_), None) => {}
            (None, t) => TANKS.with(|m| put_back(m, self.source, t)),
        }
    }

    fn on_root_commit(&self, _original: Option<Vec<CarriedTank>>, host: &mut dyn ServerHost) {
        mark_unsaved(self.source);
        if let Some((dim, key)) = self.source.key() {
            actors::mark_dirty(dim, key);
        }
        if let Source::Cart { rider } = self.source
            && let Some(t) = TANKS.with_borrow_mut(|p| p.remove(&rider))
        {
            crate::glue::trains::set_cart_tanks(host, rider, &t);
        }
    }
}
