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
        sprite: String,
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
        faces: [Face; 6],
        tint: u32,
    },
    Block(BlockState),
    Item {
        stack: ItemStack,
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
    TerrainModel(ModelRef, Terrain),
    Text {
        text: Text,
        at: [f32; 2],
        color: u32,
        glowing: bool,
        outline: Option<u32>,
    },
    ModelPart {
        part: ModelPart,
        sprite: String,
        tint: u32,
    },
    InstanceGroup(InstanceGroupRef),
    PreparedItem(PreparedItemRef),
    FluidBox {
        stack: FluidStack,
        bounds: [f32; 6],
        options: FluidBoxOptions,
    },
    BlockEntity(SceneBlockEntity),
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
                Command::BlockEntity(entity) => {
                    let _ = draw.block_entity(entity);
                }
            }
        }
    }
}

/// A [`BlockEntityDrawContext`] that records what is drawn into it.
pub struct Recorder<'a> {
    host: &'a dyn ClientHost,
    game_time: i64,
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
        0.0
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
            sprite: sprite.to_owned(),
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
            faces,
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
            stack: stack.clone(),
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
            stack: stack.clone(),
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
            Terrain {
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
            },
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
            text: text.clone(),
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
            part: part.clone(),
            sprite: sprite.to_owned(),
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
            stack: stack.clone(),
            bounds,
            options,
        });
    }
    fn block_entity(&mut self, entity: &SceneBlockEntity) -> Result<(), BlockEntityDrawRefusal> {
        self.commands.push(Command::BlockEntity(entity.clone()));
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

#[cfg(test)]
impl Recording {
    /// Each command and its plain arguments, for comparing recordings.
    pub(crate) fn lines(&self) -> Vec<String> {
        self.0.iter().map(Command::describe).collect()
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
