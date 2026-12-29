//! What a client draws of the machines beyond their turning parts (`kinetics`): the press's
//! head on its stroke (`MechanicalPressRenderer`), the deployer's pole, hand and held item
//! (`DeployerRenderer`), the mixer's pole and head (`MechanicalMixerRenderer`), a basin's
//! contents (`BasinRenderer`), the saw's blade (`SawRenderer.renderBlade`) and the mechanical
//! crafter's cog, lid, belts or arrow and slot item (`MechanicalCrafterRenderer`).
//!
//! The press's cycle and the deployer's stroke come from the server when they change
//! (`create:press`, `create:deployer`); the client runs them on between messages, as Create's
//! does, and draws them each frame: a deployer as its own `tick` runs its timer at the speed its
//! block entity shows, still when that is 0. The mixer's head goes down and up with its cycle
//! (`getRenderedHeadOffset`), which the server keeps in its block entity's data, the head turning
//! with the mixer. A basin's fluids and items and a crafter's phase and item come with their
//! block entity's data too (a client's block entity has no slots): a change of it draws them
//! again.

use super::basin as basin_glue;
use super::stacks;
use crate::glue::kept::Kept;
use crate::glue::kinetics::{self, dir_name};
use crate::glue::states;
use crate::platform::{
    BlockEntityDataReceivedEvent, BlockEntityDataSource, BlockEntityDrawContext, BlockEntityPart,
    BlockKey, BlockPart, BlockSoundTypeIdentity, BlockState, ClientHost, Compound, Identifier,
    ItemDisplayContext, ItemStack, PreparedItemRef, Registrar, SoundSource, Tag,
};
use create_engine::basin_drops::Drops;
use create_engine::client::{self as parts, Model};
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;
use create_engine::tank::Fluid;
use create_engine::{Block, deployer, press};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;

/// The drops on a basin's fluids, and the level's tick they are at.
type DropsAt = (Drops<Fluid>, i64);

thread_local! {
    /// Running presses: their cycle, run on from the server's last word, and whether the head
    /// waits at its lowest point for the server to say it pressed.
    static PRESSES: RefCell<Kept<(press::Press, bool)>> = RefCell::new(Kept::default());
    /// Each deployer as the server last sent it, ticking as its own `tick` does.
    static DEPLOYERS: RefCell<Kept<deployer::Shown>> = RefCell::new(Kept::default());
    /// Each basin's ingredient swirl: angle, speed, and the client tick they are at.
    static SPINS: RefCell<HashMap<[i32; 3], (f32, f32, u64)>> = RefCell::new(HashMap::new());
    static DROPS: RefCell<HashMap<[i32; 3], DropsAt>> = RefCell::new(HashMap::new());
    /// This client's ticks, for the basins' swirls.
    static TICKS: Cell<u64> = const { Cell::new(0) };
    /// Each crafter's stacks, decoded from its block entity's data once after it came
    /// (`GroupedItems.read`), not each frame; forgotten when new data comes or when not drawn.
    static CRAFTER_STACKS: RefCell<HashMap<[i32; 3], std::rc::Rc<CrafterStacks>>> =
        RefCell::new(HashMap::new());
    /// Crafters' stacks forgotten with no host at hand, their prepared items retired next tick.
    static CRAFTER_STACKS_GONE: RefCell<Vec<std::rc::Rc<CrafterStacks>>> =
        const { RefCell::new(Vec::new()) };
}

/// A crafter's stacks as its block entity's data shows them (`crafter::CRAFTER_KEY`): its
/// slot's and its grid's in its phase, and while it crafts the grid it held before
/// (`groupedItemsBeforeCraft`, which the grid's then gives way to), with the client tick it was
/// last drawn at and whether its large stacks are to be prepared again.
struct CrafterStacks {
    phase: i32,
    slot: Option<CrafterItem>,
    grid: Vec<((i32, i32), CrafterItem)>,
    before: Vec<((i32, i32), CrafterItem)>,
    drawn: Cell<u64>,
    stale: Cell<bool>,
}

/// Bytes of item components past which a crafter's stack is drawn from its model resolved once
/// (`prepare_item`): handing the game such a stack each frame costs more than drawing it.
const PREPARED_PAST: usize = 4096;

/// A stack a crafter draws, `Fixed` with no owner (`renderStatic`), and its model resolved
/// once when its components are large ([`PREPARED_PAST`]); a smaller one is resolved each
/// time it is drawn, so one that changes as it is drawn (a compass, a head's skin) does.
struct CrafterItem {
    stack: ItemStack,
    large: bool,
    prepared: Cell<Option<PreparedItemRef>>,
}

impl CrafterItem {
    fn new(host: &dyn ClientHost, stack: ItemStack) -> Self {
        let large = stack.components().is_some_and(|c| {
            !c.as_nbt().contains_key(&"minecraft:profile".into())
                && Tag::Compound(c.as_nbt().clone())
                    .to_network_bytes()
                    .map_or(true, |b| b.len() > PREPARED_PAST)
        });
        let item = Self {
            stack,
            large,
            prepared: Cell::new(None),
        };
        item.prepare(host);
        item
    }

    fn prepare(&self, host: &dyn ClientHost) {
        if self.large {
            let prepared = host.prepare_item(&self.stack, ItemDisplayContext::Fixed, 0);
            self.prepared.set(prepared.ok());
        }
    }

    fn draw(&self, draw: &mut dyn BlockEntityDrawContext) {
        if let Some(prepared) = self.prepared.get()
            && draw.prepared_item(prepared).is_ok()
        {
            return;
        }
        draw.item(&self.stack, ItemDisplayContext::Fixed, None, 0);
    }
}

impl CrafterStacks {
    fn items(&self) -> impl Iterator<Item = &CrafterItem> {
        let grids = self.grid.iter().chain(&self.before).map(|(_, i)| i);
        self.slot.iter().chain(grids)
    }

    /// Retires its prepared items.
    fn retire(&self, host: &dyn ClientHost) {
        for item in self.items() {
            if let Some(prepared) = item.prepared.take() {
                let _ = prepared.destroy(host);
            }
        }
    }
}

/// New resources are in use: the prepared items are gone, so each crafter's stacks are prepared
/// again when next drawn.
pub fn resources_reloaded() {
    CRAFTER_STACKS.with_borrow(|m| {
        for stacks in m.values() {
            stacks.items().for_each(|i| i.prepared.set(None));
            stacks.stale.set(true);
        }
    });
}

/// Forgets the stacks of the crafter at `pos`.
fn forget_crafter_stacks(host: &dyn ClientHost, pos: [i32; 3]) {
    if let Some(stacks) = CRAFTER_STACKS.with_borrow_mut(|m| m.remove(&pos)) {
        stacks.retire(host);
    }
}

/// Client ticks an idle or gone crafter's stacks are kept undrawn.
const CRAFTER_STACKS_KEPT: u64 = 200;

/// Forgets the stacks not drawn for `CRAFTER_STACKS_KEPT` ticks of the crafters that are idle or
/// no longer stand (`stands`). One at work keeps its own: the grid it held before it crafts
/// comes only once, and one standing still is not drawn again while it is in view.
fn sweep_crafter_stacks(host: &dyn ClientHost, stands: impl Fn([i32; 3]) -> bool) {
    let now = TICKS.get();
    for gone in CRAFTER_STACKS_GONE.take() {
        gone.retire(host);
    }
    if now.is_multiple_of(20) {
        let mut gone = Vec::new();
        CRAFTER_STACKS.with_borrow_mut(|m| {
            m.retain(|pos, e| {
                let keep =
                    now - e.drawn.get() < CRAFTER_STACKS_KEPT || e.phase != IDLE && stands(*pos);
                if !keep {
                    gone.push(e.clone());
                }
                keep
            });
        });
        for stacks in gone {
            stacks.retire(host);
        }
    }
}

/// Phases of `crafter::Phase` (`P`).
const IDLE: i32 = 0;
const CRAFTING: i32 = 5;

fn decode_grid(host: &dyn ClientHost, grid: Option<&Tag>) -> Vec<((i32, i32), CrafterItem)> {
    super::grid_stacks::shown_grid(host, grid)
        .into_iter()
        .map(|(at, s)| (at, CrafterItem::new(host, s)))
        .collect()
}

/// A crafter's stacks decoded from its shown tag `c`, with the grid it held before it crafted.
fn decode_crafter(
    host: &dyn ClientHost,
    c: &Compound,
    before: Vec<((i32, i32), CrafterItem)>,
) -> CrafterStacks {
    CrafterStacks {
        phase: match c.get(&"P".into()) {
            Some(Tag::Int(p)) => *p,
            _ => 0,
        },
        slot: super::grid_stacks::shown_stack(host, c.get(&"N".into()), c.get(&"I".into()))
            .map(|s| CrafterItem::new(host, s)),
        grid: decode_grid(host, c.get(&"G".into())),
        before,
        drawn: Cell::new(TICKS.get()),
        stale: Cell::new(false),
    }
}

/// The stacks of the crafter at `pos` whose shown tag is `c`: as they were decoded when its data
/// came, else decoded now (with no grid before it crafted).
fn crafter_stacks(
    host: &dyn ClientHost,
    pos: [i32; 3],
    c: &Compound,
) -> std::rc::Rc<CrafterStacks> {
    let kept = CRAFTER_STACKS.with_borrow(|m| m.get(&pos).cloned());
    let stacks = kept.unwrap_or_else(|| {
        let stacks = std::rc::Rc::new(decode_crafter(host, c, Vec::new()));
        CRAFTER_STACKS.with_borrow_mut(|m| m.insert(pos, stacks.clone()));
        stacks
    });
    stacks.drawn.set(TICKS.get());
    if stacks.stale.take() {
        stacks.items().for_each(|i| i.prepare(host));
    }
    stacks
}

/// `MechanicalCrafterBlockEntity.read` on a client: a crafter's stacks decoded as its data comes;
/// as its phase turns to crafting, the grid it held, or the one this update brings (`B`), is
/// kept to draw going into the result (`groupedItemsBeforeCraft`).
fn crafter_data_received(event: &mut BlockEntityDataReceivedEvent<'_>) {
    let Some(came) = event.tag.get(&super::crafter::CRAFTER_KEY.into()) else {
        return;
    };
    let held = match came {
        Tag::Compound(c) => c.get(&"B".into()),
        _ => None,
    };
    let host = event.subject.host();
    event.subject.with_view(|v| {
        let shown = match v.nbt().get(&super::crafter::CRAFTER_KEY.into()) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        crafter_shown(host, v.position(), shown, held);
    });
}

/// The item the crafter at `pos` makes, while it crafts a grid this client holds
/// (`groupedItemsBeforeCraft` not empty).
pub(super) fn crafter_makes(host: &dyn ClientHost, pos: [i32; 3]) -> Option<String> {
    CRAFTER_STACKS.with_borrow(|m| {
        let stacks = m.get(&pos).filter(|s| !s.before.is_empty())?;
        let (_, item) = stacks.grid.iter().find(|(at, _)| *at == (0, 0))?;
        Some(stacks::id(host, &item.stack).as_str().to_owned())
    })
}

/// The crafter at `pos` now shows `shown`, with the grid it `held` before it crafted when that
/// came with it ([`crafter_data_received`]).
pub(super) fn crafter_shown(
    host: &dyn ClientHost,
    pos: [i32; 3],
    shown: Option<&Compound>,
    held: Option<&Tag>,
) {
    let old = CRAFTER_STACKS
        .with_borrow_mut(|m| m.remove(&pos))
        .and_then(|o| std::rc::Rc::try_unwrap(o).map_err(|o| o.retire(host)).ok());
    let Some(c) = shown else {
        if let Some(old) = old {
            old.retire(host);
        }
        return;
    };
    let crafting = matches!(c.get(&"P".into()), Some(Tag::Int(CRAFTING)));
    let mut before = Vec::new();
    if let Some(mut old) = old {
        if crafting && held.is_none() {
            before = std::mem::take(if old.phase == CRAFTING {
                &mut old.before
            } else {
                &mut old.grid
            });
        }
        old.retire(host);
    }
    if crafting && held.is_some() {
        before = decode_grid(host, held);
    }
    let stacks = decode_crafter(host, c, before);
    CRAFTER_STACKS.with_borrow_mut(|m| m.insert(pos, std::rc::Rc::new(stacks)));
}

/// The partial models drawn here: blocks of the content (`create:part_*`, one model per
/// facing) that are never placed, so not among the engine's `Block`s.
#[derive(Clone, Copy)]
enum Partial {
    PressHead,
    DeployerPole,
    DeployerHandHolding,
    DeployerHandPointing,
    MixerPole,
    MixerHead,
}

const PARTIALS: [&str; 6] = [
    "create:part_press_head",
    "create:part_deployer_pole",
    "create:part_deployer_hand_holding",
    "create:part_deployer_hand_pointing",
    "create:part_mixer_pole",
    "create:part_mixer_head",
];

/// Their keys, by `Partial as usize`, requested at registration.
static PARTIAL_KEYS: OnceLock<[BlockKey; 6]> = OnceLock::new();

/// Attaches the drawing part to the kinetic block entity type.
pub fn register(r: &mut dyn Registrar) {
    let _ = PARTIAL_KEYS.set(PARTIALS.map(|name| r.block_key(name)));
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, MachineDraw) {
            crate::create_log!("[create] the machines' drawing part was refused: {e:?}");
        }
    });
}

/// Whether the client draws `block` moving each frame: its block entity's drawing is not kept.
/// The press and deployer always; a mixer while it runs; a basin whose items bob on its fluid.
pub fn animated(
    block: Block,
    pos: [i32; 3],
    entity: crate::platform::BlockEntityDataView<'_>,
) -> bool {
    match block {
        Block::MechanicalPress | Block::Deployer | Block::BlazeBurner => true,
        // A crafter's grid moves while it exports or crafts.
        Block::MechanicalCrafter => matches!(
            entity.nbt().get(&super::crafter::CRAFTER_KEY.into()),
            Some(Tag::Compound(c)) if matches!(c.get(&"P".into()), Some(Tag::Int(3 | 5)))
        ),
        Block::MechanicalSaw => matches!(
            entity.nbt().get(&super::saw::SAW_KEY.into()),
            Some(Tag::Compound(c)) if c.contains_key(&"Items".into())
        ),
        Block::MechanicalMixer => matches!(
            entity.nbt().get(&basin_glue::MIXER_KEY.into()),
            Some(Tag::Compound(c)) if c.contains_key(&"T".into())
        ),
        Block::Basin => {
            // Items bob on fluid or swirl under a mixer; the fluid rises and falls; drops lie on
            // two fluids or more.
            !basin_items(entity.nbt()).is_empty()
                || basin_fluids(entity.nbt()).len() > 1
                || crate::glue::fluids::client::segments_move(pos, &basin_levels(entity.nbt()))
                || !super::spoutput::visualized(entity.nbt()).is_empty()
        }
        _ => false,
    }
}

/// A basin's stacks its block entity's data holds (`ITEMS_KEY`), in slot order.
fn basin_items(nbt: &Compound) -> Vec<(String, u32)> {
    basin_items_of(nbt.get(&basin_glue::ITEMS_KEY.into()))
}

/// The stacks (`id`, `count`) of a list of them.
fn basin_items_of(tag: Option<&Tag>) -> Vec<(String, u32)> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else {
                return None;
            };
            let Some(Tag::String(id)) = c.get(&"id".into()) else {
                return None;
            };
            let Some(Tag::Int(n)) = c.get(&"count".into()) else {
                return None;
            };
            Some((id.to_string().ok()?, (*n).max(0) as u32))
        })
        .collect()
}

/// A basin's tanks its block entity's data holds: (fluid, amount) of the inputs, then outputs.
fn basin_fluids(nbt: &Compound) -> Vec<(Fluid, u32)> {
    let Some(Tag::IntArray(v)) = nbt.get(&basin_glue::FLUIDS_KEY.into()) else {
        return Vec::new();
    };
    let keys = crate::glue::fluids::fluid_keys(nbt, basin_glue::FLUIDS_KEY);
    v.as_chunks::<2>()
        .0
        .iter()
        .filter_map(|c| {
            let fluid = create_engine::tank::Codes::fluid(&keys, c[0])?;
            (c[1] > 0).then_some((fluid, c[1] as u32))
        })
        .collect()
}

/// Whether the client's basin at `pos` holds any fluid.
pub(super) fn basin_wet(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    host.level(host.dimension())
        .and_then(|l| host.block_entity(l, pos)?.data(host))
        .is_some_and(|d| !basin_fluids(&d).is_empty())
}

/// The same as parts of a tank.
fn basin_levels(nbt: &Compound) -> Vec<(Fluid, f32)> {
    let tank = create_engine::basin::TANK as f32;
    basin_fluids(nbt)
        .into_iter()
        .map(|(f, units)| (f, units as f32 / tank))
        .collect()
}

/// `setAreFluidsMoving`: the mixer over the basin at `pos` works its bottom (running, at most 20
/// running ticks).
fn stirred(host: &dyn ClientHost, draw: &dyn BlockEntityDrawContext, pos: [i32; 3]) -> bool {
    let mixer = [pos[0], pos[1] + 2, pos[2]];
    host.local_player()
        .and_then(|p| p.level(host))
        .and_then(|l| host.block_entity(l, mixer))
        .and_then(|e| e.data(host))
        .is_some_and(|d| match d.get(&basin_glue::MIXER_KEY.into()) {
            Some(Tag::Compound(c)) => match (c.get(&"T".into()), c.get(&"S".into())) {
                (Some(Tag::Int(t)), Some(Tag::Long(at))) => {
                    create_engine::basin::shown_ticks(*t, draw.game_time() - at) <= 20
                }
                _ => false,
            },
            _ => false,
        })
}

/// `BasinBlockEntity.createFluidParticles` and `BasinFluidParticle`: the drops on the fluids of the
/// basin at `pos`, filled to `top`. They lie on the fluid as it is drawn; Create puts them where a
/// basin filled evenly by height would have it, mostly under the fluid it draws.
fn draw_basin_drops(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    fluids: &[Fluid],
    top: f32,
    stirred: bool,
) {
    let near = |c: crate::platform::Camera| create_engine::basin_drops::seen(c.position, pos);
    let fluids = if host.camera().is_some_and(near) {
        fluids
    } else {
        &[]
    };
    let now = draw.game_time();
    let drops = DROPS.with_borrow_mut(|all| {
        if fluids.len() < 2 && !all.contains_key(&pos) {
            return Vec::new();
        }
        let particles = host.graphics_options().particles;
        let (drops, last) = all.entry(pos).or_insert_with(|| (Drops::default(), now));
        // Out of sight for longer than a drop lasts, it starts anew.
        for t in (*last).max(now - 61)..now {
            drops.tick(fluids, stirred, t, particles, &mut super::fx::random);
        }
        *last = now;
        let left = drops.drops.clone();
        if left.is_empty() && fluids.len() < 2 {
            all.remove(&pos);
        }
        left
    });
    for d in drops {
        let half = d.half_width();
        let [x, z] = d.middle(draw.partial());
        if half <= 0.0 {
            continue;
        }
        let y = top + 1.0 / 256.0 + d.lift;
        let (min, max) = (
            [x - half, y, z - half],
            [x + half, y + 1.0 / 1024.0, z + half],
        );
        crate::glue::fluids::client::fluid_drop(draw, d.fluid, min, max);
    }
}

/// `BasinBlockEntity.ingredientRotation`: the items in a basin swirl while its mixer works the
/// bottom (`setAreFluidsMoving`: running, at most 20 running ticks), their speed chasing 20°
/// (or 0) a tick by a tenth of the gap each tick; this frame's angle.
fn ingredient_rotation(draw: &dyn BlockEntityDrawContext, pos: [i32; 3], moving: bool) -> f32 {
    let target = if moving { 20.0 } else { 0.0 };
    let now = TICKS.get();
    SPINS.with_borrow_mut(|s| {
        let e = s.entry(pos).or_insert((0.0, 0.0, now));
        let steps = now.saturating_sub(e.2).min(200);
        for _ in 0..steps {
            e.1 += (target - e.1) * 0.1;
            e.0 = (e.0 + e.1) % 360.0;
        }
        e.2 = now;
        e.0 + e.1 * draw.partial()
    })
}

/// How high a basin holding `total` units of fluid fills (`BasinRenderer.renderFluids`'
/// `1 - (1 - level)^2` of its capacity), in blocks from its bottom, none for no fluid.
fn fluid_top(total: f32) -> f32 {
    if total < 1.0 {
        return 0.0;
    }
    let level = (total / 2000.0).clamp(0.0, 1.0);
    2.0 / 16.0 + 12.0 / 16.0 * (1.0 - (1.0 - level) * (1.0 - level))
}

/// `BasinRenderer.renderFluids`: the fluids side by side across the basin, as high as they fill
/// it, from its block entity data `nbt`. The height they reach.
fn draw_basin_fluids(draw: &mut dyn BlockEntityDrawContext, pos: [i32; 3], nbt: &Compound) -> f32 {
    let now = draw.animation_time();
    let mut fluids = crate::glue::fluids::client::segments(pos, 4, &basin_levels(nbt), now);
    for f in &mut fluids {
        f.1 *= create_engine::basin::TANK as f32;
    }
    fluids.retain(|f| f.1 >= 1.0);
    let total: f32 = fluids.iter().map(|f| f.1).sum();
    let y_max = fluid_top(total);
    if total >= 1.0 {
        let (y_min, z_min, z_max) = (2.0 / 16.0, 2.0 / 16.0, 14.0 / 16.0);
        let mut x_min = 2.0 / 16.0;
        for (fluid, units) in &fluids {
            let partial = (units / total).clamp(0.0, 1.0);
            let x_max = x_min + partial * 12.0 / 16.0;
            crate::glue::fluids::client::fluid_box(
                draw,
                *fluid,
                1,
                [x_min, y_min, z_min],
                [x_max, y_max, z_max],
            );
            x_min = x_max;
        }
    }
    y_max
}

/// `BasinRenderer`: the fluids side by side across the basin, as high as they fill it, and the
/// items in a ring on the bottom or bobbing on the fluid, a stack's every eight one more.
fn draw_basin(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    nbt: &Compound,
) {
    let fluid_top = draw_basin_fluids(draw, pos, nbt);
    let moving = stirred(host, draw, pos);
    let fluids: Vec<Fluid> = basin_fluids(nbt).into_iter().map(|f| f.0).collect();
    draw_basin_drops(host, draw, pos, &fluids, fluid_top, moving);
    let rotation = ingredient_rotation(draw, pos, moving);
    draw_basin_items(host, draw, pos, nbt, fluid_top, rotation);
}

/// `BasinRenderer`'s items: in a ring on the bottom or bobbing on the fluid, turned by
/// `rotation` (`ingredientRotation`), a stack's every eight one more.
fn draw_basin_items(
    host: &dyn crate::platform::Host,
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    nbt: &Compound,
    fluid_top: f32,
    rotation: f32,
) {
    let items = basin_items(nbt);
    if items.is_empty() {
        return;
    }
    let level = (fluid_top - 0.3).clamp(0.125, 0.6);
    // `RandomSource.create(pos.hashCode())`.
    let hash = (pos[1].wrapping_add(pos[2].wrapping_mul(31)))
        .wrapping_mul(31)
        .wrapping_add(pos[0]);
    let mut r = create_engine::depot::JavaRandom::new(i64::from(hash));
    let mut count = items.len();
    let base_x = if count == 1 { 0.0 } else { 0.125 };
    let partition = 360.0 / count as f32;
    let time = draw.game_time() as f32 + draw.partial();
    draw.push();
    draw.translate([0.5, 0.2, 0.5]);
    draw.rotate_about([0.0, 1.0, 0.0], rotation, [0.0; 3]);
    for (id, n) in items {
        let Some(stack) = stacks::stack(host, &id, 1) else {
            count -= 1;
            continue;
        };
        let angle = partition * count as f32;
        draw.push();
        if fluid_top > 0.0 {
            let bob = ((time / 12.0 + angle).sin() + 1.5) / 32.0;
            draw.translate([0.0, bob, 0.0]);
        }
        // `VecHelper.rotate(baseVector, angle, Y)`.
        let (s, c) = angle.to_radians().sin_cos();
        draw.translate([base_x * c, level, -base_x * s]);
        draw.rotate_about([0.0, 1.0, 0.0], angle + 35.0, [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], 65.0, [0.0; 3]);
        for _ in 0..=n / 8 {
            let mut o = || (r.next_float() - 0.5) * 2.0 / 16.0;
            let v = [o(), o(), o()];
            draw.push();
            draw.translate(v);
            draw.item(&stack, ItemDisplayContext::Ground, None, 0);
            draw.pop();
        }
        draw.pop();
        count -= 1;
    }
    draw.pop();
}

/// `BasinRenderer`'s `visualizedOutputItems`: the items leaving a basin's spout, falling out of
/// it over their moment (only the first third of it unless another basin is there).
fn draw_spout_items(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    facing: Dir,
    nbt: &Compound,
) {
    if facing == Dir::Down || facing == Dir::Up {
        return;
    }
    let seen = super::spoutput::visualized(nbt);
    if seen.is_empty() {
        return;
    }
    let o = facing.offset().map(|v| v as f32);
    let out = [0.5 + o[0] * 0.55, 0.0, 0.5 + o[2] * 0.55];
    let next = [pos[0] + o[0] as i32, pos[1], pos[2] + o[2] as i32];
    let out_to_basin = host
        .level(host.dimension())
        .and_then(|l| l.block_state(host, next))
        .and_then(|state| crate::glue::client_state(host, state))
        .map(|(block, _)| block)
        == Some(Block::Basin);
    let time = draw.game_time() as f32 + draw.partial();
    let span = super::spoutput::OUTPUT_ANIMATION_TIME as f32;
    for (id, at) in seen {
        let progress = (time - at as f32) / span;
        if !(0.0..=1.0).contains(&progress) || (!out_to_basin && progress > 0.35) {
            continue;
        }
        let Some(stack) = stacks::stack(host, &id, 1) else {
            continue;
        };
        draw.push();
        draw.translate(out);
        draw.translate([0.0, (-(progress * progress * 2.0)).max(-0.55), 0.0]);
        draw.translate([o[0] * progress * 0.5, 0.0, o[2] * progress * 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], horizontal_angle(facing), [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], progress * 180.0, [0.0; 3]);
        draw.item(&stack, ItemDisplayContext::Ground, None, 0);
        draw.pop();
    }
}

/// The server's word on presses or deployers. True for those channels.
pub fn server_message(_host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel == press::CHANNEL {
        presses_from_server(data);
        return true;
    }
    if channel == deployer::CHANNEL {
        DEPLOYERS.with_borrow_mut(|d| {
            for s in deployer::decode(data) {
                if let Some(deployer) = &s.deployer {
                    let bytes = deployer.held.as_ref().map_or(0, |h| h.0.len());
                    d.insert(s.pos, s, bytes);
                } else {
                    d.remove(&s.pos);
                }
            }
        });
        return true;
    }
    false
}

/// `columns` left this client's view, or are told anew.
pub fn forget_columns(columns: &crate::glue::nearby::Columns) {
    PRESSES.with_borrow_mut(|p| p.forget_columns(columns));
    DEPLOYERS.with_borrow_mut(|d| d.forget_columns(columns));
}

/// The client left its world.
pub fn reset() {
    super::burner_draw::reset();
    PRESSES.with_borrow_mut(Kept::clear);
    DEPLOYERS.with_borrow_mut(Kept::clear);
    SPINS.with_borrow_mut(HashMap::clear);
    DROPS.with_borrow_mut(HashMap::clear);
    SAW_APPLIED.with_borrow_mut(HashMap::clear);
    MIXING.with_borrow_mut(HashMap::clear);
    let gone = CRAFTER_STACKS.with_borrow_mut(std::mem::take);
    CRAFTER_STACKS_GONE.with_borrow_mut(|g| g.extend(gone.into_values()));
}

fn presses_from_server(data: &[u8]) {
    for (pos, p) in press::decode(data) {
        // At the lowest point the server has pressed: the head goes on up.
        let waiting = p.running && p.ticks < press::CYCLE / 2;
        PRESSES.with_borrow_mut(|c| {
            if p.running {
                c.insert(pos, (p, waiting), 0);
            } else {
                c.remove(&pos);
            }
        });
    }
}

/// The client's next cycle tick for a press at `speed`: `PressingBehaviour.tick` on the client,
/// which waits at the lowest point for the server.
fn client_press_step(p: &press::Press, speed: f32, waiting: bool) -> i32 {
    use press::CYCLE;
    if waiting && p.ticks >= CYCLE / 2 {
        return CYCLE / 2;
    }
    let next = p.ticks + press::tick_speed(speed);
    if p.ticks < CYCLE / 2 && next >= CYCLE / 2 {
        return CYCLE / 2;
    }
    next
}

/// Each client tick: running presses move on a cycle step, and every deployer runs its own
/// `tick` at the speed its block entity shows.
pub fn tick(host: &mut dyn ClientHost) {
    TICKS.set(TICKS.get() + 1);
    sweep_crafter_stacks(&*host, |pos| crafter_seen(&*host, pos).is_some());
    super::burner_draw::tick(host);
    mixing_noises(host);
    let running: Vec<([i32; 3], press::Press, bool)> =
        PRESSES.with_borrow(|c| c.iter().map(|(k, v)| (*k, v.0, v.1)).collect());
    for (pos, mut p, waiting) in running {
        let speed = shown_speed(host, pos);
        p.ticks = client_press_step(&p, speed, waiting);
        if p.ticks > press::CYCLE {
            p.running = false;
        }
        PRESSES.with_borrow_mut(|c| {
            if p.running {
                c.insert(pos, (p, waiting), 0);
            } else {
                c.remove(&pos);
            }
        });
    }
    DEPLOYERS.with_borrow_mut(|all| {
        for (&pos, s) in all.iter_mut() {
            if let Some(d) = &mut s.deployer {
                d.client_tick(|| shown_speed(&*host, pos));
            }
        }
    });
}

/// The shaft speed the block entity at `pos` shows a client (a press's, a deployer's).
fn shown_speed(host: &dyn ClientHost, pos: [i32; 3]) -> f32 {
    let Some(level) = host.local_player().and_then(|p| p.level(host)) else {
        return 0.0;
    };
    host.block_entity(level, pos)
        .and_then(|e| e.data(host))
        .map_or(0.0, |d| kinetics::speeds_of(&d)[0])
}

/// Draws the press head, the deployer's pole and hand, the mixer's pole and head.
struct MachineDraw;

#[crate::platform::sunrise_part]
impl BlockPart for MachineDraw {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for MachineDraw {
    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }

    fn block_entity_on_load(&self, event: &mut crate::platform::BlockEntityOnLoadEvent<'_>) {
        let crate::platform::BlockEntitySideScope::Client(scope) = &mut event.subject else {
            return;
        };
        let Some(pos) = scope.with_view(|v| v.position()) else {
            return;
        };
        let host = &*scope.host();
        let state = host
            .level(host.dimension())
            .and_then(|l| l.block_state(host, pos));
        let seen = state.and_then(|s| crate::glue::client_state(host, s));
        if let Some((Block::BlazeBurner, info)) = seen {
            super::burner_draw::came(pos, info.facing.unwrap_or(Dir::South));
        }
    }

    fn block_entity_data_received(&self, event: &mut BlockEntityDataReceivedEvent<'_>) {
        crafter_data_received(event);
        told_sounds(event);
        super::fx::told(event);
    }

    fn on_chunk_unloaded(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::OnChunkUnloadedEvent<'_>,
    ) {
        if let crate::platform::HostSide::Client(host) = host {
            SAW_APPLIED.with_borrow_mut(|m| m.remove(&event.pos));
            MIXING.with_borrow_mut(|m| m.remove(&event.pos));
            forget_crafter_stacks(&*host, event.pos);
            super::fx::forget(event.pos);
            DROPS.with_borrow_mut(|d| d.remove(&event.pos));
        }
    }
}

impl MachineDraw {
    fn submit(&self, host: &dyn crate::platform::ClientHost, event: &mut crate::glue::Submit<'_>) {
        crate::glue::fluids::client::learn_keys(host);
        let Some((block, info)) = crate::glue::client_state(host, event.state) else {
            return;
        };
        match block {
            Block::MechanicalPress => {
                if let Some(f) = info.facing {
                    let speed = kinetics::speeds_of(event.entity.nbt())[0];
                    draw_press_head(event.draw, event.pos, f, speed);
                }
            }
            // In a screen's scene there is none to be told about: its hand rests.
            Block::Deployer if !DEPLOYERS.with_borrow(|d| d.contains_key(&event.pos)) => {
                use crate::glue::contraptions::actor_draw::{Doing, Drawing, actor_parts};
                let mut parts = Drawing(&mut *event.draw);
                actor_parts(&mut parts, block, &info, &Doing::default());
            }
            Block::Deployer => {
                let rpm = kinetics::speeds_of(event.entity.nbt())[0];
                draw_deployer(host, event, rpm, info.along_first);
            }
            Block::MechanicalMixer => {
                let speeds = kinetics::speeds_of(event.entity.nbt());
                let (offset, speed) = mixer_head(event.entity.nbt(), &*event.draw);
                for d in parts::draws(block, &info, event.pos, speeds) {
                    if matches!(d.model, Model::MixerPole | Model::MixerHead) {
                        draw_mixer_part(event.draw, &d, offset, speed);
                    }
                }
            }
            Block::Basin => {
                draw_basin(host, event.draw, event.pos, event.entity.nbt());
                let facing = info.facing.unwrap_or(Dir::Down);
                draw_spout_items(host, event.draw, event.pos, facing, event.entity.nbt());
            }
            Block::BlazeBurner => super::burner_draw::draw(
                event.draw,
                event.pos,
                info.heat.unwrap_or(create_engine::fan::Heat::None),
                info.facing.unwrap_or(Dir::South),
                event.entity.nbt().get(&basin_glue::GOGGLES_KEY.into()) == Some(&Tag::Byte(1)),
                event
                    .entity
                    .nbt()
                    .get(&crate::glue::stock::keeper::KEEPER_KEY.into())
                    == Some(&Tag::Byte(1)),
            ),
            Block::MechanicalCrafter => {
                draw_crafter(host, event);
            }
            Block::MechanicalSaw => {
                let speed = kinetics::speeds_of(event.entity.nbt())[0];
                draw_saw_blade(event.draw, &info, speed);
                draw_saw_items(host, event.draw, &info, speed, event.entity.nbt());
            }
            _ => {}
        }
        if matches!(block, Block::Basin | Block::MechanicalSaw | Block::Deployer)
            && event.slots_seen(host)
        {
            draw_machine_filter(
                host,
                event.draw,
                block,
                &info,
                event.state,
                event.entity.nbt(),
            );
        }
    }
}

/// A partial model of the content (`create:part_*`, one block per facing), turned to `facing`.
fn draw_partial(draw: &mut dyn BlockEntityDrawContext, partial: Partial, facing: &str) {
    if let Some(keys) = PARTIAL_KEYS.get() {
        crate::glue::states::draw_block(&mut *draw, keys[partial as usize], &[("facing", facing)]);
    }
}

/// The press head where its cycle has it, gliding over the frame toward the next tick's place.
fn draw_press_head(draw: &mut dyn BlockEntityDrawContext, pos: [i32; 3], facing: Dir, speed: f32) {
    let offset = PRESSES.with_borrow(|c| {
        let &(p, waiting) = c.get(&pos)?;
        Some((p, waiting))
    });
    let y = match offset {
        Some((p, waiting)) if p.running => {
            let depth = p.mode.head_offset();
            let step = client_press_step(&p, speed, waiting);
            let now = press::head_offset(p.ticks as f32) * depth;
            let to = press::head_offset(step as f32) * depth;
            now + (to - now) * draw.partial()
        }
        _ => 0.0,
    };
    draw.push();
    draw.translate([0.0, -y, 0.0]);
    draw_partial(draw, Partial::PressHead, dir_name(facing));
    draw.pop();
}

/// `DeployerVisual`'s `rotatePole`: a quarter turn of the pole, to line up with the shaft.
fn pole_turned(along_first: bool, facing: Dir) -> bool {
    along_first ^ (facing.axis() == create_engine::kinetics::Axis::Z)
}

/// The deployer's pole and hand (pointing, or holding) at its hand's offset this frame
/// (`getHandOffset`), and what it holds (`DeployerRenderer.renderItem`).
fn draw_deployer(
    host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    rpm: f32,
    along_first: bool,
) {
    let (draw, pos, nbt) = (&mut *event.draw, event.pos, event.entity.nbt());
    let Some(s) = DEPLOYERS.with_borrow(|d| d.get(&pos).cloned()) else {
        return;
    };
    let Some(d) = s.deployer else {
        return;
    };
    let at = d.hand_offset(rpm, draw.partial());
    let punch = d.mode == deployer::Mode::Punch;
    let o = s.facing.offset().map(|v| v as f32);
    let hand = if d.held.is_some() {
        Partial::DeployerHandHolding
    } else {
        Partial::DeployerHandPointing
    };
    draw.push();
    draw.translate([o[0] * at, o[1] * at, o[2] * at]);
    draw.push();
    if pole_turned(along_first, s.facing) {
        draw.rotate_about(o, 90.0, [0.5; 3]);
    }
    draw_partial(draw, Partial::DeployerPole, dir_name(s.facing));
    draw.pop();
    // `getHandPose`: a fist in punch mode.
    match states::partial("part_deployer_hand_punching").filter(|_| punch) {
        Some(fist) => {
            crate::glue::states::draw_block(&mut *draw, fist, &[("facing", dir_name(s.facing))]);
        }
        None => draw_partial(draw, hand, dir_name(s.facing)),
    }
    draw.pop();
    let Some(stack) = (d.held.as_ref()).and_then(|h| super::deployer::item_drawn(host, nbt, &h.0))
    else {
        return;
    };
    // `AngleHelper.horizontalAngle(facing) + 180`; up and down tip the item over x.
    let horizontal = match s.facing {
        Dir::South => 0.0,
        Dir::West => -90.0,
        Dir::North => 180.0,
        Dir::East => -270.0,
        Dir::Up | Dir::Down => 270.0,
    };
    let x_rot = match s.facing {
        Dir::Up => 90.0,
        Dir::Down => 270.0,
        _ => 0.0,
    };
    // Facing up and still, it shows its item turning on top (`displayMode`).
    let display = s.facing == Dir::Up && rpm == 0.0 && !punch;
    let block = host.item_block(stack.item()).is_some()
        && host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
    draw.push();
    draw.translate([o[0] * at + 0.5, o[1] * at + 0.5, o[2] * at + 0.5]);
    draw.rotate_about([0.0, 1.0, 0.0], horizontal + 180.0, [0.0; 3]);
    if !display {
        draw.rotate_about([1.0, 0.0, 0.0], x_rot, [0.0; 3]);
        draw.translate([0.0, 0.0, -11.0 / 16.0]);
    }
    if punch {
        draw.translate([0.0, 1.0 / 8.0, -1.0 / 16.0]);
    }
    let context = if display {
        let scale = if block { 1.25 } else { 1.0 };
        draw.translate([0.0, if block { 9.0 / 16.0 } else { 11.0 / 16.0 }, 0.0]);
        draw.scale([scale; 3]);
        let turn = (draw.game_time() as f32 + draw.partial()) % 360.0;
        draw.rotate_about([0.0, 1.0, 0.0], turn, [0.0; 3]);
        ItemDisplayContext::Ground
    } else {
        let scale = if punch {
            0.75
        } else if block {
            0.75 - 1.0 / 64.0
        } else {
            0.5
        };
        draw.scale([scale; 3]);
        if punch {
            ItemDisplayContext::ThirdPersonRightHand
        } else {
            ItemDisplayContext::Fixed
        }
    };
    draw.item(&stack, context, None, 0);
    draw.pop();
}

/// [`crafter_of`] the block at `pos` as the client sees it.
fn crafter_seen(host: &dyn ClientHost, pos: [i32; 3]) -> Option<(Dir, &'static str)> {
    crafter_of(host, host.level(host.dimension())?.block_state(host, pos)?)
}

/// A crafter's facing and pointing; None for any other block.
fn crafter_of(host: &dyn ClientHost, state: BlockState) -> Option<(Dir, &'static str)> {
    let (block, info) = crate::glue::client_state(host, state)?;
    if block != Block::MechanicalCrafter {
        return None;
    }
    let text = host.block_state_string(state)?;
    let pointing = states::split(&text)
        .1
        .into_iter()
        .find(|(k, _)| *k == "pointing")
        .map(|(_, v)| match v {
            "left" => "left",
            "down" => "down",
            "right" => "right",
            _ => "up",
        })?;
    Some((info.facing?, pointing))
}

/// `Pointing.getXRotation`.
fn pointing_x(pointing: &str) -> f32 {
    match pointing {
        "left" => 270.0,
        "down" => 180.0,
        "right" => 90.0,
        _ => 0.0,
    }
}

/// `AngleHelper.horizontalAngle`: 0 for south, turning clockwise from above, x negated.
fn horizontal_angle(d: Dir) -> f32 {
    match d {
        Dir::West => -90.0,
        Dir::North => 180.0,
        Dir::East => -270.0,
        _ => 0.0,
    }
}

/// `MechanicalCrafterRenderer`: its cog turning on its facing's axis; its lid while covered or
/// at work (not crafting or putting out); the belt toward the crafter it points at, else its
/// arrow (`renderAndTransform`); the item in its slot while idle, the grid moving between
/// crafters while they work (`crafter_items`).
fn draw_crafter(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    let Some((facing, pointing)) = crafter_of(host, event.state) else {
        return;
    };
    let (pos, nbt) = (event.pos, event.entity.nbt());
    let (phase, covered, stacks) = match nbt.get(&super::crafter::CRAFTER_KEY.into()) {
        Some(Tag::Compound(c)) => (
            match c.get(&"P".into()) {
                Some(Tag::Int(p)) => *p,
                _ => 0,
            },
            matches!(c.get(&"C".into()), Some(Tag::Byte(1))),
            Some(crafter_stacks(host, pos, c)),
        ),
        _ => (0, false, None),
    };
    const EXPORTING: i32 = 3;
    const INSERTING: i32 = 6;
    let axis = facing.axis();
    // `isValidTarget`: a crafter facing the same way, not pointing straight back.
    let target = create_engine::crafter::target(
        facing,
        create_engine::crafter::Pointing::read(pointing)
            .unwrap_or(create_engine::crafter::Pointing::Up),
    );
    let valid = event
        .beside(host, target.offset())
        .and_then(|s| crafter_of(host, s))
        .is_some_and(|(f, p)| f == facing && (pointing_x(p) - pointing_x(pointing)).abs() != 180.0);
    let draw = &mut *event.draw;
    // The shaftless cog, its y axis turned onto the facing's.
    if let Some(cog) = states::partial("part_cogwheel_shaftless") {
        let rpm = kinetics::speeds_of(nbt)[0];
        let phase = create_engine::client::rotation_offset(Block::MechanicalCrafter, axis, pos);
        draw.push();
        if rpm != 0.0 {
            draw.spin(kinetics::axis_vector(axis), [0.5; 3], rpm * 0.3, phase);
        }
        match axis {
            create_engine::kinetics::Axis::X => draw.rotate_about([0.0, 0.0, 1.0], 90.0, [0.5; 3]),
            create_engine::kinetics::Axis::Z => draw.rotate_about([1.0, 0.0, 0.0], 90.0, [0.5; 3]),
            create_engine::kinetics::Axis::Y => {}
        }
        crate::glue::states::draw_block(&mut *draw, cog, &[("facing", "up")]);
        draw.still();
        draw.pop();
    }
    let turn_part = |draw: &mut dyn BlockEntityDrawContext| {
        draw.rotate_about([0.0, 1.0, 0.0], horizontal_angle(facing) + 90.0, [0.5; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], pointing_x(pointing), [0.5; 3]);
    };
    let posed = |draw: &mut dyn BlockEntityDrawContext, name: &str| {
        if let Some(part) = states::partial(name) {
            draw.push();
            turn_part(draw);
            crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
            draw.pop();
        }
    };
    if (covered || phase != IDLE) && phase != CRAFTING && phase != INSERTING {
        posed(draw, "part_crafter_lid");
    }
    if valid {
        // Its texture runs while the crafter puts out.
        let frame = if phase == EXPORTING {
            parts::crafter_belt_frame(kinetics::speeds_of(nbt)[0], draw.animation_time())
        } else {
            0.0
        };
        draw.push();
        turn_part(draw);
        let drawn = frame != 0.0
            && crate::glue::scrolled::draw(
                draw,
                &crate::glue::scrolled::CRAFTER_BELT,
                [frame, 0.0],
            );
        draw.pop();
        if !drawn {
            posed(draw, "part_crafter_belt");
        }
        posed(draw, "part_crafter_belt_frame");
    } else {
        posed(draw, "part_crafter_arrow");
    }
    if let Some(stacks) = stacks {
        crafter_items(draw, facing, pointing, phase, &stacks, nbt);
    }
}

/// `MechanicalCrafterRenderer.renderItems`: the grid at work, else the item in its slot.
fn crafter_items(
    draw: &mut dyn BlockEntityDrawContext,
    facing: Dir,
    pointing: &str,
    phase: i32,
    stacks: &CrafterStacks,
    nbt: &Compound,
) {
    if phase != IDLE {
        draw_crafter_grid(draw, facing, pointing, phase, stacks, nbt);
        return;
    }
    if let Some(item) = &stacks.slot {
        let f = facing.offset().map(|v| v as f32 * 0.58 + 0.5);
        draw.push();
        draw.translate(f);
        draw.scale([0.5; 3]);
        draw.rotate_about([0.0, 1.0, 0.0], horizontal_angle(facing), [0.0; 3]);
        draw.translate([0.0, 0.0, -1.0 / 256.0]);
        draw.rotate_about([0.0, 1.0, 0.0], 180.0, [0.0; 3]);
        item.draw(draw);
        draw.pop();
    }
}

/// `MechanicalCrafterRenderer.renderSafe`/`renderItems` past `IDLE`: the grid's items on the
/// crafter's face, sliding on to the crafter it points at while exporting, and while crafting
/// gathering, shrinking away and the result spinning up in their place. Its `countDown` runs on
/// from the server's last word (`crafter::Clock`).
fn draw_crafter_grid(
    draw: &mut dyn BlockEntityDrawContext,
    facing: Dir,
    pointing: &str,
    phase: i32,
    stacks: &CrafterStacks,
    nbt: &Compound,
) {
    const EXPORTING: i32 = 3;
    const INSERTING: i32 = 6;
    let Some(Tag::Compound(c)) = nbt.get(&super::crafter::CRAFTER_KEY.into()) else {
        return;
    };
    let (count_down, speed) = super::crafter::Clock::of(c).shown(draw.game_time());
    let (count_down, speed) = (count_down as f32, speed as f32);
    let partial = draw.partial();
    let pointing_v = create_engine::crafter::Pointing::read(pointing)
        .unwrap_or(create_engine::crafter::Pointing::Up);
    let o = facing.offset().map(|v| v as f32);
    let mut vec = [0.5 + o[0] * 0.58, 0.5 + o[1] * 0.58, 0.5 + o[2] * 0.58];
    if phase == EXPORTING {
        let t = create_engine::crafter::target(facing, pointing_v).offset();
        let progress = ((1000.0 - count_down + speed * partial) / 1000.0).clamp(0.0, 1.0);
        for i in 0..3 {
            vec[i] += t[i] as f32 * progress * 0.75;
        }
    }
    draw.push();
    draw.translate(vec);
    draw.scale([0.5; 3]);
    draw.rotate_about([0.0, 1.0, 0.0], horizontal_angle(facing), [0.0; 3]);
    let mut items = &stacks.grid;
    let mut distance = 0.5f32;
    draw.push();
    if phase == CRAFTING {
        items = &stacks.before;
        let progress = ((2000.0 - count_down + speed * partial) / 1000.0).clamp(0.0, 1.0);
        let early = (progress * 2.0).clamp(0.0, 1.0);
        let late = (progress * 2.0 - 1.0).clamp(0.0, 1.0);
        draw.scale([1.0 - late; 3]);
        // `calcStats`: the grid's extent.
        let min_x = items.iter().map(|((x, _), _)| *x).min().unwrap_or(0) as f32;
        let max_x = items.iter().map(|((x, _), _)| *x).max().unwrap_or(0) as f32;
        let min_y = items.iter().map(|((_, y), _)| *y).min().unwrap_or(0) as f32;
        let max_y = items.iter().map(|((_, y), _)| *y).max().unwrap_or(0) as f32;
        let (width, height) = (max_x - min_x + 1.0, max_y - min_y + 1.0);
        let cx = (-min_x + (-width + 1.0) / 2.0) * early;
        let cy = (-min_y + (-height + 1.0) / 2.0) * early;
        draw.translate([cx * 0.5, cy * 0.5, 0.0]);
        distance += (-4.0 * (progress - 0.5) * (progress - 0.5) + 1.0) * 0.25;
    }
    let only_first = phase == INSERTING || (phase == CRAFTING && count_down < 1000.0);
    let offset = if phase == EXPORTING {
        match pointing_v {
            create_engine::crafter::Pointing::Up => -1,
            create_engine::crafter::Pointing::Left => 2,
            create_engine::crafter::Pointing::Right => -2,
            create_engine::crafter::Pointing::Down => 1,
        }
    } else {
        0
    };
    for ((x, y), item) in items {
        if only_first && (*x != 0 || *y != 0) {
            continue;
        }
        draw.push();
        draw.translate([*x as f32 * distance, *y as f32 * distance, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], 180.0, [0.0; 3]);
        draw.translate([0.0, 0.0, (x + y * 3 + offset * 9) as f32 / 1024.0]);
        item.draw(draw);
        draw.pop();
    }
    draw.pop();
    if phase == CRAFTING {
        let progress = ((1000.0 - count_down + speed * partial) / 1000.0).clamp(0.0, 1.0);
        let early = (progress * 2.0).clamp(0.0, 1.0);
        let late = (progress * 2.0 - 1.0).clamp(0.0, 1.0);
        draw.rotate_about([0.0, 0.0, 1.0], early * 2.0 * 360.0, [0.0; 3]);
        draw.scale([early * 1.125; 3]);
        draw.scale([1.0 + (1.0 - late) * 0.125; 3]);
        for ((x, y), item) in &stacks.grid {
            if *x != 0 || *y != 0 {
                continue;
            }
            draw.push();
            draw.rotate_about([0.0, 1.0, 0.0], 180.0, [0.0; 3]);
            item.draw(draw);
            draw.pop();
        }
    }
    draw.pop();
}

/// `FilteringRenderer` for the basin, upward saw and deployer: the filter (`logistics::FILTER_SHOWN`)
/// in each slot, at half the value box's half scale for a flat item and its half scale for a
/// block.
fn draw_machine_filter(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    block: Block,
    info: &StateInfo,
    state: crate::platform::BlockState,
    nbt: &Compound,
) {
    let Some(Tag::String(id)) = nbt.get(&crate::glue::logistics::FILTER_SHOWN.into()) else {
        return;
    };
    let id = id.to_string_lossy();
    if id.is_empty() {
        return;
    }
    let Some(stack) = stacks::stack(host, &id, 1) else {
        return;
    };
    let flipped = host
        .block_state_string(state)
        .is_some_and(|s| s.contains("flipped=true"));
    let solid = host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
    for (_, slot, y_rot, x_rot) in super::filtering::drawn(block, info, flipped) {
        draw.push();
        draw.translate(slot.map(|v| v as f32));
        draw.rotate_about([0.0, 1.0, 0.0], y_rot, [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], x_rot, [0.0; 3]);
        draw.scale([0.5; 3]);
        crate::glue::logistics::client::draw_boxed_item(draw, &stack, &id, solid);
        draw.pop();
    }
}

/// `SawRenderer.renderItems`: what an upward saw holds (`SAW_KEY`), lying on it and moving across
/// it as it cuts, run on from the server's last word by the game time (`ProcessingInventory`'s
/// `remainingTime`, which a client counts down too and holds above 5 until the server cuts);
/// its results side by side.
fn draw_saw_items(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    info: &StateInfo,
    speed: f32,
    nbt: &Compound,
) {
    if info.facing != Some(Dir::Up) {
        return;
    }
    let Some(Tag::Compound(c)) = nbt.get(&super::saw::SAW_KEY.into()) else {
        return;
    };
    let float = |k: &str| match c.get(&k.into()) {
        Some(Tag::Float(v)) => crate::glue::finite_f32(f32::from_bits(*v)),
        _ => 0.0,
    };
    let applied = matches!(c.get(&"A".into()), Some(Tag::Byte(1)));
    let told = match c.get(&"S".into()) {
        Some(Tag::Long(t)) => *t,
        _ => draw.game_time(),
    };
    let items = basin_items_of(c.get(&"Items".into()));
    if items.is_empty() {
        return;
    }
    let along_z = !info.along_first;
    let duration = float("D");
    let mut remaining = float("R");
    if remaining >= 0.0 {
        let elapsed = (draw.game_time() - told).max(0) as f32;
        remaining -= (speed.abs() / 24.0).clamp(1.0, 128.0) * elapsed;
        remaining = remaining.max(if applied { 0.0 } else { 4.0 });
    }
    let moving = duration != 0.0;
    let mut offset = if moving { remaining / duration } else { 0.0 };
    let processing_speed = (speed.abs() / 32.0).clamp(1.0, 128.0);
    if moving {
        offset = (offset + (-draw.partial() + 0.5) * processing_speed / duration).clamp(0.125, 1.0);
        if !applied {
            offset += 1.0;
        }
        offset /= 2.0;
    }
    if speed == 0.0 {
        offset = 0.5;
    }
    if (speed < 0.0) ^ along_z {
        offset = 1.0 - offset;
    }
    // The results are in slots 1 and on, the input in slot 0.
    let outputs = if applied { items.len() } else { 0 };
    draw.push();
    if along_z {
        draw.rotate_about([0.0, 1.0, 0.0], 90.0, [0.0; 3]);
    }
    draw.translate([if outputs <= 1 { 0.5 } else { 0.25 }, 0.0, offset]);
    draw.translate([if along_z { -1.0 } else { 0.0 }, 0.0, 0.0]);
    for (rendered, (id, _)) in items.iter().enumerate() {
        let Some(stack) = stacks::stack(host, id, 1) else {
            continue;
        };
        let block = host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
        draw.push();
        draw.translate([0.0, if block { 0.925 } else { 13.0 / 16.0 }, 0.0]);
        if applied && outputs > 1 {
            draw.translate([0.5 / (outputs - 1) as f32 * rendered as f32, 0.0, 0.0]);
        }
        if create_engine::package::is_package(create_engine::arm::item_id(id)) {
            draw.translate([0.0, 4.0 / 16.0, 0.0]);
            draw.scale([1.5; 3]);
        } else {
            draw.scale([0.5; 3]);
            draw.rotate_about([1.0, 0.0, 0.0], 90.0, [0.0; 3]);
        }
        draw.item(&stack, ItemDisplayContext::Fixed, None, 0);
        draw.pop();
    }
    draw.pop();
}

/// `SawRenderer.renderBlade`: the blade turned to the saw's facing, its texture running forward,
/// backward or still with the speed's sign; facing up or down along x, turned a quarter.
fn draw_saw_blade(draw: &mut dyn BlockEntityDrawContext, info: &StateInfo, speed: f32) {
    let Some(facing) = info.facing else {
        return;
    };
    let vertical = facing.axis() == create_engine::kinetics::Axis::Y;
    let kind = if speed > 0.0 {
        "active"
    } else if speed < 0.0 {
        "reversed"
    } else {
        "inactive"
    };
    let name = format!(
        "part_saw_blade_{}_{kind}",
        if vertical { "vertical" } else { "horizontal" }
    );
    let Some(part) = states::partial(&name) else {
        return;
    };
    draw.push();
    if vertical && info.along_first {
        draw.rotate_about([0.0, 1.0, 0.0], 90.0, [0.5; 3]);
    }
    crate::glue::states::draw_block(&mut *draw, part, &[("facing", dir_name(facing))]);
    draw.pop();
}

/// How far the mixer's head is lowered this frame (`getRenderedHeadOffset`) and how many times
/// the mixer's speed it turns (`getRenderedHeadRotationSpeed`), from what the server last told
/// of its cycle (`MIXER_KEY`) run on by the game time.
fn mixer_head(nbt: &Compound, draw: &dyn BlockEntityDrawContext) -> (f32, f32) {
    use create_engine::basin::{head_offset, head_speed};
    let idle = (head_offset(false, 0, 0.0), head_speed(false, 0));
    let Some(Tag::Compound(c)) = nbt.get(&basin_glue::MIXER_KEY.into()) else {
        return idle;
    };
    let (Some(Tag::Int(told)), Some(Tag::Long(at))) = (c.get(&"T".into()), c.get(&"S".into()))
    else {
        return idle;
    };
    let ticks = create_engine::basin::shown_ticks(*told, draw.game_time() - at);
    // At the bottom the head waits for the server; past 40 the cycle is over.
    let partial = if ticks == 20 || ticks >= 40 {
        0.0
    } else {
        draw.partial()
    };
    let running = ticks < 40;
    (
        head_offset(running, ticks, partial),
        head_speed(running, ticks),
    )
}

/// The mixer's pole or head `offset` down; the head turns at `speed` times the mixer's own.
fn draw_mixer_part(
    draw: &mut dyn BlockEntityDrawContext,
    d: &parts::Draw,
    offset: f32,
    speed: f32,
) {
    let partial = if d.model == Model::MixerPole {
        Partial::MixerPole
    } else {
        Partial::MixerHead
    };
    draw.push();
    draw.translate([0.0, -offset, 0.0]);
    if d.rpm != 0.0 {
        draw.spin([0.0, 1.0, 0.0], [0.5; 3], d.rpm * speed * 0.3, d.phase);
    }
    draw_partial(draw, partial, "up");
    draw.still();
    draw.pop();
}

/// What a basin (its items and fluids) or a mechanical crafter (its item) shows while it rides
/// a moving structure (`BasinRenderer`, `MechanicalCrafterRenderer` in
/// `renderBlockEntities`), from the data it had when the structure took it.
pub(super) fn draw_carried(
    host: &dyn ClientHost,
    block: Block,
    event: &mut crate::glue::Submit<'_>,
) {
    if matches!(
        block,
        Block::Basin | Block::MechanicalCrafter | Block::MechanicalPress | Block::MechanicalMixer
    ) {
        MachineDraw.submit(host, event);
    }
}

/// A running mixer as the server last told it: its cycle's tick, when, and its speed.
#[derive(Clone, Copy)]
struct Mixing {
    ticks: i32,
    at: i64,
    speed: f32,
}

thread_local! {
    /// Whether each saw has cut what it holds, as last told: told anew, it is heard cutting.
    static SAW_APPLIED: RefCell<HashMap<[i32; 3], bool>> = RefCell::new(HashMap::new());
    /// The mixers running now, the only ones that make noises (`MIXER_KEY`).
    static MIXING: RefCell<HashMap<[i32; 3], Mixing>> = RefCell::new(HashMap::new());
}

/// The machines' sounds the client runs itself (`tickAudio`), from what the server told its block
/// entities: a running mixer's mixing noises at the bottom, a saw's cut as it applies its recipe.
/// Played locally, so the server sends nothing for them.
///
/// Every kinetic block has the machines' part, and an idle one must cost nothing: no client tick
/// and no part of its own. The mixers that run are noted as they are told, and [`tick`] goes over
/// those.
fn told_sounds(event: &mut BlockEntityDataReceivedEvent<'_>) {
    let told = |key: &str| event.tag.get(&key.into()).is_some();
    if told(basin_glue::MIXER_KEY) || told(kinetics::SPEEDS) {
        let mixing = event
            .subject
            .with_view(|v| (v.position(), mixing_of(v.nbt())));
        match mixing {
            Some((pos, Some(m))) => {
                MIXING.with_borrow_mut(|c| c.insert(pos, m));
            }
            Some((pos, None)) => {
                MIXING.with_borrow_mut(|c| c.remove(&pos));
            }
            None => {}
        }
    }
    if !told(super::saw::SAW_KEY) {
        return;
    }
    let Some((pos, speed, applied, cut)) = event.subject.with_view(|v| {
        let shown = match kinetics::synced(v.nbt(), super::saw::SAW_KEY) {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        let applied =
            shown.is_some_and(|c| matches!(c.get(&"A".into()), Some(Tag::Byte(a)) if *a != 0));
        let cut = shown.and_then(|c| super::saw::cut_at(c, v.position()));
        (v.position(), kinetics::speeds_of(v.nbt())[0], applied, cut)
    }) else {
        return;
    };
    let seen = SAW_APPLIED
        .with_borrow_mut(|m| m.insert(pos, applied))
        .unwrap_or(false);
    // What comes with its chunk was cut before.
    if let Some(item) = cut
        && matches!(event.source, BlockEntityDataSource::UpdatePacket)
        && create_engine::saw::cut_started(applied, seen, speed)
    {
        let host = event.subject.host();
        let wood = wood_item(host, &item);
        play_at(host, pos, create_engine::saw::cut_sound(wood));
        super::fx::saw_cut(pos, &item);
    }
}

/// The cycle a block entity's data tells of, when it is a running mixer's.
fn mixing_of(nbt: &Compound) -> Option<Mixing> {
    let Some(Tag::Compound(c)) = kinetics::synced(nbt, basin_glue::MIXER_KEY) else {
        return None;
    };
    match (c.get(&"T".into()), c.get(&"S".into())) {
        (Some(Tag::Int(ticks)), Some(Tag::Long(at))) => Some(Mixing {
            ticks: *ticks,
            at: *at,
            speed: kinetics::displayed_speeds(nbt, false)[0],
        }),
        _ => None,
    }
}

/// `MechanicalMixerBlockEntity.tickAudio` of each running mixer.
fn mixing_noises(host: &mut dyn ClientHost) {
    if !kinetics::client_entities_tick() || MIXING.with_borrow(HashMap::is_empty) {
        return;
    }
    let Some((level, now)) = host
        .level(host.dimension())
        .and_then(|l| Some((l, l.game_time(host)?)))
    else {
        return;
    };
    let running: Vec<_> = MIXING.with_borrow(|m| m.iter().map(|(p, m)| (*p, *m)).collect());
    for (pos, m) in running {
        let mixer = level
            .block_state(host, pos)
            .and_then(|state| crate::glue::client_state(host, state))
            .is_some_and(|(b, _)| b == Block::MechanicalMixer);
        if !mixer {
            MIXING.with_borrow_mut(|c| c.remove(&pos));
            continue;
        }
        let ticks = create_engine::basin::shown_ticks(m.ticks, now - m.at);
        let sounds = create_engine::basin::mixing_sound(ticks, m.speed, now as u64);
        play_at(host, pos, sounds);
        if ticks == 20 {
            spill(host, level, pos, m.speed);
        }
    }
}

/// `MechanicalMixerBlockEntity.renderParticles` at the bottom of its cycle: crumbs of what the
/// basin two below holds.
fn spill(host: &mut dyn ClientHost, level: crate::platform::LevelRef, pos: [i32; 3], speed: f32) {
    let basin = [pos[0], pos[1] - 2, pos[2]];
    let Some(data) = host.block_entity(level, basin).and_then(|e| e.data(&*host)) else {
        return;
    };
    let items = basin_items(&data);
    let fluids: Vec<Fluid> = basin_fluids(&data)
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(f, _)| f)
        .collect();
    super::fx::mixer(host, pos, speed, &items, &fluids);
}

/// Whether `item`'s block has `SoundType.WOOD` (`SawBlockEntity.tickAudio`); anything else,
/// no block item too, sounds as stone.
fn wood_item(host: &dyn ClientHost, item: &str) -> bool {
    use crate::platform::HostBlockStates as _;
    let Some(key) = Identifier::parse(crate::glue::logistics::items::base(item))
        .ok()
        .and_then(|id| host.item_key(&id))
    else {
        return false;
    };
    let identity = (|| {
        let block = host.item_block(key)?;
        let state = host.block_state_default(block)?;
        Some(host.block_states().sound(state)?.identity)
    })();
    identity == Some(BlockSoundTypeIdentity::Wood)
}

/// Plays `sounds` at the centre of `pos` on this client.
fn play_at(host: &dyn ClientHost, pos: [i32; 3], sounds: Vec<create_engine::sound::Played>) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    super::play_locally(host, at, SoundSource::Blocks, &sounds);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Identifier;
    use crate::platform::testing::FakeHost;

    const AT: [i32; 3] = [1, 2, 3];

    fn items_host() -> FakeHost {
        let mut h = FakeHost::new();
        h.registries
            .resolve_items(
                ["minecraft:stick", "minecraft:apple"].map(|i| Identifier::parse(i).unwrap()),
            )
            .unwrap();
        h
    }

    /// `n` cells of `id` in a row.
    fn cells(id: &str, n: i32) -> Tag {
        let cell = |x| {
            Tag::Compound(Compound::from([
                ("x".into(), Tag::Int(x)),
                ("y".into(), Tag::Int(0)),
                ("id".into(), Tag::String(id.into())),
            ]))
        };
        Tag::List((0..n).map(cell).collect())
    }

    fn shown(phase: i32, grid: Tag) -> Compound {
        Compound::from([
            ("P".into(), Tag::Int(phase)),
            ("I".into(), Tag::String("minecraft:stick".into())),
            ("G".into(), grid),
        ])
    }

    fn ids(h: &FakeHost, g: &[((i32, i32), CrafterItem)]) -> Vec<String> {
        g.iter()
            .map(|(_, i)| stacks::id(h, &i.stack).as_str().to_owned())
            .collect()
    }

    fn pass(h: &FakeHost, ticks: u64, stands: bool) {
        for _ in 0..ticks {
            TICKS.set(TICKS.get() + 1);
            sweep_crafter_stacks(h, |_| stands);
        }
    }

    fn kept() -> bool {
        CRAFTER_STACKS.with_borrow(|m| m.contains_key(&AT))
    }

    /// A crafter's stacks are decoded once, as its data comes. As its phase turns to crafting,
    /// the grid it held is kept as its grid before (`groupedItemsBeforeCraft`), until it leaves
    /// crafting.
    #[test]
    fn a_crafters_stacks_are_decoded_once_and_its_grid_kept_as_it_crafts() {
        let h = items_host();
        // Assembling two sticks, then crafting an apple.
        let sticks = shown(2, cells("minecraft:stick", 2));
        crafter_shown(&h, AT, Some(&sticks), None);
        let first = crafter_stacks(&h, AT, &sticks);
        assert!(first.slot.as_ref().is_some_and(|i| !i.large));
        assert_eq!(first.grid.len(), 2);
        assert!(first.before.is_empty());
        let again = crafter_stacks(&h, AT, &shown(2, Tag::List(Vec::new())));
        assert!(std::rc::Rc::ptr_eq(&first, &again));
        drop((first, again));
        let crafting = shown(CRAFTING, cells("minecraft:apple", 1));
        crafter_shown(&h, AT, Some(&crafting), None);
        let s = crafter_stacks(&h, AT, &crafting);
        assert_eq!(ids(&h, &s.grid), ["minecraft:apple"]);
        assert_eq!(ids(&h, &s.before), ["minecraft:stick"; 2]);
        drop(s);
        // Told again while crafting (its countdown), it keeps its grid before.
        crafter_shown(&h, AT, Some(&crafting), None);
        assert_eq!(crafter_stacks(&h, AT, &crafting).before.len(), 2);
        crafter_shown(&h, AT, Some(&shown(0, Tag::List(Vec::new()))), None);
        assert!(crafter_stacks(&h, AT, &crafting).before.is_empty());
        // A crafter first seen crafting (its chunk came) has no grid before, as in Create.
        crafter_shown(&h, [9, 9, 9], Some(&crafting), None);
        assert!(crafter_stacks(&h, [9, 9, 9], &crafting).before.is_empty());
        reset();
    }

    /// The grid that comes with the update is the grid before, not the one the crafter was last
    /// seen with, which lacked what it was handed in between.
    #[test]
    fn a_grid_before_that_is_sent_is_the_one_drawn() {
        let h = items_host();
        let crafting = shown(CRAFTING, cells("minecraft:stick", 1));
        crafter_shown(&h, AT, Some(&shown(1, cells("minecraft:stick", 1))), None);
        crafter_shown(&h, AT, Some(&crafting), Some(&cells("minecraft:apple", 3)));
        crafter_shown(&h, AT, Some(&crafting), None);
        let s = crafter_stacks(&h, AT, &crafting);
        assert_eq!(ids(&h, &s.before), ["minecraft:apple"; 3]);
        reset();
    }

    /// A crafter at work keeps its stacks however long it isn't drawn (one that stands still in
    /// view isn't), so its ingredients are there as it crafts. They go once it is idle or gone
    /// and not drawn for a while.
    #[test]
    fn a_working_crafter_keeps_its_stacks_undrawn_until_it_is_idle_or_gone() {
        let h = items_host();
        let long = 2 * CRAFTER_STACKS_KEPT;
        let accepting = shown(1, cells("minecraft:apple", 2));
        let crafting = shown(CRAFTING, cells("minecraft:stick", 1));
        crafter_shown(&h, AT, Some(&accepting), None);
        pass(&h, long, true);
        crafter_shown(&h, AT, Some(&crafting), None);
        pass(&h, long, true);
        let s = crafter_stacks(&h, AT, &crafting);
        assert_eq!(ids(&h, &s.before), ["minecraft:apple"; 2]);
        drop(s);
        pass(&h, CRAFTER_STACKS_KEPT - 20, false);
        assert!(kept());
        pass(&h, 40, false);
        assert!(!kept(), "broken as it crafted");
        crafter_shown(&h, AT, Some(&shown(0, Tag::List(Vec::new()))), None);
        pass(&h, CRAFTER_STACKS_KEPT - 20, true);
        assert!(kept());
        pass(&h, 40, true);
        assert!(!kept(), "idle");
        reset();
    }

    /// New resources in mid-craft: the stacks stay, to be prepared again when next drawn.
    #[test]
    fn a_crafters_grid_before_outlives_a_resource_reload() {
        let h = items_host();
        let crafting = shown(CRAFTING, cells("minecraft:stick", 1));
        crafter_shown(&h, AT, Some(&crafting), Some(&cells("minecraft:apple", 2)));
        resources_reloaded();
        assert!(CRAFTER_STACKS.with_borrow(|m| m[&AT].stale.get()));
        let s = crafter_stacks(&h, AT, &crafting);
        assert!(!s.stale.get());
        assert_eq!(ids(&h, &s.before), ["minecraft:apple"; 2]);
        reset();
    }

    /// A basin shows no fluid height without fluid, and fills quicker than it holds
    /// (`1 - (1 - level)^2` of its 2000 units, from 2 px up, 12 px tall).
    #[test]
    fn a_basin_fills_as_renderfluids_gives() {
        assert_eq!(fluid_top(0.0), 0.0);
        assert_eq!(fluid_top(1000.0), 0.125 + 0.75 * 0.75);
        assert_eq!(fluid_top(2000.0), 0.875);
        assert_eq!(fluid_top(5000.0), 0.875);
    }

    #[test]
    fn a_deployers_pole_lines_up_with_its_shaft() {
        for (facing, along_first) in [(Dir::North, false), (Dir::East, true), (Dir::Up, true)] {
            assert!(pole_turned(along_first, facing));
            assert!(!pole_turned(!along_first, facing));
        }
    }
}
