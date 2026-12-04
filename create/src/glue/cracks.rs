//! A crack on one part of a multiblock, drawn on its other parts too (Create's
//! `LevelRendererMixin`), through `BlockPart::break_progress_positions`.

use super::{SUBSYSTEMS, client_state};
use crate::platform::{BlockPos, BreakProgressPositionsEvent, ClientHost, LevelRef};
use create_engine::Block;
use create_engine::parts::StateInfo;

/// `MultiPosDestructionHandler.getExtraPositions` of the Create block cracked in `event`: the
/// first subsystem's that owns the block.
pub fn positions(host: &dyn ClientHost, event: &mut BreakProgressPositionsEvent<'_>) {
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let Some((block, info)) = client_state(host, event.state) else {
        return;
    };
    let Some(parts) = SUBSYSTEMS
        .iter()
        .find_map(|s| s.crack_parts(host, event.level, block, pos, &info))
    else {
        return;
    };
    event
        .positions
        .extend(parts.into_iter().map(|[x, y, z]| BlockPos::new(x, y, z)));
}

/// The Create block at `pos` of a client's level `level`, as this client's table knows it.
pub(crate) fn block_at(
    host: &dyn ClientHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<(Block, StateInfo)> {
    client_state(host, level.block_state(host, pos)?)
}
