//! Draws catnip's outlines (`create_engine::outline`) with the world.

use super::pipelines::{self, Textured};
use crate::platform::{
    BlockShapeKind, ClientHost, PipelineQuad, PrepareRenderBuffersEvent, SubmitCustomGeometryEvent,
    WorldDepth, WorldQuad,
};
use create_engine::outline::{self, Cluster, Corners, Outliner};
use create_engine::track_preview::{self, Line};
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

/// An outline as catnip's `Outliner` keeps one: shown again each tick, fading once it is not.
pub struct Shown<T> {
    pub what: T,
    age: u32,
}

impl<T> Shown<T> {
    pub fn new(what: T) -> Option<Self> {
        Some(Shown { what, age: 0 })
    }

    /// `OutlineEntry.tick` and `isAlive`.
    pub fn tick(entry: &mut Option<Self>) {
        if let Some(e) = entry {
            e.age += 1;
            if e.age > track_preview::FADE_TICKS + 1 {
                *entry = None;
            }
        }
    }

    pub fn alpha(&self, partial: f32) -> Option<f32> {
        track_preview::fade(self.age as f32 - 2.0 + partial)
    }
}

/// `LineOutline`s in a colour, thinner too as they fade.
pub type Thick = Option<Shown<(Vec<Line>, u32)>>;

/// `LineOutline.render` of `entries`.
pub fn thick_lines<'a>(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
    entries: impl IntoIterator<Item = &'a Thick>,
) {
    let partial = event.view.partial_tick;
    let quads: Vec<PipelineQuad> = entries
        .into_iter()
        .flatten()
        .filter_map(|e| Some((&e.what, e.alpha(partial)?)))
        .flat_map(|((lines, color), alpha)| {
            let color = argb(*color, alpha);
            lines
                .iter()
                .flat_map(move |l| track_preview::cuboid(l, l.width * alpha))
                .map(move |q| PipelineQuad::new(q, [[0.0; 2]; 4], color))
        })
        .collect();
    if !quads.is_empty()
        && let Some(pipeline) = pipelines::solid(host)
    {
        let _ = event.draw.pipeline_quads(pipeline, &quads);
    }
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

    /// `chaseAABB` of a point: a cube `width` blocks wide.
    pub fn point(&mut self, at: [f64; 3], width: f64, rgb: u32) {
        let half = width / 2.0;
        self.cuboid((at.map(|v| v - half), at.map(|v| v + half)), argb(rgb, 1.0));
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
