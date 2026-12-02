//! The placard's block entity (`PlacardBlockEntity`): the item it shows reaches its clients in
//! its data (`Item`), and its renderer (`PlacardRenderer`) draws it on the placard's face.

use super::dir_named;
use crate::platform::{
    BlockEntityPart, BlockEntityUpdateTagEvent, BlockPart, Compound, ItemDisplayContext, Registrar,
    Tag,
};
use create_engine::decor;
use create_engine::kinetics::Dir;

/// The placard's block entity type.
pub const TYPE: &str = "create:placard";

/// The key of the shown item in the placard's block entity data (an item stack compound; empty
/// for none).
pub(super) const ITEM: &str = "Item";

pub(super) fn register(r: &mut dyn Registrar) {
    let kind = r
        .block_entity_type(TYPE)
        .blocks(&["create:placard"])
        .build();
    super::super::entity_data::attach(r, &kind);
    if let Err(e) = r.block_entity_part(&kind, PlacardEntity) {
        crate::create_log!("[create] the placard block entity's part was refused: {e:?}");
    }
}

struct PlacardEntity;

#[crate::platform::sunrise_part]
impl BlockPart for PlacardEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for PlacardEntity {
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        let item = event.entity.nbt().get(&ITEM.into())?.clone();
        Some(Compound::from([(ITEM.into(), item)]))
    }

    /// `PlacardRenderer`: the item turned to the placard's face and facing, 4.5 px out, a block
    /// item at half size, others at three eighths (`FIXED` display).
    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        self.submit(
            &crate::glue::carried_reads::ClientReads(host),
            &mut crate::glue::Submit::of(event),
        );
    }
}

impl PlacardEntity {
    fn submit(
        &self,
        reads: &dyn crate::glue::carried_reads::CarriedReads,
        event: &mut crate::glue::Submit<'_>,
    ) {
        let Some(Tag::Compound(item)) = event.entity.nbt().get(&ITEM.into()) else {
            return;
        };
        if item.is_empty() {
            return;
        }
        let Some(stack) = reads.item_from_nbt(item) else {
            return;
        };
        let prop = |k: &str| reads.state_property(event.state, k);
        let face = prop("face").unwrap_or_default();
        let facing = prop("facing")
            .as_deref()
            .and_then(dir_named)
            .unwrap_or(Dir::North);
        // `PlacardRenderer` halves an item whose model is 3D (`isGui3d`).
        let block_item = reads.item_uses_block_light(&stack);
        let ceiling = face == "ceiling";
        let yaw = if ceiling { 180.0 } else { 0.0 } + 180.0 + decor::horizontal_angle(facing);
        let pitch = match face.as_str() {
            "ceiling" => -90.0,
            "floor" => 90.0,
            _ => 0.0,
        };
        let scale = if block_item { 0.5 } else { 0.375 };
        let draw = &mut *event.draw;
        // `decor::placard_pose`, step by step.
        draw.translate([0.5; 3]);
        draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], pitch, [0.0; 3]);
        draw.translate([0.0, 0.0, 4.5 / 16.0]);
        draw.scale([scale; 3]);
        draw.item(&stack, ItemDisplayContext::Fixed, None, 0);
        draw.keep();
    }
}

/// A placard riding a moving structure: its item as it was taken (`PlacardRenderer`).
pub(super) fn draw_carried(
    reads: &dyn crate::glue::carried_reads::CarriedReads,
    event: &mut crate::glue::Submit<'_>,
) {
    PlacardEntity.submit(reads, event);
}
