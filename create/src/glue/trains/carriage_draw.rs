//! The couplings between a train's carriages as clients draw them (`CarriageCouplingRenderer`):
//! a coupling head at the trailing bogey of each carriage and at the leading bogey of the next
//! (`client::couplings`), and the cable between them in quarter-block pieces stretched to the gap:
//! Create's `coupling_head` and `coupling_cable` models, after the opaque terrain.

use super::client::{Coupling, couplings};
use crate::platform::{
    ClientHost, Identifier, LightCoords, LightLayer, ModelInstance, ModelRef, Overlay,
    SubmitCustomGeometryEvent,
};
use std::cell::Cell;

/// `AllPartialModels.TRAIN_COUPLING_HEAD` and `TRAIN_COUPLING_CABLE`, as standalone models.
pub const MODELS: [&str; 2] = [
    "create:block/track/bogey/coupling_head",
    "create:block/track/bogey/coupling_cable",
];

thread_local! {
    static BAKED: Cell<Option<[ModelRef; 2]>> = const { Cell::new(None) };
}

pub fn models_baked(host: &dyn ClientHost) {
    let found = MODELS.map(|id| {
        Identifier::parse(id)
            .ok()
            .and_then(|i| host.render_assets().model(&i).ok())
    });
    BAKED.set(match found {
        [Some(h), Some(k)] => Some([h, k]),
        _ => None,
    });
}

/// A 3×4 row-major affine transform.
type M = [[f64; 4]; 3];

fn mul(a: &M, b: &M) -> M {
    let mut out = [[0.0; 4]; 3];
    for i in 0..3 {
        for j in 0..4 {
            out[i][j] =
                (0..3).map(|k| a[i][k] * b[k][j]).sum::<f64>() + if j == 3 { a[i][3] } else { 0.0 };
        }
    }
    out
}

fn rot_y(deg: f64) -> M {
    let (s, c) = deg.to_radians().sin_cos();
    [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]]
}

fn rot_x(deg: f64) -> M {
    let (s, c) = deg.to_radians().sin_cos();
    [[1.0, 0.0, 0.0, 0.0], [0.0, c, -s, 0.0], [0.0, s, c, 0.0]]
}

fn shift_z(z: f64) -> M {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, z],
    ]
}

fn stretch_z(k: f64) -> M {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, k, 0.0],
    ]
}

fn flat(m: &M) -> [f32; 12] {
    std::array::from_fn(|i| m[i / 4][i % 4] as f32)
}

fn light(host: &dyn ClientHost, at: [f64; 3]) -> LightCoords {
    let block = at.map(|v| v.floor() as i32);
    host.level(host.dimension())
        .and_then(|l| {
            let b = l.brightness(host, LightLayer::Block, block)?;
            let s = l.brightness(host, LightLayer::Sky, block)?;
            LightCoords::new(b.clamp(0, 15) as u8, s.clamp(0, 15) as u8)
        })
        .unwrap_or(LightCoords::FULL_BRIGHT)
}

/// `couplingSegments`: the quarter-block pieces of a cable between bogeys `spacing` apart, its ends
/// `out` of them together. None when they reach each other.
fn pieces(spacing: f64, margin: f64, out: f64) -> f64 {
    ((spacing - 2.0 * margin - out) * 4.0).round().max(0.0)
}

/// `CarriageCouplingRenderer.renderAll`.
pub fn submit_custom_geometry(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let Some([head, cable]) = BAKED.get() else {
        return;
    };
    for Coupling {
        ends: [a, b],
        spacing,
        out,
    } in couplings(event.view.partial_tick)
    {
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let y_rot = d[2].atan2(d[0]).to_degrees() + 90.0;
        let x_rot = d[1].atan2((d[0] * d[0] + d[2] * d[2]).sqrt()).to_degrees();
        let la = light(host, a);
        let lb = light(host, b);
        let mut draw = |model: ModelRef, origin: [f64; 3], m: &M, l: LightCoords| {
            let instance = ModelInstance::new(origin, flat(m), 0xFFFF_FFFF, l, Overlay::NONE);
            let _ = event.draw.draw_model_instances(model, &[instance]);
        };
        draw(head, a, &mul(&rot_y(-y_rot), &rot_x(x_rot)), la);
        // The cable in quarter-block pieces from the first head, stretched to the gap.
        let margin = 3.0 / 16.0;
        let segments = pieces(spacing, margin, out);
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let stretch = ((length - 2.0 * margin) * 4.0) / segments;
        let base = mul(
            &mul(&rot_y(-y_rot + 180.0), &rot_x(-x_rot)),
            &mul(&shift_z(margin + 2.0 / 16.0), &stretch_z(stretch)),
        );
        for j in 0..segments as i32 {
            draw(cable, a, &mul(&base, &shift_z(f64::from(j) / 4.0)), la);
        }
        draw(head, b, &mul(&rot_y(-y_rot + 180.0), &rot_x(-x_rot)), lb);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cable_has_a_piece_each_quarter_block_left_between_its_ends() {
        let pieces = |spacing, out| super::pieces(spacing, 3.0 / 16.0, out);
        assert_eq!(pieces(4.0, 2.0), 7.0);
        assert_eq!(pieces(4.0, 3.0), 3.0);
        assert_eq!([pieces(4.0, 4.0), pieces(4.0, 9.0)], [0.0; 2]);
    }
}
