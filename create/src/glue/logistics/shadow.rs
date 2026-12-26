//! The contact shadow under an item on a belt (`ShadowRenderHelper.renderShadow`), a soft disc
//! made when the models are baked. `textured_quad` draws only a texture of the mod's own and has
//! no alpha of its own, so the disc carries Create's strength.

use crate::platform::{
    BlockEntityDrawContext, ClientHost, DynamicTextureError, Identifier, RenderAssets,
    RenderTypeRef,
};
use std::cell::Cell;

const ID: &str = "create:belt_item_shadow";
const SIZE: u32 = 32;
/// `renderShadow(ms, buffer, .75f, .2f)`, its opacity halved there.
const OPACITY: f32 = 0.75 / 2.0;
const RADIUS: f32 = 0.2;

thread_local! {
    static LAYER: Cell<Option<RenderTypeRef>> = const { Cell::new(None) };
}

/// The texture, once a client: it stays through resource reloads.
pub(super) fn models_baked(host: &mut dyn ClientHost) {
    let Ok(id) = Identifier::parse(ID) else {
        return;
    };
    match host.create_dynamic_texture(&id, SIZE, SIZE, 1, &disc()) {
        Ok(()) | Err(DynamicTextureError::NameTaken) => {}
        Err(e) => crate::create_log!("[create] no shadows under belt items: {e:?}"),
    }
}

/// `client_setup` and each resource reload: the layer it is drawn in.
pub(crate) fn bind(assets: &dyn RenderAssets) {
    let layer = Identifier::parse(ID).map(|id| assets.entity_translucent(&id));
    LAYER.set(layer.ok().and_then(Result::ok));
}

/// Black, thinning out from the middle to nothing at the rim.
fn disc() -> Vec<u8> {
    let half = SIZE as f32 / 2.0;
    let from_middle = |v: u32| (v as f32 + 0.5 - half) / half;
    (0..SIZE * SIZE)
        .flat_map(|i| {
            let d = from_middle(i % SIZE).hypot(from_middle(i / SIZE)).min(1.0);
            let alpha = OPACITY * (1.0 - d * d * (3.0 - 2.0 * d));
            [0, 0, 0, (alpha * 255.0).round() as u8]
        })
        .collect()
}

/// Under an item whose pose is `draw`'s, on the belt an eighth below it.
pub(super) fn draw(draw: &mut dyn BlockEntityDrawContext) {
    let Some(layer) = LAYER.get() else { return };
    let (r, y) = (RADIUS, 0.005 - 1.0 / 8.0);
    draw.unlit(true);
    draw.textured_quad(
        layer,
        [[-r, y, -r], [-r, y, r], [r, y, r], [r, y, -r]],
        [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
        0xFF_FFFF,
    );
    draw.unlit(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_is_darkest_in_the_middle_and_gone_at_the_rim() {
        let p = disc();
        let alpha = |x: u32, y: u32| p[((y * SIZE + x) * 4 + 3) as usize];
        assert_eq!(alpha(16, 16), 95);
        assert_eq!(alpha(0, 0), 0);
        assert!(alpha(8, 16) < alpha(12, 16));
    }
}
