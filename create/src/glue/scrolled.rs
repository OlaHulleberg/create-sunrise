//! Create's parts whose texture runs over them (`ScrollInstance`, `shiftUVScrolling`): the
//! pulleys' coils, a large bogey's belt and the belt between crafters. The elevator's belt only moves with its cabin:
//! Create scrolls it too, against its way in `ElevatorPulleyVisual`, where it then stands still,
//! and along it in `ElevatorPulleyRenderer`, where it runs twice as fast as the cabin.

use crate::platform::{
    BlockEntityDrawContext, ClientHost, Identifier, ModelRef, TerrainModelOptions, TerrainUvShift,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// A part's model, its sprite and the one drawn in its place.
pub(crate) struct Part {
    model: &'static str,
    sprite: &'static str,
    target: &'static str,
    /// How much of the target the part's own sprite covers.
    scale: [f32; 2],
}

macro_rules! pulley {
    ($model:literal, $sprite:literal) => {
        Part {
            model: concat!("create:block/", $model),
            sprite: concat!("create:block/", $sprite),
            target: concat!("create:block/", $sprite, "_scroll"),
            // The scrolling sprites are twice as tall.
            scale: [1.0, 0.5],
        }
    };
}

pub(crate) static ROPE_COIL: Part = pulley!("rope_pulley/rope_coil", "rope_pulley_coil");
pub(crate) static HOSE_COIL: Part = pulley!("hose_pulley/hose_coil", "hose_pulley_coil");
pub(crate) static ELEVATOR_COIL: Part =
    pulley!("elevator_pulley/rope_coil", "elevator_pulley_coil");
pub(crate) static CRAFTER_BELT: Part = Part {
    model: "create:block/mechanical_crafter/belt_animated",
    sprite: "create:block/crafter_thingies",
    target: "create:block/crafter_thingies",
    scale: [1.0; 2],
};
/// `AllSpriteShifts.BOGEY_BELT`.
pub(crate) static BOGEY_BELT: Part = Part {
    model: "create:block/track/bogey/bogey_drive_belt",
    sprite: "create:block/bogey/belt",
    target: "create:block/bogey/belt_scroll",
    scale: [1.0, 0.5],
};

static PARTS: [&Part; 5] = [
    &ROPE_COIL,
    &HOSE_COIL,
    &ELEVATOR_COIL,
    &CRAFTER_BELT,
    &BOGEY_BELT,
];

thread_local! {
    static MODELS: RefCell<HashMap<&'static str, ModelRef>> = RefCell::new(HashMap::new());
}

/// The models [`draw`] draws, for `standalone_models`.
pub(crate) fn standalone_models(models: &mut Vec<String>) {
    models.extend(PARTS.iter().map(|p| p.model.to_owned()));
}

pub(crate) fn models_baked(host: &dyn ClientHost) {
    let models = PARTS
        .iter()
        .filter_map(|p| {
            let id = Identifier::parse(p.model).ok()?;
            Some((p.model, host.render_assets().model(&id).ok()?))
        })
        .collect();
    MODELS.with_borrow_mut(|m| *m = models);
}

/// Draws `part`, its texture `offset` further on (in parts of the sprite drawn). Whether it drew:
/// not without its model.
pub(crate) fn draw(
    draw: &mut dyn BlockEntityDrawContext,
    part: &'static Part,
    offset: [f32; 2],
) -> bool {
    let Some(model) = MODELS.with_borrow(|m| m.get(part.model).copied()) else {
        return false;
    };
    let shift = TerrainUvShift::new(part.sprite, part.target, part.scale, offset);
    let options = TerrainModelOptions::default().with_uv_shift(shift);
    draw.terrain_model(model, options).is_ok()
}

/// Draws the coil `part`, turned to `facing`, with `offset` blocks of rope out, on the pulley of
/// `event`; as it lies in the block `still` without its model.
pub(crate) fn draw_coil(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>, offset: f32) {
    use create_engine::client::{Model, coil_scroll, draws};
    let Some((block, info)) = crate::glue::client_state(host, event.state) else {
        return;
    };
    for d in draws(block, &info, event.pos, [0.0; 2]) {
        let (part, facing, still) = match d.model {
            Model::RopeCoil(f) => (&ROPE_COIL, f, "part_rope_coil"),
            Model::HoseCoil(f) => (&HOSE_COIL, f, "part_hose_coil"),
            Model::ElevatorCoil(f) => (&ELEVATOR_COIL, f, "part_elevator_coil"),
            _ => continue,
        };
        let scroll = coil_scroll(offset, matches!(d.model, Model::ElevatorCoil(_)));
        let out = &mut *event.draw;
        out.push();
        out.rotate_about(
            [0.0, 1.0, 0.0],
            create_engine::decor::horizontal_angle(facing),
            [0.5; 3],
        );
        if !draw(out, part, [0.0, scroll])
            && let Some(b) = crate::glue::states::partial(still)
        {
            crate::glue::states::draw_block(out, b, &[("facing", "south")]);
        }
        out.pop();
    }
}
