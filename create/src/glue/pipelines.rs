//! The glue's world pipelines: textured quads through the GLSL fragment shader
//! `create:core/textured` on vanilla's `position_tex_color` vertex stage. Each pipeline samples
//! one block-atlas sprite, tinted by the quad's colour and repeating past a UV of 1, as catnip's
//! `outlineTranslucent(texture)` draws an outline's faces. The glows add to the frame
//! (`RenderTypes.additive()`). The pipelines are optional because some sprites need local
//! preparation. [`Pose`] places a model's faces as a `PoseStack` would.

use crate::platform::{
    ClientHost, Identifier, PipelineBlend, PipelineTexture, RegisterRenderPipelinesEvent,
    RenderPipeline, RenderPipelineRef, Sampler, SamplerAddress, SamplerFilter,
    VertexAttributeFormat, VertexFormat, VertexStepMode, WorldDepth,
};

/// A sprite-textured pipeline of the glue's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Textured {
    /// `AllSpecialTextures.CHECKERED`: the worldshaper's and other outlines' faces.
    Checkered,
    /// `AllSpecialTextures.THIN_CHECKERED`: the ground a track's second end could go on.
    ThinCheckered,
    /// `AllSpecialTextures.HIGHLIGHT_CHECKERED`: the faces of what a chassis holds.
    HighlightCheckered,
    /// `AllSpecialTextures.GLUE`: super glue areas' faces.
    Glue,
    /// `AllSpecialTextures.SELECTION`: the block `/create highlight` shows.
    Selection,
    /// `AllIcons.ICON_ATLAS` (`textures/gui/icons.png`): value boxes' frames and icons.
    Icons,
    /// The display link's bulb glow (`DISPLAY_LINK_GLOW`, `link_details`), added to the frame.
    LinkGlow,
    /// A nixie signal's glows and tubes (`SIGNAL_*_GLOW`, `SIGNAL_*` tubes), added to the frame.
    SignalGlow,
    /// The yellow light's glow and tube (`signal_glow_2`), added to the frame.
    SignalGlow2,
    /// A factory gauge's lit bulb (`bulb_light`, `bulb_red`), added to the frame.
    PanelGlow,
    /// A nixie signal's white cube (`SIGNAL_WHITE_CUBE`), translucent.
    SignalCube,
}

impl Textured {
    const ALL: [Textured; 11] = [
        Textured::Checkered,
        Textured::ThinCheckered,
        Textured::HighlightCheckered,
        Textured::Glue,
        Textured::Selection,
        Textured::Icons,
        Textured::LinkGlow,
        Textured::SignalGlow,
        Textured::SignalGlow2,
        Textured::PanelGlow,
        Textured::SignalCube,
    ];

    fn id(self) -> &'static str {
        match self {
            Textured::Checkered => "create:checkered",
            Textured::ThinCheckered => "create:thin_checkered",
            Textured::HighlightCheckered => "create:highlight_checkered",
            Textured::Glue => "create:glue",
            Textured::Selection => "create:selection",
            Textured::Icons => "create:icons",
            Textured::LinkGlow => "create:link_glow",
            Textured::SignalGlow => "create:signal_glow",
            Textured::SignalGlow2 => "create:signal_glow_2",
            Textured::PanelGlow => "create:panel_glow",
            Textured::SignalCube => "create:signal_cube",
        }
    }

    fn sprite(self) -> &'static str {
        match self {
            Textured::Checkered => "create:special/checkerboard",
            Textured::ThinCheckered => "create:special/thin_checkerboard",
            Textured::HighlightCheckered => "create:special/highlighted_checkerboard",
            Textured::Glue => "create:special/glue",
            Textured::Selection => "create:special/selection",
            Textured::Icons => "create:gui/icons",
            Textured::LinkGlow => "create:block/link_details",
            Textured::SignalGlow | Textured::SignalCube => "create:block/signal_glow",
            Textured::SignalGlow2 => "create:block/signal_glow_2",
            Textured::PanelGlow => "create:block/factory_panel",
        }
    }

    /// `RenderTypes.additive()` for the glows, else translucent.
    fn blend(self) -> PipelineBlend {
        match self {
            Textured::LinkGlow
            | Textured::SignalGlow
            | Textured::SignalGlow2
            | Textured::PanelGlow => PipelineBlend::Additive,
            _ => PipelineBlend::Translucent,
        }
    }
}

/// Untextured quads in their own colour (`PonderRenderTypes.outlineSolid`), drawn in the order they
/// are submitted in with the textured ones.
const SOLID: &str = "create:solid";

/// The pipeline of untextured quads, None when the current resources couldn't build it.
pub fn solid(host: &dyn ClientHost) -> Option<RenderPipelineRef> {
    let id = Identifier::parse(SOLID).ok()?;
    host.render_assets().render_pipeline(&id).ok()
}

/// Lit faces of any block sprite, which a schematic's ghost draws where a block's own model is not
/// what shows (joined textures, copycats, dyed and cased belts).
const FACES: &str = "create:faces";
/// The names its shader has for the sprite and the light.
pub const FACE_SPRITE: &str = "FaceSprite";
pub const FACE_LIGHT: &str = "FaceLight";
/// Where it puts its vertices: the rows of their transform, as three `vec4`s.
pub const FACE_FRAME: &str = "FaceFrame";
/// The bytes of a vertex: its place and its texture coordinate.
pub const FACE_VERTEX: usize = 20;
/// The bytes of a vertex's colour, in a buffer of its own: its alpha is the light.
pub const FACE_COLOUR: usize = 4;

/// The pipeline of [`FACES`], None when the current resources couldn't build it.
pub fn faces(host: &dyn ClientHost) -> Option<RenderPipelineRef> {
    let id = Identifier::parse(FACES).ok()?;
    host.render_assets().render_pipeline(&id).ok()
}

/// The sprite count in Create's `steam_jet` particle, which the registry's block atlas stitches.
pub const STEAM_JET_FRAMES: usize = 23;

thread_local! {
    static STEAM_JETS: std::cell::Cell<[Option<RenderPipelineRef>; STEAM_JET_FRAMES]> =
        const { std::cell::Cell::new([None; STEAM_JET_FRAMES]) };
}

fn steam_jet_id(frame: usize) -> Identifier {
    Identifier::parse(&format!("create:steam_jet/{frame}")).expect("steam jet pipeline id")
}

/// Bind the current generation's handles after the initial resource load and after a reload.
pub fn bind_steam_jets(assets: &dyn crate::platform::RenderAssets) {
    STEAM_JETS.set(std::array::from_fn(|frame| {
        assets.render_pipeline(&steam_jet_id(frame)).ok()
    }));
}

pub fn steam_jets() -> [Option<RenderPipelineRef>; STEAM_JET_FRAMES] {
    STEAM_JETS.get()
}

/// `register_render_pipelines`: the glue's pipelines, translucent and hidden by nearer blocks.
pub fn register(event: &mut RegisterRenderPipelinesEvent<'_>) {
    let (Ok(shader), Ok(vertex)) = (
        Identifier::parse("create:core/textured"),
        Identifier::parse("minecraft:core/position_tex_color"),
    ) else {
        return;
    };
    for t in Textured::ALL {
        let (Ok(id), Ok(sprite)) = (Identifier::parse(t.id()), Identifier::parse(t.sprite()))
        else {
            continue;
        };
        event.register(
            RenderPipeline::new(id, shader.clone(), t.blend(), WorldDepth::Tested)
                .vertex_shader(vertex.clone())
                .textured(PipelineTexture::Sprite(sprite))
                .optional(),
        );
    }
    if let (Ok(id), Ok(fragment)) = (
        Identifier::parse(SOLID),
        Identifier::parse("create:core/solid"),
    ) {
        event.register(
            RenderPipeline::new(id, fragment, PipelineBlend::Translucent, WorldDepth::Tested)
                .vertex_shader(vertex.clone())
                .optional(),
        );
    }
    if let (Ok(id), Ok(shader)) = (
        Identifier::parse(FACES),
        Identifier::parse("create:core/faces"),
    ) {
        let vertex = VertexFormat::builder(VertexStepMode::Vertex)
            .attribute("Position", VertexAttributeFormat::Float32x3)
            .attribute("UV0", VertexAttributeFormat::Float32x2);
        let colour = VertexFormat::builder(VertexStepMode::Vertex)
            .attribute("Color", VertexAttributeFormat::Unorm8x4);
        let (Ok(vertex), Ok(colour)) = (vertex.build(), colour.build()) else {
            return;
        };
        let nearest = Sampler::new(SamplerFilter::Nearest, SamplerAddress::ClampToEdge);
        event.register(
            RenderPipeline::new(id, shader, PipelineBlend::Translucent, WorldDepth::Tested)
                .depth_write(true)
                .cull(false)
                .vertex_binding(0, vertex)
                .vertex_binding(1, colour)
                .uniform_buffer(FACE_FRAME, 48)
                .sampler(FACE_SPRITE, nearest)
                .sampler(FACE_LIGHT, nearest)
                .optional(),
        );
    }
    for frame in 0..STEAM_JET_FRAMES {
        let sprite = Identifier::parse(&format!("create:particle/steam_jet_{frame}"))
            .expect("steam jet sprite id");
        event.register(
            RenderPipeline::new(
                steam_jet_id(frame),
                shader.clone(),
                PipelineBlend::Translucent,
                WorldDepth::Tested,
            )
            .vertex_shader(vertex.clone())
            .textured(PipelineTexture::Sprite(sprite))
            .optional(),
        );
    }
}

/// The pipeline `t` as the current resources built it; None when they couldn't.
pub fn resolve(host: &dyn ClientHost, t: Textured) -> Option<RenderPipelineRef> {
    let id = Identifier::parse(t.id()).ok()?;
    host.render_assets().render_pipeline(&id).ok()
}

/// An affine transform of points, built as a `PoseStack` is: each call applies to what is
/// drawn after it, in the space the calls before it made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    m: [[f64; 4]; 3],
}

impl Pose {
    /// The transform that moves points by `at` (a block's corner in the world).
    pub fn at(at: [f64; 3]) -> Pose {
        Pose {
            m: [
                [1.0, 0.0, 0.0, at[0]],
                [0.0, 1.0, 0.0, at[1]],
                [0.0, 0.0, 1.0, at[2]],
            ],
        }
    }

    /// The transform `linear` (row-major 3×4) followed by a move by `origin`.
    pub fn of(origin: [f64; 3], linear: [f32; 12]) -> Pose {
        let at = |r: usize, c: usize| f64::from(linear[r * 4 + c]);
        Pose {
            m: [0, 1, 2].map(|r| [at(r, 0), at(r, 1), at(r, 2), at(r, 3) + origin[r]]),
        }
    }

    /// `inner`, then this.
    pub fn then(self, inner: &Pose) -> Pose {
        self.mul(inner.m)
    }

    /// Its move, and the rest of it as [`Pose::affine`].
    pub fn parts(self) -> ([f64; 3], [f32; 12]) {
        let at = self.m.map(|r| r[3]);
        let mut rest = self;
        rest.m.iter_mut().for_each(|r| r[3] = 0.0);
        (at, rest.affine())
    }

    fn mul(self, o: [[f64; 4]; 3]) -> Pose {
        let mut m = [[0.0; 4]; 3];
        for (r, row) in m.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| self.m[r][k] * o[k][c]).sum::<f64>()
                    + if c == 3 { self.m[r][3] } else { 0.0 };
            }
        }
        Pose { m }
    }

    pub fn translate(self, v: [f64; 3]) -> Pose {
        self.mul([
            [1.0, 0.0, 0.0, v[0]],
            [0.0, 1.0, 0.0, v[1]],
            [0.0, 0.0, 1.0, v[2]],
        ])
    }

    pub fn scale(self, v: [f64; 3]) -> Pose {
        self.mul([
            [v[0], 0.0, 0.0, 0.0],
            [0.0, v[1], 0.0, 0.0],
            [0.0, 0.0, v[2], 0.0],
        ])
    }

    /// `Axis.rotationDegrees`: `degrees` about unit axis `axis` (counterclockwise seen from
    /// its positive end), through `pivot`.
    pub fn rotate(self, axis: [f64; 3], degrees: f64, pivot: [f64; 3]) -> Pose {
        let (s, c) = degrees.to_radians().sin_cos();
        let [x, y, z] = axis;
        let t = 1.0 - c;
        let r = [
            [t * x * x + c, t * x * y - s * z, t * x * z + s * y, 0.0],
            [t * x * y + s * z, t * y * y + c, t * y * z - s * x, 0.0],
            [t * x * z - s * y, t * y * z + s * x, t * z * z + c, 0.0],
        ];
        self.translate(pivot).mul(r).translate(pivot.map(|v| -v))
    }

    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let m = &self.m;
        [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
    }

    /// The row-major 3×4 transform a special item model part takes.
    pub fn affine(self) -> [f32; 12] {
        std::array::from_fn(|i| self.m[i / 4][i % 4] as f32)
    }

    /// Face `side` (`Direction` order: down, up, north, south, west, east) of the box
    /// `from`..`to` (sixteenths), placed by this pose, in `color`, with the sprite's `uv`
    /// (sixteenths) turned by `rotation` degrees as a baked model face's are.
    #[allow(clippy::too_many_arguments)]
    pub fn face(
        &self,
        from: [f64; 3],
        to: [f64; 3],
        side: usize,
        uv: [f32; 4],
        rotation: u32,
        color: u32,
        out: &mut Vec<crate::platform::PipelineQuad>,
    ) {
        let corners = face_corners(from.map(|v| v / 16.0), to.map(|v| v / 16.0), side);
        let uvs = face_uvs(uv, rotation);
        out.push(crate::platform::PipelineQuad::new(
            corners.map(|c| self.apply(c)),
            uvs,
            color,
        ));
    }
}

/// The corners of face `side` (`Direction` order) of the box `from`..`to`: top left, bottom
/// left, bottom right, top right seen from outside, the order a baked model face's are in.
pub fn face_corners<T: Copy>(from: [T; 3], to: [T; 3], side: usize) -> [[T; 3]; 4] {
    // Per corner, whether each axis takes `to` (else `from`).
    let pick: [[bool; 3]; 4] = match side {
        0 => [
            [false, false, true],
            [false, false, false],
            [true, false, false],
            [true, false, true],
        ],
        1 => [
            [false, true, false],
            [false, true, true],
            [true, true, true],
            [true, true, false],
        ],
        2 => [
            [true, true, false],
            [true, false, false],
            [false, false, false],
            [false, true, false],
        ],
        3 => [
            [false, true, true],
            [false, false, true],
            [true, false, true],
            [true, true, true],
        ],
        4 => [
            [false, true, false],
            [false, false, false],
            [false, false, true],
            [false, true, true],
        ],
        _ => [
            [true, true, true],
            [true, false, true],
            [true, false, false],
            [true, true, false],
        ],
    };
    pick.map(|c| std::array::from_fn(|i| if c[i] { to[i] } else { from[i] }))
}

/// A face's `uv` rectangle (sixteenths) at its corners (in units of the sprite), turned by
/// `rotation` degrees: corner `i` takes the rectangle's corner `i` plus a quarter turn per 90.
pub fn face_uvs(uv: [f32; 4], rotation: u32) -> [[f32; 2]; 4] {
    let [u0, v0, u1, v1] = uv.map(|v| v / 16.0);
    let rect = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
    let turn = (rotation / 90) as usize;
    std::array::from_fn(|i| rect[(i + turn) % 4])
}

#[cfg(test)]
mod tests {
    use super::{Pose, face_corners, face_uvs};

    #[test]
    fn a_turned_face_starts_its_uv_a_corner_on() {
        let uv = [0.0, 0.0, 16.0, 8.0];
        assert_eq!(
            face_uvs(uv, 0),
            [[0.0, 0.0], [0.0, 0.5], [1.0, 0.5], [1.0, 0.0]]
        );
        assert_eq!(
            face_uvs(uv, 90),
            [[0.0, 0.5], [1.0, 0.5], [1.0, 0.0], [0.0, 0.0]]
        );
        // The up face's top left corner is its north-west one.
        assert_eq!(face_corners([0, 0, 0], [1, 1, 1], 1)[0], [0, 1, 0]);
    }

    #[test]
    fn special_item_affine_turns_about_the_off_centre_pivot() {
        let pivot = [0.5625, 0.5, 0.5];
        let m = Pose::at([0.0; 3])
            .rotate([0.0, 1.0, 0.0], 90.0, pivot)
            .affine();
        let point = [0.8125, 0.5, 0.5];
        let actual = m
            .as_chunks::<4>()
            .0
            .iter()
            .map(|r| r[0] * point[0] + r[1] * point[1] + r[2] * point[2] + r[3]);
        for (a, b) in actual.zip([0.5625, 0.5, 0.25]) {
            assert!((a - b).abs() < f32::EPSILON, "{a} != {b}");
        }
    }

    #[test]
    fn a_pose_turns_about_its_pivot_then_moves() {
        // A quarter turn about y through a block's centre takes its north-west corner east.
        let p = Pose::at([10.0, 0.0, 0.0]).rotate([0.0, 1.0, 0.0], 90.0, [0.5; 3]);
        let q = p.apply([0.0, 0.0, 0.0]);
        let want = [10.0, 0.0, 1.0];
        assert!((0..3).all(|i| (q[i] - want[i]).abs() < 1e-9), "{q:?}");
    }
}
