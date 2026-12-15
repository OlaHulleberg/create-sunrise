//! `BeltBlock.getCollisionShape`: a belt's whole outline (`BeltShapes.getShape`, casing
//! included) for a query with no entity, no controller or one of its passengers. Everything else
//! keeps the shape cut at 19 px that `tools/create-data` declares (`BeltShapes.getCollisionShape`).

use super::super::states;
use super::super::world::{is_open, try_with_world};
use super::client;
use crate::platform::{
    BlockPart, BlockState, CollisionShapeEvent, Host, HostBlockStates as _, LoopContext, VoxelShape,
};
use create_engine::parts::StateInfo;
use create_engine::{Block, shapes};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The boxes of each belt state's whole outline, block-local.
static OUTLINES: OnceLock<HashMap<BlockState, Vec<[f64; 6]>>> = OnceLock::new();

thread_local! {
    static SHAPES: RefCell<HashMap<BlockState, VoxelShape>> = RefCell::new(HashMap::new());
}

/// Reads every belt state's outline once the game's blocks are known.
pub(super) fn ready(host: &dyn Host) {
    if OUTLINES.get().is_some() {
        return;
    }
    let Some(range) = host.block_states().states_of(states::key(Block::Belt)) else {
        return;
    };
    let outlines = range
        .iter()
        .filter_map(|state| {
            let text = host.block_state_string(state)?;
            let (_, props) = states::split(&text);
            let info = StateInfo::read(props.iter().copied());
            Some((state, shapes::belt_shape(&info.belt?, info.cased)))
        })
        .collect();
    let _ = OUTLINES.set(outlines);
}

pub(super) fn outline(state: BlockState) -> Option<(BlockState, &'static [[f64; 6]])> {
    let state = if state.block() == states::key(Block::Belt) {
        state
    } else {
        states::as_create(state)?
    };
    Some((state, OUTLINES.get()?.get(&state)?))
}

pub(super) struct BeltCollision;

#[crate::platform::sunrise_part]
impl BlockPart for BeltCollision {
    /// `BeltBlock.getCollisionShape`.
    fn collision_shape(&self, _context: &dyn LoopContext, event: &mut CollisionShapeEvent<'_>) {
        let entity = event.query.entity();
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        // The server asks the open world (none while one of the glue's own writes is under way:
        // the declared cut shape stands); a client has no world, only what it was told.
        let whole = if is_open() {
            try_with_world(|w| w.belt_collides_whole(pos, entity))
        } else {
            Some(client::belt_collides_whole(pos, entity))
        };
        if whole != Some(true) {
            return;
        }
        let Some((state, boxes)) = outline(event.state) else {
            return;
        };
        let shape = SHAPES.with_borrow_mut(|cache| {
            if let Some(shape) = cache.get(&state) {
                return Some(shape.clone());
            }
            let shape = VoxelShape::try_from_boxes(boxes).ok()?;
            cache.insert(state, shape.clone());
            Some(shape)
        });
        if let Some(shape) = shape {
            *event.shape = Some(shape);
        }
    }
}
