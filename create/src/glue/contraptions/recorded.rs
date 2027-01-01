//! A draw kept to be drawn again: `EntityRenderer::submit` has no host, so what a moving
//! structure's carried block entities draw (`BlockEntityRenderHelper.renderBlockEntities`, which
//! reads the level through each block entity's renderer) is recorded in a client hook that has one
//! and replayed in `submit`, as `EntityRenderer.extractRenderState` fills a render state that
//! `submit` draws from.
//!
//! [`Recorder`] is a [`BlockEntityDrawContext`] that appends each call to a [`Recording`] with its
//! arguments owned (a draw's borrowed sprite names are copied). Its reads answer from what it was
//! made with: the partial tick is 0, the clocks and the light are the ones given (`set_light`
//! changes the light), the view is the one it was given ([`Recorder::seen`]), and text is measured
//! through the host. `keep` does nothing here.

use super::draw::Under;
use crate::glue::pipelines::{Pose, face_uvs};
use crate::platform::{
    BlockEntityDrawContext, BlockEntityDrawRefusal, BlockState, ClientHost, CubeFace,
    FluidBoxOptions, FluidStack, GroupError, InstanceGroupRef, ItemDisplayContext, ItemStack,
    ModelError, ModelPart, ModelRef, PreparedItemRef, RenderTypeRef, SceneBlockEntity,
    TerrainMaterial, TerrainModelOptions, TerrainShade, TerrainUvShift, Text, TextFormError,
    WorldRenderView,
};

/// One face of a recorded box: the sprite and its UVs.
type Face = Option<(String, Option<[f32; 4]>)>;

/// A recorded [`TerrainUvShift`].
struct Shift {
    source: String,
    target: String,
    scale: [f32; 2],
    offset: [f32; 2],
}

/// A recorded [`TerrainModelOptions`].
struct Terrain {
    material: TerrainMaterial,
    shade: TerrainShade,
    uv_shift: Option<Shift>,
    uv_shrink_ratio: f32,
    tint: u32,
    color: u32,
}

/// A structure is recorded each tick, a few for each of its blocks: what only some have is boxed.
enum Command {
    Push,
    Pop,
    Translate([f32; 3]),
    RotateAbout {
        axis: [f32; 3],
        degrees: f32,
        pivot: [f32; 3],
    },
    Scale([f32; 3]),
    SetLight(u32),
    LevelLight,
    Unlit(bool),
    Quad {
        sprite: Box<str>,
        corners: [[f32; 3]; 4],
        uv: [f32; 4],
        tint: u32,
    },
    TexturedQuad {
        render_type: RenderTypeRef,
        corners: [[f32; 3]; 4],
        uv: [[f32; 2]; 4],
        tint: u32,
    },
    Cube {
        from: [f32; 3],
        to: [f32; 3],
        faces: Box<[Face; 6]>,
        tint: u32,
    },
    Block(BlockState),
    Item {
        stack: Box<ItemStack>,
        display: ItemDisplayContext,
        owner_yaw: Option<f32>,
        seed: i32,
        /// `item_tinted`'s colour.
        argb: Option<u32>,
    },
    Spin {
        axis: [f32; 3],
        pivot: [f32; 3],
        degrees_per_tick: f32,
        phase: f32,
    },
    Still,
    Model(ModelRef, u32),
    TerrainModel(ModelRef, Box<Terrain>),
    Text {
        text: Box<Text>,
        at: [f32; 2],
        color: u32,
        glowing: bool,
        outline: Option<u32>,
    },
    ModelPart {
        part: Box<ModelPart>,
        sprite: Box<str>,
        tint: u32,
    },
    InstanceGroup(InstanceGroupRef),
    PreparedItem(PreparedItemRef),
    FluidBox {
        stack: Box<FluidStack>,
        bounds: [f32; 6],
        options: FluidBoxOptions,
    },
    /// A block entity, and the turn it is under if it rides a structure.
    BlockEntity(Box<(SceneBlockEntity, Option<Under>)>),
}

/// What a draw appended, in order.
#[derive(Default)]
pub struct Recording(Vec<Command>);

impl Recording {
    /// Draws the recording again into `draw`, call for call.
    pub fn replay(&self, draw: &mut dyn BlockEntityDrawContext) {
        for command in &self.0 {
            match command {
                Command::Push => draw.push(),
                Command::Pop => draw.pop(),
                Command::Translate(by) => draw.translate(*by),
                Command::RotateAbout {
                    axis,
                    degrees,
                    pivot,
                } => draw.rotate_about(*axis, *degrees, *pivot),
                Command::Scale(by) => draw.scale(*by),
                Command::SetLight(light) => draw.set_light(*light),
                Command::LevelLight => draw.level_light(),
                Command::Unlit(on) => draw.unlit(*on),
                Command::Quad {
                    sprite,
                    corners,
                    uv,
                    tint,
                } => {
                    draw.quad(sprite, *corners, *uv, *tint);
                }
                Command::TexturedQuad {
                    render_type,
                    corners,
                    uv,
                    tint,
                } => {
                    draw.textured_quad(*render_type, *corners, *uv, *tint);
                }
                Command::Cube {
                    from,
                    to,
                    faces,
                    tint,
                } => {
                    let faces: [Option<CubeFace<'_>>; 6] = std::array::from_fn(|i| {
                        faces[i].as_ref().map(|(sprite, uv)| {
                            let face = CubeFace::new(sprite);
                            match uv {
                                Some(uv) => face.with_uv(*uv),
                                None => face,
                            }
                        })
                    });
                    draw.cube(*from, *to, faces, *tint);
                }
                Command::Block(state) => {
                    draw.block(*state);
                }
                Command::Item {
                    stack,
                    display,
                    owner_yaw,
                    seed,
                    argb,
                } => {
                    match argb {
                        Some(argb) => draw.item_tinted(stack, *display, *owner_yaw, *seed, *argb),
                        None => draw.item(stack, *display, *owner_yaw, *seed),
                    };
                }
                Command::Spin {
                    axis,
                    pivot,
                    degrees_per_tick,
                    phase,
                } => draw.spin(*axis, *pivot, *degrees_per_tick, *phase),
                Command::Still => draw.still(),
                Command::Model(model, tint) => {
                    let _ = draw.model(*model, *tint);
                }
                Command::TerrainModel(model, o) => {
                    let mut options = TerrainModelOptions::default()
                        .with_material(o.material)
                        .with_shade(o.shade)
                        .with_uv_shrink_ratio(o.uv_shrink_ratio)
                        .with_tint(o.tint)
                        .with_color(o.color);
                    if let Some(s) = &o.uv_shift {
                        options = options.with_uv_shift(TerrainUvShift::new(
                            &s.source, &s.target, s.scale, s.offset,
                        ));
                    }
                    let _ = draw.terrain_model(*model, options);
                }
                Command::Text {
                    text,
                    at,
                    color,
                    glowing,
                    outline,
                } => {
                    let _ = draw.text(text, *at, *color, *glowing, *outline);
                }
                Command::ModelPart { part, sprite, tint } => {
                    draw.model_part(part, sprite, *tint);
                }
                Command::InstanceGroup(group) => {
                    let _ = draw.instance_group(*group);
                }
                Command::PreparedItem(item) => {
                    let _ = draw.prepared_item(*item);
                }
                Command::FluidBox {
                    stack,
                    bounds,
                    options,
                } => draw.fluid_box(stack, *bounds, *options),
                Command::BlockEntity(ridden) => match &**ridden {
                    (entity, None) => {
                        let _ = draw.block_entity(entity);
                    }
                    (entity, Some(under)) => under.clone().play(draw, |draw| {
                        let _ = draw.block_entity(entity);
                    }),
                },
            }
        }
    }
}

/// What a [`Piece`] draws.
pub(crate) enum What {
    /// A block state's model.
    Block(BlockState),
    /// A standalone model, with its tint and the sprite drawn in place of its own.
    Model(ModelRef, u32, Option<Swapped>),
    Face(Face4),
}

/// A sprite drawn in place of a model's own ([`TerrainUvShift`]).
pub(crate) struct Swapped {
    pub(crate) source: String,
    pub(crate) target: String,
    pub(crate) scale: [f32; 2],
    pub(crate) offset: [f32; 2],
}

/// A textured face: its corners, and each one's part of the sprite.
pub(crate) struct Face4 {
    pub(crate) sprite: String,
    pub(crate) corners: [[f32; 3]; 4],
    pub(crate) uv: [[f32; 2]; 4],
    pub(crate) tint: u32,
    /// Neither shaded nor lit by the level.
    pub(crate) unlit: bool,
}

/// One thing a recorded structure draws, with its pose in the structure and the offset of the
/// block it is of.
pub(crate) struct Piece {
    pub(crate) of: [i32; 3],
    pub(crate) pose: Pose,
    pub(crate) what: What,
}

impl Recording {
    /// The models and faces of a structure's blocks (`draw_blocks`), as they are at its first
    /// frame. Items, fluids, text and block entities of other renderers are not among them.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut stack: Vec<(Pose, Option<Pose>)> = Vec::new();
        let (mut pose, mut before_spin) = (Pose::at([0.0; 3]), None);
        let (mut of, mut unlit) = ([0; 3], false);
        let wide = |v: &[f32; 3]| v.map(f64::from);
        for command in &self.0 {
            let what = match command {
                Command::Push => {
                    stack.push((pose, before_spin));
                    continue;
                }
                Command::Pop => {
                    (pose, before_spin) = stack.pop().unwrap_or((pose, before_spin));
                    continue;
                }
                Command::Translate(by) => {
                    pose = pose.translate(wide(by));
                    // Each block is drawn within a push of its own, moved to where it is.
                    if stack.len() == 1 {
                        of = by.map(|v| v.round() as i32);
                    }
                    continue;
                }
                Command::RotateAbout {
                    axis,
                    degrees,
                    pivot,
                } => {
                    pose = pose.rotate(wide(axis), f64::from(*degrees), wide(pivot));
                    continue;
                }
                Command::Scale(by) => {
                    pose = pose.scale(wide(by));
                    continue;
                }
                Command::Spin {
                    axis, pivot, phase, ..
                } => {
                    before_spin = Some(pose);
                    pose = pose.rotate(wide(axis), f64::from(*phase), wide(pivot));
                    continue;
                }
                Command::Still => {
                    pose = before_spin.take().unwrap_or(pose);
                    continue;
                }
                Command::Unlit(on) => {
                    unlit = *on;
                    continue;
                }
                Command::Quad {
                    sprite,
                    corners,
                    uv,
                    tint,
                } => What::Face(Face4 {
                    sprite: sprite.to_string(),
                    corners: *corners,
                    uv: face_uvs(*uv, 0),
                    tint: *tint,
                    unlit,
                }),
                Command::Block(state) => What::Block(*state),
                Command::Model(model, tint) => What::Model(*model, *tint, None),
                Command::TerrainModel(model, o) => {
                    let swapped = o.uv_shift.as_ref().map(|s| Swapped {
                        source: s.source.clone(),
                        target: s.target.clone(),
                        scale: s.scale,
                        offset: s.offset,
                    });
                    What::Model(*model, o.tint, swapped)
                }
                _ => continue,
            };
            out.push(Piece { of, pose, what });
        }
        out
    }
}

/// A [`BlockEntityDrawContext`] that records what is drawn into it.
pub struct Recorder<'a> {
    host: &'a dyn ClientHost,
    game_time: i64,
    partial: f32,
    animation_time: f64,
    light: u32,
    view: Option<WorldRenderView<'a>>,
    commands: Vec<Command>,
}

impl<'a> Recorder<'a> {
    /// A recorder whose clocks read `game_time` and `animation_time` and whose light starts at
    /// `light`; `host` measures text.
    pub fn new(host: &'a dyn ClientHost, light: u32, game_time: i64, animation_time: f64) -> Self {
        Recorder {
            host,
            game_time,
            partial: 0.0,
            animation_time,
            light,
            view: None,
            commands: Vec::new(),
        }
    }

    /// Its `view` answers `view`.
    pub fn seen(self, view: WorldRenderView<'a>) -> Self {
        Recorder {
            view: Some(view),
            ..self
        }
    }

    /// A frame `partial` of a tick past its game time.
    #[cfg(test)]
    pub(super) fn past(self, partial: f32) -> Self {
        Recorder { partial, ..self }
    }

    pub fn finish(self) -> Recording {
        Recording(self.commands)
    }
}

impl BlockEntityDrawContext for Recorder<'_> {
    fn push(&mut self) {
        self.commands.push(Command::Push);
    }
    fn pop(&mut self) {
        self.commands.push(Command::Pop);
    }
    fn translate(&mut self, by: [f32; 3]) {
        self.commands.push(Command::Translate(by));
    }
    fn rotate_about(&mut self, axis: [f32; 3], degrees: f32, pivot: [f32; 3]) {
        self.commands.push(Command::RotateAbout {
            axis,
            degrees,
            pivot,
        });
    }
    fn scale(&mut self, by: [f32; 3]) {
        self.commands.push(Command::Scale(by));
    }
    fn keep(&mut self) {}
    fn view(&self) -> &WorldRenderView<'_> {
        self.view
            .as_ref()
            .expect("a structure is recorded with the frame's view")
    }
    fn partial(&self) -> f32 {
        self.partial
    }
    fn game_time(&self) -> i64 {
        self.game_time
    }
    fn animation_time(&self) -> f64 {
        self.animation_time
    }
    fn light(&self) -> u32 {
        self.light
    }
    fn set_light(&mut self, light: u32) {
        self.light = light;
        self.commands.push(Command::SetLight(light));
    }
    fn level_light(&mut self) {
        self.commands.push(Command::LevelLight);
    }
    fn unlit(&mut self, on: bool) {
        self.commands.push(Command::Unlit(on));
    }
    fn quad(&mut self, sprite: &str, corners: [[f32; 3]; 4], uv: [f32; 4], tint: u32) -> bool {
        self.commands.push(Command::Quad {
            sprite: sprite.into(),
            corners,
            uv,
            tint,
        });
        true
    }
    fn textured_quad(
        &mut self,
        render_type: RenderTypeRef,
        corners: [[f32; 3]; 4],
        uv: [[f32; 2]; 4],
        tint: u32,
    ) -> bool {
        self.commands.push(Command::TexturedQuad {
            render_type,
            corners,
            uv,
            tint,
        });
        true
    }
    fn cube(
        &mut self,
        from: [f32; 3],
        to: [f32; 3],
        faces: [Option<CubeFace<'_>>; 6],
        tint: u32,
    ) -> bool {
        let faces = std::array::from_fn(|i| faces[i].map(|f| (f.sprite.to_owned(), f.uv)));
        self.commands.push(Command::Cube {
            from,
            to,
            faces: Box::new(faces),
            tint,
        });
        true
    }
    fn block(&mut self, state: BlockState) -> bool {
        self.commands.push(Command::Block(state));
        true
    }
    fn item(
        &mut self,
        stack: &ItemStack,
        display: ItemDisplayContext,
        owner_yaw: Option<f32>,
        seed: i32,
    ) -> bool {
        self.commands.push(Command::Item {
            stack: Box::new(stack.clone()),
            display,
            owner_yaw,
            seed,
            argb: None,
        });
        true
    }
    fn item_tinted(
        &mut self,
        stack: &ItemStack,
        display: ItemDisplayContext,
        owner_yaw: Option<f32>,
        seed: i32,
        argb: u32,
    ) -> bool {
        self.commands.push(Command::Item {
            stack: Box::new(stack.clone()),
            display,
            owner_yaw,
            seed,
            argb: Some(argb),
        });
        true
    }
    fn spin(&mut self, axis: [f32; 3], pivot: [f32; 3], degrees_per_tick: f32, phase: f32) {
        self.commands.push(Command::Spin {
            axis,
            pivot,
            degrees_per_tick,
            phase,
        });
    }
    fn still(&mut self) {
        self.commands.push(Command::Still);
    }
    fn model(&mut self, model: ModelRef, tint: u32) -> Result<(), ModelError> {
        self.commands.push(Command::Model(model, tint));
        Ok(())
    }
    fn terrain_model(
        &mut self,
        model: ModelRef,
        options: TerrainModelOptions<'_>,
    ) -> Result<(), ModelError> {
        self.commands.push(Command::TerrainModel(
            model,
            Box::new(Terrain {
                material: options.material,
                shade: options.shade,
                uv_shift: options.uv_shift.map(|s| Shift {
                    source: s.source_sprite.to_owned(),
                    target: s.target_sprite.to_owned(),
                    scale: s.scale,
                    offset: s.offset,
                }),
                uv_shrink_ratio: options.uv_shrink_ratio,
                tint: options.tint,
                color: options.color,
            }),
        ));
        Ok(())
    }
    fn text(
        &mut self,
        text: &Text,
        at: [f32; 2],
        color: u32,
        glowing: bool,
        outline: Option<u32>,
    ) -> Result<f32, TextFormError> {
        self.commands.push(Command::Text {
            text: Box::new(text.clone()),
            at,
            color,
            glowing,
            outline,
        });
        Ok(self.text_width(text))
    }
    fn text_width(&self, text: &Text) -> f32 {
        self.host.text_width(text) as f32
    }
    fn model_part(&mut self, part: &ModelPart, sprite: &str, tint: u32) -> bool {
        self.commands.push(Command::ModelPart {
            part: Box::new(part.clone()),
            sprite: sprite.into(),
            tint,
        });
        true
    }
    fn instance_group(&mut self, group: InstanceGroupRef) -> Result<(), GroupError> {
        self.commands.push(Command::InstanceGroup(group));
        Ok(())
    }
    fn prepared_item(&mut self, item: PreparedItemRef) -> Result<(), ModelError> {
        self.commands.push(Command::PreparedItem(item));
        Ok(())
    }
    fn fluid_box(&mut self, stack: &FluidStack, bounds: [f32; 6], options: FluidBoxOptions) {
        self.commands.push(Command::FluidBox {
            stack: Box::new(stack.clone()),
            bounds,
            options,
        });
    }
    fn block_entity(&mut self, entity: &SceneBlockEntity) -> Result<(), BlockEntityDrawRefusal> {
        self.commands.push(Command::BlockEntity(Box::new((
            entity.clone(),
            Under::now(),
        ))));
        Ok(())
    }
}

#[cfg(test)]
impl Command {
    /// The command and its plain arguments, for comparing recordings.
    fn describe(&self) -> String {
        match self {
            Command::Push => "push".into(),
            Command::Pop => "pop".into(),
            Command::Translate(by) => format!("translate {by:?}"),
            Command::RotateAbout {
                axis,
                degrees,
                pivot,
            } => format!("rotate {axis:?} {degrees} {pivot:?}"),
            Command::Scale(by) => format!("scale {by:?}"),
            Command::SetLight(light) => format!("light {light:#x}"),
            Command::LevelLight => "level_light".into(),
            Command::Unlit(on) => format!("unlit {on}"),
            Command::Quad {
                sprite, uv, tint, ..
            } => format!("quad {sprite} {uv:?} {tint:#x}"),
            Command::Cube {
                from,
                to,
                faces,
                tint,
            } => format!("cube {from:?} {to:?} {faces:?} {tint:#x}"),
            Command::Spin {
                axis,
                pivot,
                degrees_per_tick,
                phase,
            } => format!("spin {axis:?} {pivot:?} {degrees_per_tick} {phase}"),
            Command::Still => "still".into(),
            Command::Item {
                argb: Some(argb), ..
            } => format!("item {argb:#x}"),
            _ => "other".into(),
        }
    }
}

const _: () = assert!(size_of::<Command>() <= 104);

#[cfg(test)]
impl Recording {
    /// Each command and its plain arguments, for comparing recordings.
    pub(crate) fn lines(&self) -> Vec<String> {
        self.0.iter().map(Command::describe).collect()
    }

    /// Whether each of its block entities rides a structure.
    pub(super) fn riders(&self) -> Vec<bool> {
        let rides = |c: &Command| match c {
            Command::BlockEntity(ridden) => Some(ridden.1.is_some()),
            _ => None,
        };
        self.0.iter().filter_map(rides).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::FakeHost;

    #[test]
    fn a_recording_replays_into_a_second_recorder_call_for_call() {
        let host = FakeHost::new();
        let mut first = Recorder::new(&host, 0xF0F0, 100, 12.5);
        first.push();
        first.translate([1.0, 2.0, 3.0]);
        first.rotate_about([0.0, 1.0, 0.0], 90.0, [0.5; 3]);
        first.scale([2.0, 2.0, 2.0]);
        first.set_light(0x1020);
        first.level_light();
        first.unlit(true);
        first.quad(
            "create:block/casing",
            [[0.0; 3], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
            [0.0, 0.0, 16.0, 16.0],
            0xFFFFFF,
        );
        {
            // The sprite names die before the replay: the recording owns copies.
            let top = String::from("create:block/top");
            let side = String::from("create:block/side");
            first.cube(
                [0.0; 3],
                [16.0; 3],
                [
                    Some(CubeFace::new(&top).with_uv([0.0, 0.0, 8.0, 8.0])),
                    None,
                    Some(CubeFace::new(&side)),
                    None,
                    None,
                    None,
                ],
                0x00FF00,
            );
        }
        first.spin([1.0, 0.0, 0.0], [0.5; 3], 3.0, 45.0);
        first.still();
        first.pop();
        let first = first.finish();

        let mut second = Recorder::new(&host, 0, 0, 0.0);
        first.replay(&mut second);
        let second = second.finish();

        let expected = [
            "push",
            "translate [1.0, 2.0, 3.0]",
            "rotate [0.0, 1.0, 0.0] 90 [0.5, 0.5, 0.5]",
            "scale [2.0, 2.0, 2.0]",
            "light 0x1020",
            "level_light",
            "unlit true",
            "quad create:block/casing [0.0, 0.0, 16.0, 16.0] 0xffffff",
            "cube [0.0, 0.0, 0.0] [16.0, 16.0, 16.0] [Some((\"create:block/top\", Some([0.0, 0.0, 8.0, 8.0]))), None, Some((\"create:block/side\", None)), None, None, None] 0xff00",
            "spin [1.0, 0.0, 0.0] [0.5, 0.5, 0.5] 3 45",
            "still",
            "pop",
        ];
        assert_eq!(first.lines(), expected);
        assert_eq!(second.lines(), expected);
    }

    #[test]
    fn a_structure_s_recording_comes_apart_into_placed_faces() {
        let host = FakeHost::new();
        let mut draw = Recorder::new(&host, 0, 0, 0.0);
        let corners = [[0.0; 3], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        for at in [[2.0, 0.0, 0.0], [0.0, 3.0, 0.0]] {
            draw.push();
            draw.translate(at);
            draw.push();
            draw.translate([0.5, 0.0, 0.0]);
            draw.spin([0.0, 1.0, 0.0], [0.0; 3], 3.0, 90.0);
            draw.quad("create:block/a", corners, [0.0, 0.0, 16.0, 8.0], 0xFF_FFFF);
            draw.still();
            draw.unlit(true);
            draw.quad("create:block/b", corners, [0.0, 0.0, 16.0, 16.0], 0xFF);
            draw.unlit(false);
            draw.pop();
            draw.pop();
        }
        let pieces = draw.finish().pieces();
        let of: Vec<_> = pieces.iter().map(|p| p.of).collect();
        assert_eq!(of, [[2, 0, 0], [2, 0, 0], [0, 3, 0], [0, 3, 0]]);
        let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        // Turned with the spin's phase, then not.
        assert!(near(
            pieces[0].pose.apply([1.0, 0.0, 0.0]),
            [2.5, 0.0, -1.0]
        ));
        assert!(near(pieces[1].pose.apply([1.0, 0.0, 0.0]), [3.5, 0.0, 0.0]));
        assert!(near(pieces[3].pose.apply([0.0; 3]), [0.5, 3.0, 0.0]));
        let What::Face(face) = &pieces[0].what else {
            panic!("a face");
        };
        assert_eq!(face.uv[2], [1.0, 0.5]);
        assert!(!face.unlit);
        assert!(matches!(&pieces[1].what, What::Face(f) if f.unlit && f.tint == 0xFF));
    }

    #[test]
    fn a_recorder_answers_its_reads_from_what_it_was_made_with() {
        let host = FakeHost::new();
        let mut recorder = Recorder::new(&host, 0xF0F0, 4_800, 12.5);
        assert_eq!(recorder.partial(), 0.0);
        assert_eq!(recorder.game_time(), 4_800);
        assert_eq!(recorder.animation_time(), 12.5);
        assert_eq!(recorder.light(), 0xF0F0);
        recorder.set_light(0x30);
        assert_eq!(recorder.light(), 0x30);
        recorder.keep();
        assert_eq!(recorder.finish().0.len(), 1);
    }
}
