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
use crate::glue::contraptions::draw::{Lighting, draw_blocks, drawn_blocks, forget_carried};
use crate::glue::contraptions::recorded::{Face4, Piece, Recorder, Swapped, What};
use crate::glue::names::Named as _;
use crate::glue::pipelines::{self, FACE_LIGHT, FACE_SPRITE, Pose};
use crate::platform::{
    BlockState, ClientHost, Compound, Direction, DrawBindings, HostBlockStates, LevelRef,
    LightCoords, LightLayer, MeshDraw, ModelInstance, ModelRef, Overlay, SubmitCustomGeometryEvent,
    Tag, TextureSource, WorldRenderView,
};
use create_engine::belt::CASING_SPRITE;
use create_engine::schematic::{self as sch, Mirror, Rotation, Structure};
use std::collections::{HashMap, HashSet};

/// A copy of a model: the block it is of, its pose in the schematic and its culled faces.
struct Copy {
    of: [i32; 3],
    pose: Pose,
    hidden: u8,
    /// Its block's own light, `0..=15`.
    emission: u8,
}

/// A lit face, in the schematic's own space.
struct GhostFace {
    of: [i32; 3],
    corners: [[f64; 3]; 4],
    uv: [[f32; 2]; 4],
    tint: u32,
    unlit: bool,
    shaded: bool,
    emission: u8,
}

/// What a variant draws, by model and by sprite.
#[derive(Default)]
struct Looks {
    models: Vec<(ModelRef, u32, Vec<Copy>)>,
    faces: Vec<(String, Vec<GhostFace>)>,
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

/// What a variant's [`Looks`] come to where it stands, kept while it stays there.
struct Standing {
    frame: Pose,
    since: i64,
    models: Vec<(ModelRef, Vec<ModelInstance>)>,
    /// The vertices of each sprite's faces, from where the ghost's own origin is.
    faces: Vec<Vec<u8>>,
}

impl Standing {
    fn new(host: &dyn ClientHost, looks: &Looks, frame: Pose, since: i64) -> Self {
        let level = host.level(host.dimension());
        let mut lights: HashMap<([i32; 3], u8), LightCoords> = HashMap::new();
        let mut light = |of: [i32; 3], emission: u8| {
            *lights.entry((of, emission)).or_insert_with(|| {
                let centre = frame.apply(of.map(|v| f64::from(v) + 0.5));
                sample_light(host, level, centre, emission)
            })
        };
        let models = looks.models.iter().map(|(model, tint, copies)| {
            let copies = copies.iter().map(|c| {
                let (at, turned) = frame.then(&c.pose).parts();
                let light = light(c.of, c.emission);
                ModelInstance::new(at, turned, *tint, light, Overlay::NONE)
                    .with_hidden_faces(c.hidden)
            });
            (*model, copies.collect())
        });
        let models = models.collect();
        let origin = frame.apply([0.0; 3]);
        let faces = looks.faces.iter().map(|(_, faces)| {
            let mut vertices = Vec::with_capacity(faces.len() * 4 * VERTEX);
            for f in faces {
                let corners = f.corners.map(|c| frame.apply(c));
                put_face(&mut vertices, f, &corners, origin, light(f.of, f.emission));
            }
            vertices
        });
        let faces = faces.collect();
        Standing {
            frame,
            since,
            models,
            faces,
        }
    }

    fn holds(&self, frame: Pose, now: i64) -> bool {
        self.frame == frame && (self.since..self.since + LIGHT_LASTS).contains(&now)
    }
}

/// What a ghost goes by among the structures drawn: no anchor is there.
const KEY: [i32; 3] = [i32::MIN, i32::MAX, i32::MIN];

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

    fn looks(&self, host: &dyn ClientHost, view: &WorldRenderView<'_>) -> Looks {
        let drawn = drawn_blocks(host, &self.tags(host), "");
        let mut recorder = Recorder::new(host, 0, view.game_time, 0.0).seen(*view);
        draw_blocks(host, &mut recorder, KEY, &drawn, None, Lighting::Host(None));
        forget_carried(KEY, &drawn);
        let facts = host.block_states();
        let states: HashMap<[i32; 3], (BlockState, u8)> = self
            .blocks
            .iter()
            .map(|b| {
                let emission = facts.light_emission(b.state).unwrap_or(0).min(15);
                (b.at, (b.state, emission))
            })
            .collect();
        let mut out = Sorted::new(host, &self.solid, view.camera.position);
        for piece in recorder.finish().pieces() {
            if let Some(&(state, emission)) = states.get(&piece.of) {
                out.add(piece, state, emission);
            }
        }
        out.looks
    }
}

/// How a block state is drawn: instances of its model lose the holes of a cut-out sprite
/// (`API_GAPS.md`), so one with such a sprite is drawn face by face.
#[derive(Clone, Copy)]
enum Look {
    Model(ModelRef),
    Faces,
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
    sprites: HashMap<String, usize>,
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
            sprites: HashMap::new(),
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

    /// The faces of `state`'s model under `pose`, with a sprite `swapped` if one is. False when
    /// it has none.
    fn faces(
        &mut self,
        state: BlockState,
        pose: Pose,
        swapped: Option<&Swapped>,
        copy: &Copy,
    ) -> bool {
        let host = self.host;
        let assets = host.render_assets();
        let Ok(keys) = assets.block_state_models(state) else {
            return false;
        };
        let mut any = false;
        for q in keys
            .iter()
            .filter_map(|k| assets.baked_model(k).ok())
            .flat_map(|m| m.quads().collect::<Vec<_>>())
        {
            let s = swapped.filter(|s| s.source == q.sprite);
            let tint = q
                .baked_argb
                .or_else(|| host.block_tint_color(state, q.tint_index, self.eye));
            let face = Face4 {
                sprite: s.map_or(q.sprite, |s| &s.target).to_owned(),
                corners: *q.positions,
                uv: q.uvs.map(|uv| match s {
                    Some(s) => [0, 1].map(|i| uv[i] * s.scale[i] + s.offset[i]),
                    None => uv,
                }),
                tint: tint.unwrap_or(0xFF_FFFF),
                unlit: false,
            };
            any = true;
            let copy = Copy {
                pose,
                emission: copy.emission.max(q.light_emission),
                ..*copy
            };
            self.face(&face, q.shade, &copy);
        }
        any
    }

    fn face(&mut self, f: &Face4, shaded: bool, copy: &Copy) {
        let corners = f.corners.map(|c| copy.pose.apply(c.map(f64::from)));
        if on_solid(&corners, copy.of, self.solid) {
            return;
        }
        let faces = &mut self.looks.faces;
        let at = *self.sprites.entry(f.sprite.clone()).or_insert_with(|| {
            faces.push((f.sprite.clone(), Vec::new()));
            faces.len() - 1
        });
        faces[at].1.push(GhostFace {
            of: copy.of,
            corners,
            uv: f.uv,
            tint: f.tint,
            unlit: f.unlit,
            shaded,
            emission: copy.emission,
        });
    }
}

/// The three prebuilt variants of the deployed schematic (`renderers[0..3]` in `SchematicHandler`).
pub(super) struct Preview {
    /// `[None, FrontBack, LeftRight]`.
    variants: [Variant; 3],
}

impl Preview {
    /// Load the held schematic's file and build all three mirror variants.
    pub(super) fn load(host: &dyn ClientHost, owner: Option<&str>, file: &str) -> Option<Self> {
        let structure = super::body::preview_structure(host, owner, file)?;
        if structure.size == [0; 3] {
            return None;
        }
        let variants = [
            Variant::build(host, &structure, Mirror::None),
            Variant::build(host, &structure, Mirror::FrontBack),
            Variant::build(host, &structure, Mirror::LeftRight),
        ];
        Some(Self { variants })
    }

    /// The sprites its faces show.
    pub(super) fn sprites(&self) -> HashSet<&str> {
        let looks = self.variants.iter().filter_map(|v| v.looks.as_ref());
        looks
            .flat_map(|l| l.faces.iter().map(|f| f.0.as_str()))
            .collect()
    }

    pub(super) fn clear_models(&mut self) {
        for v in &mut self.variants {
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
        let variant = &mut self.variants[variant_index(fb, lr)];
        if variant.looks.is_none() {
            variant.looks = Some(variant.looks(host, event.view));
        }
        let Some(looks) = &variant.looks else { return };

        let (origin, linear) = placing.block_transform(pt);
        let frame = Pose::of(origin, linear);
        let now = event.view.game_time;
        if !matches!(&variant.standing, Some(s) if s.holds(frame, now)) {
            variant.standing = Some(Standing::new(host, looks, frame, now));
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
        let camera = event.view.camera.position;
        let origin = frame.apply([0.0; 3]);
        let by = [0, 1, 2].map(|i| (origin[i] - camera[i]) as f32);
        for ((sprite, _), faces) in looks.faces.iter().zip(&standing.faces) {
            let Some(sheet) = sheets.of(sprite) else {
                continue;
            };
            let vertices = moved(faces, by);
            let draw = MeshDraw::vertices(0..(vertices.len() / VERTEX) as u32);
            let bindings = DrawBindings::new()
                .texture(FACE_SPRITE, sheet)
                .texture(FACE_LIGHT, TextureSource::Lightmap);
            // Refused in the frame its texture is made in.
            let _ = event
                .draw
                .draw_vertices(pipeline, &[&vertices], None, draw, &bindings);
        }
    }
}

/// The bytes of a vertex (`VertexFormat::position_tex_color`).
const VERTEX: usize = 24;

/// Appends `f`'s four vertices, its corners in the world being `corners`, told from
/// `origin`: its tint shaded as a block's side is, and the light where the shader reads it.
fn put_face(
    out: &mut Vec<u8>,
    f: &GhostFace,
    corners: &[[f64; 3]; 4],
    origin: [f64; 3],
    light: LightCoords,
) {
    let (shade, light) = if f.unlit {
        (1.0, 0xFF)
    } else {
        let shade = if f.shaded { shade(corners) } else { 1.0 };
        (shade, light.sky << 4 | light.block)
    };
    let [_, r, g, b] = f.tint.to_be_bytes();
    let color = [r, g, b].map(|c| (f32::from(c) * shade).round() as u8);
    for (corner, uv) in corners.iter().zip(f.uv) {
        for i in 0..3 {
            out.extend(((corner[i] - origin[i]) as f32).to_le_bytes());
        }
        out.extend(uv.iter().flat_map(|v| v.to_le_bytes()));
        out.extend(color);
        out.push(light);
    }
}

/// `vertices` with each one's position moved `by`.
fn moved(vertices: &[u8], by: [f32; 3]) -> Vec<u8> {
    let mut out = vertices.to_vec();
    for vertex in out.as_chunks_mut::<VERTEX>().0 {
        for (at, by) in vertex.as_chunks_mut::<4>().0.iter_mut().zip(by) {
            *at = (f32::from_le_bytes(*at) + by).to_le_bytes();
        }
    }
    out
}

/// How a face is shaded by the way it looks: full up, half down, 0.8 along z and 0.6 along x.
fn shade(corners: &[[f64; 3]; 4]) -> f32 {
    let [a, b, c, _] = corners;
    let (u, v) = (
        [0, 1, 2].map(|i| b[i] - a[i]),
        [0, 1, 2].map(|i| c[i] - b[i]),
    );
    let n = [0, 1, 2].map(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        u[j] * v[k] - u[k] * v[j]
    });
    let long = n.iter().map(|v| v * v).sum::<f64>();
    if long == 0.0 {
        return 1.0;
    }
    let up = if n[1] > 0.0 { 1.0 } else { 0.5 };
    ((n[0] * n[0] * 0.6 + n[1] * n[1] * up + n[2] * n[2] * 0.8) / long) as f32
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

fn sample_light(
    host: &dyn ClientHost,
    level: Option<LevelRef>,
    at: [f64; 3],
    emission: u8,
) -> LightCoords {
    let pos = at.map(|v| v.floor() as i32);
    level
        .and_then(|l| {
            let b = l.brightness(host, LightLayer::Block, pos)?;
            let s = l.brightness(host, LightLayer::Sky, pos)?;
            LightCoords::new((b.clamp(0, 15) as u8).max(emission), s.clamp(0, 15) as u8)
        })
        .unwrap_or(LightCoords::FULL_BRIGHT)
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
        assert!((shade(&east) - 0.6).abs() < 1e-6);
        assert_eq!((shade(&up), shade(&down)), (1.0, 0.5));
        let solid = HashSet::from([[3, 0, 0]]);
        assert!(on_solid(&east, of, &solid));
        assert!(!on_solid(&up, of, &solid));
        let face = GhostFace {
            of,
            corners: east,
            uv: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            tint: 0xFF_FFFF,
            unlit: false,
            shaded: true,
            emission: 0,
        };
        let mut out = Vec::new();
        let light = LightCoords::new(3, 12).unwrap();
        put_face(&mut out, &face, &east, [3.0, 0.0, 0.0], light);
        assert_eq!(out.len(), 4 * VERTEX);
        assert_eq!(&out[4..8], &1.0f32.to_le_bytes());
        assert_eq!(&out[20..24], &[153, 153, 153, 0xC3]);
        let on = moved(&out, [2.0, -1.0, 0.5]);
        assert_eq!(&on[24..28], &2.0f32.to_le_bytes());
        assert_eq!(&on[28..32], &(-1.0f32).to_le_bytes());
        assert_eq!((on.len(), &on[36..48]), (out.len(), &out[36..48]));
    }

    #[test]
    fn variant_index_matches_schematic_handler() {
        assert_eq!(variant_index(1.0, 1.0), 0);
        assert_eq!(variant_index(-1.0, 1.0), 1);
        assert_eq!(variant_index(1.0, -1.0), 2);
        // Both negative is a 180-degree rotation of the unmirrored variant.
        assert_eq!(variant_index(-1.0, -1.0), 0);
    }
}
