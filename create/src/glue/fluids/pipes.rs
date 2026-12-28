//! Pipes and pumps (`FluidPropagator`, `FluidNetwork`), boilers and steam engines, and tank
//! blocks' states.

use super::super::server::{ServerLevel, UPDATE_CLIENTS};
use super::super::world::with_world;
use super::{all, flag, info_at, plumbing, replaceable, state_with};
use crate::glue::items::filters;
use crate::glue::kinetics::dir_name;
use crate::glue::names::Named as _;
use crate::platform::{BlockState, Compound, HostBlockStates, Tag};
use create_engine::Block;
use create_engine::fluids::{self, Cell};
use create_engine::kinetics::Dir;
use create_engine::tank::Fluid;

/// What a block is to the pipes (`FluidPropagator`): a pipe and its open sides, a pump and its
/// facing, a fluid handler, open space a pipe may end in, or neither.
pub(super) fn pipe_cell(lv: &mut ServerLevel<'_>, p: [i32; 3]) -> Cell {
    pipe_cell_toward(lv, p, None)
}

/// [`pipe_cell`] of the block at `p` entered by way `toward` from a pipe: open space is an open
/// end only as `FluidPropagator.isOpenEnd` says, by its face toward the pipe. A block whose
/// `FLUIDS` answers on that face is a fluid handler (`FluidPropagator.hasFluidCapability`).
pub(super) fn pipe_cell_toward(lv: &mut ServerLevel<'_>, p: [i32; 3], toward: Option<Dir>) -> Cell {
    if !lv.is_loaded(p) {
        return Cell::Solid;
    }
    // Create's other blocks (its honey and chocolate among them) are open ends or not as any
    // block is (`isOpenEnd`).
    if let Some((block, info)) = info_at(lv, p) {
        match block {
            Block::FluidPipe => return Cell::Pipe(pipe_sides_at(lv, p)),
            Block::MechanicalPump => return info.facing.map_or(Cell::Solid, Cell::Pump),
            Block::FluidTank | Block::Spout | Block::ItemDrain | Block::Basin => {
                let side = toward.map(Dir::opposite);
                return if create_engine::fluid_handler::answers(block, side, None) {
                    Cell::Tank
                } else {
                    Cell::Solid
                };
            }
            b => {
                if let Some(cell) = plumbing::plumbing_cell(lv, b, &info, p) {
                    return cell;
                }
            }
        }
    }
    if super::reach::handler(lv, p, toward.map(Dir::opposite)).is_some() {
        return Cell::Tank;
    }
    if lv.block_state(p).is_some_and(|state| {
        fluids::vanilla_target(
            &state.block().name(&*lv.host),
            super::property(lv, p, "honey_level").is_some(),
        )
    }) {
        Cell::VanillaTarget
    } else if open_end(lv, p, toward) {
        Cell::Open
    } else {
        Cell::Solid
    }
}

/// `FluidPropagator.isOpenEnd` of a block that is no pipe, pump or Create fluid handler, entered
/// by way `toward`: a beehive or cauldron (`canProvideFluidWithoutCapability`); not a block with
/// a sturdy face toward the pipe (but what fans blow through) or another fluid handler; and
/// only what can be replaced (and broken) or waterlogged.
fn open_end(lv: &ServerLevel<'_>, p: [i32; 3], toward: Option<Dir>) -> bool {
    let Some(state) = lv.block_state(p) else {
        return false;
    };
    let name = state.block().name(&*lv.host);
    if fluids::vanilla_target(&name, super::property(lv, p, "honey_level").is_some()) {
        return true;
    }
    if let Some(d) = toward {
        use crate::platform::BlockFace;
        let face = match d.opposite() {
            Dir::Down => BlockFace::Down,
            Dir::Up => BlockFace::Up,
            Dir::North => BlockFace::North,
            Dir::South => BlockFace::South,
            Dir::West => BlockFace::West,
            Dir::East => BlockFace::East,
        };
        let sturdy =
            lv.level
                .block_face_sturdy(&*lv.host, p, face, crate::platform::SupportType::Full)
                == Some(true);
        if sturdy
            && crate::glue::block_in_tag(lv.host.tags(), state.block(), "create:fan_transparent")
                != Some(true)
        {
            return false;
        }
    }
    let unbreakable = lv
        .host
        .block_states()
        .destroy_speed(state)
        .is_some_and(|s| s == -1.0);
    (replaceable(lv, p) && !unbreakable) || super::property(lv, p, "waterlogged").is_some()
}

/// A pipe state's open sides (`Dir::bit`).
pub(super) fn pipe_sides_of(lv: &ServerLevel<'_>, state: BlockState) -> u8 {
    let meta = lv.host.block_states();
    Dir::ALL
        .into_iter()
        .filter(|d| state.property(&meta, dir_name(*d)).ok().flatten() == Some("true"))
        .fold(0, |m, d| m | d.bit())
}

pub(super) fn pipe_sides_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> u8 {
    lv.block_state(p).map_or(0, |s| pipe_sides_of(lv, s))
}

/// `FluidPipeBlock.updateBlockState` for the pipe at `pos`, written when it changes.
pub(super) fn connect_pipe(lv: &mut ServerLevel<'_>, pos: [i32; 3], preferred: Option<Dir>) {
    if info_at(lv, pos).map(|(b, _)| b) != Some(Block::FluidPipe)
        || crate::glue::decor::has_bracket(lv.dim, pos)
    {
        return;
    }
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let previous = pipe_sides_of(lv, state);
    let cells = Dir::ALL.map(|d| {
        let at = super::offset(pos, d);
        match pipe_cell_toward(lv, at, Some(d)) {
            Cell::Pipe(sides) => {
                fluids::joined_pipe(sides, crate::glue::decor::has_bracket(lv.dim, at))
            }
            cell => cell,
        }
    });
    let sides = fluids::pipe_sides(
        previous,
        |d| cells[d as usize],
        preferred.unwrap_or(Dir::North),
    );
    if sides == previous && preferred.is_none() {
        return;
    }
    let meta = lv.host.block_states();
    let mut next = state;
    for d in Dir::ALL {
        if let Ok(s) = next.with(&meta, dir_name(d), flag(sides & d.bit() != 0)) {
            next = s;
        }
    }
    if next != state {
        lv.set_state(pos, next, all());
    }
}

/// FluidTransportBehaviour.cacheFlows/loadFlows around a pipe representation change.
pub(super) fn replace_pipe_state(lv: &mut ServerLevel<'_>, pos: [i32; 3], state: BlockState) {
    let dim = lv.dim;
    let previous = with_world(|w| w.dims[dim].fluid_transport.pipes.remove(&pos)).flatten();
    lv.set_state(pos, state, all());
    if let Some(previous) = previous {
        with_world(|w| w.dims[dim].fluid_transport.pipes.insert(pos, previous));
    }
}

/// Apply queued updateShape notifications from committed world changes.
pub(crate) fn tick_pipe_shapes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut checks =
        with_world(|w| std::mem::take(&mut w.dims[dim].pipe_checks)).unwrap_or_default();
    checks.sort();
    checks.dedup();
    for p in checks {
        connect_pipe(lv, p, None);
    }
}

/// Initialize behaviours and process due invalidations before the shared walk.
pub(crate) fn tick_pipes(lv: &mut ServerLevel<'_>) {
    tick_pipe_shapes(lv);
    let dim = lv.dim;
    let positions = with_world(|w| w.fluid_transport_positions(dim)).unwrap_or_default();
    let mut transport =
        with_world(|w| std::mem::take(&mut w.dims[dim].fluid_transport)).unwrap_or_default();
    for p in positions {
        transport.register(
            p,
            pipe_cell(lv, p),
            with_world(|w| w.speed(dim, p)).flatten().unwrap_or(0.),
        );
    }
    transport.prepare(&mut TransportHost(lv));
    put_transport(dim, transport);
}

/// FluidTransportBehaviour.tick on this block entity's registration turn.
/// For valves this precedes the pointer's tick, as SmartBlockEntity.tick does.
pub(crate) fn tick_transport_pipe(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    if with_world(|w| w.dims[dim].fluid_transport.pipes.contains_key(&pos)) != Some(true) {
        return;
    }
    let mut transport =
        with_world(|w| std::mem::take(&mut w.dims[dim].fluid_transport)).unwrap_or_default();
    if let Some((a, b)) = transport.tick_pipe(&mut TransportHost(lv), pos) {
        crate::glue::advancements::award_placer(lv, pos, "cross_streams");
        lv.destroy_block(pos, true);
        transport.remove(pos);
        if let Some(state) =
            create_engine::open_end::flow_collision(a, b).and_then(|name| state_with(lv, name, &[]))
        {
            lv.set_state(pos, state, all());
        }
    }
    put_transport(dim, transport);
}
fn put_transport(dim: usize, mut transport: create_engine::fluids::runtime::Transport) {
    with_world(|w| {
        transport
            .changed
            .append(&mut w.dims[dim].fluid_transport.changed);
        w.dims[dim].fluid_transport = transport;
    });
}
pub(crate) fn finish_ticks(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    with_world(|w| {
        let positions = w.dims[dim]
            .fluid_transport
            .pipes
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for p in positions {
            w.mark_unsaved(dim, p);
        }
    });
    super::flows::send(lv);
    super::drawn::send(lv);
}

struct TransportHost<'a, 'b>(&'a mut ServerLevel<'b>);
use create_engine::fluids::{
    runtime::{Face, Host},
    transport::Source,
};
impl Host for TransportHost<'_, '_> {
    fn time(&self) -> i64 {
        self.0.game_time()
    }
    fn cell(&mut self, p: [i32; 3], d: Dir) -> Cell {
        pipe_cell_toward(self.0, p, Some(d))
    }
    fn loaded(&self, p: [i32; 3]) -> bool {
        self.0.is_loaded(p)
    }
    fn speed(&self, p: [i32; 3]) -> f32 {
        with_world(|w| w.speed(self.0.dim, p))
            .flatten()
            .unwrap_or(0.)
    }
    fn notifies_pipe_neighbours(&mut self, pos: [i32; 3]) -> bool {
        create_engine::fluids::notifies_pipe_neighbours(
            info_at(self.0, pos).map(|(b, _)| b),
            liquid_block(self.0, pos),
        )
    }

    fn filter_passes(&mut self, pos: [i32; 3], fluid: Fluid) -> bool {
        let dim = self.0.dim;
        let host = &*self.0.host;
        with_world(|w| filters::passes_fluid(host, w.dims[dim].plumbing.filters.get(&pos), fluid))
            .unwrap_or(false)
    }
    fn tank_fluids(&mut self, face: Face) -> Vec<Fluid> {
        let lv = &mut *self.0;
        let pos = face.connected();
        if !lv.is_loaded(pos) {
            return Vec::new();
        }
        if let Some(tanks) = super::fluid_handler_tanks(lv, pos) {
            return tanks
                .into_iter()
                .filter(|slot| slot.amount > 0)
                .filter_map(|slot| slot.fluid)
                .collect();
        }
        match super::reach::handler(lv, pos, Some(face.side.opposite())) {
            Some(h) => super::reach::fluids(lv, &h),
            None => Vec::new(),
        }
    }
    fn offer(
        &mut self,
        face: Face,
        source: &mut Source,
        n: u32,
        fluid: Option<Fluid>,
    ) -> Option<(Fluid, u32)> {
        let lv = &mut *self.0;
        let dim = lv.dim;
        let pos = face.connected();
        if !lv.is_loaded(pos) {
            return None;
        }
        if let Source::Open(open) = source {
            return open.drain(
                &mut super::open_end::Front {
                    lv,
                    pos,
                    down: face.side == Dir::Down,
                    pipe: face.pos,
                },
                n,
                fluid,
                false,
            );
        }
        if !matches!(source, Source::Handler(_)) {
            return None;
        }
        if let Some(offer) = plumbing::source(lv, pos, n, fluid) {
            return offer.filter(|(f, _)| fluid.is_none_or(|wanted| wanted == *f));
        }
        if let Some(offer) = with_world(|w| w.drain_fluids(dim, pos, fluid, n, false)).flatten() {
            return offer;
        }
        let handler = super::reach::handler(lv, pos, Some(face.side.opposite()))?;
        super::reach::drain(lv, &handler, fluid, n, false)
    }
    fn drain(&mut self, face: Face, source: &mut Source, fluid: Fluid, n: u32) -> u32 {
        let lv = &mut *self.0;
        let dim = lv.dim;
        let pos = face.connected();
        if !lv.is_loaded(pos) {
            return 0;
        }
        if let Source::Open(open) = source {
            return open
                .drain(
                    &mut super::open_end::Front {
                        lv,
                        pos,
                        down: face.side == Dir::Down,
                        pipe: face.pos,
                    },
                    n,
                    Some(fluid),
                    true,
                )
                .map_or(0, |(_, n)| n);
        }
        if plumbing::source(lv, pos, n, Some(fluid)).is_some() {
            return plumbing::take(lv, pos, n, fluid);
        }
        let took = with_world(|w| {
            let took = w.drain_fluids(dim, pos, Some(fluid), n, true)?;
            if took.is_some() {
                w.fluid_store_changed(dim, pos);
            }
            Some(took.map_or(0, |(_, n)| n))
        })
        .flatten();
        if let Some(took) = took {
            return took;
        }
        match super::reach::handler(lv, pos, Some(face.side.opposite())) {
            Some(h) => super::reach::drain(lv, &h, Some(fluid), n, true).map_or(0, |d| d.1),
            None => 0,
        }
    }
    fn fill(
        &mut self,
        face: Face,
        source: &mut Source,
        fluid: Fluid,
        n: u32,
        execute: bool,
    ) -> u32 {
        let lv = &mut *self.0;
        let pos = face.connected();
        let dim = lv.dim;
        if let Source::Open(open) = source {
            return open.fill(
                &mut super::open_end::Front {
                    lv,
                    pos,
                    down: face.side == Dir::Down,
                    pipe: face.pos,
                },
                fluid,
                n,
                execute,
            );
        }
        if execute {
            return fill_end(lv, face, fluid, n);
        }
        if let Some(took) = plumbing::simulate_sink(lv, pos, fluid, n) {
            return took;
        }
        if let Some(took) = with_world(|w| w.fill_fluids(dim, pos, fluid, n, false)).flatten() {
            return took;
        }
        match super::reach::handler(lv, pos, Some(face.side.opposite())) {
            Some(h) => super::reach::fill(lv, &h, fluid, n, false),
            None => 0,
        }
    }
    fn identity(&self, face: Face) -> [i32; 3] {
        with_world(|w| w.tank(self.0.dim, face.connected()).map(|(p, _)| p))
            .flatten()
            .unwrap_or(face.connected())
    }
    fn keep_alive(&mut self, face: Face) {
        crate::glue::contraptions::actors::pfi_keep_flow(self.0, face.connected());
    }
}

/// Up to `n` mB of `fluid` into the fluid handler `face` meets: a hose pulley's or creative
/// tank's sink, a portable fluid interface's, one of Create's stores
/// (`create_engine::fluid_handler`) or another block's `FLUIDS`. How much it took.
fn fill_end(lv: &mut ServerLevel<'_>, face: Face, fluid: Fluid, n: u32) -> u32 {
    let dim = lv.dim;
    let pos = face.connected();
    if let Some(took) = plumbing::sink(lv, pos, fluid, n) {
        return took;
    }
    let took = with_world(|w| {
        let took = w.fill_fluids(dim, pos, fluid, n, true)?;
        if took > 0 {
            w.fluid_store_changed(dim, pos);
        }
        Some(took)
    })
    .flatten();
    if let Some(took) = took {
        return took;
    }
    match super::reach::handler(lv, pos, Some(face.side.opposite())) {
        Some(h) => super::reach::fill(lv, &h, fluid, n, true),
        None => 0,
    }
}

pub(super) fn chunk_load(dim: usize, data: &Compound) {
    if let Some(Tag::List(records)) = data.get(&"Connections".into()) {
        for record in records {
            let Tag::Compound(d) = record else {
                continue;
            };
            let Some(Tag::IntArray(p)) = d.get(&"Pos".into()) else {
                continue;
            };
            let [x, y, z] = p.as_slice() else {
                continue;
            };
            if let Some(b) = super::connections::decode(d) {
                with_world(|w| w.dims[dim].fluid_transport.pipes.insert([*x, *y, *z], b));
            }
        }
    }
    if data.contains_key(&"Connections".into()) {
        return;
    }
    if let Some(Tag::IntArray(records)) = data.get(&"open_ends".into()) {
        let keys = super::fluid_keys(data, "open_ends");
        for c in records.as_chunks::<7>().0 {
            let side = Dir::ALL[c[3].clamp(0, 5) as usize];
            let pos = [c[0], c[1], c[2]];
            let tank = create_engine::tank::Codes::fluid(&keys, c[4])
                .filter(|_| c[5] > 0)
                .map(|f| (f, c[5] as u32));
            with_world(|w| {
                let pipe = w.dims[dim]
                    .fluid_transport
                    .pipes
                    .entry(pos)
                    .or_insert_with(|| {
                        create_engine::fluids::transport::FluidTransportBehaviour::new(side.bit())
                    });
                if pipe.connection(side).is_none() {
                    pipe.interfaces.push((side, Default::default()));
                }
                if let Some(connection) = pipe.connection(side) {
                    connection.set_source(Source::open(create_engine::open_end::OpenEnd {
                        tank,
                        pulling: c[6] != 0,
                    }));
                }
                w.dims[dim]
                    .fluid_transport
                    .changed
                    .push(create_engine::fluids::runtime::Change::Pipe(pos));
            });
        }
    }
}

/// Boilers and steam engines (`BoilerData.tick`, `SteamEngineBlockEntity.tick`): tanks whose
/// engines changed count them again, shafts in front of engines become powered shafts or plain
/// ones again, boilers whose heaters changed read them, and boilers sample their water supply.
/// Nothing runs without a boiler or a changed engine.
pub(super) fn tick_boilers(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changes = with_world(|w| {
        w.evaluate_boilers(dim);
        w.shaft_changes(dim)
    })
    .unwrap_or_default();
    for (pos, powered) in changes {
        // `SteamEngineBlock.isShaftValid`: Create's shaft and powered shaft only. Another mod's
        // shaft acting as Create's (`create::api::blocks::acts_as`) stays itself, unpowered.
        if lv
            .block_state(pos)
            .is_some_and(|s| crate::glue::states::aliased(s).is_some())
        {
            continue;
        }
        // `PoweredShaftBlock.getEquivalent` and its way back: axis and waterlogging kept.
        let axis = super::property(lv, pos, "axis").unwrap_or_default();
        let water = super::property(lv, pos, "waterlogged").unwrap_or_default();
        let name = if powered {
            "create:powered_shaft"
        } else {
            "create:shaft"
        };
        if let Some(state) = state_with(lv, name, &[("axis", &axis), ("waterlogged", &water)]) {
            lv.set_state(pos, state, all());
        }
    }
    for (tank, width) in with_world(|w| w.take_heat_checks(dim)).unwrap_or_default() {
        // `updateTemperature`: every block under the tank's bottom layer.
        let w = i32::from(width);
        let heats: Vec<f32> = (0..w)
            .flat_map(|x| (0..w).map(move |z| (x, z)))
            .map(|(x, z)| boiler_heater(lv, [tank[0] + x, tank[1] - 1, tank[2] + z]))
            .collect();
        with_world(|w| w.set_boiler_heat(dim, tank, &heats));
    }
    with_world(|w| w.tick_boilers(dim));
    crate::glue::advancements::boilers(lv);
}

/// The part on Create's tank blocks (`FluidTankBlock`, which the creative tank extends).
pub(super) struct TankShape;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for TankShape {
    /// `FluidTankBlock.updateShape`: the block below changing to another than the tank's own
    /// makes its boiler read its heat again at its next tick (the engine's `tank_shape_updated`).
    fn update_shape(
        &self,
        _level: &mut dyn crate::platform::LevelTicksHost,
        event: &mut crate::platform::UpdateShapeEvent,
    ) -> Option<BlockState> {
        let dim = super::super::world::level_index(event.dimension.key().id())?;
        let tank = [event.pos.x, event.pos.y, event.pos.z];
        let from = Dir::ALL[event.direction as usize];
        let same_block = event.neighbour.block() == event.state.block();
        with_world(|w| w.tank_shape_updated(dim, tank, from, same_block));
        None
    }

    fn light_emission(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut crate::platform::LightEmissionEvent,
    ) -> Option<u8> {
        super::glow::light_emission(host, event)
    }
}

/// `Contraption.removeBlocksFromWorld`: a moving structure's cells leave the world with
/// `UPDATE_KNOWN_SHAPE`, then `markAndNotifyBlock` updates their neighbours' shapes as air. The
/// API can't update the shapes of a cell already written (API_GAPS.md), so any tank with `TankShape` left
/// standing over a cell that went is told here (`FluidTankBlock.updateShape` from below, by a
/// block that isn't a tank): its boiler reads its heat again.
pub(crate) fn cells_taken_under_tanks(
    lv: &ServerLevel<'_>,
    taken: impl IntoIterator<Item = [i32; 3]>,
) {
    let tanks: Vec<[i32; 3]> = taken
        .into_iter()
        .map(|p| [p[0], p[1] + 1, p[2]])
        .filter(|&above| {
            matches!(
                info_at(lv, above),
                Some((Block::FluidTank | Block::CreativeFluidTank, _))
            )
        })
        .collect();
    if tanks.is_empty() {
        return;
    }
    let dim = lv.dim;
    with_world(|w| {
        for tank in tanks {
            w.tank_shape_updated(dim, tank, Dir::Down, false);
        }
    });
}

/// `BoilerHeater.findHeat` under a boiler (`SimpleRegistry.get`: a block's own registration,
/// then the providers): a block another mod registered as a heater by what it says, Create's
/// blaze burner by its heat (`BoilerHeaters.blazeBurner`), another block in
/// `create:passive_boiler_heaters` passive unless it is out (`BoilerHeaters.passive`: an unlit
/// campfire), anything else none.
fn boiler_heater(lv: &ServerLevel<'_>, p: [i32; 3]) -> f32 {
    super::heaters::find_heat(&*lv.host, lv.level, p)
}

/// Tank blocks whose tank formed, split or became a boiler take its `top`, `bottom` and window
/// `shape` (`notifyMultiUpdated`, `setWindows`, `removeController`), with clients told and no
/// neighbour updates as Create sets them.
pub(super) fn tick_tank_states(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for pos in with_world(|w| w.take_tank_states(dim)).unwrap_or_default() {
        if !lv.is_loaded(pos) {
            continue;
        }
        let Some(want) = with_world(|w| w.tank_shape(dim, pos)).flatten() else {
            continue;
        };
        if !matches!(
            info_at(lv, pos).map(|(b, _)| b),
            Some(Block::FluidTank | Block::CreativeFluidTank)
        ) {
            continue;
        }
        // `FluidTankCTBehaviour.connectsTo`: a tank's blocks join only each other.
        let controller = with_world(|w| {
            w.tank(dim, pos)
                .or_else(|| w.creative_tank(dim, pos))
                .map(|(c, _)| c)
        })
        .flatten();
        super::super::connection_group(lv, pos, controller);
        let Some(state) = lv.block_state(pos) else {
            continue;
        };
        let meta = lv.host.block_states();
        let next = state
            .with(&meta, "top", flag(want.top))
            .and_then(|s| s.with(&meta, "bottom", flag(want.bottom)))
            .and_then(|s| s.with(&meta, "shape", want.shape.name()));
        if let Ok(next) = next
            && next != state
        {
            lv.set_state(pos, next, UPDATE_CLIENTS);
        }
    }
}

/// Whether the block at `pos` is a fluid's own block (`instanceof LiquidBlock`): the block its
/// fluid state is held by (`createLegacyBlock`), not one waterlogged.
fn liquid_block(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    use crate::platform::HostFluidStates as _;
    let (Some(state), Some(fluid)) = (lv.block_state(pos), lv.level.fluid_state(&*lv.host, pos))
    else {
        return false;
    };
    !fluid.is_empty()
        && lv
            .host
            .fluid_states()
            .legacy_block(fluid)
            .is_some_and(|b| b.block() == state.block())
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use crate::glue::server::update_all;
    use crate::glue::states;
    use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use create_engine::Block;
    use create_engine::kinetics::Axis;
    use create_engine::steam::still_valid;

    const ENGINE: &str = "create:steam_engine[face=wall,facing=south,waterlogged=false]";
    const POWERED: &str = "create:powered_shaft[axis=x,waterlogged=false]";
    const COPPER: &str = "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]";

    fn copper_shaft(r: &mut dyn crate::platform::Registrar) {
        assert_eq!(
            states::add_alias(r, "mymod:copper_shaft", Block::Shaft),
            Ok(())
        );
    }

    #[test]
    fn a_smart_pipe_passes_what_its_filter_passes() {
        use create_engine::fluids::runtime::Host as _;
        use create_engine::tank::Fluid;
        isolated_assembly(
            "glue::fluids::pipes::tests::a_smart_pipe_passes_what_its_filter_passes",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[],
                    &["minecraft:water_bucket"],
                    |_| {},
                );
                with_test_world(world, || {
                    let (filtered, open) = ([0, 64, 0], [2, 64, 0]);
                    let filter = Some("minecraft:water_bucket".into());
                    let mut lv = s.level();
                    super::super::clicks::set_smart_pipe_filter(&mut lv, filtered, filter);
                    let mut host = super::TransportHost(&mut lv);
                    let got = [filtered, open]
                        .map(|p| [Fluid::Water, Fluid::Lava].map(|f| host.filter_passes(p, f)));
                    assert_eq!(got, [[true, false], [true, true]]);
                });
            },
        );
    }

    /// `BoilerHeaters.passive`: a passive heater is heated unless `BlockHelper.isNotUnheated`
    /// says it is out, which reads a campfire's `lit` (only a campfire's) and a `blaze`
    /// property of `none`.
    #[test]
    fn a_passive_boiler_heater_reads_only_a_campfires_lit_and_a_blaze() {
        use create_engine::steam;
        let mut s = TestServer::with_states(&[
            ("mymod:heater[blaze=kindled]", 0),
            ("mymod:heater[blaze=none]", 1),
            ("mymod:campfire[lit=true]", 2),
            ("mymod:campfire[lit=false]", 3),
        ]);
        let p = [0, 64, 0];
        s.place(p, "mymod:heater[blaze=kindled]");
        assert_eq!(super::boiler_heater(&s.level(), p), steam::NO_HEAT as f32);
        s.tag_block(
            "create:passive_boiler_heaters",
            "mymod:heater[blaze=kindled]",
        );
        assert_eq!(
            super::boiler_heater(&s.level(), p),
            steam::PASSIVE_HEAT as f32
        );
        s.place(p, "mymod:heater[blaze=none]");
        assert_eq!(super::boiler_heater(&s.level(), p), steam::NO_HEAT as f32);

        s.place(p, "mymod:campfire[lit=false]");
        s.tag_block("create:passive_boiler_heaters", "mymod:campfire[lit=false]");
        assert_eq!(
            super::boiler_heater(&s.level(), p),
            steam::PASSIVE_HEAT as f32,
            "lit is read only on a campfire"
        );
        s.tag_block("minecraft:campfires", "mymod:campfire[lit=false]");
        assert_eq!(super::boiler_heater(&s.level(), p), steam::NO_HEAT as f32);
        s.place(p, "mymod:campfire[lit=true]");
        assert_eq!(
            super::boiler_heater(&s.level(), p),
            steam::PASSIVE_HEAT as f32
        );
    }

    const TANK: &str = "create:fluid_tank[bottom=true,shape=window,top=true]";

    /// A one-block boiler at `TANK_AT`, its engine on its south side and stone under it, whose
    /// heat was read: no read pending.
    pub(in crate::glue) const TANK_AT: [i32; 3] = [0, 64, 0];

    pub(in crate::glue) fn boiler_rig() -> (TestServer, create_engine::world::CreateWorld) {
        TestServer::with_extra_states(&[], &[(ENGINE, 0), (TANK, 0)], |_| {})
    }

    /// Builds the rig of [`boiler_rig`] in the open world.
    pub(in crate::glue) fn build_boiler(s: &mut TestServer) {
        let below = [TANK_AT[0], TANK_AT[1] - 1, TANK_AT[2]];
        let stone = s.state("minecraft:stone");
        assert!(s.level().set_state(below, stone, update_all()));
        let tank = s.state(TANK);
        assert!(s.level().set_state(TANK_AT, tank, update_all()));
        let engine = s.state(ENGINE);
        assert!(s.level().set_state([0, 64, 1], engine, update_all()));
        super::tick_boilers(&mut s.level());
        assert_eq!(with_world(|w| w.take_heat_checks(0)), Some(vec![]));
        assert!(with_world(|w| w.dims[0].boilers.contains_key(&TANK_AT)) == Some(true));
    }

    /// `create::api::boiler::boiler`, as `BoilerData`'s public parts read.
    #[test]
    fn any_block_of_a_tank_reads_its_boiler() {
        use crate::api::boiler::boiler;
        isolated_assembly(
            "glue::fluids::pipes::tests::any_block_of_a_tank_reads_its_boiler",
            || {
                let (mut s, world) = boiler_rig();
                with_test_world(world, || {
                    build_boiler(&mut s);
                    let at = TANK_AT;
                    let level = s.level().level;
                    // By the level's key until a host named it.
                    crate::glue::world::note_level_key(level.dimension(), 0);
                    let by_key = boiler(level, at);
                    crate::glue::world::note_level(level, 0);
                    let b = boiler(level, at).unwrap();
                    assert_eq!(by_key, Some(b));
                    assert_eq!((b.controller, b.size), (at, 1));
                    assert_eq!((b.engines, b.whistles), (1, 0));
                    assert!(b.is_active() && !b.is_passive());
                    assert_eq!((b.level(), b.engine_efficiency()), (0, 0.0));
                    // A second block on it is of the same tank.
                    let top = [at[0], at[1] + 1, at[2]];
                    let tank = s.state(TANK);
                    assert!(s.level().set_state(top, tank, update_all()));
                    super::tick_boilers(&mut s.level());
                    let (low, high) = (boiler(level, at).unwrap(), boiler(level, top).unwrap());
                    assert_eq!((high.controller, high.size, high.engines), (at, 2, 1));
                    assert_eq!(low, high);
                    // Its engine isn't a tank, nor is the air above.
                    assert_eq!(boiler(level, [at[0], at[1], at[2] + 1]), None);
                    assert_eq!(boiler(level, [at[0], at[1] + 2, at[2]]), None);
                    with_world(|w| {
                        let data = &mut w.dims[0].boilers.get_mut(&at).unwrap().data;
                        (data.active_heat, data.water_supply) = (3, 25.5);
                    });
                    let b = boiler(level, at).unwrap();
                    assert_eq!((b.active_heat, b.water_supply), (3, 25.5));
                    with_world(|w| {
                        let data = &mut w.dims[0].boilers.get_mut(&at).unwrap().data;
                        (data.active_heat, data.passive_heat) = (0, true);
                    });
                    assert!(boiler(level, at).unwrap().passive_heat);
                    // A tank with nothing on it, two blocks wide.
                    for p in [[4, 64, 0], [5, 64, 0], [4, 64, 1], [5, 64, 1]] {
                        let tank = s.state(TANK);
                        assert!(s.level().set_state(p, tank, update_all()));
                    }
                    super::tick_boilers(&mut s.level());
                    let b = boiler(level, [5, 64, 1]).unwrap();
                    assert_eq!((b.controller, b.size), ([4, 64, 0], 4));
                    assert!(!b.is_active());
                    // Create's callbacks run inside its world: no answer there, and no panic.
                    let inside = with_world(|_| boiler(level, at));
                    assert_eq!(inside, Some(None));
                });
            },
        );
    }

    #[test]
    fn taking_a_lit_heater_cools_both_stock_and_addon_boilers() {
        isolated_assembly(
            "glue::fluids::pipes::tests::taking_a_lit_heater_cools_both_stock_and_addon_boilers",
            || {
                const COPPER_TANK: &str = "mymod:copper_tank[bottom=true,shape=window,top=true]";
                const LIT: &str = "mymod:campfire[lit=true]";
                let extra = [(ENGINE, 0), (TANK, 0), (COPPER_TANK, 0), (LIT, 0)];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "mymod:copper_tank", Block::FluidTank).unwrap();
                    registrar.block_key("mymod:campfire");
                });
                server.tag_block("minecraft:campfires", LIT);
                server.tag_block("create:passive_boiler_heaters", LIT);
                with_test_world(world, || {
                    for (east, name) in [(0, TANK), (4, COPPER_TANK)] {
                        let below = [east, 63, 0];
                        let tank = [east, 64, 0];
                        server.place(below, LIT);
                        for (pos, block) in [(tank, name), ([east, 64, 1], ENGINE)] {
                            let state = server.state(block);
                            assert!(server.level().set_state(pos, state, update_all()));
                        }
                        let heated =
                            || with_world(|world| world.dims[0].boilers[&tank].data.passive_heat);
                        super::tick_boilers(&mut server.level());
                        assert_eq!(heated(), Some(true));
                        server.place(below, AIR);
                        super::cells_taken_under_tanks(&server.level(), [below]);
                        super::tick_boilers(&mut server.level());
                        assert_eq!(heated(), Some(false));
                    }
                });
            },
        );
    }

    /// `Contraption.removeBlocksFromWorld`'s `markAndNotifyBlock`: a cell taken from under a
    /// Create tank updates the tank's shape from below (`FluidTankBlock.updateShape`), so the
    /// boiler reads its heat again; one beside or above it, or under no tank, doesn't.
    #[test]
    fn a_cell_taken_from_under_a_boiler_makes_it_read_its_heat() {
        isolated_assembly(
            "glue::fluids::pipes::tests::a_cell_taken_from_under_a_boiler_makes_it_read_its_heat",
            || {
                let (mut s, world) = boiler_rig();
                with_test_world(world, || {
                    build_boiler(&mut s);
                    let (air, stone) = (s.state(AIR), s.state("minecraft:stone"));
                    let [x, y, z] = TANK_AT;
                    let beside = [
                        [x + 1, y, z],
                        [x, y + 1, z],
                        [x - 1, y - 1, z],
                        [x, y - 2, z],
                    ];
                    for p in beside {
                        assert!(s.level().set_state(p, stone, update_all()));
                        assert!(s.level().set_state(p, air, update_all()));
                    }
                    super::cells_taken_under_tanks(&s.level(), beside);
                    assert_eq!(with_world(|w| w.take_heat_checks(0)), Some(vec![]));
                    // Twice under it before the boiler ticks: read once.
                    let below = [x, y - 1, z];
                    super::cells_taken_under_tanks(&s.level(), [below, below]);
                    assert_eq!(
                        with_world(|w| w.take_heat_checks(0)),
                        Some(vec![(TANK_AT, 1)])
                    );
                    // The tank itself gone too (carried with the cell): nothing to tell.
                    assert!(s.level().set_state(TANK_AT, air, update_all()));
                    super::tick_boilers(&mut s.level());
                    super::cells_taken_under_tanks(&s.level(), [below]);
                    assert_eq!(with_world(|w| w.take_heat_checks(0)), Some(vec![]));
                });
            },
        );
    }

    /// `SteamEngineBlock.isShaftValid` takes Create's shaft only: an engine placed facing a
    /// shaft acting as Create's asks for it to be powered (the engine sees Create's shaft), but
    /// the shaft stays itself, and so it does when the engine goes. (Create's own shaft is
    /// rewritten through `Host::block_key`, which the fake server lacks; tried in game.)
    #[test]
    fn a_steam_engine_leaves_a_shaft_acting_as_creates_itself() {
        isolated_assembly(
            "glue::fluids::pipes::tests::a_steam_engine_leaves_a_shaft_acting_as_creates_itself",
            || {
                let extra = [(ENGINE, 0), (POWERED, 0), (COPPER, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, copper_shaft);
                with_test_world(world, || {
                    // The engine on a south wall drives the shaft two blocks south of it.
                    let (engine_at, copper_at) = ([0, 64, 1], [0, 64, 3]);
                    let copper = s.state(COPPER);
                    assert!(s.level().set_state(copper_at, copper, update_all()));
                    let engine = s.state(ENGINE);
                    assert!(s.level().set_state(engine_at, engine, update_all()));
                    let asked = with_world(|w| {
                        w.dims[0].engine_shafts.contains(&copper_at)
                            && still_valid(copper_at, Axis::X, |q| w.engine_at(0, q))
                    });
                    assert_eq!(asked, Some(true));
                    super::tick_boilers(&mut s.level());
                    assert_eq!(s.blocks[&copper_at], copper);
                    let id = with_world(|w| w.state_at(0, copper_at)).flatten();
                    assert_eq!(id, states::id(copper));

                    // The engine goes: still the copper shaft.
                    let air = s.state(AIR);
                    assert!(s.level().set_state(engine_at, air, update_all()));
                    let asked = with_world(|w| w.dims[0].engine_shafts.contains(&copper_at));
                    assert_eq!(asked, Some(true));
                    super::tick_boilers(&mut s.level());
                    assert_eq!(s.blocks[&copper_at], copper);
                });
            },
        );
    }

    const HEATER_LIT: &str = "mymod:test_heater[blaze=seething,lit=true]";
    const HEATER_OUT: &str = "mymod:test_heater[blaze=none,lit=false]";
    const TAGGED: &str = "mymod:test_hot_plate[lit=true]";
    const TAGGED_OUT: &str = "mymod:test_hot_plate[lit=false]";

    #[test]
    fn public_heat_reads_are_live_and_cycle_safe() {
        use crate::api::boiler::{NO_HEAT, find_heat, register_heater};
        isolated_assembly(
            "glue::fluids::pipes::tests::public_heat_reads_are_live_and_cycle_safe",
            || {
                const BURNER: &str = "create:blaze_burner[blaze=seething,facing=north]";
                const FIRST: [i32; 3] = [0, 64, 0];
                const SECOND: [i32; 3] = [16, 64, 0];
                let extra = [(HEATER_LIT, 0), (BURNER, 0), (TAGGED, 0)];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, heater_blocks);
                let read = |server: &mut TestServer| {
                    let level = server.level();
                    find_heat(&*level.host, level.level, FIRST)
                };
                server.place(FIRST, HEATER_LIT);
                server.place(SECOND, BURNER);
                register_heater("mymod:test_heater", |query| {
                    let other = if query.pos() == FIRST { SECOND } else { FIRST };
                    find_heat(query.host(), query.level(), other)
                })
                .unwrap();
                with_test_world(world, || {
                    assert_eq!(read(&mut server), 2.0);
                    server.unloaded.insert([1, 0]);
                    assert_eq!(read(&mut server), NO_HEAT);
                    server.unloaded.clear();
                    server.place(SECOND, HEATER_LIT);
                    assert_eq!(read(&mut server), NO_HEAT);
                    server.place(SECOND, TAGGED);
                    server.tag_block("create:passive_boiler_heaters", TAGGED);
                    assert_eq!(read(&mut server), 0.0);
                    register_heater("mymod:test_hot_plate", |_| 1.5).unwrap();
                    assert_eq!(read(&mut server), 1.5);
                    register_heater("mymod:test_hot_plate", |_| -3.0).unwrap();
                    assert_eq!(read(&mut server), -3.0);
                });
            },
        );
    }

    /// The game's own blocks the test places.
    fn heater_blocks(r: &mut dyn crate::platform::Registrar) {
        r.block_key("mymod:test_heater");
        r.block_key("mymod:test_hot_plate");
    }

    /// Reads its position too: 3 at the first block, else what Create's burner rule gives.
    fn test_heater(q: &crate::api::boiler::HeaterQuery<'_>) -> f32 {
        if q.pos() == [0, 63, 0] {
            return 3.0;
        }
        crate::api::boiler::blaze_burner(q)
    }

    /// `BoilerHeater.findHeat`: a block another mod registered is asked with its state and
    /// position, before the `create:passive_boiler_heaters` tag it is also in, and a tagged block
    /// nobody registered stays passive unless it is out (`BlockHelper.isNotUnheated`).
    #[test]
    fn a_registered_heater_is_asked_before_the_passive_tag() {
        isolated_assembly(
            "glue::fluids::pipes::tests::a_registered_heater_is_asked_before_the_passive_tag",
            || {
                let extra = [
                    (HEATER_LIT, 0),
                    (HEATER_OUT, 1),
                    (TAGGED, 0),
                    (TAGGED_OUT, 1),
                ];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, heater_blocks);
                s.tag_block("create:passive_boiler_heaters", HEATER_LIT);
                s.tag_block("create:passive_boiler_heaters", TAGGED);
                with_test_world(world, || {
                    let heat = |s: &mut TestServer, at: [i32; 3], state: &str| {
                        let state = s.state(state);
                        assert!(s.level().set_state(at, state, update_all()));
                        super::boiler_heater(&s.level(), at)
                    };
                    // Tagged and not registered: passive while lit, none once out.
                    assert_eq!(heat(&mut s, [1, 63, 0], HEATER_LIT), 0.0);
                    assert_eq!(heat(&mut s, [1, 63, 0], HEATER_OUT), -1.0);
                    crate::api::boiler::register_heater("mymod:test_heater", test_heater).unwrap();
                    assert_eq!(heat(&mut s, [0, 63, 0], HEATER_LIT), 3.0);
                    assert_eq!(heat(&mut s, [1, 63, 0], HEATER_LIT), 2.0, "seething");
                    assert_eq!(heat(&mut s, [1, 63, 0], HEATER_OUT), -1.0, "no blaze");
                    assert_eq!(heat(&mut s, [2, 63, 0], TAGGED), 0.0);
                    assert_eq!(
                        heat(&mut s, [2, 63, 0], TAGGED_OUT),
                        0.0,
                        "lit is read only on a campfire"
                    );
                    s.tag_block("minecraft:campfires", TAGGED_OUT);
                    assert_eq!(heat(&mut s, [4, 63, 0], TAGGED_OUT), -1.0);
                    // Air, the fill of the test level, is no heater.
                    assert_eq!(super::boiler_heater(&s.level(), [3, 63, 0]), -1.0);
                });
            },
        );
    }

    #[test]
    fn a_panicking_heater_leaves_the_block_to_creates_own_rule() {
        use crate::api::boiler::{find_heat, register_heater};
        isolated_assembly(
            "glue::fluids::pipes::tests::a_panicking_heater_leaves_the_block_to_creates_own_rule",
            || {
                let (mut server, world) = TestServer::with_extra_states(
                    &[],
                    &[(TAGGED, 0), (HEATER_LIT, 0)],
                    heater_blocks,
                );
                server.tag_block("create:passive_boiler_heaters", TAGGED);
                server.place([0, 64, 0], TAGGED);
                server.place([1, 64, 0], HEATER_LIT);
                register_heater("mymod:test_hot_plate", |_| panic!("boom")).unwrap();
                register_heater("mymod:test_heater", |_| 1.5).unwrap();
                with_test_world(world, || {
                    for _ in 0..2 {
                        let level = server.level();
                        let heat = |pos| find_heat(&*level.host, level.level, pos);
                        assert_eq!(heat([0, 64, 0]), 0.0, "passive, by its tag");
                        assert_eq!(heat([1, 64, 0]), 1.5);
                    }
                });
            },
        );
    }
}
