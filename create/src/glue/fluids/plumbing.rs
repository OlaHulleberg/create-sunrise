//! Fluid valves, smart, glass and encased pipes, hose pulleys, creative fluid tanks and steam
//! whistles (`create_engine::{fluids, hose, whistle, plumbing}` hold the rules).

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::pipes::{connect_pipe, pipe_sides_at, pipe_sides_of};
use super::{HOSE, all, flag, info_at, offset, property, state_with, world_fluid};
use crate::glue::config;
use crate::glue::items::filters;
use crate::glue::kinetics::dir_name;
use crate::glue::logistics::items;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockShapeKind, Compound, Host, HostBlockStates, ItemStack, SoundSource, Tag,
};
use create_engine::Block;
use create_engine::fluids::{Cell, Gate};
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;
use create_engine::plumbing::SavedHose;
use create_engine::tank::{Fluid, MAX_HEIGHT, MAX_WIDTH, Multi, Potion, Tank};

/// What a valve, a smart, glass or encased pipe, a hose pulley or a creative tank is to the
/// pipes; None for other blocks.
pub(super) fn plumbing_cell(
    lv: &ServerLevel<'_>,
    block: Block,
    info: &StateInfo,
    pos: [i32; 3],
) -> Option<Cell> {
    use create_engine::fluids::{smart_pipe_axis, valve_pipe_axis};
    let dim = lv.dim;
    Some(match block {
        Block::EncasedFluidPipe => Cell::Encased(pipe_sides_at(lv, pos)),
        Block::GlassFluidPipe => Cell::Axis(info.axis?, Gate::Open),
        // FluidValveBlockEntity.ValvePipeBehaviour: nothing passes while closed.
        Block::FluidValve => {
            let gate = if info.enabled {
                Gate::Open
            } else {
                Gate::Closed
            };
            Cell::Axis(valve_pipe_axis(info.facing?, info.along_first), gate)
        }
        // SmartPipeBehaviour: only what its filter passes.
        Block::SmartFluidPipe => {
            let wall = info.face == Some(create_engine::steam::Face::Wall);
            let filtered =
                with_world(|w| w.dims[dim].plumbing.filters.contains_key(&pos)).unwrap_or(false);
            let gate = if filtered { Gate::Filter } else { Gate::Open };
            Cell::Axis(smart_pipe_axis(wall, info.facing?), gate)
        }
        Block::HosePulley => Cell::Port(create_engine::hose::pipe_side(info.facing?)),
        Block::CreativeFluidTank | Block::PortableFluidInterface => Cell::Tank,
        _ => return None,
    })
}

/// A pump's source end that is a creative tank or a hose pulley: what it gives this tick (a
/// hose simulates its pull). None for other ends.
pub(super) fn source(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    amount: u32,
    only: Option<Fluid>,
) -> Option<Option<(Fluid, u32)>> {
    let dim = lv.dim;
    // A portable fluid interface gives what its contraption's tanks hold.
    if let Some(offer) = crate::glue::contraptions::actors::pfi_offer(lv, pos, amount, only) {
        return Some(offer);
    }
    // CreativeSmartFluidTank.drain: always full of its fluid, never emptied.
    // A boiler's tank is no source of its own: it gives as its handler does, nothing.
    if let Some(fluid) = with_world(|w| w.creative_store(dim, pos)).flatten() {
        return Some(fluid.map(|f| (f, amount)));
    }
    let mut hose = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten()?;
    let now = lv.game_time();
    let out = hose.drain(&mut HoseLevel(lv, None), pos, amount, true, now);
    put_hose(dim, pos, hose);
    Some(out)
}

/// What came out of a creative tank or hose pulley the pump drew from (the hose pulls for
/// real).
pub(super) fn take(lv: &mut ServerLevel<'_>, pos: [i32; 3], moved: u32, fluid: Fluid) -> u32 {
    let dim = lv.dim;
    if with_world(|w| w.creative_store(dim, pos))
        .flatten()
        .flatten()
        == Some(fluid)
    {
        return moved;
    }
    let portable = crate::glue::contraptions::actors::pfi_drain(lv, pos, moved, fluid);
    let Some(mut hose) = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten() else {
        return portable;
    };
    let now = lv.game_time();
    let took = hose
        .drain(&mut HoseLevel(lv, None), pos, moved, false, now)
        .map_or(0, |(_, n)| n);
    put_hose(dim, pos, hose);
    with_world(|w| w.mark_unsaved(dim, pos));
    took
}

/// A pump's end that is a creative tank (it takes everything, `CreativeSmartFluidTank.fill`)
/// or a hose pulley (`HosePulleyFluidHandler.fill`): what it took. None for other ends.
pub(super) fn sink(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    fluid: Fluid,
    amount: u32,
) -> Option<u32> {
    let dim = lv.dim;
    if let Some(took) = crate::glue::contraptions::actors::pfi_fill(lv, pos, fluid, amount) {
        return Some(took);
    }
    if with_world(|w| w.creative_store(dim, pos).is_some()) == Some(true) {
        return Some(amount);
    }
    let mut hose = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten()?;
    let now = lv.game_time();
    // `dimensionType().ultraWarm()`: water boils away there.
    let hot = lv
        .level
        .dimension_type(&*lv.host)
        .is_some_and(|t| t.water_evaporates);
    let took = hose.fill(&mut HoseLevel(lv, None), pos, fluid, amount, hot, now);
    put_hose(dim, pos, hose);
    if took > 0 {
        with_world(|w| w.mark_unsaved(dim, pos));
    }
    Some(took)
}

/// Capability fill simulation for FluidNetwork's preflight pass.
pub(super) fn simulate_sink(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    fluid: Fluid,
    amount: u32,
) -> Option<u32> {
    if let Some(took) =
        crate::glue::contraptions::actors::pfi_fill_action(lv, pos, fluid, amount, false)
    {
        return Some(took);
    }
    let dim = lv.dim;
    if with_world(|w| w.creative_store(dim, pos).is_some()) == Some(true) {
        return Some(amount);
    }
    let mut hose = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten()?;
    let hot = lv
        .level
        .dimension_type(&*lv.host)
        .is_some_and(|t| t.water_evaporates);
    let now = lv.game_time();
    let took = hose.fill_action(&mut HoseLevel(lv, None), pos, fluid, amount, hot, now, true);
    put_hose(dim, pos, hose);
    Some(took)
}

/// A hose pulley's `HosePulleyFluidHandler` through `FLUIDS`: it works on the world in the
/// caller's transaction, which puts back the blocks it filled or drew on an abort.
pub(super) struct HoseFluids {
    pub level: crate::platform::LevelRef,
    pub dim: usize,
    pub pos: [i32; 3],
}

impl HoseFluids {
    /// Runs `f` on the hose taken out of the world, with the level in place; the advancements
    /// its work earned, whether each was for lava. None while the hose or its level is gone.
    fn work<T>(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        f: impl FnOnce(&mut HoseLevel<'_, '_>, &mut create_engine::hose::Hose, bool, i64) -> T,
    ) -> Option<(T, Vec<bool>)> {
        let dimension = self.level.dimension().id(&*host).map(str::to_owned)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        let (dim, pos) = (self.dim, self.pos);
        let mut hose = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten()?;
        let hot = lv
            .level
            .dimension_type(&*lv.host)
            .is_some_and(|t| t.water_evaporates);
        let now = lv.game_time();
        let mut level = HoseLevel(&mut lv, Some(Vec::new()));
        let out = f(&mut level, &mut hose, hot, now);
        let worked = level.1.take().unwrap_or_default();
        put_hose(dim, pos, hose);
        Some((out, worked))
    }

    /// `getFluidInTank`: its tank's, else what the world below would give (`getDrainableFluid`).
    fn held(&self, host: &mut dyn crate::platform::ServerHost) -> Option<(Fluid, u32)> {
        let pos = self.pos;
        self.work(host, |level, hose, _, now| {
            if let Some(f) = hose.tank.fluid.filter(|_| hose.tank.amount > 0) {
                return Some((f, hose.tank.amount));
            }
            let root = hose.root(pos);
            let searching = hose.drainer.searching();
            let f = hose.drainer.drainable(level, pos, root, now);
            f.filter(|_| !searching)
                .map(|f| (f, create_engine::tank::BUCKET))
        })?
        .0
    }

    /// Enlists the hose in `tx` and has its work's advancements wait for the commit.
    fn write<T>(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        tx: &crate::platform::TransactionContext,
        f: impl FnOnce(&mut HoseLevel<'_, '_>, &mut create_engine::hose::Hose, bool, i64) -> T,
    ) -> Result<Option<T>, crate::platform::TransactionError<crate::platform::Overanswered>> {
        crate::glue::journal::StoreJournal::enlist(
            host,
            tx,
            self.dim,
            create_engine::journal::Store::Hose,
            self.pos,
        )?;
        let Some((out, worked)) = self.work(host, f) else {
            return Ok(None);
        };
        if !worked.is_empty() {
            let (level, pos) = (self.level, self.pos);
            super::handler::at_commit(host, tx, move |host| {
                let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
                    return;
                };
                let Some(mut lv) = ServerLevel::new(host, &dimension) else {
                    return;
                };
                for lava in &worked {
                    crate::glue::advancements::award_placer(&mut lv, pos, "hose_pulley");
                    if *lava {
                        crate::glue::advancements::award_placer(&mut lv, pos, "hose_pulley_lava");
                    }
                }
            })?;
        }
        Ok(Some(out))
    }
}

impl crate::platform::ResourceHandler<crate::platform::FluidResource> for HoseFluids {
    fn size(&self, _host: &mut dyn crate::platform::ServerHost) -> usize {
        1
    }
    fn resource(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        index: usize,
    ) -> Option<crate::platform::FluidResource> {
        let (fluid, amount) = self.held(host).filter(|_| index == 0)?;
        let stack = super::handler::stack_of(&*host, fluid, amount)?;
        Some(crate::platform::FluidResource::of(&stack))
    }
    fn amount(&self, host: &mut dyn crate::platform::ServerHost, index: usize) -> u32 {
        let held = self.held(host).filter(|_| index == 0);
        held.filter(|(f, _)| super::handler::stack_of(&*host, *f, 1).is_some())
            .map_or(0, |h| h.1)
    }
    fn capacity(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        index: usize,
        _resource: Option<&crate::platform::FluidResource>,
    ) -> u32 {
        if index == 0 {
            create_engine::hose::CAPACITY
        } else {
            0
        }
    }
    fn is_valid(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        index: usize,
        resource: &crate::platform::FluidResource,
    ) -> bool {
        index == 0 && super::handler::fluid_of(&*host, resource).is_some()
    }
    /// `HosePulleyFluidHandler.fill`.
    fn insert_at(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        tx: &crate::platform::TransactionContext,
        index: usize,
        resource: &crate::platform::FluidResource,
        amount: u32,
    ) -> Result<u32, crate::platform::TransactionError<crate::platform::Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(crate::platform::TransactionError::InvalidContext);
        }
        let Some(fluid) = super::handler::fluid_of(&*host, resource) else {
            return Ok(0);
        };
        if index != 0 || amount == 0 {
            return Ok(0);
        }
        let pos = self.pos;
        let took = self.write(host, tx, |level, hose, hot, now| {
            hose.fill(level, pos, fluid, amount, hot, now)
        })?;
        Ok(took.unwrap_or(0))
    }
    /// `HosePulleyFluidHandler.drain(resource)`.
    fn extract_at(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        tx: &crate::platform::TransactionContext,
        index: usize,
        resource: &crate::platform::FluidResource,
        amount: u32,
    ) -> Result<u32, crate::platform::TransactionError<crate::platform::Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(crate::platform::TransactionError::InvalidContext);
        }
        let Some(fluid) = super::handler::fluid_of(&*host, resource) else {
            return Ok(0);
        };
        if index != 0 || amount == 0 {
            return Ok(0);
        }
        let pos = self.pos;
        let out = self.write(host, tx, |level, hose, _, now| {
            hose.drain_of(level, pos, amount, Some(fluid), false, now)
        })?;
        Ok(out.flatten().map_or(0, |d| d.1))
    }
}

/// A hose taken out to work on the world goes back, ticking if it has something to do.
fn put_hose(dim: usize, pos: [i32; 3], hose: create_engine::hose::Hose) {
    with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        p.hoses.insert(pos, hose);
        p.hose_busy(pos);
    });
}

/// The world as a hose pulley sees it, through the level in place; with a list, the hose
/// works for a handler in a transaction, and its advancements wait in it for the commit
/// (whether each was lava).
struct HoseLevel<'l, 'a>(&'l mut ServerLevel<'a>, Option<Vec<bool>>);

impl create_engine::hose::Level for HoseLevel<'_, '_> {
    fn rules(&self) -> create_engine::hose::Rules {
        (&*config::rules()).into()
    }

    fn hose_worked(&mut self, hose: [i32; 3], lava: bool) {
        if let Some(worked) = &mut self.1 {
            worked.push(lava);
            return;
        }
        crate::glue::advancements::award_placer(self.0, hose, "hose_pulley");
        if lava {
            crate::glue::advancements::award_placer(self.0, hose, "hose_pulley_lava");
        }
    }

    fn loaded(&self, p: [i32; 3]) -> bool {
        self.0.is_loaded(p)
    }

    fn space(&self, p: [i32; 3]) -> create_engine::hose::Space {
        use create_engine::hose::Space;
        let lv = &*self.0;
        let Some(state) = lv.block_state(p) else {
            return Space::Solid;
        };
        let name = state.block().name(&*lv.host);
        if crate::glue::is_air(&name) {
            return Space::Replaceable;
        }
        let fluid = world_fluid(lv, p);
        if let Some(w) = property(lv, p, "waterlogged") {
            return Space::Waterloggable(w == "true");
        }
        // A fluid's own block (`LiquidBlock`: its `level`).
        if let Some((fluid, source)) = fluid
            && property(lv, p, "level").is_some()
        {
            return Space::Liquid(fluid, source);
        }
        let open =
            crate::glue::block_shape(lv.level, &*lv.host, state, p, BlockShapeKind::Collision)
                .is_some_and(|s| s.is_empty());
        if let Some((fluid, _)) = fluid {
            return if open {
                Space::Holding(fluid)
            } else {
                Space::Solid
            };
        }
        // `canBeReplacedByFluid`: what doesn't block motion, but signs, ladders, sugar cane,
        // bubble columns, portals and structure voids.
        let kept = matches!(
            name.as_str(),
            "minecraft:sugar_cane"
                | "minecraft:nether_portal"
                | "minecraft:end_portal"
                | "minecraft:end_gateway"
                | "minecraft:structure_void"
        );
        if open && !kept {
            Space::Replaceable
        } else {
            Space::Solid
        }
    }

    fn passable(&self, p: [i32; 3]) -> bool {
        super::replaceable(self.0, p)
    }

    fn empty(&mut self, p: [i32; 3]) {
        let lv = &mut *self.0;
        let to = if property(lv, p, "waterlogged").is_some() {
            let meta = lv.host.block_states();
            lv.block_state(p)
                .and_then(|s| s.with(&meta, "waterlogged", "false").ok())
        } else {
            state_with(lv, "minecraft:air", &[])
        };
        if let Some(to) = to {
            lv.set_state(p, to, all());
        }
    }

    fn fill(&mut self, p: [i32; 3], fluid: Fluid) {
        let lv = &mut *self.0;
        if property(lv, p, "waterlogged").is_some() && fluid == Fluid::Water {
            let meta = lv.host.block_states();
            let to = lv
                .block_state(p)
                .and_then(|s| s.with(&meta, "waterlogged", "true").ok());
            if let Some(to) = to {
                lv.set_state(p, to, all());
            }
            return;
        }
        let Some(to) = super::fluid_block(lv, fluid, "0") else {
            return;
        };
        replace_block(lv, p, to);
    }

    fn effect(&mut self, p: [i32; 3], fluid: Fluid, fill: bool, fizz: bool) {
        // FluidHelper.getFillSound / getEmptySound, at 0.3 (FIRE_EXTINGUISH at 0.5 where
        // water boils away).
        let sound = match (fill, fluid == Fluid::Lava) {
            (true, false) => "minecraft:item.bucket.fill",
            (true, true) => "minecraft:item.bucket.fill_lava",
            (false, false) => "minecraft:item.bucket.empty",
            (false, true) => "minecraft:item.bucket.empty_lava",
        };
        let lv = &mut *self.0;
        let at = p.map(f64::from);
        lv.level.play_sound(
            &mut *lv.host,
            sound,
            at,
            SoundSource::Blocks,
            0.3,
            1.0,
            None,
        );
        if fizz {
            lv.level.play_sound(
                &mut *lv.host,
                "minecraft:block.fire.extinguish",
                at,
                SoundSource::Blocks,
                0.5,
                2.6,
                None,
            );
        }
        use create_engine::machine_fx::{SPLOOSH_RANGE, Told};
        let fluid = fluid.without_components().id().to_owned();
        let told = Told::Sploosh { pos: p, fluid };
        crate::glue::processing::fx::tell_around(lv, p, SPLOOSH_RANGE, &told);
    }
}

/// `FluidFillingBehaviour.replaceBlock` (`Block.dropResources`): what the block held drops as
/// the fluid takes its place, without the break particles, sound or `block_destroy` event
/// `destroy_block` would add.
fn replace_block(lv: &mut ServerLevel<'_>, p: [i32; 3], to: crate::platform::BlockState) {
    let _ = lv.level.drop_resources(&mut *lv.host, p, None, None, false);
    lv.set_state(p, to, all());
}

/// After the pipes: all valves (`FluidValveBlockEntity.tick`), hose pulleys
/// given a speed or busy, whistles and their extensions, and what clients must see again.
/// Nothing runs without any.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    tick_hoses(lv);
    tick_whistles(lv);
    send_changes(lv);
}

pub(crate) fn tick_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let enabled = info_at(lv, pos)
        .filter(|(b, _)| *b == Block::FluidValve)
        .map(|(_, i)| i.enabled);
    if let Some(open) = with_world(|w| w.tick_fluid_entity(lv.dim, pos, enabled)).flatten() {
        let _ = crate::glue::items::wrench::switch_property(lv, pos, "enabled", flag(open));
    }
    super::pipes::tick_tank_states(lv);
}

fn tick_hoses(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let (speeds, busy) = with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        (
            std::mem::take(&mut p.hose_speeds),
            if p.hose_busy.is_empty() {
                Vec::new()
            } else {
                p.hose_busy.clone()
            },
        )
    })
    .unwrap_or_default();
    if speeds.is_empty() && busy.is_empty() {
        return;
    }
    let now = lv.game_time();
    for (pos, speed) in speeds {
        let Some(mut hose) = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten()
        else {
            continue;
        };
        let level = HoseLevel(lv, None);
        let offset = hose.offset;
        hose.speed_changed(&level, pos, speed, now);
        if hose.offset != offset {
            with_world(|w| w.mark_unsaved(dim, pos));
        }
        settle_hose(dim, pos, hose, true);
    }
    for pos in busy {
        let Some(mut hose) = with_world(|w| w.dims[dim].plumbing.hoses.remove(&pos)).flatten()
        else {
            continue;
        };
        let (block, moving) = (hose.offset.ceil() as i32, hose.moving);
        hose.tick(&mut HoseLevel(lv, None), pos, now);
        let moved = hose.offset.ceil() as i32 != block || hose.moving != moving;
        with_world(|w| {
            if moved {
                w.mark_unsaved(dim, pos);
            }
            if !hose.busy() {
                w.dims[dim].plumbing.hose_busy.retain(|p| *p != pos);
            }
        });
        settle_hose(dim, pos, hose, moved);
    }
}

/// A hose back in place: clients see it again when it `changed`, and it ticks while busy.
fn settle_hose(dim: usize, pos: [i32; 3], hose: create_engine::hose::Hose, changed: bool) {
    with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        if changed {
            p.hose_changes.push(pos);
        }
        p.hoses.insert(pos, hose);
        p.hose_busy(pos);
    });
}

/// What a client draws `stack` by in a smart pipe's slot: its item, a potion's with what colours
/// it ([`Potion::shown_item`]).
fn shown_item(host: &dyn Host, stack: &ItemStack) -> String {
    items::potion_name(host, stack)
        .and_then(|name| Potion::of_item(&name))
        .map_or_else(|| items::id_of(host, stack), Potion::shown_item)
}

/// Creative tanks shown as full tanks of their fluid (`FluidTankRenderer`), hoses and smart
/// pipes' filters (`FILTER`: the slot's item, empty for none), to their block entities' clients
/// when they changed.
fn send_changes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let filters = with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        let mut v = std::mem::take(&mut p.filter_changes);
        v.sort();
        v.dedup();
        v.into_iter()
            .map(|q| (q, p.filters.get(&q).cloned()))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    for (pos, filter) in filters {
        if !lv.is_loaded(pos) {
            continue;
        }
        let Some(entity) = super::shown_entity(lv, pos) else {
            continue;
        };
        let item = filter
            .and_then(|f| filters::filter_stack(&*lv.host, &f))
            .map_or_else(String::new, |s| shown_item(&*lv.host, &s));
        let data = Compound::from([(FILTER.into(), Tag::String(item.as_str().into()))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
    let (tanks, hoses) = with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        let take = |v: &mut Vec<[i32; 3]>| {
            let mut v = std::mem::take(v);
            v.sort();
            v.dedup();
            v
        };
        (take(&mut p.creative_changes), take(&mut p.hose_changes))
    })
    .unwrap_or_default();
    // Each controller as a tank full of its fluid (`getFluidAmount` is its capacity), the other
    // blocks as no tank.
    for pos in tanks {
        let m = with_world(|w| w.dims[dim].creative_tanks.multis.get(&pos).copied())
            .flatten()
            .map(|m| Multi {
                tank: Tank {
                    fluid: m.tank.fluid,
                    amount: if m.tank.fluid.is_some() {
                        m.capacity(create_engine::tank::block_capacity(&config::rules()))
                    } else {
                        0
                    },
                },
                ..m
            });
        super::set_shown_tank(lv, pos, m.as_ref(), None);
    }
    let now = lv.game_time();
    for pos in hoses {
        let shown = with_world(|w| {
            let h = w.dims[dim].plumbing.hoses.get(&pos)?;
            Some((h.offset, if h.moving { h.movement() } else { 0.0 }))
        })
        .flatten();
        let Some(entity) = super::shown_entity(lv, pos) else {
            continue;
        };
        let v = shown.map_or_else(Vec::new, |(offset, per_tick)| {
            vec![
                Tag::Float(offset.to_bits()),
                Tag::Float(per_tick.to_bits()),
                Tag::Long(now),
            ]
        });
        let data = Compound::from([(HOSE.into(), Tag::List(v))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// `WrenchItem` on a fluid pipe, glass pipe or encased pipe (`onWrenched`); true when it
/// was one. A straight pipe (or, bent, the axis of the face centre nearest the click at
/// `point`, across the clicked face) becomes a glass pipe; a glass pipe a plain one again;
/// an encased pipe loses its casing. A wrench on the pipe's own axis passes.
pub(super) fn wrench_pipe(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    clicked: Dir,
    point: [f64; 3],
) -> bool {
    let Some((_, info)) = info_at(lv, pos) else {
        return false;
    };
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    match block {
        Block::FluidPipe => {
            let sides = pipe_sides_of(lv, state);
            let axis = create_engine::fluids::straight_axis(sides).or_else(|| {
                let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
                let dist = |d: &Dir| {
                    let o = d.offset();
                    (0..3)
                        .map(|i| (local[i] - (0.5 + f64::from(o[i]) * 0.5)).powi(2))
                        .sum::<f64>()
                };
                Dir::ALL
                    .into_iter()
                    .filter(|d| d.axis() != clicked.axis())
                    .min_by(|a, b| dist(a).total_cmp(&dist(b)))
                    .map(|d| d.axis())
            });
            // `PASS`: nothing happens.
            let Some(axis) = axis.filter(|a| *a != clicked.axis()) else {
                return true;
            };
            let props = [
                ("axis", axis_name(axis)),
                ("waterlogged", flag(info.waterlogged)),
            ];
            let next = super::super::states::replacement_state(&*lv.host, state, &props)
                .or_else(|| state_with(lv, "create:glass_fluid_pipe", &props));
            if let Some(next) = next {
                super::pipes::replace_pipe_state(lv, pos, next);
            }
            true
        }
        // AxisPipeBlock.toRegularPipe: open both ways along its axis, then connected as a pipe
        // (`updateBlockState`, preferring the axis' positive end), waterlogging kept.
        Block::GlassFluidPipe => {
            let Some(axis) = info.axis else {
                return true;
            };
            let props: Vec<(&str, &str)> = Dir::ALL
                .into_iter()
                .map(|d| (dir_name(d), flag(d.axis() == axis)))
                .chain([("waterlogged", flag(info.waterlogged))])
                .collect();
            let next = super::super::states::replacement_state(&*lv.host, state, &props)
                .or_else(|| state_with(lv, "create:fluid_pipe", &props));
            if let Some(next) = next {
                super::pipes::replace_pipe_state(lv, pos, next);
                connect_pipe(lv, pos, Some(Dir::from_axis(axis, true)));
            }
            true
        }
        // EncasedPipeBlock.onWrenched: a pipe with its sides, connected again preferring the
        // first open side.
        Block::EncasedFluidPipe => {
            // `levelEvent(PARTICLES_DESTROY_BLOCK, pos, Block.getId(state))`: the encased
            // pipe's.
            if let Some(own) = lv.block_state(pos) {
                lv.destroy_effect(pos, own);
            }
            let sides = pipe_sides_of(lv, state);
            let first = Dir::ALL
                .into_iter()
                .find(|d| sides & d.bit() != 0)
                .unwrap_or(Dir::Up);
            let props: Vec<(&str, &str)> = Dir::ALL
                .into_iter()
                .map(|d| (dir_name(d), flag(sides & d.bit() != 0)))
                .collect();
            let next = super::super::states::replacement_state(&*lv.host, state, &props)
                .or_else(|| state_with(lv, "create:fluid_pipe", &props));
            if let Some(next) = next {
                lv.set_state(pos, next, all());
                connect_pipe(lv, pos, Some(first));
            }
            true
        }
        _ => false,
    }
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

/// `WrenchItem` on a whistle or extension: its size cycles
/// (`getRotatedBlockState`), an extension's whistle's; the extensions follow (`updateShape`).
/// True when it was one.
pub(super) fn wrench_whistle(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block) -> bool {
    let root = match block {
        Block::SteamWhistle => Some(pos),
        Block::SteamWhistleExtension => whistle_root(lv, pos),
        _ => return false,
    };
    let Some(root) = root else {
        return true;
    };
    let Some(size) = info_at(lv, root).and_then(|(_, i)| i.size) else {
        return true;
    };
    lv.set_property(root, "size", size.cycled().name(), all());
    true
}

/// The stack of extensions on a whistle (`findRoot` from an extension): the first block below
/// that is no extension.
fn whistle_root(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<[i32; 3]> {
    let mut at = [pos[0], pos[1] - 1, pos[2]];
    for _ in 0..64 {
        match info_at(lv, at).map(|(b, _)| b) {
            Some(Block::SteamWhistleExtension) => at[1] -= 1,
            Some(Block::SteamWhistle) => return Some(at),
            _ => return None,
        }
    }
    None
}

/// An extension's shape at `height` above `root`, if one is there.
fn extension_above(
    lv: &ServerLevel<'_>,
    root: [i32; 3],
    height: i32,
) -> Option<create_engine::whistle::Shape> {
    match info_at(lv, [root[0], root[1] + height, root[2]]) {
        Some((Block::SteamWhistleExtension, i)) => i.extender,
        _ => None,
    }
}

fn tick_whistles(lv: &mut ServerLevel<'_>) {
    use create_engine::whistle;
    let dim = lv.dim;
    // Whistles and extensions that may no longer stand break with their drops (`updateShape`,
    // `canSurvive`); extensions join the one above (`double_connected`) or leave it.
    let (support, extensions) = with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        (
            std::mem::take(&mut p.whistle_support),
            std::mem::take(&mut p.extension_checks),
        )
    })
    .unwrap_or_default();
    for pos in support {
        let Some(Some(a)) = (match info_at(lv, pos) {
            Some((Block::SteamWhistle, i)) => Some(i.facing.map(|f| whistle::attached(i.wall, f))),
            _ => None,
        }) else {
            continue;
        };
        let held = matches!(
            info_at(lv, offset(pos, a)).map(|(b, _)| b),
            Some(Block::FluidTank | Block::CreativeFluidTank)
        );
        if !held {
            lv.destroy_block(pos, true);
        }
    }
    let mut roots = Vec::new();
    for pos in extensions {
        let Some(shape) = (match info_at(lv, pos) {
            Some((Block::SteamWhistleExtension, i)) => i.extender,
            _ => None,
        }) else {
            // Gone: the whistle below counts its pitch again.
            if let Some(root) = whistle_root(lv, pos) {
                roots.push(root);
            }
            continue;
        };
        let (below_whistle, below_ext, below_size) = match info_at(lv, [pos[0], pos[1] - 1, pos[2]])
        {
            Some((Block::SteamWhistle, i)) => (true, None, i.size),
            Some((Block::SteamWhistleExtension, i)) => (false, i.extender, i.size),
            _ => (false, None, None),
        };
        if !whistle::extension_survives(below_whistle, below_ext) {
            lv.destroy_block(pos, true);
            continue;
        }
        let above = extension_above(lv, pos, 1).is_some();
        let want = whistle::connected(shape, above);
        if want != shape {
            lv.set_property(pos, "shape", want.name(), all());
        }
        if let Some(size) = below_size {
            lv.set_property(pos, "size", size.name(), all());
        }
        if let Some(root) = whistle_root(lv, pos) {
            roots.push(root);
        }
    }
    with_world(|w| w.dims[dim].plumbing.whistle_checks.extend(roots));
    // `updatePitch`.
    for pos in with_world(|w| w.take_whistle_checks(dim)).unwrap_or_default() {
        let pitch = whistle::pitch(|h| extension_above(lv, pos, h));
        let changed = with_world(|w| {
            let p = &mut w.dims[dim].plumbing;
            if let Some(wh) = p.whistles.get_mut(&pos)
                && wh.pitch != pitch
            {
                wh.pitch = pitch;
                // A sounding whistle changes its note at once.
                wh.replay_in = 0;
                p.sound_checks.push(pos);
                return true;
            }
            false
        });
        if changed == Some(true) {
            crate::glue::advancements::pipe_organ(lv, pos);
        }
    }
    // Whose sound may have started or stopped, and those sounding (`tickAudio`).
    let mut look = with_world(|w| w.take_sound_checks(dim)).unwrap_or_default();
    look.extend(with_world(|w| w.dims[dim].plumbing.whistling.clone()).unwrap_or_default());
    look.sort();
    look.dedup();
    for pos in look {
        let Some((powered, size)) = (match info_at(lv, pos) {
            Some((Block::SteamWhistle, i)) => Some((i.powered, i.size.unwrap_or_default())),
            _ => None,
        }) else {
            continue;
        };
        if powered {
            crate::glue::advancements::award_placer(lv, pos, "steam_whistle");
        }
        let Some((sounds, mut wh)) = with_world(|w| {
            let sounds = whistle::sounds(powered, w.whistle_boiler(dim, pos));
            Some((sounds, *w.dims[dim].plumbing.whistles.get(&pos)?))
        })
        .flatten() else {
            continue;
        };
        let at = pos.map(|v| f64::from(v) + 0.5);
        if sounds {
            if !wh.sounding {
                // WHISTLE_CHIFF as it starts, `maxVolume * .175`.
                let p = whistle::chiff_pitch(size, wh.pitch);
                lv.level.play_sound(
                    &mut *lv.host,
                    "create:chiff",
                    at,
                    SoundSource::Records,
                    0.175,
                    p,
                    None,
                );
            }
            if wh.replay_in == 0 {
                let p = whistle::sound_pitch(wh.pitch);
                lv.level.play_sound(
                    &mut *lv.host,
                    size.sound(),
                    at,
                    SoundSource::Records,
                    1.0,
                    p,
                    None,
                );
                wh.replay_in = whistle::replay_ticks(wh.pitch);
            } else {
                wh.replay_in -= 1;
            }
            wh.sounding = true;
        } else if wh.sounding {
            // `fadeOut`: the loop stops (every whistle of that sound; the others start theirs
            // again at once).
            lv.host
                .commands()
                .run_command(&format!("stopsound @a record {}", size.sound()));
            wh.sounding = false;
            wh.replay_in = 0;
            with_world(|w| {
                let p = &mut w.dims[dim].plumbing;
                for o in p.whistling.clone() {
                    if let Some(other) = p.whistles.get_mut(&o) {
                        other.replay_in = 0;
                    }
                }
            });
        }
        let was = with_world(|w| {
            let p = &mut w.dims[dim].plumbing;
            let was = p.whistles.insert(pos, wh).is_some_and(|o| o.sounding);
            p.whistling.retain(|q| *q != pos);
            if wh.sounding {
                p.whistling.push(pos);
            }
            was
        })
        .unwrap_or(false);
        if was != wh.sounding
            && let Some(entity) = super::shown_entity(lv, pos)
        {
            // `WhistleBlockEntity.tick`'s `powered` on its clients, and since when.
            let v = vec![i32::from(wh.sounding), lv.game_time() as i32];
            let data = Compound::from([(WHISTLE.into(), Tag::IntArray(v))]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

/// The key of whether a whistle blows, and the game time it started or stopped, in its block
/// entity's data for its clients (`WhistleRenderer`'s mouth).
pub const WHISTLE: &str = "Whistle";

/// The key of a smart pipe's filter item in its block entity's data, for its clients.
pub const FILTER: &str = "PipeFilter";

/// Smart pipe filters (x, y, z, fluid; 255: none, and their items under `filter_items`), hoses
/// (x, y, z, offset × 1000, fluid, amount) and creative tanks (x, y, z, fluid; 255: none) an
/// older version saved with a column, under `create_fluids`.
const KEY: &str = "create_fluids";

/// What an older version saved with a column, before its blocks are found (they take it back
/// when they are).
pub(super) fn chunk_load(host: &dyn Host, dim: usize, data: &Compound) {
    let Some(Tag::Compound(own)) = data.get(&KEY.into()) else {
        return;
    };
    let ints = |k: &str| match own.get(&k.into()) {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    };
    let keys = super::fluid_keys(own, KEY);
    let fluid = |i: i32| create_engine::tank::Codes::fluid(&keys, i);
    let pipes = ints("filters");
    let filter_items: Vec<String> = match own.get(&"filter_items".into()) {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| match t {
                Tag::String(s) => s.to_string_lossy(),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let hoses = ints("hoses");
    let creative = ints("creative_tanks");
    let multis = ints("creative_multis");
    let pipes: Vec<_> = pipes
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            // Saved before the slot's item was: its fluid's bucket.
            let item = filter_items
                .get(i)
                .map(String::as_str)
                .or_else(|| fluid(c[3]).and_then(Fluid::bucket))?;
            let filter = filters::filter_named(host, item)?;
            Some(([c[0], c[1], c[2]], filter))
        })
        .collect();
    with_world(|w| {
        let p = &mut w.dims[dim].plumbing;
        for (pos, filter) in pipes {
            p.filters.insert(pos, filter);
            p.filter_changes.push(pos);
        }
        for c in hoses.as_chunks::<6>().0 {
            let tank = Tank {
                fluid: fluid(c[4]),
                amount: c[5].clamp(0, create_engine::hose::MOST as i32) as u32,
            };
            let saved = SavedHose::new((c[3].max(0) as f32) / 1000.0, tank);
            p.hose_saved.insert([c[0], c[1], c[2]], saved);
        }
        for c in creative.as_chunks::<4>().0 {
            p.creative_saved.insert([c[0], c[1], c[2]], fluid(c[3]));
        }
        let multis = multis.as_chunks::<6>().0.iter().map(|c| {
            let m = Multi {
                width: c[3].clamp(1, MAX_WIDTH) as u8,
                height: c[4].clamp(1, MAX_HEIGHT) as u8,
                window: c[5] != 0,
                tank: Tank::default(),
            };
            ([c[0], c[1], c[2]], m)
        });
        w.load_creative_tanks(dim, multis);
    });
}

/// `WhistleBlock.useItemOn` with a whistle in hand: the stack on the whistle (or the clicked
/// extension's whistle) grows by an extension, or its top one doubles (`incrementSize`), with
/// copper's sounds at the new piece's note. True when it was a whistle's stack.
pub(super) fn grow_whistle_at(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block) -> bool {
    use create_engine::whistle::Grow;
    let root = match block {
        Block::SteamWhistle => Some(pos),
        _ => whistle_root(lv, pos),
    };
    let Some(root) = root else {
        return true;
    };
    let Some(size) = info_at(lv, root).and_then(|(_, i)| i.size) else {
        return true;
    };
    let grow = create_engine::whistle::grow(
        |h| extension_above(lv, root, h),
        |h| super::replaceable(lv, [root[0], root[1] + h, root[2]]),
    );
    let (height, pitch) = match grow {
        Some(Grow::Double(h, p)) => {
            lv.set_property([root[0], root[1] + h, root[2]], "shape", "double", all());
            (h, p)
        }
        Some(Grow::Place(h, p)) => {
            let props = [("shape", "single"), ("size", size.name())];
            if let Some(s) = state_with(lv, "create:steam_whistle_extension", &props) {
                lv.set_state([root[0], root[1] + h, root[2]], s, all());
            }
            (h, p)
        }
        None => return true,
    };
    let at = [root[0], root[1] + height, root[2]].map(f64::from);
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.note_block.xylophone",
        at,
        SoundSource::Blocks,
        0.25,
        pitch,
        None,
    );
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.copper.hit",
        at,
        SoundSource::Blocks,
        1.0,
        pitch,
        None,
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;

    static COPPER_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();
    static OTHER_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();

    /// A smart pipe's properties.
    const SMART: crate::glue::states::tests::Props = &[
        ("face", &["floor", "wall", "ceiling"]),
        ("facing", &["north", "south", "west", "east"]),
        ("waterlogged", &["false", "true"]),
    ];

    /// A copper smart pipe acting as Create's with the type `mymod:copper`, and another type,
    /// `mymod:other`, that `acts_as` wasn't given.
    fn copper_smart_pipe_and_another_type(r: &mut dyn crate::platform::Registrar) {
        let copper = r
            .block_entity_type("mymod:copper")
            .blocks(&["mymod:copper_smart_pipe"])
            .build();
        let other = r
            .block_entity_type("mymod:other")
            .blocks(&["mymod:copper_smart_pipe"])
            .build();
        let _ = COPPER_KIND.set(copper);
        let _ = OTHER_KIND.set(other);
        assert_eq!(
            crate::glue::states::add_alias(r, "mymod:copper_smart_pipe", Block::SmartFluidPipe),
            Ok(())
        );
        crate::glue::kinetics::attach_to_alias(r, &copper);
    }

    /// What Create shows of a pipe (its filter here; its flows and rims alike) goes into the
    /// block entity of the type given to `acts_as` alone: another type's data is that mod's.
    #[test]
    fn a_pipe_s_filter_is_shown_only_by_the_block_entity_type_given_to_acts_as() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::platform::{Compound, Tag};
        isolated_assembly(
            "glue::fluids::plumbing::tests::a_pipe_s_filter_is_shown_only_by_the_block_entity_type_given_to_acts_as",
            || {
                const PIPE: &str =
                    "mymod:copper_smart_pipe[face=floor,facing=north,waterlogged=false]";
                let mut extra =
                    crate::glue::states::tests::every_state("create:smart_fluid_pipe", SMART, &[]);
                extra.extend(crate::glue::states::tests::every_state(
                    "mymod:copper_smart_pipe",
                    SMART,
                    &[],
                ));
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, copper_smart_pipe_and_another_type);
                let (kept, other) = ([0, 64, 0], [2, 64, 0]);
                for (pos, kind) in [(kept, &COPPER_KIND), (other, &OTHER_KIND)] {
                    s.place(pos, PIPE);
                    s.set_entity_kind(pos, *kind.get().unwrap());
                    s.entity_data
                        .insert(pos, Compound::from([("Custom".into(), Tag::Int(1))]));
                }
                crate::glue::world::with_test_world(world, || {
                    {
                        let mut lv = s.level();
                        assert!(crate::glue::fluids::shown_entity(&lv, kept).is_some());
                        assert!(crate::glue::fluids::shown_entity(&lv, other).is_none());
                        for pos in [kept, other] {
                            let coal = Some("minecraft:coal".into());
                            super::super::clicks::set_smart_pipe_filter(&mut lv, pos, coal);
                        }
                        send_changes(&mut lv);
                    }
                    let shown = |pos| s.entity_data[&pos].get(&FILTER.into()).cloned();
                    assert_eq!(shown(kept), Some(Tag::String("minecraft:coal".into())));
                    // The other type keeps its own data only.
                    assert_eq!(shown(other), None);
                    assert_eq!(s.entity_data[&other].len(), 1);
                });
            },
        );
    }

    /// What clients are sent of a filter fits an NBT string whatever the item holds, and gives
    /// the picture in the slot.
    #[test]
    fn a_filter_of_any_size_is_shown_by_its_item() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::fluids::plumbing::tests::a_filter_of_any_size_is_shown_by_its_item",
            || {
                const PIPE: &str =
                    "create:smart_fluid_pipe[face=floor,facing=north,waterlogged=false]";
                const BOOK: &str = "minecraft:written_book";
                const POTION: &str = "minecraft:potion";
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(PIPE, 0)],
                    &["create:filter", BOOK, POTION, "minecraft:coal"],
                    |_| {},
                );
                let pos = [0, 64, 0];
                s.place(pos, PIPE);
                s.stand_entity(pos);
                s.entity_data.insert(pos, Compound::new());
                let book = s.long_book();
                let potion = |s: &TestServer, entries: &[(&str, Tag)], more: &[(&str, Tag)]| {
                    let map = |e: &[(&str, Tag)]| -> Compound {
                        e.iter().map(|(k, v)| ((*k).into(), v.clone())).collect()
                    };
                    let mut patch = map(more);
                    let contents = Tag::Compound(map(entries));
                    patch.insert(items::POTION_CONTENTS.into(), contents);
                    let mut stack = s.stack(POTION, 1);
                    stack.set_components(patch).unwrap();
                    stack
                };
                let long = || Tag::String("n".repeat(40_000).as_str().into());
                let swift = ("potion", Tag::String("minecraft:swiftness".into()));
                let effect = Compound::from([
                    ("id".into(), Tag::String("minecraft:speed".into())),
                    ("duration".into(), Tag::Int(200)),
                ]);
                let effects = Tag::List(vec![Tag::Compound(effect); 4000]);
                let brewed = potion(&s, std::slice::from_ref(&swift), &[]);
                let lore = [
                    ("minecraft:custom_name", long()),
                    ("minecraft:lore", long()),
                ];
                let of_swiftness = Some("minecraft:potion|minecraft:swiftness");
                let cases = [
                    (Some(s.stack("minecraft:coal", 1)), Some("minecraft:coal")),
                    (Some(book.clone()), Some(BOOK)),
                    (Some(s.filter_of_items(&[book])), Some("create:filter")),
                    (Some(brewed), of_swiftness),
                    (
                        Some(potion(&s, std::slice::from_ref(&swift), &lore)),
                        of_swiftness,
                    ),
                    (
                        Some(potion(&s, &[swift.clone(), ("custom_name", long())], &[])),
                        None,
                    ),
                    (Some(potion(&s, &[("custom_effects", effects)], &[])), None),
                    (None, Some("")),
                ];
                crate::glue::world::with_test_world(world, || {
                    for (n, (stack, want)) in cases.into_iter().enumerate() {
                        let filter = stack.as_ref().map(|i| filters::filter_of(&s, i));
                        let mut lv = s.level();
                        super::super::clicks::set_smart_pipe_filter(&mut lv, pos, filter);
                        send_changes(&mut lv);
                        let data = s.entity_data[&pos].clone();
                        let Some(Tag::String(shown)) = data.get(&FILTER.into()) else {
                            panic!("{n}: nothing shown");
                        };
                        let shown = shown.to_string_lossy();
                        assert!(Tag::Compound(data).to_network_bytes().is_ok(), "{n}");
                        if let Some(want) = want {
                            assert_eq!(shown, want, "{n}");
                        }
                        // The client's way back, and the potion's colour.
                        let drawn = items::stack_of(&s, &shown, 1);
                        assert_eq!(
                            drawn.as_ref().map(|d| d.item()),
                            stack.as_ref().map(|i| i.item()),
                            "{n}"
                        );
                        let colour = |i: &ItemStack| {
                            Potion::of_item(&items::potion_name(&s, i)?).map(Potion::color)
                        };
                        assert_eq!(
                            drawn.as_ref().map(colour),
                            stack.as_ref().map(colour),
                            "{n}"
                        );
                    }
                });
            },
        );
    }

    #[test]
    fn a_hose_is_shown_only_by_the_block_entity_type_given_to_acts_as() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::fluids::plumbing::tests::a_hose_is_shown_only_by_the_block_entity_type_given_to_acts_as",
            || {
                let props: crate::glue::states::tests::Props =
                    &[("facing", &["north", "south", "west", "east"])];
                let extra: Vec<_> = ["create:hose_pulley", "mymod:pulley"]
                    .into_iter()
                    .flat_map(|name| crate::glue::states::tests::every_state(name, props, &[]))
                    .collect();
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    let mut kind =
                        |name: &str| r.block_entity_type(name).blocks(&["mymod:pulley"]).build();
                    let _ = COPPER_KIND.set(kind("mymod:copper"));
                    let _ = OTHER_KIND.set(kind("mymod:other"));
                    crate::glue::states::add_alias(r, "mymod:pulley", Block::HosePulley).unwrap();
                    crate::glue::kinetics::attach_to_alias(r, COPPER_KIND.get().unwrap());
                });
                let (kept, other) = ([0, 64, 0], [2, 64, 0]);
                for (pos, kind) in [(kept, &COPPER_KIND), (other, &OTHER_KIND)] {
                    s.place(pos, "mymod:pulley[facing=north]");
                    s.set_entity_kind(pos, *kind.get().unwrap());
                    s.entity_data.insert(pos, Compound::new());
                }
                crate::glue::world::with_test_world(world, || {
                    for pos in [kept, other] {
                        settle_hose(0, pos, Default::default(), true);
                    }
                    send_changes(&mut s.level());
                    assert!(s.entity_data[&kept].contains_key(&HOSE.into()));
                    assert!(s.entity_data[&other].is_empty());
                });
            },
        );
    }

    #[test]
    fn a_filled_over_block_drops_its_resources_without_breaking() {
        let mut server =
            TestServer::with_states(&[("minecraft:torch", 1), ("minecraft:water[level=0]", 0)]);
        server.place([0, 1, 0], "minecraft:torch");
        let water = server.state("minecraft:water[level=0]");
        {
            let mut lv = server.level();
            replace_block(&mut lv, [0, 1, 0], water);
        }
        assert_eq!(
            server.dropped_items,
            [([0.5, 1.5, 0.5], "minecraft:torch".to_owned())]
        );
        assert!(server.destroyed.is_empty(), "not destroy_block");
        assert_eq!(server.blocks.get(&[0, 1, 0]), Some(&water));
    }

    #[test]
    fn wrenching_pipe_aliases_uses_per_alias_replacement() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        use crate::glue::states::tests::{ENCASED_PIPE, PIPE, every_state};
        use crate::glue::trains::test_server::isolated_assembly;

        const GLASS: crate::glue::states::tests::Props = &[
            ("alt", &["false", "true"]),
            ("axis", &["x", "y", "z"]),
            ("waterlogged", &["false", "true"]),
        ];

        isolated_assembly(
            "glue::fluids::plumbing::tests::wrenching_pipe_aliases_uses_per_alias_replacement",
            || {
                let mut extra = every_state("create:fluid_pipe", PIPE, &[]);
                extra.extend(every_state("create:encased_fluid_pipe", ENCASED_PIPE, &[]));
                extra.extend(every_state("create:glass_fluid_pipe", GLASS, &[]));
                extra.extend(every_state("mymod:copper_pipe", PIPE, &[]));
                extra.extend(every_state("mymod:copper_encased_pipe", ENCASED_PIPE, &[]));
                extra.extend(every_state("mymod:copper_glass_pipe", GLASS, &[]));

                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let kind = r
                        .block_entity_type("mymod:pipes")
                        .blocks(&[
                            "mymod:copper_pipe",
                            "mymod:copper_encased_pipe",
                            "mymod:copper_glass_pipe",
                        ])
                        .build();
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:copper_encased_pipe",
                            &kind,
                            "create:encased_fluid_pipe",
                            AliasOptions::new().with_replacement("mymod:copper_pipe"),
                        ),
                        Ok(())
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:copper_glass_pipe",
                            &kind,
                            "create:glass_fluid_pipe",
                            AliasOptions::new().with_replacement("mymod:copper_pipe"),
                        ),
                        Ok(())
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:copper_pipe",
                            &kind,
                            "create:fluid_pipe",
                            AliasOptions::new().with_replacement("mymod:copper_glass_pipe"),
                        ),
                        Ok(())
                    );
                });

                crate::glue::world::with_test_world(world, || {
                    let flags = crate::glue::server::update_all();
                    let at_encased = [0, 64, 0];
                    let at_glass = [2, 64, 0];
                    let at_pipe = [4, 64, 0];

                    let encased_state = s.state(
                        "mymod:copper_encased_pipe[down=false,east=true,north=false,south=false,up=false,west=true]",
                    );
                    let glass_state =
                        s.state("mymod:copper_glass_pipe[alt=false,axis=x,waterlogged=false]");
                    let pipe_state = s.state(
                        "mymod:copper_pipe[down=false,east=true,north=false,south=false,up=false,waterlogged=false,west=true]",
                    );
                    assert!(s.level().set_state(at_encased, encased_state, flags));
                    assert!(s.level().set_state(at_glass, glass_state, flags));
                    assert!(s.level().set_state(at_pipe, pipe_state, flags));

                    let mut lv = s.level();
                    assert!(wrench_pipe(
                        &mut lv,
                        at_encased,
                        Block::EncasedFluidPipe,
                        Dir::North,
                        [0.5, 64.5, 0.5],
                    ));
                    assert!(wrench_pipe(
                        &mut lv,
                        at_glass,
                        Block::GlassFluidPipe,
                        Dir::North,
                        [2.5, 64.5, 0.5],
                    ));
                    assert!(wrench_pipe(
                        &mut lv,
                        at_pipe,
                        Block::FluidPipe,
                        Dir::North,
                        [4.5, 64.5, 0.5],
                    ));

                    assert_eq!(
                        s.blocks[&at_encased],
                        s.state("mymod:copper_pipe[down=false,east=true,north=false,south=false,up=false,waterlogged=false,west=true]")
                    );
                    assert_eq!(
                        s.blocks[&at_glass],
                        s.state("mymod:copper_pipe[down=false,east=true,north=false,south=false,up=false,waterlogged=false,west=true]")
                    );
                    assert_eq!(
                        s.blocks[&at_pipe],
                        s.state("mymod:copper_glass_pipe[alt=false,axis=x,waterlogged=false]")
                    );
                });
            },
        );
    }
}
