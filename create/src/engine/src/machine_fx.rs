//! Where Create's machines throw their particles while they work, and how fast: the mixer's
//! and millstone's crumbs, the press's, the crushing wheels', the saw's, the blaze burner's smoke
//! and flames, the mechanical crafter's, the spout's drips and splash, and the dust a held belt
//! connector draws to the shaft it would reach. Each takes the client's random numbers from
//! `r` (`nextFloat`, 0 to 1) in the order Create draws them.

use crate::ejector::rotate_y;
use crate::fan::Heat;
use crate::kinetics::{Axis, Dir};
use crate::press::Mode;

/// A client's random numbers, 0 to 1 (`RandomSource.nextFloat`).
pub type Rand<'a> = &'a mut dyn FnMut() -> f32;

/// One particle: where it starts and how it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spawn {
    pub at: [f64; 3],
    pub motion: [f64; 3],
}

/// `VecHelper.getCenterOf`.
pub fn centre(pos: [i32; 3]) -> [f64; 3] {
    pos.map(|v| f64::from(v) + 0.5)
}

/// `VecHelper.offsetRandomly(v, r, radius)`: each axis moved by up to `radius` either way.
fn offset_randomly(v: [f64; 3], r: Rand<'_>, radius: f32) -> [f64; 3] {
    let mut out = v;
    for o in &mut out {
        *o += f64::from((r() - 0.5) * 2.0 * radius);
    }
    out
}

/// `RandomSource.nextInt(n)`.
fn next_int(r: Rand<'_>, n: i32) -> i32 {
    ((r() * n as f32) as i32).min(n - 1)
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    a.map(|v| v * s)
}

fn mul(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

/// `Vec3.normalize`: none for a vector shorter than 1e-4.
fn normalize(a: [f64; 3]) -> [f64; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        scale(a, 1.0 / l)
    }
}

/// `VecHelper.axisAlingedPlaneOf`: one on the two axes across `v`, none along it.
fn plane_of(v: [f64; 3]) -> [f64; 3] {
    normalize(v).map(|c| 1.0 - c.abs())
}

/// `spillParticle` (`MechanicalMixerBlockEntity`) and `spawnParticles`
/// (`MillstoneBlockEntity`): a crumb at `radius` from the centre of `pos`, `down` below it,
/// thrown a little round the way the machine turns (`clockwise`: a speed above 0) and `lift` up.
fn swirl(pos: [i32; 3], clockwise: bool, radius: f64, lift: f64, down: f64, r: Rand<'_>) -> Spawn {
    let angle = f64::from(r() * 360.0);
    let offset = rotate_y([0.0, 0.0, radius], angle);
    let target = add(
        rotate_y(offset, if clockwise { 25.0 } else { -25.0 }),
        [0.0, lift, 0.0],
    );
    let at = add(offset, centre(pos));
    let motion = offset_randomly(sub(target, offset), r, 1.0 / 128.0);
    Spawn {
        at: [at[0], at[1] - down, at[2]],
        motion,
    }
}

/// `MechanicalMixerBlockEntity.spillParticle`: a crumb of something in the basin two below the
/// mixer at `pos`, spun the way it turns. One per stack and per tank, every client tick the head
/// works the bottom of its cycle (`runningTicks == 20`, `renderParticles`).
pub fn mixer_spill(pos: [i32; 3], speed: f32, r: Rand<'_>) -> Spawn {
    swirl(pos, speed > 0.0, 0.25, 0.25, 1.75, r)
}

/// `MillstoneBlockEntity.spawnParticles`: a crumb of its input on its rim, spun the way it turns,
/// every client tick it mills.
pub fn millstone(pos: [i32; 3], speed: f32, r: Rand<'_>) -> Spawn {
    swirl(pos, speed > 0.0, 0.5, 0.0, 0.0, r)
}

/// `PressingBehaviour.getParticleAmount` of the mechanical press.
pub const PRESS_PARTICLES: usize = 15;

/// `PressingBehaviour.spawnParticles` for one of the stacks the server told (`ParticleItems`):
/// over a basin 20 crumbs of what is left in it (`makeCompactingParticleEffect`), else 15 of what
/// was pressed thrown out round the head (`makePressingParticleEffect`).
pub fn press(pos: [i32; 3], mode: Mode, r: Rand<'_>) -> Vec<Spawn> {
    let below = |n: i32| centre([pos[0], pos[1] - n, pos[2]]);
    match mode {
        Mode::Basin => {
            let at = below(2);
            (0..20)
                .map(|_| {
                    let m = mul(offset_randomly([0.0; 3], r, 0.175), [1.0, 0.0, 1.0]);
                    Spawn {
                        at,
                        motion: [m[0], m[1] + 0.25, m[2]],
                    }
                })
                .collect()
        }
        Mode::Belt | Mode::World => {
            let at = if mode == Mode::Belt {
                add(below(2), [0.0, 0.5, 0.0])
            } else {
                add(below(1), [0.0, -0.25, 0.0])
            };
            let amount = PRESS_PARTICLES;
            (0..amount)
                .map(|_| {
                    let m = mul(offset_randomly([0.0; 3], r, 0.125), [1.0, 0.0, 1.0]);
                    let up = if amount != 1 { 0.125 } else { 1.0 / 16.0 };
                    Spawn {
                        at: [at[0], at[1] - 0.25, at[2]],
                        motion: [m[0], m[1] + up, m[2]],
                    }
                })
                .collect()
        }
    }
}

/// `CrushingWheelControllerBlockEntity.spawnParticles`: four crumbs anywhere in the controller,
/// still, every tick it crushes its input (not while it holds an entity).
pub fn crusher(pos: [i32; 3], r: Rand<'_>) -> [Spawn; 4] {
    std::array::from_fn(|_| {
        let at = [0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(r()));
        Spawn {
            at,
            motion: [0.0; 3],
        }
    })
}

/// What the saw facing up at `pos` shows of its cut (`SawBlockEntity.spawnParticles`): told
/// `remaining` of `duration` ticks, `applied` once it cut, moving its items along `movement`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SawWork {
    pub remaining: f32,
    pub duration: f32,
    pub applied: bool,
    pub movement: [i32; 3],
    /// The input is a block's item: its block's crumbs, faster.
    pub block: bool,
}

/// The saw's `remainingTime` a client works out `elapsed` ticks after it was told `remaining`:
/// its own `tick` takes `clamp(|speed| / 24, 1, 128)` off each tick once it started (-1 is not
/// started).
pub fn saw_remaining(remaining: f32, speed: f32, elapsed: i64) -> f32 {
    if remaining == -1.0 || speed == 0.0 {
        return remaining;
    }
    remaining - (speed.abs() / 24.0).clamp(1.0, 128.0) * elapsed.max(0) as f32
}

/// `SawBlockEntity.spawnParticles`: one crumb of its input over the blade, where the item is,
/// thrown back along its way; each client tick it cuts (`remainingTime > 0` after the tick).
pub fn saw(pos: [i32; 3], w: &SawWork, r: Rand<'_>) -> Option<Spawn> {
    if w.remaining == -1.0 || w.remaining <= 0.0 {
        return None;
    }
    let speed = if w.block { 1.0 } else { 0.125 };
    let v = w.movement.map(f64::from);
    let c = centre(pos);
    let mut offset = if w.duration != 0.0 {
        w.remaining / w.duration
    } else {
        0.0
    };
    offset /= 2.0;
    if w.applied {
        offset -= 0.5;
    }
    let offset = f64::from(offset);
    let up = f64::from(r()) * speed;
    Some(Spawn {
        at: [c[0] - v[0] * offset, c[1] + 0.45, c[2] - v[2] * offset],
        motion: [-v[0] * speed, up, -v[2] * speed],
    })
}

/// `SawBlockEntity.spawnEventParticles`, as it cuts (`PlayEvent`): ten crumbs of what it cut
/// thrown up off the blade. Create gives each the y of its motion for z too.
pub fn saw_cut(pos: [i32; 3], r: Rand<'_>) -> [Spawn; 10] {
    let at = add(centre(pos), [0.0, 5.0 / 16.0, 0.0]);
    std::array::from_fn(|_| {
        let m = offset_randomly([0.0, 0.25, 0.0], r, 0.125);
        Spawn {
            at,
            motion: [m[0], m[1], m[1]],
        }
    })
}

/// A blaze burner's particle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurnerFx {
    LargeSmoke,
    Flame,
    SoulFireFlame,
}

/// `BlazeBurnerBlockEntity.spawnParticles` each client tick: a burner that burns at all smokes
/// one tick in four, over a block with a collision shape only one in eight of those; fading to
/// kindled flames lick round it, seething soul flames. `open`: nothing solid above it, asked only
/// on the ticks that throw something.
pub fn burner(
    pos: [i32; 3],
    heat: Heat,
    open: impl FnOnce() -> bool,
    r: Rand<'_>,
) -> Vec<(BurnerFx, Spawn)> {
    if heat == Heat::None {
        return Vec::new();
    }
    let c = centre(pos);
    let v = add(c, mul(offset_randomly([0.0; 3], r, 0.125), [1.0, 0.0, 1.0]));
    if next_int(r, 4) != 0 {
        return Vec::new();
    }
    let open = open();
    let mut out = Vec::new();
    if open || next_int(r, 8) == 0 {
        out.push((
            BurnerFx::LargeSmoke,
            Spawn {
                at: v,
                motion: [0.0; 3],
            },
        ));
    }
    let y_motion = if open {
        0.0625
    } else {
        f64::from(r()) * 0.0125
    };
    let dir = normalize(mul(offset_randomly([0.0; 3], r, 0.5), [1.0, 0.25, 1.0]));
    let reach = (if open { 0.25 } else { 0.5 }) + f64::from(r()) * 0.125;
    let v2 = add(add(c, scale(dir, reach)), [0.0, 0.5, 0.0]);
    let flame = if heat >= Heat::Seething {
        Some(BurnerFx::SoulFireFlame)
    } else if heat >= Heat::Fading {
        Some(BurnerFx::Flame)
    } else {
        None
    };
    if let Some(f) = flame {
        out.push((
            f,
            Spawn {
                at: v2,
                motion: [0.0, y_motion, 0.0],
            },
        ));
    }
    out
}

/// `BlazeBurnerMovementBehaviour.tick`: the large smoke of a burner's blaze on a structure, its
/// centre `at` and having moved `by` in this tick: one tick in three, while it nearly stands.
pub fn riding_burner(at: [f64; 3], by: [f64; 3], r: Rand<'_>) -> Option<Spawn> {
    let at = add(
        at,
        mul(offset_randomly([0.0; 3], r, 0.125), [1.0, 0.0, 1.0]),
    );
    let stands = by.iter().map(|v| v * v).sum::<f64>().sqrt() < 1.0 / 64.0;
    (next_int(r, 3) == 0 && stands).then_some(Spawn {
        at,
        motion: [0.0; 3],
    })
}

/// `LitBlazeBurnerBlock.animateTick`: the smoke of a burner lit with flint and steel, from the
/// level random's draws in Java's order: `nextDouble`, `nextBoolean` across, two `nextDouble`
/// up, `nextDouble`, `nextBoolean` along.
pub fn lit_burner_smoke(pos: [i32; 3], x: (f64, bool), y: (f64, f64), z: (f64, bool)) -> Spawn {
    let side = |(d, b): (f64, bool)| d / 3.0 * if b { 1.0 } else { -1.0 };
    Spawn {
        at: [
            f64::from(pos[0]) + 0.5 + side(x),
            f64::from(pos[1]) + y.0 + y.1,
            f64::from(pos[2]) + 0.5 + side(z),
        ],
        motion: [0.0, 0.07, 0.0],
    }
}

/// The same tick's crackle, one time in ten: its volume and pitch from two `nextFloat`s.
pub fn lit_burner_crackle(volume: f32, pitch: f32) -> (f32, f32) {
    (0.25 + volume * 0.25, pitch * 0.7 + 0.6)
}

/// `BlazeBurnerBlock.animateTick`: the crackle of a burner with a blaze in it, one time in ten:
/// its volume and pitch from two `nextFloat`s.
pub fn burner_crackle(volume: f32, pitch: f32) -> (f32, f32) {
    (0.5 + volume, pitch * 0.7 + 0.6)
}

/// The same tick's soul over a soul flame, one time in eight: `nextDouble`, `nextBoolean` across,
/// `nextDouble` up, `nextDouble`, `nextBoolean` along, `nextDouble` for how fast it rises.
pub fn lit_burner_soul(pos: [i32; 3], x: (f64, bool), y: f64, z: (f64, bool), rise: f64) -> Spawn {
    let side = |(d, b): (f64, bool)| d / 4.0 * if b { 1.0 } else { -1.0 };
    Spawn {
        at: [
            f64::from(pos[0] as f32 + 0.5) + side(x),
            f64::from(pos[1] as f32 + 0.3) + y / 2.0,
            f64::from(pos[2] as f32 + 0.5) + side(z),
        ],
        motion: [0.0, rise * 0.04 + 0.04, 0.0],
    }
}

/// The same tick's lava ember from a regular flame, one time in five, from two `nextFloat`s.
pub fn lit_burner_ember(pos: [i32; 3], x: f32, z: f32) -> Spawn {
    Spawn {
        at: pos.map(|c| f64::from(c as f32 + 0.5)),
        motion: [f64::from(x / 2.0), 5.0e-5, f64::from(z / 2.0)],
    }
}

/// `BlazeBurnerBlockEntity.spawnParticleBurst`: twenty flames (soul flames for blaze cake or a
/// creative cake set to seething) thrown out round the burner as it takes its fuel.
pub fn burner_burst(pos: [i32; 3], r: Rand<'_>) -> [Spawn; 20] {
    let c = centre(pos);
    std::array::from_fn(|_| {
        let offset = normalize(mul(offset_randomly([0.0; 3], r, 0.5), [1.0, 0.25, 1.0]));
        let reach = 0.5 + f64::from(r()) * 0.125;
        Spawn {
            at: add(add(c, scale(offset, reach)), [0.0, 0.125, 0.0]),
            motion: scale(offset, 1.0 / 32.0),
        }
    })
}

/// `MechanicalCrafterBlockEntity.tick` while it crafts, on a client: a crit over its front
/// that closes in as the countdown runs out (`countDown`, from 2000), after its first half.
pub fn crafter_crit(pos: [i32; 3], facing: Dir, count_down: f32, r: Rand<'_>) -> Option<[f64; 3]> {
    let progress = f64::from(count_down / 2000.0);
    let f = facing.offset().map(f64::from);
    let front = add(scale(f, 0.65), centre(pos));
    let off = normalize(mul(offset_randomly([0.0; 3], r, 0.125), plane_of(f)));
    let at = add(scale(off, progress * 0.5), front);
    (progress > 0.5).then_some(at)
}

/// The same tick past the countdown's first half, once: ten crumbs of what it makes thrown
/// out over its front.
pub fn crafter_burst(pos: [i32; 3], facing: Dir, r: Rand<'_>) -> [Spawn; 10] {
    let f = facing.offset().map(f64::from);
    let front = add(scale(f, 0.65), centre(pos));
    std::array::from_fn(|_| {
        let v = scale(
            normalize(mul(offset_randomly([0.0; 3], r, 0.125), plane_of(f))),
            0.25,
        );
        Spawn {
            at: add(v, front),
            motion: scale(v, 0.35),
        }
    })
}

/// `MechanicalCrafterBlockEntity.read` on a client, as a crafter that held items has passed them
/// on (`EXPORTING` to `WAITING`): one crit between it and the crafter it points to.
pub fn crafter_passed(pos: [i32; 3], facing: Dir, target: Dir) -> [f64; 3] {
    let f = facing.offset().map(f64::from);
    let t = target.offset().map(f64::from);
    add(add(scale(f, 0.75), centre(pos)), t)
}

/// `NozzleBlockEntity.tick` on a client, for a nozzle of `range` whose fan pushes as far as
/// `push_distance`: now and then a puff, the more often the further it reaches, flying out of it
/// while it pushes and into it while it pulls.
pub fn nozzle(
    pos: [i32; 3],
    range: f32,
    pushing: bool,
    push_distance: i32,
    r: Rand<'_>,
) -> Option<Spawn> {
    if range == 0.0 || next_int(r, (push_distance - range as i32).clamp(1, 10)) != 0 {
        return None;
    }
    let middle = centre(pos);
    let at = offset_randomly(middle, r, if pushing { 1.0 } else { range / 2.0 });
    let back: [f64; 3] = std::array::from_fn(|i| middle[i] - at[i]);
    let length = back.iter().map(|v| v * v).sum::<f64>().sqrt();
    let speed = f64::from((range * if pushing { 0.025 } else { 1.0 }).clamp(0.0, 0.5));
    let way = if pushing { -speed } else { speed };
    let motion = if length < 1e-4 {
        [0.0; 3]
    } else {
        scale(back, way / length)
    };
    Some(Spawn { at, motion })
}

/// `FluidTankBlock.useItemOn` on a client: a drop of the fluid at `click`, on the surface of a
/// tank `height` high whose lowest block is at `bottom` and that is now `full` (0 to 1), flying
/// to the player at `player`.
pub fn tank_drop(bottom: i32, height: i32, full: f32, click: [f64; 3], player: [f64; 3]) -> Spawn {
    let y = bottom as f32 + full * (height as f32 - 0.5) + 0.25;
    let at = [click[0], f64::from(y), click[2]];
    let motion = std::array::from_fn(|i| (player[i] - at[i]) * f64::from(1.0f32 / 20.0));
    Spawn {
        at: add(at, motion),
        motion,
    }
}

/// `SpoutBlockEntity.tick` on a client: it drips each tick of its cycle that leaves 8 or more
/// (`processingTicks >= 8`, after counting down from `FILLING_TIME`), so `elapsed` 1 to 12 ticks
/// after its cycle started.
pub fn spout_drips(elapsed: i64) -> bool {
    let left = i64::from(crate::spout::FILLING_TIME) - elapsed;
    elapsed >= 1 && left >= 8
}

/// `SpoutBlockEntity.spawnProcessingParticles`: a drop half a block under its centre, falling.
pub fn spout_drip(pos: [i32; 3]) -> Spawn {
    Spawn {
        at: add(centre(pos), [0.0, -0.5, 0.0]),
        motion: [0.0, -0.1, 0.0],
    }
}

/// `SpoutBlockEntity.spawnSplash`, as it fills (`Splash`): twenty drops thrown up from what it
/// filled, two blocks down.
pub fn spout_splash(pos: [i32; 3], r: Rand<'_>) -> [Spawn; 20] {
    let at = add(centre(pos), [0.0, -(2.0 - 5.0 / 16.0), 0.0]);
    std::array::from_fn(|_| {
        let m = offset_randomly([0.0; 3], r, 0.125);
        Spawn {
            at,
            motion: [m[0], m[1].abs(), m[2]],
        }
    })
}

/// `FluidFX.splash`: twenty bits of a fluid's block out of the middle of the block at `pos`.
pub fn sploosh(pos: [i32; 3], r: Rand<'_>) -> [Spawn; 20] {
    std::array::from_fn(|_| {
        let motion = offset_randomly([0.0; 3], r, 0.25);
        Spawn {
            at: add(centre(pos), motion),
            motion,
        }
    })
}

/// `BeltConnectorHandler`'s dust colours: green where the belt would connect, red where not.
pub const CAN_CONNECT: [f32; 3] = [0.3, 0.9, 0.5];
pub const CANNOT_CONNECT: [f32; 3] = [0.9, 0.3, 0.5];

/// `BeltConnectorHandler.tick` with nothing under the crosshair: one tick in fifty a green
/// speck somewhere round the first shaft.
pub fn belt_unaimed(first: [i32; 3], r: Rand<'_>) -> Option<[f64; 3]> {
    if next_int(r, 50) != 0 {
        return None;
    }
    let mut at = centre(first);
    for a in &mut at {
        *a += f64::from((r() - 0.5) * 2.0 * 0.25);
    }
    Some(at)
}

/// `BeltConnectorHandler.tick` aiming at `selected` from the first shaft along `axis`: specks of
/// dust (one in ten of each sixteenth of a block) on the line the belt would take, green or red
/// as it would connect. None where a belt along `axis` cannot go that way.
pub fn belt_aimed(axis: Axis, first: [i32; 3], selected: [i32; 3], r: Rand<'_>) -> Vec<[f64; 3]> {
    let start = first.map(f64::from);
    let mut end = selected.map(f64::from);
    let along = match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    end[along] = start[along];
    let diff = sub(end, start);
    let [x, y, z] = diff.map(f64::abs);
    let length = x.max(y).max(z) as f32;
    let mut step = normalize(diff);
    let sames = i32::from(x == y) + i32::from(y == z) + i32::from(z == x);
    if sames == 0 {
        let mut closest = f32::MAX;
        let mut best = [0.0; 3];
        for i in -1..=1 {
            for j in -1..=1 {
                for k in -1..=1 {
                    if [i, j, k][along] != 0 {
                        continue;
                    }
                    if axis == Axis::Y && i != 0 && k != 0 {
                        continue;
                    }
                    if i == 0 && j == 0 && k == 0 {
                        continue;
                    }
                    let d = [i, j, k].map(f64::from);
                    let s = sub(step, d);
                    let distance = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt() as f32;
                    if distance < closest {
                        closest = distance;
                        best = d;
                    }
                }
            }
        }
        step = best;
    }
    if axis == Axis::Y && step[0] != 0.0 && step[2] != 0.0 {
        return Vec::new();
    }
    let step = step.map(|v| if v == 0.0 { 0.0 } else { v.signum() });
    (0..)
        .map(|n| n as f32 * 0.0625)
        .take_while(|f| *f < length)
        .filter_map(|f| {
            let at = add(start, scale(step, f64::from(f)));
            (next_int(r, 10) == 0).then(|| add(at, [0.5; 3]))
        })
        .collect()
}

/// The mod-message channel that brings clients the machines' one-off particles, which Create's
/// clients spawn as they read a block entity's update (`ParticleItems`, `Splash`) or as their
/// own click takes effect (`spawnParticleBurst`).
pub const CHANNEL: &str = "create:machine_fx";

/// One of those messages.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// The press at `pos` pressed `items` ([`press`]).
    Press {
        pos: [i32; 3],
        mode: Mode,
        items: Vec<String>,
    },
    /// The spout at `pos` filled what is below with `fluid` (a fluid's key) ([`spout_splash`]).
    Splash { pos: [i32; 3], fluid: String },
    /// The burner at `pos` took fuel, burning `soul` flames ([`burner_burst`]).
    Burst { pos: [i32; 3], soul: bool },
    /// The stock link or stock ticker at `pos` sends a request (`WiFiEffectPacket`).
    Waves { pos: [i32; 3] },
    /// The redstone requester at `pos` asked its network, which had what it wants or `denied` it
    /// (`RedstoneRequesterEffectPacket`).
    Asked { pos: [i32; 3], denied: bool },
    /// A hose pulley took `fluid` (a fluid's key) out of the block at `pos` or poured it there
    /// (`FluidSplashPacket`) ([`sploosh`]).
    Sploosh { pos: [i32; 3], fluid: String },
}

/// How far off [`Told::Waves`] and [`Told::Asked`] show, and [`Told::Sploosh`].
pub const WAVES_RANGE: f64 = 32.0;
pub const SPLOOSH_RANGE: f64 = 10.0;

fn put_str(out: &mut Vec<u8>, s: &str) {
    let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(b.len() as u16).to_le_bytes());
    out.extend_from_slice(b);
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if data.len() < n {
        return None;
    }
    let (head, rest) = data.split_at(n);
    *data = rest;
    Some(head)
}

fn take_str(data: &mut &[u8]) -> Option<String> {
    let n = u16::from_le_bytes(take(data, 2)?.try_into().ok()?) as usize;
    String::from_utf8(take(data, n)?.to_vec()).ok()
}

/// `t` as bytes: its kind, position, then what it carries.
pub fn encode(t: &Told) -> Vec<u8> {
    let (kind, pos) = match t {
        Told::Press { pos, .. } => (0u8, pos),
        Told::Splash { pos, .. } => (1, pos),
        Told::Burst { pos, .. } => (2, pos),
        Told::Waves { pos } => (3, pos),
        Told::Asked { pos, .. } => (4, pos),
        Told::Sploosh { pos, .. } => (5, pos),
    };
    let mut out = vec![kind];
    for v in pos {
        out.extend_from_slice(&v.to_le_bytes());
    }
    match t {
        Told::Press { mode, items, .. } => {
            out.push(mode.index());
            let items = &items[..items.len().min(255)];
            out.push(items.len() as u8);
            for i in items {
                put_str(&mut out, i);
            }
        }
        Told::Splash { fluid, .. } | Told::Sploosh { fluid, .. } => put_str(&mut out, fluid),
        Told::Burst { soul: flag, .. } | Told::Asked { denied: flag, .. } => {
            out.push(u8::from(*flag));
        }
        Told::Waves { .. } => {}
    }
    out
}

/// What [`encode`] wrote; None for anything else.
pub fn decode(mut data: &[u8]) -> Option<Told> {
    let d = &mut data;
    let kind = take(d, 1)?[0];
    let mut pos = [0; 3];
    for p in &mut pos {
        *p = i32::from_le_bytes(take(d, 4)?.try_into().ok()?);
    }
    let told = match kind {
        0 => {
            let mode = match take(d, 1)?[0] {
                i @ 0..=2 => Mode::from_index(i),
                _ => return None,
            };
            let n = take(d, 1)?[0];
            let items = (0..n).map(|_| take_str(d)).collect::<Option<Vec<_>>>()?;
            Told::Press { pos, mode, items }
        }
        1 => Told::Splash {
            pos,
            fluid: take_str(d)?,
        },
        2 => Told::Burst {
            pos,
            soul: take(d, 1)?[0] != 0,
        },
        3 => Told::Waves { pos },
        4 => Told::Asked {
            pos,
            denied: take(d, 1)?[0] != 0,
        },
        5 => Told::Sploosh {
            pos,
            fluid: take_str(d)?,
        },
        _ => return None,
    };
    d.is_empty().then_some(told)
}

/// `VecHelper.rotate(v, degrees, axis)`.
fn rotate(v: [f64; 3], degrees: f64, axis: Axis) -> [f64; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    match axis {
        Axis::X => [v[0], v[1] * c - v[2] * s, v[2] * c + v[1] * s],
        Axis::Y => [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s],
        Axis::Z => [v[0] * c - v[1] * s, v[1] * c + v[0] * s, v[2]],
    }
}

/// `PlacardBlockEntity.spawnParticles` as it powers: ten specks in a ring on the face the placard
/// hangs on, `facing` away from its wall.
pub fn placard(pos: [i32; 3], facing: Dir, r: Rand<'_>) -> [Spawn; 10] {
    let normal = facing.offset().map(f64::from);
    let plane = plane_of(normal);
    std::array::from_fn(|_| {
        let ring = normalize(mul(offset_randomly([0.0; 3], r, 0.5), plane));
        Spawn {
            at: add(add(scale(ring, 0.45), scale(normal, -0.45)), centre(pos)),
            motion: [0.0; 3],
        }
    })
}

/// `PeculiarBellBlock.spawnConversionParticles`: 15 to 24 soul flames from the bell's middle.
pub fn bell_conversion(pos: [i32; 3], r: Rand<'_>) -> Vec<Spawn> {
    (0..next_int(r, 10) + 15)
        .map(|_| {
            let pitch = f64::from(r() * 120.0 - 90.0).to_radians();
            let yaw = f64::from(r() * 360.0).to_radians();
            // `Vec3.directionFromRotation`.
            let look = [
                -yaw.sin() * pitch.cos(),
                -pitch.sin(),
                yaw.cos() * pitch.cos(),
            ];
            Spawn {
                at: centre(pos),
                motion: scale(look, f64::from(r()) * 0.1 + 0.1),
            }
        })
        .collect()
}

/// `BlazeBurnerBlockItem.spawnCaptureEffects`: 40 flames from where the blaze was. Its smoke goes
/// to the world's origin in Create, where nobody sees it.
pub fn blaze_caught(at: [f64; 3], r: Rand<'_>) -> [Spawn; 40] {
    std::array::from_fn(|_| Spawn {
        at,
        motion: offset_randomly([0.0; 3], r, 0.125),
    })
}

/// `SuperGlueItem.spawnParticles` over a full block, as a sticker takes hold: 40 crumbs of slime
/// round the edge of the face it is stuck to.
pub fn sticker(pos: [i32; 3], facing: Dir, r: Rand<'_>) -> [Spawn; 40] {
    let normal = facing.offset().map(f64::from);
    let plane = plane_of(normal);
    let face = add(centre(pos), scale(normal, 0.5));
    std::array::from_fn(|_| {
        let offset = rotate(plane, f64::from(360.0 * r()), facing.axis());
        Spawn {
            at: add(face, offset.map(|v| v.clamp(-0.5, 0.5))),
            motion: scale(normalize(offset), 1.0 / 16.0),
        }
    })
}

/// `ExperienceBlock.animateTick`, one time in five: a spark over the block's faces, drifting by
/// `drift` (`nextGaussian`).
pub fn experience(pos: [i32; 3], drift: [f64; 3], r: Rand<'_>) -> Option<Spawn> {
    if next_int(r, 5) != 0 {
        return None;
    }
    let offset = offset_randomly([0.0; 3], r, 0.75).map(|v| v.clamp(-0.55, 0.55));
    Some(Spawn {
        at: add(offset, centre(pos)),
        motion: scale(drift, 0.005),
    })
}

/// `CrushingWheelControllerBlock.animateTick` between two wheels that crush: a crit anywhere in it.
pub fn crusher_crit(pos: [i32; 3], r: Rand<'_>) -> [f64; 3] {
    pos.map(|v| f64::from(v as f32 + r()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random() -> impl FnMut() -> f32 {
        let mut rng = crate::processing::Rng::new(11);
        move || rng.next_float()
    }

    #[test]
    fn a_nozzle_puffs_out_while_it_pushes_and_in_while_it_pulls() {
        let pos = [0, 64, 0];
        let out = nozzle(pos, 20.0, true, 20, &mut || 0.9).expect("every tick at full reach");
        assert!(out.at[0] > 0.5 && out.motion[0] > 0.0, "{out:?}");
        let length = out.motion.iter().map(|v| v * v).sum::<f64>().sqrt();
        assert!((length - 0.5).abs() < 1e-6, "{out:?}");
        let pulled = nozzle(pos, 20.0, false, 20, &mut || 0.9).expect("a puff");
        assert!(pulled.at[0] > 8.0 && pulled.motion[0] < 0.0, "{pulled:?}");
        assert_eq!(
            nozzle(pos, 3.0, true, 20, &mut || 0.9),
            None,
            "one tick in ten"
        );
        assert!(nozzle(pos, 3.0, true, 20, &mut || 0.05).is_some());
        assert_eq!(nozzle(pos, 0.0, true, 20, &mut || 0.0), None, "no air");
    }

    #[test]
    fn a_tank_s_drop_starts_on_its_surface() {
        let s = tank_drop(64, 2, 0.5, [0.5, 64.2, 1.0], [0.5, 65.0, 3.0]);
        assert_eq!(s.motion[1], 0.0, "{s:?}");
        assert!((s.at[1] - 65.0).abs() < 1e-6 && s.motion[2] > 0.09, "{s:?}");
    }

    #[test]
    fn a_placard_s_specks_ring_the_face_it_hangs_on() {
        for facing in Dir::ALL {
            let n = facing.offset().map(f64::from);
            for s in placard([3, 64, -5], facing, &mut random()) {
                let d = sub(s.at, centre([3, 64, -5]));
                let along: f64 = (0..3).map(|i| d[i] * n[i]).sum();
                let across = (d.iter().map(|v| v * v).sum::<f64>() - along * along).sqrt();
                assert!((along + 0.45).abs() < 1e-6 && (across - 0.45).abs() < 1e-6);
                assert_eq!(s.motion, [0.0; 3]);
            }
        }
    }

    #[test]
    fn a_bell_turning_haunted_throws_15_to_24_flames_mostly_up() {
        let mut r = random();
        for _ in 0..50 {
            let out = bell_conversion([0, 0, 0], &mut r);
            assert!((15..25).contains(&out.len()));
            for s in &out {
                let speed = s.motion.iter().map(|v| v * v).sum::<f64>().sqrt();
                assert!((0.0999..0.2001).contains(&speed));
                // A pitch of -90 (up) to 30 (down).
                assert!(s.motion[1] >= -0.5 * speed - 1e-6);
            }
        }
    }

    #[test]
    fn a_sticker_s_slime_stays_on_the_face_it_sticks_to() {
        for facing in Dir::ALL {
            let n = facing.offset().map(f64::from);
            for s in sticker([1, 2, 3], facing, &mut random()) {
                let d = sub(s.at, centre([1, 2, 3]));
                for i in 0..3 {
                    if n[i] == 0.0 {
                        assert!(d[i].abs() <= 0.5);
                    } else {
                        assert!((d[i] - 0.5 * n[i]).abs() < 1e-6);
                        assert!(s.motion[i].abs() < 1e-9);
                    }
                }
                let speed = s.motion.iter().map(|v| v * v).sum::<f64>().sqrt();
                assert!((speed - 1.0 / 16.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn experience_sparks_one_time_in_five_within_its_reach() {
        let mut r = random();
        let sparks: Vec<Spawn> = (0..1000)
            .filter_map(|_| experience([0, 0, 0], [1.0, 0.0, -1.0], &mut r))
            .collect();
        assert!((150..250).contains(&sparks.len()), "{}", sparks.len());
        assert!(
            sparks.iter().all(|s| s.motion == [0.005, 0.0, -0.005]
                && s.at.iter().all(|v| (v - 0.5).abs() <= 0.5501))
        );
    }

    #[test]
    fn a_carried_blaze_smokes_only_while_it_nearly_stands() {
        let mut rng = crate::processing::Rng::new(7);
        let mut r = || rng.next_float();
        let mut smokes = |by| {
            (0..300)
                .filter_map(|_| riding_burner([4.5, 10.5, 2.5], by, &mut r))
                .collect::<Vec<_>>()
        };
        let still = smokes([0.0, 0.0, 0.01]);
        assert!((70..130).contains(&still.len()), "{}", still.len());
        assert!(still.iter().all(|s| s.at[1] == 10.5
            && (s.at[0] - 4.5).abs() <= 0.125
            && (s.at[2] - 2.5).abs() <= 0.125
            && s.motion == [0.0; 3]));
        assert!(smokes([0.02, 0.0, 0.0]).is_empty());
    }

    #[test]
    fn a_lit_burner_smokes_within_a_third_across_and_two_blocks_up() {
        let s = lit_burner_smoke([4, 10, -2], (0.9, true), (0.5, 0.75), (0.3, false));
        assert_eq!(s.at, [4.0 + 0.5 + 0.3, 11.25, -2.0 + 0.5 - 0.1]);
        assert_eq!(s.motion, [0.0, 0.07, 0.0]);
        assert_eq!(lit_burner_crackle(1.0, 0.0), (0.5, 0.6));
        assert_eq!(burner_crackle(0.0, 0.0), (0.5, 0.6));
        assert_eq!(burner_crackle(1.0, 0.0), (1.5, 0.6));
    }

    #[test]
    fn a_lit_burner_throws_embers_and_a_soul_one_souls() {
        let s = lit_burner_soul([4, 10, -2], (0.8, true), 0.5, (0.4, false), 0.5);
        assert!(close(s.at, [4.7, 10.55, -1.6]), "{:?}", s.at);
        assert!(close(s.motion, [0.0, 0.06, 0.0]));
        let e = lit_burner_ember([4, 10, -2], 1.0, 0.5);
        assert_eq!(e.at, [4.5, 10.5, -1.5]);
        assert_eq!(e.motion, [0.5, 5.0e-5, 0.25]);
    }

    /// Random numbers in turn, then 0.5 for ever.
    fn seq(v: &[f32]) -> impl FnMut() -> f32 + '_ {
        let mut i = 0;
        move || {
            i += 1;
            v.get(i - 1).copied().unwrap_or(0.5)
        }
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5)
    }

    #[test]
    fn a_hose_s_block_bursts_from_its_middle() {
        let bits = sploosh([4, 10, -2], &mut seq(&[1.0, 0.5, 0.0]));
        assert_eq!(bits[0].at, [4.75, 10.5, -1.75]);
        assert_eq!(bits[0].motion, [0.25, 0.0, -0.25]);
        assert_eq!(bits[1].motion, [0.0; 3]);
    }

    #[test]
    fn what_requests_and_hoses_tell_crosses_the_wire() {
        let pos = [-1, 70, i32::MIN];
        for told in [
            Told::Waves { pos },
            Told::Asked { pos, denied: true },
            Told::Asked { pos, denied: false },
            Told::Sploosh {
                pos,
                fluid: "minecraft:lava".into(),
            },
        ] {
            let bytes = encode(&told);
            assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
            assert_eq!(decode(&bytes), Some(told));
        }
    }

    #[test]
    fn a_mixer_spills_under_its_head_into_the_basin() {
        // Angle 0: a quarter block south of its centre, 1.75 down; thrown 25° round and up.
        let s = mixer_spill([0, 10, 0], 32.0, &mut seq(&[0.0]));
        assert!(close(s.at, [0.5, 8.75, 0.75]), "{:?}", s.at);
        let t = rotate_y([0.0, 0.0, 0.25], 25.0);
        assert!(close(s.motion, [t[0], 0.25, t[2] - 0.25]), "{:?}", s.motion);
        let back = mixer_spill([0, 10, 0], -32.0, &mut seq(&[0.0]));
        assert!(back.motion[0] * s.motion[0] < 0.0);
    }

    #[test]
    fn a_millstone_throws_its_input_round_its_rim() {
        let s = millstone([2, 5, 2], 64.0, &mut seq(&[0.25]));
        let o = rotate_y([0.0, 0.0, 0.5], 90.0);
        assert!(close(s.at, [2.5 + o[0], 5.5, 2.5 + o[2]]), "{:?}", s.at);
        assert_eq!(s.motion[1], 0.0);
    }

    #[test]
    fn a_press_throws_fifteen_crumbs_and_compacts_twenty() {
        let world = press([0, 10, 0], Mode::World, &mut seq(&[]));
        assert_eq!(world.len(), 15);
        assert!(close(world[0].at, [0.5, 9.0, 0.5]));
        assert!(close(world[0].motion, [0.0, 0.125, 0.0]));
        let belt = press([0, 10, 0], Mode::Belt, &mut seq(&[]));
        assert!(close(belt[0].at, [0.5, 8.75, 0.5]));
        let basin = press([0, 10, 0], Mode::Basin, &mut seq(&[1.0, 0.0, 0.0]));
        assert_eq!(basin.len(), 20);
        assert!(close(basin[0].at, [0.5, 8.5, 0.5]));
        assert!(close(basin[0].motion, [0.175, 0.25, -0.175]));
    }

    #[test]
    fn crushing_wheels_crumble_four_inside_their_controller() {
        let s = crusher([3, 4, 5], &mut seq(&[0.1, 0.2, 0.3]));
        assert!(close(s[0].at, [3.1, 4.2, 5.3]));
        assert!(s.iter().all(|p| p.motion == [0.0; 3]));
    }

    #[test]
    fn a_saw_throws_crumbs_back_where_its_item_is() {
        let w = SawWork {
            remaining: 50.0,
            duration: 100.0,
            applied: false,
            movement: [1, 0, 0],
            block: true,
        };
        let s = saw([0, 0, 0], &w, &mut seq(&[0.5])).unwrap();
        assert!(close(s.at, [0.25, 0.95, 0.5]));
        assert!(close(s.motion, [-1.0, 0.5, 0.0]));
        let item = SawWork { block: false, ..w };
        let s = saw([0, 0, 0], &item, &mut seq(&[1.0])).unwrap();
        assert!(close(s.motion, [-0.125, 0.125, 0.0]));
        let done = SawWork {
            remaining: 0.0,
            ..w
        };
        assert_eq!(saw([0, 0, 0], &done, &mut seq(&[])), None);
        assert_eq!(saw_remaining(50.0, 48.0, 10), 30.0);
        assert_eq!(saw_remaining(-1.0, 48.0, 10), -1.0);
    }

    #[test]
    fn a_saw_s_cut_flies_up_with_its_y_for_z() {
        let s = saw_cut([0, 0, 0], &mut seq(&[0.5, 1.0, 0.5]));
        assert!(close(s[0].at, [0.5, 0.8125, 0.5]));
        assert!(close(s[0].motion, [0.0, 0.375, 0.375]));
    }

    #[test]
    fn a_burner_smokes_one_tick_in_four_and_flames_by_heat() {
        // Three for the smoke's place, then nextInt(4): 0.3 → 1, nothing.
        assert!(
            burner(
                [0; 3],
                Heat::Kindled,
                || true,
                &mut seq(&[0.5, 0.5, 0.5, 0.3])
            )
            .is_empty()
        );
        let open = burner(
            [0; 3],
            Heat::Kindled,
            || true,
            &mut seq(&[0.5, 0.5, 0.5, 0.0]),
        );
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].0, BurnerFx::LargeSmoke);
        assert_eq!(open[1].0, BurnerFx::Flame);
        assert_eq!(open[1].1.motion, [0.0, 0.0625, 0.0]);
        // Under a basin smoke only one in eight, and soul flames when seething.
        let under = burner(
            [0; 3],
            Heat::Seething,
            || false,
            &mut seq(&[0.5, 0.5, 0.5, 0.0, 0.5]),
        );
        assert_eq!(under.len(), 1);
        assert_eq!(under[0].0, BurnerFx::SoulFireFlame);
        let smoulder = burner(
            [0; 3],
            Heat::Smouldering,
            || true,
            &mut seq(&[0.5, 0.5, 0.5, 0.0]),
        );
        assert_eq!(
            smoulder.iter().map(|p| p.0).collect::<Vec<_>>(),
            [BurnerFx::LargeSmoke]
        );
        assert!(burner([0; 3], Heat::None, || true, &mut seq(&[])).is_empty());
    }

    #[test]
    fn a_burner_s_burst_rings_it() {
        let b = burner_burst([0; 3], &mut seq(&[1.0, 0.5, 0.5, 0.0]));
        assert!(close(b[0].at, [1.0, 0.625, 0.5]));
        assert!(close(b[0].motion, [1.0 / 32.0, 0.0, 0.0]));
    }

    #[test]
    fn a_crafter_crits_in_its_first_half_and_bursts_once() {
        assert!(crafter_crit([0; 3], Dir::South, 1500.0, &mut seq(&[1.0, 0.5, 0.5])).is_some());
        assert_eq!(crafter_crit([0; 3], Dir::South, 900.0, &mut seq(&[])), None);
        let at = crafter_crit([0; 3], Dir::South, 2000.0, &mut seq(&[1.0, 0.5, 0.5])).unwrap();
        assert!(close(at, [1.0, 0.5, 1.15]), "{at:?}");
        let b = crafter_burst([0; 3], Dir::North, &mut seq(&[1.0, 0.5, 0.5]));
        assert!(close(b[0].at, [0.75, 0.5, -0.15]));
        assert!(close(
            crafter_passed([0; 3], Dir::South, Dir::Up),
            [0.5, 1.5, 1.25]
        ));
    }

    #[test]
    fn a_spout_drips_for_twelve_ticks_then_splashes() {
        let drips: Vec<i64> = (0..25).filter(|e| spout_drips(*e)).collect();
        assert_eq!(drips, (1..=12).collect::<Vec<_>>());
        assert!(close(spout_drip([0, 3, 0]).at, [0.5, 3.0, 0.5]));
        let s = spout_splash([0, 3, 0], &mut seq(&[0.5, 0.0, 0.5]));
        assert!(close(s[0].at, [0.5, 1.8125, 0.5]));
        assert!(close(s[0].motion, [0.0, 0.125, 0.0]));
    }

    #[test]
    fn the_one_off_particles_cross_the_wire() {
        let all = [
            Told::Press {
                pos: [1, -2, 300],
                mode: Mode::Basin,
                items: vec!["minecraft:andesite".into(), "create:iron_nugget".into()],
            },
            Told::Splash {
                pos: [0, 64, -5],
                fluid: "minecraft:water".into(),
            },
            Told::Burst {
                pos: [7, 8, 9],
                soul: true,
            },
        ];
        for t in all {
            let bytes = encode(&t);
            assert_eq!(decode(&bytes), Some(t));
            assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        }
    }

    #[test]
    fn a_belt_connector_dusts_the_way_to_the_second_shaft() {
        // Every roll a hit: a speck each sixteenth over four blocks east.
        let line = belt_aimed(Axis::Z, [0, 0, 0], [4, 0, 3], &mut || 0.0);
        assert_eq!(line.len(), 64);
        assert!(close(line[16], [1.5, 0.5, 0.5]));
        // A vertical shaft's belt can't run diagonally across: nothing. Off the diagonal it
        // takes the nearest way it can go.
        assert!(belt_aimed(Axis::Y, [0, 0, 0], [2, 0, 2], &mut || 0.0).is_empty());
        let near = belt_aimed(Axis::Y, [0, 0, 0], [3, 0, 2], &mut || 0.0);
        assert!(close(near[16], [1.5, 0.5, 0.5]));
        // A diagonal of equal steps goes up as it goes along.
        let slope = belt_aimed(Axis::Z, [0, 0, 0], [2, 2, 0], &mut || 0.0);
        assert!(close(slope[16], [1.5, 1.5, 0.5]));
        assert!(belt_unaimed([0; 3], &mut seq(&[0.5])).is_none());
        assert!(close(
            belt_unaimed([0; 3], &mut seq(&[0.0, 1.0, 0.5, 0.0])).unwrap(),
            [0.75, 0.5, 0.25]
        ));
    }
}
