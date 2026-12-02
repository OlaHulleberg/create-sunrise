//! Carriages as players see them (`CarriageContraptionEntityRenderer`, `CarriageContraptionVisual`,
//! `StandardBogeyVisual`): one client renderer on each level's `create:carriage_contraption`
//! stand-in draws the carriage's blocks, its block entities and actors, then its bogeys.
//!
//! The server syncs each stand-in the blocks of its carriage as they are carried (`sync`, the
//! same rows a bearing's structure sends, `draw::blocks_tags`). A client tick records what they
//! draw (`client_tick`, `draw::draw_blocks` into a `Recorder`: `renderBlockEntities` reads the
//! level, which `submit` cannot), and `submit` replays the recording under the pose the client's
//! train store gives (`client::carriage_now`), with the portal's cutoff (`isHiddenInPortal`: the
//! blocks it hides are left out of the recording, a bogey over the seam is not drawn). A carriage
//! with nothing moving in it is recorded once; one with actors, controls, a burner or block
//! entity data is recorded again each tick, so its actors advance by ticks, not by frames.

use super::super::contraptions::actor_draw::{self, Drawing, Motion, Parts, View};
use super::super::contraptions::colliders::{self, Owner};
use super::super::contraptions::draw::{self, Drawn, Lighting, WorldPose};
use super::super::contraptions::recorded::{Recorder, Recording};
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::client::{self, Standing};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, BlockEntityDrawContext,
    ClientHost, Compound, EntityRenderState, EntityRenderer, Holder, Registrar, Tag,
};
use create_engine::trains::{BogeySize, LocalRange, block_coord};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

const UP: [f32; 3] = [0.0, 1.0, 0.0];

/// Ticks a carriage may go unseen before its recording is dropped.
const UNSEEN_TICKS: u64 = 40;

/// The key of the carriage an entity of the type draws, issued by `register`.
static CARRIED: RwLock<Option<AttachmentKey<Option<Arc<Shown>>>>> = RwLock::new(None);

fn issued() -> Option<AttachmentKey<Option<Arc<Shown>>>> {
    CARRIED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What a stand-in draws: which carriage of which train, the number of this version of its
/// blocks, and the blocks as `draw::blocks_tags` writes them.
pub struct Shown {
    train: u32,
    car: usize,
    rev: i32,
    data: Compound,
}

const CODEC: AttachmentCodec<Option<Arc<Shown>>> = AttachmentCodec {
    encode: |shown| Ok(shown.as_ref().ok_or(AttachmentError::Decode)?.data.clone()),
    decode: |data| Shown::decode(data).map(|s| Some(Arc::new(s))),
};

impl Shown {
    fn decode(data: &Compound) -> Result<Shown, AttachmentError> {
        let int = |key: &str| match data.get(&key.into()) {
            Some(Tag::Int(v)) => Ok(*v),
            _ => Err(AttachmentError::Decode),
        };
        Ok(Shown {
            train: int("Train")?.cast_unsigned(),
            car: usize::try_from(int("Car")?).map_err(|_| AttachmentError::Decode)?,
            rev: int("Rev")?,
            data: data.clone(),
        })
    }
}

/// Declares the stand-in's synced carriage.
pub fn register(r: &mut dyn Registrar) {
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:carried_carriage", || None::<Arc<Shown>>)
            .serialize(CODEC)
            .sync(CODEC),
    ) {
        Ok(key) => *CARRIED.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring the carried carriage: {e:?}"),
    }
}

pub fn renderers(renderers: &mut dyn crate::platform::EntityRenderers) {
    renderers.register(colliders::CARRIAGE.to_owned(), Arc::new(Renderer));
}

// ---------------------------------------------------------------------------------------------
// Server

thread_local! {
    /// What each carriage's stand-in was last given, by level, train and carriage: the stand-in's
    /// entity and its blocks' hash.
    static SYNCED: RefCell<HashMap<(usize, u32, usize), (u32, u64)>> = RefCell::new(HashMap::new());
}

static REVISION: AtomicI32 = AtomicI32::new(1);

/// The world closed.
pub fn forget() {
    SYNCED.with_borrow_mut(HashMap::clear);
}

/// After the carriage's stand-in was placed (`colliders::place`): clients in the level get its
/// blocks (`blocks`, hashing to `hash`) when the stand-in is new or they changed.
pub fn sync(
    lv: &mut ServerLevel<'_>,
    train: u32,
    car: usize,
    hash: u64,
    blocks: impl FnOnce() -> Vec<([i32; 3], u32)>,
) {
    let dim = lv.dim;
    let (Some(carrier), Some(key)) = (
        colliders::carrier(dim, Owner::Carriage(train, car)),
        issued(),
    ) else {
        return;
    };
    let stamp = (carrier.id(), hash);
    if SYNCED.with_borrow(|s| s.get(&(dim, train, car)) == Some(&stamp)) {
        return;
    }
    SYNCED.with_borrow_mut(|s| s.insert((dim, train, car), stamp));
    let mut data = Compound::new();
    draw::blocks_tags(
        &mut data,
        "",
        lv,
        super::cargo::key(train, car),
        &blocks(),
        super::car_text,
    );
    data.insert("Train".into(), Tag::Int(train.cast_signed()));
    data.insert(
        "Car".into(),
        Tag::Int(i32::try_from(car).unwrap_or(i32::MAX)),
    );
    data.insert(
        "Rev".into(),
        Tag::Int(REVISION.fetch_add(1, Ordering::Relaxed)),
    );
    // A carriage whose blocks do not fit a synced attachment is not drawn.
    match Shown::decode(&data) {
        Ok(shown) => {
            if let Err(e) = key.set(
                &mut *lv.host,
                Holder::Entity(carrier.id()),
                Some(Arc::new(shown)),
            ) {
                crate::create_log!(
                    "[create] carriage {car} of train {train} cannot be drawn: {e:?}"
                );
            }
        }
        Err(e) => crate::create_log!("[create] carriage {car} of train {train}: {e:?}"),
    }
}

/// Carriages that are no longer posed in level `dim` (`live`) are forgotten.
pub fn prune(dim: usize, live: impl Fn(u32, usize) -> bool) {
    SYNCED.with_borrow_mut(|s| s.retain(|k, _| k.0 != dim || live(k.1, k.2)));
}

/// Carriage `car` of train `train` changed a block (a door opened): its stand-ins are given its
/// blocks again next tick.
pub fn refresh(train: u32, car: usize) {
    SYNCED.with_borrow_mut(|s| s.retain(|k, _| (k.1, k.2) != (train, car)));
}

/// A carriage manages an entity in level `dim` while its stand-in is there
/// (`Carriage.manageEntities`; the level's entity is none while its chunk is not loaded).
pub fn set_shown(dim: usize) {
    with_world(|w| {
        for t in &mut w.railway.trains {
            for (c, list) in t.train.presence.iter_mut().enumerate() {
                if let Some(d) = list.iter_mut().find(|d| d.dim == dim) {
                    d.shown = colliders::carrier(dim, Owner::Carriage(t.id, c)).is_some();
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Client

/// What this client keeps for a stand-in it has seen.
struct Entry {
    /// The version of its blocks last taken up.
    rev: Option<i32>,
    /// The client tick it was last drawn in.
    seen: u64,
    recording: Option<Recording>,
}

/// `submit` may run off the hook thread, so what it reads is shared.
struct Shared {
    tick: u64,
    entries: BTreeMap<u32, Entry>,
    /// Stand-ins whose blocks changed or came, for the next tick to record.
    queued: BTreeMap<u32, Arc<Shown>>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    tick: 0,
    entries: BTreeMap::new(),
    queued: BTreeMap::new(),
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// A stand-in's blocks as the client tick draws them.
struct Parsed {
    shown: Arc<Shown>,
    /// The blocks that show (the portal's cutoff leaves the others out).
    blocks: Vec<Drawn>,
    /// Whether anything in them moves: actors, controls, a blaze burner, block entity data.
    animated: bool,
    /// The cutoff the blocks were taken for; none until recorded.
    range: Option<LocalRange>,
}

thread_local! {
    static PARSED: RefCell<HashMap<u32, Parsed>> = RefCell::new(HashMap::new());
}

/// Where a carriage's actors keep their state: a place of its own, far from any structure's
/// anchor (blocks drawn riding read their position from it, with a block's offset and far up).
fn anchor(train: u32, car: usize) -> [i32; 3] {
    [
        (train % 400_000) as i32 * 4096,
        (car % 400_000) as i32 * 4096,
        0,
    ]
}

/// The client left its world.
pub fn reset() {
    let mut s = shared();
    s.entries.clear();
    s.queued.clear();
    PARSED.with_borrow_mut(HashMap::clear);
}

/// Each client tick: stand-ins that came or changed have their blocks taken up, and what
/// moves is recorded again (`renderBlockEntities`, `ActorVisual`s).
pub fn client_tick(host: &dyn ClientHost) {
    let (queued, stale) = {
        let mut s = shared();
        s.tick += 1;
        let tick = s.tick;
        let stale: Vec<u32> = s
            .entries
            .iter()
            .filter(|(_, e)| tick - e.seen > UNSEEN_TICKS)
            .map(|(id, _)| *id)
            .collect();
        for id in &stale {
            s.entries.remove(id);
        }
        (std::mem::take(&mut s.queued), stale)
    };
    let (level, seconds) = (host.level(host.dimension()), client::clock());
    let game_time = level.as_ref().map_or(0, |l| l.game_time(host));
    let camera = host.camera().map(|c| c.position);
    PARSED.with_borrow_mut(|parsed| {
        for id in stale {
            if let Some(p) = parsed.remove(&id) {
                actor_draw::client_forget(anchor(p.shown.train, p.shown.car));
            }
        }
        for (id, shown) in queued {
            parsed.insert(
                id,
                Parsed {
                    shown,
                    blocks: Vec::new(),
                    animated: false,
                    range: None,
                },
            );
        }
        for (id, p) in parsed.iter_mut() {
            let (train, car) = (p.shown.train, p.shown.car);
            let Some(now) = client::carriage_now(train, car, seconds, 0.0) else {
                continue;
            };
            if p.range != Some(now.range) {
                let heading = now.frame.heading;
                p.blocks = draw::drawn_blocks(host, &p.shown.data, "");
                p.blocks.retain(|b| {
                    !now.range
                        .hides(block_coord(heading, b.at.map(|v| v as i32)))
                });
                p.animated = p.blocks.iter().any(|b| {
                    b.entity.is_some()
                        || b.create.is_some_and(|(block, _)| {
                            block == create_engine::Block::Controls
                                || block == create_engine::Block::BlazeBurner
                                || actor_draw::draws(block)
                        })
                });
                p.range = Some(now.range);
            } else if !p.animated
                && shared()
                    .entries
                    .get(id)
                    .is_some_and(|e| e.recording.is_some())
            {
                continue;
            }
            let cell = now.frame.pivot.map(|v| v.floor() as i32);
            let light = WorldPose::translated(cell, [0.0; 3]).light(host, level.as_ref(), [0.0; 3]);
            let mut recorder = Recorder::new(host, light, game_time, game_time as f64);
            let view = View::default();
            let frame = actor_draw::Frame {
                anchor: anchor(train, car),
                view: &view,
                motion: Motion::Carriage {
                    frame: now.frame,
                    per_tick: now.per_tick,
                    backwards: now.backwards,
                    drive: super::controls::driving(train, car),
                },
                now: game_time as f64,
                partial: 0.0,
                camera,
                elevator: None,
            };
            draw::draw_blocks(
                host,
                &mut recorder,
                anchor(train, car),
                &p.blocks,
                Some(&frame),
                Lighting::Host,
            );
            if let Some(e) = shared().entries.get_mut(id) {
                e.recording = Some(recorder.finish());
            }
        }
    });
}

/// `Frame::to_world`'s turn, tilting about the side of the train's heading by the pitch
/// (`actor_pose`'s tilt).
fn tilt(draw: &mut dyn BlockEntityDrawContext, frame: &create_engine::train_controls::Frame) {
    let [hx, hz] = frame.heading.map(|h| h as f32);
    let pitch = frame.pitch as f32;
    if frame.heading[0] != 0 {
        draw.rotate_about([0.0, 0.0, 1.0], hx * pitch, [0.0; 3]);
    } else {
        draw.rotate_about([1.0, 0.0, 0.0], -hz * pitch, [0.0; 3]);
    }
}

/// The carriage's blocks' recording replayed where the carriage stands: `Frame::to_world`, that
/// is, the pivot, the yaw, the tilt, and the carriage's space (block `o` spans `o` to `o + 1`,
/// from the leading bogey's block, a block over the pivot and its centre over it). `position` is
/// where the entity stands, where the pose starts.
fn draw_blocks(
    draw: &mut dyn BlockEntityDrawContext,
    position: [f64; 3],
    standing: &Standing,
    blocks: &Recording,
) {
    let f = &standing.frame;
    draw.push();
    draw.translate(std::array::from_fn(|i| (f.pivot[i] - position[i]) as f32));
    draw.rotate_about(UP, f.yaw as f32, [0.0; 3]);
    tilt(draw, f);
    draw.translate([-0.5, 1.0, -0.5]);
    blocks.replay(draw);
    draw.pop();
}

/// `CarriageContraptionEntityRenderer.render` for a carriage's bogeys: each posed where its
/// anchor is, turned as its track runs (the heading's quarter from the partials, which run
/// along z), its wheels turned.
fn draw_bogey(draw: &mut dyn BlockEntityDrawContext, position: [f64; 3], b: &client::Bogey) {
    let f = &b.frame;
    draw.push();
    draw.translate(std::array::from_fn(|i| (f.pivot[i] - position[i]) as f32));
    draw.rotate_about(UP, f.yaw as f32, [0.0; 3]);
    tilt(draw, f);
    let quarter = f64::from(f.heading[0])
        .atan2(f64::from(f.heading[1]))
        .to_degrees();
    draw.rotate_about(UP, quarter as f32, [0.0; 3]);
    draw.level_light();
    bogey_parts(&mut Drawing(draw), b.size, b.wheel as f32);
    draw.pop();
}

/// `StandardBogeyRenderer` (`Small`, `Large`): a bogey's parts with its wheels turned `angle`
/// degrees, posed from its anchor (Create's partials' origin): the two shafts along it, then a
/// small bogey's frame and wheels a block before and behind, or a large one's two shafts across,
/// drive, belt, pistons sliding with the wheels, wheels a block up and pins going round on
/// them. The large bogey's belt texture does not scroll (`shiftUVScrolling`).
fn bogey_parts(p: &mut dyn Parts, size: BogeySize, angle: f32) {
    const X: [f32; 3] = [1.0, 0.0, 0.0];
    const Z: [f32; 3] = [0.0, 0.0, 1.0];
    for i in [0.0, 1.0] {
        p.push();
        p.translate([-0.5, 0.25, -i]);
        p.rotate_about(Z, angle, [0.5; 3]);
        p.part("part_shaft", "south");
        p.pop();
    }
    match size {
        BogeySize::Small => {
            p.part("part_bogey_frame", "up");
            for side in [1.0, -1.0] {
                p.push();
                p.translate([0.0, 12.0 / 16.0, side]);
                p.rotate_about(X, angle, [0.0; 3]);
                p.part("part_bogey_wheel", "up");
                p.pop();
            }
        }
        BogeySize::Large => {
            for z in [0.5, -1.5] {
                p.push();
                p.translate([-0.5, 0.25, z]);
                p.rotate_about(X, angle, [0.5; 3]);
                p.part("part_shaft", "east");
                p.pop();
            }
            p.part("part_bogey_drive", "up");
            p.part("part_bogey_drive_belt", "up");
            p.push();
            p.translate([0.0, 0.0, 0.25 * angle.to_radians().sin()]);
            p.part("part_bogey_piston", "up");
            p.pop();
            p.push();
            p.translate([0.0, 1.0, 0.0]);
            p.rotate_about(X, angle, [0.0; 3]);
            p.part("part_bogey_drive_wheel", "up");
            p.translate([0.0, 0.25, 0.0]);
            p.rotate_about(X, -angle, [0.0; 3]);
            p.part("part_bogey_pin", "up");
            p.pop();
        }
    }
}

struct Renderer;

impl EntityRenderer for Renderer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(key) = issued() else {
            return Ok(());
        };
        let Some(shown) = entity
            .attachments
            .as_ref()
            .and_then(|a| a.get(&key).ok().flatten())
            .and_then(Option::as_ref)
        else {
            return Ok(());
        };
        let mut s = shared();
        let tick = s.tick;
        let entry = s.entries.entry(entity.id).or_insert(Entry {
            rev: None,
            seen: tick,
            recording: None,
        });
        entry.seen = tick;
        let new = entry.rev != Some(shown.rev);
        if new {
            entry.rev = Some(shown.rev);
        }
        let recording = entry.recording.is_some();
        if new {
            s.queued.insert(entity.id, shown.clone());
        }
        // A carriage not in this level, or one whose blocks are not taken up yet, draws nothing
        // (the bogeys go with it: they are drawn by the same pose).
        let seconds = client::clock() + f64::from(entity.partial) * 0.05;
        let Some(standing) = client::carriage_now(shown.train, shown.car, seconds, entity.partial)
        else {
            return Ok(());
        };
        if recording && let Some(r) = s.entries.get(&entity.id).and_then(|e| e.recording.as_ref()) {
            draw_blocks(draw, entity.position, &standing, r);
        }
        for b in standing.bogeys.iter().flatten() {
            draw_bogey(draw, entity.position, b);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::FakeHost;
    use create_engine::train_controls::Frame;

    fn standing(frame: Frame) -> Standing {
        Standing {
            frame,
            range: LocalRange::WHOLE,
            per_tick: [0.0; 3],
            backwards: false,
            bogeys: [None, None],
        }
    }

    /// A recording of one block's quad, as `draw_blocks` makes one.
    fn block_recording(host: &FakeHost) -> Recording {
        let mut r = Recorder::new(host, 0, 0, 0.0);
        r.level_light();
        r.push();
        r.translate([1.0, 0.0, 0.0]);
        r.quad(
            "create:block/casing",
            [[0.0; 3]; 4],
            [0.0, 0.0, 16.0, 16.0],
            0xFFFFFF,
        );
        r.pop();
        r.finish()
    }

    #[test]
    fn a_recorded_carriage_replays_at_its_pivot_turned_and_tilted_as_to_world_has_it() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        // A train assembled facing +x, its carriage's pivot 3 blocks east and 2 up of the
        // entity, turned 90 degrees and climbing 10: `to_world` is the pivot, then the yaw
        // about up, then the tilt about the side (+z) by `heading.x * pitch`, of the block
        // space moved to its leading bogey's block.
        let frame = Frame {
            pivot: [13.0, 66.0, 20.0],
            yaw: 90.0,
            pitch: 10.0,
            heading: [1, 0],
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        draw_blocks(&mut out, [10.0, 64.0, 20.0], &standing(frame), &blocks);
        assert_eq!(
            out.finish().lines(),
            [
                "push",
                "translate [3.0, 2.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 90 [0.0, 0.0, 0.0]",
                "rotate [0.0, 0.0, 1.0] 10 [0.0, 0.0, 0.0]",
                "translate [-0.5, 1.0, -0.5]",
                "level_light",
                "push",
                "translate [1.0, 0.0, 0.0]",
                "quad create:block/casing [0.0, 0.0, 16.0, 16.0] 0xffffff",
                "pop",
                "pop",
            ]
        );
    }

    #[test]
    fn a_carriage_heading_south_or_west_tilts_about_its_own_side() {
        let host = FakeHost::new();
        let blocks = block_recording(&host);
        let tilted = |heading: [i32; 2]| {
            let frame = Frame {
                pivot: [0.0; 3],
                yaw: 0.0,
                pitch: 10.0,
                heading,
            };
            let mut out = Recorder::new(&host, 0, 0, 0.0);
            draw_blocks(&mut out, [0.0; 3], &standing(frame), &blocks);
            out.finish().lines()[3].clone()
        };
        // `Frame::tilt` turns about `(-hz, 0, hx)`.
        assert_eq!(tilted([0, 1]), "rotate [1.0, 0.0, 0.0] -10 [0.0, 0.0, 0.0]");
        assert_eq!(tilted([0, -1]), "rotate [1.0, 0.0, 0.0] 10 [0.0, 0.0, 0.0]");
        assert_eq!(
            tilted([-1, 0]),
            "rotate [0.0, 0.0, 1.0] -10 [0.0, 0.0, 0.0]"
        );
    }

    #[test]
    fn a_bogey_is_posed_at_its_anchor_turned_to_the_heading_with_its_wheels_turned() {
        let host = FakeHost::new();
        let bogey = client::Bogey {
            size: BogeySize::Small,
            frame: Frame {
                pivot: [5.0, 65.0, 7.0],
                yaw: 180.0,
                pitch: 0.0,
                heading: [0, 1],
            },
            wheel: -30.0,
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        draw_bogey(&mut out, [4.0, 64.0, 7.0], &bogey);
        let lines = out.finish().lines();
        assert_eq!(
            lines[..6],
            [
                "push",
                "translate [1.0, 1.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 180 [0.0, 0.0, 0.0]",
                "rotate [1.0, 0.0, 0.0] -0 [0.0, 0.0, 0.0]",
                "rotate [0.0, 1.0, 0.0] 0 [0.0, 0.0, 0.0]",
                "level_light",
            ]
        );
        // The first shaft, turned by the wheels' angle about its own middle.
        assert!(lines.contains(&"rotate [0.0, 0.0, 1.0] -30 [0.5, 0.5, 0.5]".to_owned()));
    }

    #[test]
    fn a_carriage_is_synced_with_its_train_and_car() {
        let mut data = Compound::new();
        data.insert("Train".into(), Tag::Int(-5));
        data.insert("Car".into(), Tag::Int(2));
        data.insert("Rev".into(), Tag::Int(9));
        let shown = Shown::decode(&data).expect("decodes");
        assert_eq!(
            (shown.train, shown.car, shown.rev),
            ((-5i32).cast_unsigned(), 2, 9)
        );
        assert_eq!(
            (CODEC.encode)(&Some(Arc::new(shown))).ok(),
            Some(data.clone())
        );
        data.remove(&"Car".into());
        assert!(Shown::decode(&data).is_err());
    }
}
