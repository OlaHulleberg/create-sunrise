//! Drawing another mod's blocks on moving structures (`MovementBehaviour.renderInContraption`).

use super::RegisterError;
use crate::glue::addon_calls::Role;
use crate::glue::contraptions::addon;
use crate::platform::{BlockEntityDrawContext, BlockState, ClientHost, Compound, Registrar};

/// What a [`MovementRenderFn`] draws: one block of a moving structure this frame (the client's
/// `MovementContext`).
#[non_exhaustive]
pub struct MovingRender<'a> {
    /// The block's state in the structure (`MovementContext.state`).
    pub state: BlockState,
    /// The block's offset from the structure's anchor (`MovementContext.localPos`).
    pub local: [i32; 3],
    /// What its block entity showed clients when the structure took it, if it has one
    /// (`MovementContext.blockEntityData`).
    pub data: Option<&'a Compound>,
    /// The game time in ticks, with the frame's partial tick (`AnimationTickHolder.getRenderTime`).
    pub time: f64,
    /// How far the block goes in a tick, in the structure's own frame
    /// (`MovementContext.relativeMotion`): a block facing east that moves the way it faces has
    /// `x` over 0 however the structure is turned.
    pub motion: [f64; 3],
    /// `MovementContext.getAnimationSpeed`: at most 0, in steps of 100, by how fast the block
    /// moves; 700 while the structure is stalled and 0 when `disabled`.
    pub animation_speed: f32,
    /// Contraption controls turned the actor off (`MovementContext.disabled`). Only a block with
    /// a movement behaviour ([`register_movement_behaviour`](super::register_movement_behaviour))
    /// is one.
    pub disabled: bool,
    /// The structure is stalled (`Contraption.stalled`).
    pub stalled: bool,
}

/// Draws a block on a moving structure from its own corner, turned as the structure is.
///
/// On a clockwork bearing's hands `motion` is zero and neither `disabled` nor `stalled` is told.
///
/// The draw's `spin` puts a part at its phase and does not turn it on: the structure's own turn
/// is the game's to keep. Turn parts by [`MovingRender::time`] instead.
pub type MovementRenderFn = fn(&dyn ClientHost, &mut dyn BlockEntityDrawContext, &MovingRender<'_>);

/// Draws `block` on moving structures (`MovementBehaviour.renderInContraption`), over the model
/// of its state, which Create draws as always.
///
/// `block_entity` is whether its block entity's own renderer draws it too, as in Create unless
/// `MovementBehaviour.disableBlockEntityRendering` says otherwise. A block that acts as one of
/// Create's is drawn without the parts Create draws for its own block if `block_entity` is false
/// or it keeps its own renderer
/// ([`AliasOptions::keep_own_renderer`](crate::api::blocks::AliasOptions::keep_own_renderer)).
///
/// Called on clients only: every frame on anchored structures, and once a tick on trains and
/// minecart contraptions, whose blocks Create keeps between ticks: there the draw's `view` is the
/// tick's, with no partial tick. It needs no movement behaviour. If it panics it is dropped
/// ([`crate::api`]).
pub fn register_movement_renderer(
    _: &mut dyn Registrar,
    block: &str,
    render: MovementRenderFn,
    block_entity: bool,
) -> Result<(), RegisterError> {
    addon::register(block, |entry| {
        entry.render = Some(addon::Renderer {
            render,
            block_entity,
        });
    })?;
    Role::MovementRenderer.registered(block);
    Ok(())
}
