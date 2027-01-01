//! Create's fluids in the game: pipes and pumps, tanks and boilers, valves, smart, glass and
//! encased pipes, hose pulleys, creative fluid tanks, steam whistles, spouts and item drains.
//! The rules are `create_engine::{fluids, tank, steam, hose, whistle, plumbing, spout, drain}`.
//!
//! What clients draw and the goggles read comes in each block entity's data (`synced_keys`): a
//! tank controller's (or a creative tank's, spout's or drain's) contents under `Tank`, a boiler's
//! state, a hose pulley's hose, a pipe's rims, a drain's stack, what drives a powered shaft and a
//! spout's cycle; a valve's pointer follows the valve's own state and speed on the client.
//!
//! Potions and builder's tea are fluids too (`tank::Fluid::Potion`, `Tea`), registered as
//! tank-only fluids (`create:potion`, `create:tea`; `AllFluids.POTION`, `TEA`): drains, tanks and
//! basins take potions as their potion fluid (a regular water bottle as water), spouts fill
//! bottles with it; the engine names a potion item with its contents (`tank::potion_item`). A
//! potion fluid carries its whole `potion_contents` (custom effects, colour and name:
//! `create_engine::potion::Contents`) and its bottle, so potions of other contents never mix; the
//! int arrays fluids are saved and sent in number a potion by its place in a list of keys kept
//! beside them (`tank::Codes`, `fluid_keys`).
//!
//! Creative fluid tanks join into tanks as fluid tanks do (`creative_tanks` in the engine's
//! world), each block giving the tank's fluid (`plumbing.creative`). Steam engines hiss and puff
//! at each stroke (`engine`'s client tick), and boiler gauges swing to their level (`client`).
//! An engine turns its shaft clockwise or counter-clockwise as its value box says
//! (`movementDirection`, kept as a contraption block's option; `interaction::values`), the box
//! inactive and the direction turned round to match while another source turns the shaft.
//!
//! A pump's flows grow through its pipes connection by connection and recede from the source
//! (`flows`): glass pipes draw them, pipes splash, drip and pour them on their clients. Flows of
//! two fluids meeting in a pipe break it into cobblestone, limestone or scoria
//! (`handlePipeFlowCollision`). Each open end keeps its own tank (`OpenEndedPipe`, saved with
//! its column): a bucket's worth of a fluid with a block becomes a source (water in a
//! waterloggable block waterlogs it, and boils away where water evaporates), one without (milk,
//! tea, potions) is taken a drop at a time, and each gives what is in front its effect (milk
//! clears every effect, as vanilla's milk bucket does: its `minecraft:consumable` component's
//! `clear_all_effects` in the game's 26.3 item data; a potion its contents' custom
//! effects too: `open_end`). Open ends draw from sources, waterlogged blocks, full cauldrons and
//! beehives. Smart observers and threshold switches read the tanks of every fluid handler
//! (`fluid_handler_tanks`) and an observer the flows in a pipe (`pipe_inflows`).
//!
//! Tanks, creative tanks, basins, spouts, item drains and hose pulleys answer `FLUIDS`
//! (`handler`), their contents journaled in the host's transactions. Pumps reach other blocks'
//! `FLUIDS` handlers too (`reach`): another mod's tank. A cauldron has no block entity, so it is
//! an open end to them, which draws a full one and fills none (`VanillaFluidTargets`).

mod carried;
pub(crate) use carried::creative_fluid as carried_creative;
pub(crate) mod clicks;
pub(crate) mod client;
mod drawn;
pub(crate) mod engine;
pub(crate) use engine::engine_sourced;
mod connections;
mod flows;
mod glow;
mod goggles;
pub(crate) mod handler;
pub(crate) mod heaters;
pub(crate) mod item_tanks;
mod lava;
pub(crate) mod machines;
mod open_end;
pub(crate) use flows::fluid_crumb;
pub(crate) use open_end::drink_potion;
pub(crate) mod pipes;
mod place;
pub(crate) mod plumbing;
mod reach;
pub(crate) mod rims;
pub(crate) mod saved;
mod spouted;
pub(crate) mod spouting;

use super::server::ServerLevel;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::glue::logistics::names;
use crate::platform::{
    BlockState, BlockUpdateFlags, ClientHost, Compound, HostBlockStates, PlayerRef, Registrar,
    RegistrationContext, ServerHost, StateConstraint, Tag,
};
use create_engine::Block;
use create_engine::parts::StateInfo;
use create_engine::tank::{Codes, Fluid, MAX_HEIGHT, MAX_WIDTH, Multi, Tank};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub use client::animated;
#[cfg(test)]
pub(crate) use machines::drop_drained;
#[cfg(test)]
pub(crate) use machines::tick_drain;
pub(crate) use machines::{insert_into_drain_sim, taken_singly};

/// Whether emptying `item` gives water (`GenericItemEmptying.emptyItem(..).getFluid()`): a
/// water bucket, a water bottle.
pub(crate) fn empties_water(item: &str) -> bool {
    clicks::emptying(item).is_some_and(|e| e.fluid == Fluid::Water)
}

/// Whether `block` has a pipe behaviour (`FluidTransportBehaviour`).
pub(crate) fn is_pipe(block: Block) -> bool {
    matches!(
        block,
        Block::FluidPipe
            | Block::EncasedFluidPipe
            | Block::GlassFluidPipe
            | Block::SmartFluidPipe
            | Block::FluidValve
            | Block::MechanicalPump
    )
}

/// Whether Create's `block` is a fluid handler ([`fluid_handler_tanks`]).
pub(crate) fn holds_fluids(block: Block) -> bool {
    matches!(
        block,
        Block::FluidTank
            | Block::CreativeFluidTank
            | Block::Basin
            | Block::Spout
            | Block::ItemDrain
            | Block::HosePulley
            | Block::PortableFluidInterface
    )
}

/// What a smart observer looking at the pipe-like block at `pos` sees of its flows
/// (`FluidTransportBehaviour.getFlow`: each side's inbound, complete flow); None for a block
/// with no pipe behaviour (pipes, encased, glass and smart pipes, valves and pumps have one).
pub(crate) fn pipe_inflows(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Vec<Fluid>> {
    if !is_pipe(info_at(lv, pos)?.0) {
        return None;
    }
    let flows = flows::provided(lv.dim, pos, lv.game_time());
    Some(flows.into_iter().map(|(_, f)| f).collect())
}

/// The tanks of the fluid handler of Create's block at `pos` as a smart observer or threshold
/// switch reads them (`IFluidHandler.getTanks`); None for a block with none. A tank (its whole
/// multiblock) or a boiler (`BoilerFluidHandler`: one empty tank of `BOILER_CAPACITY` that
/// gives nothing), a creative tank (always full), a basin's outputs then inputs
/// (`CombinedTankWrapper`), a spout's, drain's and hose pulley's tank, a portable fluid
/// interface's contraption's tanks.
pub(crate) fn fluid_handler_tanks(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Vec<create_engine::observe::TankSlot>> {
    use create_engine::observe::TankSlot;
    let dim = lv.dim;
    match info_at(lv, pos)?.0 {
        Block::FluidTank
        | Block::CreativeFluidTank
        | Block::Basin
        | Block::Spout
        | Block::ItemDrain => with_world(|w| {
            let reached = w.reach_fluids(dim, pos)?;
            // A boiler's tank gives nothing.
            let drains = !matches!(reached, create_engine::fluid_handler::Reached::Boiler(_));
            let tanks = reached
                .tanks()
                .into_iter()
                .map(|(held, capacity)| TankSlot {
                    drains,
                    ..TankSlot::of(held, capacity)
                });
            Some(tanks.collect())
        })
        .flatten(),
        Block::HosePulley => with_world(|w| {
            let tank = w.dims[dim].plumbing.hoses.get(&pos).map(|h| h.tank);
            let fluid = tank.and_then(|t| t.fluid.map(|f| (f, t.amount)));
            vec![TankSlot::of(fluid, create_engine::hose::CAPACITY)]
        }),
        Block::PortableFluidInterface => crate::glue::contraptions::actors::pfi_tanks(lv, pos),
        _ => None,
    }
}

/// The key of a tank's contents in its block entity's data: fluid (255: none), amount, width,
/// height, window; empty for a tank block that is no controller. A potion's number names its
/// key in the list beside it (`fluid_keys`).
pub const TANK: &str = "Tank";
/// The keys of the fluids `TANK` numbers (`fluid_keys`).
pub const TANK_FLUIDS: &str = "Tank_fluids";

/// Where the keys of the fluids an int array numbers (`tank::Codes`, a potion with its whole
/// contents) are kept beside it: the array's key and `_fluids`.
fn keys_key(array: &str) -> String {
    format!("{array}_fluids")
}

/// Puts the keys `codes` gave numbers beside array `array` in `data` (nothing when none).
pub(crate) fn put_fluid_keys(data: &mut Compound, array: &str, codes: Codes) {
    if codes.keys.is_empty() {
        return;
    }
    data.insert(keys_key(array).as_str().into(), saved_keys(&codes));
}

/// The keys of `codes` as they are saved.
fn saved_keys(codes: &Codes) -> Tag {
    Tag::List(codes.keys.iter().map(|k| names::saved_fluid(k)).collect())
}

/// The keys of `codes` as clients are sent them.
pub(crate) fn shown_keys(codes: &Codes) -> Tag {
    let shown = |k: &String| Tag::String(names::shown_fluid(k).as_ref().into());
    Tag::List(codes.keys.iter().map(shown).collect())
}

/// The keys [`saved_keys`] or [`shown_keys`] wrote.
fn keys_in(list: Option<&Tag>) -> Vec<String> {
    match list {
        Some(Tag::List(l)) => l
            .iter()
            .map(|k| names::read_fluid(Some(k)).unwrap_or_default())
            .collect(),
        _ => Vec::new(),
    }
}

/// The fluid keys kept beside array `array` in `data`.
pub(crate) fn fluid_keys(data: &Compound, array: &str) -> Vec<String> {
    keys_in(data.get(&keys_key(array).as_str().into()))
}

/// The key of a hose pulley's hose: offset, blocks a tick it moves, the game time it was at.
pub const HOSE: &str = "Hose";

pub(in crate::glue) use saved::led_tank;

pub struct Fluids;

impl Subsystem for Fluids {
    fn draws_itself(&self, _block: Block, part: &create_engine::client::Draw) -> bool {
        matches!(part.model, create_engine::client::Model::HoseCoil(_))
    }

    fn tags_updated(&self, _cx: &dyn crate::platform::ReloadContext) {
        handler::relearn();
        clicks::forget_told();
    }

    /// The steam engines' and whistles' jets (`engine::render_jets`).
    fn submit_custom_geometry(
        &self,
        _host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        engine::render_jets(event);
    }

    fn forget_carried(&self, positions: &[[i32; 3]]) {
        client::forget_drawn(positions);
    }

    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: create_engine::Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        client::draw_carried(host, block, event)
    }

    fn passing_keys(&self) -> &'static [&'static str] {
        &[plumbing::WHISTLE]
    }

    fn carry_begin(
        &self,
        lv: &mut ServerLevel<'_>,
        positions: &std::collections::HashSet<[i32; 3]>,
    ) {
        rims::carry_begin(lv, positions);
    }

    fn models_baked(&self, host: &mut dyn crate::platform::ClientHost) {
        client::models_baked(&*host);
        flows::models_baked(&*host);
    }

    /// The fluids' sprites in one model, what runs in a glass pipe, and milk's box.
    fn standalone_models(&self, models: &mut Vec<String>) {
        models.push("create:block/fluid_sprites".to_owned());
        models.extend(flows::MODELS.map(str::to_owned));
    }

    fn carry_out(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        out: &mut Compound,
    ) {
        carried::carry_out(lv, pos, block, out);
    }

    fn carry_saved(
        &self,
        host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        carried::carry_saved(host, block, own, out);
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        carried::carry_in(lv, pos, block, data);
    }

    fn carry_drops(
        &self,
        lv: &ServerLevel<'_>,
        data: &Compound,
    ) -> Vec<crate::platform::ItemStack> {
        carried::carry_drops(lv, data)
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        // Builder's tea and the potion exist only in tanks (`VirtualFluid`): their look files
        // have no `world`, so they declare nothing themselves. Their flowing forms are virtual
        // fluids of their own, with no block and no bucket.
        r.declare_fluid("create:tea");
        r.declare_fluid("create:potion");
        r.declare_fluid("create:flowing_tea");
        r.declare_fluid("create:flowing_potion");
        // The tanks' `FLUIDS`, ahead of the game's (they are the kinetic type's).
        super::kinetics::on_kind(r, |r, kind| {
            r.block_entity_capability_before_game(&crate::platform::FLUIDS, kind, handler::offer);
        });
        lava::register(r);
        client::register(r);
        flows::register(r);
        for block in place::PLACED {
            super::states::block_part(r, block, place::Placement);
        }
        for block in clicks::CLICKED {
            super::states::block_part(r, block, clicks::Clicks);
        }
        for block in [Block::FluidTank, Block::CreativeFluidTank] {
            super::states::block_part(r, block, pipes::TankShape);
        }
        let tank = r.item_key("create:fluid_tank");
        r.item_part(tank, place::TankItem);
    }

    /// What an older version kept in the column.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        flows::forget_column(lv.dim, chunk);
        let tanks = tanks_from_nbt(data);
        let dim = lv.dim;
        with_world(|w| w.load_tanks(dim, tanks.into_iter()));
        if let Some(Tag::IntArray(v)) = data.get(&"boilers".into()) {
            let boilers = boilers_from_nbt(v);
            with_world(|w| w.load_boilers(dim, boilers.into_iter()));
        }
        plumbing::chunk_load(&*lv.host, dim, data);
        machines::chunk_load(dim, data);
        pipes::chunk_load(dim, data);
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        saved::save(lv, chunk, out);
    }

    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        saved::load(lv, pos, block, tag);
    }

    fn read_leaving(
        &self,
        dim: usize,
        pos: [i32; 3],
        _block: create_engine::Block,
        tag: &Compound,
    ) {
        saved::read_drain(dim, pos, tag);
    }

    fn drop_unread(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        _block: create_engine::Block,
        tag: &Compound,
        _cleared: bool,
    ) {
        saved::drop_pipe_filter(lv, pos, tag);
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        saved::saved_keys(block)
    }

    fn steady(&self, block: create_engine::Block, fields: &mut Compound) {
        if !saved::saved_keys(block).is_empty() {
            saved::steady(fields);
        }
    }

    fn live_fields(
        &self,
        dim: usize,
        _now: i64,
        pos: [i32; 3],
        block: create_engine::Block,
        fields: &mut Compound,
    ) {
        saved::live_fields(dim, pos, block, fields);
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        machines::drop_drained(lv)
    }

    /// Prepare pipes, boilers, valves and tanks before the shared transport walk.
    /// Pumps, drains and spouts run on their registration turn in that walk.
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        handler::learn_others(&*lv.host);
        item_tanks::learn_again(lv.host);
        crate::glue::items::filters::ask_items(lv.host);
        crate::glue::processing::recipes::read_pending_tags(&*lv.host);
        machines::drop_drained(lv);
        open_end::tick(lv);
        place::tick_layers(lv);
        pipes::tick_boilers(lv);
        plumbing::tick(lv);
        rims::tick(lv);
        engine::tick(lv);
        clicks::tell_level(lv);
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        clicks::tell(host, &[player]);
    }

    fn server_message(&self, _: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        let mine = channel == clicks::EMPTIED;
        if mine {
            clicks::from_server(data);
        }
        mine
    }

    fn client_reset(&self) {
        clicks::client_reset();
        client::reset();
    }

    /// The time clients' pipe flows are measured by (`flows`).
    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        flows::client_tick(&*host);
        handler::client_tick(&*host);
    }

    /// The pipes beside a Create block that changed draw their pieces again (`rims`).
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        _old: u32,
        _new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        flows::forget(dim, pos);
        with_world(|w| w.dims[dim].plumbing.changed_under(pos));
        rims::changed(dim, pos);
    }

    fn entity_gone(&self, dim: usize, pos: [i32; 3]) {
        SHOWN.with_borrow_mut(|shown| {
            shown.remove(&(dim, pos, TANK));
            shown.remove(&(dim, pos, SPOUT_START));
        });
        drawn::forget(dim, pos);
    }

    fn write_entities(&self, lv: &mut ServerLevel<'_>) {
        flows::send(lv);
    }

    fn world_closed(&self) {
        open_end::reset();
        flows::reset();
        place::reset();
        rims::reset();
        clicks::forget_told();
        drawn::reset();
        engine::reset();
    }

    /// What clients see of tanks, spouts, drains, boilers and hoses, sent with their chunks too.
    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            TANK,
            TANK_FLUIDS,
            glow::LUMINOSITY,
            SPOUT_START,
            HOSE,
            BOILER,
            rims::RIMS,
            drawn::DRAIN_ITEM,
            engine::STEAM,
            engine::SHAFT_STANDS,
            plumbing::FILTER,
            plumbing::WHISTLE,
            flows::FLOW,
            flows::FLOW_FLUIDS,
        ]
    }

    /// Tanks' and boilers', spouts' and drains' goggle lines (`goggles`).
    fn goggle_tooltip(
        &self,
        host: &dyn crate::platform::ClientHost,
        pos: [i32; 3],
        block: Block,
        lines: &mut Vec<Vec<(String, u32)>>,
    ) {
        goggles::tooltip(host, pos, block, lines);
    }

    /// The wrench on a tank, a pipe or a whistle, not sneaking (`wrench_pipe` / `wrench_whistle`,
    /// after a bracket came off: `decor`'s part).
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: Block,
        clicked: create_engine::kinetics::Dir,
        point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if sneaking {
            return false;
        }
        // `FluidTankBlock.onWrenched`: the tank's windows on or off (none on an active boiler).
        if matches!(block, Block::FluidTank | Block::CreativeFluidTank) {
            let dim = lv.dim;
            with_world(|w| w.toggle_tank_windows(dim, pos));
            return true;
        }
        // `FluidPipeBlock.onWrenched`: a flowing pipe that was converted, not an axis-end click.
        let flowing = if block == Block::FluidPipe && flows::has_flow(lv.dim, pos) {
            lv.block_state(pos)
        } else {
            None
        };
        let done = plumbing::wrench_pipe(lv, pos, block, clicked, point);
        if done
            && let Some(before) = flowing
            && lv.block_state(pos).is_some_and(|after| after != before)
        {
            crate::glue::advancements::award(lv.host, player, "glass_pipe");
        }
        done || plumbing::wrench_whistle(lv, pos, block)
    }

    /// A spout two above belt segment `segment` (`SpoutBlockEntity`'s
    /// `BeltProcessingBehaviour`); the deployers and presses are processing's.
    fn belt_process(
        &self,
        lv: &mut ServerLevel<'_>,
        segment: [i32; 3],
        item: &mut create_engine::belt::Item,
        locked: bool,
    ) -> Option<create_engine::belt::Process> {
        let above = [segment[0], segment[1] + 2, segment[2]];
        machines::spout_on_belt(lv, above, item, locked)
    }
}

/// The tanks whose contents changed this tick, to their comparators and clients: after redstone's
/// `Detectors`, which read the changes, and before the solve.
pub struct Tanks;

impl Subsystem for Tanks {
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        send_tank_changes(lv);
        send_shown(lv);
    }

    fn world_closed(&self) {
        SHOWN.with_borrow_mut(HashMap::clear);
    }
}

/// The key of a boiler's state in its controller's block entity data, for the goggles: active
/// heat, passive (0 or 1), water supply (`f32` bits), engines, whistles.
pub const BOILER: &str = "Boiler";

/// The key of the game time a spout's filling cycle started, while it runs, for its clients.
pub const SPOUT_START: &str = "SpoutStart";

/// A block entity's key by level and position.
type ShownKey = (usize, [i32; 3], &'static str);

/// What a block entity shows under a key: numbers, and the keys of the fluids they number.
type Shown = (Vec<i32>, Codes);

thread_local! {
    /// What each spout's, drain's and boiler's block entity last showed its clients, by level
    /// and position.
    static SHOWN: RefCell<HashMap<ShownKey, Shown>> =
        RefCell::new(HashMap::new());
}

/// A block entity put back with `data` shows its clients what that says: a tank that lands and is
/// no boiler any more shows none.
pub(in crate::glue) fn landed(dim: usize, pos: [i32; 3], data: &Compound) {
    for key in [BOILER, SPOUT_START] {
        if let Some(Tag::IntArray(v)) = data.get(&key.into())
            && !v.is_empty()
        {
            SHOWN.with_borrow_mut(|shown| {
                shown.insert((dim, pos, key), (v.clone(), Codes::default()));
            });
        }
    }
}

/// Spouts' and item drains' contents (fluid, amount, capacity, under `TANK`) and boilers'
/// states (`BOILER`) to their block entities' clients when they changed (`notifyUpdate`).
fn send_shown(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let time = lv.game_time();
    let now: Vec<([i32; 3], &'static str, Shown)> = with_world(|w| {
        let d = &w.dims[dim];
        let fluid = |f: Option<(Fluid, u32)>, capacity: u32| {
            let mut codes = Codes::default();
            let v = match f {
                Some((f, n)) => vec![codes.code(Some(f)), n as i32, capacity as i32],
                None => vec![255, 0, capacity as i32],
            };
            (v, codes)
        };
        let spouts = d
            .spouts
            .iter()
            .map(|(p, s)| (*p, TANK, fluid(s.fluid, create_engine::spout::CAPACITY)));
        let drains = d
            .drains
            .iter()
            .map(|(p, s)| (*p, TANK, fluid(s.fluid, create_engine::drain::CAPACITY)));
        let boilers = d.boilers.iter().map(|(p, b)| {
            let width = d.led_tank(*p).map_or(1, |m| i32::from(m.width));
            let b = &b.data;
            let v = vec![
                b.active_heat,
                i32::from(b.passive_heat),
                b.water_supply.to_bits() as i32,
                b.attached_engines,
                b.attached_whistles,
                // The tank's width, for its sides' occlusion below.
                width,
            ];
            (*p, BOILER, (v, Codes::default()))
        });
        // A spout working shows when its cycle started (`processingTicks`).
        let working = d
            .spouts
            .iter()
            .filter(|(_, s)| s.processing >= 0)
            .map(|(p, s)| {
                let start = time - i64::from(create_engine::spout::FILLING_TIME - s.processing);
                (*p, SPOUT_START, (vec![start as i32], Codes::default()))
            });
        spouts.chain(drains).chain(boilers).chain(working).collect()
    })
    .unwrap_or_default();
    // A boiler's sides its gauges are hidden on (`updateOcclusion`: something solid beside the
    // middle of its bottom layer), in place of its width.
    let now: Vec<_> = now
        .into_iter()
        .map(|(p, k, mut v)| {
            if k == BOILER
                && let Some(width) = v.0.pop()
            {
                v.0.push(boiler_occlusion(lv, p, width));
            }
            (p, k, v)
        })
        .collect();
    let changed: Vec<_> = SHOWN.with_borrow_mut(|shown| {
        // Gone (a boiler no more, a drain broken): shown as nothing.
        let mut changed: Vec<_> = shown
            .keys()
            .filter(|(d, p, k)| *d == dim && !now.iter().any(|(q, j, _)| q == p && j == k))
            .map(|(_, p, k)| (*p, *k, Shown::default()))
            .collect();
        for (p, k, _) in &changed {
            shown.remove(&(dim, *p, *k));
        }
        for (p, k, v) in now {
            if shown.get(&(dim, p, k)) != Some(&v) {
                shown.insert((dim, p, k), v.clone());
                changed.push((p, k, v));
            }
        }
        changed
    });
    for (pos, key, (v, keys)) in changed {
        // A spout's or drain's contents are saved with its block entity.
        if key == TANK {
            with_world(|w| w.mark_unsaved(dim, pos));
        }
        let Some(entity) = shown_entity(lv, pos) else {
            continue;
        };
        let mut data = Compound::from([(key.into(), Tag::IntArray(v))]);
        if key == TANK {
            // The potion's key, or none.
            data.insert(TANK_FLUIDS.into(), shown_keys(&keys));
        }
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// `BoilerData.updateOcclusion` on the server: a bit per horizontal side (`get2DDataValue`:
/// south, west, north, east) where a block with collision stands beside the middle of the
/// boiler's bottom layer (its middle block, or two for an even width), hiding that side's gauge.
fn boiler_occlusion(lv: &ServerLevel<'_>, c: [i32; 3], width: i32) -> i32 {
    let middle: Vec<i32> = if width % 2 == 1 {
        vec![width / 2]
    } else {
        vec![width / 2 - 1, width / 2]
    };
    let sides: [(i32, i32); 4] = [(0, 1), (-1, 0), (0, -1), (1, 0)];
    let mut bits = 0;
    for (i, (dx, dz)) in sides.into_iter().enumerate() {
        let hidden = middle.iter().any(|m| {
            let (x, z) = match (dx, dz) {
                (1, _) => (width, *m),
                (-1, _) => (-1, *m),
                (_, 1) => (*m, width),
                _ => (*m, -1),
            };
            crate::glue::logistics::has_collision(lv, [c[0] + x, c[1], c[2] + z])
        });
        if hidden {
            bits |= 1 << i;
        }
    }
    bits
}

/// `BoilerData.write`/`read`: a controller's boiler as its block entity data holds it.
fn boilers_from_nbt(v: &[i32]) -> Vec<([i32; 3], create_engine::steam::SavedBoiler)> {
    v.as_chunks::<9>()
        .0
        .iter()
        .map(|c| {
            (
                [c[0], c[1], c[2]],
                create_engine::steam::SavedBoiler {
                    water_supply: crate::glue::f32_from_int_bits(c[3]),
                    active_heat: c[4],
                    passive_heat: c[5] != 0,
                    attached_engines: c[6],
                    attached_whistles: c[7],
                    needs_heat_level_update: c[8] != 0,
                },
            )
        })
        .collect()
}

/// FluidTankBlockEntity.read for column members; accept both older controller-only formats.
fn tanks_from_nbt(data: &Compound) -> Vec<([i32; 3], create_engine::tank::SavedTank)> {
    if let Some(Tag::IntArray(v)) = data.get(&"tank_entities".into()) {
        let keys = fluid_keys(data, "tank_entities");
        return v
            .as_chunks::<14>()
            .0
            .iter()
            .map(|c| {
                let p = [c[0], c[1], c[2]];
                (
                    p,
                    create_engine::tank::SavedTank {
                        part: create_engine::tank::Part {
                            controller: [c[8], c[9], c[10]],
                            window: c[11] != 0,
                            update_connectivity: c[12] != 0,
                        },
                        multi: (c[13] != 0).then_some(Multi {
                            tank: Tank {
                                fluid: Codes::fluid(&keys, c[3]),
                                amount: saved::tank_amount(c[4]),
                            },
                            width: c[5] as u8,
                            height: c[6] as u8,
                            window: c[7] != 0,
                        }),
                    },
                )
            })
            .collect();
    }
    let keys = fluid_keys(data, "tank_multis");
    let tank = |c: &[i32]| Tank {
        fluid: Codes::fluid(&keys, c[3]),
        amount: saved::tank_amount(c[4]),
    };
    let mut out = Vec::new();
    if let Some(Tag::IntArray(v)) = data.get(&"tank_multis".into()) {
        out.extend(v.as_chunks::<8>().0.iter().map(|c| {
            (
                [c[0], c[1], c[2]],
                Multi {
                    tank: tank(c),
                    width: c[5].clamp(1, MAX_WIDTH) as u8,
                    height: c[6].clamp(1, MAX_HEIGHT) as u8,
                    window: c[7] != 0,
                },
            )
        }));
    }
    if let Some(Tag::IntArray(v)) = data.get(&"tanks".into()) {
        out.extend(v.as_chunks::<5>().0.iter().map(|c| {
            (
                [c[0], c[1], c[2]],
                Multi {
                    tank: tank(c),
                    ..Multi::default()
                },
            )
        }));
    }
    out.into_iter()
        .map(|(p, m)| (p, create_engine::tank::SavedTank::controller(p, m)))
        .collect()
}

/// Tanks whose contents changed: their comparators read them again (`onFluidStackChanged`:
/// `setChanged`), and each controller's block entity shows its clients the tank (none for a
/// block that is no controller anymore).
fn send_tank_changes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changed = with_world(|w| {
        let mut v = std::mem::take(&mut w.dims[dim].tank_changes);
        v.sort();
        v.dedup();
        w.dims[dim].analog_checks.extend_from_slice(&v);
        v.into_iter()
            .map(|p| (p, w.dims[dim].tanks.multis.get(&p).copied()))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let forced = with_world(|w| std::mem::take(&mut w.dims[dim].tank_forced)).unwrap_or_default();
    for (pos, m) in changed {
        let force = forced.contains(&pos).then(|| {
            FORCE_LEVEL.set(FORCE_LEVEL.get() + 1);
            FORCE_LEVEL.get()
        });
        set_shown_tank(lv, pos, m.as_ref(), force);
    }
}

thread_local! {
    /// The last `FORCE_LEVEL_KEY` number given, so that each forcing has one of its own.
    static FORCE_LEVEL: Cell<i32> = const { Cell::new(0) };
}

/// The key of the number of the last time a tank's clients were told to restart its level at the
/// fill (`ForceFluidLevel`): a client that sees a number it has not drawn restarts.
pub const FORCE_LEVEL_KEY: &str = "ForceFluidLevel";

/// Puts tank `m` (none: no tank) in the data of the block entity at `pos`, for its clients, with
/// the number of this forcing of its level when it is formed or re-formed.
fn set_shown_tank(lv: &mut ServerLevel<'_>, pos: [i32; 3], m: Option<&Multi>, force: Option<i32>) {
    let Some(entity) = shown_entity(lv, pos) else {
        return;
    };
    let mut data = tank_data(m);
    if let Some(n) = force {
        data.insert(FORCE_LEVEL_KEY.into(), Tag::Int(n));
    }
    let _ = entity.merge_data(&mut *lv.host, data);
    if let Some(m) = m {
        glow::update(lv, pos, m, force.is_some());
    }
}

/// The data a block entity shows its clients of tank `m` (none: no tank).
pub(crate) fn tank_data(m: Option<&Multi>) -> Compound {
    let mut codes = Codes::default();
    let v = m.map_or_else(Vec::new, |m| {
        vec![
            codes.code(m.tank.fluid),
            m.tank.amount as i32,
            i32::from(m.width),
            i32::from(m.height),
            i32::from(m.window),
        ]
    });
    let mut data = Compound::from([(TANK.into(), Tag::IntArray(v))]);
    // Always sent, so that a tank's potion key is replaced with its fluid.
    data.insert(TANK_FLUIDS.into(), shown_keys(&codes));
    data
}

/// The tank a block entity shows its clients.
fn shown_tank(entity: crate::platform::BlockEntityDataView<'_>) -> Option<Multi> {
    tank_in(entity.nbt())
}

/// The tank block entity data `data` shows.
fn tank_in(data: &Compound) -> Option<Multi> {
    let Some(Tag::IntArray(v)) = data.get(&TANK.into()) else {
        return None;
    };
    let &[fluid, amount, width, height, window] = v.as_slice() else {
        return None;
    };
    Some(Multi {
        tank: Tank {
            fluid: Codes::fluid(&fluid_keys(data, TANK), fluid),
            amount: saved::tank_amount(amount),
        },
        width: width.clamp(1, MAX_WIDTH) as u8,
        height: height.clamp(1, MAX_HEIGHT) as u8,
        window: window != 0,
    })
}

/// The block entity at `pos` that shows its clients Create's fluid state there (flows, rims, a
/// smart pipe's filter): none where the block acts as Create's but its block entity is of
/// another type than the one given to `acts_as`, whose data isn't Create's to write
/// ([`alias_entity_kept`](super::kinetics::alias_entity_kept)).
pub(crate) fn shown_entity(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<crate::platform::BlockEntityRef> {
    let entity = lv.host.block_entity(lv.level, pos);
    if super::states::any_alias() && !super::kinetics::alias_entity_kept(lv, pos, entity) {
        return None;
    }
    entity
}

/// The Create block at `pos` and its state's facts.
fn info_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Block, StateInfo)> {
    let state = lv.block(pos);
    if state == 0 {
        return None;
    }
    with_world(|w| w.table.get(state).map(|(b, i)| (b, *i))).flatten()
}

/// The state of block `name` with `props`, the rest default.
fn state_with(lv: &ServerLevel<'_>, name: &str, props: &[(&str, &str)]) -> Option<BlockState> {
    let key = lv.host.block_key(name)?;
    let constraints: Vec<StateConstraint> = props
        .iter()
        .map(|(k, v)| StateConstraint::new(*k, *v))
        .collect();
    BlockState::of(&lv.host.block_states(), key, &constraints).ok()
}

/// A property of the state at `pos` (`lit`, `waterlogged`).
fn property(lv: &ServerLevel<'_>, pos: [i32; 3], key: &str) -> Option<String> {
    lv.level
        .block_property(&*lv.host, pos, key)
        .map(str::to_owned)
}

/// `BlockState.canBeReplaced()` of the state at `pos`.
fn replaceable(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.block_state(pos)
        .and_then(|s| lv.host.block_states().replaceable(s))
        .unwrap_or(false)
}

/// The fluid in the block at `pos`: water, lava, honey or chocolate, and whether it is a
/// source. None for no fluid or another.
pub(crate) fn world_fluid(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Fluid, bool)> {
    let f = lv.level.fluid_state(&*lv.host, pos)?;
    if f.is_empty() {
        return None;
    }
    Some((still(&*lv.host, f.fluid)?, f.is_source()))
}

/// `FluidHelper.convertToStill` of the world fluid `key`: the source of a flowing form (the fluid
/// its bucket holds, `FlowingFluid.getSource`), as the engine names it.
pub(crate) fn still(
    host: &dyn crate::platform::Host,
    key: crate::platform::FluidKey,
) -> Option<Fluid> {
    use crate::glue::names::Named as _;
    use crate::platform::HostBlockStates as _;
    let id = key.name(host);
    let named = match id.as_str() {
        "minecraft:water" | "minecraft:flowing_water" => Some(Fluid::Water),
        "minecraft:lava" | "minecraft:flowing_lava" => Some(Fluid::Lava),
        "create:honey" | "create:flowing_honey" => Some(Fluid::Honey),
        "create:chocolate" | "create:flowing_chocolate" => Some(Fluid::Chocolate),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let states = host.block_states();
    let source = key
        .bucket(&states)
        .and_then(|b| b.bucket_fluid(&states))
        .filter(|s| key.is_same(&states, *s))
        .map_or(id, |s| s.name(host));
    handler::learn(host, &source);
    Fluid::of_registry_id(&source)
}

/// The block state that holds `fluid` in the world at `level` (`0` a source, `14` what a taken
/// source leaves): `createLegacyBlock` of its source with `LiquidBlock.LEVEL` set.
fn fluid_block(lv: &ServerLevel<'_>, fluid: Fluid, level: &str) -> Option<BlockState> {
    let fluid = fluid.without_components();
    if !matches!(fluid, Fluid::Other(_)) {
        return state_with(lv, fluid.id(), &[("level", level)]);
    }
    let host: &dyn crate::platform::Host = &*lv.host;
    let block = source_block(host, host.fluid_key(fluid.id())?)?;
    block.with(&host.block_states(), "level", level).ok()
}

/// `fluid.defaultFluidState().createLegacyBlock()` for the fluid `key`.
pub(crate) fn source_block(
    host: &dyn crate::platform::Host,
    key: crate::platform::FluidKey,
) -> Option<BlockState> {
    use crate::platform::HostFluidStates as _;
    let fs = host.fluid_states();
    // `FluidState` can't be built outside the API: water's source, made this fluid's.
    let water = host.fluid_key("minecraft:water")?;
    let Some(crate::platform::FluidDefinition::World {
        default: mut source,
        ..
    }) = fs.definition(water)
    else {
        return None;
    };
    source.fluid = key;
    source.amount = 8;
    source.falling = false;
    source.source = true;
    fs.legacy_block(source)
}

fn offset(p: [i32; 3], d: create_engine::kinetics::Dir) -> [i32; 3] {
    let o = d.offset();
    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
}

fn flag(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

/// Vanilla's `Block.UPDATE_ALL`.
fn all() -> BlockUpdateFlags {
    super::server::update_all()
}

/// The pipes beside `pos` look again which sides they join (`FluidPipeBlock.updateShape`).
pub(crate) fn look_around(dim: usize, pos: [i32; 3]) {
    with_world(|w| {
        w.dims[dim]
            .pipe_checks
            .extend(create_engine::kinetics::Dir::ALL.map(|d| offset(pos, d)));
    });
}

/// Deliver committed shape updates before the level starts scheduled ticks.
pub(crate) fn tick_pipe_shapes(lv: &mut ServerLevel<'_>) {
    pipes::tick_pipe_shapes(lv);
}

#[cfg(test)]
mod wrench_tests {
    use super::*;
    use crate::api::blocks::{AliasOptions, acts_as_with};
    use crate::glue::states::tests::{PIPE, every_state};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::PlayersHost;
    use create_engine::fluids::{Cell as PipeCell, transport::Flow};
    use create_engine::kinetics::Dir;

    #[test]
    fn flowing_pipe_awards_glass_pipe_only_when_converted() {
        isolated_assembly(
            "glue::fluids::wrench_tests::flowing_pipe_awards_glass_pipe_only_when_converted",
            || {
                const PIPE_STATE: &str = "mymod:pipe[down=false,east=true,north=false,south=false,up=false,waterlogged=false,west=true]";
                const REPLACEMENT: &str = "mymod:replacement";
                const PLAYER: u128 = 7;
                let mut extra = every_state("create:fluid_pipe", PIPE, &[]);
                extra.extend(every_state("mymod:pipe", PIPE, &[]));
                extra.push((REPLACEMENT, 0));
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    crate::glue::kinetics::register_kinetics(registrar);
                    let _ = registrar.block_key(REPLACEMENT);
                    let kind = registrar
                        .block_entity_type("mymod:pipe")
                        .blocks(&["mymod:pipe"])
                        .build();
                    acts_as_with(
                        registrar,
                        "mymod:pipe",
                        &kind,
                        "create:fluid_pipe",
                        AliasOptions::new().with_replacement(REPLACEMENT),
                    )
                    .unwrap();
                });
                server.join(PLAYER);
                let player = server.player(PLAYER).unwrap();
                let pos = [0, 64, 0];
                let point = [0.5, 64.5, 0.5];
                server.place(pos, PIPE_STATE);
                with_test_world(world, || {
                    with_world(|world| {
                        let transport = &mut world.dims[0].fluid_transport;
                        transport.register(
                            pos,
                            PipeCell::Pipe(Dir::East.bit() | Dir::West.bit()),
                            0.0,
                        );
                        transport
                            .pipes
                            .get_mut(&pos)
                            .unwrap()
                            .connection(Dir::East)
                            .unwrap()
                            .flow = Some(Flow {
                            fluid: Fluid::Water,
                            inbound: true,
                            progress: 1.0,
                            complete: true,
                        });
                    });

                    assert!(Fluids.wrench_used(
                        &mut server.level(),
                        player,
                        pos,
                        Block::FluidPipe,
                        Dir::East,
                        point,
                        false
                    ));
                    assert_eq!(server.blocks[&pos], server.state(PIPE_STATE));
                    assert!(server.criteria.is_empty());

                    assert!(Fluids.wrench_used(
                        &mut server.level(),
                        player,
                        pos,
                        Block::FluidPipe,
                        Dir::North,
                        point,
                        false
                    ));
                    assert_eq!(server.blocks[&pos], server.state(REPLACEMENT));
                    assert_eq!(
                        server.criteria,
                        [(PLAYER, "create:glass_pipe_builtin".to_owned())]
                    );
                });
            },
        );
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::BlockEntityTypeKey;
    use std::sync::OnceLock;

    static KINDS: OnceLock<[BlockEntityTypeKey; 2]> = OnceLock::new();

    fn register(registrar: &mut dyn Registrar) {
        let names = ["addon:spout", "addon:drain"];
        let kinds = ["addon:store", "addon:other"]
            .map(|name| registrar.block_entity_type(name).blocks(&names).build());
        crate::glue::kinetics::attach_to_alias(registrar, &kinds[0]);
        KINDS.set(kinds).unwrap();
        for (name, block) in names.into_iter().zip([Block::Spout, Block::ItemDrain]) {
            crate::glue::states::add_alias(registrar, name, block).unwrap();
        }
    }

    #[test]
    fn a_replacement_store_gets_its_contents_but_an_unrelated_entity_does_not() {
        isolated_assembly(
            "glue::fluids::store_tests::a_replacement_store_gets_its_contents_but_an_unrelated_entity_does_not",
            || {
                let extra = [
                    ("create:spout", 0),
                    ("create:item_drain", 0),
                    ("addon:spout", 0),
                    ("addon:drain", 0),
                ];
                let (mut server, mut world) = TestServer::with_extra_states(&[], &extra, register);
                let [store, other] = *KINDS.get().unwrap();
                let spout = [0, 64, 0];
                let drain = [1, 64, 0];
                let fluid = Some((Fluid::Water, 250));
                world.dims[0].spouts.entry(spout).or_default().fluid = fluid;
                let contents = world.dims[0].drains.entry(drain).or_default();
                contents.fluid = fluid;
                contents.held = Some(create_engine::drain::Held {
                    item: "minecraft:bucket".into(),
                    count: 1,
                    position: 0.5,
                    prev: 0.4,
                    from: create_engine::kinetics::Dir::East,
                });
                with_test_world(world, || {
                    for (pos, name) in [(spout, "addon:spout"), (drain, "addon:drain")] {
                        server.place(pos, name);
                        server.set_entity_kind(pos, other);
                        server.entity_data.insert(pos, Compound::new());
                    }
                    send_shown(&mut server.level());
                    drawn::send(&mut server.level());
                    for pos in [spout, drain] {
                        assert!(server.entity_data[&pos].is_empty());
                        Fluids.entity_gone(0, pos);
                        server.set_entity_kind(pos, store);
                    }
                    send_shown(&mut server.level());
                    drawn::send(&mut server.level());
                    for pos in [spout, drain] {
                        assert!(
                            matches!(server.entity_data[&pos].get(&TANK.into()), Some(Tag::IntArray(values)) if values[1] == 250)
                        );
                    }
                    use create_engine::fluids::Piped;
                    use create_engine::kinetics::Dir;
                    for (pos, closed) in [(spout, Dir::Down), (drain, Dir::Up)] {
                        for side in Dir::ALL {
                            assert_eq!(
                                rims::piped(&server.level(), pos, Some(side)),
                                Piped::Other {
                                    fluid: side != closed,
                                    hose: false
                                }
                            );
                        }
                    }
                    assert!(server.entity_data[&drain].contains_key(&drawn::DRAIN_ITEM.into()));
                    with_world(|w| w.dims[0].drains.get_mut(&drain).unwrap().held = None);
                    drawn::send(&mut server.level());
                    let left = server.entity_data[&drain]
                        .get(&drawn::DRAIN_ITEM.into())
                        .cloned();
                    assert!(matches!(&left, Some(Tag::List(l)) if l.is_empty()));
                });
            },
        );
    }
}

#[cfg(test)]
mod steam_tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::BlockEntityTypeKey;
    use std::sync::OnceLock;

    static KINDS: OnceLock<[BlockEntityTypeKey; 2]> = OnceLock::new();

    fn register(registrar: &mut dyn Registrar) {
        let names = ["addon:engine", "addon:whistle"];
        let kinds = ["addon:steam", "addon:other"]
            .map(|name| registrar.block_entity_type(name).blocks(&names).build());
        crate::glue::kinetics::attach_to_alias(registrar, &kinds[0]);
        KINDS.set(kinds).unwrap();
        for (name, block) in names
            .into_iter()
            .zip([Block::SteamEngine, Block::SteamWhistle])
        {
            crate::glue::states::add_alias(registrar, name, block).unwrap();
        }
    }

    /// `SteamEngineRenderer` looks for the shaft each frame: it comes, turns, goes and is another
    /// engine's with no word of it in the engine's own data.
    #[test]
    fn an_engine_shows_the_shaft_that_stands_there_now() {
        isolated_assembly(
            "glue::fluids::steam_tests::an_engine_shows_the_shaft_that_stands_there_now",
            || {
                const ENGINE: &str =
                    "create:steam_engine[face=floor,facing=north,waterlogged=false]";
                const HANGING: &str =
                    "create:steam_engine[face=ceiling,facing=north,waterlogged=false]";
                const SHAFT: &str = "create:powered_shaft[axis=z,waterlogged=false]";
                let extra = [(ENGINE, 0), (HANGING, 1), (SHAFT, 0)];
                let (mut server, mut world) = TestServer::with_extra_states(
                    &[],
                    &extra,
                    crate::glue::kinetics::register_kinetics,
                );
                let (below, shaft, above) = ([0, 64, 0], [0, 66, 0], [0, 68, 0]);
                world.dims[0].shaft_engine.insert(shaft, below);
                with_test_world(world, || {
                    engine::reset();
                    server.place(below, ENGINE);
                    server.place(above, HANGING);
                    let shown = |s: &TestServer, pos| {
                        let (block, info) = super::super::client_state(
                            s,
                            s.state(if pos == below { ENGINE } else { HANGING }),
                        )
                        .unwrap();
                        assert_eq!(block, Block::SteamEngine);
                        engine::shown_shaft_speed(s, pos, &info)
                    };
                    assert_eq!(shown(&server, below), None);
                    server.place(shaft, SHAFT);
                    server.set_entity_kind(shaft, crate::glue::kinetics::kind().unwrap());
                    server.entity_data.insert(shaft, Compound::new());
                    assert_eq!(shown(&server, below), Some(0.0));
                    assert_eq!(shown(&server, above), Some(0.0), "no engine drives it yet");
                    engine::tick(&mut server.level());
                    assert_eq!(shown(&server, below), Some(0.0));
                    assert_eq!(shown(&server, above), None, "the other engine's shaft");
                    let speeds = [16.0f32, 0.0].map(|v| Tag::Float(v.to_bits())).to_vec();
                    server
                        .entity_data
                        .get_mut(&shaft)
                        .unwrap()
                        .insert(crate::glue::kinetics::SPEEDS.into(), Tag::List(speeds));
                    assert_eq!(shown(&server, below), Some(16.0));
                    server.entity_data.remove(&shaft);
                    server.place(shaft, "minecraft:air");
                    assert_eq!(shown(&server, below), None);
                    engine::reset();
                });
            },
        );
    }

    /// What was drawn of an engine is kept only while its own data tells of the shaft that stands
    /// there: it is told as the shaft comes, turns, stops, is another engine's and goes.
    #[test]
    fn an_engine_is_kept_as_drawn_while_it_is_told_of_the_shaft_there() {
        isolated_assembly(
            "glue::fluids::steam_tests::an_engine_is_kept_as_drawn_while_it_is_told_of_the_shaft_there",
            || {
                const ENGINE: &str =
                    "create:steam_engine[face=floor,facing=north,waterlogged=false]";
                const HANGING: &str =
                    "create:steam_engine[face=ceiling,facing=north,waterlogged=false]";
                const SHAFTS: [&str; 2] = [
                    "create:powered_shaft[axis=z,waterlogged=false]",
                    "create:powered_shaft[axis=x,waterlogged=false]",
                ];
                const TANK: &str = "create:fluid_tank[bottom=true,shape=plain,top=true]";
                let extra = [
                    (ENGINE, 0),
                    (HANGING, 1),
                    (SHAFTS[0], 0),
                    (SHAFTS[1], 1),
                    (TANK, 0),
                ];
                let (mut server, world) = TestServer::with_extra_states(
                    &[],
                    &extra,
                    crate::glue::kinetics::register_kinetics,
                );
                let (below, shaft, above) = ([0, 64, 0], [0, 66, 0], [0, 68, 0]);
                with_test_world(world, || {
                    engine::reset();
                    let kind = crate::glue::kinetics::kind().unwrap();
                    let place = |s: &mut TestServer, pos, name| {
                        s.place(pos, name);
                        s.set_entity_kind(pos, kind);
                        s.entity_data.insert(pos, Compound::new());
                        let id = s.level().block(pos);
                        with_world(|w| w.block_loaded(0, pos, id));
                    };
                    place(&mut server, below, ENGINE);
                    place(&mut server, above, HANGING);
                    server.place([0, 63, 0], TANK);
                    server.place([0, 69, 0], TANK);
                    with_world(|w| {
                        let boiler = w.dims[0].boilers.entry([0, 63, 0]).or_default();
                        boiler.engines = vec![below, above];
                    });
                    let kept = |s: &TestServer, pos| {
                        let state = s.state(if pos == below { ENGINE } else { HANGING });
                        let (_, info) = super::super::client_state(s, state).unwrap();
                        engine::rests(s, pos, &info, &s.entity_data[&pos])
                    };
                    let turn = |s: &mut TestServer, speed: f32| {
                        let speeds = [speed, 0.0].map(|v| Tag::Float(v.to_bits())).to_vec();
                        let data = s.entity_data.get_mut(&shaft).unwrap();
                        data.insert(crate::glue::kinetics::SPEEDS.into(), Tag::List(speeds));
                    };
                    assert!(!kept(&server, below), "told of nothing yet");
                    engine::tick(&mut server.level());
                    assert!(kept(&server, below) && kept(&server, above), "no shaft");
                    for name in SHAFTS {
                        place(&mut server, shaft, name);
                        assert!(!kept(&server, below), "{name} came");
                        engine::tick(&mut server.level());
                        assert!(kept(&server, below) && kept(&server, above), "{name}");
                    }
                    turn(&mut server, 16.0);
                    assert!(
                        !kept(&server, below),
                        "it turns, and the engine isn't told yet"
                    );
                    turn(&mut server, 0.0);
                    with_world(|w| w.dims[0].shaft_engine.insert(shaft, below));
                    engine::tick(&mut server.level());
                    assert!(kept(&server, below) && kept(&server, above));
                    server.entity_data.remove(&shaft);
                    let old = server.level().block(shaft);
                    server.place(shaft, "minecraft:air");
                    let air = server.level().block(shaft);
                    with_world(|w| {
                        w.apply_block_change(0, shaft, old, air, false);
                        w.dims[0].shaft_engine.clear();
                    });
                    assert!(!kept(&server, below), "gone");
                    engine::tick(&mut server.level());
                    assert!(kept(&server, below));
                    // Its tank goes and it stays: nobody tells it of a shaft from here on.
                    with_world(|w| w.dims[0].boilers.clear());
                    engine::tick(&mut server.level());
                    assert!(!kept(&server, below), "it has no boiler");
                    let copied = server.entity_data.get_mut(&below).unwrap();
                    copied.insert(engine::SHAFT_STANDS.into(), Tag::Int(4));
                    assert!(kept(&server, below));
                    server.place([0, 63, 0], "minecraft:air");
                    assert!(!kept(&server, below), "a copy off a tank");
                    server.place([0, 63, 0], TANK);
                    let told = &mut server.entity_data.get_mut(&below).unwrap();
                    told.insert(engine::SHAFT_STANDS.into(), Tag::Int(3));
                    assert!(!kept(&server, below), "told that it turns");
                    use create_engine::kinetics::Axis;
                    let stands = [(Axis::X, 0.0), (Axis::X, 16.0), (Axis::Z, 0.0)]
                        .map(|s| engine::stands(Some(s)));
                    assert!(stands[0] != stands[1] && stands[0] != stands[2]);
                    engine::reset();
                });
            },
        );
    }

    #[test]
    fn unrelated_steam_block_entities_receive_no_display_data() {
        isolated_assembly(
            "glue::fluids::steam_tests::unrelated_steam_block_entities_receive_no_display_data",
            || {
                let extra = [
                    ("create:powered_shaft[axis=z,waterlogged=false]", 0),
                    (
                        "create:steam_engine[face=floor,facing=north,waterlogged=false]",
                        0,
                    ),
                    (
                        "create:steam_whistle[facing=north,powered=false,size=medium,wall=false,waterlogged=false]",
                        0,
                    ),
                    ("addon:engine[face=floor,facing=north,waterlogged=false]", 0),
                    (
                        "addon:whistle[facing=north,powered=false,size=medium,wall=false,waterlogged=false]",
                        0,
                    ),
                ];
                let (mut server, mut world) = TestServer::with_extra_states(&[], &extra, register);
                let [steam, other] = *KINDS.get().unwrap();
                let engine_pos = [0, 64, 0];
                let shaft_pos = [0, 66, 0];
                let whistle_pos = [4, 64, 0];
                let steam_target = [8, 64, 0];
                world.dims[0].shaft_engine.insert(steam_target, engine_pos);
                world.dims[0].plumbing.whistles.insert(
                    whistle_pos,
                    create_engine::plumbing::Whistle {
                        pitch: 0,
                        sounding: true,
                        replay_in: 0,
                    },
                );
                world.dims[0].plumbing.whistling.push(whistle_pos);

                with_test_world(world, || {
                    engine::reset();
                    server.place(shaft_pos, extra[0].0);
                    for (pos, name) in [
                        (engine_pos, extra[3].0),
                        (whistle_pos, extra[4].0),
                        (steam_target, extra[3].0),
                    ] {
                        server.place(pos, name);
                        server.set_entity_kind(pos, other);
                        server.entity_data.insert(pos, Compound::new());
                    }

                    engine::tick(&mut server.level());
                    plumbing::tick(&mut server.level());

                    for pos in [engine_pos, whistle_pos, steam_target] {
                        assert!(server.entity_data[&pos].is_empty(), "{pos:?}");
                    }

                    engine::reset();
                    for pos in [engine_pos, whistle_pos, steam_target] {
                        server.set_entity_kind(pos, steam);
                    }
                    with_world(|w| {
                        w.dims[0].plumbing.whistles.insert(
                            whistle_pos,
                            create_engine::plumbing::Whistle {
                                pitch: 0,
                                sounding: true,
                                replay_in: 0,
                            },
                        );
                        w.dims[0].plumbing.whistling.push(whistle_pos);
                    });

                    engine::tick(&mut server.level());
                    plumbing::tick(&mut server.level());

                    assert!(server.entity_data[&steam_target].contains_key(&engine::STEAM.into()));
                    assert!(
                        server.entity_data[&whistle_pos].contains_key(&plumbing::WHISTLE.into())
                    );
                    engine::reset();
                });
            },
        );
    }
}
