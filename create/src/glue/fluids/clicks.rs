//! A player's clicks on Create's fluid blocks (their `useItemOn`): items emptied into and
//! filled from fluid tanks (creative players; anyone on a creative tank) and item drains
//! (`FluidHelper.tryEmptyItemIntoBE`, `tryFillItemFromBE`), copper casing on a pipe
//! (`EncasableBlock.tryEncase`), a smart pipe's filter, and a whistle growing its stack
//! (`WhistleBlock.useItemOn`). The client answers the same click where Create's `useItemOn`
//! returns `SUCCESS` before it changes anything (`predict`), so a bucket the block took is not
//! also used on the world.

use super::super::items;
use super::super::processing::{recipe_forms, recipes};
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::pipes::pipe_sides_of;
use super::{flag, info_at, item_tanks, state_with};
use crate::glue::items::filters;
use crate::glue::kinetics::dir_name;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockClick, BlockPart, BlockState, ClientHost, Flow, Hand, HostSide, InteractionResult,
    ItemAfterVerticalCollisionEvent, ItemStack, ParticleOptions, PlayerRef, ServerHost,
    SoundSource, UseItemOnEvent,
};
use create_engine::drain::Emptying;
use create_engine::filter::Filter;
use create_engine::kinetics::Dir;
use create_engine::tank::{self, Fluid};
use create_engine::{Block, machine_fx};
use std::cell::RefCell;
use std::collections::HashSet;

/// The blocks whose clicks are this module's.
pub(super) const CLICKED: [Block; 8] = [
    Block::FluidTank,
    Block::CreativeFluidTank,
    Block::ItemDrain,
    Block::FluidPipe,
    Block::GlassFluidPipe,
    Block::SmartFluidPipe,
    Block::SteamWhistle,
    Block::SteamWhistleExtension,
];

/// The part on `CLICKED`.
pub(super) struct Clicks;

#[crate::platform::sunrise_part]
impl BlockPart for Clicks {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => use_item_on(host, event.click),
            HostSide::Client(host) => predict(host, event.click),
        }
    }

    /// An item landing on a drain (`ItemDrainBlock.updateEntityAfterFallOn`).
    fn item_after_vertical_collision(
        &self,
        host: HostSide,
        event: &mut ItemAfterVerticalCollisionEvent<'_>,
    ) -> Flow {
        let HostSide::Server(host) = host else {
            return Flow::Continue;
        };
        if event.client {
            return Flow::Continue;
        }
        let Some(mut lv) = ServerLevel::new(host, event.dimension) else {
            return Flow::Continue;
        };
        if info_at(&lv, event.block_pos).map(|(b, _)| b) == Some(Block::ItemDrain) {
            lv.land(event, |lv, pos, _, stack| {
                super::machines::drain_landed(lv, pos, stack);
            });
        }
        Flow::Continue
    }
}

/// `useItemOn` of the fluid block clicked on the server.
pub(in crate::glue) fn use_item_on(
    host: &mut dyn crate::platform::ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(host, click)?;
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let (block, _) = info_at(&lv, click.pos)?;
    let held = click.stack.filter(|s| s.count() > 0).cloned();
    let used = match block {
        Block::FluidTank | Block::CreativeFluidTank => {
            use_tank(&mut lv, click, block, player, held.as_ref()?)
        }
        Block::ItemDrain => use_drain(&mut lv, click.pos, player, click.hand, held.as_ref()),
        Block::FluidPipe | Block::GlassFluidPipe => {
            let held = held.as_ref()?;
            let state = lv.block_state(click.pos)?;
            (encases(block, state) && held.item().name(&*lv.host) == "create:copper_casing")
                .then(|| encase(&mut lv, click.pos, block))
                .is_some()
        }
        Block::SmartFluidPipe => use_smart_pipe(
            &mut lv,
            click.pos,
            player,
            click.hand,
            held.as_ref(),
            click.hit.point,
        ),
        Block::SteamWhistle | Block::SteamWhistleExtension => {
            let held = held.as_ref()?;
            held.item().name(&*lv.host) == "create:steam_whistle"
                && super::plumbing::grow_whistle_at(&mut lv, click.pos, block)
        }
        _ => false,
    };
    used.then_some(InteractionResult::Success)
}

/// What emptying `item` gives (`GenericItemEmptying.emptyItem`): a `create:emptying` recipe's,
/// else a filled bucket's.
pub(crate) fn emptying(item: &str) -> Option<Emptying> {
    let recipes = recipes::with(|r| r.emptying.clone()).unwrap_or_default();
    create_engine::drain::contents(item, &recipes)
}

/// How much of `fluid` filling `item` takes by hand and what it becomes
/// (`GenericItemFilling.getRequiredAmountForItem`, `fillItem`): `create:filling` recipes are the
/// spout's alone (`FillingBySpout`).
pub(crate) fn filling(item: &str, fluid: Fluid) -> Option<(u32, String)> {
    let (need, out) = create_engine::spout::filling(item, fluid, &[])?;
    Some((need, out?.item))
}

/// `GenericItemFilling.fillItem` by hand of one of `held` (`asked` as the recipes look it up) from
/// a tank with `have` of `fluid`: how much that takes, and what the one becomes. `held` itself
/// stays as it is. None when it takes none, or more than there is.
pub(crate) fn filled(
    lv: &mut ServerLevel<'_>,
    asked: &str,
    held: &ItemStack,
    fluid: Fluid,
    have: u32,
) -> Option<(u32, Option<ItemStack>)> {
    if let Some((need, out)) = filling(asked, fluid) {
        return (need <= have).then(|| (need, stack(lv, &out, 1)));
    }
    let need = item_tanks::takes(lv.host, held, fluid, have)?;
    Some((need, item_tanks::fill(lv.host, held, fluid, need)?))
}

/// `GenericItemFilling.canItemBeFilled`: an empty bucket or a glass bottle.
pub(crate) fn can_be_filled(item: &str) -> bool {
    create_engine::spout::fillable(item, &[])
}

/// What emptying one of `held`, item `id`, gives by hand: [`emptying`]'s, else what another mod's
/// item tells itself.
pub(crate) fn emptying_of(
    lv: &mut ServerLevel<'_>,
    id: &str,
    held: &ItemStack,
) -> Option<Emptying> {
    emptying(id).or_else(|| item_tanks::empty(lv.host, held, false))
}

/// Empties one of `held`, which [`emptying_of`] said gives `e`: what is left of it. None when it
/// no longer gives that.
pub(crate) fn emptied(
    lv: &mut ServerLevel<'_>,
    id: &str,
    held: &ItemStack,
    e: &Emptying,
) -> Option<Option<ItemStack>> {
    if emptying(id).is_some() {
        return Some(left_of(lv, e));
    }
    let done = item_tanks::empty(lv.host, held, true)?;
    ((done.fluid, done.amount) == (e.fluid, e.amount)).then(|| left_of(lv, &done))
}

/// What is left of an item emptied by hand, its count and chance rolled
/// (`EmptyingRecipe.rollResults`): None when nothing is.
pub(crate) fn left_of(lv: &mut ServerLevel<'_>, e: &Emptying) -> Option<ItemStack> {
    let (item, count) = e.leftover.as_ref()?.rolled(|| lv.random_float())?;
    stack(lv, &item, count.into())
}

/// A stack of `count` of item `id`.
fn stack(lv: &ServerLevel<'_>, id: &str, count: u32) -> Option<ItemStack> {
    super::machines::stack_of(&*lv.host, id, count)
}

/// `FluidHelper.getEmptySound` / `getFillSound` of `fluid`, played at the tank that gave or took
/// it (`FluidTankBlock.useItemOn`), and its drop when the tank holds another fluid than `before`.
/// A creative tank sounds as it was before the click.
fn exchanged(
    lv: &mut ServerLevel<'_>,
    click: &BlockClick<'_>,
    player: PlayerRef,
    before: Option<Surface>,
    fluid: Fluid,
    fill: bool,
) {
    let pos = click.pos;
    let sound = match (fill, fluid == Fluid::Lava) {
        (true, false) => "minecraft:item.bucket.fill",
        (true, true) => "minecraft:item.bucket.fill_lava",
        (false, false) => "minecraft:item.bucket.empty",
        (false, true) => "minecraft:item.bucket.empty_lava",
    };
    let after = surface(lv.dim, pos);
    let heard = if after.is_some_and(|a| a.creative) {
        before
    } else {
        after
    };
    let a_block = with_world(|w| w.dims[lv.dim].tanks.a_block).unwrap_or(1);
    let pitch = tank::bucket_pitch(heard.map_or(0, |s| s.amount), a_block, lv.random_float());
    let at = pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        sound,
        at,
        SoundSource::Blocks,
        0.5,
        pitch,
        None,
    );
    if let Some(after) = after.filter(|a| before.is_none_or(|b| b.fluid != a.fluid)) {
        splash(lv, click, player, after, fluid);
    }
}

/// A tank as a click sees it.
#[derive(Clone, Copy)]
struct Surface {
    fluid: Option<Fluid>,
    /// How much of it: a creative tank is full.
    amount: u32,
    room: u32,
    height: i32,
    /// The y of its lowest blocks.
    bottom: i32,
    creative: bool,
}

fn surface(dim: usize, pos: [i32; 3]) -> Option<Surface> {
    with_world(|w| {
        let d = &w.dims[dim];
        let a_block = d.tanks.a_block;
        let of = |bottom, m: &tank::Multi, fluid: Option<Fluid>, amount, creative| Surface {
            fluid,
            amount,
            room: m.capacity(a_block),
            height: m.height.into(),
            bottom,
            creative,
        };
        if let Some((c, m)) = w.tank(dim, pos) {
            return Some(of(c[1], &m, m.tank.fluid, m.tank.amount, false));
        }
        let (c, m) = d.creative_tanks.get(pos)?;
        let fluid = d.plumbing.creative_fluid(pos)?;
        let amount = fluid.map_or(0, |_| m.capacity(a_block));
        Some(of(c[1], m, fluid, amount, true))
    })
    .flatten()
}

/// The tank clicked took its first `fluid` or gave its last: a drop of it flies off the surface
/// (Create adds it on the clicking player's client; here those near see it too).
fn splash(
    lv: &mut ServerLevel<'_>,
    click: &BlockClick<'_>,
    player: PlayerRef,
    tank: Surface,
    fluid: Fluid,
) {
    let id = fluid.without_components().id();
    let (Some(keys), Some(at), Some(state)) = (
        crate::glue::processing::air::KEYS.get(),
        player.entity().position(&*lv.host),
        lv.host.block_state_id(id),
    ) else {
        return;
    };
    let full = tank.amount as f32 / tank.room.max(1) as f32;
    let drop = machine_fx::tank_drop(tank.bottom, tank.height, full, click.hit.point, at);
    let options = ParticleOptions::simple(keys.block);
    let _ = lv.level.send_particles(
        &mut *lv.host,
        &options,
        Some(state),
        drop.at,
        drop.motion,
        1.0,
        0,
    );
}

/// `FluidTankBlock.useItemOn`: only creative players, or anyone on a creative tank; an item is
/// emptied into the tank whole, else filled from it; an item that could be either is used up
/// even when neither happened, anything else passes. A survival player's item is swapped for
/// what is left of it (a creative tank keeps the held item, giving a filled one); a creative
/// player's stays. A boiler takes water as supply and gives nothing (`BoilerFluidHandler`).
fn use_tank(
    lv: &mut ServerLevel<'_>,
    click: &BlockClick<'_>,
    block: Block,
    player: PlayerRef,
    held: &ItemStack,
) -> bool {
    let (dim, pos) = (lv.dim, click.pos);
    let creative_tank = block == Block::CreativeFluidTank;
    let creative = items::creative(&*lv.host, player);
    if !creative && !creative_tank {
        return false;
    }
    let id = super::machines::item_name(&*lv.host, held);
    let asked = recipe_forms::asked_of(&*lv.host, held);
    let before = surface(dim, pos);
    // ITEM_TO_TANK.
    let e = emptying_of(lv, &id, held);
    if let Some(e) = &e {
        let took = with_world(|w| {
            if let Some(took) = w.fill_boiler(dim, pos, e.fluid, e.amount) {
                return took == e.amount;
            }
            if creative_tank {
                w.set_creative_fluid(dim, pos, Some(e.fluid));
                return true;
            }
            let Some((_, m)) = w.tank(dim, pos) else {
                return false;
            };
            let mut t = m.tank;
            if t.fill_amount(e.fluid, e.amount, m.capacity(w.dims[dim].tanks.a_block)) != e.amount {
                return false;
            }
            w.set_tank(dim, pos, t);
            true
        })
        .unwrap_or(false);
        if took {
            exchanged(lv, click, player, before, e.fluid, false);
            return true;
        }
    }
    // TANK_TO_ITEM.
    let contents = if creative_tank {
        with_world(|w| w.creative_store(dim, pos))
            .flatten()
            .flatten()
            .map(|f| (f, u32::MAX))
    } else {
        with_world(|w| {
            if w.is_boiler(dim, pos) {
                return None;
            }
            let (_, m) = w.tank(dim, pos)?;
            Some((m.tank.fluid?, m.tank.amount))
        })
        .flatten()
    };
    if let Some((fluid, have)) = contents
        && let Some((need, out)) = filled(lv, &asked, held, fluid, have)
    {
        if creative_tank {
            with_world(|w| w.set_creative_fluid(dim, pos, None));
        } else {
            with_world(|w| w.drain_tank(dim, pos, need));
        }
        if !creative && let Some(out) = out {
            items::give_back(lv.host, player, out);
        }
        exchanged(lv, click, player, before, fluid, true);
        return true;
    }
    // Neither: an item that could hold a fluid is still used up.
    e.is_some() || can_be_filled(&asked) || item_tanks::has_handler(&id)
}

/// `ItemDrainBlock.useItemOn`: a block item passes; an item is emptied into the drain's tank
/// whole when it fits (a survival player's swapped for what is left of it); one that could be
/// emptied is used up all the same; otherwise the drain gives its held stack back.
fn use_drain(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: Hand,
    held: Option<&ItemStack>,
) -> bool {
    let dim = lv.dim;
    let id = held.map(|s| super::machines::item_name(&*lv.host, s));
    if id
        .as_deref()
        .is_some_and(|id| passes_drain(&*lv.host, id) && !item_tanks::has_handler(id))
    {
        return false;
    }
    let asked = held.zip(id.as_deref());
    if let Some((held, id)) = asked
        && let Some(e) = emptying_of(lv, id, held)
    {
        let room = with_world(|w| {
            w.dims[dim].drains.get(&pos).is_some_and(|d| {
                d.fluid.is_none_or(|(f, n)| {
                    f == e.fluid && n + e.amount <= create_engine::drain::CAPACITY
                })
            })
        })
        .unwrap_or(false);
        if !room {
            return true;
        }
        if !items::creative(&*lv.host, player) {
            let Some(left) = emptied(lv, id, held, &e) else {
                return true;
            };
            if held.count() <= 1 {
                if !items::replace_held(lv.host, player, hand, left) {
                    return true;
                }
            } else {
                if !items::shrink_held(lv.host, player, hand, 1) {
                    return true;
                }
                if let Some(left) = left {
                    items::give_back(lv.host, player, left);
                }
            }
        }
        with_world(|w| {
            if let Some(d) = w.dims[dim].drains.get_mut(&pos) {
                d.fluid = Some((e.fluid, d.fluid.map_or(0, |f| f.1) + e.amount));
                w.dims[dim].analog_checks.push(pos);
            }
        });
        return true;
    }
    super::machines::give_back_drained(lv, pos, player);
    true
}

/// Whether copper casing encases the pipe `state`, of `block`. A glass pipe's
/// `AxisPipeBlock.useItemOn` encases any glass pipe, another mod's too. A pipe's
/// `EncasableBlock.tryEncase` encases only the blocks `EncasingRegistry` lists casings for, and
/// Create lists them for its own pipe alone (`AllBlocks.FLUID_PIPE`): another mod's pipe acting
/// as Create's is not encased.
fn encases(block: Block, state: BlockState) -> bool {
    block == Block::GlassFluidPipe || super::super::states::aliased(state).is_none()
}

/// Copper casing on a pipe: it becomes an encased pipe open where it was, the casing kept.
/// `EncasableBlock.tryEncase` plays the encased pipe's place sound (`playEncaseSound`);
/// `AxisPipeBlock.useItemOn` encases a glass pipe along its axis with no sound.
fn encase(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let sides = if block == Block::FluidPipe {
        pipe_sides_of(lv, state)
    } else {
        info_at(lv, pos).and_then(|(_, i)| i.axis).map_or(0, |a| {
            Dir::from_axis(a, true).bit() | Dir::from_axis(a, false).bit()
        })
    };
    let props: Vec<(&str, &str)> = Dir::ALL
        .into_iter()
        .map(|d| (dir_name(d), flag(sides & d.bit() != 0)))
        .collect();
    if let Some(next) = state_with(lv, "create:encased_fluid_pipe", &props) {
        super::pipes::replace_pipe_state(lv, pos, next);
    }
    if block != Block::FluidPipe {
        return;
    }
    let at = pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.copper.place",
        at,
        SoundSource::Blocks,
        1.0,
        0.8,
        None,
    );
}

/// Whether a click at `point` (in the world) on the smart pipe at `pos` lands on its filter's
/// slot (`ValueSettingsInputHandler.onBlockActivated`: `testHit`).
pub(crate) fn on_filter_slot(
    info: &create_engine::parts::StateInfo,
    pos: [i32; 3],
    point: [f64; 3],
) -> bool {
    let (Some(face), Some(facing)) = (info.face, info.facing) else {
        return false;
    };
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    create_engine::fluids::smart_pipe_filter_hit(face, facing, local)
}

/// The smart pipe's filter slot (`FilteringBehaviour.onShortInteract`, `forFluids`): a click
/// on the slot with any item but a wrench or an arm, which change nothing, sets the filter to it
/// (its fluid, if it holds one: none passes nothing), an empty hand clears it; the pipes look again
/// (`onFilterChanged`). A click elsewhere on the pipe, or by a player who may not use value
/// boxes (sneaking), passes.
fn use_smart_pipe(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: Hand,
    held: Option<&ItemStack>,
    point: [f64; 3],
) -> bool {
    if !super::super::interaction::values::may_use_value_box(&*lv.host, player) {
        return false;
    }
    let Some((_, info)) = info_at(lv, pos) else {
        return false;
    };
    // A fake player's click is the slot's wherever it lands.
    if player.is_fake(&*lv.host) != Some(true) && !on_filter_slot(&info, pos, point) {
        return false;
    }
    if held.is_some_and(|s| {
        let id = s.item().name(&*lv.host);
        id == "create:mechanical_arm" || crate::glue::items::is_wrench_id(&id)
    }) {
        return true;
    }
    filters::swap_filter(lv, player, hand, pos, |lv, filter| {
        set_smart_pipe_filter(lv, pos, filter)
    });
    true
}

/// The filter of the smart pipe at `pos`.
pub(crate) fn smart_pipe_filter(dim: usize, pos: [i32; 3]) -> Option<Filter> {
    with_world(|w| w.dims[dim].plumbing.filters.get(&pos).cloned()).flatten()
}

/// `FilteringBehaviour.setFilter` on the smart pipe at `pos`, and the filter it had; the pipes
/// look again (`onFilterChanged`).
pub(crate) fn set_smart_pipe_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    filter: Option<Filter>,
) -> Option<Filter> {
    let dim = lv.dim;
    with_world(|w| {
        let d = &mut w.dims[dim];
        let old = match filter {
            Some(f) => d.plumbing.filters.insert(pos, f),
            None => d.plumbing.filters.remove(&pos),
        };
        d.fluid_transport
            .changed
            .push(create_engine::fluids::runtime::Change::Pipe(pos));
        d.plumbing.filter_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        old
    })
    .flatten()
}

/// The client's side of the clicks above: where the block's `useItemOn` answers `SUCCESS` on the
/// client too, so the held item (a bucket) is not also used on the world.
fn predict(host: &mut dyn ClientHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
    let player = host.player(click.player)?;
    let state = host
        .level(host.dimension())
        .and_then(|l| l.block_state(&*host, click.pos))?;
    let (block, _) = super::super::client_state(&*host, state)?;
    if !CLICKED.contains(&block) {
        return None;
    }
    let id = click
        .stack
        .filter(|s| s.count() > 0)
        .map(|s| s.item().name(&*host));
    let fluid_item = click.stack.is_some_and(|s| client_takes(&*host, s));
    let answers = match block {
        Block::CreativeFluidTank => fluid_item,
        Block::FluidTank => fluid_item && items::creative(&*host, player),
        Block::ItemDrain => !id
            .as_deref()
            .is_some_and(|i| passes_drain(&*host, i) && !client_holds(i)),
        Block::FluidPipe | Block::GlassFluidPipe => {
            encases(block, state) && id.as_deref() == Some("create:copper_casing")
        }
        Block::SteamWhistle | Block::SteamWhistleExtension => {
            id.as_deref() == Some("create:steam_whistle")
        }
        _ => false,
    };
    answers.then_some(InteractionResult::Success)
}

/// The channel that tells clients which items a `create:emptying` recipe empties and, after
/// [`HOLDER`], which have a fluid handler: their ids, a line each.
pub(super) const EMPTIED: &str = "create:emptied_items";

const HOLDER: char = '*';

thread_local! {
    /// The levels whose players know the recipes last read.
    static TOLD: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
    /// The client's copy of [`EMPTIED`].
    static CLIENT_EMPTIED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// The recipes were read again, or the world closed.
pub(super) fn forget_told() {
    TOLD.with_borrow_mut(HashSet::clear);
}

/// Tells the level's players of the recipes read since its last tick.
pub(super) fn tell_level(lv: &mut ServerLevel<'_>) {
    if TOLD.with_borrow_mut(|t| t.insert(lv.dim)) {
        let players = lv.players();
        tell(lv.host, &players);
    }
}

pub(super) fn tell(host: &mut dyn ServerHost, players: &[PlayerRef]) {
    let items = recipes::with(|r| {
        let mut items: Vec<&str> = r.emptying.iter().map(|(item, _)| item.as_str()).collect();
        items.sort_unstable();
        items.dedup();
        items.join("\n")
    });
    let mut items = items.unwrap_or_default();
    for id in item_tanks::holders() {
        items.push('\n');
        items.push(HOLDER);
        items.push_str(&id);
    }
    crate::glue::net::send_latest_to_players(host, players, EMPTIED, &[], items.as_bytes());
}

pub(super) fn from_server(data: &[u8]) {
    let items = String::from_utf8_lossy(data)
        .lines()
        .map(str::to_owned)
        .collect();
    CLIENT_EMPTIED.set(items);
}

/// The client left the world.
pub(super) fn client_reset() {
    CLIENT_EMPTIED.take();
}

/// Whether this client knows `stack` to give or take a fluid (`GenericItemEmptying
/// .canItemBeEmptied`, `GenericItemFilling.canItemBeFilled`).
pub(crate) fn client_takes(host: &dyn crate::platform::Host, stack: &ItemStack) -> bool {
    let id = super::machines::item_name(host, stack);
    create_engine::drain::contents(&id, &[]).is_some()
        || CLIENT_EMPTIED.with_borrow(|e| e.contains(&stack.item().name(host)))
        || client_holds(&stack.item().name(host))
        || can_be_filled(&recipe_forms::asked_of(host, stack))
}

/// Whether this client knows item `id` to have a fluid handler.
fn client_holds(id: &str) -> bool {
    CLIENT_EMPTIED.with_borrow(|e| e.iter().any(|known| known.strip_prefix(HOLDER) == Some(id)))
}

/// Whether item `id` passes an item drain: a block's that is no fluid container itself, whatever
/// the recipes say.
fn passes_drain(host: &dyn crate::platform::Host, id: &str) -> bool {
    is_block_item(host, id) && create_engine::drain::contents(id, &[]).is_none()
}

/// Whether item `id` places a block (`instanceof BlockItem`).
fn is_block_item(host: &dyn crate::platform::Host, id: &str) -> bool {
    crate::platform::Identifier::parse(id)
        .ok()
        .and_then(|i| host.item_key(&i))
        .is_some_and(|k| host.item_block(k).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::states::tests::{ENCASED_PIPE, PIPE, every_state};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    /// #1213: an item drain empties another mod's bucket whose fluid nobody has met yet.
    #[test]
    fn a_drain_knows_every_bucket_once_the_data_is_loaded() {
        use crate::glue::fluids::handler;
        const BUCKET: &str = "drainprobe:oil_bucket";
        isolated_assembly(
            "glue::fluids::clicks::tests::a_drain_knows_every_bucket_once_the_data_is_loaded",
            || {
                let (mut s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &[BUCKET, "minecraft:stick"],
                    |_| {},
                );
                s.fake.registries.fluid_bucket("drainprobe:oil", BUCKET);
                s.resolve_fluids(&["drainprobe:oil"]);
                assert_eq!(emptying(BUCKET), None);
                handler::relearn();
                handler::learn_others(&s);
                let e = emptying(BUCKET).unwrap();
                assert_eq!((e.fluid.id(), e.amount), ("drainprobe:oil", 1000));
                assert_eq!(emptying("minecraft:stick"), None);
            },
        );
    }

    /// The client answers for an item only a `create:emptying` recipe empties once the server told
    /// it, so the same click does not also throw or drink it.
    #[test]
    fn a_client_knows_what_the_recipes_empty() {
        let (mut s, _) = TestServer::with_extra_states_and_items(
            &[],
            &[
                "minecraft:egg",
                "minecraft:water_bucket",
                "minecraft:cod_bucket",
            ],
            |_| {},
        );
        s.join(1);
        let takes = |s: &TestServer, id| client_takes(s, &s.stack(id, 1));
        assert!(takes(&s, "minecraft:water_bucket"));
        assert!(!takes(&s, "minecraft:cod_bucket"));
        assert!(!takes(&s, "minecraft:egg"));
        recipes::install_emptying(&[("minecraft:egg", Fluid::Water)]);
        s.sent.clear();
        let player = crate::glue::player_of(&s, 1).unwrap();
        tell(&mut s, &[player]);
        let told = std::mem::take(&mut s.sent);
        let (_, channel, data) = told.first().expect("a message");
        assert_eq!(channel, EMPTIED);
        from_server(data);
        assert!(takes(&s, "minecraft:egg"));
        client_reset();
        assert!(!takes(&s, "minecraft:egg"));
        recipes::install_emptying(&[]);
    }

    /// `ItemDrainBlock.useItemOn` passes a block's item first, whatever empties it.
    #[test]
    fn a_drain_passes_a_block_with_a_recipe() {
        let (mut s, _) = TestServer::with_extra_states_and_items(
            &[("minecraft:stone", 0)],
            &["minecraft:stone", "minecraft:egg", "minecraft:water_bucket"],
            |_| {},
        );
        let stone = s.stack("minecraft:stone", 1).item();
        s.block_items
            .push((s.state("minecraft:stone").block(), stone));
        recipes::install_emptying(&[("minecraft:stone", Fluid::Water)]);
        assert!(passes_drain(&s, "minecraft:stone"));
        assert!(!passes_drain(&s, "minecraft:egg"));
        assert!(!passes_drain(&s, "minecraft:water_bucket"));
        recipes::install_emptying(&[]);
    }

    /// A glass pipe's properties.
    const GLASS: crate::glue::states::tests::Props = &[
        ("alt", &["false", "true"]),
        ("axis", &["x", "y", "z"]),
        ("waterlogged", &["false", "true"]),
    ];

    fn copper_pipes(r: &mut dyn crate::platform::Registrar) {
        use crate::glue::states::add_alias;
        assert_eq!(add_alias(r, "mymod:copper_pipe", Block::FluidPipe), Ok(()));
        assert_eq!(
            add_alias(r, "mymod:copper_glass_pipe", Block::GlassFluidPipe),
            Ok(())
        );
    }

    /// Copper casing on a pipe (`FluidPipeBlock.useItemOn`, `EncasableBlock.tryEncase`) encases
    /// Create's own alone: `EncasingRegistry` lists casings for `AllBlocks.FLUID_PIPE`, not for
    /// another mod's pipe acting as it, which takes no click. On a glass pipe
    /// (`AxisPipeBlock.useItemOn`), any glass pipe, another mod's too, becomes Create's encased
    /// pipe open along its axis, with no sound.
    #[test]
    fn copper_casing_encases_create_s_pipe_and_any_glass_pipe_but_not_another_mod_s_pipe() {
        const PLAYER: u128 = 0xA11CE;
        const CASING: &str = "create:copper_casing";
        const STRAIGHT: &str =
            "[down=true,east=false,north=false,south=false,up=true,waterlogged=false,west=false]";
        const ALONG_Y: &str = "[alt=false,axis=y,waterlogged=false]";
        const ENCASED_Y: &str = "create:encased_fluid_pipe[down=true,east=false,north=false,south=false,up=true,west=false]";
        isolated_assembly(
            "glue::fluids::clicks::tests::copper_casing_encases_create_s_pipe_and_any_glass_pipe_but_not_another_mod_s_pipe",
            || {
                let mut extra = every_state("create:fluid_pipe", PIPE, &[]);
                extra.extend(every_state("mymod:copper_pipe", PIPE, &[]));
                extra.extend(every_state("create:encased_fluid_pipe", ENCASED_PIPE, &[]));
                extra.extend(every_state("create:glass_fluid_pipe", GLASS, &[]));
                extra.extend(every_state("mymod:copper_glass_pipe", GLASS, &[]));
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&extra, &[CASING], copper_pipes);
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let casing = s.stack(CASING, 1);
                    let flags = crate::glue::server::update_all();
                    let uses: &[crate::glue::trains::test_server::BlockUse] =
                        &[|host, _, click| use_item_on(host, click)];
                    for (n, (pipe, encased, sound)) in [
                        (format!("create:fluid_pipe{STRAIGHT}"), true, true),
                        (format!("mymod:copper_pipe{STRAIGHT}"), false, false),
                        (format!("create:glass_fluid_pipe{ALONG_Y}"), true, false),
                        (format!("mymod:copper_glass_pipe{ALONG_Y}"), true, false),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let pos = [n as i32 * 2, 64, 0];
                        let placed = s.state(&pipe);
                        assert!(s.level().set_state(pos, placed, flags));
                        s.sounds.clear();
                        let point = [f64::from(pos[0]) + 0.5, 64.5, 0.0];
                        let result = s.click(PLAYER, Some(&casing), (pos, Dir::North, point), uses);
                        assert_eq!(result.consumes_action(), encased, "{pipe}");
                        let now = if encased { s.state(ENCASED_Y) } else { placed };
                        assert_eq!(s.blocks[&pos], now, "{pipe}");
                        let played = s.sounds.iter().any(|n| n == "minecraft:block.copper.place");
                        assert_eq!(played, sound, "{pipe}");
                        // The casing is kept.
                        assert_eq!(s.carried(PLAYER), [(CASING.to_owned(), 1)], "{pipe}");
                    }
                });
            },
        );
    }

    /// A creative tank with an engine on it is a boiler (`FluidTankBlockEntity
    /// .handlerForCapability`): clicks and pumps meet `BoilerFluidHandler`, its data is saved with
    /// it and shown, and another mod reads it.
    #[test]
    fn a_creative_tank_that_is_a_boiler_takes_water_and_keeps_its_fluid() {
        use super::super::{BOILER, Tanks, fluid_handler_tanks, pipes, plumbing, saved};
        use crate::api::boiler::boiler;
        use crate::glue::subsystem::Subsystem as _;
        use crate::platform::{Compound, Tag};
        const PLAYER: u128 = 0xA11CE;
        const TANK: &str = "create:creative_fluid_tank[bottom=true,shape=window,top=true]";
        const ENGINE: &str = "create:steam_engine[face=wall,facing=south,waterlogged=false]";
        const ITEMS: [&str; 3] = [
            "minecraft:water_bucket",
            "minecraft:lava_bucket",
            "minecraft:bucket",
        ];
        isolated_assembly(
            "glue::fluids::clicks::tests::a_creative_tank_that_is_a_boiler_takes_water_and_keeps_its_fluid",
            || {
                let (mut s, world) = TestServer::with_create(&[(TANK, 0), (ENGINE, 0)], &ITEMS);
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let (pos, engine) = ([0, 64, 0], [0, 64, 1]);
                    let flags = crate::glue::server::update_all();
                    let tank = s.state(TANK);
                    assert!(s.level().set_state(pos, tank, flags));
                    s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                    s.entity_data.insert(pos, Compound::new());
                    let level = s.level().level;
                    crate::glue::world::note_level(level, 0);
                    let uses: &[crate::glue::trains::test_server::BlockUse] =
                        &[|host, _, click| use_item_on(host, click)];
                    let point = [0.5, 64.5, 0.0];
                    let click = |s: &mut TestServer, item: &str| {
                        let held = s.stack(item, 1);
                        let used = s.click(PLAYER, Some(&held), (pos, Dir::North, point), uses);
                        assert!(used.consumes_action(), "{item}");
                    };
                    let gives = |s: &mut TestServer| plumbing::source(&mut s.level(), pos, 5, None);
                    let takes = |s: &mut TestServer| {
                        let lv = &mut s.level();
                        let simulated = plumbing::simulate_sink(lv, pos, Fluid::Lava, 5);
                        assert_eq!(plumbing::sink(lv, pos, Fluid::Lava, 5), simulated);
                        simulated
                    };
                    click(&mut s, ITEMS[1]);
                    assert_eq!(gives(&mut s), Some(Some((Fluid::Lava, 5))));
                    assert_eq!(takes(&mut s), Some(5));
                    assert!(!boiler(level, pos).unwrap().is_active());

                    let state = s.state(ENGINE);
                    assert!(s.level().set_state(engine, state, flags));
                    pipes::tick_boilers(&mut s.level());
                    let b = boiler(level, pos).unwrap();
                    assert_eq!((b.controller, b.size, b.engines), (pos, 1, 1));
                    assert_eq!(b.water_supply, 200.0);
                    // Its own fluid neither comes out nor changes; water is its supply.
                    assert_eq!((gives(&mut s), takes(&mut s)), (None, None));
                    let gathered =
                        || with_world(|w| w.dims[0].boilers[&pos].data.gathered_supply).unwrap();
                    for (item, supply) in ITEMS.into_iter().zip([1000, 1000, 1000]) {
                        click(&mut s, item);
                        assert_eq!(gathered(), supply, "{item}");
                    }
                    let held = with_world(|w| w.creative_tank(0, pos).unwrap().1.tank.fluid);
                    assert_eq!(held, Some(Some(Fluid::Lava)));
                    let seen = fluid_handler_tanks(&s.level(), pos).unwrap();
                    assert!(seen.len() == 1 && !seen[0].drains);
                    Tanks.level_tick(&mut s.level());
                    let Some(Tag::IntArray(shown)) = s.entity_data[&pos].get(&BOILER.into()) else {
                        panic!("no boiler shown");
                    };
                    assert_eq!(shown[2..5], [200.0f32.to_bits() as i32, 1, 0]);

                    let mut lv = s.level();
                    let mut out = Default::default();
                    saved::save(&lv, [0, 0], &mut out);
                    let kept = &out[&pos];
                    assert!(saved::saved_keys(Block::CreativeFluidTank).contains(&"BoilerState"));
                    with_world(|w| w.dims[0].boilers.get_mut(&pos).unwrap().data.clear());
                    saved::load(&mut lv, pos, Block::CreativeFluidTank, kept);
                    assert_eq!(boiler(level, pos).unwrap().water_supply, 200.0);

                    // Its engine gone, it gives its fluid again.
                    let air = s.state("minecraft:air");
                    assert!(s.level().set_state(engine, air, flags));
                    pipes::tick_boilers(&mut s.level());
                    assert_eq!(gives(&mut s), Some(Some((Fluid::Lava, 5))));
                    assert_eq!(takes(&mut s), Some(5));
                });
            },
        );
    }

    /// A smart pipe keeps the whole filter through its save, and an older version's, which
    /// named its item.
    #[test]
    fn a_smart_pipe_s_filter_is_saved_whole_and_read_from_older_saves() {
        use super::super::saved;
        use crate::platform::{Compound, Tag};
        isolated_assembly(
            "glue::fluids::clicks::tests::a_smart_pipe_s_filter_is_saved_whole_and_read_from_older_saves",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[],
                    &["create:filter", "minecraft:potion"],
                    |_| {},
                );
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    let mut deny = s.stack("create:filter", 1);
                    items::set_custom(
                        &mut deny,
                        &[(create_engine::filter::BLACKLIST_KEY, Some(Tag::Byte(1)))],
                    );
                    let filter = filters::filter_of(&s, &deny);
                    let mut lv = s.level();
                    assert!(set_smart_pipe_filter(&mut lv, pos, Some(filter.clone())).is_none());
                    let mut out = Default::default();
                    saved::save(&lv, [0, 0], &mut out);
                    let old = set_smart_pipe_filter(&mut lv, pos, None);
                    assert_eq!(old, Some(filter.clone()));
                    saved::load(&mut lv, pos, Block::SmartFluidPipe, &out[&pos]);
                    let read = smart_pipe_filter(0, pos).unwrap();
                    assert_eq!(read, filter);
                    let stack = filters::filter_stack(&*lv.host, &read).unwrap();
                    assert!(stack.is_stackable_with(&deny));

                    let item = Tag::String("minecraft:potion|minecraft:swiftness".into());
                    let older = Compound::from([("Item".into(), item)]);
                    let older = Compound::from([("SmartPipe".into(), Tag::Compound(older))]);
                    saved::load(&mut lv, pos, Block::SmartFluidPipe, &older);
                    let swiftness =
                        create_engine::tank::potion_fluid("minecraft:potion|minecraft:swiftness");
                    let read = smart_pipe_filter(0, pos);
                    assert!(filters::passes_fluid(
                        &*lv.host,
                        read.as_ref(),
                        swiftness.unwrap()
                    ));
                    assert!(!filters::passes_fluid(
                        &*lv.host,
                        read.as_ref(),
                        Fluid::Water
                    ));
                });
            },
        );
    }

    /// A filter whose item is too long for one string is saved, read, taken by a moving structure
    /// and put back whole; a structure an older version took gives its item too.
    #[test]
    fn a_smart_pipe_s_filter_of_any_size_is_saved_and_carried_whole() {
        use super::super::{carried, saved};
        use crate::platform::{Compound, Tag};
        isolated_assembly(
            "glue::fluids::clicks::tests::a_smart_pipe_s_filter_of_any_size_is_saved_and_carried_whole",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[],
                    &["create:filter", "minecraft:written_book"],
                    |_| {},
                );
                let book = s.long_book();
                let list = s.filter_of_items(std::slice::from_ref(&book));
                crate::glue::world::with_test_world(world, || {
                    let (pos, pipe) = ([0, 64, 0], Block::SmartFluidPipe);
                    let mut lv = s.level();
                    for stack in [book, list] {
                        let whole = |lv: &ServerLevel<'_>| {
                            let f = smart_pipe_filter(0, pos).unwrap();
                            let item = filters::filter_stack(&*lv.host, &f).unwrap();
                            assert!(item.is_stackable_with(&stack));
                        };
                        let written = |c: &Compound| {
                            let bytes = Tag::Compound(c.clone()).to_network_bytes().unwrap();
                            assert!(bytes.len() > 65_535);
                        };
                        let filter = filters::filter_of(&*lv.host, &stack);
                        set_smart_pipe_filter(&mut lv, pos, Some(filter));
                        let mut out = Default::default();
                        saved::save(&lv, [0, 0], &mut out);
                        written(&out[&pos]);
                        set_smart_pipe_filter(&mut lv, pos, None);
                        saved::load(&mut lv, pos, pipe, &out[&pos]);
                        whole(&lv);

                        let mut taken = Compound::new();
                        carried::carry_out(&lv, pos, pipe, &mut taken);
                        written(&taken);
                        assert!(smart_pipe_filter(0, pos).is_none());
                        carried::carry_in(&lv, pos, pipe, &taken);
                        whole(&lv);
                    }
                    let older = vec![Tag::String("minecraft:coal".into()), Tag::Int(-1)];
                    let older = Compound::from([("PipeFilter".into(), Tag::List(older))]);
                    carried::carry_in(&lv, pos, pipe, &older);
                    assert_eq!(smart_pipe_filter(0, pos), Some("minecraft:coal".into()));
                });
            },
        );
    }

    /// `FilteringBehaviour.onShortInteract` in survival: a filter item leaves the hand, and comes
    /// back when another item takes its place.
    #[test]
    fn a_click_gives_back_the_filter_the_smart_pipe_had() {
        use crate::glue::owned::OwnedInventory as _;
        const PIPE: &str = "create:smart_fluid_pipe[face=floor,facing=north,waterlogged=false]";
        const PLAYER: u128 = 0xA11CE;
        isolated_assembly(
            "glue::fluids::clicks::tests::a_click_gives_back_the_filter_the_smart_pipe_had",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(PIPE, 0)],
                    &["create:filter", "minecraft:coal"],
                    |_| {},
                );
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    let pipe = s.state(PIPE);
                    let flags = crate::glue::server::update_all();
                    assert!(s.level().set_state(pos, pipe, flags));
                    s.join(PLAYER);
                    s.set_game_mode(PLAYER, crate::platform::GameMode::Survival);
                    let floor = create_engine::steam::Face::Floor;
                    let slot = create_engine::fluids::smart_pipe_filter_slot(floor, Dir::North).0;
                    let at = [0, 1, 2].map(|i| f64::from(pos[i]) + slot[i]);
                    let coal = s.stack("minecraft:coal", 1);
                    let list = s.filter_of_items(std::slice::from_ref(&coal));
                    let mut click = |stack: &ItemStack| {
                        s.act(PLAYER, Some(stack));
                        let mut lv = s.level();
                        let player = lv.host.players().acting_player().unwrap();
                        assert!(use_smart_pipe(
                            &mut lv,
                            pos,
                            player,
                            Hand::Main,
                            Some(stack),
                            at
                        ));
                        s.carried(PLAYER)
                    };
                    assert_eq!(click(&list), []);
                    let has = [
                        ("minecraft:coal".to_owned(), 1),
                        ("create:filter".into(), 1),
                    ];
                    assert_eq!(click(&coal), has);
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    let slots = player.inventory_slots(&s).unwrap();
                    assert!(slots.iter().any(|(_, i)| i.is_stackable_with(&list)));
                });
            },
        );
    }

    /// `ValueSettingsInputHandler`: a fake player's click off the slot sets the filter, a real
    /// one's doesn't.
    #[test]
    fn a_fake_player_s_click_anywhere_on_a_smart_pipe_sets_its_filter() {
        const PIPE: &str = "create:smart_fluid_pipe[face=floor,facing=north,waterlogged=false]";
        const PLAYER: u128 = 0xA11CE;
        const FAKE: u128 = create_engine::deployer::FAKE_UUID;
        isolated_assembly(
            "glue::fluids::clicks::tests::a_fake_player_s_click_anywhere_on_a_smart_pipe_sets_its_filter",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(PIPE, 0)], |_| {});
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    let pipe = s.state(PIPE);
                    let flags = crate::glue::server::update_all();
                    assert!(s.level().set_state(pos, pipe, flags));
                    s.join(PLAYER);
                    let lv = s.level();
                    lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
                    let coal = s.stack("minecraft:coal", 1);
                    for (uuid, sets) in [(PLAYER, false), (FAKE, true)] {
                        s.act(uuid, Some(&coal));
                        let mut lv = s.level();
                        let player = lv.host.players().acting_player().unwrap();
                        let low = [0.5, 64.0, 0.5];
                        assert_eq!(
                            use_smart_pipe(&mut lv, pos, player, Hand::Main, Some(&coal), low),
                            sets
                        );
                        let set = with_world(|w| w.dims[0].plumbing.filters.contains_key(&pos));
                        assert_eq!(set, Some(sets));
                    }
                });
            },
        );
    }
}
