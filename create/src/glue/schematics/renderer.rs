//! The deployed schematic's blocks (`SchematicRenderer` and `SchematicHandler.setupRenderer`):
//! loads the schematic's `.nbt` file on the client and builds its unmirrored, front-back mirrored
//! and left-right mirrored placements (`Mirror::None`, `Mirror::FrontBack`, `Mirror::LeftRight`).
//!
//! Each block is drawn as a moving structure's are at rest (`contraptions::draw::draw_blocks`: its
//! model joined to its neighbours', its shafts and cogs, a belt, a pipe's arms, a copycat's
//! material), recorded once for each placement and resource load. What was recorded is drawn under
//! `SchematicTransformation`: models as instances, joined, swapped and cut-out faces through
//! `pipelines::faces`, each with the world's light at its block and without the faces that a
//! solid block of the schematic hides. Items, fluids, text and other block entities' renderers
//! have no draw in the world (`API_GAPS.md`).

use super::sheets::Sheets;
use super::transform::Placing;
use crate::glue::contraptions::draw::{GHOST, Lighting, draw_blocks, drawn_blocks, forget_carried};
use crate::glue::contraptions::recorded::{Face4, Piece, Recorder, Recording, Swapped, What};
use crate::glue::names::Named as _;
use crate::glue::pipelines::{
    self, FACE_COLOUR, FACE_FRAME, FACE_LIGHT, FACE_SPRITE, FACE_VERTEX, Pose,
};
use crate::platform::{
    BakedQuad, BlockState, ClientHost, Compound, Direction, DrawBindings, HostBlockStates,
    LightCoords, MeshBufferInit, MeshDescriptor, MeshDraw, MeshRef, ModelInstance, ModelRef,
    Overlay, PipelineDrawError, SubmitCustomGeometryEvent, Tag, TextureSource, WorldRenderView,
};
use create_engine::Block;
use create_engine::belt::CASING_SPRITE;
use create_engine::schematic::{self as sch, Mirror, Rotation, Structure};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// A copy of a model: the block it is of, its pose in the schematic and its culled faces.
struct Copy {
    of: [i32; 3],
    pose: Pose,
    hidden: u8,
    /// Its block's own light, `0..=15`.
    emission: u8,
    /// Where in [`Looks::lit`] its light is.
    lit: u32,
}

/// How a face looks, but for its place and its sprite.
struct FaceLook {
    tint: [u8; 3],
    shaded: bool,
    /// The way it looks in the schematic.
    normal: [f32; 3],
    /// Where in [`Looks::lit`] its light is, [`UNLIT`] for one that shines.
    lit: u32,
}

const UNLIT: u32 = u32::MAX;

/// All faces of one sprite.
struct Sheaf {
    sprite: String,
    faces: Vec<FaceLook>,
    kept: Kept,
}

/// Vertices in the schematic's own space and the colour of each, on the graphics card, or here when
/// it takes no mesh of them.
enum Kept {
    Mesh(MeshRef),
    Loose(Vec<u8>, Vec<u8>),
}

/// What a variant draws, by model and by sprite.
#[derive(Default)]
struct Looks {
    models: Vec<(ModelRef, u32, Vec<Copy>)>,
    faces: Vec<Sheaf>,
    /// The blocks that light is asked for, each with its own light.
    lit: Vec<([i32; 3], u8)>,
    /// The light at each of them, and the turn, that the faces are coloured for.
    coloured: (Vec<LightCoords>, [[f32; 3]; 3]),
}

/// A block of a schematic where its variant has it.
struct Placed {
    at: [i32; 3],
    state: BlockState,
    entity: Compound,
}

/// One of `SchematicHandler`'s three prebuilt views (`None`, `FrontBack`, `LeftRight`).
struct Variant {
    blocks: Vec<Placed>,
    solid: HashSet<[i32; 3]>,
    /// Worked out as it is first drawn, and again after a resource reload.
    looks: Option<Looks>,
    standing: Option<Standing>,
}

/// How long a ghost that stays put is drawn with the light it was given, in ticks.
const LIGHT_LASTS: i64 = 10;

/// Where a variant stands, kept while it stays there.
struct Standing {
    frame: Pose,
    since: i64,
    models: Vec<(ModelRef, Vec<ModelInstance>)>,
}

thread_local! {
    /// The meshes of ghosts put away, to be given back.
    static GONE: RefCell<Vec<MeshRef>> = const { RefCell::new(Vec::new()) };
}

/// Gives back the meshes of ghosts put away. One the world or the resources took along is refused.
pub(super) fn release_gone(host: &dyn ClientHost) {
    for mesh in GONE.with_borrow_mut(std::mem::take) {
        let _ = mesh.release(host);
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Kept::Mesh(mesh) = self {
            GONE.with_borrow_mut(|gone| gone.push(*mesh));
        }
    }
}

impl Sheaf {
    fn new(host: &dyn ClientHost, sprite: String, vertices: Vec<u8>, faces: Vec<FaceLook>) -> Self {
        let colours = vec![0; faces.len() * 4 * FACE_COLOUR];
        let buffers = [
            MeshBufferInit::from_bytes(FACE_VERTEX as u32, &vertices),
            MeshBufferInit::from_bytes(FACE_COLOUR as u32, &colours),
        ];
        let kept = match host.create_mesh(&MeshDescriptor::new(&buffers)) {
            Ok(mesh) => Kept::Mesh(mesh),
            Err(_) => Kept::Loose(vertices, colours),
        };
        Sheaf {
            sprite,
            faces,
            kept,
        }
    }

    fn colour(&mut self, host: &dyn ClientHost, lights: &[LightCoords], turn: &[[f32; 3]; 3]) {
        let mut bytes = Vec::with_capacity(self.faces.len() * 4 * FACE_COLOUR);
        for f in &self.faces {
            bytes.extend([f.colour(lights, turn); 4].iter().flatten());
        }
        match &mut self.kept {
            // Refused by one that is gone, which the draw finds out.
            Kept::Mesh(mesh) => _ = mesh.write_vertices(host, 1, 0, &bytes),
            Kept::Loose(_, colours) => *colours = bytes,
        }
    }
}

impl FaceLook {
    /// Its tint shaded as a block's side is when `turn` turns it, and its light where the shader
    /// reads it.
    fn colour(&self, lights: &[LightCoords], turn: &[[f32; 3]; 3]) -> [u8; 4] {
        let light = match lights.get(self.lit as usize) {
            Some(light) => light.sky << 4 | light.block,
            None => 0xFF,
        };
        let shade = if self.shaded {
            let n = turn.map(|row| (0..3).map(|i| row[i] * self.normal[i]).sum());
            shade(n)
        } else {
            1.0
        };
        let [r, g, b] = self.tint.map(|c| (f32::from(c) * shade).round() as u8);
        [r, g, b, light]
    }
}

impl Standing {
    fn new(
        host: &dyn ClientHost,
        looks: &mut Looks,
        frame: Pose,
        since: i64,
        before: Option<Standing>,
    ) -> Self {
        // `SchematicLevel.getBrightness`: a ghost asks the world for no light.
        let lights = vec![LightCoords::FULL_BRIGHT; looks.lit.len()];
        let coloured = (lights, normal_turn(&frame));
        if looks.coloured != coloured {
            for sheaf in &mut looks.faces {
                sheaf.colour(host, &coloured.0, &coloured.1);
            }
            looks.coloured = coloured;
        } else if let Some(before) = before
            && before.frame == frame
        {
            return Standing { since, ..before };
        }
        let models = looks.models.iter().map(|(model, tint, copies)| {
            let copies = copies.iter().map(|c| {
                let (at, turned) = frame.then(&c.pose).parts();
                let light = looks.coloured.0[c.lit as usize];
                ModelInstance::new(at, turned, *tint, light, Overlay::NONE)
                    .with_hidden_faces(c.hidden)
            });
            (*model, copies.collect())
        });
        Standing {
            frame,
            since,
            models: models.collect(),
        }
    }

    fn holds(&self, frame: Pose, now: i64) -> bool {
        self.frame == frame && (self.since..self.since + LIGHT_LASTS).contains(&now)
    }
}

impl Variant {
    fn build(host: &dyn ClientHost, structure: &Structure, mirror: Mirror) -> Self {
        let offset = mirror_offset(structure.size, mirror);
        let facts = host.block_states();
        let states: Vec<Option<(BlockState, bool)>> = structure
            .palette
            .iter()
            .map(|entry| {
                let (name, props) = entry.transformed(mirror, Rotation::None).into_parts();
                let state =
                    resolve_client_state(host, &name, &props).filter(|s| !is_air(host, *s))?;
                Some((state, facts.is_solid_render(state) == Some(true)))
            })
            .collect();
        let level = host.level(host.dimension());
        let mut solid = HashSet::new();
        let mut blocks = Vec::with_capacity(structure.blocks.len());
        for b in &structure.blocks {
            let Some(&Some((state, full))) = states.get(b.state) else {
                continue;
            };
            let t = sch::transform(b.pos, mirror, Rotation::None, [0; 3]);
            let at = [t[0] + offset[0], t[1] + offset[1], t[2] + offset[2]];
            if full {
                solid.insert(at);
            }
            let entity = (|| {
                let (block, _) = crate::glue::client_state(host, state)?;
                let data = b.nbt.clone()?;
                let turn = (mirror, Rotation::None);
                Some(super::saved_data::shown(host, level?, block, turn, data))
            })();
            blocks.push(Placed {
                at,
                state,
                entity: entity.unwrap_or_default(),
            });
        }
        Self {
            blocks,
            solid,
            looks: None,
            standing: None,
        }
    }

    /// The blocks as a moving structure tells its clients of them (`draw::blocks_tags`).
    fn tags(&self, host: &dyn ClientHost) -> Compound {
        let text = |b: &Placed| host.block_state_string(b.state).unwrap_or_default();
        let told = |b: &Placed| {
            let mut c = b.entity.clone();
            if !c.is_empty() {
                let carried = Tag::Compound(b.entity.clone());
                c.insert(
                    crate::glue::contraptions::actors::SHOWN_CARRIED.into(),
                    carried,
                );
            }
            Tag::Compound(c)
        };
        let all = &self.blocks;
        let texts = all.iter().map(|b| Tag::String(text(b).as_str().into()));
        Compound::from([
            (
                "Blocks".into(),
                Tag::IntArray(all.iter().flat_map(|b| b.at).collect()),
            ),
            ("States".into(), Tag::List(texts.collect())),
            ("Entities".into(), Tag::List(all.iter().map(told).collect())),
        ])
    }

    /// Its blocks as [`draw_blocks`] draws them.
    fn recorded(&self, host: &dyn ClientHost, view: &WorldRenderView<'_>) -> Recording {
        let drawn = drawn_blocks(host, &self.tags(host), "");
        let mut recorder = Recorder::new(host, 0, view.game_time, 0.0).seen(*view);
        draw_blocks(
            host,
            &mut recorder,
            GHOST,
            &drawn,
            None,
            Lighting::Host(None),
        );
        forget_carried(GHOST, &drawn);
        recorder.finish()
    }

    fn looks(&self, host: &dyn ClientHost, view: &WorldRenderView<'_>) -> Looks {
        let facts = host.block_states();
        let states: HashMap<[i32; 3], (BlockState, u8, bool)> = self
            .blocks
            .iter()
            .map(|b| {
                let emission = facts.light_emission(b.state).unwrap_or(0).min(15);
                let track = crate::glue::client_state(host, b.state)
                    .is_some_and(|(block, _)| block == Block::Track);
                (b.at, (b.state, emission, track))
            })
            .collect();
        let mut out = Sorted::new(host, &self.solid, view.camera.position);
        for piece in self.recorded(host, view).pieces() {
            let Some(&(state, emission, track)) = states.get(&piece.of) else {
                continue;
            };
            match piece.what {
                What::Block(part) if track && part != state => out.curve(part, piece.pose),
                _ => out.add(piece, state, emission),
            }
        }
        out.finish()
    }
}

/// How a block state is drawn: instances of its model lose the holes of a cut-out sprite
/// (`API_GAPS.md`), so one with such a sprite is drawn face by face.
#[derive(Clone, Copy)]
enum Look {
    Model(ModelRef),
    Faces,
}

/// A face of a block state's model.
struct Quad {
    face: Face4,
    shaded: bool,
    emission: u8,
}

/// Sorts what was recorded by model and sprite.
struct Sorted<'a> {
    host: &'a dyn ClientHost,
    solid: &'a HashSet<[i32; 3]>,
    looks: Looks,
    of_state: HashMap<BlockState, Look>,
    /// Where tints are asked for: a ghost moves, and has no biome of its own.
    eye: [i32; 3],
    models: HashMap<(ModelRef, u32), usize>,
    /// The vertices and the looks of each sprite's faces.
    faces: Vec<(String, Vec<u8>, Vec<FaceLook>)>,
    sprites: HashMap<String, usize>,
    quads: HashMap<BlockState, Rc<[Quad]>>,
    lit: HashMap<([i32; 3], u8), u32>,
}

impl<'a> Sorted<'a> {
    fn new(host: &'a dyn ClientHost, solid: &'a HashSet<[i32; 3]>, eye: [f64; 3]) -> Self {
        Sorted {
            eye: eye.map(|v| v.floor() as i32),
            host,
            solid,
            looks: Looks::default(),
            of_state: HashMap::new(),
            models: HashMap::new(),
            faces: Vec::new(),
            sprites: HashMap::new(),
            quads: HashMap::new(),
            lit: HashMap::new(),
        }
    }

    fn add(&mut self, piece: Piece, state: BlockState, emission: u8) {
        let Piece { of, pose, what } = piece;
        let place = Pose::at(of.map(f64::from));
        let mut copy = Copy {
            of,
            pose,
            hidden: 0,
            emission,
            lit: self.lit(of, emission),
        };
        match what {
            What::Block(drawn) => {
                if pose == place && drawn == state {
                    copy.hidden = hidden_face_mask(of, self.solid);
                }
                let assets = self.host.render_assets();
                let look = match self.of_state.get(&drawn) {
                    Some(look) => *look,
                    None if self.cut_out(drawn) => Look::Faces,
                    None => assets
                        .block_state_model(drawn)
                        .map_or(Look::Faces, Look::Model),
                };
                self.of_state.insert(drawn, look);
                match look {
                    Look::Model(model) => self.copy(model, 0xFFFF_FFFF, copy),
                    Look::Faces => _ = self.faces(drawn, pose, None, &copy),
                }
            }
            What::Model(model, tint, swapped) => {
                let faces = swapped.is_some_and(|s| {
                    if s.source == CASING_SPRITE {
                        // The casing as the belt's own state has it, turned.
                        return self.faces(state, place, Some(&s), &copy);
                    }
                    let half = crate::glue::logistics::client::belt_half(model);
                    half.is_some_and(|half| self.faces(half, pose, Some(&s), &copy))
                });
                if !faces {
                    self.copy(model, 0xFF00_0000 | tint, copy);
                }
            }
            What::Face(f) => self.face(&f, true, &copy),
        }
    }

    /// A piece of a track's curve, lit where it lies. They are many: all go by their faces, which
    /// are kept on the graphics card.
    fn curve(&mut self, part: BlockState, pose: Pose) {
        let of = pose.parts().0.map(|v| v.floor() as i32);
        let copy = Copy {
            of,
            pose,
            hidden: 0,
            emission: 0,
            lit: self.lit(of, 0),
        };
        self.faces(part, pose, None, &copy);
    }

    fn lit(&mut self, of: [i32; 3], emission: u8) -> u32 {
        let all = &mut self.looks.lit;
        *self.lit.entry((of, emission)).or_insert_with(|| {
            all.push((of, emission));
            all.len() as u32 - 1
        })
    }

    fn copy(&mut self, model: ModelRef, tint: u32, copy: Copy) {
        let models = &mut self.looks.models;
        let at = *self.models.entry((model, tint)).or_insert_with(|| {
            models.push((model, tint, Vec::new()));
            models.len() - 1
        });
        models[at].2.push(copy);
    }

    /// Whether a sprite of `state`'s model has holes.
    fn cut_out(&self, state: BlockState) -> bool {
        let assets = self.host.render_assets();
        let Ok(keys) = assets.block_state_models(state) else {
            return false;
        };
        let models = || keys.iter().filter_map(|k| assets.baked_model(k).ok());
        let names: HashSet<&str> = models().flat_map(|m| m.quads().map(|q| q.sprite)).collect();
        let names: Vec<&str> = names.into_iter().collect();
        let sprites = self.host.texture_sprites(&names);
        sprites.into_iter().flatten().any(|s| s.cutout)
    }

    /// The faces of `state`'s model.
    fn quads(&mut self, state: BlockState) -> Rc<[Quad]> {
        if let Some(quads) = self.quads.get(&state) {
            return quads.clone();
        }
        let assets = self.host.render_assets();
        let keys = assets.block_state_models(state).ok();
        let models =
            (keys.iter().flat_map(|k| k.iter())).filter_map(|k| assets.baked_model(k).ok());
        let quads: Vec<_> = models.flat_map(|m| m.quads()).collect();
        let quads: Rc<[Quad]> = textured(&quads).map(|q| self.quad(state, q)).collect();
        self.quads.insert(state, quads.clone());
        quads
    }

    fn quad(&self, state: BlockState, q: &BakedQuad<'_>) -> Quad {
        let tint = q
            .baked_argb
            .or_else(|| self.host.block_tint_color(state, q.tint_index, self.eye));
        Quad {
            face: Face4 {
                sprite: q.sprite.to_owned(),
                corners: *q.positions,
                uv: *q.uvs,
                tint: tint.unwrap_or(0xFF_FFFF),
                unlit: false,
            },
            shaded: q.shade,
            emission: q.light_emission,
        }
    }

    /// The faces of `state`'s model under `pose`, with a sprite `swapped` if one is. False when
    /// it has none.
    fn faces(
        &mut self,
        state: BlockState,
        pose: Pose,
        swapped: Option<&Swapped>,
        copy: &Copy,
    ) -> bool {
        let quads = self.quads(state);
        for q in quads.iter() {
            let emission = copy.emission.max(q.emission);
            let copy = Copy {
                pose,
                emission,
                lit: self.lit(copy.of, emission),
                ..*copy
            };
            match swapped.filter(|s| s.source == q.face.sprite) {
                Some(s) => {
                    let face = Face4 {
                        sprite: s.target.clone(),
                        uv: (q.face.uv).map(|uv| [0, 1].map(|i| uv[i] * s.scale[i] + s.offset[i])),
                        corners: q.face.corners,
                        tint: q.face.tint,
                        unlit: false,
                    };
                    self.face(&face, q.shaded, &copy);
                }
                None => self.face(&q.face, q.shaded, &copy),
            }
        }
        !quads.is_empty()
    }

    fn face(&mut self, f: &Face4, shaded: bool, copy: &Copy) {
        let corners = f.corners.map(|c| copy.pose.apply(c.map(f64::from)));
        if on_solid(&corners, copy.of, self.solid) {
            return;
        }
        let at = match self.sprites.get(&f.sprite) {
            Some(at) => *at,
            None => {
                self.faces.push((f.sprite.clone(), Vec::new(), Vec::new()));
                (self.sprites).insert(f.sprite.clone(), self.faces.len() - 1);
                self.faces.len() - 1
            }
        };
        let (_, vertices, faces) = &mut self.faces[at];
        put_face(vertices, f, &corners);
        let [_, r, g, b] = f.tint.to_be_bytes();
        faces.push(FaceLook {
            tint: [r, g, b],
            shaded: shaded && !f.unlit,
            normal: normal(&corners),
            lit: if f.unlit { UNLIT } else { copy.lit },
        });
    }

    fn finish(self) -> Looks {
        let host = self.host;
        let faces = self.faces.into_iter();
        Looks {
            faces: faces.map(|(s, v, f)| Sheaf::new(host, s, v, f)).collect(),
            ..self.looks
        }
    }
}

/// The three prebuilt variants of the deployed schematic (`renderers[0..3]` in `SchematicHandler`).
pub(super) struct Preview {
    structure: Structure,
    /// `[None, FrontBack, LeftRight]`, each made as it is first shown.
    variants: [Option<Variant>; 3],
}

impl Preview {
    /// Load the held schematic's file.
    pub(super) fn load(host: &dyn ClientHost, owner: Option<&str>, file: &str) -> Option<Self> {
        let structure = super::body::preview_structure(host, owner, file)?;
        (structure.size != [0; 3]).then_some(Self {
            structure,
            variants: [None, None, None],
        })
    }

    /// The sprites its faces show.
    pub(super) fn sprites(&self) -> HashSet<&str> {
        let looks = (self.variants.iter().flatten()).filter_map(|v| v.looks.as_ref());
        looks
            .flat_map(|l| l.faces.iter().map(|f| f.sprite.as_str()))
            .collect()
    }

    pub(super) fn clear_models(&mut self) {
        for v in self.variants.iter_mut().flatten() {
            v.looks = None;
            v.standing = None;
        }
    }

    /// `SchematicHandler.render` + `SchematicRenderer.render`: pick the active mirror variant and
    /// submit all it draws under `placing`.
    pub(super) fn render(
        &mut self,
        host: &dyn ClientHost,
        event: &mut SubmitCustomGeometryEvent<'_>,
        placing: &Placing,
        sheets: &Sheets,
    ) {
        let pt = event.view.partial_tick;
        let (fb, lr) = placing.scales(pt);
        let at = variant_index(fb, lr);
        let variant = self.variants[at].get_or_insert_with(|| {
            let mirror = [Mirror::None, Mirror::FrontBack, Mirror::LeftRight][at];
            Variant::build(host, &self.structure, mirror)
        });
        if variant.looks.is_none() {
            variant.looks = Some(variant.looks(host, event.view));
        }
        let Some(looks) = &mut variant.looks else {
            return;
        };

        let (origin, linear) = placing.block_transform(pt);
        let frame = Pose::of(origin, linear);
        let now = event.view.game_time;
        if !matches!(&variant.standing, Some(s) if s.holds(frame, now)) {
            let before = variant.standing.take();
            variant.standing = Some(Standing::new(host, looks, frame, now, before));
        }
        let Some(standing) = &variant.standing else {
            return;
        };
        for (model, copies) in &standing.models {
            if event.draw.draw_model_instances(*model, copies).is_err() {
                break;
            }
        }

        let Some(pipeline) = (!looks.faces.is_empty())
            .then(|| pipelines::faces(host))
            .flatten()
        else {
            return;
        };
        let frame = face_frame(&frame, event.view.camera.position);
        let mut gone = false;
        for sheaf in &looks.faces {
            let Some(sheet) = sheets.of(&sheaf.sprite) else {
                continue;
            };
            let bindings = DrawBindings::new()
                .inline_uniform(FACE_FRAME, &frame)
                .texture(FACE_SPRITE, sheet)
                .texture(FACE_LIGHT, TextureSource::Lightmap);
            let draw = MeshDraw::vertices(0..sheaf.faces.len() as u32 * 4);
            // A texture is refused in the frame it is made in.
            let drawn = match &sheaf.kept {
                Kept::Mesh(mesh) => event.draw.draw_mesh(pipeline, *mesh, draw, &bindings),
                Kept::Loose(vertices, colours) => {
                    let buffers = [vertices.as_slice(), colours.as_slice()];
                    (event.draw).draw_vertices(pipeline, &buffers, None, draw, &bindings)
                }
            };
            gone |= matches!(drawn, Err(PipelineDrawError::Mesh(_)));
        }
        if gone {
            variant.looks = None;
            variant.standing = None;
        }
    }
}

/// What the shader puts the faces in the world by ([`FACE_FRAME`]): the rows of `frame` as seen from
/// the camera.
fn face_frame(frame: &Pose, camera: [f64; 3]) -> Vec<u8> {
    let (at, linear) = frame.parts();
    let rows = [0, 1, 2].map(|r| {
        let [x, y, z] = [0, 1, 2].map(|c| linear[r * 4 + c]);
        [x, y, z, (at[r] - camera[r]) as f32]
    });
    rows.iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

/// `quads` without those of no material, which the game doesn't draw: `mechanical_roller/wheel.obj`
/// has boxes of them many blocks wide. A model with no texture at all keeps its faces.
fn textured<'a>(quads: &'a [BakedQuad<'a>]) -> impl Iterator<Item = &'a BakedQuad<'a>> {
    let bare = |q: &BakedQuad<'_>| q.sprite == "minecraft:missingno";
    let all = quads.iter().all(bare);
    quads.iter().filter(move |q| all || !bare(q))
}

/// The rows of what turns a face's normal along with `frame`.
fn normal_turn(frame: &Pose) -> [[f32; 3]; 3] {
    let (_, linear) = frame.parts();
    let row = |r: usize| [0, 1, 2].map(|c| linear[r % 3 * 4 + c]);
    [0, 1, 2].map(|r| cross(row(r + 1), row(r + 2)))
}

fn cross(u: [f32; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        u[j] * v[k] - u[k] * v[j]
    })
}

/// The way a face with `corners` looks.
fn normal(corners: &[[f64; 3]; 4]) -> [f32; 3] {
    let [a, b, c, _] = corners;
    let side = |a: &[f64; 3], b: &[f64; 3]| [0, 1, 2].map(|i| (b[i] - a[i]) as f32);
    cross(side(a, b), side(b, c))
}

/// Appends `f`'s four vertices, its corners in the schematic being `corners`.
fn put_face(out: &mut Vec<u8>, f: &Face4, corners: &[[f64; 3]; 4]) {
    for (corner, uv) in corners.iter().zip(f.uv) {
        out.extend(corner.iter().flat_map(|v| (*v as f32).to_le_bytes()));
        out.extend(uv.iter().flat_map(|v| v.to_le_bytes()));
    }
}

/// How a face that looks along `n` is shaded: full up, half down, 0.8 along z and 0.6 along x.
fn shade(n: [f32; 3]) -> f32 {
    let long = n.iter().map(|v| v * v).sum::<f32>();
    if long == 0.0 {
        return 1.0;
    }
    let up = if n[1] > 0.0 { 1.0 } else { 0.5 };
    (n[0] * n[0] * 0.6 + n[1] * n[1] * up + n[2] * n[2] * 0.8) / long
}

/// Whether a face of the block at `of` lies against a solid block of the schematic.
fn on_solid(corners: &[[f64; 3]; 4], of: [i32; 3], solid: &HashSet<[i32; 3]>) -> bool {
    (0..3).any(|i| {
        [(0, -1), (1, 1)].into_iter().any(|(side, by)| {
            let edge = f64::from(of[i] + side);
            let mut beside = of;
            beside[i] += by;
            corners.iter().all(|c| (c[i] - edge).abs() < 1e-4) && solid.contains(&beside)
        })
    })
}

fn variant_index(fb: f32, lr: f32) -> usize {
    if lr < 0.0 && fb >= 0.0 {
        2
    } else if fb < 0.0 && lr >= 0.0 {
        1
    } else {
        0
    }
}

fn mirror_offset(size: [i32; 3], mirror: Mirror) -> [i32; 3] {
    match mirror {
        Mirror::None => [0, 0, 0],
        Mirror::FrontBack => [size[0].saturating_sub(1), 0, 0],
        Mirror::LeftRight => [0, 0, size[2].saturating_sub(1)],
    }
}

fn hidden_face_mask(local: [i32; 3], solid_cells: &HashSet<[i32; 3]>) -> u8 {
    let mut hidden = 0u8;
    for (bit, dir) in Direction::ALL.iter().enumerate() {
        let n = dir.normal();
        let adj = [local[0] + n[0], local[1] + n[1], local[2] + n[2]];
        if solid_cells.contains(&adj) {
            hidden |= 1u8 << bit;
        }
    }
    hidden
}

fn is_air(host: &dyn ClientHost, state: BlockState) -> bool {
    let name = state.block().name(host);
    matches!(
        name.as_str(),
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" | "minecraft:structure_void"
    )
}

fn resolve_client_state(
    host: &dyn ClientHost,
    name: &str,
    props: &std::collections::BTreeMap<String, String>,
) -> Option<BlockState> {
    let default = host.block_state_id(name)?;
    if props.is_empty() {
        return Some(default);
    }
    let facts = host.block_states();
    let mut state = default;
    for (k, v) in props {
        if let Ok(next) = state.with(&facts, k, v) {
            state = next;
        }
    }
    Some(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrored_coordinates_stay_within_schematic_bounds() {
        let size = [3, 2, 5];
        for mirror in Mirror::ALL {
            let offset = mirror_offset(size, mirror);
            for x in 0..size[0] {
                for y in 0..size[1] {
                    for z in 0..size[2] {
                        let t = sch::transform([x, y, z], mirror, Rotation::None, [0; 3]);
                        let local = [t[0] + offset[0], t[1] + offset[1], t[2] + offset[2]];
                        for i in 0..3 {
                            assert!(
                                (0..size[i]).contains(&local[i]),
                                "{mirror:?} [{x}, {y}, {z}] -> {local:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hidden_face_mask_culls_only_solid_neighbours() {
        let mut solid = HashSet::new();
        solid.insert([0, 0, 0]);
        solid.insert([1, 0, 0]); // east (bit 5)
        solid.insert([0, -1, 0]); // down (bit 0)
        let mask = hidden_face_mask([0, 0, 0], &solid);
        assert_eq!(mask, (1 << 0) | (1 << 5));
        assert_eq!(hidden_face_mask([1, 0, 0], &solid), 1 << 4); // west (bit 4)
    }

    #[test]
    fn a_ghost_s_faces_are_shaded_and_hidden_as_a_block_s() {
        let of = [2, 0, 0];
        let east = [
            [3.0, 1.0, 1.0],
            [3.0, 0.0, 1.0],
            [3.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
        ];
        let up = [
            [2.0, 1.0, 0.0],
            [2.0, 1.0, 1.0],
            [3.0, 1.0, 1.0],
            [3.0, 1.0, 0.0],
        ];
        let down = [up[3], up[2], up[1], up[0]];
        assert!((shade(normal(&east)) - 0.6).abs() < 1e-6);
        assert_eq!((shade(normal(&up)), shade(normal(&down))), (1.0, 0.5));
        let solid = HashSet::from([[3, 0, 0]]);
        assert!(on_solid(&east, of, &solid));
        assert!(!on_solid(&up, of, &solid));

        let face = FaceLook {
            tint: [255; 3],
            shaded: true,
            normal: normal(&east),
            lit: 0,
        };
        let lights = [LightCoords::new(3, 12).unwrap()];
        let stands = Pose::at([10.0, 64.0, -20.0]);
        let colour = |f: &FaceLook, frame: Pose| f.colour(&lights, &normal_turn(&frame));
        assert_eq!(colour(&face, stands), [153, 153, 153, 0xC3]);
        // It looks north when the ghost is turned, however thin a flip makes it.
        let turned = stands.rotate([0.0, 1.0, 0.0], 90.0, [0.0; 3]);
        assert_eq!(colour(&face, turned), [204, 204, 204, 0xC3]);
        let thin = turned.scale([0.25, 1.0, 1.0]);
        assert_eq!(colour(&face, thin), [204, 204, 204, 0xC3]);
        let shines = FaceLook {
            shaded: false,
            lit: UNLIT,
            ..face
        };
        assert_eq!(colour(&shines, turned), [255; 4]);
    }

    #[test]
    fn variant_index_matches_schematic_handler() {
        assert_eq!(variant_index(1.0, 1.0), 0);
        assert_eq!(variant_index(-1.0, 1.0), 1);
        assert_eq!(variant_index(1.0, -1.0), 2);
        // Both negative is a 180-degree rotation of the unmirrored variant.
        assert_eq!(variant_index(-1.0, -1.0), 0);
    }

    #[test]
    fn faces_of_no_material_are_left_out() {
        let quad = |sprite| {
            crate::platform::__private::built::baked_quad(
                &[[0.0; 3]; 4],
                &[[0.0; 2]; 4],
                sprite,
                Direction::Up,
                None,
                -1,
                None,
                true,
                0,
            )
        };
        let (wheel, bare) = (
            quad("create:block/roller_wheel"),
            quad("minecraft:missingno"),
        );
        let left = |quads: &[BakedQuad<'_>]| textured(quads).count();
        assert_eq!(left(&[bare, wheel, bare]), 1);
        assert_eq!(left(&[bare, bare]), 2);
    }

    /// `SchematicLevel.getBrightness`: a block standing in the ghost's place makes it no darker.
    #[test]
    fn a_ghost_is_fully_lit() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::renderer::tests::a_ghost_is_fully_lit",
            || {
                let (s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let mut looks = Looks {
                        lit: vec![([0; 3], 0), ([1, 0, 0], 7)],
                        ..Looks::default()
                    };
                    let _ = Standing::new(&s, &mut looks, Pose::at([0.0, 64.0, 0.0]), 0, None);
                    assert_eq!(looks.coloured.0, [LightCoords::FULL_BRIGHT; 2]);
                });
            },
        );
    }

    /// Issue #1652: a ghost's curves are where the print lays them.
    #[test]
    fn a_ghost_s_curve_lies_where_the_print_lays_it() {
        use crate::glue::schematics::body::to_engine;
        use crate::glue::trains::saved::{curves_to_nbt, secondary_to_nbt};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::schematic::{BlockInfo, Nbt, PaletteState};
        use create_engine::track_curves::Saved;
        use create_engine::track_render::{Piece as Part, girder_parts, segment_parts};
        isolated_assembly(
            "glue::schematics::renderer::tests::a_ghost_s_curve_lies_where_the_print_lays_it",
            || {
                let track = "create:track[shape=xo,turn=true,waterlogged=false]";
                let parts = [
                    "create:part_track_tie[facing=south]",
                    "create:part_track_segment_left[facing=south]",
                    "create:part_track_segment_right[facing=south]",
                    "create:part_girder_segment_middle[facing=south]",
                    "create:part_girder_segment_top[facing=south]",
                    "create:part_girder_segment_bottom[facing=south]",
                ];
                let extra: Vec<_> = [track].iter().chain(&parts).map(|s| (*s, 0)).collect();
                let (s, world) = TestServer::with_create(&extra, &[]);
                let laid = |girder| Saved {
                    from: [40, 64, 40],
                    to: [48, 66, 48],
                    starts: [[41.0, 64.0, 40.5], [48.5, 66.0, 48.0]],
                    axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
                    normals: [[0.0, 1.0, 0.0]; 2],
                    girder,
                    material: create_engine::track::STOCK_MATERIAL.to_owned(),
                };
                let mut long = laid(false);
                long.to[0] += 2000;
                long.starts[1][0] += 2000.0;
                // The other end is past the schematic's edge.
                let of = |curves: Tag| {
                    let props = [("shape", "xo"), ("turn", "true"), ("waterlogged", "false")];
                    let props = props.map(|(k, v)| (k.to_owned(), v.to_owned()));
                    Structure {
                        data_version: None,
                        size: [3, 1, 2],
                        palette: vec![
                            PaletteState::new("create:track".into(), props.into()).unwrap(),
                        ],
                        blocks: vec![BlockInfo {
                            pos: [1, 0, 0],
                            state: 0,
                            nbt: Some(Nbt::compound([("Connections", to_engine(&curves))])),
                        }],
                        entities: Vec::new(),
                    }
                };
                with_test_world(world, || {
                    let camera = (&s as &dyn ClientHost).camera().unwrap();
                    let view = WorldRenderView::new(&camera, None, 0.0, 0, 0.0, false, &[]);
                    let parts = parts.map(|name| s.state(name));
                    let points = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
                    // Each piece's state and four of its points, in the world.
                    let shown = |variant: &Variant, frame: Pose| -> Vec<_> {
                        let pieces = variant.recorded(&s, &view).pieces();
                        (pieces.iter())
                            .filter_map(|p| match p.what {
                                What::Block(b) if parts.contains(&b) => {
                                    Some((b, points.map(|at| frame.then(&p.pose).apply(at))))
                                }
                                _ => None,
                            })
                            .collect()
                    };
                    for girder in [false, true] {
                        let laid = laid(girder);
                        let whole = of(curves_to_nbt(&[laid.clone(), long.clone()]));
                        for mirror in Mirror::ALL {
                            let variant = Variant::build(&s, &whole, mirror);
                            for rotation in Rotation::ALL {
                                let mut placing = Placing::default();
                                placing.init([-7, 70, 9], rotation, mirror, whole.size);
                                let (origin, linear) = placing.block_transform(0.0);
                                let frame = Pose::of(origin, linear);
                                let shown = shown(&variant, frame);

                                let at = variant.blocks[0].at.map(|v| f64::from(v) + 0.5);
                                let pos = frame.apply(at).map(|v| v.floor() as i32);
                                let print = laid.clone().read_at(pos).transformed(mirror, rotation);
                                let curve = print.curve();
                                let mut printed = if girder {
                                    girder_parts(&curve, [0; 3])
                                } else {
                                    Vec::new()
                                };
                                printed.extend(segment_parts(&curve, [0; 3]));
                                let printed: Vec<_> = (printed.iter())
                                    .map(|(part, m)| {
                                        let part = match part {
                                            Part::Tie => 0,
                                            Part::RailLeft => 1,
                                            Part::RailRight => 2,
                                            Part::GirderMiddle => 3,
                                            Part::GirderTop => 4,
                                            Part::GirderBottom => 5,
                                        };
                                        let put = |at: [f64; 3]| {
                                            let of = |c: usize, r: usize| f64::from(m[c][r]);
                                            [0, 1, 2].map(|r| {
                                                (0..3).map(|c| of(c, r) * at[c]).sum::<f64>()
                                                    + of(3, r)
                                            })
                                        };
                                        (parts[part], points.map(put))
                                    })
                                    .collect();

                                let case = format!("{mirror:?} {rotation:?} girder {girder}");
                                let each = if girder { 9 } else { 3 };
                                assert_eq!(shown.len(), laid.curve().segments * each, "{case}");
                                assert_eq!(printed.len(), shown.len(), "{case}");
                                for (a, b) in shown.iter().zip(&printed) {
                                    assert_eq!(a.0, b.0, "{case}");
                                    let apart = (a.1.as_flattened().iter())
                                        .zip(b.1.as_flattened())
                                        .map(|(a, b)| (a - b).abs())
                                        .fold(0.0, f64::max);
                                    assert!(apart < 2e-3, "{case}: {a:?} {b:?}");
                                }
                            }
                        }
                    }
                    // Its far end alone draws none, as `TrackRenderer` draws a primary only.
                    let far = of(Tag::List(vec![secondary_to_nbt(&laid(false))]));
                    let far = Variant::build(&s, &far, Mirror::None);
                    assert!(shown(&far, Pose::at([0.0; 3])).is_empty());
                });
            },
        );
    }
}
