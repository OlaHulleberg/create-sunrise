//! A stock ticker's `receivedPayments` through `ITEMS` (`StockTickerBlockEntity`'s
//! `registerCapabilities`): 27 slots, in and out by every side.

use super::{Block, with};
use crate::glue::world::with_world;
use crate::platform::{
    BlockCapabilityOffer, BlockEntityRef, BlockSide, BlockState, ItemResource, ItemStack,
    LevelHost, Overanswered, ResourceHandler, ServerHost, SnapshotJournal, TransactionContext,
    TransactionError,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

pub(super) const SLOTS: usize = 27;

type At = (usize, [i32; 3]);

thread_local! {
    static JOURNALS: RefCell<HashMap<At, Arc<Payments>>> = RefCell::new(HashMap::new());
}

pub(super) fn offer(
    _level: &dyn LevelHost,
    side: BlockSide,
    state: BlockState,
    _entity: BlockEntityRef,
    offer: &mut BlockCapabilityOffer<'_, dyn ResourceHandler<ItemResource>>,
) {
    let block = crate::glue::states::id(state)
        .and_then(|id| with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten());
    if block == Some(Block::StockTicker)
        && let Some(dim) = crate::glue::world::level_of(side.level)
    {
        offer.offer(|| Box::new(PaymentItems((dim, side.pos))));
    }
}

/// Puts `stack` in slot `i`; slots after the last filled one are not kept.
pub(super) fn set(payments: &mut Vec<Option<ItemStack>>, i: usize, stack: Option<ItemStack>) {
    if payments.len() <= i {
        payments.resize_with(i + 1, || None);
    }
    payments[i] = stack;
    while payments.last().is_some_and(Option::is_none) {
        payments.pop();
    }
}

struct Payments(At);

impl Payments {
    fn of(at: At) -> Arc<Payments> {
        JOURNALS.with_borrow_mut(|m| {
            m.retain(|_, j| Arc::strong_count(j) > 1);
            Arc::clone(m.entry(at).or_insert_with(|| Arc::new(Payments(at))))
        })
    }
}

impl SnapshotJournal for Payments {
    type Snapshot = Vec<Option<ItemStack>>;

    fn create_snapshot(&self) -> Self::Snapshot {
        let (dim, pos) = self.0;
        with(dim, |n| {
            n.tickers
                .get(&pos)
                .map(|t| t.payments.clone())
                .unwrap_or_default()
        })
    }

    fn revert_to_snapshot(&self, snapshot: Self::Snapshot) {
        let (dim, pos) = self.0;
        with(dim, |n| {
            if let Some(t) = n.tickers.get_mut(&pos) {
                t.payments = snapshot;
            }
        });
    }

    fn on_root_commit(&self, _original: Self::Snapshot, _host: &mut dyn ServerHost) {
        let (dim, pos) = self.0;
        with(dim, |n| n.unsaved.push((pos[0] >> 4, pos[2] >> 4)));
    }
}

struct PaymentItems(At);

impl PaymentItems {
    fn held(&self, index: usize) -> Option<ItemStack> {
        let (dim, pos) = self.0;
        with(dim, |n| n.tickers.get(&pos)?.payments.get(index)?.clone())
    }

    fn write(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        stack: Option<ItemStack>,
    ) -> Result<bool, TransactionError<Overanswered>> {
        Payments::of(self.0).update_snapshots(host, tx)?;
        let (dim, pos) = self.0;
        Ok(with(dim, |n| {
            n.tickers
                .get_mut(&pos)
                .map(|t| set(&mut t.payments, index, stack))
                .is_some()
        }))
    }
}

impl ResourceHandler<ItemResource> for PaymentItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        SLOTS
    }
    fn resource(&self, _host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.held(index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, _host: &mut dyn ServerHost, index: usize) -> u32 {
        self.held(index).map_or(0, |s| s.count())
    }
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        _index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        resource.map_or(64, |r| {
            crate::glue::logistics::items::slot_limit(&*host, r.as_stack())
        })
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let held = self.held(index);
        if index >= SLOTS || held.as_ref().is_some_and(|h| !resource.matches(h)) {
            return Ok(0);
        }
        let now = held.map_or(0, |h| h.count());
        let room = self.capacity(host, index, Some(resource));
        let n = amount.min(room.saturating_sub(now));
        let Some(stack) = resource.to_stack(now + n).filter(|_| n > 0) else {
            return Ok(0);
        };
        let put = self.write(host, tx, index, Some(stack))?;
        Ok(if put { n } else { 0 })
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let Some(held) = self.held(index).filter(|h| resource.matches(h)) else {
            return Ok(0);
        };
        let n = amount.min(held.count());
        if n == 0 {
            return Ok(0);
        }
        let taken = self.write(host, tx, index, resource.to_stack(held.count() - n))?;
        Ok(if taken { n } else { 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::logistics::handlers::hopper_tests::{AT, SIDES, blocks, moved};

    #[test]
    fn a_tickers_payments_go_in_and_out_by_every_side() {
        let at = &[(AT, "create:stock_ticker[facing=north]")];
        blocks(
            at,
            "glue::stock::payments::tests::a_tickers_payments_go_in_and_out_by_every_side",
            |s| {
                with(0, |n| n.placed(AT, Block::StockTicker));
                let iron = s.stack("minecraft:iron_ingot", 40);
                for side in SIDES {
                    assert_eq!(moved(s, side, &iron, true, false), Some(40));
                    assert_eq!(moved(s, side, &iron, false, true), Some(0), "given up");
                    assert_eq!(moved(s, side, &iron, true, true), Some(40));
                    assert_eq!(moved(s, side, &iron, true, true), Some(24));
                    assert_eq!(moved(s, side, &iron, false, false), Some(40));
                    assert_eq!(moved(s, side, &iron, false, true), Some(40));
                    assert_eq!(moved(s, side, &iron, false, true), Some(24));
                }
            },
        );
    }
}
