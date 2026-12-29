//! Turning machinery's ambient sound (`SoundScapes`, `KineticBlockEntity.tickAudio`): every
//! turning kinetic block within 16 blocks of the camera hums (`AmbienceGroup.KINETIC`, the
//! minecart's inside sound; not plain shafts, cogs, encased cogs, gearboxes and gantry shafts,
//! `isNoisy`), and cogs, encased cogs, gearboxes and the machines built on a cog click
//! (`AmbienceGroup.COG`, `create:cogs`). Each group and pitch group is one looping sound at
//! the mean of its blocks, louder the more there are and the nearer they are
//! (`SoundScape.getVolume`).
//!
//! Create's sound plays at its blocks' mean, which it follows every tick (`ContinuousSound.getX`),
//! fading with distance as any sound does. The playing sound is positioned at the blocks' mean
//! (linear attenuation over 16 blocks, as the sound engine gives it) and moved there with
//! `SoundRef::move_to` when the mean changes, without restarting it.

use super::super::kinetics;
use crate::glue::config;
use crate::platform::{
    BlockEntityDataReceivedEvent, BlockEntityPart, BlockPart, ClientHost, HostSide,
    OnChunkUnloadedEvent, Registrar, SoundPlay, SoundRef, SoundSource, Tag,
};
use create_engine::Block;
use create_engine::pos::closer_than;
use create_engine::processing;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// `SoundScapes.MAX_AMBIENT_SOURCE_DISTANCE`, `UPDATE_INTERVAL`, `SOUND_VOLUME_ARG_MAX`.
const RANGE: i32 = 16;
const UPDATE_INTERVAL: u64 = 5;
const VOLUME_ARG_MAX: f32 = 15.0;

/// `AmbienceGroup`: the kinetic groups whose sounds loop (`SoundScapes.kinetic`, `cogwheel`),
/// and the crushing wheels' and millstones' repeated grinding.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Group {
    Kinetic,
    Cog,
    Crushing,
    Milling,
}

impl Group {
    /// The looping sound and its relative volume (`ContinuousSound`).
    fn continuous(self) -> Option<(&'static str, f32)> {
        match self {
            Group::Kinetic => Some(("minecraft:entity.minecart.inside", 0.25)),
            Group::Cog => Some(("create:cogs", 1.5)),
            Group::Crushing | Group::Milling => None,
        }
    }

    /// The sounds repeated while it is heard (`RepeatingSound`): event, relative volume,
    /// relative pitch and every how many ticks (`SoundScapes.crushing`, `milling`).
    fn repeated(self) -> Option<&'static [(&'static str, f32, f32, i32)]> {
        match self {
            Group::Crushing => Some(&create_engine::crusher::CRUSHING_SCAPE),
            Group::Milling => Some(&processing::MILLING_SCAPE),
            Group::Kinetic | Group::Cog => None,
        }
    }
}

/// `SoundScapes.getGroupFromPitch`.
fn pitch_group(pitch: f32) -> u8 {
    match pitch {
        p if p < 0.70 => 0,
        p if p < 0.90 => 1,
        p if p < 1.10 => 2,
        p if p < 1.30 => 3,
        _ => 4,
    }
}

/// `KineticBlockEntity.isNoisy`: false for `SimpleKineticBlockEntity` (shafts, cogs, encased
/// cogs), gearboxes, gantry shafts and display boards.
fn noisy(block: Block) -> bool {
    !matches!(
        block,
        Block::Shaft
            | Block::Cogwheel
            | Block::LargeCogwheel
            | Block::AndesiteEncasedCogwheel
            | Block::BrassEncasedCogwheel
            | Block::AndesiteEncasedLargeCogwheel
            | Block::BrassEncasedLargeCogwheel
            | Block::Gearbox
            | Block::GantryShaft
            | Block::DisplayBoard
    )
}

/// `ICogWheel.isSmallCog || isLargeCog || instanceof GearboxBlock`: the blocks that are cogs
/// (`ICogWheel`) and the gearbox.
fn clicks(block: Block) -> bool {
    matches!(
        block,
        Block::Cogwheel
            | Block::LargeCogwheel
            | Block::AndesiteEncasedCogwheel
            | Block::BrassEncasedCogwheel
            | Block::AndesiteEncasedLargeCogwheel
            | Block::BrassEncasedLargeCogwheel
            | Block::Gearbox
            | Block::MechanicalPump
            | Block::MechanicalCrafter
            | Block::MechanicalMixer
            | Block::MechanicalArm
            | Block::Millstone
            | Block::DisplayBoard
    )
}

/// [`clicks`] of `state`, which is or acts as `block`: a pump that turns by itself is no cogwheel.
pub(in crate::glue) fn clicks_as(
    host: &dyn crate::platform::Host,
    state: crate::platform::BlockState,
    block: Block,
) -> bool {
    clicks(block) && !super::super::own_speed::is_registered(host, state)
}

/// The blocks heard in a group this tick, and the pitch of the first.
type Heard = (f32, Vec<[i32; 3]>);

/// One playing `SoundScape`: its sound, the pitch it started with, the volume it was last given
/// and the mean position it was last placed at.
struct Scape {
    sound: Option<SoundRef>,
    pitch: f32,
    volume: f32,
    mean: [f64; 3],
}

#[derive(Default)]
struct Client {
    /// Each kinetic block's speed (`getSpeed`) as its data last told it, turning ones only.
    speeds: HashMap<[i32; 3], f32>,
    /// Each crushing wheel controller's speed and whether it holds something
    /// (`CrushingWheelControllerBlockEntity.tickAudio`).
    crushers: HashMap<[i32; 3], (f32, bool)>,
    /// The millstones whose input holds an item (`MillstoneBlockEntity.tickAudio`).
    mills: HashSet<[i32; 3]>,
    scapes: HashMap<(Group, u8), Scape>,
    ticks: u64,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
}

pub(super) fn register(r: &mut dyn Registrar) {
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, Listen) {
            crate::create_log!("[create] the ambience's block entity part was refused: {e:?}");
        }
    });
}

pub(super) fn client_reset() {
    CLIENT.with_borrow_mut(|c| *c = Client::default());
}

/// `SoundScape.getVolume`: louder the more blocks (up to the cap) and nearer the camera.
fn volume(count: usize, distance: f64, cap: f32) -> f32 {
    let near = (2.0 - 2.0 * (distance / f64::from(RANGE))) as f32;
    (count as f32 / (VOLUME_ARG_MAX * 10.0)).max(0.025).min(cap) * near
}

/// `SoundScapes.tick` with the blocks' `tickAudio` of this tick: the groups heard now play,
/// at the mean of their blocks and their volume; the others stop.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let Some(camera) = host.camera_entity().and_then(|e| e.position(&*host)) else {
        return;
    };
    let cam_block = camera.map(|v| v.floor() as i32);
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let (near, crushers) = CLIENT.with_borrow(|c| {
        // `KineticBlockEntity.getSpeed` is 0 while frozen.
        if kinetics::client_frozen() || !config::client().enable_ambient_sounds {
            return (Vec::new(), Vec::new());
        }
        (
            c.speeds
                .iter()
                .filter(|(p, _)| closer_than(**p, cam_block, RANGE))
                .map(|(p, s)| (*p, *s, !c.mills.is_empty() && c.mills.contains(p)))
                .collect::<Vec<_>>(),
            c.crushers
                .iter()
                .filter(|(p, (_, holds))| *holds && closer_than(**p, cam_block, RANGE))
                .map(|(p, (s, _))| (*p, *s))
                .collect::<Vec<_>>(),
        )
    });
    // (group, pitch group) -> the pitch of the first block heard, and the blocks.
    let mut heard: HashMap<(Group, u8), Heard> = HashMap::new();
    let mut gone = Vec::new();
    let by = |heard: &mut HashMap<(Group, u8), Heard>, group: Group, speed: f32, pos| {
        let pitch = create_engine::sound::scape_pitch(speed);
        heard
            .entry((group, pitch_group(pitch)))
            .or_insert_with(|| (pitch, Vec::new()))
            .1
            .push(pos);
    };
    for (pos, speed, milling) in near {
        let Some((state, block)) = level.block_state(&*host, pos).and_then(|state| {
            let (block, _) = super::super::client_state(&*host, state)?;
            Some((state, block))
        }) else {
            gone.push(pos);
            continue;
        };
        let clicks = clicks_as(&*host, state, block);
        for (group, on) in [(Group::Kinetic, noisy(block)), (Group::Cog, clicks)] {
            if on {
                by(&mut heard, group, speed, pos);
            }
        }
        // `MillstoneBlockEntity.tickAudio`: a turning millstone with an item in its input.
        if block == Block::Millstone && milling && speed != 0.0 {
            by(&mut heard, Group::Milling, speed, pos);
        }
    }
    // `CrushingWheelControllerBlockEntity.tickAudio`: a controller between turning wheels
    // holding an item or a mob.
    let mut crushers_gone = Vec::new();
    for (pos, speed) in crushers {
        let wheel = level
            .block_state(&*host, pos)
            .and_then(|state| super::super::client_state(&*host, state))
            .is_some_and(|(b, _)| b == Block::CrushingWheelController);
        if !wheel {
            crushers_gone.push(pos);
            continue;
        }
        if speed != 0.0 {
            by(&mut heard, Group::Crushing, speed, pos);
        }
    }
    CLIENT.with_borrow_mut(|c| {
        for pos in gone {
            c.speeds.remove(&pos);
        }
        for pos in crushers_gone {
            c.crushers.remove(&pos);
        }
        c.ticks += 1;
        let update = c.ticks.is_multiple_of(UPDATE_INTERVAL);
        // Groups no block is heard in stop (`SoundScapes.tick`, every 5 ticks).
        if update {
            c.scapes.retain(|key, s| {
                let keep = heard.contains_key(key);
                if !keep && let Some(sound) = s.sound {
                    sound.stop(&*host);
                }
                keep
            });
        }
        let cap = config::client().ambient_volume_cap;
        for (key, (pitch, blocks)) in heard {
            let n = blocks.len() as f64;
            let mean =
                [0, 1, 2].map(|i| blocks.iter().map(|p| f64::from(p[i]) + 0.5).sum::<f64>() / n);
            let distance = (0..3)
                .map(|i| (camera[i] - mean[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            let group = key.0;
            let heard_volume = volume(blocks.len(), distance, cap);
            let fresh = !c.scapes.contains_key(&key);
            let scape = c.scapes.entry(key).or_insert(Scape {
                sound: None,
                pitch,
                volume: heard_volume,
                mean,
            });
            // `RepeatingSound.tick`: each of the group's sounds at its own volume and pitch
            // when its delay is due, at the mean of the blocks.
            if let Some(repeated) = group.repeated() {
                for (event, relative_volume, relative_pitch, delay) in repeated {
                    if !c.ticks.is_multiple_of(*delay as u64) {
                        continue;
                    }
                    crate::glue::processing::play_locally(
                        &*host,
                        mean,
                        SoundSource::Ambient,
                        &[(
                            *event,
                            (heard_volume * *relative_volume).max(0.0001),
                            scape.pitch * *relative_pitch,
                        )],
                    );
                }
                continue;
            }
            let Some((event, relative)) = group.continuous() else {
                continue;
            };
            // `ContinuousSound.getVolume`; the linear fade over 16 blocks comes from the sound
            // engine, the sound being at the mean.
            let vol = heard_volume * relative;
            // A new group starts at once; one whose sound ended starts again on an update.
            let stopped = scape.sound.is_none_or(|s| {
                matches!(
                    s.state(&*host),
                    Some(crate::platform::SoundState::Stopped) | None
                )
            });
            if fresh || (stopped && update) {
                if let Some(s) = scape.sound.take() {
                    s.stop(&*host);
                }
                scape.volume = vol;
                scape.mean = mean;
                let play = SoundPlay::at(event, SoundSource::Ambient, mean)
                    .with_volume(vol.max(0.0001))
                    .with_pitch(scape.pitch)
                    .looping(0);
                scape.sound = host.play_local_sound(&play, 0);
            } else if let Some(s) = scape.sound {
                if (0..3).any(|i| (scape.mean[i] - mean[i]).abs() > 1e-4) {
                    scape.mean = mean;
                    s.move_to(&*host, mean);
                }
                if (scape.volume - vol).abs() > 1e-4 {
                    scape.volume = vol;
                    s.fade(&*host, vol.max(0.0001), 1);
                }
            }
        }
    });
}

/// Hears each kinetic block's speed.
struct Listen;

#[crate::platform::sunrise_part]
impl BlockPart for Listen {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Listen {
    fn block_entity_data_received(&self, event: &mut BlockEntityDataReceivedEvent<'_>) {
        let Some(pos) = event.subject.with_view(|v| v.position()) else {
            return;
        };
        if let Some(Tag::List(speeds)) = event.tag.get(&kinetics::SPEEDS.into()) {
            let speed = match speeds.first() {
                Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
                _ => 0.0,
            };
            CLIENT.with_borrow_mut(|c| {
                if speed == 0.0 {
                    c.speeds.remove(&pos);
                } else {
                    c.speeds.insert(pos, speed);
                }
            });
        }
        if let Some(crush) = event
            .tag
            .get(&super::super::processing::CRUSH_HEARD_KEY.into())
        {
            CLIENT.with_borrow_mut(|c| match crush {
                Tag::Compound(t) => {
                    let speed = match t.get(&"S".into()) {
                        Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
                        _ => 0.0,
                    };
                    let holds = matches!(t.get(&"O".into()), Some(Tag::Byte(o)) if *o != 0);
                    c.crushers.insert(pos, (speed, holds));
                }
                _ => {
                    c.crushers.remove(&pos);
                }
            });
        }
        if let Some(mill) = event
            .tag
            .get(&super::super::processing::MILL_HEARD_KEY.into())
        {
            CLIENT.with_borrow_mut(|c| {
                if matches!(mill, Tag::Byte(m) if *m != 0) {
                    c.mills.insert(pos);
                } else {
                    c.mills.remove(&pos);
                }
            });
        }
    }

    fn on_chunk_unloaded(&self, host: HostSide, event: &mut OnChunkUnloadedEvent<'_>) {
        if let HostSide::Client(_) = host {
            CLIENT.with_borrow_mut(|c| {
                c.speeds.remove(&event.pos);
                c.crushers.remove(&event.pos);
                c.mills.remove(&event.pos);
            });
        }
    }
}
