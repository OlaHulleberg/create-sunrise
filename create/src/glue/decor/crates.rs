//! The creative crate as an inventory (`BottomlessItemHandler`): it gives its supply, a stack at a
//! time, as often as asked, and takes whatever it is given, which is gone. Its supply is drawn in
//! its slot (`FilteringRenderer`).

use super::super::server::ServerLevel;
use super::super::states;
use super::crate_supply;
use crate::glue::logistics::FILTER_SHOWN;
use crate::glue::logistics::client::draw_filter_boxes;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockEntityPart, BlockEntityUpdateTagEvent, BlockPart, BlockSide, ClientHost, Compound, ITEMS,
    ItemResource, Overanswered, Registrar, ResourceHandler, ServerHost, TransactionContext,
    TransactionError,
};
use create_engine::Block;
use create_engine::decor;

pub(super) fn register(r: &mut dyn Registrar) {
    r.block_capability(
        &ITEMS,
        &states::key(Block::CreativeCrate),
        |_, at, _, _, offer| {
            offer.offer(|| Box::new(Bottomless(at)) as Box<dyn ResourceHandler<ItemResource>>);
        },
    );
}

/// The crate's block entity on its clients: its supply, shown in its slot.
pub(super) struct CrateDraw;

#[crate::platform::sunrise_part]
impl BlockPart for CrateDraw {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for CrateDraw {
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        crate::glue::told::update_tag(event.pos, event.entity.nbt(), [FILTER_SHOWN].into_iter())
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        let info = create_engine::parts::StateInfo::default();
        let nbt = event.entity.nbt();
        if event.slots_seen(host) {
            draw_filter_boxes(event.draw, host, Block::CreativeCrate, &info, nbt, 0.0);
        }
    }
}

struct Bottomless(BlockSide);

impl Bottomless {
    /// The supply, as one item, and the most of it a stack holds.
    fn supply(&self, host: &mut dyn ServerHost) -> Option<(ItemResource, u32)> {
        let dimension = self.0.level.dimension().id(&*host).map(str::to_owned)?;
        let lv = ServerLevel::new(host, &dimension)?;
        let one = crate_supply(&lv, self.0.pos)?;
        let max = crate::glue::logistics::items::max_stack(&*lv.host, &one);
        Some((ItemResource::of(&one), max))
    }
}

impl ResourceHandler<ItemResource> for Bottomless {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }

    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        (index == 0)
            .then(|| self.supply(host).map(|s| s.0))
            .flatten()
    }

    /// `getStackInSlot`: a full stack of the supply.
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        if index != 0 {
            return 0;
        }
        self.supply(host).map_or(0, |s| s.1)
    }

    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        _index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        resource.map_or(64, |r| {
            crate::glue::logistics::items::max_stack(&*host, r.as_stack())
        })
    }

    /// `insertItem`: everything is taken (and gone).
    fn insert_at(
        &self,
        _host: &mut dyn ServerHost,
        _tx: &TransactionContext,
        index: usize,
        _resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        Ok(if index == 0 { amount } else { 0 })
    }

    /// `extractItem`: the supply, up to a stack.
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        _tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if index != 0 {
            return Ok(0);
        }
        let Some((supply, max)) = self.supply(host) else {
            return Ok(0);
        };
        if !supply.as_stack().is_stackable_with(resource.as_stack()) {
            return Ok(0);
        }
        let id = supply.item().name(&*host);
        Ok(decor::crate_extract(Some(&id), amount, max).map_or(0, |(_, n)| n))
    }
}
