//! What clients draw of the redstone blocks, as Create's renderers do: a redstone link's two
//! frequency items (`LinkRenderer`), an analog lever's handle (`AnalogLeverRenderer`), and a
//! cuckoo clock's hands, doors and the pig or creeper coming out (`CuckooClockRenderer`), with
//! the clock's sounds and the surprise's smoke. The server sends what changes on the redstone
//! channels; each block entity draws from what its client was told, every frame.

use super::pose;
use super::ticks::CUCKOO_CHANNEL;
use crate::glue::kept::{Kept, MAX_PLACES};
use crate::glue::{client_state, kinetics, models, nearby, states};
use crate::platform::{
    BlockEntityDrawContext, BlockEntityPart, BlockPart, ClientHost, Compound, CrosshairTarget,
    InteractionResult, ItemDisplayContext, ParticleKey, ParticleOptions, Registrar, SoundPlay, Tag,
};
use create_engine::Block;
use create_engine::cuckoo::{self, Animation};
use create_engine::filter_box::Pose;
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;
use create_engine::steam::Face;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

static LARGE_SMOKE: OnceLock<ParticleKey> = OnceLock::new();
static DUST: OnceLock<ParticleKey> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = LARGE_SMOKE.set(r.particle_key("minecraft:large_smoke"));
    let _ = DUST.set(r.particle_key("minecraft:dust"));
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, RedstoneEntity) {
            crate::create_log!("[create] the redstone block entity's part was refused: {e:?}");
        }
    });
}

/// A clock's hands as `LerpedFloat.angular`s: this tick's and the last tick's angles.
#[derive(Clone, Copy, Debug, Default)]
struct Hands {
    hour: (f32, f32),
    minute: (f32, f32),
}

/// What a client was told and keeps for drawing.
#[derive(Default)]
struct Client {
    /// Each link's facing and frequency items.
    links: Kept<(Dir, create_engine::link::Key)>,
    /// Each lever's state, face and facing.
    levers: Kept<(u8, Face, Dir)>,
    /// The levers' random source (the client level's `random` in Create).
    lever_rng: Option<create_engine::processing::Rng>,
    /// Each lever's `clientState` (`LerpedFloat`): this tick's value and the last.
    lever_shown: HashMap<[i32; 3], (f32, f32)>,
    /// The animations playing: the clock, what, and its tick.
    cuckoos: Vec<([i32; 3], Animation, u32)>,
    /// Each clock's hands (`hourHand`, `minuteHand`): their angles this tick and the last
    /// (they stay while it stops).
    hands: HashMap<[i32; 3], Hands>,
    /// The client's ticks (`AnimationTickHolder.getTicks`), for the clocks' ticking.
    ticks: u64,
    /// The smoke's scatter.
    rng: Option<create_engine::processing::Rng>,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
}

pub(super) fn reset() {
    CLIENT.with_borrow_mut(|c| *c = Client::default());
}

/// `columns` left this client's view, or are told anew.
pub(super) fn forget_columns(columns: &nearby::Columns) {
    CLIENT.with_borrow_mut(|c| {
        c.links.forget_columns(columns);
        c.levers.forget_columns(columns);
    });
}

/// The redstone channels, on the client.
pub(crate) fn hear(channel: &str, data: &[u8]) -> bool {
    if channel == create_engine::link::CHANNEL {
        CLIENT.with_borrow_mut(|c| {
            for (pos, facing, key) in create_engine::link::decode(data) {
                if key.0.is_empty() && key.1.is_empty() {
                    c.links.remove(&pos);
                } else {
                    let bytes = key.0.len() + key.1.len();
                    c.links.insert(pos, (facing, key), bytes);
                }
            }
        });
        return true;
    }
    if channel == create_engine::lever::CHANNEL {
        let Some(levers) = create_engine::lever::decode(data) else {
            return true;
        };
        CLIENT.with_borrow_mut(|c| {
            for (pos, state, face, facing) in levers {
                if let Some(s) = state {
                    c.levers.insert(pos, (s, face, facing), 0);
                } else {
                    c.levers.remove(&pos);
                }
            }
        });
        return true;
    }
    if channel == CUCKOO_CHANNEL {
        cuckoo_from_server(data);
        return true;
    }
    false
}

/// A clock's animation started (`read` with `Animation`: from 0).
fn cuckoo_from_server(data: &[u8]) {
    if data.len() != 13 {
        return;
    }
    let i = |k: usize| i32::from_le_bytes([data[k], data[k + 1], data[k + 2], data[k + 3]]);
    let Some(kind) = Animation::from_index(data[12]) else {
        return;
    };
    let pos = [i(0), i(4), i(8)];
    CLIENT.with_borrow_mut(|c| {
        c.cuckoos.retain(|a| a.0 != pos);
        if c.cuckoos.len() < MAX_PLACES {
            c.cuckoos.push((pos, kind, 0));
        }
    });
}

/// `tick` on the client while an animation runs: its sounds at the clock (`playLocalSound`) and
/// the surprise's smoke after 30; it ends past 100. Nothing runs without one.
/// `AnalogLeverBlock.addParticles`: red dust off the lever's handle side, `alpha` its scale.
fn lever_dust(host: &mut dyn ClientHost, pos: [i32; 3], face: Face, facing: Dir, alpha: f32) {
    let Some(&key) = DUST.get() else {
        return;
    };
    // `getConnectedDirection`: up on a floor, down on a ceiling, else its facing.
    let connected = match face {
        Face::Floor => Dir::Up,
        Face::Ceiling => Dir::Down,
        Face::Wall => facing,
    };
    let (a, b) = (facing.opposite().offset(), connected.opposite().offset());
    let at =
        [0, 1, 2].map(|i| f64::from(pos[i]) + 0.5 + 0.1 * f64::from(a[i]) + 0.2 * f64::from(b[i]));
    host.add_particle(
        &ParticleOptions::dust(key, [1.0, 0.0, 0.0], alpha),
        at,
        [0.0; 3],
    );
}

/// `AnalogLeverBlock.useWithoutItem` on a client: the dust at full alpha, then `SUCCESS`. None
/// for a state that is not an analog lever.
pub(crate) fn lever_clicked(
    host: &mut dyn ClientHost,
    pos: [i32; 3],
    info: &StateInfo,
) -> Option<InteractionResult> {
    lever_dust(host, pos, info.face?, info.facing?, 1.0);
    Some(InteractionResult::Success)
}

/// `AnalogLeverBlock.animateTick`'s dust on a lever giving a signal (a quarter of the times the
/// game asks a block near the player, about once in 44 ticks: `ClientLevel.animateTick`), at
/// half alpha.
fn tick_lever_dust(host: &mut dyn ClientHost) {
    const ASKED: f32 = 667.0 / 32768.0 + 667.0 / 262_144.0;
    let puffs = CLIENT.with_borrow_mut(|c| {
        let rng = c
            .lever_rng
            .get_or_insert_with(|| create_engine::processing::Rng::new(0x1e7e_5eed));
        let mut lit = Vec::new();
        for (pos, (state, face, facing)) in c.levers.iter() {
            if *state > 0 && rng.next_float() < ASKED && rng.next_float() < 0.25 {
                lit.push((*pos, *face, *facing));
            }
        }
        lit
    });
    for (pos, face, facing) in puffs {
        lever_dust(host, pos, face, facing, 0.5);
    }
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    tick_lever_dust(host);
    if CLIENT.with_borrow_mut(|c| {
        c.ticks += 1;
        c.cuckoos.is_empty()
    }) {
        return;
    }
    let mut running = CLIENT.with_borrow_mut(|c| std::mem::take(&mut c.cuckoos));
    running.retain_mut(|(pos, kind, value)| {
        let clock = host
            .local_player()
            .and_then(|p| p.level(&*host))
            .and_then(|level| level.block_state(&*host, *pos))
            .and_then(|state| client_state(&*host, state))
            .is_some_and(|(b, _)| matches!(b, Block::CuckooClock | Block::MysteriousCuckooClock));
        if !clock {
            // The clock is gone (the surprise broke it).
            return false;
        }
        let center = pos.map(|v| f64::from(v) + 0.5);
        for (sound, volume, pitch) in cuckoo::sounds(*kind, *value) {
            let play = SoundPlay::at(sound, crate::platform::SoundSource::Blocks, center)
                .with_volume(volume)
                .with_pitch(pitch);
            host.play_local_sound(&play, 0);
        }
        if *value > 30
            && *kind == Animation::Surprise
            && let Some(&smoke) = LARGE_SMOKE.get()
        {
            // `ParticleTypes.LARGE_SMOKE` within half a block of the clock's centre
            // (`VecHelper.offsetRandomly`).
            let r = || {
                CLIENT.with_borrow_mut(|c| {
                    let rng = c
                        .rng
                        .get_or_insert_with(|| create_engine::processing::Rng::new(0x5EED));
                    f64::from((rng.next_float() - 0.5) * 2.0 * 0.5)
                })
            };
            let at = [center[0] + r(), center[1] + r(), center[2] + r()];
            host.add_particle(&ParticleOptions::simple(smoke), at, [0.0; 3]);
        }
        *value += 1;
        *value <= 101
    });
    CLIENT.with_borrow_mut(|c| {
        running.append(&mut c.cuckoos);
        c.cuckoos = running;
    });
}

/// `CuckooClockBlockEntity.tick` on the client, while the clock turns: the hands chase the
/// time (`moveHands`), and with no animation playing it ticks (a hat note every 16 client
/// ticks, every 3 where the day doesn't pass).
fn tick_clock(host: &mut dyn ClientHost, pos: [i32; 3], turning: bool) {
    if !turning {
        return;
    }
    let Some(level) = host.local_player().and_then(|p| p.level(&*host)) else {
        return;
    };
    let natural =
        level.dimension().id(&*host).map(str::to_owned).as_deref() == Some("minecraft:overworld");
    let Some(day_time) = level.day_time(&*host) else {
        return;
    };
    let (hours, minutes) = cuckoo::time(day_time, natural);
    let (hour, minute) = cuckoo::hand_angles(hours, minutes);
    let (ticks, animating) = CLIENT.with_borrow_mut(|c| {
        let h = c.hands.entry(pos).or_default();
        // `chase(target, .2, EXP)` on the shortest way round, then `tickChaser`.
        let chase = |v: &mut (f32, f32), target: f32| {
            v.0 = v.1;
            v.1 += create_engine::arm::shortest_angle_diff(v.1, target) * 0.2;
        };
        chase(&mut h.hour, hour);
        chase(&mut h.minute, minute);
        (c.ticks, c.cuckoos.iter().any(|a| a.0 == pos && a.2 <= 101))
    });
    if animating {
        return;
    }
    let (high, low) = if natural { (32, 16) } else { (6, 3) };
    let pitch = if ticks % high == 0 {
        2.0
    } else if ticks % low == 0 {
        1.5
    } else {
        return;
    };
    let center = pos.map(|v| f64::from(v) + 0.5);
    let play = SoundPlay::at(
        "minecraft:block.note_block.hat",
        crate::platform::SoundSource::Blocks,
        center,
    )
    .with_volume(1.0 / 16.0)
    .with_pitch(pitch);
    host.play_local_sound(&play, 0);
}

/// The redstone blocks' renderers, on the kinetic block entity type.
pub(super) struct RedstoneEntity;

#[crate::platform::sunrise_part]
impl BlockPart for RedstoneEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for RedstoneEntity {
    fn block_entity_client_tick(
        &self,
        event: &mut crate::platform::BlockEntityClientTickEvent<'_>,
    ) {
        let Some((state, pos, speed)) = event
            .subject
            .with_view(|v| (v.state(), v.position(), speed_of(v.nbt())))
        else {
            return;
        };
        let host = event.subject.host();
        let block = client_state(&*host, state).map(|(block, _)| block);
        match block {
            Some(Block::CuckooClock | Block::MysteriousCuckooClock) => {
                tick_clock(host, pos, speed != 0.0);
            }
            // `clientState.chase(state, .2, EXP)`, `tickChaser`.
            Some(Block::AnalogLever) => CLIENT.with_borrow_mut(|c| {
                let Some(&(state, ..)) = c.levers.get(&pos) else {
                    return;
                };
                let v = c.lever_shown.entry(pos).or_default();
                v.0 = v.1;
                v.1 += (f32::from(state) - v.1) * 0.2;
            }),
            _ => {}
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl RedstoneEntity {
    pub(crate) fn submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::glue::Submit<'_>,
    ) {
        let Some((block, info)) = client_state(host, event.state) else {
            return;
        };
        let facing = info.facing;
        let pos = event.pos;
        match block {
            Block::RedstoneLink => {
                let shown = if event.riding.is_some() {
                    event
                        .carried()
                        .and_then(super::carried::link_key)
                        .zip(facing)
                } else {
                    CLIENT
                        .with_borrow(|c| c.links.get(&pos).cloned())
                        .map(|(f, k)| (k, f))
                };
                if let Some((key, facing)) = shown.filter(|_| event.slots_seen(host)) {
                    draw_link(host, event.draw, facing, &key);
                }
            }
            Block::AnalogLever => {
                // A riding one's `clientState` stays where it starts.
                let shown = if event.riding.is_some() {
                    info.face.zip(facing).map(|(face, f)| (0.0, face, f))
                } else {
                    shown_lever(pos, event.draw.partial())
                };
                if let Some((state, face, facing)) = shown {
                    draw_lever(host, event.draw, state, face, facing);
                }
            }
            Block::PulseRepeater | Block::PulseExtender | Block::PulseTimer => {
                let progress = if event.riding.is_some() {
                    event.carried().map_or(0.0, super::carried::diode_progress)
                } else {
                    let now = event.draw.game_time();
                    shown_diode(block, event.entity.nbt(), now)
                };
                draw_diode_indicator(host, event.draw, progress);
            }
            Block::CuckooClock | Block::MysteriousCuckooClock => {
                let Some(facing) = facing else {
                    return;
                };
                draw_clock_hands(event.draw, pos, facing);
                let running = CLIENT.with_borrow(|c| {
                    c.cuckoos
                        .iter()
                        .find(|a| a.0 == pos)
                        .map(|a| (a.1, a.2))
                        .filter(|a| a.1 <= 101)
                });
                draw_clock_doors(event.draw, facing, running);
            }
            _ => {}
        }
    }
}

/// The first part's speed the kinetic block entity's data holds (`Speeds`).
fn speed_of(nbt: &crate::platform::Compound) -> f32 {
    match nbt.get(&"Speeds".into()) {
        Some(Tag::List(l)) => match l.first() {
            Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// Draws block `name` (`part_cuckoo_pig`, one of the content's part models) facing up.
fn draw_part(draw: &mut dyn BlockEntityDrawContext, name: &str) {
    if let Some(b) = states::partial(name) {
        crate::glue::states::draw_block(&mut *draw, b, &[("facing", "up")]);
    }
}

/// `LinkRenderer`: each slot's item drawn in it.
fn draw_link(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    facing: Dir,
    key: &create_engine::link::Key,
) {
    for (i, (first, item)) in [(true, &key.0), (false, &key.1)].into_iter().enumerate() {
        if item.is_empty() {
            continue;
        }
        // `Frequency.getStack`: a dyed item in its colour.
        let Some(stack) = super::frequency_stack(host, item) else {
            continue;
        };
        // `isGui3d`: an item with a 3D model is drawn whole.
        let block_item = host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
        let pose = create_engine::link::slot_pose(facing, first, block_item);
        draw.push();
        pose::apply(draw, &pose);
        draw.item(&stack, ItemDisplayContext::Fixed, None, i as i32);
        draw.pop();
    }
}

/// `BrassDiodeRenderer`: the indicator (`AllPartialModels.FLEXPEATER_INDICATOR`) over the
/// diode, from dark to bright red as its count nears its delay. The count goes on from what the
/// server last put in the block entity (`ticks::DIODE_SHOWN`).
fn draw_diode_indicator(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    progress: f32,
) {
    if let Some(m) = models::get(host, models::DIODE_INDICATOR) {
        let color = create_engine::diode::indicator_color(progress);
        models::cubes(draw, &m, color);
    }
}

/// How far a standing diode's count is (`getProgress`) at game time `now`.
fn shown_diode(block: Block, nbt: &Compound, now: i64) -> f32 {
    use create_engine::diode::{self, Kind};
    let kind = match block {
        Block::PulseExtender => Kind::Extender,
        Block::PulseTimer => Kind::Timer,
        _ => Kind::Repeater,
    };
    match nbt.get(&super::ticks::DIODE_SHOWN.into()) {
        Some(Tag::LongArray(v)) if v.len() == 4 => {
            diode::progress_after(kind, v[0] as i32, v[1] as i32, v[2] != 0, now - v[3])
        }
        _ => 0.0,
    }
}

/// `AnalogLeverRenderer`: the handle turned by the lever's (chased) state, and the indicator
/// (`AllPartialModels.ANALOG_LEVER_INDICATOR`) from dark to bright red with it.
pub(in crate::glue) fn draw_lever(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    state: f32,
    face: Face,
    facing: Dir,
) {
    draw.push();
    pose::apply(
        draw,
        &create_engine::lever::handle_pose(face, facing, state),
    );
    draw_part(draw, "part_analog_lever_handle");
    draw.pop();
    // The indicator (`AllPartialModels.ANALOG_LEVER_INDICATOR`).
    let Some(m) = models::get(host, models::ANALOG_LEVER_INDICATOR) else {
        return;
    };
    draw.push();
    pose::apply(draw, &create_engine::lever::handle_pose(face, facing, 0.0));
    models::cubes(
        draw,
        &m,
        create_engine::diode::indicator_color(state / 15.0),
    );
    draw.pop();
}

/// The lever at `pos`: its eased state, its face and its facing.
fn shown_lever(pos: [i32; 3], partial: f32) -> Option<(f32, Face, Dir)> {
    CLIENT.with_borrow(|c| {
        let (_, face, facing) = c.levers.get(&pos).copied()?;
        let (last, now) = c.lever_shown.get(&pos).copied().unwrap_or_default();
        Some((last + (now - last) * partial, face, facing))
    })
}

/// The unit vector of `axis`.
fn axis_vector(axis: Axis) -> [f32; 3] {
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        Axis::Y => [0.0, 1.0, 0.0],
        Axis::Z => [0.0, 0.0, 1.0],
    }
}

/// `CuckooClockRenderer`'s hands of the clock at `pos` facing `facing`, where its client tick
/// left them (`getValue(partialTicks)`).
fn draw_clock_hands(draw: &mut dyn BlockEntityDrawContext, pos: [i32; 3], facing: Dir) {
    let partial = draw.partial();
    let (hour, minute) = CLIENT.with_borrow(|c| {
        let h = c.hands.get(&pos).copied().unwrap_or_default();
        let lerp = |v: (f32, f32)| v.0 + (v.1 - v.0) * partial;
        (lerp(h.hour), lerp(h.minute))
    });
    let hp = cuckoo::hand_pose(facing);
    for (name, angle) in [
        ("part_cuckoo_hour_hand", hour),
        ("part_cuckoo_minute_hand", minute),
    ] {
        draw.push();
        draw.translate(hp.offset);
        draw.rotate_about(axis_vector(hp.axis), hp.sign * angle, [0.5; 3]);
        pose::apply(draw, &hp.pose);
        draw_part(draw, name);
        draw.pop();
    }
}

/// `CuckooClockRenderer`'s doors and figure of the clock facing `facing`, at its animation's
/// tick (`running`): the doors at their angle about their hinges, the pig or creeper standing out
/// as far as they are open; without one the doors are shut and no figure.
fn draw_clock_doors(
    draw: &mut dyn BlockEntityDrawContext,
    facing: Dir,
    running: Option<(Animation, u32)>,
) {
    let angle = running.map_or(0.0, |(kind, value)| cuckoo::door_angle(kind, value as f32));
    let mut put = |name: &str, p: cuckoo::YPose| {
        draw.push();
        draw.translate(p.offset);
        draw.rotate_about([0.0, 1.0, 0.0], p.angle, [0.5; 3]);
        pose::apply(draw, &p.pose);
        draw_part(draw, name);
        draw.pop();
    };
    put(
        "part_cuckoo_left_door",
        cuckoo::door_pose(facing, true, angle),
    );
    put(
        "part_cuckoo_right_door",
        cuckoo::door_pose(facing, false, angle),
    );
    if let Some((kind, _)) = running {
        let name = if kind == Animation::Pig {
            "part_cuckoo_pig"
        } else {
            "part_cuckoo_creeper"
        };
        put(
            name,
            cuckoo::figure_pose(facing, cuckoo::figure_offset(angle)),
        );
    }
}

/// The analog lever at `pos`'s state as its client last heard it.
pub(super) fn lever_state(pos: [i32; 3]) -> Option<u8> {
    CLIENT.with_borrow(|c| c.levers.get(&pos).map(|l| l.0))
}

/// The frequency slot under the crosshair: its link, its value box, whether it is the first, and
/// whether it has a frequency.
pub(crate) struct Looked {
    pub(crate) pos: [i32; 3],
    pub(crate) pose: Pose,
    first: bool,
    pub(crate) filled: bool,
}

/// `LinkRenderer.tick`: the slot looked at of Create's link or an addon's.
pub(crate) fn looked_at(host: &dyn ClientHost) -> Option<Looked> {
    let Some(CrosshairTarget::Block { pos, state, hit }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let local = [0, 1, 2].map(|i| hit.point[i] - f64::from(pos[i]));
    let (first, pose) = match client_state(host, state) {
        Some((Block::RedstoneLink, info)) => {
            let facing = info.facing?;
            let first = create_engine::link::hit_slot(facing, local)?;
            let pose = Pose {
                at: create_engine::link::slot_offset(facing, first).map(|v| v as f32),
                turn: [
                    create_engine::link::slot_y_rot(facing),
                    create_engine::link::slot_x_rot(facing),
                    0.0,
                ],
                scale: 0.4975,
            };
            (first, pose)
        }
        Some(_) => return None,
        None => super::addon_links::client_slot(host, pos, local)?,
    };
    let filled = link_key(pos).is_some_and(|k| {
        !if first {
            k.0.is_empty()
        } else {
            k.1.is_empty()
        }
    });
    Some(Looked {
        pos,
        pose,
        first,
        filled,
    })
}

impl Looked {
    /// Its hover tip: which frequency, and how to set it.
    pub(crate) fn tip(&self, host: &dyn ClientHost) -> Vec<String> {
        use crate::glue::interaction::{CLICK_TO_REPLACE, CLICK_TO_SET};
        let say = |(key, en): (&str, &str)| {
            host.translate(&format!("create.{key}"))
                .unwrap_or_else(|| en.to_owned())
        };
        let label = if self.first {
            ("logistics.firstFrequency", "Frequency #1")
        } else {
            ("logistics.secondFrequency", "Frequency #2")
        };
        let how = if self.filled {
            CLICK_TO_REPLACE
        } else {
            CLICK_TO_SET
        };
        vec![say(label), say(how)]
    }
}

/// The redstone link frequencies at `pos` as its client last heard them.
pub(super) fn link_key(pos: [i32; 3]) -> Option<create_engine::link::Key> {
    CLIENT.with_borrow(|c| c.links.get(&pos).map(|(_, k)| k.clone()))
}
