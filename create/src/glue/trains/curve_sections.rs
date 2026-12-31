//! Curves drawn as part of the chunk sections they lie in (`add_section_geometry`), so that they
//! cost no more a frame than the ground under them.
//!
//! As a track's curves come to the client, each of their models' faces is cut at the borders of the
//! sections (`create_engine::section_cut`) and kept under its section. The threads that build the
//! sections take them from there with the light of the moment, and a section is built again when what
//! is kept for it changes. The track's block entity draws only the crack of a curve being broken, and
//! the curves that sections can't show as the game would (`Unfit`).

use super::tracks;
use crate::platform::{
    BlockState, ClientHost, Direction, LightLayer, SectionGeometry, SectionGeometryContext,
    SectionQuad, Tag,
};
use create_engine::section_cut::{self, Corner, Lamps};
use create_engine::track_curves::Saved;
use create_engine::track_render::Mat4;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

type Pos = [i32; 3];

/// A face, or the part of it in one section.
struct Face {
    sprite: Arc<str>,
    /// Its light is what it gives itself at least; its colour is the one of a level lit from above.
    quad: SectionQuad,
    /// Its colour under the Nether's light.
    nether: u32,
}

/// The faces of one model of a curve in one section.
struct Piece {
    /// The block whose light they all have.
    lit_at: Pos,
    faces: Vec<Face>,
}

/// The curves in a section, by their number.
type Drawn = Vec<(u64, Arc<[Piece]>)>;

/// What the threads that build the sections read. It is held only to look something up or change
/// it, never through a call into the game.
static SECTIONS: RwLock<Option<HashMap<Pos, Drawn>>> = RwLock::new(None);
/// Whether any section has a curve.
static ANY: AtomicBool = AtomicBool::new(false);

fn change(f: impl FnOnce(&mut HashMap<Pos, Drawn>)) {
    let mut all = SECTIONS.write().unwrap_or_else(PoisonError::into_inner);
    let map = all.get_or_insert_default();
    f(map);
    let any = !map.is_empty();
    if !any {
        *all = None;
    }
    ANY.store(any, Ordering::Release);
}

struct Held {
    curve: Saved,
    number: u64,
    sections: Vec<Pos>,
}

/// A track that draws curves.
struct Track {
    /// Its curves as they came.
    tag: Tag,
    /// None when its block entity draws them.
    held: Option<Vec<Held>>,
}

thread_local! {
    static TRACKS: RefCell<HashMap<Pos, Track>> = RefCell::default();
    /// The sections to be built anew.
    static STALE: RefCell<HashSet<Pos>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// The lowest section of the level and the one above its highest.
    static HEIGHT: RefCell<Option<Range<i32>>> = const { RefCell::new(None) };
    /// Whether each sprite has see-through texels.
    static SEE_THROUGH: RefCell<HashMap<Arc<str>, bool>> = RefCell::default();
    /// The next track to be looked at ([`client_tick`]).
    static TURN: Cell<usize> = const { Cell::new(0) };
}

/// How many tracks' data are compared with what is drawn, a tick.
const COMPARED: usize = 8;

/// Gives each section its curves as it is built.
pub(crate) struct Curves;

impl SectionGeometry for Curves {
    fn add(&self, origin: Pos, context: &mut dyn SectionGeometryContext) {
        if !ANY.load(Ordering::Acquire) {
            return;
        }
        let section = origin.map(|v| v >> 4);
        let drawn = {
            let all = SECTIONS.read().unwrap_or_else(PoisonError::into_inner);
            all.as_ref().and_then(|a| a.get(&section)).cloned()
        };
        let Some(drawn) = drawn else {
            return;
        };
        let nether = context.level().shade(Direction::Down) > 0.7;
        for piece in drawn.iter().flat_map(|(_, p)| p.iter()) {
            let lit = [LightLayer::Sky, LightLayer::Block]
                .map(|l| context.level().brightness(l, piece.lit_at).clamp(0, 15) as u8);
            for face in &piece.faces {
                let own = face.quad.light;
                let quad = SectionQuad {
                    light: [lit[0].max(own[0]), lit[1].max(own[1])],
                    color: if nether { face.nether } else { face.quad.color },
                    ..face.quad
                };
                if context.remaining() == 0 || !context.add(&face.sprite, quad) {
                    return;
                }
            }
        }
    }
}

/// The track at `pos` got `tag`, the curves it draws.
pub(super) fn received(host: &dyn ClientHost, pos: Pos, tag: &Tag) {
    update(pos, tag, &mut |curve| {
        bake(host, pos, curve, tracks::curve_models(host))
    });
}

fn update(pos: Pos, tag: &Tag, bake: &mut dyn FnMut(&Saved) -> Result<Baked, Unfit>) {
    if TRACKS.with_borrow(|t| t.get(&pos).is_some_and(|t| t.tag == *tag)) {
        return;
    }
    let curves = super::saved::curves_of(Some(tag));
    if curves.is_empty() {
        forget(pos);
        return;
    }
    let old = TRACKS.with_borrow_mut(|t| t.remove(&pos));
    let mut old = old.and_then(|t| t.held).unwrap_or_default();
    let mut held = Some(Vec::new());
    let mut came = Vec::new();
    for curve in curves {
        let Some(list) = &mut held else {
            break;
        };
        if let Some(i) = old.iter().position(|h| h.curve == curve) {
            list.push(old.swap_remove(i));
            continue;
        }
        match bake(&curve) {
            Ok(sections) => {
                let number = NEXT.replace(NEXT.get() + 1);
                list.push(Held {
                    curve,
                    number,
                    sections: sections.keys().copied().collect(),
                });
                came.push((number, sections));
            }
            Err(Unfit) => {
                came.clear();
                old.extend(held.take().into_iter().flatten());
            }
        }
    }
    take_out(old);
    if !came.is_empty() {
        STALE.with_borrow_mut(|s| s.extend(came.iter().flat_map(|(_, c)| c.keys())));
        change(|all| {
            for (number, sections) in came {
                for (at, pieces) in sections {
                    all.entry(at).or_default().push((number, pieces.into()));
                }
            }
        });
    }
    let tag = tag.clone();
    TRACKS.with_borrow_mut(|t| t.insert(pos, Track { tag, held }));
}

fn take_out(gone: Vec<Held>) {
    if gone.is_empty() {
        return;
    }
    change(|all| {
        for held in &gone {
            for at in &held.sections {
                if let Some(drawn) = all.get_mut(at) {
                    drawn.retain(|(n, _)| *n != held.number);
                    if drawn.is_empty() {
                        all.remove(at);
                    }
                }
            }
        }
    });
    STALE.with_borrow_mut(|s| s.extend(gone.iter().flat_map(|h| &h.sections)));
}

/// The track at `pos` draws no curve any more.
fn forget(pos: Pos) {
    if let Some(track) = TRACKS.with_borrow_mut(|t| t.remove(&pos)) {
        take_out(track.held.unwrap_or_default());
    }
}

/// Whether the sections have the curves of the track at `pos`.
pub(in crate::glue) fn holds(pos: Pos) -> bool {
    TRACKS.with_borrow(|t| t.get(&pos).is_some_and(|t| t.held.is_some()))
}

/// Gives `each` the far ends of the curves of the track at `pos`, if the sections have them.
pub(super) fn far_ends(pos: Pos, each: &mut dyn FnMut(Pos)) -> bool {
    TRACKS.with_borrow(|t| {
        let held = t.get(&pos).and_then(|t| t.held.as_ref());
        held.into_iter().flatten().for_each(|h| each(h.curve.to));
        held.is_some()
    })
}

/// Lets go of tracks that went or no longer hold what is drawn, and has the sections built whose
/// curves changed.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    compare(&*host);
    for at in STALE.take() {
        host.set_section_dirty(at, false);
    }
}

fn compare(host: &dyn ClientHost) {
    let all: Vec<Pos> = TRACKS.with_borrow(|t| t.keys().copied().collect());
    let (false, Some(level)) = (all.is_empty(), host.level(host.dimension())) else {
        return;
    };
    let mut gone = Vec::new();
    for &pos in &all {
        let state = level.block_state(host, pos);
        if state.is_none_or(|s| !tracks::is_track_state(host, s)) {
            gone.push(pos);
        }
    }
    let from = TURN.replace((TURN.get() + COMPARED) % all.len().max(COMPARED));
    for &pos in all.iter().skip(from).take(COMPARED) {
        if gone.contains(&pos) {
            continue;
        }
        let Some(data) = host.block_entity(level, pos).and_then(|e| e.data(host)) else {
            continue;
        };
        match data.get(&tracks::CURVES.into()) {
            Some(tag) => received(host, pos, tag),
            None => gone.push(pos),
        }
    }
    gone.into_iter().for_each(forget);
}

/// The client dropped a chunk: the curves of its tracks go, also where they lie in others.
pub(super) fn chunk_unloaded(chunk: [i32; 2]) {
    let gone: Vec<Pos> = TRACKS.with_borrow(|t| {
        t.keys()
            .filter(|p| [p[0] >> 4, p[2] >> 4] == chunk)
            .copied()
            .collect()
    });
    gone.into_iter().for_each(forget);
}

/// Every model is baked anew: so are the curves.
pub(super) fn models_baked(host: &dyn ClientHost) {
    SEE_THROUGH.take();
    for (pos, track) in TRACKS.take() {
        take_out(track.held.unwrap_or_default());
        received(host, pos, &track.tag);
    }
}

pub(super) fn reset() {
    TRACKS.take();
    STALE.take();
    HEIGHT.take();
    change(HashMap::clear);
}

/// A curve that a section can't show as the game shows its models: part of it lies over or under
/// the level, or a model of an addon's is see-through, tinted or picked from several.
struct Unfit;

type Baked = HashMap<Pos, Vec<Piece>>;

fn bake(
    host: &dyn ClientHost,
    origin: Pos,
    curve: &Saved,
    (track, girders): (tracks::Models, tracks::Models),
) -> Result<Baked, Unfit> {
    let mut models: Vec<(BlockState, Vec<ModelFace>)> = Vec::new();
    let mut out = Baked::new();
    let mut fits = true;
    let curves = std::slice::from_ref(curve);
    tracks::each_piece(origin, curves, track, girders, |state, m| {
        if !fits {
            return;
        }
        if !models.iter().any(|(s, _)| *s == state) {
            let own = track.iter().chain(&girders).any(|b| *b == Some(state));
            let Some(faces) = model(host, state, own) else {
                fits = false;
                return;
            };
            models.push((state, faces));
        }
        if let Some((_, faces)) = models.iter().find(|(s, _)| *s == state) {
            lay(origin, faces, m, &mut out);
        }
    });
    if fits && out.keys().all(|at| in_level(host, origin, at[1])) {
        Ok(out)
    } else {
        Err(Unfit)
    }
}

struct ModelFace {
    sprite: Arc<str>,
    corners: [Corner; 4],
    shade: bool,
    argb: u32,
    emission: u8,
}

/// The faces of `state`'s model, unless they are not all solid ones without a tint, or there are
/// several models to pick from. Create's `own` are solid, but for a stray texel.
fn model(host: &dyn ClientHost, state: BlockState, own: bool) -> Option<Vec<ModelFace>> {
    let assets = host.render_assets();
    let keys = assets.block_state_models(state).ok()?;
    let mut keys = keys.iter();
    let (key, None) = (keys.next()?, keys.next()) else {
        return None;
    };
    let faces: Option<Vec<_>> = assets
        .baked_model(key)
        .ok()?
        .quads()
        .map(|q| {
            let sprite: Arc<str> = q.sprite.into();
            let argb = q.baked_argb.unwrap_or(u32::MAX);
            if q.tint_index >= 0 || argb >> 24 != 0xFF || (!own && see_through(host, &sprite)) {
                return None;
            }
            Some(ModelFace {
                sprite,
                corners: std::array::from_fn(|i| {
                    (q.positions[i].map(f64::from), q.uvs[i].map(f64::from))
                }),
                shade: q.shade,
                argb,
                emission: q.light_emission.min(15),
            })
        })
        .collect();
    faces.filter(|f| !f.is_empty())
}

/// Whether `sprite` has texels neither whole nor cut out; one the atlas lacks counts as such.
fn see_through(host: &dyn ClientHost, sprite: &Arc<str>) -> bool {
    if let Some(known) = SEE_THROUGH.with_borrow(|s| s.get(sprite).copied()) {
        return known;
    }
    let at = host
        .texture_sprites(&[&**sprite])
        .first()
        .copied()
        .flatten();
    let pixels = at.and_then(|at| host.render_assets().atlas_sprite_pixels(at).ok());
    let found = pixels.is_none_or(|p| {
        let (texels, _) = p.rgba.as_chunks::<4>();
        texels.iter().any(|t| !matches!(t[3], 0 | 255))
    });
    SEE_THROUGH.with_borrow_mut(|s| s.insert(sprite.clone(), found));
    found
}

fn in_level(host: &dyn ClientHost, origin: Pos, section: i32) -> bool {
    let known = HEIGHT.with_borrow_mut(|h| {
        if h.is_none() {
            *h = host
                .level(host.dimension())
                .and_then(|l| l.chunk_ref(host, [origin[0] >> 4, origin[2] >> 4]))
                .and_then(|c| c.snapshot(host))
                .map(|s| s.min_y() >> 4..(s.min_y() + s.height()) >> 4);
        }
        h.clone()
    });
    known.is_none_or(|h| h.contains(&section))
}

/// Adds a model's `faces`, put where `m` has them from `origin`, to the sections they lie in.
fn lay(origin: Pos, faces: &[ModelFace], m: &Mat4, out: &mut Baked) {
    let at = |v: [f64; 3]| {
        [0, 1, 2].map(|r| {
            let turned: f64 = (0..3).map(|c| f64::from(m[c][r]) * v[c]).sum();
            f64::from(origin[r]) + f64::from(m[3][r]) + turned
        })
    };
    let lit_at = at([0.5; 3]).map(|v| v.floor() as i32);
    let mut parts: HashMap<Pos, Vec<Face>> = HashMap::new();
    for f in faces {
        let corners = f.corners.map(|(p, uv)| (at(p), uv));
        let color = |lamps| {
            let bright = if f.shade {
                section_cut::shade(&corners, lamps)
            } else {
                1.0
            };
            section_cut::dimmed(f.argb, bright)
        };
        let (color, nether) = (color(Lamps::Above), color(Lamps::Nether));
        section_cut::cut(corners, &mut |p| {
            parts.entry(p.section).or_default().push(Face {
                sprite: f.sprite.clone(),
                quad: SectionQuad {
                    positions: p.positions,
                    uvs: p.uvs,
                    color,
                    light: [f.emission; 2],
                    translucent: false,
                },
                nether,
            });
        });
    }
    for (at, faces) in parts {
        out.entry(at).or_default().push(Piece { lit_at, faces });
    }
}

/// As if the sections had a curve of the track at `pos`.
#[cfg(test)]
pub(in crate::glue) fn hold(pos: Pos) {
    let track = Track {
        tag: Tag::Byte(0),
        held: Some(Vec::new()),
    };
    TRACKS.with_borrow_mut(|t| t.insert(pos, track));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::saved::curves_to_nbt;

    const POS: Pos = [15, 64, 0];

    /// What the sections hold is one for all threads.
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn curve(to: Pos) -> Saved {
        let ends = [POS[0], POS[1], POS[2], to[0], to[1], to[2]];
        Saved::from_numbers(ends, std::array::from_fn(|i| i as f64))
    }

    /// The curve has one piece in the section of each of its ends.
    fn baked(c: &Saved) -> Baked {
        let piece = |at: Pos| Piece {
            lit_at: at,
            faces: Vec::new(),
        };
        [c.from, c.to]
            .map(|p| (p.map(|v| v >> 4), vec![piece(p)]))
            .into()
    }

    /// How many curves were asked for as the track came with those to `ends`.
    fn came(ends: &[Pos], fits: bool) -> usize {
        let tag = curves_to_nbt(&ends.iter().map(|&e| curve(e)).collect::<Vec<_>>());
        let mut asked = 0;
        update(POS, &tag, &mut |c| {
            asked += 1;
            if fits { Ok(baked(c)) } else { Err(Unfit) }
        });
        asked
    }

    fn ends() -> Option<Vec<Pos>> {
        let mut out = Vec::new();
        far_ends(POS, &mut |p| out.push(p)).then_some(out)
    }

    fn drawn() -> Vec<(Pos, usize)> {
        let all = SECTIONS.read().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<_> = (all.iter().flatten())
            .map(|(at, drawn)| (*at, drawn.len()))
            .collect();
        out.sort_unstable();
        assert_eq!(all.is_some(), ANY.load(Ordering::Acquire));
        out
    }

    fn stale() -> Vec<Pos> {
        let mut out: Vec<_> = STALE.take().into_iter().collect();
        out.sort_unstable();
        out
    }

    const NEAR: Pos = [0, 4, 0];
    const EAST: Pos = [1, 4, 0];
    const SOUTH: Pos = [0, 4, 1];

    #[test]
    fn only_the_sections_of_a_changed_curve_are_built_again() {
        let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        reset();
        let (east, south) = ([30, 64, 5], [5, 64, 30]);
        assert_eq!(came(&[east], true), 1);
        assert_eq!(stale(), [NEAR, EAST]);
        assert_eq!(ends(), Some(vec![east]));

        assert_eq!(came(&[east], true), 0);
        assert_eq!(stale(), Vec::<Pos>::new());

        assert_eq!(came(&[east, south], true), 1);
        assert_eq!(stale(), [NEAR, SOUTH]);
        assert_eq!(drawn(), [(NEAR, 2), (SOUTH, 1), (EAST, 1)]);
        assert_eq!(ends(), Some(vec![east, south]));

        came(&[south], true);
        assert_eq!(stale(), [NEAR, EAST]);
        assert_eq!(drawn(), [(NEAR, 1), (SOUTH, 1)]);

        came(&[], true);
        assert_eq!((stale(), drawn()), (vec![NEAR, SOUTH], vec![]));
        assert!(TRACKS.with_borrow(HashMap::is_empty));
    }

    #[test]
    fn a_track_with_a_curve_that_sections_can_t_show_draws_them_all_itself() {
        let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        reset();
        came(&[[30, 64, 5]], true);
        stale();
        came(&[[30, 64, 5], [5, 64, 30]], false);
        assert_eq!((stale(), drawn()), (vec![NEAR, EAST], vec![]));
        assert!(!holds(POS));
        assert_eq!(ends(), None);
        // It isn't tried again and again.
        assert_eq!(came(&[[30, 64, 5], [5, 64, 30]], false), 0);
    }

    #[test]
    fn a_curve_goes_everywhere_with_its_track_s_chunk() {
        let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        reset();
        came(&[[30, 64, 5]], true);
        stale();
        chunk_unloaded([1, 0]);
        assert_eq!(drawn(), [(NEAR, 1), (EAST, 1)]);
        chunk_unloaded([0, 0]);
        assert_eq!((stale(), drawn()), (vec![NEAR, EAST], vec![]));

        came(&[[30, 64, 5]], true);
        reset();
        assert_eq!((stale(), drawn()), (vec![], vec![]));
    }

    #[test]
    fn a_piece_over_a_border_lies_in_both_sections_with_one_light() {
        let mut m = [[0.0; 4]; 4];
        (0..4).for_each(|i| m[i][i] = 1.0);
        m[3][0] = 0.75;
        let corners =
            [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]].map(|[x, z]| ([x, 1.0, z], [x, z]));
        let face = ModelFace {
            sprite: "create:block/x".into(),
            corners,
            shade: true,
            argb: u32::MAX,
            emission: 3,
        };
        let mut out = Baked::new();
        lay(POS, &[face], &m, &mut out);
        assert_eq!(out.len(), 2);
        for at in [NEAR, EAST] {
            let [piece] = &out[&at][..] else {
                panic!("one piece in {at:?}")
            };
            assert_eq!((piece.lit_at, piece.faces.len()), ([16, 64, 0], 1));
            let face = &piece.faces[0];
            assert_eq!(face.quad.light, [3, 3]);
            assert_eq!(face.quad.color, u32::MAX);
            assert_ne!(face.nether, u32::MAX);
            assert!(face.quad.positions.iter().all(|p| p[1] == 1.0));
        }
    }
}
