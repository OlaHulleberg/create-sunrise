//! What clients draw of the fluids: tanks' contents (`FluidTankRenderer`), hose pulleys' hoses
//! (`HosePulleyRenderer`) and valves' pointers (`FluidValveRenderer`), on the `create:kinetic`
//! block entity type.

use super::super::kinetics::{self, axis_vector, dir_name, speeds_of};
use super::super::states;
use super::{HOSE, saved, shown_tank};
use crate::glue::config;
use crate::platform::{
    BlockEntityClientTickEvent, BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockPart,
    ClientHost, FluidBoxOptions, FluidKey, FluidStack, Registrar, Tag,
};
use create_engine::Block;
use create_engine::chase::{ExpChase, Segments, TankLevel};
use create_engine::fluids::{Pointer, pointer_offset, valve_pipe_axis};
use create_engine::hose::Piece;
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;
use create_engine::tank::{Fluid, Multi};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The registry keys of the fluids the game has (`Fluid::id`, potions under
    /// `Fluid::POTION_ID`), resolved when models are baked and, for another fluid, once the
    /// client has met it ([`learn_keys`]): a fluid's box is drawn where no host is at hand
    /// (`fluid_box`).
    static KEYS: RefCell<HashMap<&'static str, FluidKey>> = RefCell::new(HashMap::new());
    /// How many of the engine's other fluids [`KEYS`] was last brought up to.
    static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fluids' keys, resolved again whenever models are baked.
pub(super) fn models_baked(host: &dyn ClientHost) {
    KEYS.with_borrow_mut(|keys| {
        *keys = Fluid::ALL
            .iter()
            .map(|f| f.id())
            .chain([Fluid::POTION_ID])
            .filter_map(|id| host.fluid_key(id).map(|key| (id, key)))
            .collect();
    });
    SEEN.set(0);
    learn_keys(host);
}

/// Resolves the keys of the other fluids the client met since last asked.
pub(crate) fn learn_keys(host: &dyn ClientHost) {
    let n = create_engine::tank::others_count();
    if SEEN.get() == n {
        return;
    }
    KEYS.with_borrow_mut(|keys| {
        for id in create_engine::tank::other_ids() {
            if !keys.contains_key(id)
                && let Some(key) = host.fluid_key(id)
            {
                keys.insert(id, key);
                create_engine::tank::learn_name(id, host.fluid_name(id));
            }
        }
    });
    SEEN.set(n);
}

pub(super) fn register(r: &mut dyn Registrar) {
    if kinetics::kind().is_none() {
        return;
    }
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, FluidEntity) {
            crate::create_log!("[create] the fluids' block entity part was refused: {e:?}");
        }
    });
    super::engine::register_client(r);
    // Equipment registers before kinetics makes the type.
    kinetics::on_kind(r, super::super::equipment::register_cogs);
}

/// A valve's pointer on a client: where it is, where it was a tick ago, the speed it last
/// took (`onSpeedChanged`).
#[derive(Clone, Copy)]
struct Valve {
    pointer: Pointer,
    prev: f32,
    speed: f32,
}

/// Fluids, each with its tank's number.
type Eased = Segments<(Fluid, usize)>;

thread_local! {
    static VALVES: RefCell<HashMap<[i32; 3], Valve>> = RefCell::new(HashMap::new());
    /// Boilers' gauges (`BoilerData.gauge`) by the position their draw is given.
    static GAUGES: RefCell<HashMap<[i32; 3], ExpChase>> = RefCell::new(HashMap::new());
    /// Tanks' levels by the position their draw is given: a carried tank's is its own, within its
    /// structure's.
    static LEVELS: RefCell<HashMap<[i32; 3], TankLevel>> = RefCell::new(HashMap::new());
    /// The levels in basins, spouts and drains, likewise.
    static SEGMENTS: RefCell<HashMap<[i32; 3], Eased>> = RefCell::new(HashMap::new());
}

/// The fluids the basin, spout or drain drawn at `pos` shows at animation time `now`, eased, with
/// each one's part of its tank; the block of `tanks` tanks holds `held`.
pub(crate) fn segments(
    pos: [i32; 3],
    tanks: usize,
    held: &[(Fluid, f32)],
    now: f64,
) -> Vec<(Fluid, f32)> {
    let held = numbered(held);
    let shown = SEGMENTS.with_borrow_mut(|s| {
        s.entry(pos)
            .or_insert_with(|| Segments::new(tanks, &held, now))
            .at(&held, now)
    });
    shown.into_iter().map(|((f, _), v)| (f, v)).collect()
}

/// Each fluid with how many of the same come before it: two of a basin's tanks may hold one fluid.
fn numbered(held: &[(Fluid, f32)]) -> Vec<((Fluid, usize), f32)> {
    let before = |i: usize| held[..i].iter().filter(|h| h.0 == held[i].0).count();
    (0..held.len())
        .map(|i| ((held[i].0, before(i)), held[i].1))
        .collect()
}

/// Whether [`segments`] at `pos` still ease to `held`.
pub(crate) fn segments_move(pos: [i32; 3], held: &[(Fluid, f32)]) -> bool {
    SEGMENTS.with_borrow(|s| s.get(&pos).is_none_or(|s| s.moves(&numbered(held))))
}

/// Another block entity came to `pos`: its levels start at what it holds.
pub(crate) fn forget_segments(pos: [i32; 3]) {
    SEGMENTS.with_borrow_mut(|s| s.remove(&pos));
}

pub(crate) fn retain_segments(there: &dyn Fn([i32; 3]) -> bool) {
    SEGMENTS.with_borrow_mut(|s| s.retain(|p, _| there(*p)));
}

/// The fluid of a block's only tank in its block entity data (`TANK`) and its part of it.
pub(super) fn only_tank(nbt: &crate::platform::Compound) -> Option<(Fluid, f32)> {
    let Some(Tag::IntArray(v)) = nbt.get(&super::TANK.into()) else {
        return None;
    };
    let &[fluid, amount, capacity] = v.as_slice() else {
        return None;
    };
    if amount <= 0 || capacity <= 0 {
        return None;
    }
    let fluid = create_engine::tank::Codes::fluid(&super::fluid_keys(nbt, super::TANK), fluid)?;
    Some((fluid, (amount as f32 / capacity as f32).min(1.0)))
}

/// The tanks and boilers drawn at `positions` (a structure's carried blocks) are no longer drawn.
pub(crate) fn forget_drawn(positions: &[[i32; 3]]) {
    LEVELS.with_borrow_mut(|l| l.retain(|k, _| !positions.contains(k)));
    GAUGES.with_borrow_mut(|g| g.retain(|k, _| !positions.contains(k)));
    SEGMENTS.with_borrow_mut(|s| s.retain(|k, _| !positions.contains(k)));
}

pub(super) fn reset() {
    VALVES.with_borrow_mut(HashMap::clear);
    GAUGES.with_borrow_mut(HashMap::clear);
    LEVELS.with_borrow_mut(HashMap::clear);
    SEGMENTS.with_borrow_mut(HashMap::clear);
    super::engine::reset_client();
}

/// A pulley's hose as its block entity shows it: offset, blocks a tick it moves, and the game
/// time it was at.
fn shown_hose(entity: crate::platform::BlockEntityDataView<'_>) -> Option<(f32, f32, i64)> {
    let Some(Tag::List(l)) = entity.nbt().get(&HOSE.into()) else {
        return None;
    };
    match l.as_slice() {
        [Tag::Float(o), Tag::Float(v), Tag::Long(t)] => Some((
            crate::glue::finite_f32(f32::from_bits(*o)),
            crate::glue::finite_f32(f32::from_bits(*v)),
            *t,
        )),
        _ => None,
    }
}

/// Whether the tank or boiler drawn at `pos` is still easing to its level or gauge.
pub(crate) fn easing(pos: [i32; 3]) -> bool {
    GAUGES.with_borrow(|g| g.get(&pos).is_some_and(|g| !g.settled()))
        || LEVELS.with_borrow(|l| l.get(&pos).is_some_and(|l| !l.settled()))
}

/// Whether the block entity of `block` at `pos` moves this frame: a valve's pointer turning, a
/// hose going up or down.
pub fn animated(
    block: Block,
    pos: [i32; 3],
    entity: crate::platform::BlockEntityDataView<'_>,
) -> bool {
    match block {
        Block::FluidValve => VALVES.with_borrow(|v| {
            v.get(&pos)
                .is_some_and(|v| v.pointer.moving() || v.prev != v.pointer.angle())
        }),
        Block::HosePulley => shown_hose(entity).is_some_and(|(_, v, _)| v != 0.0),
        Block::ItemDrain => super::drawn::animated(pos, entity),
        // Its shaft comes, goes and turns without the engine's own data changing.
        Block::SteamEngine => true,
        Block::Spout => super::spouted::animated(pos, entity),
        Block::SteamWhistle => whistle_blows(entity.nbt()).is_some_and(|(on, _)| on),
        Block::FluidTank | Block::CreativeFluidTank => tank_moves(pos, entity),
        Block::GlassFluidPipe => super::flows::animated(entity),
        _ => false,
    }
}

struct FluidEntity;

#[crate::platform::sunrise_part]
impl BlockPart for FluidEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for FluidEntity {
    /// `FluidTankBlockEntity.read`: a client that reads a new light checks its own again.
    fn block_entity_data_received(
        &self,
        event: &mut crate::platform::BlockEntityDataReceivedEvent<'_>,
    ) {
        if event.source == crate::platform::BlockEntityDataSource::UpdatePacket
            && event.tag.get(&super::glow::LUMINOSITY.into()).is_some()
            && let Some((level, pos)) = event.subject.with_view(|v| (v.level(), v.position()))
        {
            crate::glue::copycat::relight(level, pos);
        }
    }

    /// Each client tick: a valve's pointer sets off at a new speed and takes a step
    /// (`tickChaser`).
    fn block_entity_client_tick(&self, event: &mut BlockEntityClientTickEvent<'_>) {
        let Some((state, pos, level)) = event
            .subject
            .with_view(|v| (v.state(), v.position(), v.level()))
        else {
            return;
        };
        let block = crate::glue::client_state(&*event.subject.host(), state);
        let info = match block {
            Some((Block::SteamEngine, info)) => {
                let host = event.subject.host();
                let now = level.game_time(&*host).unwrap_or(0);
                return super::engine::client_tick(host, now, pos, &info);
            }
            Some((Block::SteamWhistle, info)) => {
                let blows = event
                    .subject
                    .with_view(|v| whistle_blows(v.nbt()))
                    .flatten();
                if let Some((true, since)) = blows {
                    let host = event.subject.host();
                    let now = level.game_time(&*host).unwrap_or(0);
                    // `tickAudio`: a jet every 8 ticks, and as it starts.
                    if now % 8 == 0 || i64::from(now as i32) == since {
                        super::engine::whistle_jet(host, pos, &info);
                    }
                }
                return;
            }
            Some((Block::FluidValve, info)) => {
                let flows = event
                    .subject
                    .with_view(|v| super::flows::shown(v.nbt()))
                    .unwrap_or_default();
                super::flows::client_pipe_tick(event.subject.host(), pos, flows);
                info
            }
            Some((Block::Spout, _)) => {
                let pouring = event
                    .subject
                    .with_view(|v| super::spouted::pouring(v.nbt()))
                    .flatten();
                if let Some((start, fluid)) = pouring {
                    let host = event.subject.host();
                    let now = level.game_time(&*host).unwrap_or(0);
                    crate::glue::processing::fx::spout_drip(host, pos, now - start, fluid);
                }
                return;
            }
            Some((
                Block::FluidPipe
                | Block::EncasedFluidPipe
                | Block::GlassFluidPipe
                | Block::SmartFluidPipe
                | Block::MechanicalPump,
                _,
            )) => {
                let flows = event
                    .subject
                    .with_view(|v| super::flows::shown(v.nbt()))
                    .unwrap_or_default();
                return super::flows::client_pipe_tick(event.subject.host(), pos, flows);
            }
            _ => return,
        };
        let Some(speed) = event.subject.with_view(|v| speeds_of(v.nbt())[0]) else {
            return;
        };
        VALVES.with_borrow_mut(|v| {
            let v = v.entry(pos).or_insert_with(|| Valve {
                pointer: Pointer::at(info.enabled),
                prev: Pointer::at(info.enabled).angle(),
                speed: 0.0,
            });
            if v.speed != speed {
                v.speed = speed;
                v.pointer.speed_changed(speed);
            }
            v.prev = v.pointer.angle();
            v.pointer.tick(info.enabled);
        });
    }

    fn block_entity_render_bounding_box(
        &self,
        host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        let Some((block, _)) = crate::glue::client_state(host, event.state) else {
            return;
        };
        match block {
            Block::FluidTank | Block::CreativeFluidTank => {
                if let Some(m) = shown_tank(event.entity) {
                    let (w, h) = (f32::from(m.width), f32::from(m.height));
                    *event.bounds = [-1.0, -1.0, -1.0, w + 1.0, h + 1.0, w + 1.0];
                }
            }
            Block::HosePulley => {
                if let Some((offset, _, _)) = shown_hose(event.entity) {
                    event.bounds[1] = event.bounds[1].min(-offset - 2.0);
                }
            }
            _ => {}
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl FluidEntity {
    fn submit(&self, host: &dyn crate::platform::ClientHost, event: &mut crate::glue::Submit<'_>) {
        learn_keys(host);
        let Some((block, info)) = crate::glue::client_state(host, event.state) else {
            return;
        };
        match block {
            Block::FluidTank | Block::CreativeFluidTank => draw_tank(event),
            Block::SteamWhistle => draw_whistle(event, &info),
            Block::ItemDrain => super::drawn::draw(host, event),
            Block::SteamEngine => super::engine::draw(host, event, &info),
            Block::Spout => super::spouted::draw(&mut *event.draw, event.pos, event.entity.nbt()),
            Block::HosePulley => {
                let hung = shown_hose(event.entity).map_or(0.0, |(offset, per_tick, at)| {
                    offset + per_tick * hose_ticks(&*event.draw, per_tick, at)
                });
                if event.riding.is_none() {
                    crate::glue::scrolled::draw_coil(host, event, hung);
                }
                draw_hose(event);
            }
            Block::FluidValve => {
                super::rims::draw(event);
                draw_pointer(event, &info);
            }
            Block::SmartFluidPipe => {
                super::rims::draw(event);
                if event.slots_seen(host) {
                    draw_pipe_filter(host, event, &info);
                }
            }
            Block::GlassFluidPipe => {
                super::rims::draw(event);
                super::flows::draw(event);
            }
            Block::FluidPipe | Block::EncasedFluidPipe | Block::MechanicalPump => {
                super::rims::draw(event)
            }
            _ => {}
        }
    }
}

/// `FluidTankRenderer`: the fluid's box over the whole tank from its controller, up to its eased
/// level. Water and lava are drawn as the game draws a still fluid (water in its default colour);
/// Create's own as their fluid's still texture on a block model stretched to the box.
fn draw_tank(event: &mut crate::glue::Submit<'_>) {
    let Some(m) = shown_tank(event.entity) else {
        return;
    };
    if !m.window {
        if draw_boiler(event, &m) {
            event.draw.keep();
        }
        return;
    }
    let (size, forced, fill) = level_told(event.entity, &m);
    let now = event.draw.animation_time();
    let (level, settled) = tank_level(event.pos, size, forced, fill, now);
    if draw_tank_fluid(&mut *event.draw, &m, level) && settled {
        event.draw.keep();
    }
}

/// What the level of the tank `m` goes by: its size, the last level forced on it and its fill.
fn level_told(
    entity: crate::platform::BlockEntityDataView<'_>,
    m: &create_engine::tank::Multi,
) -> ((u8, u8), i32, f32) {
    let forced = match entity.nbt().get(&super::FORCE_LEVEL_KEY.into()) {
        Some(Tag::Int(n)) => *n,
        _ => 0,
    };
    let capacity = create_engine::tank::block_capacity(&config::told());
    let fill = create_engine::tank::fill_state(m, capacity);
    ((m.width, m.height), forced, fill)
}

/// Whether the tank or boiler at `pos` has yet to arrive at what `entity` tells, which it may not
/// have been drawn with: the first frame after a change isn't kept.
fn tank_moves(pos: [i32; 3], entity: crate::platform::BlockEntityDataView<'_>) -> bool {
    let Some(m) = shown_tank(entity) else {
        return false;
    };
    if m.window {
        let (size, forced, fill) = level_told(entity, &m);
        return LEVELS.with_borrow(|l| l.get(&pos).is_some_and(|l| l.moves(size, forced, fill)));
    }
    boiler_told(entity, &m).is_some_and(|(progress, _)| {
        GAUGES.with_borrow(|g| g.get(&pos).is_none_or(|g| g.moves_to(progress)))
    })
}

/// `FluidTankBlockEntity.fluidLevel` of the tank drawn at `pos` at animation time `now`, and
/// whether it has arrived (`create_engine::chase::TankLevel`).
fn tank_level(pos: [i32; 3], size: (u8, u8), forced: i32, fill: f32, now: f64) -> (f32, bool) {
    LEVELS.with_borrow_mut(|levels| {
        levels
            .entry(pos)
            .or_insert_with(|| TankLevel::new(size, forced, fill, now))
            .at(size, forced, fill, now)
    })
}

/// `FluidTankRenderer.renderFluid`: the fluid's box over the whole tank `m` up to `level`. Whether
/// it drew.
fn draw_tank_fluid(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    m: &Multi,
    level: f32,
) -> bool {
    let Some((min, max)) = create_engine::tank::fluid_box(m, level) else {
        return false;
    };
    let Some(fluid) = m.tank.fluid else {
        return false;
    };
    fluid_box(draw, fluid, m.tank.amount, min, max);
    true
}

/// A fluid's box from `min` to `max` (in blocks from the block's corner), as `FluidRenderer`
/// draws one: as the game draws a still fluid (water in its default colour), else (a fluid the
/// game has no key for) the fluid's block model stretched to the box. Tanks,
/// spouts, drains and basins draw theirs with it.
pub(crate) fn fluid_box(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    fluid: Fluid,
    amount: u32,
    min: [f32; 3],
    max: [f32; 3],
) {
    let bounds = [min[0], min[1], min[2], max[0], max[1], max[2]];
    if let Some(key) = KEYS.with_borrow(|keys| keys.get(fluid.id()).cloned()) {
        let options = FluidBoxOptions::new(true, 0.0);
        // `PotionFluidType.getTintColor`: the potion's colour, opaque.
        let options = match fluid {
            Fluid::Water => options.with_argb(0xFF3F_76E4),
            Fluid::Potion(p) => options.with_argb(0xFF00_0000 | p.color()),
            _ => options,
        };
        draw.fluid_box(&FluidStack::new(key, amount.max(1)), bounds, options);
        return;
    }
    {
        let name = match fluid {
            Fluid::Honey => "part_fluid_honey",
            Fluid::Chocolate => "part_fluid_chocolate",
            Fluid::Milk => "part_fluid_milk",
            Fluid::Water => "part_fluid_water",
            Fluid::Lava => "part_fluid_lava",
            Fluid::Tea | Fluid::Potion(_) | Fluid::Other(_) => return,
        };
        if let Some(part) = states::partial(name) {
            draw.push();
            draw.translate(min);
            draw.scale([max[0] - min[0], max[1] - min[1], max[2] - min[2]]);
            if fluid != Fluid::Milk || !super::flows::draw_milk(draw) {
                crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
            }
            draw.pop();
        }
    }
}

/// `FluidStackParticle`: a flat bit of `fluid`, in four fifths of its colour.
pub(crate) fn fluid_drop(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    fluid: Fluid,
    min: [f32; 3],
    max: [f32; 3],
) {
    let Some(key) = KEYS.with_borrow(|keys| keys.get(fluid.id()).cloned()) else {
        return;
    };
    let tint = match fluid {
        Fluid::Water => 0x3F_76E4,
        Fluid::Potion(p) => p.color(),
        _ => 0xFF_FFFF,
    };
    let darker = [16, 8, 0].map(|s| (((tint >> s) & 0xFF) * 4 / 5) << s);
    let options =
        FluidBoxOptions::new(false, 0.0).with_argb(0xFF00_0000 | darker.iter().sum::<u32>());
    let bounds = [min[0], min[1], min[2], max[0], max[1], max[2]];
    draw.fluid_box(&FluidStack::new(key, 1), bounds, options);
}

/// `AbstractPulleyRenderer`: the magnet (or its half near the top) at the hose's end and the
/// hose's pieces down to it, all gliding together while it moves.
fn draw_hose(event: &mut crate::glue::Submit<'_>) {
    if let Some((offset, per_tick, at)) = shown_hose(event.entity) {
        draw_hose_at(&mut *event.draw, offset, per_tick, at);
    }
}

/// How long the hose has moved on since it was told at `at`.
fn hose_ticks(draw: &dyn crate::platform::BlockEntityDrawContext, per_tick: f32, at: i64) -> f32 {
    if per_tick == 0.0 {
        0.0
    } else {
        (draw.game_time() - at) as f32 + draw.partial()
    }
}

fn draw_hose_at(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    offset: f32,
    per_tick: f32,
    at: i64,
) {
    let ticks = hose_ticks(&*draw, per_tick, at);
    for piece in create_engine::hose::moving_pieces(offset, per_tick, ticks) {
        let (name, down) = match piece {
            Piece::Magnet(d) => ("part_hose_magnet", d),
            Piece::HalfMagnet(d) => ("part_hose_half_magnet", d),
            Piece::HalfRope(d) => ("part_hose_half", d),
            Piece::Rope(_, d) => ("part_hose_rope", d),
        };
        let Some(part) = states::partial(name) else {
            continue;
        };
        draw.push();
        draw.translate([0.0, -down, 0.0]);
        crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
        draw.pop();
    }
    if per_tick == 0.0 {
        draw.keep();
    }
}

/// `FluidValveRenderer`'s pointer: turned to the valve's facing (`horizontalAngle`, 90° down
/// from up for a side, 180° for down) and its extra quarter turn, then about the facing by the
/// pointer's angle, between its last two ticks while it moves.
fn draw_pointer(event: &mut crate::glue::Submit<'_>, info: &StateInfo) {
    let Some(facing) = info.facing else {
        return;
    };
    let Some(part) = states::partial("part_fluid_valve_pointer") else {
        return;
    };
    let (angle, moving) = VALVES
        .with_borrow(|v| {
            v.get(&event.pos).map(|v| {
                let to = v.pointer.angle();
                if v.pointer.moving() || v.prev != to {
                    (v.prev + (to - v.prev) * event.draw.partial(), true)
                } else {
                    (to, false)
                }
            })
        })
        .unwrap_or((Pointer::at(info.enabled).angle(), false));
    let pipe = valve_pipe_axis(facing, info.along_first);
    let shaft = create_engine::parts::directional_axis(facing, info.along_first);
    let yaw = match facing {
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East => 270.0,
        _ => 0.0f32,
    };
    let pitch = match facing {
        Dir::Up => 0.0,
        Dir::Down => 180.0,
        _ => 90.0f32,
    };
    // About the facing's axis: its positive end turns the same way, its negative end back.
    let sign = if facing.offset().iter().sum::<i32>() > 0 {
        1.0
    } else {
        -1.0
    };
    let c = [0.5; 3];
    let draw = &mut *event.draw;
    draw.push();
    draw.rotate_about(axis_vector(facing.axis()), angle * sign, c);
    draw.rotate_about([0.0, 1.0, 0.0], yaw, c);
    draw.rotate_about([1.0, 0.0, 0.0], pitch, c);
    draw.rotate_about([0.0, 1.0, 0.0], pointer_offset(pipe, shaft), c);
    crate::glue::states::draw_block(&mut *draw, part, &[("facing", dir_name(Dir::Up))]);
    draw.pop();
    if !moving {
        draw.keep();
    }
}

/// `FilteringRenderer` on a smart pipe: the item in its filter slot (`SmartPipeFilterSlot`'s
/// place, turn and tilt, the value box's scale), drawn as `ValueBoxRenderer
/// .renderItemIntoValueBox` does: a block at its full size, a flat item at half pushed back.
fn draw_pipe_filter(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>, info: &StateInfo) {
    let Some(Tag::String(id)) = event.entity.nbt().get(&super::plumbing::FILTER.into()) else {
        return;
    };
    let id = id.to_string_lossy();
    let (Some(face), Some(facing)) = (info.face, info.facing) else {
        return;
    };
    let Some(stack) = super::super::logistics::items::stack_of(host, &id, 1) else {
        return;
    };
    let solid = host.item_uses_block_light(&stack, crate::platform::ItemDisplayContext::Fixed);
    let (slot, angle, tilt) = create_engine::fluids::smart_pipe_filter_slot(face, facing);
    let scale =
        create_engine::fluids::SMART_PIPE_SLOT_SCALE * (if solid { 1.0 } else { 0.5 } + 1.0 / 64.0);
    let draw = &mut *event.draw;
    draw.push();
    draw.translate(slot.map(|v| v as f32));
    draw.rotate_about([0.0, 1.0, 0.0], angle, [0.0; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], tilt, [0.0; 3]);
    draw.scale([scale; 3]);
    if !solid {
        draw.translate([0.0, 0.0, -0.15]);
    }
    draw.item(&stack, crate::platform::ItemDisplayContext::Fixed, None, 0);
    draw.pop();
}

/// Whether a whistle blows, and the game time it started or stopped (`plumbing::WHISTLE`).
fn whistle_blows(nbt: &crate::platform::Compound) -> Option<(bool, i64)> {
    let Some(Tag::IntArray(v)) = nbt.get(&super::plumbing::WHISTLE.into()) else {
        return None;
    };
    match v.as_slice() {
        [on, at] => Some((*on != 0, i64::from(*at))),
        _ => None,
    }
}

/// `WhistleRenderer`: the mouth for the whistle's size, turned to its facing, lifted by its
/// `animation` (chasing 1 by half the way a tick while it blows, falling 0.4 a tick after) and,
/// once more than half open, wiggling eight ticks a cycle times 4 less its size's ordinal.
fn draw_whistle(event: &mut crate::glue::Submit<'_>, info: &StateInfo) {
    use create_engine::whistle::Size;
    let size = info.size.unwrap_or_default();
    let name = match size {
        Size::Small => "part_whistle_mouth_small",
        Size::Medium => "part_whistle_mouth_medium",
        Size::Large => "part_whistle_mouth_large",
    };
    let Some(part) = states::partial(name) else {
        return;
    };
    let Some(facing) = info.facing else {
        return;
    };
    let draw = &mut *event.draw;
    let now = draw.game_time() as f32 + draw.partial();
    let (on, at) = whistle_blows(event.entity.nbt()).unwrap_or((false, 0));
    let t = (now - at as f32).max(0.0);
    let mut offset = if on {
        1.0 - 0.5f32.powf(t)
    } else {
        (1.0 - 0.4 * t).max(0.0)
    };
    if on && offset > 0.5 {
        let ordinal = match size {
            Size::Small => 0.0,
            Size::Medium => 1.0,
            Size::Large => 2.0,
        };
        let wiggle = now / 8.0;
        offset -= (wiggle * std::f32::consts::TAU * (4.0 - ordinal)).sin() / 16.0;
    }
    draw.push();
    draw.translate([0.0, offset * 4.0 / 16.0, 0.0]);
    crate::glue::states::draw_block(&mut *draw, part, &[("facing", dir_name(facing))]);
    draw.pop();
    if !on {
        draw.keep();
    }
}

/// Where the gauges of the boiler `m` go (`gauge.chase`'s target) and the sides they are hidden on;
/// none for a tank that is no working boiler.
fn boiler_told(
    entity: crate::platform::BlockEntityDataView<'_>,
    m: &create_engine::tank::Multi,
) -> Option<(f32, i32)> {
    let Some(Tag::IntArray(v)) = entity.nbt().get(&super::BOILER.into()) else {
        return None;
    };
    let &[heat, passive, water, engines, whistles, occluded] = v.as_slice() else {
        return None;
    };
    let boiler = create_engine::steam::Boiler {
        active_heat: heat,
        passive_heat: passive != 0,
        water_supply: crate::glue::f32_from_int_bits(water),
        attached_engines: engines,
        attached_whistles: whistles,
        ..Default::default()
    };
    let size = i32::from(m.width) * i32::from(m.width) * i32::from(m.height);
    let for_size = create_engine::steam::max_heat_for_size(size);
    boiler.is_active().then(|| {
        let progress = if boiler.is_passive(size) {
            1.0 / 8.0
        } else if for_size == 0 {
            0.0
        } else {
            boiler.level(size) as f32 / for_size as f32
        };
        (progress, occluded)
    })
}

/// `FluidTankRenderer.renderAsBoiler`: on each side its gauge is not hidden on, the gauge and its
/// dial at the middle of the bottom layer, the dial turned by the boiler's level (a passive
/// boiler an eighth, else its heat over the most its size allows), swinging to it as the data
/// comes (`gauge.chase(target, .125, EXP)`). Whether it stands still (it may be kept).
fn draw_boiler(event: &mut crate::glue::Submit<'_>, m: &create_engine::tank::Multi) -> bool {
    let Some((progress, occluded)) = boiler_told(event.entity, m) else {
        GAUGES.with_borrow_mut(|g| g.remove(&event.pos));
        return true;
    };
    let (Some(gauge), Some(dial)) = (
        states::partial("part_boiler_gauge"),
        states::partial("part_boiler_gauge_dial"),
    ) else {
        return true;
    };
    let now = event.draw.animation_time();
    let (progress, settled) = GAUGES.with_borrow_mut(|g| {
        // A gauge first seen sets off from empty (`LerpedFloat` starts at 0).
        let gauge = g
            .entry(event.pos)
            .or_insert_with(|| ExpChase::starting_at(0.0, now));
        gauge.chase(progress, 0.125, now);
        (gauge.shown(now), gauge.settled())
    });
    let w = f32::from(m.width);
    let draw = &mut *event.draw;
    // `Iterate.horizontalDirections` by `get2DDataValue` (south, west, north, east) and their
    // `toYRot`.
    for (i, y_rot) in [0.0f32, 90.0, 180.0, 270.0].into_iter().enumerate() {
        if occluded & (1 << i) != 0 {
            continue;
        }
        draw.push();
        draw.translate([w / 2.0, 0.5, w / 2.0]);
        draw.rotate_about([0.0, 1.0, 0.0], -y_rot - 90.0, [0.0; 3]);
        draw.translate([-0.5, -0.5, -0.5]);
        draw.translate([w / 2.0 - 6.0 / 16.0, 0.0, 0.0]);
        crate::glue::states::draw_block(&mut *draw, gauge, &[("facing", "south")]);
        draw.rotate_about(
            [1.0, 0.0, 0.0],
            -145.0 * progress + 90.0,
            [0.0, 6.0 / 16.0, 8.0 / 16.0],
        );
        crate::glue::states::draw_block(&mut *draw, dial, &[("facing", "south")]);
        draw.pop();
    }
    settled
}

/// How far down the hose of a pulley riding a moving structure is, as the structure took it: its
/// block entity doesn't tick there, so it stays.
fn carried_hose(nbt: &crate::platform::Compound) -> f32 {
    let carried = crate::glue::contraptions::actors::SHOWN_CARRIED;
    match nbt.get(&carried.into()) {
        Some(Tag::Compound(c)) => match c.get(&saved::HOSE.into()) {
            Some(Tag::Compound(h)) => saved::hose_of(h).offset,
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// What a fluid block shows while it rides a moving structure (its renderer in
/// `renderBlockEntities`, a pipe's `PipeAttachmentModel` in the structure's model), from the data it
/// had when the structure took it. Whether it still moves.
pub(crate) fn draw_carried(
    host: &dyn ClientHost,
    block: Block,
    event: &mut crate::glue::Submit<'_>,
) -> bool {
    match block {
        Block::HosePulley => {
            let offset = carried_hose(event.entity.nbt());
            draw_hose_at(&mut *event.draw, offset, 0.0, 0);
            false
        }
        // A riding steam engine has no piston: `Contraption.capture` takes a powered shaft as a
        // plain one.
        Block::FluidTank
        | Block::CreativeFluidTank
        | Block::Spout
        | Block::ItemDrain
        | Block::SmartFluidPipe
        | Block::FluidPipe
        | Block::EncasedFluidPipe
        | Block::GlassFluidPipe
        | Block::MechanicalPump
        | Block::FluidValve
        | Block::SteamWhistle => {
            FluidEntity.submit(host, event);
            // What came into a glass pipe as it was taken runs to its end.
            easing(event.pos)
                || (block == Block::GlassFluidPipe && super::flows::animated(event.entity))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carried_hose_stays_where_the_structure_took_it() {
        use crate::platform::Compound;
        let hose = saved::hose_to_tag(create_engine::plumbing::SavedHose::new(
            2.25,
            create_engine::tank::Tank::default(),
        ));
        let engine = Compound::from([(saved::HOSE.into(), Tag::Compound(hose))]);
        // What its clients last heard of a moving hose is older.
        let moving = Tag::List(vec![
            Tag::Float(1.0f32.to_bits()),
            Tag::Float(0.5f32.to_bits()),
            Tag::Long(10),
        ]);
        let carried = crate::glue::contraptions::actors::SHOWN_CARRIED;
        let nbt = Compound::from([
            (HOSE.into(), moving),
            (carried.into(), Tag::Compound(engine)),
        ]);
        assert_eq!(carried_hose(&nbt), 2.25);
        assert_eq!(carried_hose(&Compound::new()), 0.0);
    }

    #[test]
    fn a_carried_tank_has_a_level_of_its_own() {
        let carried = [9, 1 << 20, 0];
        tank_level([9, 0, 0], (1, 1), 0, 1.0, 100.0);
        assert_eq!(tank_level(carried, (1, 1), 0, 0.5, 100.0), (0.5, true));
    }

    /// Issue #1011: the first frame a tank is told of a new fill still shows the old one, so it
    /// isn't kept; one at rest is.
    #[test]
    fn a_tank_told_of_a_new_fill_is_not_kept_as_it_was() {
        use crate::platform::{Compound, DetachedBlockEntityData};
        let at = [10, 1 << 20, 0];
        let told = |amount: i32| {
            Compound::from([(
                super::super::TANK.into(),
                Tag::IntArray(vec![1, amount, 1, 1, 1]),
            )])
        };
        let moves = |nbt: &Compound| {
            let entity = DetachedBlockEntityData::new("t:t", nbt);
            animated(Block::FluidTank, at, entity.view())
        };
        let (empty, full) = (told(0), told(8000));
        assert!(!moves(&empty), "drawn first at its fill");
        tank_level(at, (1, 1), 0, 0.0, 100.0);
        assert!(!moves(&empty));
        assert!(moves(&full));
        tank_level(at, (1, 1), 0, 1.0, 101.0);
        tank_level(at, (1, 1), 0, 1.0, 130.0);
        assert!(!moves(&full), "a full tank rests");
        assert!(moves(&empty));
    }

    #[test]
    fn a_carried_block_is_easing_only_while_its_tank_is() {
        // A flywheel or an engine has no level: it never counts as easing.
        assert!(!easing([5, 1 << 20, 0]));
        let at = [6, 1 << 20, 0];
        tank_level(at, (1, 1), 0, 0.75, 100.0);
        assert!(!easing(at));
        tank_level(at, (1, 1), 0, 0.25, 200.0);
        assert!(easing(at));
        tank_level(at, (1, 1), 0, 0.25, 220.0);
        assert!(!easing(at));
    }

    #[test]
    fn a_block_s_levels_are_forgotten_with_it() {
        let water = create_engine::tank::Fluid::Water;
        let (one, other) = ([7, 1 << 20, 0], [8, 1 << 20, 0]);
        let shown = |at| segments(at, 1, &[], 100.0);
        let fill = || {
            for at in [one, other] {
                forget_segments(at);
                segments(at, 1, &[(water, 1.0)], 100.0);
                assert_eq!(shown(at), [(water, 1.0)], "drains from where it was");
            }
        };
        let gone: [fn([i32; 3]); 3] = [
            |at| forget_drawn(&[at]),
            crate::glue::forget_drawn,
            |at| crate::glue::retain_drawn(&|p| p != at),
        ];
        for forget in gone {
            fill();
            forget(one);
            assert_eq!(shown(one), []);
            assert_eq!(shown(other), [(water, 1.0)]);
        }
        forget_segments(other);
    }
}
