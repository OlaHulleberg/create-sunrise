//! Table cloths' hanging corners (`TableClothModel`): each side's quads carry a corner (south:
//! south west, west: north west, north: north east, east: south east), drawn unless that side
//! or the next one clockwise is culled. Create's model reads the neighbours as the chunk is
//! built; nothing here says whether a face is culled (`API_GAPS.md`), so the server estimates
//! which sides are culled when a cloth is placed or a neighbour changes (`Cull`, in its block
//! entity's data) and the block entity draws the corners (`create:part_table_cloth_<kind>`).
//! That is the cloths' own type (`create:table_cloth`, `stock::shop`), whose update tag carries
//! `Cull`.
//!
//! A side counts as culled (`Block.shouldRenderFace` false) beside another table cloth or a
//! carpet (the same face) and beside a block that occludes and covers the cloth's edge.

use super::super::server::ServerLevel;
use super::super::states;
use super::add;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockEntityPart, BlockPart, BlockShapeKind, ClientHost, Compound, HostBlockStates as _, Tag,
};
use create_engine::Block;
use create_engine::kinetics::Dir;

/// The culled sides of a table cloth in its block entity's data: a bit per side, south, west,
/// north, east (`Direction.get2DDataValue`).
pub const CULL: &str = "Cull";

/// The horizontal sides by `get2DDataValue`, with the part's facing for each.
const SIDES: [(Dir, &str); 4] = [
    (Dir::South, "south"),
    (Dir::West, "west"),
    (Dir::North, "north"),
    (Dir::East, "east"),
];

pub fn is_cloth(block: Block) -> bool {
    block.name().ends_with("_table_cloth")
}

/// The sides of the cloth at `pos` the neighbours cull, into its block entity when they
/// changed.
pub(super) fn check(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if !lv
        .block_name(pos)
        .is_some_and(|n| n.starts_with("create:") && n.ends_with("_table_cloth"))
    {
        return;
    }
    let mut mask = 0i8;
    for (i, (d, _)) in SIDES.iter().enumerate() {
        let p = add(pos, *d);
        let same = lv
            .block_name(p)
            .is_some_and(|n| n.ends_with("_table_cloth") || n.ends_with("_carpet"));
        if same || hides(lv, p, d.opposite()) {
            mask |= 1 << i;
        }
    }
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let had = entity
        .data(&*lv.host)
        .and_then(|d| match d.get(&CULL.into()) {
            Some(Tag::Byte(b)) => Some(*b),
            _ => None,
        });
    if had == Some(mask) {
        return;
    }
    let data = Compound::from([(CULL.into(), Tag::Byte(mask))]);
    let _ = entity.merge_data(&mut *lv.host, data);
}

/// Whether the block at `pos` occludes and its `face` covers a cloth's edge.
fn hides(lv: &ServerLevel<'_>, pos: [i32; 3], face: Dir) -> bool {
    let host = &*lv.host;
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    if host.block_states().is_solid_render(state) == Some(true) {
        return true;
    }
    let tagged =
        |tag: &str| crate::glue::block_in_tag(host.tags(), state.block(), tag) == Some(true);
    create_engine::seat::occludes(&state.block().name(host), tagged)
        && crate::glue::block_shape(lv.level, host, state, pos, BlockShapeKind::Outline)
            .is_some_and(|boxes| create_engine::shapes::covers_cloth(&boxes, face))
}

pub(crate) struct ClothDraw;

#[crate::platform::sunrise_part]
impl BlockPart for ClothDraw {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for ClothDraw {
    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl ClothDraw {
    pub(crate) fn submit(
        &self,
        _host: &dyn crate::platform::ClientHost,
        event: &mut crate::glue::Submit<'_>,
    ) {
        let Some(kind) = event
            .block
            .strip_prefix("create:")
            .and_then(|n| n.strip_suffix("_table_cloth"))
        else {
            return;
        };
        let Some(part) = states::partial(&format!("part_table_cloth_{kind}")) else {
            return;
        };
        let mask = match event.entity.nbt().get(&CULL.into()) {
            Some(Tag::Byte(b)) => *b,
            _ => 0,
        };
        let culled = |i: usize| mask & (1 << (i % 4)) != 0;
        for (i, (_, facing)) in SIDES.iter().enumerate() {
            // The side's own face and the next one clockwise (`getClockWise`).
            if !culled(i) && !culled(i + 1) {
                crate::glue::states::draw_block(&mut *event.draw, part, &[("facing", facing)]);
            }
        }
        event.keep();
    }
}
