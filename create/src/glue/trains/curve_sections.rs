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
    /// The ticks its block entity, which drew them till now, does so yet: the sections aren't
    /// built at once.
    handed: u8,
}

/// See [`Track::handed`].
const HANDED: u8 = 20;

thread_local! {
    static TRACKS: RefCell<HashMap<Pos, Track>> = RefCell::default();
    /// The sections to be built anew.
    static STALE: RefCell<HashSet<Pos>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// Whether each sprite is see-through.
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
    let handed = (old.as_ref()).map_or(0, |t| if t.held.is_none() { HANDED } else { t.handed });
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
    let track = Track { tag, held, handed };
    TRACKS.with_borrow_mut(|t| t.insert(pos, track));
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

/// Whether the block entity at `pos` draws its curves yet, though the sections have them.
pub(super) fn handing_over(pos: Pos) -> bool {
    TRACKS.with_borrow(|t| t.get(&pos).is_some_and(|t| t.handed > 0))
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
    TRACKS
        .with_borrow_mut(|t| (t.values_mut()).for_each(|t| t.handed = t.handed.saturating_sub(1)));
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
    change(HashMap::clear);
}

/// A curve that a section can't show as the game shows its models: part of it lies over or under
/// the level, or a model, by an addon or a resource pack, is half see-through, tinted, picked
/// from several or has texture coordinates past its sprite.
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
            let Some(faces) = model(host, state) else {
                fits = false;
                return;
            };
            models.push((state, faces));
        }
        if let Some((_, faces)) = models.iter().find(|(s, _)| *s == state) {
            lay(origin, faces, m, &mut out);
        }
    });
    if fits && out.keys().all(|at| in_level(host, at[1])) {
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

/// The faces of `state`'s model, unless they are not all solid ones without a tint and within their
/// sprite, or there are several models to pick from.
fn model(host: &dyn ClientHost, state: BlockState) -> Option<Vec<ModelFace>> {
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
            let past = |&v: &f32| !section_cut::on_sprite(v.into());
            let blended = argb >> 24 != 0xFF || see_through(host, &sprite);
            if q.tint_index >= 0 || blended || q.uvs.iter().flatten().any(past) {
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

/// [`section_cut::see_through`] of `sprite`; one the atlas lacks counts as such.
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
        section_cut::see_through(texels.iter().map(|t| t[3]))
    });
    SEE_THROUGH.with_borrow_mut(|s| s.insert(sprite.clone(), found));
    found
}

fn in_level(host: &dyn ClientHost, section: i32) -> bool {
    let level = host.level(host.dimension());
    (level.and_then(|l| l.height(host)))
        .is_none_or(|(low, height)| (low >> 4..(low + height) >> 4).contains(&section))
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
        handed: 0,
    };
    TRACKS.with_borrow_mut(|t| t.insert(pos, track));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics::TYPE;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::railway::Trains;
    use crate::glue::trains::saved::curves_to_nbt;
    use crate::glue::trains::test_server::{
        AIR, MIN_Y, STONE, TOP_Y, TRACK_XO_TURN, TestFace, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;
    use crate::platform::__private::game::RegistrationContextNew as _;
    use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
    use crate::platform::{
        BlockAndTintGetter, BlockEntityClientReadAccess, BlockEntityClientReadScope,
        BlockEntityDataSource, BlockEntityDrawContext, BlockEntityReadView, BlockEntityTypeKey,
        Compound, DetachedBlockEntityData, LevelHost as _, RegistrationContext,
        SectionGeometryRegistry, dispatch_add_section_geometry,
        dispatch_block_entity_data_received, dispatch_block_entity_submit,
    };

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
        // Until the sections are built, the track draws what it drew.
        assert!(!handing_over(POS));
        came(&[[30, 64, 5]], true);
        assert!(holds(POS) && handing_over(POS));
        came(&[[30, 64, 5], [5, 64, 30]], true);
        assert!(handing_over(POS));
    }

    /// Runs `run` with a client that has Create's track.
    fn client(test: &str, run: impl FnOnce(&mut TestServer)) {
        let test = format!("glue::trains::curve_sections::tests::{test}");
        isolated_assembly(&test, || {
            let pieces = [
                ("create:part_track_tie[facing=south]", 0),
                ("create:part_track_segment_left[facing=south]", 0),
                ("create:part_track_segment_right[facing=south]", 0),
            ];
            let (mut s, world) = TestServer::with_create(&pieces, &[]);
            resolve_block_entity_types([TYPE], |_| Some(())).unwrap();
            with_test_world(world, || run(&mut s));
        });
    }

    /// The data of a track at `from` with a level turn of `by` blocks.
    fn turn(from: Pos, by: i32) -> Compound {
        let [x, y, z] = from.map(f64::from);
        let d = f64::from(by);
        let ends = [
            from[0],
            from[1],
            from[2],
            from[0] + by,
            from[1],
            from[2] + by,
        ];
        #[rustfmt::skip]
        let numbers = [
            x + 1.0, y, z + 0.5, x + d + 0.5, y, z + d,
            1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0,
        ];
        let curves = curves_to_nbt(&[Saved::from_numbers(ends, numbers)]);
        Compound::from([(tracks::CURVES.into(), curves)])
    }

    /// The track at a place, whose data the server sent.
    struct Sent<'a>(&'a TestServer, Pos, &'a Compound);

    impl BlockEntityClientReadAccess for Sent<'_> {
        fn route_kind(&self) -> Option<&str> {
            Some(TYPE)
        }

        fn route_kind_key(&self) -> Option<BlockEntityTypeKey> {
            block_entity_type_key(TYPE)
        }

        fn with_view(&self, f: &mut dyn FnMut(BlockEntityReadView<'_>)) {
            let entity = self.0.level_view().block_entity(self.1).unwrap();
            let data = DetachedBlockEntityData::new(TYPE, self.2);
            f(BlockEntityReadView::new(
                entity,
                self.0.blocks[&self.1],
                &data,
            ));
        }

        fn host(&self) -> &dyn ClientHost {
            self.0
        }
    }

    /// The track at `pos` comes with `data`.
    fn send(s: &mut TestServer, pos: Pos, data: &Compound) {
        s.place(pos, TRACK_XO_TURN);
        s.stand_entity(pos);
        s.set_entity_data(pos, data.clone());
        let sent = Sent(s, pos, data);
        let subject = BlockEntityClientReadScope::new(&sent);
        let source = BlockEntityDataSource::UpdatePacket;
        dispatch_block_entity_data_received(subject, source, data);
    }

    #[test]
    fn a_curve_that_comes_changes_or_goes_has_its_sections_built() {
        client(
            "a_curve_that_comes_changes_or_goes_has_its_sections_built",
            |s| {
                let tick = |s: &mut TestServer| {
                    s.dirtied.clear();
                    client_tick(s);
                    s.dirtied.sort_unstable();
                    (
                        drawn().iter().map(|(at, _)| *at).collect::<Vec<_>>(),
                        ends(),
                    )
                };
                send(s, POS, &turn(POS, 8));
                let (near, to) = tick(s);
                assert!(near.contains(&EAST));
                assert_eq!((to, &s.dirtied), (Some(vec![[23, 64, 8]]), &near));
                tick(s);
                assert!(s.dirtied.is_empty());

                // No word of these reaches it.
                s.set_entity_data(POS, turn(POS, 20));
                let (_, to) = tick(s);
                assert_eq!(to, Some(vec![[35, 64, 20]]));
                assert!(near.iter().all(|at| s.dirtied.contains(at)));
                s.set_entity_data(POS, Compound::new());
                assert_eq!(tick(s), (vec![], None));
                send(s, POS, &turn(POS, 8));
                s.place(POS, STONE);
                assert_eq!(tick(s), (vec![], None));
            },
        );
    }

    #[test]
    fn a_curve_that_sections_would_show_wrongly_is_left_to_its_track() {
        client(
            "a_curve_that_sections_would_show_wrongly_is_left_to_its_track",
            |s| {
                send(s, POS, &turn(POS, 8));
                assert!(holds(POS));
                let shown = |s: &mut TestServer, face| {
                    s.face = face;
                    models_baked(s);
                    holds(POS)
                };
                let whole = TestFace::default;
                assert!(!shown(s, TestFace { tint: 0, ..whole() }));
                assert!(shown(s, whole()));
                assert!(!shown(
                    s,
                    TestFace {
                        alpha: 110,
                        ..whole()
                    }
                ));
                assert!(shown(
                    s,
                    TestFace {
                        alpha: 0,
                        ..whole()
                    }
                ));
                let past = whole().uvs.map(|uv| uv.map(|v| v * 1.5));
                assert!(!shown(
                    s,
                    TestFace {
                        uvs: past,
                        ..whole()
                    }
                ));
                assert!(shown(s, whole()));

                for (y, inside) in [
                    (MIN_Y - 2, false),
                    (MIN_Y, true),
                    (TOP_Y - 1, true),
                    (TOP_Y + 1, false),
                ] {
                    let at = [0, y, 0];
                    send(s, at, &turn(at, 8));
                    assert_eq!(holds(at), inside, "at {y}");
                }
            },
        );
    }

    /// Counts what a block entity draws; its block has the crack `.2`.
    #[derive(Default)]
    struct Draws(usize, usize, Option<u8>);

    impl BlockEntityDrawContext for Draws {
        fn push(&mut self) {}
        fn pop(&mut self) {}
        fn translate(&mut self, _: [f32; 3]) {}
        fn rotate_about(&mut self, _: [f32; 3], _: f32, _: [f32; 3]) {}
        fn scale(&mut self, _: [f32; 3]) {}
        fn level_light(&mut self) {}
        fn crumbling(&mut self, _: bool) {}
        fn crumbling_stage(&self) -> Option<u8> {
            self.2
        }
        fn block(&mut self, _: BlockState) -> bool {
            self.0 += 1;
            true
        }
        fn keep(&mut self) {
            self.1 += 1;
        }
    }

    #[test]
    fn a_track_draws_only_what_the_sections_don_t_show() {
        client("a_track_draws_only_what_the_sections_don_t_show", |s| {
            let data = turn(POS, 8);
            // Whether the track draws its curve, and whether that is kept.
            let submit = |s: &TestServer, crack| {
                let mut draws = Draws(0, 0, crack);
                let entity = DetachedBlockEntityData::new(TYPE, &data);
                let state = s.blocks[&POS];
                dispatch_block_entity_submit(
                    s,
                    POS,
                    "create:track",
                    state,
                    entity.view(),
                    &mut draws,
                );
                (draws.0 > 0, draws.1 > 0)
            };
            send(s, POS, &data);
            assert_eq!(submit(s, None), (false, false));
            assert_eq!(submit(s, Some(3)), (true, false));

            let other = turn(POS, 9);
            s.face.tint = 0;
            send(s, POS, &other);
            assert_eq!(submit(s, None), (true, true));
            // The sections have it again, but aren't built yet.
            s.face.tint = -1;
            send(s, POS, &data);
            for _ in 0..HANDED {
                assert_eq!(submit(s, None), (true, false));
                client_tick(s);
            }
            assert_eq!(submit(s, None), (false, false));
        });
    }

    /// A section being built in a level lit by `sky`, whose lower faces have the brightness `down`.
    struct Building {
        air: BlockState,
        sky: i32,
        down: f32,
        quads: Vec<SectionQuad>,
    }

    impl BlockAndTintGetter for Building {
        fn block_state(&self, _: Pos) -> BlockState {
            self.air
        }
        fn fluid_state(&self, _: Pos) -> Option<crate::platform::FluidState> {
            None
        }
        fn brightness(&self, layer: LightLayer, pos: Pos) -> i32 {
            assert_eq!(pos, POS);
            if layer == LightLayer::Sky {
                self.sky
            } else {
                0
            }
        }
        fn raw_brightness(&self, _: Pos, _: i32) -> i32 {
            self.sky
        }
        fn can_see_sky(&self, _: Pos) -> bool {
            true
        }
        fn shade(&self, _: Direction) -> f32 {
            self.down
        }
        fn block_tint(&self, _: Pos, _: crate::platform::ColorResolver) -> u32 {
            u32::MAX
        }
        fn min_y(&self) -> i32 {
            MIN_Y
        }
        fn height(&self) -> i32 {
            TOP_Y + 1 - MIN_Y
        }
    }

    impl SectionGeometryContext for Building {
        fn level(&self) -> &dyn BlockAndTintGetter {
            self
        }
        fn add(&mut self, _: &str, quad: SectionQuad) -> bool {
            self.quads.push(quad);
            true
        }
        fn remaining(&self) -> u32 {
            1
        }
    }

    #[test]
    fn a_section_is_built_with_its_curves_in_the_light_of_the_moment() {
        client(
            "a_section_is_built_with_its_curves_in_the_light_of_the_moment",
            |s| {
                let tag = curves_to_nbt(&[curve([30, 64, 5])]);
                update(POS, &tag, &mut |_| {
                    let face = Face {
                        sprite: STONE.into(),
                        quad: SectionQuad {
                            positions: [[0.0; 3]; 4],
                            uvs: [[0.0; 2]; 4],
                            color: 1,
                            light: [3; 2],
                            translucent: false,
                        },
                        nether: 2,
                    };
                    let piece = Piece {
                        lit_at: POS,
                        faces: vec![face],
                    };
                    Ok([(NEAR, vec![piece])].into())
                });
                let mut all = SectionGeometryRegistry::default();
                dispatch_add_section_geometry(&RegistrationContext::new(), |l| {
                    all.register_listener(l)
                });
                let all = all.into_renderers();
                let build = |section: Pos, sky, down| {
                    let quads = Vec::new();
                    let air = s.state(AIR);
                    let mut context = Building {
                        air,
                        sky,
                        down,
                        quads,
                    };
                    for renderer in &all {
                        renderer.add(section.map(|v| v << 4), &mut context);
                    }
                    (context.quads.iter())
                        .map(|q| (q.color, q.light))
                        .collect::<Vec<_>>()
                };
                assert_eq!(build(NEAR, 15, 0.5), [(1, [15, 3])]);
                assert_eq!(build(NEAR, 2, 0.9), [(2, [3, 3])]);
                assert_eq!(build(EAST, 15, 0.5), []);
            },
        );
    }

    #[test]
    fn a_curve_goes_everywhere_with_its_track_s_chunk() {
        let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        reset();
        came(&[[30, 64, 5]], true);
        stale();
        Trains.client_chunk_unload([1, 0]);
        assert_eq!(drawn(), [(NEAR, 1), (EAST, 1)]);
        Trains.client_chunk_unload([0, 0]);
        assert_eq!((stale(), drawn()), (vec![NEAR, EAST], vec![]));

        came(&[[30, 64, 5]], true);
        Trains.client_reset();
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
