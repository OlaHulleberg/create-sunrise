//! Runs a scenario through the port's engine the way its game glue does each tick
//! (`create/src/glue/kinetics.rs`): inputs (split shafts following redstone), then the solve
//! and the blocks the solve breaks.
//!
//! The world outside the engine is a map of positions to state strings. Redstone is what the
//! scenarios use: redstone blocks and controlled 0..15 signal sources, read as the game reads
//! them (`SignalGetter`): a block that checks weak power passes on what it receives
//! (`weak_power`).

mod basin;
mod belts;
mod brass;
mod breaking;
mod chutes;
mod conveyors;
mod deployer;
mod ejectors;
mod fans;
mod fluid_machines;
mod fluid_world;
mod fluids;
mod funnel_filters;
mod funnels;
mod interaction;
mod items;
mod kinetics;
mod observation;
mod outputs;
mod persistence;
mod pipes;
mod player;
mod presses;
mod processing;
mod pumps;
mod sources;
mod transport;
mod tunnels;
mod vanilla;

use crate::scenario::{
    BlockSnap, Kinetic, Placed, Pos, Scenario, Snapshot, key, parse_state, with_prop,
};
use create_engine::parts::{Settings, StateInfo, parts};
use create_engine::world::{CreateWorld, StateTable};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Create's own settings, which the Java side runs with.
fn rules() -> &'static create_engine::config::Server {
    static RULES: std::sync::LazyLock<create_engine::config::Server> =
        std::sync::LazyLock::new(Default::default);
    &RULES
}

/// Create's state ids start here; below are the few vanilla ones the scenarios use.
const FIRST: u32 = 256;
const AIR: u32 = 0;
const REDSTONE_BLOCK: u32 = 1;
const OTHER: u32 = 2;

const DIRS: [Pos; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

fn add(a: Pos, b: Pos) -> Pos {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Every Create state the scenario can reach, with both `powered` values for the states that
/// have it (the driver flips them as redstone changes).
fn create_states(sc: &Scenario) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    let all: Vec<Placed> = sc
        .blocks
        .iter()
        .cloned()
        .chain(sc.events.iter().filter_map(|e| e.placed()))
        .collect();
    // Register the full reachable orientation closure for supported player blocks.
    for entry in crate::catalogue::entries()
        .iter()
        .filter(|e| crate::actions::BLOCKS.contains(&e.id.as_str()))
    {
        for spec in entry.specifications() {
            push(spec.state);
        }
    }
    for entry in &crate::fluids::contract().blocks {
        for state in entry.specifications() {
            push(state);
        }
    }
    for water in ["false", "true"] {
        push(format!("create:depot[waterlogged={water}]"));
    }
    // Shafts placed against a belt (a shaft item on a segment that is no middle one) may
    // stand in water a bucket left.
    for axis in ["x", "y", "z"] {
        for water in ["true", "false"] {
            push(format!("create:shaft[axis={axis},waterlogged={water}]"));
        }
    }
    // Chutes beside belts, and the shapes `tick_chute_shapes` gives them.
    for facing in ["down", "north", "south", "west", "east"] {
        for shape in ["normal", "window", "intersection"] {
            for water in ["false", "true"] {
                push(format!(
                    "create:chute[facing={facing},shape={shape},waterlogged={water}]"
                ));
            }
        }
    }
    for powered in ["false", "true"] {
        push(format!("create:smart_chute[powered={powered}]"));
    }
    // Funnels at a belt's end.
    for funnel in ["andesite_funnel", "brass_funnel"] {
        for facing in ["up", "down", "north", "south", "west", "east"] {
            for extracting in ["false", "true"] {
                for powered in ["false", "true"] {
                    push(format!(
                        "create:{funnel}[extracting={extracting},facing={facing},powered={powered},waterlogged=false]"
                    ));
                }
            }
        }
    }
    // Belt funnels, as a state event places them on a belt.
    for funnel in ["andesite_belt_funnel", "brass_belt_funnel"] {
        for facing in ["north", "south", "west", "east"] {
            for shape in ["retracted", "extended", "pushing", "pulling"] {
                for powered in ["false", "true"] {
                    push(format!(
                        "create:{funnel}[facing={facing},powered={powered},shape={shape},waterlogged=false]"
                    ));
                }
            }
        }
    }
    // Tunnels: the shapes `tick_tunnels` gives them.
    for tunnel in ["andesite_tunnel", "brass_tunnel"] {
        for axis in ["x", "z"] {
            for shape in ["straight", "window", "closed", "t_left", "t_right", "cross"] {
                push(format!("create:{tunnel}[axis={axis},shape={shape}]"));
            }
        }
    }
    // The controllers crushing wheels keep between them (`updateControllers`).
    for facing in ["up", "down", "north", "south", "west", "east"] {
        for valid in ["false", "true"] {
            push(format!(
                "create:crushing_wheel_controller[facing={facing},valid={valid}]"
            ));
        }
    }
    // A basin turns its spout to a side (`BasinBlockEntity.updateSpoutput`).
    for facing in ["down", "north", "south", "west", "east"] {
        push(format!("create:basin[facing={facing}]"));
    }
    push("create:brass_casing".into());
    push("create:andesite_casing".into());
    for face in ["up", "down", "north", "south", "east", "west"] {
        push(format!("create:creative_motor[facing={face}]"));
    }
    // Engines turn their shaft into a powered shaft (`PoweredShaftBlock.getEquivalent`).
    for axis in ["x", "y", "z"] {
        for water in ["true", "false"] {
            push(format!(
                "create:powered_shaft[axis={axis},waterlogged={water}]"
            ));
        }
    }
    for entry in crate::catalogue::entries().iter().filter(|e| {
        e.id == "create:belt"
            || e.id == "create:fluid_valve"
            || e.id == "create:sequenced_gearshift"
            || e.id.ends_with("_encased_shaft")
            || e.id.ends_with("_encased_cogwheel")
            || e.id.ends_with("_encased_large_cogwheel")
            || e.id.ends_with("_valve_handle")
            || matches!(
                e.id.as_str(),
                "create:mechanical_drill" | "create:mechanical_saw"
            )
    }) {
        for spec in entry.specifications() {
            push(spec.state);
        }
    }
    for b in &all {
        if !b.state.starts_with("create:") {
            continue;
        }
        let (_, props) = parse_state(&b.state);
        push(normal(&b.state));
        if props.iter().any(|(k, _)| k == "waterlogged") {
            push(normal(&with_prop(&b.state, "waterlogged", "true")));
            push(normal(&with_prop(&b.state, "waterlogged", "false")));
        }
        if props.iter().any(|(k, _)| k == "powered") {
            push(normal(&with_prop(&b.state, "powered", "true")));
            push(normal(&with_prop(&b.state, "powered", "false")));
        }
    }
    out
}

/// A state string with its properties sorted, so equal states compare equal.
fn normal(s: &str) -> String {
    let (name, props) = parse_state(s);
    crate::scenario::format_state(&name, &props)
}

pub struct Run {
    w: CreateWorld,
    persisted: persistence::Store,
    ids: HashMap<String, u32>,
    names: Vec<String>,
    world: HashMap<Pos, u32>,
    entity_order: Vec<Pos>,
    notes: Vec<String>,
    depot_stacks: HashMap<Pos, crate::transport::Stack>,
    depot_outputs: HashMap<Pos, outputs::Outputs>,
    item_outcomes: Vec<crate::transport::Outcome>,
    /// The actor's inventory, as `ItemInputs.apply` moves it.
    inventory: player::Inventory,
    item_entities: Vec<items::ItemEntity>,
    drops: Vec<crate::transport::DroppedItem>,
    /// The level's entity pass has run this tick: what joins now waits until the next.
    entity_pass_done: bool,
    chains: create_engine::chain_conveyor::Chains<()>,
    connector: Option<Pos>,
    /// The tick from which the belt connector's `useOn` runs again: Create starts the item's
    /// 5-tick cooldown (`addCooldown(this, 5)`) when it remembers or connects a shaft, and the
    /// game skips an item's `useOn` while it cools down (the block's own use still runs).
    connector_ready: u32,
    /// Ticks run so far: the tick whose actions run now.
    now: u32,
    belt_casing: HashMap<Pos, String>,
    /// `BeltBlockEntity.covered` of each segment.
    belt_covered: std::collections::HashSet<Pos>,
    /// `BeltBlockEntity.color` of each segment.
    belt_color: HashMap<Pos, String>,
    /// Belt segments whose block above changed, their cover looked at in the logistics phase.
    cover_checks: Vec<Pos>,
    /// Per belt, the positions of items a funnel held in place over the last tick.
    funnel_held: HashMap<Pos, std::collections::HashSet<u32>>,
    /// Each chute's stack (`ChuteBlockEntity.item`).
    chute_stacks: HashMap<Pos, crate::transport::Stack>,
    /// Brass tunnels' side filters (`tunnel_filters`): plain item ids.
    tunnel_filters: HashMap<(Pos, create_engine::kinetics::Dir), String>,
    /// Brass funnels' and smart chutes' filters (plain item ids) and amount boards
    /// (`chute_filters`, `filter_amounts`).
    funnel_filters: HashMap<Pos, String>,
    filter_amounts: HashMap<Pos, create_engine::board::FilterAmount>,
    handles: HashMap<Pos, crate::handles::Handle>,
    brackets: HashMap<Pos, create_engine::decor::Bracket>,
    /// Tank layers a player's placement queued (`FluidTankItem.tryMultiPlace`).
    tank_layers: Vec<Vec<Pos>>,
    measured_trig: HashMap<Pos, String>,
    /// Networks a reload re-seeded from figures Create does not repeat.
    unspecified_seeds: std::collections::HashSet<i64>,
    /// The tick of the last reload: one more in the same tick judges nothing new.
    reloaded_at: Option<u32>,
    java_ties: bool,
    native_origin: Pos,
    creative: bool,
    fluid_host: Option<crate::fluid_host::Host>,
    fluid_host_enabled: bool,
    native_failed: bool,
    fluid_rules: crate::fluid_world::Rules,
    fluid_facts: HashMap<Pos, (String, crate::fluid_host::Facts)>,
    fluid_host_changes: Vec<crate::fluid_host::State>,
    fluid_native_schedule: Vec<Pos>,
    fluid_water_due: BTreeMap<usize, Vec<Pos>>,
    fluid_domain: std::collections::BTreeSet<Pos>,
    /// `FluidState.getFlow` at every wheel's sample cells, as the native host reported it.
    wheel_fluid_flow: HashMap<Pos, [f64; 3]>,
    /// Each wheel's flow score (`WaterWheelBlockEntity.flowScore`), for observations.
    wheel_scores: HashMap<Pos, i8>,
    books: processing::Books,
    millstone_slots: HashMap<Pos, processing::MillSlots>,
    basin_books: crate::basin::Books,
    /// The basins' 18 slots (`BasinInventory` inputs, then outputs), and their spouts.
    basin_slots: HashMap<Pos, Vec<create_engine::processing::Slot>>,
    spouts: HashMap<Pos, basin::Spout>,
    /// Basins whose spout has results waiting (`spoutput`'s `BUSY`).
    spout_busy: BTreeSet<Pos>,
    /// Each loaded basin's `recipeBackupCheck` (`basin`'s `BACKUP`).
    backup_checks: HashMap<Pos, create_engine::basin::BackupCheck>,
    /// The square crafting recipe a press is compacting with (`PRESS_CRAFTED`), and
    /// `canCompress` by item (`COMPRESSED`).
    press_crafted: HashMap<Pos, create_engine::basin::Recipe>,
    compressed: HashMap<String, Vec<create_engine::basin::Recipe>>,
    /// The glue's `SAW_INDEX` and `SAW_DURATION`: an upward saw's recipe index between items
    /// and the time it started its cut with.
    saw_index: HashMap<Pos, usize>,
    saw_duration: HashMap<Pos, f32>,
    /// The deployers' overflow slots (`overflowItems`), by deployer.
    deployer_overflow: HashMap<Pos, [Option<crate::deployers::Held>; 11]>,
    /// The side the current item handler access asks from.
    capability_side: Option<create_engine::kinetics::Dir>,
    vanilla: vanilla::Vanilla,
    /// Chain drives are taking the shapes of a change (`Self::apply_chain_shapes`).
    shaping: bool,
    /// Each breaker's cracks (`set_break_progress`): where, and the stage.
    cracks: HashMap<Pos, (Pos, i32)>,
    rules: breaking::Rules,
}

impl Run {
    pub fn new(sc: &Scenario) -> Run {
        crate::catalogue::scenario(sc);
        let names = create_states(sc);
        let parsed: Vec<(String, Vec<(String, String)>)> =
            names.iter().map(|s| parse_state(s)).collect();
        let table = StateTable::new(
            FIRST,
            parsed
                .iter()
                .map(|(n, p)| (n.as_str(), p.iter().map(|(k, v)| (k.as_str(), v.as_str())))),
        );
        let ids = names
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), FIRST + i as u32))
            .collect();
        let mut run = Run {
            w: CreateWorld::new(table),
            persisted: Default::default(),
            ids,
            names,
            world: HashMap::new(),
            entity_order: Vec::new(),
            notes: Vec::new(),
            depot_stacks: HashMap::new(),
            depot_outputs: HashMap::new(),
            item_outcomes: Vec::new(),
            inventory: player::Inventory::new(),
            item_entities: Vec::new(),
            drops: Vec::new(),
            entity_pass_done: false,
            chains: Default::default(),
            connector: None,
            connector_ready: 0,
            now: 0,
            belt_casing: HashMap::new(),
            belt_covered: Default::default(),
            belt_color: HashMap::new(),
            cover_checks: Vec::new(),
            funnel_held: HashMap::new(),
            chute_stacks: HashMap::new(),
            tunnel_filters: HashMap::new(),
            funnel_filters: HashMap::new(),
            filter_amounts: HashMap::new(),
            handles: HashMap::new(),
            brackets: HashMap::new(),
            tank_layers: Vec::new(),
            measured_trig: HashMap::new(),
            java_ties: false,
            native_origin: [0; 3],
            creative: false,
            fluid_host: None,
            fluid_host_enabled: crate::fluid_world::stepping(sc),
            native_failed: false,
            unspecified_seeds: std::collections::HashSet::new(),
            reloaded_at: None,
            fluid_rules: crate::fluid_world::Rules::default(),
            fluid_facts: HashMap::new(),
            fluid_host_changes: Vec::new(),
            fluid_native_schedule: Vec::new(),
            fluid_water_due: BTreeMap::new(),
            fluid_domain: sc.region().into_iter().collect(),
            wheel_fluid_flow: HashMap::new(),
            wheel_scores: HashMap::new(),
            books: processing::Books::new(),
            millstone_slots: HashMap::new(),
            basin_books: crate::basin::Books::new(),
            basin_slots: HashMap::new(),
            spouts: HashMap::new(),
            spout_busy: BTreeSet::new(),
            backup_checks: HashMap::new(),
            press_crafted: HashMap::new(),
            compressed: HashMap::new(),
            saw_index: HashMap::new(),
            saw_duration: HashMap::new(),
            deployer_overflow: HashMap::new(),
            capability_side: None,
            vanilla: Default::default(),
            shaping: false,
            cracks: HashMap::new(),
            rules: Default::default(),
        };
        run.load_slot();
        run
    }

    /// The server force-loads every case slot (x/z -24..24) when it starts: each of its
    /// columns answers `Level.isLoaded`, as the glue's `chunk_load` tells the engine.
    pub(super) fn load_slot(&mut self) {
        for cx in -24 >> 4..=24 >> 4 {
            for cz in -24 >> 4..=24 >> 4 {
                self.w.column_loaded(0, cx, cz);
            }
        }
    }

    fn id(&self, state: &str) -> u32 {
        if let Some(v) = state
            .strip_prefix("createfuzz:signal[strength=")
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<u32>().ok())
        {
            return 3 + v;
        }
        if let Some(id) = crate::fluid_world::id(state) {
            return id;
        }
        if let Some(id) = crate::deployers::id(state) {
            return id;
        }
        if state == "minecraft:air" {
            return AIR;
        }
        if state == "minecraft:redstone_block" {
            return REDSTONE_BLOCK;
        }
        if let Some(&id) = self.ids.get(&normal(state)) {
            return id;
        }
        // A state from a partial specification (properties left to the block's default, as
        // `/setblock` takes it) turned into one the scenario never named.
        let (name, mut props) = parse_state(state);
        if !name.starts_with("create:") {
            return OTHER;
        }
        for (k, v) in crate::defaults::measured(&name) {
            if !props.iter().any(|(key, _)| *key == k) {
                props.push((k, v));
            }
        }
        self.ids
            .get(&crate::scenario::format_state(&name, &props))
            .copied()
            .unwrap_or(OTHER)
    }

    fn name(&self, id: u32) -> String {
        match id {
            AIR => "minecraft:air".into(),
            REDSTONE_BLOCK => "minecraft:redstone_block".into(),
            OTHER => "minecraft:stone".into(),
            3..=18 => format!("createfuzz:signal[strength={}]", id - 3),
            19..=255 => crate::fluid_world::name(id)
                .or_else(|| crate::deployers::name(id))
                .expect("registered external state"),
            _ => self.names[(id - FIRST) as usize].clone(),
        }
    }

    fn at(&self, p: Pos) -> u32 {
        self.world.get(&p).copied().unwrap_or(AIR)
    }

    /// A committed block change, then its neighbours told (`neighborChanged`).
    fn set(&mut self, p: Pos, new: u32) {
        self.commit(p, new, true);
    }

    /// UPDATE_CLIENTS changes the state without notifying neighbours; UPDATE_ALL does both.
    fn commit(&mut self, p: Pos, new: u32, notify: bool) {
        self.commit_with(p, new, notify, false);
    }

    /// A write applied with `UPDATE_KNOWN_SHAPE` (`ChainGearshiftBlock.neighborChanged`):
    /// `updateIndirectNeighbourShapes` does not run, so the retained block entity keeps its
    /// kinetic information though the states are not equivalent.
    fn commit_known_shape(&mut self, p: Pos, new: u32) {
        self.commit_with(p, new, false, true);
    }

    fn commit_with(&mut self, p: Pos, new: u32, notify: bool, skip_shape_updates: bool) {
        let old = self.at(p);
        // Whatever is written here replaces a catalogue block (`set_state` keeps its own).
        self.vanilla.states.remove(&p);
        if self.w.table.get(old).map(|(b, _)| b) != self.w.table.get(new).map(|(b, _)| b) {
            self.persisted.kinetics.remove(&p);
            self.persisted.sequences.remove(&p);
            self.persisted.depots.remove(&p);
            self.persisted.belts.remove(&p);
            self.persisted.fluid_entities.remove(&p);
            self.persisted.chain_entities.remove(&p);
            if !self
                .w
                .table
                .get(old)
                .is_some_and(|(b, _)| create_engine::dye::is_valve_handle(b))
                || !self
                    .w
                    .table
                    .get(new)
                    .is_some_and(|(b, _)| create_engine::dye::is_valve_handle(b))
            {
                self.persisted.handles.remove(&p);
            }
        }
        if old == new {
            return;
        }
        // Native block-entity registrations survive state changes and recolouring,
        // while replacement/removal registers a new ticker at the end of the level.
        let old_block = self.w.table.get(old).map(|(block, _)| block);
        let new_block = self.w.table.get(new).map(|(block, _)| block);
        let funnel = |block| match block {
            Some(
                create_engine::Block::AndesiteFunnel | create_engine::Block::AndesiteBeltFunnel,
            ) => Some(false),
            Some(create_engine::Block::BrassFunnel | create_engine::Block::BrassBeltFunnel) => {
                Some(true)
            }
            _ => None,
        };
        let retains = old_block == new_block
            || old_block.zip(new_block).is_some_and(|(old, new)| {
                create_engine::dye::is_valve_handle(old) && create_engine::dye::is_valve_handle(new)
            })
            || funnel(old_block).is_some_and(|material| funnel(new_block) == Some(material));
        if !retains {
            self.entity_order.retain(|pos| *pos != p);
            // The block entity's own data goes with it (`WaterWheelBlockEntity.write`'s
            // `FlowScore`, `PoweredShaftBlockEntity.write`'s engine).
            self.wheel_scores.remove(&p);
            self.persisted.engines.remove(&p);
        }
        if new_block.is_some_and(|block| block.has_block_entity())
            && !self.entity_order.contains(&p)
        {
            self.entity_order.push(p);
        }
        if new == AIR {
            self.world.remove(&p);
        } else {
            self.world.insert(p, new);
        }
        let depot = |b: Option<create_engine::Block>| {
            matches!(
                b,
                Some(create_engine::Block::Depot | create_engine::Block::WeightedEjector)
            )
        };
        if depot(old_block) && old_block != new_block {
            // `DepotBehaviour.destroy`: the outputs (`ItemHelper.dropContents`), then the held
            // stack; the merging stacks are the engine's.
            for s in self.depot_outputs.remove(&p).unwrap_or_default() {
                self.drop_item_stack(p.map(f64::from), &s.item, s.count);
            }
            if let Some(s) = self.depot_stacks.remove(&p) {
                self.pop_resource(p, &s.item, s.count);
            }
        }
        if old_block == Some(create_engine::Block::Millstone) && new_block != old_block {
            self.millstone_removed(p);
        }
        if old_block == Some(create_engine::Block::Basin) && new_block != old_block {
            self.basin_removed(p);
        }
        if let Some(b) = self.brackets.remove(&p) {
            // `AbstractSimpleShaftBlock.onRemove`, `FluidPipeBlock.onRemove`.
            self.pop_resource(p, b.block.stock_id().unwrap_or("?"), 1);
            self.mark_column(p);
        }
        if self.w.table.get(old).map(|(b, _)| b) != self.w.table.get(new).map(|(b, _)| b) {
            self.measured_trig.remove(&p);
        }
        let valve = self
            .w
            .table
            .get(new)
            .is_some_and(|(b, _)| create_engine::dye::is_valve_handle(b));
        if valve {
            self.handles.entry(p).or_default();
        } else {
            self.handles.remove(&p);
        }
        if !self
            .w
            .table
            .get(new)
            .is_some_and(|(b, _)| b == create_engine::Block::Belt)
        {
            self.belt_casing.remove(&p);
            self.belt_covered.remove(&p);
            self.belt_color.remove(&p);
        }
        if !self.w.table.get(new).is_some_and(|(b, _)| {
            matches!(
                b,
                create_engine::Block::Chute | create_engine::Block::SmartChute
            )
        }) {
            // `ChuteBlockEntity.destroy`: its stack drops (`Containers.dropItemStack`).
            if let Some(s) = self.chute_stacks.remove(&p) {
                self.drop_item_stack(p.map(f64::from), &s.item, s.count);
            }
            self.w.dims[0].chutes.remove(&p);
        }
        // `BeltBlock.updateShape` from above: the belt's cover is looked at after the tick.
        let below = [p[0], p[1] - 1, p[2]];
        if self
            .w
            .table
            .get(self.at(below))
            .is_some_and(|(b, _)| b == create_engine::Block::Belt)
        {
            self.cover_checks.push(below);
        }
        // `FluidTankBlock.updateShape` from below: a tank block over a changed block of another
        // kind reads its boiler's heat again (the glue's `TankShape`).
        let above = [p[0], p[1] + 1, p[2]];
        if !skip_shape_updates && old != new {
            let tank = self.w.table.get(self.at(above)).map(|(b, _)| b);
            if let Some(
                tank @ (create_engine::Block::FluidTank | create_engine::Block::CreativeFluidTank),
            ) = tank
            {
                let same_block = self.w.table.get(new).map(|(b, _)| b) == Some(tank);
                self.w
                    .tank_shape_updated(0, above, create_engine::kinetics::Dir::Down, same_block);
            }
        }
        if old_block == Some(create_engine::Block::BrassTunnel) && new_block != old_block {
            // `BrassTunnelBlockEntity.destroy`: the stack it shares out.
            let held = self.w.dims[0].brass.get(&p).and_then(|b| b.stack.clone());
            if let Some((item, count)) = held {
                self.pop_resource(p, &item, count);
            }
        }
        if !skip_shape_updates && !self.shaping {
            self.w.chain_shapes_due(0, p, old, new);
        }
        self.w
            .apply_block_change(0, p, old, new, skip_shape_updates);
        if old_block == Some(create_engine::Block::Deployer) && old_block != new_block {
            self.deployer_removed(p, old);
        }
        // `CrushingWheelControllerBlock.onRemove`, `SawBlockEntity.destroy`.
        let removed = self.w.dims[0].removed_inventories.remove(&p);
        for s in removed.into_iter().flatten().flatten() {
            self.drop_item_stack(p.map(f64::from), &s.item, s.count);
        }
        self.flush_block_drops();
        self.break_wheels();
        if self.w.table.get(new).map(|(b, _)| b)
            == Some(create_engine::Block::AdjustableChainGearshift)
            && self.w.table.get(old).map(|(b, _)| b)
                != Some(create_engine::Block::AdjustableChainGearshift)
        {
            // A freshly constructed entity receives the same on-load read as a saved
            // one, with missing Signal defaulting to zero, before its first attachment.
            self.w.restore_chain_signal(0, p, 0);
        }
        self.conveyor_changed(p, old, new);
        self.fluid_world_changed(p);
        if notify {
            self.neighbours_changed(p, new);
        }
        self.apply_chain_shapes();
    }

    /// The end of a committed change: each neighbour's `updateShape` (the vanilla blocks), then
    /// its `neighborChanged`, and what loses its support.
    fn neighbours_changed(&mut self, p: Pos, new: u32) {
        self.tell_neighbours(p);
        let mut fallen = Vec::new();
        for d in DIRS {
            let q = add(p, d);
            let s = self.at(q);
            if s != AIR {
                // `updateShape` of each neighbour; a frame cell's is the engine's
                // (`WaterWheelStructuralBlock.updateShape`), which schedules its tick.
                self.w.neighbor_changed(0, q, s);
                self.transmission_neighbor_changed(q);
                if new == AIR && self.hangs_on(q, s, p) {
                    fallen.push(q);
                }
            }
        }
        for q in fallen {
            self.break_block(q, false);
        }
    }

    /// The glue's `transmission_neighbor_changed`: a clutch or gearshift follows its signal in
    /// the change, and its state is written as Java's `setBlock` does.
    fn transmission_neighbor_changed(&mut self, q: Pos) {
        if !self.w.is_transmission(self.at(q)) {
            return;
        }
        let signal = self.signal(q) > 0;
        if let Some(write) = self.w.transmission_neighbor_changed(0, q, signal) {
            if write.known_shape {
                self.commit_known_shape(q, write.state);
            } else {
                self.commit(q, write.state, false);
            }
        }
    }

    /// The glue's `HandCrankBlock.neighborChanged` (`glue/sources/handles.rs`): a crank whose
    /// block behind it is gone breaks. Not the engine's rule, so mirrored here.
    fn hangs_on(&self, q: Pos, state: u32, behind: Pos) -> bool {
        let name = self.name(state);
        let (block, props) = parse_state(&name);
        if block != "create:hand_crank" && !block.ends_with("_valve_handle") {
            return false;
        }
        let Some((_, facing)) = props.iter().find(|(k, _)| k == "facing") else {
            return false;
        };
        let back = match facing.as_str() {
            "up" => [0, -1, 0],
            "down" => [0, 1, 0],
            "north" => [0, 0, 1],
            "south" => [0, 0, -1],
            "east" => [-1, 0, 0],
            _ => [1, 0, 0],
        };
        add(q, back) == behind
    }

    fn place(&mut self, b: &Placed) {
        self.measured_trig.remove(&b.pos);
        let id = self.id(&b.state);
        if id == OTHER && b.state.starts_with("create:") {
            self.notes.push(format!("unknown state {}", b.state));
        }
        self.set_state(b.pos, &b.state);
        // `SteamEngineBlock.onPlace` turns the shaft in front of it now, not on the next tick.
        if self.w.block_at(0, b.pos) == Some(create_engine::Block::SteamEngine) {
            self.apply_shaft_changes();
        }
    }

    /// A player setting the motor's value board (`set_motor`), the tick after placing it.
    fn set_motor(&mut self, b: &Placed) {
        let Some(rpm) = b.motor else { return };
        let id = self.at(b.pos);
        if id != self.id(&b.state) {
            return;
        }
        self.w.board_motor(
            0,
            b.pos,
            create_engine::board::Settings {
                row: i32::from(rpm >= 0),
                value: rpm.abs(),
            },
        );
        self.publish_interaction();
    }

    /// The block's own signal (`BlockStateBase.getSignal`): a redstone block's 15, or a
    /// controlled source's `strength`; 0 for anything else.
    fn own_signal(&self, p: Pos) -> u8 {
        match self.at(p) {
            REDSTONE_BLOCK => 15,
            id @ 3..=18 => (id - 3) as u8,
            _ => 0,
        }
    }

    /// `getDirectSignalTo(p)`: the strongest signal the blocks beside `p` give toward it.
    fn direct_signal_to(&self, p: Pos) -> u8 {
        DIRS.iter()
            .map(|d| self.own_signal(add(p, *d)))
            .max()
            .unwrap_or(0)
    }

    /// `shouldCheckWeakPower` of the block at `p`: a redstone conductor lets the power it
    /// receives be read through it, unless it is one of the blocks Create overrides it for
    /// (`weak_power`). The scenarios' other vanilla blocks are one stone to the driver.
    fn checks_weak_power(&self, p: Pos) -> bool {
        let id = self.at(p);
        if id == OTHER {
            return crate::weak_power::conducts("minecraft:stone");
        }
        let Some(name) = self.names.get(id.wrapping_sub(FIRST) as usize) else {
            return false;
        };
        crate::weak_power::conducts(name.split('[').next().unwrap_or(name))
            && !self
                .w
                .table
                .get(id)
                .is_some_and(|(block, _)| create_engine::weak_power::refuses(block))
    }

    /// `SignalGetter.getSignal(p, side)`: how strongly the block at `p` powers its neighbour on
    /// that side: its own signal, or at least the power it receives when it checks weak power.
    fn signal_from(&self, p: Pos) -> u8 {
        let own = self.own_signal(p);
        if own == 15 || !self.checks_weak_power(p) {
            return own;
        }
        own.max(self.direct_signal_to(p))
    }

    /// `getBestNeighborSignal(p)`: the strongest power reaching `p` from its neighbours
    /// (`hasNeighborSignal`: whether any does).
    fn signal(&self, p: Pos) -> u8 {
        DIRS.iter()
            .map(|d| self.signal_from(add(p, *d)))
            .max()
            .unwrap_or(0)
    }
}

#[cfg(test)]
pub fn run(sc: &Scenario) -> Snapshot {
    run_at_phase(sc, 0)
}

pub fn run_at_phase(sc: &Scenario, phase: u8) -> Snapshot {
    crate::trig::run(sc, phase, [0; 3])
}
pub fn run_like(sc: &Scenario, reference: &Snapshot) -> Snapshot {
    crate::trig::run(sc, reference.save_phase, reference.origin)
}
#[cfg(test)]
pub(crate) fn run_trace(sc: &Scenario, java_ties: bool) -> Snapshot {
    run_trace_at(sc, java_ties, 0, [0; 3])
}
pub(crate) fn run_trace_at(sc: &Scenario, java_ties: bool, phase: u8, origin: Pos) -> Snapshot {
    let mut r = Run::new(sc);
    r.java_ties = java_ties;
    r.native_origin = origin;
    r.persisted.clock = usize::from(phase);
    r.persisted.phase = phase;
    execute(sc, r)
}

fn execute(sc: &Scenario, r: Run) -> Snapshot {
    execute_with(sc, r, |_, _| {})
}

/// Runs the scenario, telling `at` of each snapshot taken, before the tick's actions.
pub(crate) fn execute_with(sc: &Scenario, mut r: Run, mut at: impl FnMut(&Run, u32)) -> Snapshot {
    let mut checkpoints = BTreeMap::new();
    for t in 0..sc.ticks {
        if sc.checkpoints.contains(&t) {
            checkpoints.insert(t, r.snapshot(sc));
            at(&r, t);
        }
        // A player places the blocks, one each tick.
        if let Some(b) = sc.blocks.get(t as usize) {
            r.place(b);
        }
        if let Some(b) = t.checked_sub(1).and_then(|p| sc.blocks.get(p as usize)) {
            r.set_motor(b);
        }
        for e in sc.events.iter().filter(|e| e.tick + 1 == t) {
            if let Some(b) = e.placed() {
                r.set_motor(&b);
            }
        }
        for e in sc.events.iter().filter(|e| e.tick == t) {
            if let Some(a) = &e.action {
                r.action(e.pos, a);
            }
            match (e.placed(), e.turn) {
                (Some(b), _) => r.place(&b),
                // `HandCrankBlock.useWithoutItem`: `turn(sneaking)`.
                (None, Some(back)) => {
                    r.refresh_sequencer_signals();
                    r.w.turn_crank(0, e.pos, back);
                    r.show_sequencer_writes();
                }
                (None, None) => {}
            }
        }
        r.tick();
        if r.native_failed {
            break;
        }
    }
    if !r.native_failed && sc.checkpoints.contains(&sc.ticks) {
        checkpoints.insert(sc.ticks, r.snapshot(sc));
        at(&r, sc.ticks);
    }
    let mut out = r.snapshot(sc);
    out.checkpoints = checkpoints;
    out
}

#[cfg(test)]
mod tests;
