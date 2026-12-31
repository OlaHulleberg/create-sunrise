//! What a station draws besides its block (`StationRenderer`): its flag, raised while a train
//! stands at it or it is in assembly mode (`flag_on`, `flag_off`, `flag_assemble`, turned to the
//! track and swung up as `transformFlag` does), the station marker on its track
//! (`TrackTargetingBehaviour.render` of `track_overlay/station`), and in assembly mode the
//! assembly track's `track_overlay/assembling` where a bogey may go and where one is, blue and
//! green.
//!
//! The server keeps what clients need in the station's block entity data (`KEY`), refreshed
//! every ten ticks and when its train comes or goes. The flag is turned to the way the station
//! picked (`resolveFlagAngle`: the track's axis times `targetDirection`); a station with no pick
//! of its own (placed by a command, or saved before stations kept one) turns it by the assembly
//! direction last used, else the track's positive way. Markers stand where the pick is, turned
//! as `prepareTrackOverlay` turns them on straight, sloped or curved track, the server working
//! out the pose.
//! The flag's sounds (`CONTRAPTION_DISASSEMBLE` as it starts up, `CONTRAPTION_ASSEMBLE` as it
//! settles down) play from the station's client tick (`StationBlockEntity.tick`), whether or not
//! it is drawn.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::{Riding, Submit};
use crate::platform::{
    BlockEntityClientTickEvent, BlockEntityDrawContext, BlockEntityPart, BlockPart, ClientHost,
    Compound, Tag,
};
use create_engine::Block;
use create_engine::network::{Place, Target};
use create_engine::track::TrackShape;
use create_engine::track_target::{OverlayPose, assembly_yaw, curve_pose, straight_pose};
use std::cell::RefCell;
use std::collections::HashMap;

/// The block entity data key.
pub const KEY: &str = "create_station";

/// In a station's data only for the one drawn beside its screen: where the station stands, whose
/// flag it shows.
const SCREEN: &str = "create_station_screen";

/// The standalone models drawn.
pub const FLAG_ON: &str = "create:block/track_station/flag_on";
pub const FLAG_OFF: &str = "create:block/track_station/flag_off";
pub const FLAG_ASSEMBLE: &str = "create:block/track_station/flag_assemble";
pub const OVERLAY: &str = "create:block/track_overlay/station";
/// The assembly overlay, coloured as Create's `SuperByteBuffer.color` colours it.
pub const ASSEMBLING: &str = "create:block/track_overlay/assembling";
pub const SIGNAL: &str = "create:block/track_overlay/signal";
pub const SIGNAL_DUAL: &str = "create:block/track_overlay/signal_dual";
pub const OBSERVER: &str = "create:block/track_overlay/observer";
pub const MODELS: [&str; 8] = [
    FLAG_ON,
    FLAG_OFF,
    FLAG_ASSEMBLE,
    OVERLAY,
    ASSEMBLING,
    SIGNAL,
    SIGNAL_DUAL,
    OBSERVER,
];

/// The block entity data key of a signal's or track observer's marker on its track: its track
/// block from it, the way it looks, the marker (0 signal, 1 dual signal, 2 observer) and the
/// light it is drawn with.
pub const MARK: &str = "TrackMark";

/// What a station shows, as its data carries it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    /// Its track block from the station, and the unit along it the station looks.
    track: [i32; 3],
    dir: [i32; 2],
    present: bool,
    assembling: bool,
    /// `assemblyLength` and `bogeyLocations`.
    length: i32,
    bogeys: Vec<i32>,
    /// The light its flag and its track are drawn with, read on the server (a client's level
    /// light can't be read; the station's own cell is dark inside its block): packed as the
    /// draw context takes it.
    light: [i32; 2],
    /// Its marker's pose on the track (`prepareTrackOverlay`).
    pose: Option<OverlayPose>,
}

impl Shown {
    fn to_nbt(&self) -> Compound {
        Compound::from([
            ("t".into(), Tag::IntArray(self.track.to_vec())),
            ("d".into(), Tag::IntArray(self.dir.to_vec())),
            ("p".into(), Tag::Byte(i8::from(self.present))),
            ("a".into(), Tag::Byte(i8::from(self.assembling))),
            ("n".into(), Tag::Int(self.length)),
            ("b".into(), Tag::IntArray(self.bogeys.clone())),
            ("l".into(), Tag::IntArray(self.light.to_vec())),
            ("o".into(), pose_to_nbt(self.pose)),
            // Always there: merged into the entity's data, a key left out would stay.
        ])
    }

    fn of(c: &Compound) -> Option<Shown> {
        let ints = |k: &str| match c.get(&k.into()) {
            Some(Tag::IntArray(v)) => Some(v.clone()),
            _ => None,
        };
        let flag = |k: &str| matches!(c.get(&k.into()), Some(Tag::Byte(1)));
        let t = ints("t")?;
        let d = ints("d")?;
        Some(Shown {
            track: [*t.first()?, *t.get(1)?, *t.get(2)?],
            dir: [*d.first()?, *d.get(1)?],
            present: flag("p"),
            assembling: flag("a"),
            length: match c.get(&"n".into()) {
                Some(Tag::Int(n)) => *n,
                _ => 0,
            },
            bogeys: ints("b").unwrap_or_default(),
            light: ints("l")
                .and_then(|l| Some([*l.first()?, *l.get(1)?]))
                .unwrap_or([0xF0, 0xF0]),
            pose: pose_of(c.get(&"o".into())),
        })
    }
}

/// A station by level and position.
type At = (usize, [i32; 3]);

/// A station as the railway has it: its block, its target, its track's shape and its marker's
/// pose, whether it picked its target, whether a train stands at it, its assembly direction.
type Station = (
    [i32; 3],
    Option<(Target, TrackShape, Option<OverlayPose>)>,
    bool,
    bool,
    Option<[i32; 3]>,
);

/// The marker's pose for `target` in level `dim` (`prepareTrackOverlay`): on its curve, or on
/// its straight track block.
pub fn target_pose(
    w: &create_engine::world::CreateWorld,
    dim: usize,
    target: &Target,
) -> Option<OverlayPose> {
    match target.bezier {
        None => straight_pose(
            *w.railway.tracks.get(&Place {
                dim,
                pos: target.track,
            })?,
            target.front,
        ),
        Some(b) => {
            let c = w.dims.get(dim)?.track_curves.at.get(&target.track)?;
            let c = c.iter().find(|c| c.to == b.key)?;
            curve_pose(target.track, &c.curve, target)
        }
    }
}

fn pose_to_nbt(pose: Option<OverlayPose>) -> Tag {
    let Some(p) = pose else {
        return Tag::List(Vec::new());
    };
    let v = [
        p.offset[0],
        p.offset[1],
        p.offset[2],
        p.yaw,
        p.pitch,
        p.lift[0],
        p.lift[1],
        p.lift[2],
        if p.flip { 1.0 } else { 0.0 },
    ];
    Tag::List(
        v.iter()
            .map(|f| Tag::Float((*f as f32).to_bits()))
            .collect(),
    )
}

fn pose_of(tag: Option<&Tag>) -> Option<OverlayPose> {
    let Some(Tag::List(list)) = tag else {
        return None;
    };
    let v: Vec<f64> = list
        .iter()
        .map(|t| match t {
            Tag::Float(b) => Some(f64::from(crate::glue::finite_f32(f32::from_bits(*b)))),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let &[ox, oy, oz, yaw, pitch, lx, ly, lz, flip] = &v[..] else {
        return None;
    };
    Some(OverlayPose {
        offset: [ox, oy, oz],
        yaw,
        pitch,
        lift: [lx, ly, lz],
        flip: flip != 0.0,
    })
}

/// A marker `m` on the track `track` blocks from the drawn block, posed as `prepareTrackOverlay`
/// poses it.
fn draw_posed(
    draw: &mut dyn BlockEntityDrawContext,
    m: crate::platform::ModelRef,
    track: [i32; 3],
    pose: &OverlayPose,
) {
    let c = [0.5, 0.5, 0.5];
    draw.push();
    draw.translate([
        (f64::from(track[0]) + pose.offset[0]) as f32,
        (f64::from(track[1]) + pose.offset[1]) as f32,
        (f64::from(track[2]) + pose.offset[2]) as f32,
    ]);
    draw.rotate_about([0.0, 1.0, 0.0], pose.yaw as f32, c);
    draw.rotate_about([1.0, 0.0, 0.0], pose.pitch as f32, c);
    draw.translate([
        pose.lift[0] as f32,
        pose.lift[1] as f32,
        pose.lift[2] as f32,
    ]);
    if pose.flip {
        draw.rotate_about([0.0, 1.0, 0.0], 180.0, c);
    }
    let _ = draw.terrain_model(m, crate::platform::TerrainModelOptions::default());
    draw.pop();
}

thread_local! {
    /// The server's: what each station's data last said, and each station's last assembly
    /// direction.
    static SENT: RefCell<HashMap<At, Shown>> = RefCell::new(HashMap::new());
    static DIRS: RefCell<HashMap<At, [i32; 2]>> = RefCell::new(HashMap::new());
    /// The server's: each signal's and observer's marker as last written.
    static MARKS: RefCell<HashMap<At, Option<Marker>>> = RefCell::new(HashMap::new());
    /// The client's flags (`StationBlockEntity.flag`): value and target as of `at` (animation
    /// ticks).
    static FLAGS: RefCell<HashMap<[i32; 3], Flag>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Copy, Debug)]
struct Flag {
    value: f32,
    /// The value at the last tick, for the frame's partial tick.
    shown: f32,
    target: f32,
    /// The chase reached its target.
    settled: bool,
}

pub fn forget() {
    SENT.with_borrow_mut(HashMap::clear);
    DIRS.with_borrow_mut(HashMap::clear);
    MARKS.with_borrow_mut(HashMap::clear);
}

/// The station, signal or observer at `pos` is gone.
pub(super) fn forget_at(dim: usize, pos: [i32; 3]) {
    SENT.with_borrow_mut(|m| m.remove(&(dim, pos)));
    DIRS.with_borrow_mut(|m| m.remove(&(dim, pos)));
    MARKS.with_borrow_mut(|m| m.remove(&(dim, pos)));
}

/// A marker as the data carries it: track offset, pose, kind, light.
type Marker = ([i32; 3], OverlayPose, u8, i32);

/// A marker as the railway finds it: track block, pose, kind.
type Pointing = ([i32; 3], OverlayPose, u8);

/// Each signal's and track observer's marker (`TrackTargetingBehaviour.render` from
/// `SignalRenderer`, `TrackObserverRenderer`) written into its data where it changed; a signal
/// that skips (`OverlayState.SKIP`) carries none.
pub fn refresh_marks(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let any = with_world(|w| {
        let r = &w.railway;
        r.signals
            .keys()
            .chain(r.observers.keys())
            .any(|p| p.dim == dim)
    });
    if any != Some(true) {
        return;
    }
    super::railway::railway_ready();
    let marks: Vec<([i32; 3], Option<Pointing>)> = with_world(|w| {
        let r = &w.railway;
        let signals = r.signals.keys().filter(|p| p.dim == dim).map(|p| {
            let m = r
                .net
                .signal_marker(*p)
                .and_then(|(t, dual)| Some((t.track, target_pose(w, dim, &t)?, u8::from(dual))));
            (p.pos, m)
        });
        let observers = r.observers.keys().filter(|p| p.dim == dim).map(|p| {
            let m = r
                .net
                .bound
                .get(p)
                .and_then(|t| Some((t.track, target_pose(w, dim, t)?, 2)));
            (p.pos, m)
        });
        signals.chain(observers).collect()
    })
    .unwrap_or_default();
    for (pos, m) in marks {
        if !lv.is_loaded(pos) {
            continue;
        }
        let shown: Option<Marker> = m.map(|(t, d, k)| {
            let light = light_near(lv, t, true) as i32;
            ([t[0] - pos[0], t[1] - pos[1], t[2] - pos[2]], d, k, light)
        });
        if MARKS.with_borrow(|s| s.get(&(dim, pos)) == Some(&shown)) {
            continue;
        }
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let value = match shown {
            Some((t, d, k, l)) => Tag::compound([
                ("t", Tag::IntArray(t.to_vec())),
                ("o", pose_to_nbt(Some(d))),
                ("k", Tag::Byte(k as i8)),
                ("l", Tag::Int(l)),
            ]),
            None => crate::glue::kinetics::absent(),
        };
        let data = Compound::from([(MARK.into(), value)]);
        if entity.merge_data(&mut *lv.host, data).is_ok() {
            MARKS.with_borrow_mut(|s| s.insert((dim, pos), shown));
        }
    }
}

/// A signal's or observer's marker on its track, from its data (`MARK`).
pub fn draw_mark(host: &dyn ClientHost, draw: &mut dyn BlockEntityDrawContext, nbt: &Compound) {
    let Some(Tag::Compound(c)) = crate::glue::kinetics::synced(nbt, MARK) else {
        return;
    };
    let ints = |k: &str| match c.get(&k.into()) {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    };
    let t = ints("t");
    let &[tx, ty, tz] = &t[..] else {
        return;
    };
    let Some(pose) = pose_of(c.get(&"o".into())) else {
        return;
    };
    let name = match c.get(&"k".into()) {
        Some(Tag::Byte(1)) => SIGNAL_DUAL,
        Some(Tag::Byte(2)) => OBSERVER,
        _ => SIGNAL,
    };
    let Some(m) = model(host, name) else {
        return;
    };
    let lit = draw.light();
    if let Some(Tag::Int(l)) = c.get(&"l".into()) {
        draw.set_light(*l as u32);
    }
    draw_posed(draw, m, [tx, ty, tz], &pose);
    draw.set_light(lit);
}

pub fn client_reset() {
    FLAGS.with_borrow_mut(HashMap::clear);
}

/// Each station's data written again where it changed.
pub fn refresh(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if with_world(|w| w.railway.stations.keys().any(|p| p.dim == dim)) != Some(true) {
        return;
    }
    super::railway::railway_ready();
    let stations: Vec<Station> = with_world(|w| {
        let r = &w.railway;
        r.stations
            .keys()
            .filter(|p| p.dim == dim)
            .map(|p| {
                let target = r.net.bound.get(p).and_then(|t| {
                    let shape = *r.tracks.get(&Place { dim, pos: t.track })?;
                    Some((*t, shape, target_pose(w, dim, t)))
                });
                let picked = r.targets.contains_key(p);
                let present = r.present_train(*p).is_some();
                let assembling = r.assembling.get(p).copied();
                (p.pos, target, picked, present, assembling)
            })
            .collect()
    })
    .unwrap_or_default();
    for (pos, target, picked, present, assembling) in stations {
        let Some((target, shape, pose)) = target else {
            continue;
        };
        let track = target.track;
        if !lv.is_loaded(pos) {
            continue;
        }
        let dir = match assembling {
            Some(d) => {
                DIRS.with_borrow_mut(|m| m.insert((dim, pos), [d[0], d[2]]));
                [d[0], d[2]]
            }
            // `resolveFlagAngle`: the nearest way to the axis times the step.
            None if picked => flag_way(shape, target.step()),
            None => DIRS.with_borrow(|m| m.get(&(dim, pos)).copied()).unwrap_or(
                if shape == TrackShape::Xo {
                    [1, 0]
                } else {
                    [0, 1]
                },
            ),
        };
        let (length, bogeys) = if assembling.is_some() {
            super::assembly::assembly_track(lv, pos)
                .map(|(run, b)| (run.len() as i32, b.iter().map(|b| b.at).collect()))
                .unwrap_or_default()
        } else {
            (0, Vec::new())
        };
        let light = [
            light_near(lv, pos, false) as i32,
            light_near(lv, track, true) as i32,
        ];
        let shown = Shown {
            light,
            track: [track[0] - pos[0], track[1] - pos[1], track[2] - pos[2]],
            dir,
            present,
            assembling: assembling.is_some(),
            length,
            bogeys,
            pose,
        };
        let same = SENT.with_borrow(|m| m.get(&(dim, pos)) == Some(&shown));
        if same {
            continue;
        }
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let data = Compound::from([(KEY.into(), Tag::Compound(shown.to_nbt()))]);
        if entity.merge_data(&mut *lv.host, data).is_ok() {
            SENT.with_borrow_mut(|m| m.insert((dim, pos), shown));
        }
    }
}

/// The light at `p` (with `own`) or the brightest beside it, packed as the draw context takes
/// it: 16 times sky light in bits 0..8, 16 times block light in bits 8..16.
fn light_near(lv: &ServerLevel<'_>, p: [i32; 3], own: bool) -> u32 {
    use crate::platform::LightLayer;
    let (mut sky, mut block) = (0, 0);
    let offsets: &[[i32; 3]] = if own {
        &[[0, 0, 0]]
    } else {
        &[[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1]]
    };
    for o in offsets {
        let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
        let at = |layer| lv.level.brightness(&*lv.host, layer, q).unwrap_or(0);
        sky = sky.max(at(LightLayer::Sky));
        block = block.max(at(LightLayer::Block));
    }
    let c = |v: i32| (v.clamp(0, 15) as u32) * 16;
    c(sky) | c(block) << 8
}

/// `resolveFlagAngle`: the nearest way to the axis of the track times the step.
fn flag_way(shape: TrackShape, step: f64) -> [i32; 2] {
    let [x, _, z] = shape.axes()[0].map(|v| v * step);
    if x.abs() >= z.abs() {
        [x.signum() as i32, 0]
    } else {
        [0, z.signum() as i32]
    }
}

/// `Direction.toYRot` of a horizontal unit.
fn y_rot(d: [i32; 2]) -> f32 {
    match d {
        [0, 1] => 0.0,
        [-1, 0] => 90.0,
        [0, -1] => 180.0,
        _ => 270.0,
    }
}

/// `StationBlockEntity.tick`'s client half: the flag chases its target by 0.1 a tick
/// (`LerpedFloat.linear().chase(t, 0.1, LINEAR)`). Returns the two sound moments: the flag
/// starting up, and its lowering past a sixth of the way. A station first seen starts at rest
/// with the flag down (`startWithValue(0)`).
pub fn tick_flag(pos: [i32; 3], target: f32) -> (bool, bool) {
    FLAGS.with_borrow_mut(|m| {
        let f = m.entry(pos).or_insert(Flag {
            value: 0.0,
            shown: 0.0,
            target: 0.0,
            settled: true,
        });
        f.shown = f.value;
        let current_target = f.target;
        let was_above = f.value > 0.15;
        let mut disassemble = false;
        // A new target only once the last is reached (or from 0).
        if (f.target == 0.0 || f.value == f.target) && target != f.target {
            f.target = target;
            f.settled = false;
            disassemble = target > 0.0;
        }
        f.value = if f.value < f.target {
            (f.value + 0.1).min(f.target)
        } else {
            (f.value - 0.1).max(f.target)
        };
        let assemble = current_target == 0.0 && was_above != (f.value > 0.15);
        if f.value == f.target {
            f.settled = true;
        }
        (disassemble, assemble)
    })
}

/// The flag's value on this frame: between the last two ticks by the frame's partial tick, the
/// way `flag.getValue(partialTick)` reads it, and whether it is chasing up and still unsettled.
fn flag_frame(pos: [i32; 3], partial: f32) -> (f32, bool, bool) {
    FLAGS.with_borrow(|m| {
        m.get(&pos).map_or((0.0, false, true), |f| {
            let t = partial.clamp(0.0, 1.0);
            (f.shown + (f.value - f.shown) * t, f.target > 0.0, f.settled)
        })
    })
}

/// The station at `pos` (with data `nbt`) is moving its flag or a schedule slides onto it: drawn again every frame, not kept.
pub fn animating(pos: [i32; 3], nbt: &Compound) -> bool {
    if crate::glue::logistics::client::depot_moves(pos) {
        return true;
    }
    let Some(Tag::Compound(c)) = nbt.get(&KEY.into()) else {
        return false;
    };
    let Some(s) = Shown::of(c) else {
        return false;
    };
    let target = if s.present || s.assembling { 1.0 } else { 0.0 };
    FLAGS.with_borrow(|m| {
        m.get(&pos)
            .is_some_and(|f| !f.settled || f.value != target || f.target != target)
    })
}

/// The client chunk holding the station left: its flag state goes, so a station seen again
/// starts from rest rather than where it was.
pub fn chunk_unloaded(chunk: [i32; 2]) {
    FLAGS.with_borrow_mut(|m| m.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (chunk[0], chunk[1])));
}

pub(super) fn model(host: &dyn ClientHost, id: &str) -> Option<crate::platform::ModelRef> {
    let id = crate::platform::Identifier::parse(id).ok()?;
    host.render_assets().model(&id).ok()
}

/// `AllSoundEvents.playAt` of a station's flag: the event at the station's centre.
fn play(host: &dyn ClientHost, event: &str, at: [f64; 3], volume: f32, pitch: f32) {
    let sound = crate::platform::SoundPlay::at(event, crate::platform::SoundSource::Blocks, at)
        .with_volume(volume)
        .with_pitch(pitch);
    host.play_local_sound(&sound, 0);
}

/// `StationBlockEntity.tick` on the client: the flag's chase and its two sounds, whether or not
/// the station is drawn.
pub struct StationFlag;

#[crate::platform::sunrise_part]
impl BlockPart for StationFlag {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for StationFlag {
    fn block_entity_client_tick(&self, event: &mut BlockEntityClientTickEvent<'_>) {
        let Some((pos, target)) = event
            .subject
            .with_view(|v| {
                if v.state().block()
                    != super::super::states::key(create_engine::Block::TrackStation)
                {
                    return None;
                }
                let nbt = v.nbt();
                let Tag::Compound(c) = nbt.get(&KEY.into())? else {
                    return None;
                };
                let s = Shown::of(c)?;
                Some((
                    v.position(),
                    if s.present || s.assembling { 1.0 } else { 0.0 },
                ))
            })
            .flatten()
        else {
            return;
        };
        let host = event.subject.host();
        let (disassemble, assemble) = tick_flag(pos, target);
        if !disassemble && !assemble {
            return;
        }
        let center = pos.map(|v| f64::from(v) + 0.5);
        if disassemble {
            play(&*host, "create:contraption_disassemble", center, 1.0, 2.0);
        }
        if assemble {
            play(&*host, "create:contraption_assemble", center, 0.75, 1.5);
        }
    }
}

/// The flag's model, and how far `transformFlag` has it up: to 90° over the first fifth, then a
/// wiggle while it settles upward.
fn flag_pose(pos: [i32; 3], partial: f32, assembly: bool) -> (&'static str, f32) {
    let (value, chasing_up, settled) = flag_frame(pos, partial);
    let mut progress = (value * 5.0).min(1.0).powi(2);
    if chasing_up && !settled && progress == 1.0 {
        let wiggle = (value - 0.2) / 0.8;
        progress += ((wiggle * std::f32::consts::TAU * 4.0).sin() / 8.0) / (8.0 * wiggle).max(1.0);
    }
    let flag = if assembly {
        FLAG_ASSEMBLE
    } else if value > 0.75 {
        FLAG_ON
    } else {
        FLAG_OFF
    };
    (flag, progress)
}

/// `AbstractStationScreen.renderAdditional`: the station at `pos`, dry, 40 px a block with its
/// corner at `corner`, and its flag once it has had a track.
pub(super) fn draw_beside_screen(
    host: &dyn ClientHost,
    draw: &mut dyn crate::platform::DrawContext,
    pos: [i32; 3],
    assembling: bool,
    corner: [f32; 2],
) {
    const REACH: f32 = 80.0;
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let Some(state) = level
        .block_state(host, pos)
        .filter(|s| s.block() == super::super::states::key(create_engine::Block::TrackStation))
        .and_then(|s| host.block_state_string(s))
        .and_then(|s| host.block_state_id(&s.replace("waterlogged=true", "waterlogged=false")))
    else {
        return;
    };
    let entity = host.block_entity(level, pos).and_then(|entity| {
        let mut nbt = Compound::new();
        nbt.insert(KEY.into(), entity.data(host)?.get(&KEY.into())?.clone());
        let mut at = pos.to_vec();
        at.push(i32::from(assembling));
        nbt.insert(SCREEN.into(), Tag::IntArray(at));
        let fields = crate::platform::item::containers::ModBlockEntityFields {
            nbt,
            ..Default::default()
        };
        let id = crate::platform::Identifier::parse(super::super::kinetics::TYPE).ok()?;
        Some(crate::platform::SceneBlockEntity::new(id, state, fields))
    });
    let block = crate::platform::SceneBlock::new([0, 0, 0], state, entity);
    let [x, y] = corner;
    let _ = draw.draw_scene(
        [x - REACH, y - REACH, x + REACH, y + REACH],
        &crate::platform::Scene::new(vec![block]),
        crate::platform::SceneView::new([0.0; 3], 63.0 + 180.0, 22.0, 40.0),
    );
}

/// The flag of the station beside its screen, `transformFlag(msr, be, partialTicks, 180, false)`
/// with the heights Create's screen has upside down turned up.
fn draw_screen_flag(host: &dyn ClientHost, draw: &mut dyn BlockEntityDrawContext, at: &[i32]) {
    let &[x, y, z, assembling] = at else {
        return;
    };
    let (flag, progress) = flag_pose([x, y, z], draw.partial(), assembling != 0);
    let Some(m) = model(host, flag) else {
        return;
    };
    let nudge = 1.0 / 512.0;
    draw.set_light(0xF0F0);
    draw.push();
    draw.translate([1.0 / 16.0, 19.0 / 16.0, -12.0 / 16.0]);
    draw.translate([0.5, -0.5, 0.5]);
    draw.rotate_about([0.0, 1.0, 0.0], 180.0, [0.0; 3]);
    draw.translate([nudge, -9.5 / 16.0, 2.0 / 16.0 + nudge]);
    draw.translate([-0.5, 0.5, -0.5]);
    draw.rotate_about([1.0, 0.0, 0.0], progress * 90.0 + 270.0, [0.0; 3]);
    // `terrain_model` reads the wrong texture in a scene.
    let _ = draw.model(m, u32::MAX);
    draw.pop();
}

/// `StationRenderer.renderSafe` for the station at `pos` with data `nbt`.
pub fn draw(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    nbt: &Compound,
) {
    if let Some(Tag::IntArray(at)) = nbt.get(&SCREEN.into()) {
        draw_screen_flag(host, draw, at);
        return;
    }
    let shown = match nbt.get(&KEY.into()) {
        Some(Tag::Compound(c)) => Shown::of(c),
        _ => None,
    };
    if let Some(s) = &shown {
        draw.set_light(s.light[0] as u32);
    }
    // `DepotRenderer.renderItemsOf`, on a track or not.
    crate::glue::logistics::client::draw_station(draw, host, pos);
    let Some(s) = shown else {
        return;
    };
    let assembly = s.assembling && !s.present;
    let flag = flag_pose(pos, draw.partial(), assembly);
    draw_shown(host, draw, flag, &s);
    keep(draw, pos, nbt);
}

/// Its flag, with its model and how far up it is, and its marker or its assembly's on its track.
fn draw_shown(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    (flag, progress): (&str, f32),
    s: &Shown,
) {
    let assembly = s.assembling && !s.present;
    // `resolveFlagAngle`: turned to the track's way, flipped by the side the track is on.
    let flag_y_rot = -y_rot(s.dir) - 90.0;
    let clockwise = [-s.dir[1], s.dir[0]];
    let flipped = s.track[0] * clockwise[0] + s.track[2] * clockwise[1] > 0;
    if let Some(m) = model(host, flag) {
        let nudge = 1.0 / 512.0;
        draw.push();
        draw.rotate_about([0.0, 1.0, 0.0], flag_y_rot, [0.5, 0.5, 0.5]);
        draw.translate([
            nudge,
            9.5 / 16.0,
            if flipped {
                14.0 / 16.0 - nudge
            } else {
                2.0 / 16.0 + nudge
            },
        ]);
        let sign = if flipped { 1.0 } else { -1.0 };
        draw.rotate_about([1.0, 0.0, 0.0], sign * (progress * 90.0 + 270.0), [0.0; 3]);
        draw.translate([0.5 / 16.0, 0.0, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], if flipped { 0.0 } else { 180.0 }, [0.0; 3]);
        draw.translate([-0.5 / 16.0, 0.0, 0.0]);
        let _ = draw.terrain_model(m, crate::platform::TerrainModelOptions::default());
        draw.pop();
    }
    draw.set_light(s.light[1] as u32);
    if !assembly {
        // The station's marker on its track.
        if let Some(m) = model(host, OVERLAY)
            && let Some(pose) = &s.pose
        {
            draw_posed(draw, m, s.track, pose);
        }
        return;
    }
    draw.push();
    draw.translate([s.track[0] as f32, s.track[1] as f32, s.track[2] as f32]);
    // `prepareAssemblyOverlay`: turned to the assembly direction, one block on per step.
    draw.rotate_about([0.0, 1.0, 0.0], assembly_yaw(s.dir), [0.5; 3]);
    let count = s.bogeys.len();
    for i in 0..s.length {
        draw.translate([0.0, 0.0, 1.0]);
        let colour = if s.bogeys.contains(&i) {
            Some(0xCA_FF96)
        } else if valid_bogey_offset(i, count, &s.bogeys) {
            Some(0x96_B5FF)
        } else {
            None
        };
        // `SuperByteBuffer.color`.
        if let Some(colour) = colour
            && let Some(m) = model(host, ASSEMBLING)
        {
            let options =
                crate::platform::TerrainModelOptions::default().with_color(0xFF00_0000 | colour);
            let _ = draw.terrain_model(m, options);
        }
    }
    draw.pop();
}

/// What a block of a ghost shows of the track it picked.
#[derive(Debug, PartialEq)]
struct Picked {
    /// The marker, and its pose on a straight track; one on a curve isn't shown.
    marker: Option<(&'static str, OverlayPose)>,
    track: [i32; 3],
    /// The way a station's flag is turned to.
    way: [i32; 2],
}

/// `block`'s, from the pick its data has, if its ghost has that track too. No moving structure has
/// a track to pick.
fn picked(
    host: &dyn ClientHost,
    block: Block,
    nbt: &Compound,
    riding: Riding<'_>,
) -> Option<Picked> {
    let target = super::tracks::data_target([0; 3], nbt)?;
    let [x, y, z] = [0, 1, 2].map(|i| riding.at[i].checked_add(target.track[i]));
    let shape = super::tracks::shape_of(host, (riding.block)([x?, y?, z?])?)?;
    if shape.axes().is_empty() {
        return None;
    }
    let overlay = match nbt.get(&"Overlay".into()) {
        Some(Tag::String(s)) => s.to_string_lossy().to_string(),
        _ => String::new(),
    };
    let name = match (block, &*overlay) {
        (Block::TrackStation, _) => Some(OVERLAY),
        (Block::TrackObserver, _) => Some(OBSERVER),
        (_, "SKIP") => None,
        (_, "DUAL") => Some(SIGNAL_DUAL),
        _ => Some(SIGNAL),
    };
    let straight = target.bezier.is_none();
    let pose = straight
        .then(|| straight_pose(shape, target.front))
        .flatten();
    Some(Picked {
        marker: name.zip(pose),
        track: target.track,
        way: flag_way(shape, target.step()),
    })
}

/// `StationRenderer`, `SignalRenderer` and `TrackObserverRenderer` in a schematic's ghost, which no
/// server tells of its marks.
pub(super) fn draw_picked(host: &dyn ClientHost, block: Block, event: &mut Submit<'_>) {
    let Some(p) = (event.riding).and_then(|r| picked(host, block, event.entity.nbt(), r)) else {
        return;
    };
    if block == Block::TrackStation {
        let shown = Shown {
            track: p.track,
            dir: p.way,
            pose: p.marker.map(|(_, pose)| pose),
            ..Shown::default()
        };
        draw_shown(host, event.draw, (FLAG_OFF, 0.0), &shown);
    } else if let Some((name, pose)) = p.marker
        && let Some(m) = model(host, name)
    {
        draw_posed(event.draw, m, p.track, &pose);
    }
}

/// The drawing is kept until the data changes, unless the flag moves (drawn again next frame).
fn keep(draw: &mut dyn BlockEntityDrawContext, pos: [i32; 3], nbt: &Compound) {
    if !animating(pos, nbt) {
        draw.keep();
    }
}

/// `isValidBogeyOffset`: at least 3 on from the station's track, and 3 clear of each bogey.
fn valid_bogey_offset(i: i32, count: usize, bogeys: &[i32]) -> bool {
    if (i < 3 || count == 0) && i != 0 {
        return false;
    }
    !bogeys.iter().any(|j| i >= j - 2 && i <= j + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #1652: a ghost shows the marks of the tracks its blocks picked, where the server would.
    #[test]
    fn a_ghost_shows_the_marks_of_its_own_tracks() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::trains::station_draw::tests::a_ghost_shows_the_marks_of_its_own_tracks",
            || {
                let track = "create:track[shape=xo,turn=false,waterlogged=false]";
                let (s, world) = TestServer::with_create(&[(track, 0)], &[]);
                crate::glue::world::with_test_world(world, || {
                    let there = s.state(track);
                    let block = |p: [i32; 3]| (p == [4, 0, 2]).then_some(there);
                    let shown = |of: Block, by: [i32; 3], front: bool, overlay: &str| {
                        let nbt = Compound::from([
                            ("TargetTrack".into(), Tag::IntArray(by.to_vec())),
                            ("TargetDirection".into(), Tag::Byte(front.into())),
                            ("Overlay".into(), Tag::String(overlay.into())),
                        ]);
                        let riding = Riding {
                            at: [4, 0, 5],
                            block: &block,
                            centre: None,
                            camera: None,
                        };
                        picked(&s, of, &nbt, riding)
                    };
                    let marker = |of, front, overlay| {
                        let p = shown(of, [0, 0, -3], front, overlay)?;
                        assert_eq!(p.track, [0, 0, -3]);
                        assert_eq!(p.way, [if front { 1 } else { -1 }, 0]);
                        p.marker
                    };
                    for front in [true, false] {
                        let on = |name| Some((name, straight_pose(TrackShape::Xo, front).unwrap()));
                        assert_eq!(marker(Block::TrackStation, front, ""), on(OVERLAY));
                        assert_eq!(marker(Block::TrackObserver, front, ""), on(OBSERVER));
                        assert_eq!(marker(Block::TrackSignal, front, "RENDER"), on(SIGNAL));
                        assert_eq!(marker(Block::TrackSignal, front, "DUAL"), on(SIGNAL_DUAL));
                        assert_eq!(marker(Block::TrackSignal, front, "SKIP"), None);
                    }
                    // Past the ghost's edge.
                    assert_eq!(shown(Block::TrackStation, [0, 0, 3], true, ""), None);
                });
            },
        );
    }

    #[test]
    fn a_station_first_seen_with_a_train_rises_from_zero() {
        let pos = [1, 64, 1];
        // `flag.startWithValue(0)`, then the first tick starts the chase up with the sound.
        assert_eq!(tick_flag(pos, 1.0), (true, false));
        assert_eq!(flag_frame(pos, 0.0).0, 0.0);
        for _ in 0..10 {
            assert_eq!(tick_flag(pos, 1.0), (false, false));
        }
        let (value, chasing, settled) = flag_frame(pos, 0.0);
        assert_eq!(value, 1.0);
        assert!(chasing && settled);
        // Lowering past a sixth of the way plays the assemble sound once.
        let mut assembled = false;
        for _ in 0..12 {
            assembled |= tick_flag(pos, 0.0).1;
        }
        assert!(assembled);
        assert_eq!(tick_flag(pos, 0.0), (false, false));
    }

    #[test]
    fn a_flag_moves_ten_percent_a_tick() {
        let pos = [2, 64, 2];
        tick_flag(pos, 1.0);
        assert!((flag_frame(pos, 1.0).0 - 0.1).abs() < 1e-6);
        assert!((flag_frame(pos, 0.5).0 - 0.05).abs() < 1e-6);
    }
}
