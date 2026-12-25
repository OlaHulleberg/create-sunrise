//! What a sticker facing up does to who is on it (`StickerBlock`'s slime block part). It breaks no
//! fall: `StickerBlock.fallOn` hurts as any block does.

use crate::glue::states;
use crate::platform::{
    BlockPart, BlockState, BlockStates, BounceRestitutionEvent, LevelRandomSide, LevelSide,
    Registrar, StepOnEvent,
};
use create_engine::Block;

pub(super) fn register(r: &mut dyn Registrar) {
    states::block_part(r, Block::Sticker, StickerPart);
}

struct StickerPart;

fn upright(states: &BlockStates<'_>, state: BlockState) -> bool {
    state.property(states, "facing").ok().flatten() == Some("up")
}

#[crate::platform::sunrise_part]
impl BlockPart for StickerPart {
    /// `StickerBlock.updateEntityAfterFallOn`: all of its speed back up (the game takes 0.8 of it
    /// for one not living).
    fn bounce_restitution(&self, level: LevelSide<'_>, event: &mut BounceRestitutionEvent<'_>) {
        let (LevelSide::Server(level) | LevelSide::Client(level)) = level;
        if upright(&level.block_states(), event.state) {
            event.factor = event.factor.max(1.0);
        }
    }

    /// `StickerBlock.stepOn`, on both sides: a player is moved by their client.
    fn step_on(&self, level: LevelRandomSide<'_>, event: &mut StepOnEvent<'_>) {
        let upright = match level {
            LevelRandomSide::Server(level) => upright(&level.block_states(), event.state),
            LevelRandomSide::Client(level) => upright(&level.block_states(), event.state),
        };
        if upright
            && !event.stepping_carefully
            && let Some(slowed) = create_engine::sticker::step(*event.movement)
        {
            *event.movement = slowed;
        }
    }
}
