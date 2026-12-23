//! Packagers and package ports as other blocks' automation reaches them. A packager
//! (`PackagerItemHandler`): hoppers, funnels, chutes and arms take the box it holds once it is
//! out (not while its tray moves), and put a package in to be unpacked while it holds none and
//! has none queued, when the package's contents fit behind it (`unwrapBox(.., simulate)`). A
//! frogport or postbox (`PackagePortAutomationInventoryWrapper` over its 18 slots): packages not
//! for it go in (to be sent), packages for it (its address) come out.
//!
//! A packager's handler writes its held box at once under the packager's [`PackagerJournal`];
//! a package put in waits beside it until the outermost transaction commits, and is unpacked
//! then (`unwrapBox`), so an abort leaves the packager as it was. A port's packages are its
//! menu's 18 slots, which the game journals; at the commit the engine learns what automation
//! changed (`port_contents_changed`): the slots that differ from what was last written are its
//! packages now. A broken port drops what its slots hold, so the engine drops only what is not
//! in them.

use super::{Block, ServerLevel, body, drop_stack, unwrap, with};
use crate::glue::processing::stacks::{holds_unknown, is_free, write_slot};
use crate::glue::world::{level_id, with_world};
use crate::platform::{
    BlockEntityItemError, BlockSide, HostTransaction as _, ItemResource, ItemStack, LevelRef,
    ModContainer, Overanswered, ResourceHandler, RootCommitJournal, ServerHost, SnapshotJournal,
    TransactionContext, TransactionError,
};
use create_engine::package;
use create_engine::port::Committed;
use create_engine::port::PackagerImage;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// A block by its level and position.
type At = (usize, [i32; 3]);

thread_local! {
    /// What each port's slots were last set to.
    static PORTS: RefCell<HashMap<At, Vec<Option<ItemStack>>>> = RefCell::new(HashMap::new());
    /// Each packager's journal while a transaction holds it.
    static JOURNALS: RefCell<HashMap<At, Arc<PackagerJournal>>> = RefCell::new(HashMap::new());
    /// Packagers loaded from a world an older port saved, whose two slots may still hold its
    /// copy of the held box and a package put in: looked at in `reconcile`.
    static LOADED: RefCell<Vec<At>> = const { RefCell::new(Vec::new()) };
}

/// A packager loaded from its saved data (`chunk_load`): its slots are looked at once.
pub(super) fn loaded(dim: usize, pos: [i32; 3]) {
    LOADED.with_borrow_mut(|l| l.push((dim, pos)));
}

/// The packagers this level loaded: a world saved by an older port kept the held box in slot 0
/// (it is the saved `HeldBox` too, so the slot is only emptied) and a package put in, not yet
/// unpacked, in slot 1 (unpacked now, or dropped when it no longer fits).
pub(super) fn reconcile(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if LOADED.with_borrow(Vec::is_empty) {
        return;
    }
    let mine: Vec<[i32; 3]> = LOADED.with_borrow_mut(|l| {
        let mine = l.iter().filter(|x| x.0 == dim).map(|x| x.1).collect();
        l.retain(|x| x.0 != dim);
        mine
    });
    for pos in mine {
        let Some(e) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let slots: Vec<Option<ItemStack>> = (0..2)
            .map(|i| e.item_slot(&*lv.host, i).ok().flatten())
            .collect();
        if slots.iter().all(Option::is_none) {
            continue;
        }
        let cleared = lv
            .host
            .transaction(|h, tx| {
                for (i, _) in (0..2).zip(&slots).filter(|(_, s)| s.is_some()) {
                    write_slot(h, tx, e, i, None)?;
                }
                Ok::<(), ()>(())
            })
            .is_ok();
        if let (true, Some(incoming)) = (cleared, slots[1].clone()) {
            unpack(lv, dim, pos, incoming);
        }
    }
}

/// `insertItem` (not simulated): the package unpacked; one that no longer fits drops.
pub(super) fn unpack(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3], incoming: ItemStack) {
    if super::no_longer_fits(lv, dim, pos, &incoming) {
        drop_stack(lv, super::center(pos), incoming);
    } else if super::unwrap_taken(lv, dim, pos, &incoming) {
        super::stock::stock_check(lv, dim, pos);
    }
}

pub(super) fn reset() {
    PORTS.with_borrow_mut(HashMap::clear);
    JOURNALS.with_borrow_mut(HashMap::clear);
    LOADED.with_borrow_mut(Vec::clear);
}

/// A packager's held box and the package put in, in the host's transactions.
struct PackagerJournal {
    at: At,
}

impl PackagerJournal {
    /// The journal of the packager at `at`; those no transaction holds are dropped.
    fn of(at: At) -> Arc<PackagerJournal> {
        JOURNALS.with_borrow_mut(|m| {
            m.retain(|_, j| Arc::strong_count(j) > 1);
            Arc::clone(
                m.entry(at)
                    .or_insert_with(|| Arc::new(PackagerJournal { at })),
            )
        })
    }
}

impl SnapshotJournal for PackagerJournal {
    type Snapshot = PackagerImage<ItemStack>;

    fn create_snapshot(&self) -> PackagerImage<ItemStack> {
        with(self.at.0, |pk| pk.tx_image(self.at.1))
    }

    fn revert_to_snapshot(&self, snapshot: PackagerImage<ItemStack>) {
        with(self.at.0, |pk| pk.tx_revert(self.at.1, snapshot));
    }

    fn on_root_commit(&self, original: PackagerImage<ItemStack>, host: &mut dyn ServerHost) {
        let (dim, pos) = self.at;
        let here = with_world(|w| w.block_at(dim, pos))
            .flatten()
            .is_some_and(super::is_packager);
        let Some(committed) = with(dim, |pk| pk.tx_commit(pos, original, here)) else {
            return;
        };
        let dimension = level_id(dim).unwrap_or_default();
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        match committed {
            Committed::Unpack(incoming) => unpack(&mut lv, dim, pos, incoming),
            Committed::Drop(at, incoming) => drop_stack(&mut lv, at, incoming),
        }
    }
}

/// The ports' 18 slots, reached by no face through the game's own handler (`provide` answers for
/// them first): its menu's (`PackagePortMenu`), the game counting the players with it open. A
/// packager keeps the two slots worlds saved by an older port may hold something in
/// (`reconcile`).
pub(super) fn register(r: &mut dyn crate::platform::Registrar) {
    for &b in Block::ALL
        .iter()
        .filter(|&&b| super::is_packager(b) || super::is_port(b))
    {
        r.block_container(
            &crate::glue::states::key(b),
            ModContainer {
                insert_rules: Vec::new(),
                slots: if super::is_port(b) { PORT_SLOTS } else { 2 },
                faces: std::array::from_fn(|_| Vec::new()),
                inputs: Vec::new(),
                outputs: Vec::new(),
                menu: super::is_port(b).then(|| super::port_screen::MENU.into()),
            },
        );
    }
}

const PORT_SLOTS: usize = create_engine::port::SLOTS;

/// Of `items` (a removed port's), those its slots don't hold: what the engine still drops.
pub(super) fn port_unmirrored(dim: usize, pos: [i32; 3], items: Vec<ItemStack>) -> Vec<ItemStack> {
    let mut mirrored: Vec<ItemStack> = PORTS
        .with_borrow_mut(|m| m.remove(&(dim, pos)))
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    items
        .into_iter()
        .filter(
            |s| match mirrored.iter().position(|m| same(Some(m), Some(s))) {
                Some(i) => {
                    mirrored.swap_remove(i);
                    false
                }
                None => true,
            },
        )
        .collect()
}

/// The port at `pos` rides a moving structure with its packages: its slots keep no copy of them.
pub(super) fn port_taken(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    PORTS.with_borrow_mut(|m| m.remove(&(lv.dim, pos)));
    if let Some(e) = lv.host.block_entity(lv.level, pos) {
        let own = (0..PORT_SLOTS as u32).filter(|&i| !holds_unknown(&*lv.host, e, i));
        let own: Vec<u32> = own.collect();
        // The structure has the packages already: a refusal leaves nothing to take back.
        let _ = lv.host.transaction(|h, tx| {
            for i in own {
                write_slot(h, tx, e, i, None)?;
            }
            Ok::<(), ()>(())
        });
    }
}

/// A port new at `pos` holds what its slots came with: a copy's (`/clone`), or those a moving
/// structure saved by 0.2.0 put back.
pub(super) fn adopt(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let items: Vec<Option<ItemStack>> = (0..PORT_SLOTS)
        .map(|i| e.item_slot(&*lv.host, i as u32).ok().flatten())
        .collect();
    with(lv.dim, |pk| {
        if let Some(port) = pk.ports.get_mut(&pos) {
            for (slot, s) in port.items.iter_mut().zip(items) {
                *slot = s.map(super::parcel);
            }
        }
    });
}

fn same(a: Option<&ItemStack>, b: Option<&ItemStack>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.is_stackable_with(b) && a.count() == b.count(),
        _ => false,
    }
}

/// Writes each port's packages into its slots, where they changed since last written. One whose
/// slot holds an item the game doesn't know stays the engine's alone until that is gone.
pub(super) fn sync(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let ports: Vec<([i32; 3], Vec<Option<ItemStack>>)> = with(dim, |pk| {
        pk.ports
            .iter()
            .map(|(p, port)| {
                let items = port
                    .items
                    .iter()
                    .map(|s| s.as_ref().map(|b| b.stack.clone()));
                (*p, items.collect())
            })
            .collect()
    });
    for (pos, items) in ports {
        let last = PORTS.with_borrow(|m| m.get(&(dim, pos)).cloned());
        let changed: Vec<usize> = (0..PORT_SLOTS)
            .filter(|&i| {
                let now = items.get(i).cloned().flatten();
                let was = last.as_ref().map(|l| l.get(i).cloned().flatten());
                was.is_none_or(|w| !same(w.as_ref(), now.as_ref()))
            })
            .collect();
        if changed.is_empty() {
            continue;
        }
        let Some(e) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let (shut, changed): (Vec<usize>, Vec<usize>) = changed
            .into_iter()
            .partition(|&i| holds_unknown(&*lv.host, e, i as u32));
        let written = lv
            .host
            .transaction(|h, tx| {
                for &i in &changed {
                    let s = items.get(i).cloned().flatten();
                    write_slot(h, tx, e, i as u32, s)?;
                }
                Ok::<(), ()>(())
            })
            .is_ok();
        if written {
            let mut all = items;
            all.resize(PORT_SLOTS, None);
            for i in shut {
                all[i] = None;
            }
            PORTS.with_borrow_mut(|m| m.insert((dim, pos), all));
        }
    }
}

/// `contents_changed` of a port: the slots automation changed since they were last written
/// are its packages now.
pub(super) fn port_contents_changed(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let Some(last) = PORTS.with_borrow(|m| m.get(&(dim, pos)).cloned()) else {
        return;
    };
    let now: Vec<Option<ItemStack>> = (0..PORT_SLOTS)
        .map(|i| e.item_slot(&*lv.host, i as u32).ok().flatten())
        .collect();
    let mut any = false;
    with(dim, |pk| {
        let Some(port) = pk.ports.get_mut(&pos) else {
            return;
        };
        for (i, stack) in now.iter().enumerate() {
            let was = last.get(i).cloned().flatten();
            if same(was.as_ref(), stack.as_ref()) {
                continue;
            }
            if let Some(slot) = port.items.get_mut(i) {
                *slot = stack.clone().map(super::parcel);
                any = true;
            }
        }
        if any {
            pk.touch(pos);
            pk.wake(pos);
        }
    });
    if any {
        PORTS.with_borrow_mut(|m| m.insert((dim, pos), now));
        super::mark_unsaved(dim, &[pos]);
    }
}

/// The handler `side` asks a packager or a port for.
pub(crate) fn provide(
    side: BlockSide,
    dim: usize,
) -> Option<Box<dyn ResourceHandler<ItemResource>>> {
    let (packager, port) = with(dim, |pk| {
        (
            pk.packagers.contains_key(&side.pos),
            pk.ports.contains_key(&side.pos),
        )
    });
    let (level, pos) = (side.level, side.pos);
    if packager {
        Some(Box::new(PackagerItems { pos, dim }))
    } else if port {
        Some(Box::new(PortItems { level, pos, dim }))
    } else {
        None
    }
}

/// `PackagePortAutomationInventoryWrapper` over the port's 18 slots: in, a package not for it,
/// into an empty slot; out, a package for it.
struct PortItems {
    level: LevelRef,
    pos: [i32; 3],
    dim: usize,
}

impl PortItems {
    fn slot(&self, host: &dyn crate::platform::Host, i: usize) -> Option<ItemStack> {
        host.block_entity(self.level, self.pos)?
            .item_slot(host, i as u32)
            .ok()
            .flatten()
    }

    /// At the outermost commit the engine learns what this transaction wrote to the slots.
    fn committed(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
    ) -> Result<(), TransactionError<Overanswered>> {
        let Some(dimension) = level_id(self.dim) else {
            return Ok(());
        };
        let pos = self.pos;
        RootCommitJournal::new(move |host: &mut dyn ServerHost| {
            if let Some(mut lv) = ServerLevel::new(host, &dimension) {
                port_contents_changed(&mut lv, pos);
            }
        })
        .update_snapshots(host, tx)?;
        Ok(())
    }

    /// Whether the port's slots are mirrored (its engine state is known to them).
    fn known(&self) -> bool {
        PORTS.with_borrow(|m| m.contains_key(&(self.dim, self.pos)))
    }
}

impl ResourceHandler<ItemResource> for PortItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        PORT_SLOTS
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.slot(&*host, index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.slot(&*host, index).map_or(0, |s| s.count())
    }
    fn capacity(
        &self,
        _host: &mut dyn ServerHost,
        _index: usize,
        _r: Option<&ItemResource>,
    ) -> u32 {
        1
    }
    fn is_valid(&self, host: &mut dyn ServerHost, _index: usize, r: &ItemResource) -> bool {
        r.to_stack(1)
            .is_some_and(|s| package::is_package(&body::item_id(&*host, &s)))
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if amount == 0 || index >= PORT_SLOTS || !self.known() {
            return Ok(0);
        }
        let Some(stack) = resource.to_stack(1) else {
            return Ok(0);
        };
        if !package::is_package(&body::item_id(&*host, &stack)) {
            return Ok(0);
        }
        let address = body::address(&stack);
        let takes = with(self.dim, |pk| {
            pk.ports
                .get(&self.pos)
                .is_some_and(|p| p.automation_takes(&address))
        });
        let Some(e) = host.block_entity(self.level, self.pos) else {
            return Ok(0);
        };
        if !takes || !is_free(&*host, e, index as u32) {
            return Ok(0);
        }
        match e.set_item_slot(host, tx, index as u32, Some(stack)) {
            Ok(_) => {
                self.committed(host, tx)?;
                Ok(1)
            }
            Err(BlockEntityItemError::InvalidContext) => Err(TransactionError::InvalidContext),
            Err(_) => Ok(0),
        }
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if amount == 0 || index >= PORT_SLOTS || !self.known() {
            return Ok(0);
        }
        let Some(held) = self.slot(&*host, index) else {
            return Ok(0);
        };
        if !resource.matches(&held) {
            return Ok(0);
        }
        let address = body::address(&held);
        let gives = with(self.dim, |pk| {
            pk.ports
                .get(&self.pos)
                .is_some_and(|p| p.automation_gives(&address))
        });
        if !gives {
            return Ok(0);
        }
        let Some(e) = host.block_entity(self.level, self.pos) else {
            return Ok(0);
        };
        let n = held.count().min(amount);
        match e.set_item_slot(host, tx, index as u32, held.shrink(n)) {
            Ok(_) => {
                self.committed(host, tx)?;
                Ok(n)
            }
            Err(BlockEntityItemError::InvalidContext) => Err(TransactionError::InvalidContext),
            Err(_) => Ok(0),
        }
    }
}

/// `PackagerItemHandler`: one slot, the held box.
struct PackagerItems {
    pos: [i32; 3],
    dim: usize,
}

impl PackagerItems {
    fn held(&self) -> Option<ItemStack> {
        with(self.dim, |pk| {
            pk.packagers
                .get(&self.pos)
                .and_then(|k| k.held.as_ref().map(|b| b.stack.clone()))
        })
    }

    /// Joins `tx` before a write to the packager.
    fn enlist(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
    ) -> Result<(), TransactionError<Overanswered>> {
        PackagerJournal::of((self.dim, self.pos)).update_snapshots(host, tx)?;
        Ok(())
    }
}

impl ResourceHandler<ItemResource> for PackagerItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, _host: &mut dyn ServerHost, _index: usize) -> Option<ItemResource> {
        self.held().map(|s| ItemResource::of(&s))
    }
    fn amount(&self, _host: &mut dyn ServerHost, _index: usize) -> u32 {
        self.held().map_or(0, |s| s.count())
    }
    fn capacity(
        &self,
        _host: &mut dyn ServerHost,
        _index: usize,
        _r: Option<&ItemResource>,
    ) -> u32 {
        1
    }
    fn is_valid(&self, host: &mut dyn ServerHost, _index: usize, r: &ItemResource) -> bool {
        r.to_stack(1)
            .is_some_and(|s| package::is_package(&body::item_id(&*host, &s)))
    }
    /// `insertItem`: one package, while nothing is held or queued, its contents fitting behind;
    /// unpacked when the outermost transaction commits.
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        _index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        if amount == 0 {
            return Ok(0);
        }
        let Some(stack) = resource.to_stack(1) else {
            return Ok(0);
        };
        if !package::is_package(&body::item_id(&*host, &stack)) {
            return Ok(0);
        }
        if !with(self.dim, |pk| pk.takes_package(self.pos)) {
            return Ok(0);
        }
        let dimension = level_id(self.dim).unwrap_or_default();
        let fits = match ServerLevel::new(host, &dimension) {
            Some(mut lv) => unwrap(&mut lv, self.dim, self.pos, &stack, true),
            None => false,
        };
        if !fits {
            return Ok(0);
        }
        self.enlist(host, tx)?;
        with(self.dim, |pk| pk.tx_put(self.pos, stack));
        Ok(1)
    }
    /// `extractItem`: the held box, not while the tray moves.
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        _index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        if amount == 0 || with(self.dim, |pk| pk.packager(self.pos).animation_ticks != 0) {
            return Ok(0);
        }
        let Some(held) = self.held() else {
            return Ok(0);
        };
        if !resource.matches(&held) {
            return Ok(0);
        }
        self.enlist(host, tx)?;
        with(self.dim, |pk| pk.tx_take(self.pos));
        Ok(held.count().min(amount))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Identifier;
    use crate::platform::prelude::ItemsHost as _;
    use crate::platform::testing::FakeHost;

    const POS: [i32; 3] = [3, 64, 3];
    const PACKAGE: &str = "create:cardboard_package_12x12";

    fn host() -> FakeHost {
        let mut host = FakeHost::new();
        host.registries
            .resolve_items([Identifier::parse(PACKAGE).unwrap()])
            .unwrap();
        host
    }

    fn package(host: &FakeHost) -> ItemStack {
        ItemStack::of(host.item_key(&Identifier::parse(PACKAGE).unwrap()).unwrap())
    }

    /// A packager at `POS` of level 0 holding `held`, nothing told.
    fn packager(held: Option<ItemStack>) -> PackagerItems {
        reset();
        with(0, |pk| {
            *pk = Default::default();
            pk.packager(POS).held = held.map(super::super::parcel);
        });
        PackagerItems { pos: POS, dim: 0 }
    }

    fn held() -> Option<ItemStack> {
        with(0, |pk| {
            pk.packagers[&POS].held.as_ref().map(|b| b.stack.clone())
        })
    }

    fn told() -> Vec<[i32; 3]> {
        with(0, |pk| std::mem::take(&mut pk.changed))
    }

    #[test]
    fn a_root_abort_gives_back_the_box_a_committed_nested_take_took() {
        let mut host = host();
        let box_ = package(&host);
        let handler = packager(Some(box_.clone()));
        let r = host.transaction(|host, _| {
            let inner = host.transaction(|host, tx| {
                Ok::<_, ()>(
                    handler
                        .extract_at(host, tx, 0, &ItemResource::of(&box_), 1)
                        .unwrap(),
                )
            });
            assert_eq!(inner, Ok(1));
            assert_eq!(held(), None);
            Err::<(), _>(())
        });
        assert_eq!(r, Err(TransactionError::Aborted(())));
        assert_eq!(held(), Some(box_));
        assert!(told().is_empty());
    }

    #[test]
    fn a_committed_take_is_told_once_and_takes_nothing_twice() {
        let mut host = host();
        let box_ = package(&host);
        let handler = packager(Some(box_.clone()));
        let r = host.transaction(|host, tx| {
            let resource = ItemResource::of(&box_);
            Ok::<_, ()>((
                handler.extract_at(host, tx, 0, &resource, 1).unwrap(),
                handler.extract_at(host, tx, 0, &resource, 1).unwrap(),
            ))
        });
        assert_eq!(r, Ok((1, 0)));
        assert_eq!(held(), None);
        assert_eq!(told(), [POS]);
    }

    #[test]
    fn a_package_put_in_waits_for_the_commit_and_an_abort_forgets_it() {
        let mut host = host();
        let box_ = package(&host);
        let handler = packager(None);
        let at = (0, POS);
        let r = host.transaction(|host, tx| {
            PackagerJournal::of(at).update_snapshots(host, tx).unwrap();
            with(0, |pk| pk.tx_put(POS, box_.clone()));
            // While one waits, the packager takes no other.
            let again = handler
                .insert_at(host, tx, 0, &ItemResource::of(&box_), 1)
                .unwrap();
            Err::<(), _>(again)
        });
        assert_eq!(r, Err(TransactionError::Aborted(0)));
        assert!(with(0, |pk| pk.takes_package(POS)));
        assert!(told().is_empty());
    }
}
