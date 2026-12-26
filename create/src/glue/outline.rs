//! Draws catnip's outlines (`create_engine::outline`) with the world.

use super::pipelines::{self, Textured};
use crate::platform::{
    BlockShapeKind, ClientHost, PipelineQuad, PrepareRenderBuffersEvent, SubmitCustomGeometryEvent,
    WorldDepth, WorldQuad,
};
use create_engine::outline::{self, Cluster, Corners, Outliner};
use std::hash::Hash;

pub fn argb(rgb: u32, alpha: f32) -> u32 {
    (((alpha.clamp(0.0, 1.0) * 255.0) as u32) << 24) | (rgb & 0xFF_FFFF)
}

/// `BlockClusterOutline.renderFaces`: `cluster`'s faces with `texture`; without its pipeline the
/// edges alone are drawn.
pub fn cluster_faces(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
    cluster: &Cluster,
    texture: Textured,
    rgb: u32,
    alpha: f32,
) {
    let Some(pipeline) = pipelines::resolve(host, texture).filter(|_| !cluster.faces.is_empty())
    else {
        return;
    };
    let quads: Vec<PipelineQuad> = cluster
        .faces
        .iter()
        .map(|&(p, d)| PipelineQuad::new(outline::face(p, d), outline::FACE_UV, argb(rgb, alpha)))
        .collect();
    let _ = event.draw.pipeline_quads(pipeline, &quads);
}

/// The box round the shape of the block at `pos` (`shape.bounds().move(pos)`), while it has one.
pub fn block_bounds(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Corners> {
    let level = host.level(host.dimension())?;
    let state = level.block_state(host, pos)?;
    let shape = super::block_shape(level, host, state, pos, BlockShapeKind::Outline)?;
    create_engine::controller::bounds(&shape, pos)
}

/// The lines of a frame's outlines.
#[derive(Default)]
pub struct Lines(Vec<WorldQuad>);

impl Lines {
    /// `bufferCuboid`.
    fn cuboid(&mut self, (min, max): Corners, color: u32) {
        for side in 0..6 {
            let corners = pipelines::face_corners(min, max, side);
            self.0
                .push(WorldQuad::new(corners, color, WorldDepth::Tested));
        }
    }

    /// `BlockClusterOutline.renderEdges`, `width` blocks thick (thinner as it fades).
    pub fn cluster(&mut self, cluster: &Cluster, width: f64, rgb: u32, alpha: f32) {
        for &(p, axis) in &cluster.edges {
            let line = outline::line(p.map(f64::from), axis, 1.0, width * f64::from(alpha));
            self.cuboid(line, argb(rgb, alpha));
        }
    }

    /// `AABBOutline.renderBox` of a box without faces.
    pub fn boxed(&mut self, bb: Corners, camera: [f64; 3], width: f64, rgb: u32, alpha: f32) {
        for line in outline::box_edges(bb, camera, width * f64::from(alpha)) {
            self.cuboid(line, argb(rgb, alpha));
        }
    }

    /// `AABBOutline`s of `boxes` as they fade out, `width` blocks thick.
    pub fn outliner<K: Eq + Hash>(
        &mut self,
        boxes: &Outliner<K, Corners>,
        event: &PrepareRenderBuffersEvent<'_>,
        width: f64,
        rgb: u32,
    ) {
        for (bb, alpha) in boxes.drawn(event.view.partial_tick) {
            self.boxed(*bb, event.view.camera.position, width, rgb, alpha);
        }
    }

    pub fn prepare(&self, event: &mut PrepareRenderBuffersEvent<'_>) {
        super::subsystem::prepare_quads(event, &self.0);
    }
}
