//! Create's state for one open world: what each Create block state is (decoded once), and each
//! dimension's kinetic network. The game glue feeds it block changes and chunk loads, and walks
//! the level's block entities once a tick ([`BlockEntityTicks`]); the solve does nothing unless
//! something changed.

use crate::Block;
use crate::block_entity_order::{BlockEntityOrder, Idle, Segments, View, Walk};
use crate::config::{Server, Stress};
use crate::kinetics::{Event, Kinetics, SolveStats};
use crate::parts::{Settings, StateInfo, is_generating, is_kinetic, parts, parts_with};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn entity_view(block: Block) -> Option<View> {
    match block {
        Block::Chute | Block::SmartChute => Some(View::Chute),
        Block::FluidPipe
        | Block::EncasedFluidPipe
        | Block::GlassFluidPipe
        | Block::SmartFluidPipe
        | Block::FluidValve
        | Block::MechanicalPump => Some(View::Pipe),
        _ => None,
    }
}

/// Kinetic blocks whose block entity does nothing at its turn past `KineticBlockEntity.tick`
/// ([`BlockEntityTicks::turn`]); a belt's segment, unless it is the controller.
fn only_turns(block: Block) -> bool {
    matches!(
        block,
        Block::Belt
            | Block::Shaft
            | Block::AndesiteEncasedShaft
            | Block::BrassEncasedShaft
            | Block::MetalGirderEncasedShaft
            | Block::PoweredShaft
            | Block::GantryShaft
            | Block::Cogwheel
            | Block::LargeCogwheel
            | Block::AndesiteEncasedCogwheel
            | Block::BrassEncasedCogwheel
            | Block::AndesiteEncasedLargeCogwheel
            | Block::BrassEncasedLargeCogwheel
            | Block::Gearbox
            | Block::Gearshift
            | Block::Clutch
            | Block::EncasedChainDrive
            | Block::AdjustableChainGearshift
            | Block::ChainConveyor
            | Block::RotationSpeedController
            | Block::CreativeMotor
            | Block::Flywheel
            | Block::Speedometer
            | Block::Stressometer
    )
}

/// Whether Create keeps the block entity when `old` is replaced by `new`: the same block, or one
/// whose `onRemove` keeps it for its own kind (`ValveHandleBlock`, `NixieTubeBlock` and
/// `ToolboxBlock` for another colour; `FunnelBlock` and `BeltFunnelBlock` for the other form of
/// the same material, `isOfSameType`).
pub fn keeps_block_entity(old: Block, new: Block) -> bool {
    use crate::dye::{is_nixie_tube, is_toolbox, is_valve_handle};
    let funnel = |b| match b {
        Block::AndesiteFunnel | Block::AndesiteBeltFunnel => Some(false),
        Block::BrassFunnel | Block::BrassBeltFunnel => Some(true),
        _ => None,
    };
    old == new
        || (is_valve_handle(old) && is_valve_handle(new))
        || (is_nixie_tube(old) && is_nixie_tube(new))
        || (is_toolbox(old) && is_toolbox(new))
        || funnel(old).is_some_and(|brass| funnel(new) == Some(brass))
}

/// `KineticBlock.areStatesKineticallyEquivalent` and its block overrides.
fn kinetically_equivalent(a: Block, x: &StateInfo, b: Block, y: &StateInfo) -> bool {
    let axis = |b, s| parts(b, s, &Settings::default()).map(|p| p.axis);
    a == b
        && axis(a, x) == axis(b, y)
        && match b {
            Block::SequencedGearshift => false,
            Block::AdjustableChainGearshift | Block::GantryShaft => x.powered == y.powered,
            Block::AndesiteEncasedCogwheel
            | Block::BrassEncasedCogwheel
            | Block::AndesiteEncasedLargeCogwheel
            | Block::BrassEncasedLargeCogwheel => {
                x.top_shaft == y.top_shaft && x.bottom_shaft == y.bottom_shaft
            }
            Block::Belt => x.belt.map(|s| s.part) == y.belt.map(|s| s.part),
            _ => true,
        }
}

/// Every Create block state, by `state - first`: its block, its decoded properties, and whether it
/// holds kinetic parts. Built once when a world opens, never per tick.
pub struct StateTable {
    pub storage_types: HashMap<u32, usize>,
    /// The track material of each state of another mod's track.
    pub track_materials: HashMap<u32, std::sync::Arc<str>>,
    first: u32,
    block: Vec<Block>,
    info: Vec<StateInfo>,
    kinetic: Vec<bool>,
    entity: Vec<bool>,
}

impl StateTable {
    /// From the registry's states `first..first + n`: each name (`create:shaft`) and properties.
    pub fn new<'a, P>(first: u32, states: impl Iterator<Item = (&'a str, P)>) -> StateTable
    where
        P: Iterator<Item = (&'a str, &'a str)>,
    {
        let mut t = StateTable {
            storage_types: HashMap::new(),
            track_materials: HashMap::new(),
            first,
            block: Vec::new(),
            info: Vec::new(),
            kinetic: Vec::new(),
            entity: Vec::new(),
        };
        for (name, props) in states {
            let block = name
                .strip_prefix("create:")
                .and_then(Block::from_name)
                // A Create id this build doesn't know (another version's): inert.
                .unwrap_or(Block::AndesiteCasing);
            t.kinetic.push(keeps_state(block));
            t.block.push(block);
            // AllBlockEntityTypes supplies block eligibility; these newBlockEntity
            // overrides additionally decide whether this particular state creates one:
            // TrackBlock requires HAS_BE (the property "turn"); SlidingDoorBlock excludes the upper half.
            let mut track_entity = false;
            let mut upper = false;
            let mut info = StateInfo::read(props.inspect(|&(key, value)| {
                if key == "turn" {
                    track_entity = value == "true";
                }
                if key == "half" {
                    upper = value == "upper";
                }
            }));
            if block != Block::Belt {
                info.belt = None;
            }
            t.info.push(info);
            t.entity.push(
                block.has_block_entity()
                    && (block != Block::Track || track_entity)
                    && (!crate::dye::is_sliding_door(block) || !upper),
            );
        }
        t
    }

    #[inline]
    fn offset(&self, state: u32) -> usize {
        state.wrapping_sub(self.first) as usize
    }

    /// The Create block of a state id, if it is one.
    #[inline]
    pub fn get(&self, state: u32) -> Option<(Block, &StateInfo)> {
        let i = self.offset(state);
        Some((*self.block.get(i)?, self.info.get(i)?))
    }

    /// The state of the same block as `state` with `powered` set to `powered`.
    pub fn with_powered(&self, state: u32, powered: bool) -> Option<u32> {
        let (block, info) = self.get(state)?;
        let want = StateInfo { powered, ..*info };
        (0..self.block.len())
            .find(|&k| self.block[k] == block && self.info[k] == want)
            .map(|k| self.first + k as u32)
    }

    /// The belt segment of a state id, if it is a `create:belt` (guaranteed by `StateTable::new`).
    #[inline]
    pub fn belt_segment(&self, state: u32) -> Option<crate::belt::Segment> {
        self.get(state)?.1.belt
    }

    /// Whether a state is a Create block this keeps (kinetic, or with state of its own like a
    /// depot): the bit test of the hot hooks.
    #[inline]
    pub fn is_kinetic(&self, state: u32) -> bool {
        self.kinetic
            .get(self.offset(state))
            .copied()
            .unwrap_or(false)
    }

    /// Whether this state creates an entity (TrackBlock.HAS_BE and lower door halves included).
    fn has_block_entity(&self, state: u32) -> bool {
        self.entity
            .get(self.offset(state))
            .copied()
            .unwrap_or(false)
    }

    pub fn first(&self) -> u32 {
        self.first
    }

    pub fn len(&self) -> usize {
        self.block.len()
    }

    pub fn is_empty(&self) -> bool {
        self.block.is_empty()
    }
}

/// One dimension's Create state.
#[derive(Default)]
pub struct Dimension {
    config: Arc<Server>,
    pub kinetics: Kinetics,
    /// Kinetic block positions per loaded column, to forget them when it unloads.
    columns: HashMap<(i32, i32), Vec<[i32; 3]>>,
    /// Block entity settings that change a part (a motor's speed), by position.
    settings: HashMap<[i32; 3], Settings>,
    /// The state of each kinetic block, by position.
    states: HashMap<[i32; 3], u32>,
    /// Columns whose saved data changed, to mark unsaved when the dimension is in place.
    pub unsaved: Vec<(i32, i32)>,
    /// Java crank/valve block entity use state, including the unsaved valve cooldown.
    handles: HashMap<[i32; 3], crate::valve::Handle>,
    /// Handles whose saved use state changed since the glue last wrote it.
    handle_changes: HashSet<[i32; 3]>,
    /// The cranks' tick is due in this tick's block-entity pass (`tick_cranks`).
    cranks_due: bool,
    /// The level's block entities are ticking ([`CreateWorld::begin_block_entities`]), and
    /// whether the cranks tick among them.
    entities_ticking: bool,
    cranks_ticking: bool,
    /// Sliding doors whose `open` changed, for the glue to apply Create's rules after the tick;
    /// the lower halves that came to stand somewhere, to look at redstone then (`deferUpdate`);
    /// and those whose panel still slides (`SlidingDoorBlockEntity.animation`), the only doors
    /// that tick.
    pub door_changes: Vec<crate::door::Change>,
    pub doors_placed: Vec<[i32; 3]>,
    pub doors: HashMap<[i32; 3], crate::door::Slide>,
    /// Millstones and their state (`MillstoneBlockEntity.timer`, last recipe).
    pub millstones: HashMap<[i32; 3], crate::processing::Millstone>,
    /// Blocks whose settings changed (a generator's speed may have): the sources tell their
    /// clients what they generate.
    pub generator_changes: Vec<[i32; 3]>,
    /// Water wheels, to look at their flow every 60 ticks (`setLazyTickRate(60)`, `lazyTick`).
    wheels: HashMap<[i32; 3], crate::block_entity::SmartBlockEntity>,
    /// Water wheels to look at now: placed, or a neighbour changed.
    wheel_checks: Vec<[i32; 3]>,
    /// Large water wheels whose scheduled tick came: a placed one or one whose frame changed
    /// (`LargeWaterWheelBlock.onPlace`; `WaterWheelStructuralBlock.updateShape` schedules it),
    /// which rebuilds the frame and looks at the flow after the tick.
    pub large_wheel_checks: Vec<[i32; 3]>,
    /// Frame cells whose own scheduled tick came (`WaterWheelStructuralBlock.updateShape`
    /// schedules it for a cell that no longer holds its wheel; `tick` takes it away).
    pub frame_ticks: Vec<[i32; 3]>,
    /// Wheels whose frame cell went while it still held them, for the host to break
    /// (`WaterWheelStructuralBlock.onRemove`: `level.destroyBlock(master, true)`).
    broken_wheels: Vec<[i32; 3]>,
    /// Blocks whose redstone power may have changed (a clutch or gearshift that was placed or
    /// whose neighbour changed), checked after the level's tick.
    redstone: Vec<[i32; 3]>,
    /// The shape updates chain drives are due from the block changes so far
    /// (`ChainDriveBlock.getStateForPlacement` and `updateShape`), for the host to carry out.
    /// They outlive a column's unloading: they belong to changes already made.
    chain_shapes: crate::chain::Shapes,
    /// `LevelChunkTicks` for Create's blocks: a neighbour change makes a block look again in
    /// the next tick's block-tick phase, before block entities tick. `GearshiftBlock`'s
    /// `detachKinetics` schedules its re-attach at `TickPriority.EXTREMELY_HIGH` and
    /// `SequencedGearshiftBlock` its power check at `NORMAL`, so the queue runs the re-attach
    /// first. The ticks belong to the block change, not the entities: a reload that replaces
    /// every block entity still owes them (issue #95).
    block_ticks: crate::scheduled::ScheduledTicks,
    /// Depots and their held stack's motion; the stacks are in their block entities' slots.
    pub depots: HashMap<[i32; 3], Option<crate::depot::Held>>,
    /// Merging depots' (ejectors') stacks still sliding in to join the held one
    /// (`DepotBehaviour.incoming`), whole, and those of removed depots to drop
    /// (`DepotBehaviour.destroy`).
    pub depot_incoming: HashMap<[i32; 3], Vec<crate::depot::Incoming>>,
    pub depot_drops: Vec<([i32; 3], String, u8)>,
    /// What lay on removed item drains, to drop where they were (`ItemDrainBlock.onRemove`).
    pub drain_drops: Vec<([i32; 3], String, u8)>,
    /// Depots whose held stack still slides.
    pub sliding: Vec<[i32; 3]>,
    block_entities: BlockEntityOrder,
    /// Block entities placed and not loaded since (`KineticBlockEntity.wasMoved`).
    moved: HashSet<[i32; 3]>,
    /// Depots whose contents clients must see again (put down, taken, filled by a hopper).
    pub depot_changes: Vec<[i32; 3]>,
    /// Mechanical presses, their `PressingBehaviour` and the basin operator each is; what was
    /// saved for those not placed yet.
    pub presses: HashMap<[i32; 3], crate::press::Press>,
    press_saved: HashMap<[i32; 3], crate::press::Press>,
    /// Presses whose cycle clients must see again (started, head down, done).
    pub press_changes: Vec<[i32; 3]>,
    /// Belts by controller, and each segment's controller.
    pub belts: HashMap<[i32; 3], Belt>,
    pub belt_of: Segments<[i32; 3]>,
    /// Belts whose items or shape clients must see again.
    pub belt_changes: Vec<[i32; 3]>,
    /// Controllers whose persisted inventory changed since publication.
    belt_saved_changes: std::collections::HashSet<[i32; 3]>,
    /// Controllers whose items only moved since publication.
    belt_moves: std::collections::HashSet<[i32; 3]>,
    /// Committed images of stores a host transaction is writing: what a save writes until the
    /// outermost transaction closes.
    pub(crate) tx_committed: HashMap<(crate::journal::Store, [i32; 3]), crate::journal::Image>,
    /// Segments to replace because their neighbour broke, and items a broken belt drops (with
    /// the controller and segment they were on, the belt's length and the speed it turned at).
    pub belt_breaks: Vec<[i32; 3]>,
    /// Where a belt was cut and the rest of it was not loaded: the cell that broke, and the segment
    /// after it, which breaks once its column is there ([`CreateWorld::cut_belts_came`]). Kept with
    /// the column of the first.
    belt_cuts: std::collections::BTreeSet<BeltCut>,
    /// Those whose second cell breaks now: that doesn't reach back to the first. So is a segment
    /// placed since, by a command or a structure, beside one still to break.
    belt_cuts_due: HashSet<BeltCut>,
    /// A column loaded since the cut belts were last looked at.
    belts_came: bool,
    /// Controllers of the belts those segments broke, whose items are to drop.
    belt_copied_over: HashSet<[i32; 3]>,
    /// Positions a write that suppresses drops cleared since the last tick, as `/clone move` does
    /// its source, and whether a belt's items were still kept there.
    moved_away: HashMap<[i32; 3], bool>,
    pub belt_drops: Vec<([i32; 3], crate::belt::Segment, i32, crate::belt::Item, f32)>,
    /// Inventories kept until their belts' chains are whole.
    belt_saved: HashMap<[i32; 3], StagedBelt>,
    /// Belt segments the belt slicer takes away (`UPDATE_MOVE_BY_PISTON`): their removal
    /// breaks no neighbour and drops nothing.
    belt_quiet: std::collections::HashSet<[i32; 3]>,
    /// Segments whose `beltLength` is not 0 with no belt formed here: restored before the rest
    /// of their saved chain, or left standing when part of it unloaded. `BeltBlockEntity.tick`
    /// runs no `initBelt` for them.
    belt_waiting: Segments<()>,
    /// The cells a landing could not write, for each belt segment it wrote, until the segment's
    /// first `initBelt`: the blocks `Contraption.addBlocksToWorld` skips, never belts.
    belt_landed: HashMap<[i32; 3], std::sync::Arc<std::collections::HashSet<[i32; 3]>>>,
    /// What a segment's block entity holds (`controller`, `index`, `beltLength`) where its
    /// controller's live chain no longer runs through it: `initBelt` points only the chain it
    /// walks at its controller, and the rest keep what they had (a belt joined from the side
    /// leaves its old controller running a belt of its own).
    belt_stale: HashMap<[i32; 3], crate::belt::SavedSegment>,
    /// What each segment's block entity is known to hold of its chain (none: an empty record), so
    /// that only another one is written.
    belt_written: HashMap<[i32; 3], Option<crate::belt::SavedSegment>>,
    /// The controllers whose saved chain is not whole here, each behind the cell it stops at.
    belt_awaited: std::collections::BTreeSet<([i32; 3], [i32; 3])>,
    /// Those of them whose chain may go on since: the next segment restored tries them.
    belt_due: std::collections::BTreeSet<[i32; 3]>,
    /// How often a saved chain was walked to form its belt.
    #[cfg(test)]
    belt_walks: usize,
    /// The `inventory` a segment's block entity kept when it stopped being a controller
    /// (`clearKineticInformation`): nothing saves, moves or drops it, and it is the belt's again
    /// if `initBelt` makes the segment a controller.
    belt_hidden: HashMap<[i32; 3], crate::belt::Inventory>,
    /// The belt whose turn is running, with its stacks as they stand, while another mod's machine
    /// over it is asked: its `items` is empty for the turn, and an insert onto it checks against
    /// these, as Java's against the live `BeltInventory`.
    belt_turn: Option<([i32; 3], crate::belt::Inventory)>,
    /// Latches whose inputs may have changed, looked at after the tick
    /// (`checkTickOnNeighbor`), and their scheduled ticks (position, game time due).
    pub latch_checks: Vec<[i32; 3]>,
    pub latch_ticks: Vec<([i32; 3], i64)>,
    /// Brass diodes' block entities; the ones whose tick changes something (the only ones that
    /// tick); what was saved for those not placed yet (`state`, delay); diodes whose input may
    /// have changed, with the delay of the tick that follows (`checkTickOnNeighbor`,
    /// `setPlacedBy`); and their scheduled block ticks (position, game time due).
    pub diodes: HashMap<[i32; 3], crate::diode::Diode>,
    pub diode_running: Vec<[i32; 3]>,
    diode_saved: HashMap<[i32; 3], (i32, i32)>,
    pub diode_checks: Vec<([i32; 3], i64)>,
    pub diode_ticks: Vec<([i32; 3], i64)>,
    /// Rose quartz lamps whose neighbours changed, and their scheduled ticks (position, game
    /// time due).
    pub lamp_checks: Vec<[i32; 3]>,
    pub lamp_ticks: Vec<([i32; 3], i64)>,
    /// Fluid tanks: each tank block's controller and each controller's tank; tanks saved with
    /// a column wait here for their controller.
    pub tanks: crate::tank::Tanks,
    tank_saved: HashMap<[i32; 3], crate::tank::SavedTank>,
    /// Creative fluid tanks joined as tanks are (`CreativeFluidTankBlockEntity` is a
    /// `FluidTankBlockEntity` of its own type): each controller's size and fluid; the fluid of
    /// each block is also `plumbing.creative`'s. Saved sizes wait here for their controller.
    pub creative_tanks: crate::tank::Tanks,
    creative_tank_saved: HashMap<[i32; 3], crate::tank::Multi>,
    /// Tank blocks clients must see again (a controller's fluid, or none).
    pub tank_changes: Vec<[i32; 3]>,
    /// Tank blocks whose clients restart their drawn level at the fill
    /// (`FluidTankBlockEntity.forceFluidLevelUpdate`): a tank formed, split or loaded.
    pub tank_forced: Vec<[i32; 3]>,
    /// Tank blocks whose `top`, `bottom` and `shape` follow their tank again.
    pub tank_states: Vec<[i32; 3]>,
    /// Windmill bearings whose sails are assembled, by bearing; loaded ones wait for their
    /// bearing; right-clicks waiting for the next tick (`assembleNextTick`); bearings
    /// clients must see again; and structures whose bearing broke, to put back.
    pub windmills: HashMap<[i32; 3], Windmill>,
    windmill_saved: HashMap<[i32; 3], Windmill>,
    pub windmill_assemble: Vec<[i32; 3]>,
    pub windmill_changes: Vec<[i32; 3]>,
    /// Encased fans, and the ones turning: only those tick.
    pub fans: HashMap<[i32; 3], Fan>,
    pub running_fans: HashSet<[i32; 3]>,
    /// Which of `fans` are other mods' air sources (`create::api::fan::register_air_source`):
    /// they blow while their callback answers a current, not by kinetic speed, and tick before
    /// the level's block entities.
    pub addon_fans: HashSet<[i32; 3]>,
    /// Nozzles (`NozzleBlockEntity`): they act only while the fan behind them ticks; those whose
    /// neighbour changed look at their fan after the tick (`neighborChanged`, `canSurvive`).
    pub nozzles: HashMap<[i32; 3], crate::nozzle::Nozzle>,
    pub nozzle_checks: Vec<[i32; 3]>,
    /// Crushing wheels whose controllers must be looked at (placed, removed, speed changed), and
    /// the controllers: their state and crushing speed; the turning ones tick. Contents saved with
    /// a column wait for their controller.
    pub crusher_checks: Vec<[i32; 3]>,
    /// Crushing wheels, which look at their controllers again every 21 ticks
    /// (`setLazyTickRate(20)`, `lazyTick`).
    crushing_wheels: HashMap<[i32; 3], crate::block_entity::SmartBlockEntity>,
    pub crushers: HashMap<[i32; 3], (crate::crusher::Crusher, f32)>,
    pub running_crushers: Vec<[i32; 3]>,
    /// The inventories of removed crushing wheel controllers and saws, for their block entities'
    /// removal to spill (`CrushingWheelControllerBlock.onRemove`, `SawBlockEntity.destroy`).
    pub removed_inventories: HashMap<[i32; 3], Vec<Option<crate::processing::Stack>>>,
    crusher_saved: HashMap<[i32; 3], crate::crusher::Crusher>,
    /// Blaze burners' fuel (a lit one's block entity: an empty one has none), the burning ones
    /// (the only ones that tick), and fuel saved with a column waiting for its burner.
    pub burners: HashMap<[i32; 3], crate::burner::Burner>,
    pub burning: Vec<[i32; 3]>,
    /// Burners whose block changed or that read data: one without fuel smoulders in the next tick
    /// (`BlazeBurnerBlockEntity.tick`'s `updateBlockState`, which a burner set by a command meets).
    pub burner_checks: Vec<[i32; 3]>,
    /// Burners whose clients are to be told whether they are creative (`isCreative`, which
    /// Create's update tag carries): one placed or loaded, that read data or that took a
    /// creative blaze cake. Taken by the glue.
    pub burners_told: Vec<[i32; 3]>,
    /// Straight tracks that were placed: they look for a portal beside them in the next tick
    /// (`TrackBlock.onPlace` schedules `tick`, whose `connectToPortal` does).
    pub portal_checks: Vec<[i32; 3]>,
    /// And whether its column held it, which an empty burner reads too.
    burner_saved: HashMap<[i32; 3], (crate::burner::Burner, bool)>,
    /// Redstone links and their networks; the saved frequencies and input of links not placed
    /// yet; links whose input to read again (placed, a neighbour changed, toggled); receivers
    /// whose signal changed (their block and its neighbours to update).
    pub links: crate::link::Links,
    /// Curved track at its track blocks (`TrackBlockEntity.connections`).
    pub track_curves: crate::track_curves::Curves,
    link_saved: HashMap<[i32; 3], (crate::link::Key, i32)>,
    pub link_checks: Vec<[i32; 3]>,
    pub link_changes: Vec<[i32; 3]>,
    /// Links whose frequencies clients should see again (tuned, loaded, gone).
    pub link_shown: Vec<[i32; 3]>,
    /// Frequencies held down on linked controllers (`LinkedControllerServerHandler`), and the
    /// lecterns holding a controller.
    pub controllers: crate::controller::Server,
    pub lecterns: HashMap<[i32; 3], crate::controller::Lectern>,
    /// Andesite tunnels to shape again: after their own neighbour changed (`updateShape`, a
    /// state that still fits is kept), and after their belt's did or they were placed
    /// (`updateTunnel`, `getStateForPlacement`: the new shape at once); those just placed
    /// (`onPlace`: their connections).
    pub tunnel_checks: Vec<[i32; 3]>,
    /// Deployers and their cycle and held stack, what was saved for those not placed yet, and
    /// those whose stroke clients must see again; the cracks of removed ones (deployer, block)
    /// to clear.
    pub deployers: HashMap<[i32; 3], crate::deployer::Deployer>,
    deployer_saved: HashMap<[i32; 3], crate::deployer::Deployer>,
    brass_saved: HashMap<[i32; 3], crate::tunnel::SavedBrass>,
    pub deployer_changes: Vec<[i32; 3]>,
    /// Removed deployers, for their block entity's removal to spill their fake player's stacks
    /// with their components and wear (`DeployerBlockEntity.discardPlayer`).
    pub removed_deployers: HashMap<[i32; 3], crate::deployer::Deployer>,
    /// Deployers a command replaced and the way they faced: what [`Self::removed_deployers`] has of
    /// them drops at the next tick.
    pub deployers_left: Vec<([i32; 3], crate::kinetics::Dir)>,
    pub deployer_cracks: Vec<([i32; 3], [i32; 3])>,
    /// Gantry shafts whose place in their line may have changed (`updateShape`), carriages to try
    /// to start (`queueAssembly`), and the moving gantries.
    pub gantry_checks: Vec<[i32; 3]>,
    /// Mechanical crafters and their phase and grid, those at work (the only ones that tick),
    /// those to look at (an item put in, turning), and what broken ones held.
    pub crafters: HashMap<[i32; 3], crate::crafter::Crafter>,
    pub crafting: Vec<[i32; 3]>,
    pub crafter_checks: Vec<[i32; 3]>,
    pub crafter_drops: Vec<([i32; 3], crate::crafter::Stack)>,
    /// Crafters of a broken one's chain: they threw out their grids and are idle; what waits in
    /// their slots goes too (`eject`), and their clients are told.
    pub crafter_ejected: HashSet<[i32; 3]>,
    /// Crafters at work that were left idle, for their clients to be told.
    pub crafter_shown: Vec<[i32; 3]>,
    /// A crafter was placed or turned since the first of those was listed, which may join another
    /// chain.
    crafter_joined: bool,
    /// Crafters of a chain of which `/clone move` took some: those left at the next tick throw
    /// out theirs, as the copies have the others'.
    crafter_left: HashSet<[i32; 3]>,
    crafter_cuts: HashSet<crate::crafter::Cut>,
    /// A column loaded since the cut chains were last looked at.
    chains_came: bool,
    /// Crafters that went (broken, carried away or unloaded with their chunk), for what was
    /// kept of them to be forgotten.
    pub crafter_removed: Vec<[i32; 3]>,
    /// Crafters joined with the wrench (`ConnectedInput`), saved with their chunk; one alone
    /// has no entry.
    pub crafter_inputs: crate::crafter_input::Inputs,
    /// Crafters whose group may have changed, for their casings to be joined anew.
    pub crafter_regroup: Vec<[i32; 3]>,
    /// Crafters with a slot cover (`covered`), saved with their chunk.
    pub crafter_covers: HashSet<[i32; 3]>,
    /// Crafters whose neighbours changed, to look at their power; those seen unpowered (any
    /// other counts as powered before, as Create's `wasPoweredBefore` starts).
    pub crafter_power_checks: Vec<[i32; 3]>,
    pub crafter_unpowered: HashSet<[i32; 3]>,
    /// Deployers whose neighbours changed, to look at their power (`redstoneLocked`).
    pub deployer_power_checks: Vec<[i32; 3]>,
    pub gantry_assemble: Vec<[i32; 3]>,
    /// Carriages to ask `canSurvive`: placed or loaded (`initialize`), or whose shaft changed
    /// (`neighborChanged`).
    pub gantry_survive: Vec<[i32; 3]>,
    pub gantries: Vec<crate::gantry::Moving>,
    /// What the bearings on moving structures hold upright ([`crate::cabin`]).
    pub cabins: Vec<crate::cabin::Cabin>,
    /// The keys of the gantries taken out for their tick ([`Self::take_gantries`]).
    gantries_out: Vec<[i32; 3]>,
    /// Mechanical bearings with `assembleNextTick` set (`MechanicalBearingBlockEntity.onSpeedChanged`,
    /// or a click on one not running), for their next tick.
    pub bearing_checks: Vec<[i32; 3]>,
    pub tunnel_fresh: Vec<[i32; 3]>,
    /// Tunnels whose block below changed (`BeltTunnelBlock.neighborChanged` from below, the one
    /// place `canSurvive` is checked).
    pub tunnel_survive: Vec<[i32; 3]>,
    /// Brass tunnels and what they hold to hand out.
    pub brass: HashMap<[i32; 3], crate::tunnel::Brass>,
    /// Brass tunnels whose block entity was just created, placed or loaded
    /// (`BeltTunnelBlockEntity.initialize` → `updateTunnelConnections`): their connections
    /// are looked at before their first tick.
    pub brass_initialize: Vec<[i32; 3]>,
    /// The loaded basins, whose spout output looks for somewhere to go (`lazyTick`).
    pub basins: HashMap<[i32; 3], crate::block_entity::SmartBlockEntity>,
    /// Basins' fluid tanks (`BasinBlockEntity`'s inputs and outputs).
    pub basin_fluids: HashMap<[i32; 3], crate::basin::Tanks>,
    /// Basins whose tanks changed: their clients are told (taken by the glue).
    pub basin_changes: Vec<[i32; 3]>,
    /// Linear chassis ranges set with the wrench (`ChassisScrollValueBehaviour`; others 8).
    pub chassis_range: HashMap<[i32; 3], i32>,
    /// Chassis whose clients are to be told their range.
    pub chassis_told: Vec<[i32; 3]>,
    /// The option picked on a contraption anchor's value box (`ScrollOptionBehaviour`): a
    /// bearing's or piston's movement mode, a windmill's direction, a clock's hands; 0 (the
    /// first option) when none is kept.
    pub scroll_options: HashMap<[i32; 3], u8>,
    pub tunnels_new: Vec<[i32; 3]>,
    /// Mechanical mixers, their cycle and the basin operator each is (the running ones tick at
    /// their turn); what was saved for those not placed yet.
    pub mixers: HashMap<[i32; 3], crate::basin::Mixer>,
    mixer_saved: HashMap<[i32; 3], crate::basin::Mixer>,
    /// The basins whose `contentsChanged` is set: at their next turn the operator above is asked
    /// to look.
    pub basin_contents: HashSet<[i32; 3]>,
    /// Pumps and what their pipes reach, the turning ones (the only ones that tick), pipes to
    /// connect again, and whether pipes, pumps or tanks changed since the ends were found.
    pub fluid_transport: crate::fluids::runtime::Transport,
    pub pipe_checks: Vec<[i32; 3]>,
    /// Fluid valves, smart pipe filters, hose pulleys, creative fluid tanks, steam whistles.
    pub plumbing: crate::plumbing::Plumbing,
    /// Mechanical pistons: those asked to start or stop (`assembleNextTick`, after a speed
    /// change), and the moving ones with what they carry (the only ones that tick).
    pub piston_checks: Vec<[i32; 3]>,
    pub pistons: HashMap<[i32; 3], Moving>,
    /// Pistons loaded moving, stalled or going on again: clients see them after their next turn.
    pub piston_changes: Vec<[i32; 3]>,
    /// Pistons whose exception a pole placed behind them clears (`MechanicalPistonBlock.tick`
    /// after its `neighborChanged`), for the host to forget it.
    pub piston_exception_clears: Vec<[i32; 3]>,
    /// Anchors whose structure was turned round or stopped (`Contraption.stop` in
    /// `onSpeedChanged`): the host stops its actors before they tick again.
    pub turned_structures: Vec<[i32; 3]>,
    /// Bearings, pistons, pulleys and elevators whose block went while they moved, in that order:
    /// their structures go back (`remove` → `disassemble`).
    pub removed_anchors: Vec<RemovedAnchor>,
    /// Which of them, and of those that landed since, the columns on disk still hold.
    pub on_disk: crate::kept::OnDisk,
    /// Super glue areas (`SuperGlueEntity`), saved with the column holding each.
    pub glue: Vec<crate::glue::Glue>,
    /// Stickers whose neighbour changed: their power is read again after the level's tick.
    pub sticker_checks: Vec<[i32; 3]>,
    /// Clockwork bearings, rope pulleys, elevators and their contacts (`lifts.rs`).
    pub lifts: crate::lifts::Lifts,
    /// Display links, the nixie tubes and display boards they write to (`display.rs`).
    pub displays: crate::display::Displays,
    /// Analog levers (`lever.rs`), smart observers and threshold switches (`observe.rs`).
    pub levers: crate::lever::Levers,
    pub detectors: crate::observe::Detectors,
    /// Chutes holding a stack: where it is (1 top, 0 bottom); the only ones that tick.
    /// Set through `set_chute_position`, which marks the column to be saved.
    pub chutes: HashMap<[i32; 3], f32>,
    /// Stack positions loaded (`ChuteBlockEntity.read`'s `ItemPosition`), kept until their chute
    /// is found.
    pub(crate) chute_saved: HashMap<[i32; 3], f32>,
    /// Empty chutes that may take from the inventory above them.
    pub chute_pulls: crate::chute::Pulls,
    /// Smart chutes' filters, saved with their column.
    pub chute_filters: HashMap<[i32; 3], crate::filter::Filter>,
    /// The amount boards of brass funnels' and smart chutes' filter slots that were set (the
    /// others take up to a stack), saved with their column and kept by the same blocks as
    /// `chute_filters`.
    pub filter_amounts: HashMap<[i32; 3], crate::board::FilterAmount>,
    /// Chutes whose shape or facing is looked at again after the tick
    /// (`AbstractChuteBlock.updateDiagonalNeighbour` and `onRemove` schedule them a tick).
    pub chute_shapes: Vec<[i32; 3]>,
    /// Brass tunnels' side filters (`SidedFilteringBehaviour`), by tunnel and side.
    pub tunnel_filters: HashMap<([i32; 3], crate::kinetics::Dir), crate::filter::Filter>,
    /// Filter items whose block was broken (`FilteringBehaviour.destroy`): the glue drops them.
    pub dropped_filters: Vec<([i32; 3], crate::filter::Filter)>,
    /// Item vault blocks and the vaults they form.
    pub vaults: crate::vault::Vaults,
    /// The drills and the saws (`BlockBreakingKineticBlockEntity`), which tick like any block
    /// entity, turning or not.
    pub drills: HashMap<[i32; 3], crate::drill::Breaker>,
    /// Removed breakers that showed cracks, for the level to clear (`invalidate`).
    pub breaker_cracks: Vec<([i32; 3], [i32; 3])>,
    /// Cuckoo clocks that turn (the only ones that look at the time), and the animations
    /// running: what, and its progress.
    pub cuckoo_turning: Vec<[i32; 3]>,
    pub cuckoos: HashMap<[i32; 3], (crate::cuckoo::Animation, u32)>,
    /// Saws holding items (the only ones that tick) and their processing.
    pub saws: HashMap<[i32; 3], crate::saw::Saw>,
    /// Spouts and their tank and cycle; those holding fluid tick.
    pub spouts: HashMap<[i32; 3], crate::spout::Spout>,
    /// Item drains, their held stack and tank; those holding items tick.
    pub drains: HashMap<[i32; 3], crate::drain::Drain>,
    /// Funnels and belt funnels and the game tick each looks again at (`extractionCooldown`; 0
    /// now, `u64::MAX` dormant until its state changes): only due funnels take a turn in the
    /// transport walk.
    pub funnels: HashMap<[i32; 3], u64>,
    /// `TransferCooldown` read before the funnel's block loads, as a due tick.
    pub(crate) funnel_saved: HashMap<[i32; 3], u64>,
    /// Funnels whose `InvManipulationBehaviour.targetCapability` is still null: freshly placed or
    /// loaded (until `SmartBlockEntity.tick` -> `initialize` -> `findNewCapability` runs at the
    /// funnel's turn in `BlockEntityTicks`), or invalidated by a neighbour change behind the funnel
    /// (`AbstractFunnelBlock.neighborChanged` -> `CapManipulationBehaviourBase.onNeighborChanged`).
    pub(crate) funnel_inv_pending: HashSet<[i32; 3]>,
    /// Funnels whose block below changed (`updateShape`): a horizontal funnel over a belt becomes
    /// a belt funnel, a belt funnel off its belt a funnel again, and a belt funnel's shape
    /// follows the belt.
    pub funnel_shapes: Vec<[i32; 3]>,
    /// Mechanical arms: their points, phase and held stack, the awake ones and what wakes them;
    /// what removed ones held.
    pub arms: crate::arm::Arms,
    pub arm_drops: Vec<([i32; 3], String, u8)>,
    /// Arms and weighted ejectors whose redstone input is read again (placed, a neighbour
    /// changed: `redstoneUpdate`, `updateSignal`).
    pub arm_signals: Vec<[i32; 3]>,
    /// Weighted ejectors (their launcher, plate and stacks in flight; the stacks on them are
    /// their depot's), ticked with their block entity by the shared transport walk, what was
    /// saved for those not placed yet, those clients must see again, and stacks in flight of
    /// removed ones to drop (position, motion, item).
    pub ejectors: HashMap<[i32; 3], crate::ejector::Ejector>,
    pub ejector_saved: HashMap<[i32; 3], crate::ejector::Ejector>,
    pub ejector_changes: Vec<[i32; 3]>,
    pub ejector_drops: Vec<([f64; 3], [f64; 3], String, u8)>,
    /// Speedometers and stressometers and what clients were last told, and those clients must
    /// be told of again (their needle moved after a solve).
    pub gauges: HashMap<[i32; 3], crate::gauge::Gauge>,
    pub gauge_changes: Vec<[i32; 3]>,
    /// Scratch for the gauges a solve looked at, kept to avoid allocating per solve.
    pub gauges_touched: Vec<[i32; 3]>,
    /// Blocks whose comparator output may have changed (a vault's or tank's block stands for
    /// the whole vault or tank): read again after the level's tick, comparators told when it
    /// moved (`setChanged`, `updateNeighbourForOutputSignal`). Nothing runs while empty.
    pub analog_checks: Vec<[i32; 3]>,
    /// The output comparators were last told of, for blocks whose contents change every tick
    /// while worked (fluid tanks, spouts, item drains): told again only when it moves.
    pub analog_levels: HashMap<[i32; 3], u8>,
    /// Boilers: tanks with steam engines on them (`BoilerData.isActive`), with those engines.
    /// Only they tick.
    pub boilers: HashMap<[i32; 3], SteamBoiler>,
    /// The data of boilers whose columns are unloaded, as their controller's block entity
    /// keeps it (`FluidTankBlockEntity.write`/`read`), read back when it loads.
    boiler_saved: HashMap<[i32; 3], crate::steam::SavedBoiler>,
    /// Tanks whose engines are counted again (`FluidTankBlockEntity.updateBoilerState`).
    pub boiler_checks: Vec<[i32; 3]>,
    /// Tanks loaded, or whose boiler data was read: their engines are counted (the port keeps
    /// them, Create only their number), but nothing evaluates in Create, so the heat stays the
    /// saved one unless it was saved still to be read (`BoilerData.read`'s `Update`).
    boiler_load_checks: Vec<[i32; 3]>,
    /// Boilers whose heat is read again (`needsHeatLevelUpdate`).
    pub boiler_heat_checks: Vec<[i32; 3]>,
    /// Scratch for the boilers sampling their supply this tick, kept to not allocate.
    pub boiler_sampled: Vec<[i32; 3]>,
    /// Where engines placed or removed have their shaft: it becomes a powered shaft or a plain
    /// one again (`SteamEngineBlock.onPlace`, `PoweredShaftBlock.tick`).
    pub engine_shafts: Vec<[i32; 3]>,
    /// Powered shafts and the engine driving each (`PoweredShaftBlockEntity.enginePos`).
    pub shaft_engine: HashMap<[i32; 3], [i32; 3]>,
    /// Backtanks and their air (`BacktankBlockEntity`); the saved ones not placed yet.
    pub backtanks: HashMap<[i32; 3], crate::equipment::Backtank>,
    backtank_saved: HashMap<[i32; 3], crate::equipment::Backtank>,
    /// Stationary portable storage interfaces (`PortableStorageInterfaceBlockEntity`), those
    /// whose timer runs (ticked), and those whose neighbour changed (their power read).
    pub psis: HashMap<[i32; 3], crate::psi::Stationary>,
    pub psi_running: Vec<[i32; 3]>,
    pub psi_checks: Vec<[i32; 3]>,
    /// Contraption controls blocks (filter, `Disabled`, `Powered`) and those whose neighbour
    /// changed; mechanical rollers' filter and mode; track observers' filters.
    pub controls: HashMap<[i32; 3], crate::actors::Controls>,
    pub controls_checks: Vec<[i32; 3]>,
    pub rollers: HashMap<[i32; 3], crate::actors::RollerSettings>,
    pub observer_filters: HashMap<[i32; 3], crate::filter::Filter>,
    /// Controller rails whose neighbour changed: their power is worked out again.
    pub rail_checks: Vec<[i32; 3]>,
}

impl Dimension {
    /// The crafters joined with the one at `pos` are to be looked at for their casings.
    pub fn regroup_crafters(&mut self, pos: [i32; 3]) {
        let group = crate::crafter_input::members(&self.crafter_inputs, pos);
        self.crafter_regroup.extend(group);
    }

    /// `toggleConnection` between the crafters at `a` and `b`; one left alone has no entry.
    pub fn toggle_crafters(&mut self, a: [i32; 3], b: [i32; 3]) {
        self.regroup_crafters(a);
        self.regroup_crafters(b);
        crate::crafter_input::toggle(&mut self.crafter_inputs, a, b);
        self.crafter_inputs
            .retain(|_, i| *i != crate::crafter_input::Input::default());
    }

    /// A burner's block entity comes to `pos`.
    fn add_burner(&mut self, pos: [i32; 3], burner: crate::burner::Burner) {
        if burner.burning() {
            self.burning.push(pos);
        }
        self.burners.insert(pos, burner);
        self.burners_told.push(pos);
    }

    /// The cell at `pos` holds `segment`, `before` until now: a chain that stopped there may go on,
    /// and one through a segment that was turned may go anywhere.
    fn belt_segment_came(
        &mut self,
        pos: [i32; 3],
        before: Option<crate::belt::Segment>,
        segment: crate::belt::Segment,
    ) {
        if self.belt_awaited.is_empty() || before == Some(segment) {
            return;
        }
        let here = match before {
            Some(_) => ([i32::MIN; 3], [i32::MIN; 3])..=([i32::MAX; 3], [i32::MAX; 3]),
            None => (pos, [i32::MIN; 3])..=(pos, [i32::MAX; 3]),
        };
        let due = self.belt_awaited.extract_if(here, |_| true);
        self.belt_due.extend(due.map(|(_, controller)| controller));
    }

    /// `Level.isLoaded`. A block already known here is.
    fn is_loaded(&self, pos: [i32; 3]) -> bool {
        self.states.contains_key(&pos) || self.kinetics.is_column_loaded(pos[0] >> 4, pos[2] >> 4)
    }

    /// Whether the contraption anchor `block` at `pos` has an assembly or a stop to answer at
    /// its next turn: a piston's, a bearing's, a clock's or a pulley's `assembleNextTick`, a
    /// windmill's or a gantry carriage's queued assembly, an elevator's click.
    pub fn assembles_next_tick(&mut self, block: Block, pos: [i32; 3]) -> bool {
        self.assembly_queue(block).is_some_and(|q| q.contains(&pos))
    }

    /// Whether the contraption anchor `block` at `pos` has anything for the host at its turn: an
    /// answer to `assembleNextTick`, or a running piston's, pulley's, elevator's or clock's movement.
    /// One saved before its kinetic state was waits for its network, as its base tick does.
    pub fn anchor_ticks(&mut self, block: Block, pos: [i32; 3]) -> bool {
        if self.kinetics.awaiting_legacy_load(pos) {
            return false;
        }
        if self.waits_for_speed_change(block, pos) {
            return self.piston_changes.contains(&pos);
        }
        self.assembles_next_tick(block, pos)
            || match block {
                Block::MechanicalPiston | Block::StickyMechanicalPiston => {
                    self.pistons.contains_key(&pos)
                }
                Block::RopePulley => self.lifts.pulleys.contains_key(&pos),
                Block::ClockworkBearing => self.lifts.clocks.contains_key(&pos),
                Block::ElevatorPulley => self.lifts.elevators.contains_key(&pos),
                _ => false,
            }
    }

    /// `LinearActuatorBlockEntity.waitingForSpeedChange` of the piston or rope pulley at `pos`:
    /// its `tick` returns before it looks at `assembleNextTick`. So does that of a pulley that mirrors
    /// another (`isPassive`).
    fn waits_for_speed_change(&self, block: Block, pos: [i32; 3]) -> bool {
        match block {
            Block::MechanicalPiston | Block::StickyMechanicalPiston => {
                self.pistons.get(&pos).is_some_and(|m| m.waiting)
            }
            Block::RopePulley | Block::ElevatorPulley => {
                let pulley = self.lifts.pulleys.get(&pos);
                pulley.is_some_and(|p| p.waiting || p.mirrors.is_some())
            }
            _ => false,
        }
    }

    /// The anchor at `pos` answers what [`Dimension::assembles_next_tick`] held for it
    /// (`assembleNextTick = false`): whether there was anything. One waiting for a speed change
    /// keeps its flag.
    pub fn answer_assembly(&mut self, block: Block, pos: [i32; 3]) -> bool {
        if self.waits_for_speed_change(block, pos) {
            return false;
        }
        let Some(q) = self.assembly_queue(block) else {
            return false;
        };
        let before = q.len();
        q.retain(|p| *p != pos);
        q.len() != before
    }

    /// `assembleNextTick = true` of the anchor `block` at `pos`: an empty-handed click on a
    /// piston, or a speed change.
    pub fn request_assembly(&mut self, block: Block, pos: [i32; 3]) {
        if let Some(q) = self.assembly_queue(block)
            && !q.contains(&pos)
        {
            q.push(pos);
        }
    }

    fn assembly_queue(&mut self, block: Block) -> Option<&mut Vec<[i32; 3]>> {
        Some(match block {
            Block::MechanicalPiston | Block::StickyMechanicalPiston => &mut self.piston_checks,
            Block::MechanicalBearing => &mut self.bearing_checks,
            Block::WindmillBearing => &mut self.windmill_assemble,
            Block::ClockworkBearing => &mut self.lifts.clock_checks,
            Block::RopePulley => &mut self.lifts.pulley_checks,
            Block::ElevatorPulley => &mut self.lifts.elevator_clicks,
            Block::GantryCarriage => &mut self.gantry_assemble,
            _ => return None,
        })
    }

    /// The basin operator at `pos`: the state the mixer or the press there shares
    /// (`BasinOperatingBlockEntity`).
    pub fn operator_mut(&mut self, pos: [i32; 3]) -> Option<&mut crate::basin_operator::Operator> {
        match self.mixers.get_mut(&pos) {
            Some(m) => Some(&mut m.operator),
            None => self.presses.get_mut(&pos).map(|p| &mut p.operator),
        }
    }

    /// `EncasedFanBlockEntity.tick`'s `airCurrentUpdateCooldown` for the fan at `pos`, when it
    /// turns or has just stopped (its current goes): true when it ticks. Its current is due to be
    /// looked at again every `fanBlockCheckRate` ticks. Fans standing still cost nothing. An off
    /// air source is not in `running_fans`, but a pending `rebuild` (it just stopped, or its
    /// facing changed while off) still gives it one final turn to clear its current and let its
    /// nozzle go.
    fn fan_turn(&mut self, pos: [i32; 3]) -> bool {
        let Some(fan) = self.fans.get(&pos) else {
            self.running_fans.remove(&pos);
            return false;
        };
        let running = self.running_fans.contains(&pos);
        let stopping_addon = self.addon_fans.contains(&pos) && fan.speed == 0.0 && fan.rebuild;
        if !running && !stopping_addon {
            return false;
        }
        let fan = self.fans.get_mut(&pos).unwrap();
        if fan.cooldown == 0 {
            fan.cooldown = self.config.fan_block_check_rate as u32;
            fan.rebuild = true;
        } else {
            fan.cooldown -= 1;
        }
        if fan.speed == 0.0 {
            self.running_fans.remove(&pos);
        }
        true
    }

    /// `basinChecker.scheduleUpdate` of the operator two above a basin or at `pos`: it looks at
    /// its basin at its next turn. Nothing when no operator stands there.
    pub fn schedule_basin_check(&mut self, pos: [i32; 3]) {
        if let Some(operator) = self.operator_mut(pos) {
            operator.checker.schedule();
        }
    }

    /// `BasinBlockEntity.notifyChangeOfContents` of the basin at `basin`: at its next turn the
    /// operator above looks (`tick`). Nothing when no basin stands there.
    pub fn notify_basin_contents(&mut self, basin: [i32; 3]) {
        if self.basins.contains_key(&basin) {
            self.basin_contents.insert(basin);
        }
    }

    /// `BasinBlockEntity.onEmptied` of the basin at `basin`: the operator two above it finds its
    /// basin gone at its next turn (`basinRemoved`).
    pub fn basin_emptied(&mut self, basin: [i32; 3]) {
        if let Some(operator) = self.operator_mut([basin[0], basin[1] + 2, basin[2]]) {
            operator.removed = true;
        }
    }

    /// A deployer about to be put back at `pos` by a contraption: placed, it takes `d`.
    pub fn deployer_saved_insert(&mut self, pos: [i32; 3], d: crate::deployer::Deployer) {
        self.deployer_saved.insert(pos, d);
    }

    /// What waited at `pos` for a deployer that was not placed there.
    pub fn deployer_saved_remove(&mut self, pos: [i32; 3]) -> Option<crate::deployer::Deployer> {
        self.deployer_saved.remove(&pos)
    }

    /// `LinearActuatorBlockEntity.onSpeedChanged(prevSpeed)` of the piston or rope pulley at
    /// `pos`: `assembleNextTick`, one kept together by its mode moves again, the offset of a
    /// structure turned round or stopped drops to a whole block and its actors stop, and its
    /// sequenced limit starts again from the context it has now.
    fn actuator_speed_changed(&mut self, pos: [i32; 3], block: Block, previous: f32, speed: f32) {
        let limit = self.kinetics.sequence_limit(pos, true);
        let turned = crate::bearing::sign_changed(previous, speed);
        if block == Block::RopePulley {
            self.lifts.pulley_checks.push(pos);
            if let Some(p) = self.lifts.pulleys.get_mut(&pos)
                && p.mirrors.is_none()
            {
                p.speed_changed(previous, speed);
                p.limit = limit;
                if turned {
                    self.turned_structures.push(pos);
                }
            }
            return;
        }
        self.piston_checks.push(pos);
        if let Some(m) = self.pistons.get_mut(&pos) {
            m.waiting = false;
            m.limit = limit;
            if turned {
                if !m.carried.stalled {
                    m.offset = crate::piston::whole_offset(m.offset);
                }
                self.turned_structures.push(pos);
            }
        }
    }

    /// `isRunning()` of the mechanical bearing at `pos`, `running` of its clockwork bearing or
    /// rope pulley (`isMovementAllowedFallback`); None for any other block.
    pub fn assembled(&self, block: Block, pos: [i32; 3]) -> Option<bool> {
        match block {
            Block::MechanicalBearing => Some(
                self.windmills
                    .get(&pos)
                    .is_some_and(|w| w.kind == BearingKind::Mechanical),
            ),
            Block::ClockworkBearing => Some(self.lifts.clocks.contains_key(&pos)),
            Block::RopePulley => Some(self.lifts.pulleys.contains_key(&pos)),
            _ => None,
        }
    }

    /// Whether the bearing or pulley at `pos` holds a structure.
    pub fn holds(&self, pos: [i32; 3]) -> bool {
        self.windmills.contains_key(&pos)
            || self.lifts.clocks.contains_key(&pos)
            || self.lifts.pulleys.contains_key(&pos)
            || self.lifts.elevators.contains_key(&pos)
    }

    fn anchor_removed(&mut self, pos: [i32; 3], structure: Structure) {
        self.removed_anchors.push(RemovedAnchor {
            id: 0,
            pos,
            structure,
            written: HashSet::new(),
        });
    }

    /// The anchor at `pos` went before the host read its saved data, which holds the structure
    /// `id` it moved.
    pub fn unread_anchor_removed(&mut self, id: i64, pos: [i32; 3]) {
        self.anchor_removed(pos, Structure::Unread);
        self.removed_anchors.last_mut().expect("just pushed").id = id;
        self.on_disk.waits(id, crate::kept::column(pos));
    }

    /// The anchors that went and have no number yet, given theirs from `first` on.
    pub fn number_removed(&mut self, first: i64) -> Vec<RemovedAnchor> {
        let unnumbered = self.removed_anchors.iter_mut().filter(|r| r.id == 0);
        let mut numbered = Vec::new();
        for (r, id) in unnumbered.zip(first..) {
            r.id = id;
            self.on_disk.waits(id, crate::kept::column(r.pos));
            numbered.push(r.clone());
        }
        numbered
    }

    /// The moving gantries, out of [`Self::gantries`] for their tick, which
    /// [`Self::return_gantries`] ends.
    pub fn take_gantries(&mut self) -> Vec<crate::gantry::Moving> {
        self.gantries_out = self.gantries.iter().map(|g| g.key()).collect();
        std::mem::take(&mut self.gantries)
    }

    /// Those that still move after their tick, before any loaded during it.
    pub fn return_gantries(&mut self, mut kept: Vec<crate::gantry::Moving>) {
        self.gantries_out.clear();
        kept.append(&mut self.gantries);
        self.gantries = kept;
    }

    /// Whether the gantry known by `key` moves, or did as this tick of theirs began: an entity
    /// that is there isn't loaded a second time.
    pub fn gantry_moves(&self, key: [i32; 3]) -> bool {
        self.gantries_out.contains(&key) || self.gantries.iter().any(|g| g.key() == key)
    }

    /// The number of the next gantry to start at `start`: the first that none moving has.
    pub fn next_gantry(&self, start: [i32; 3]) -> i32 {
        let free = |n: &i32| !self.gantry_moves(crate::gantry::key(start, *n));
        (1..).find(free).unwrap_or(1)
    }

    /// Whether the structure of the bearing, piston, pulley or elevator at `pos` is out of the
    /// world: data its block entity is given loads no second one.
    pub fn anchor_moves(&self, pos: [i32; 3]) -> bool {
        let l = &self.lifts;
        self.windmills.contains_key(&pos)
            || self.pistons.contains_key(&pos)
            || l.clocks.contains_key(&pos)
            || l.pulleys.contains_key(&pos)
            || l.elevators.contains_key(&pos)
    }

    /// The most structures that can go back before any starts again: those whose anchors went,
    /// and those whose anchors a landing could still break. None while no anchor went.
    pub fn landings(&self) -> Option<usize> {
        let l = &self.lifts;
        let moving = self.pistons.len() + self.windmills.len();
        let lifts = l.clocks.len() + l.pulleys.len() + l.elevators.len();
        let removed = self.removed_anchors.len();
        (removed > 0).then_some(removed + moving + lifts)
    }
}

pub use crate::trains::TrainOnTrack;

/// An anchor removed while it moved, its structure not back yet.
#[derive(Clone, Debug)]
pub struct RemovedAnchor {
    /// Tells it from every other, in other games of this world too; 0 until it is numbered.
    pub id: i64,
    pub pos: [i32; 3],
    pub structure: Structure,
    /// Cells written since it went ([`CreateWorld::removed_anchor_written`]).
    pub written: HashSet<[i32; 3]>,
}

/// What a removed anchor moved.
#[derive(Clone, Debug)]
pub enum Structure {
    Piston(Moving),
    /// A mechanical or windmill bearing's, and the way the bearing faced.
    Bearing(Option<crate::kinetics::Dir>, Windmill),
    Lift(crate::lifts::Held),
    /// Still in the anchor's saved data, which the host reads before it lands.
    Unread,
}

/// A piston's moving structure (`ControlledContraptionEntity` of a `PistonContraption`): its
/// blocks (offset from the anchor at offset 0, state), how far it is out and can go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moving {
    pub anchor: [i32; 3],
    pub blocks: Vec<([i32; 3], u32)>,
    pub offset: f32,
    pub range: i32,
    /// Its actors, glue and turned-off actor kinds (`Contraption`).
    pub carried: crate::actors::Carried,
    /// `initialExtensionProgress`: the offset it started from.
    pub initial: i32,
    /// The piston's facing (its structure goes back along it when the piston is gone).
    pub facing: Option<crate::kinetics::Dir>,
    /// `waitingForSpeedChange`: stopped and kept together (its movement mode), until its speed
    /// changes.
    pub waiting: bool,
    /// `sequencedOffsetLimit`: how far a sequenced gearshift's turn by distance still lets it
    /// move (none for no limit), saved with it.
    pub limit: Option<f32>,
}

impl Moving {
    /// `MechanicalPistonBlockEntity.getMovementSpeed`: [`crate::piston::movement`] held to
    /// the limit left.
    pub fn step(&self, rpm: f32, facing: crate::kinetics::Dir) -> f32 {
        let v = crate::piston::movement(rpm, facing, self.offset, self.range);
        match self.limit {
            Some(l) => v.clamp(-l, l),
            None => v,
        }
    }

    /// The offsets it can get to: on the client too it stops at the ends of its range, before the
    /// server tells it to (`LinearActuatorBlockEntity.tick`).
    pub fn reach(&self) -> (f32, f32) {
        let most = self.range as f32;
        match self.limit {
            Some(l) => ((self.offset - l).max(0.0), (self.offset + l).min(most)),
            None => (0.0, most),
        }
    }
}

/// The bearing an assembled structure turns on (`MechanicalBearingBlockEntity.isWindmill`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BearingKind {
    /// A `MechanicalBearingBlockEntity`: its structure turns at the speed its kinetic network
    /// gives the bearing, and goes back into the world turned to the quarter of its angle.
    Mechanical,
    /// A `WindmillBearingBlockEntity`: its structure is its sails, which generate the speed it
    /// turns at (`getGeneratedSpeed`), and it takes back at no turn (`disassemble` zeroes its
    /// angle before placing them).
    Windmill,
    /// An addon block holding a bearing's structure (`create::api::contraptions::hinge`): it
    /// turns where and as fast as the addon asks ([`crate::bearing::Turn::head_for`]), not at a
    /// network's speed, and goes back into the world as a mechanical bearing's does, turned to
    /// the quarter of its angle about the facing it kept ([`crate::bearing::Hinge`]).
    Hinge,
}

/// An assembled windmill or mechanical bearing's structure: its blocks (offset from the
/// bearing, state) and its sails.
#[derive(Clone, Debug, PartialEq)]
pub struct Windmill {
    pub blocks: Vec<([i32; 3], u32)>,
    pub sails: u32,
    pub clockwise: bool,
    pub kind: BearingKind,
    /// `MechanicalBearingBlockEntity.angle` (`write`'s `Angle`): where the structure stands after
    /// its bearing's tick at `since` and the speed it turns at from there (`Turn`), for a
    /// windmill as much as a mechanical bearing.
    pub turn: crate::bearing::Turn,
    /// `AbstractContraptionEntity.isStalled`: an actor holds the structure, so its turn stands
    /// still while so, a speed change included.
    pub stalled: bool,
    /// What it carries besides its blocks, storage and actors (its actors are found again from
    /// its blocks): its contraption controls, the kinds they turned off and its glue.
    pub extras: crate::actors::Carried,
    /// An addon hinge's facing and speed, on a [`BearingKind::Hinge`].
    pub hinge: Option<crate::bearing::Hinge>,
}

impl Windmill {
    /// `getAngularSpeed` ([`crate::bearing::angular_speed`]) at the bearing's `speed`.
    pub fn angular_speed(&self, speed: f32, sails_per_rpm: i32) -> f32 {
        let generated =
            crate::contraption::windmill_speed(self.sails, sails_per_rpm, self.clockwise);
        match self.kind {
            BearingKind::Windmill => crate::bearing::angular_speed(true, generated, speed),
            BearingKind::Mechanical => crate::bearing::angular_speed(false, generated, speed),
            // An addon hinge turns at the speed it was asked to, whatever turns its block.
            BearingKind::Hinge => self.hinge.map_or(0.0, |h| h.rpm),
        }
    }

    /// `MechanicalBearingBlockEntity.tick` turns whatever no actor holds, each tick at the speed
    /// it finds: from its tick at `now` that of `speed`, where a save made while an actor held the
    /// structure has none, and where the bearing's network took another speed as its chunk came
    /// back, which no `onSpeedChanged` tells of. Whether it turned at another.
    pub fn goes_on(&mut self, now: i64, speed: f32, sails_per_rpm: i32) -> bool {
        let rpm = self.angular_speed(speed, sails_per_rpm);
        let hinge = self.kind == BearingKind::Hinge;
        let other = !self.stalled && self.turn.rpm != rpm && (!hinge || self.turn.rpm == 0.0);
        if other {
            // Not a turn for the ticks its bearing had none.
            self.turn.since = self.turn.since.max(now - 1);
            self.turn.rpm = rpm;
        }
        other
    }

    /// Whether its bearing had no tick in the one before `now`, as where its chunk is loaded and
    /// doesn't tick: the structure then stands until the bearing ticks again ([`Self::goes_on`]).
    pub fn left(&mut self, now: i64) -> bool {
        let left =
            self.kind != BearingKind::Hinge && self.turn.rpm != 0.0 && self.turn.since < now - 1;
        if left {
            self.turn.rpm = 0.0;
        }
        left
    }
}

/// An encased fan (`EncasedFanBlockEntity`): its facing, speed and air current, and the depots
/// and belt segments in the current with the processing each gets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fan {
    pub facing: Option<crate::kinetics::Dir>,
    pub speed: f32,
    /// How far another mod's air source reaches by its own `getMaxDistance`; an encased fan's
    /// goes by its speed.
    pub max_distance: Option<f32>,
    pub current: crate::fan::Current,
    /// `airCurrentUpdateCooldown`: ticks until the current is looked at again.
    pub cooldown: u32,
    /// `updateAirFlow`: rebuild the current this tick.
    pub rebuild: bool,
    pub handlers: Vec<([i32; 3], Option<crate::fan::Kind>)>,
    /// Clients must see its propeller and current again.
    pub changed: bool,
    /// `entitySearchCooldown` and the item entities its last search caught (`caughtEntities`).
    pub search_cooldown: u8,
    pub caught: Vec<u32>,
    /// The other entities it caught (mobs, players, carts...), pushed by entity id.
    pub others: Vec<u32>,
}

/// Whether the world keeps state for `block`: a kinetic part, or a block with state of its own
/// (a depot, a sequenced gearshift). These are the blocks the glue gives a block entity.
pub fn keeps_state(block: Block) -> bool {
    is_kinetic(block) || has_state(block)
}

/// Blocks that keep state of their own here but are not kinetic: depots.
fn has_state(block: Block) -> bool {
    matches!(
        block,
        Block::Depot
            | Block::AndesiteFunnel
            | Block::BrassFunnel
            | Block::AndesiteBeltFunnel
            | Block::BrassBeltFunnel
            | Block::ItemDrain
            | Block::Spout
            | Block::Chute
            | Block::SmartChute
            | Block::ItemVault
            | Block::FluidPipe
            | Block::Basin
            | Block::BlazeBurner
            | Block::CrushingWheelController
            | Block::Belt
            | Block::PoweredLatch
            | Block::PoweredToggleLatch
            | Block::PulseRepeater
            | Block::PulseExtender
            | Block::PulseTimer
            | Block::RoseQuartzLamp
            | Block::RedstoneLink
            | Block::AndesiteTunnel
            | Block::BrassTunnel
            | Block::TrackSignal
            | Block::Track
            | Block::TrackStation
            | Block::GantryShaft
            | Block::GantryCarriage
            | Block::MechanicalCrafter
            | Block::FluidTank
            | Block::WindmillBearing
            | Block::SteamEngine
            | Block::ElevatorContact
            | Block::RedstoneContact
            | Block::DisplayLink
            | Block::DisplayBoard
            | Block::AnalogLever
            | Block::WaterWheelStructure
            | Block::ContentObserver
            | Block::StockpileSwitch
            | Block::Sticker
            | Block::TrackObserver
            | Block::PortableStorageInterface
            | Block::PortableFluidInterface
            | Block::ContraptionControls
            | Block::LecternController
            | Block::MechanicalRoller
            | Block::MechanicalHarvester
            | Block::ControllerRail
            | Block::CartAssembler
            | Block::LinearChassis
            | Block::SecondaryLinearChassis
            | Block::RadialChassis
            | Block::Nozzle
            | Block::FactoryGauge
            | Block::StockTicker
            | Block::StockLink
            | Block::RedstoneRequester
            | Block::PackageFrogport
            | Block::DeskBell
            | Block::Packager
            | Block::Repackager
            | Block::Controls
            | Block::PeculiarBell
            | Block::HauntedBell
    ) || crate::display::is_nixie(block)
        || crate::dye::is_postbox(block)
        || is_plumbing(block)
}

/// Pipes, tanks and whistles with state of their own (`plumbing.rs`).
fn is_plumbing(block: Block) -> bool {
    matches!(
        block,
        Block::FluidValve
            | Block::SmartFluidPipe
            | Block::GlassFluidPipe
            | Block::EncasedFluidPipe
            | Block::HosePulley
            | Block::CreativeFluidTank
            | Block::SteamWhistle
            | Block::SteamWhistleExtension
    )
}

/// Blocks fluid passes through or is kept in: a change to one makes pumps look for their ends
/// again and the pipes beside it connect again (`FluidPropagator.propagateChangedPipe`).
pub fn is_fluid_block(block: Block) -> bool {
    matches!(
        block,
        Block::FluidPipe
            | Block::MechanicalPump
            | Block::FluidTank
            | Block::Spout
            | Block::ItemDrain
            | Block::FluidValve
            | Block::SmartFluidPipe
            | Block::GlassFluidPipe
            | Block::EncasedFluidPipe
            | Block::HosePulley
            | Block::CreativeFluidTank
    )
}

/// The way a steam whistle's state is attached (`WhistleBlock.getAttachedDirection`).
fn whistle_attached(info: &StateInfo) -> Option<crate::kinetics::Dir> {
    Some(crate::whistle::attached(info.wall, info.facing?))
}

/// A boiler (`FluidTankBlockEntity.boiler` of a controller): its data, the engines on its tank
/// and its tank's size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SteamBoiler {
    pub data: crate::steam::Boiler,
    pub engines: Vec<[i32; 3]>,
    /// The steam whistles on its tank (`attachedWhistles`).
    pub whistles: Vec<[i32; 3]>,
    /// `getTotalTankSize`: width × width × height.
    pub size: i32,
}

impl Dimension {
    /// The controller of the tank the block at `pos` is part of, a fluid tank or a creative one
    /// (`FluidTankBlockEntity.getControllerBE`).
    pub fn tank_controller(&self, pos: [i32; 3]) -> Option<[i32; 3]> {
        let plain = self.tanks.controller(pos);
        plain.or_else(|| self.creative_tanks.controller(pos))
    }

    /// The tank, creative or not, the controller at `c` leads.
    pub fn led_tank(&self, c: [i32; 3]) -> Option<&crate::tank::Multi> {
        let plain = self.tanks.multis.get(&c);
        plain.or_else(|| self.creative_tanks.multis.get(&c))
    }

    /// The boiler of the tank the block at `pos` is part of, if it is one.
    pub fn boiler_of(&self, pos: [i32; 3]) -> Option<&SteamBoiler> {
        self.boilers.get(&self.tank_controller(pos)?)
    }

    /// `FluidTankBlockEntity.read` of a controller that came to `pos`: its saved boiler
    /// (`BoilerData.read`).
    fn boiler_came(&mut self, pos: [i32; 3]) {
        if self.tank_controller(pos) == Some(pos)
            && let Some(saved) = self.boiler_saved.remove(&pos)
        {
            let boiler = SteamBoiler {
                data: saved.read(),
                ..SteamBoiler::default()
            };
            self.boilers.insert(pos, boiler);
        }
    }

    /// `removeController`'s `boiler.clear()` for blocks split off their tank.
    fn clear_boilers(&mut self, split: Vec<[i32; 3]>) {
        for p in split {
            if let Some(b) = self.boilers.get_mut(&p) {
                b.data.clear();
            }
        }
    }
}

/// The way a steam engine's state points (`SteamEngineBlock.getFacing`).
fn engine_facing(info: &StateInfo) -> Option<crate::kinetics::Dir> {
    Some(crate::steam::connected_direction(info.face?, info.facing?))
}

/// A gauge's kind (`GaugeBlock.Type`), for a speedometer or a stressometer.
pub fn gauge_kind(block: Block) -> Option<crate::gauge::Kind> {
    match block {
        Block::Speedometer => Some(crate::gauge::Kind::Speed),
        Block::Stressometer => Some(crate::gauge::Kind::Stress),
        _ => None,
    }
}

/// Create's latches, by block.
pub fn latch_kind(block: Block) -> Option<crate::latch::Kind> {
    match block {
        Block::PoweredLatch => Some(crate::latch::Kind::Powered),
        Block::PoweredToggleLatch => Some(crate::latch::Kind::Toggle),
        _ => None,
    }
}

/// Create's brass diodes, by block.
pub fn diode_kind(block: Block) -> Option<crate::diode::Kind> {
    match block {
        Block::PulseRepeater => Some(crate::diode::Kind::Repeater),
        Block::PulseExtender => Some(crate::diode::Kind::Extender),
        Block::PulseTimer => Some(crate::diode::Kind::Timer),
        _ => None,
    }
}

/// A whole belt: its segments from the controller, the controller's segment, its items.
#[derive(Clone, Debug)]
pub struct Belt {
    pub chain: Vec<[i32; 3]>,
    pub segment: crate::belt::Segment,
    pub items: crate::belt::Inventory,
    pub passengers: crate::belt::Passengers,
}

/// A cell a belt broke at, and the next one of that belt.
pub type BeltCut = ([i32; 3], [i32; 3]);

/// A saved belt's segments, and the cell its last one leads on to.
type SavedChain = (Vec<[i32; 3]>, Option<[i32; 3]>);

#[derive(Default)]
struct StagedBelt {
    items: crate::belt::Inventory,
    length: Option<i32>,
    /// The controller's block entity keeps its passengers while the slicer has its chain apart.
    passengers: crate::belt::Passengers,
}

/// Work at a level block entity's turn, rather than a subsystem phase.
#[derive(Debug, PartialEq)]
pub enum EntityTurn {
    Fluid([i32; 3]),
    Spout([i32; 3]),
    Drain([i32; 3]),
    Pump([i32; 3]),
    Pipe([i32; 3]),
    Depot([i32; 3]),
    /// A weighted ejector: its `DepotBehaviour` and its own tick, one entity turn
    /// (`EjectorBlockEntity.tick` runs the behaviour through `super.tick()` first).
    Ejector([i32; 3]),
    Belt([i32; 3]),
    /// `BrassTunnelBlockEntity.tick`: one holding a stack, synchronized with its group or still
    /// counting `distributionProgress` down.
    Brass([i32; 3]),
    /// `FunnelBlockEntity.tick`: one whose extraction cooldown has run out.
    Funnel([i32; 3]),
    /// `MechanicalPressBlockEntity.tick`: a running press, or one asked to look at its basin or
    /// told it was removed ([`CreateWorld::tick_press`]).
    Press([i32; 3]),
    /// `MechanicalMixerBlockEntity.tick`: a running mixer, or one asked to look at its basin or
    /// told it was removed.
    Mixer([i32; 3]),
    /// `SawBlockEntity.tick`: `BlockBreakingKineticBlockEntity.tick` (a sideways saw's
    /// breaking), then the items it holds.
    Saw([i32; 3]),
    /// `DrillBlockEntity.tick` (`BlockBreakingKineticBlockEntity.tick`).
    Drill([i32; 3]),
    /// `DeployerBlockEntity.tick`.
    Deployer([i32; 3]),
    /// `MillstoneBlockEntity.tick`.
    Millstone([i32; 3]),
    /// `EncasedFanBlockEntity.tick` of a turning fan, or one that just stopped.
    Fan([i32; 3]),
    /// `CrushingWheelControllerBlockEntity.tick` of a controller with a crushing speed.
    Crusher([i32; 3]),
    /// `MechanicalCrafterBlockEntity.tick`.
    Crafter([i32; 3]),
    /// A contraption anchor's own tick (`LinearActuatorBlockEntity.tick`,
    /// `MechanicalBearingBlockEntity.tick`, `ClockworkBearingBlockEntity.tick`,
    /// `GantryCarriageBlockEntity.tick`): the host answers its `assembleNextTick`
    /// ([`Dimension::answer_assembly`]: a windmill's queued assembly and an elevator's click too),
    /// or moves a running piston, rope pulley or clock on, before the next entity's turn. A
    /// bearing with no flag steps its angle in the engine and has no turn.
    Anchor([i32; 3]),
    /// `CartAssemblerBlockEntity.tick`.
    CartAssembler([i32; 3]),
    /// `CrushingWheelBlockEntity.onSpeedChanged` of the wheels whose speed the last base tick
    /// changed: their controllers are looked at (`fixControllers`) before anything else ticks.
    Wheels,
    /// `WaterWheelBlockEntity.lazyTick` (`determineAndApplyFlowScore`) of the wheel at `pos`, on
    /// `axis`, large or not, inside its base tick: the host looks at its flow
    /// ([`CreateWorld::set_wheel_flow`]) before its turn goes on.
    WheelFlow {
        pos: [i32; 3],
        axis: crate::kinetics::Axis,
        large: bool,
    },
    /// `BeltBlock.initBelt` at a belt segment's turn breaking the segment at `pos` with its drops
    /// (`world.destroyBlock(pos, true)`, `BeltBlock.java:429`, `:444`): the host breaks it, then
    /// `BeltBlock.onRemove`'s cascade and the belt's items, before the turn goes on.
    DestroyBelt([i32; 3]),
    /// `initBelt` formed a belt that cannot carry its controller's items (`ejectAll`,
    /// `BeltBlock.java:462-464`): the host drops them (`belt_drops`) before the turn goes on.
    BeltEjected,
    /// `level.destroyBlock(pos, true)` of the parts a turn broke (`RotationPropagator`,
    /// `GeneratingKineticBlockEntity.applyNewSpeed`), inside the tick that decided it: the
    /// kinetic events taken ([`crate::kinetics::Kinetics::take_pending_events`]).
    Breaks(Vec<crate::kinetics::Event>),
    /// `BasinBlockEntity.tick`: the lazy tick (`updateSpoutput`, `recipeBackupCheck`), the spout's
    /// hand-off (`tryClearingSpoutputOverflow`), then the change of contents
    /// ([`CreateWorld::tick_basin`]), all at the basin's own turn.
    Basin([i32; 3]),
}

/// The level's block entities in `Level.blockEntityTickers` order, each ticking as one: its
/// `KineticBlockEntity.tick` (`super.tick()`) and the `onSpeedChanged` callbacks that ran, then
/// its own work ([`EntityTurn`]). Inventories are inspected at their turn; the host applies
/// each turn before asking for the next.
pub struct BlockEntityTicks {
    dim: usize,
    now: u64,
    entities: Walk,
    /// An entity whose turn the host is in the middle of, and what of it is left.
    resume: Option<([i32; 3], Stage)>,
}

/// What is left of an entity's turn, in order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    /// Its base tick.
    Kinetic,
    /// A belt segment's base tick after the host applied what its `initBelt` did, if the segment
    /// is still there.
    Initialized,
    /// A water wheel's lazy tick, after the breaks its `attachKinetics` made.
    Flow,
    /// The rest of its base tick and the engine's subclass ticks.
    Base,
    Breaks,
    Wheels,
    Turn,
}
impl BlockEntityTicks {
    fn controller_turn(world: &mut CreateWorld, dim: usize, c: [i32; 3]) -> bool {
        let rpm = world.speed(dim, c).unwrap_or(0.0);
        let Some(b) = world.dims[dim].belts.get_mut(&c) else {
            return false;
        };
        if !b.items.is_empty() || (rpm != 0.0 && !b.passengers.is_empty()) {
            return true;
        }
        let speed = crate::belt::direction_aware_speed(rpm, b.segment.facing);
        if b.items.update_direction(speed) {
            world.belt_mutated(dim, c);
        }
        false
    }
    pub fn next(&mut self, world: &mut CreateWorld) -> Option<EntityTurn> {
        loop {
            let (p, stage) = match self.resume.take() {
                Some(resume) => resume,
                None => {
                    if world.dims[self.dim].kinetics.has_pending_breaks() {
                        return Some(EntityTurn::Breaks(
                            world.dims[self.dim].kinetics.take_pending_events(),
                        ));
                    }
                    let Some(p) = self.entities.next(&world.dims[self.dim].block_entities) else {
                        world.dims[self.dim].kinetics.level_walked();
                        return None;
                    };
                    if world.dims[self.dim].tick_idle(&self.entities, p) {
                        continue;
                    }
                    let state = world.dims[self.dim].states.get(&p).copied();
                    if state.is_none() && !world.dims[self.dim].kinetics.has_part(p) {
                        continue;
                    }
                    let block = state.and_then(|s| world.table.get(s)).map(|(b, _)| b);
                    if block == Some(Block::Belt) {
                        // `BeltBlockEntity.tick` runs `initBelt` before its `super.tick()`.
                        let ejected = world.dims[self.dim].belt_drops.len();
                        if let Some(at) = world.init_belt(self.dim, p) {
                            world.dims[self.dim].kinetics.hold_turn(p);
                            self.resume = Some((p, Stage::Initialized));
                            return Some(EntityTurn::DestroyBelt(at));
                        }
                        if world.dims[self.dim].belt_drops.len() != ejected {
                            self.resume = Some((p, Stage::Initialized));
                            return Some(EntityTurn::BeltEjected);
                        }
                    }
                    if block.is_some_and(only_turns) {
                        world.dims[self.dim].note_idle(&self.entities, p, block);
                    }
                    (p, Stage::Kinetic)
                }
            };
            if stage == Stage::Initialized {
                world.dims[self.dim].kinetics.finish_held_turn();
            }
            let (p, stage) = if stage <= Stage::Initialized {
                // Another mod's block has no state here, only its part.
                let state = world.dims[self.dim].states.get(&p).copied();
                let kinetic = match state {
                    Some(state) => world.table.is_kinetic(state),
                    None => world.dims[self.dim].kinetics.has_part(p),
                };
                if state.is_none() && !kinetic {
                    continue;
                }
                let block = state.and_then(|s| world.table.get(s)).map(|(b, _)| b);
                if stage == Stage::Initialized && block != Some(Block::Belt) {
                    continue;
                }
                if kinetic && world.kinetic_turn(self.dim, p, block) {
                    (p, Stage::Flow)
                } else {
                    if kinetic {
                        world.flush_kinetic_callbacks(self.dim);
                    }
                    (p, Stage::Breaks)
                }
            } else {
                (p, stage)
            };
            if let Some(turn) = self.finish(world, p, stage) {
                return Some(turn);
            }
        }
    }

    /// The rest of the turn of the entity at `p` after its base tick, from `stage`; None when
    /// nothing is left for the host.
    fn finish(&mut self, world: &mut CreateWorld, p: [i32; 3], stage: Stage) -> Option<EntityTurn> {
        let dim = self.dim;
        if stage == Stage::Flow {
            if world.dims[dim].kinetics.has_pending_breaks() {
                self.resume = Some((p, Stage::Flow));
                return Some(EntityTurn::Breaks(
                    world.dims[dim].kinetics.take_pending_events(),
                ));
            }
            self.resume = Some((p, Stage::Base));
            if let Some(turn) = world.wheel_flow_turn(dim, p) {
                return Some(turn);
            }
            self.resume = None;
        }
        if stage <= Stage::Base {
            world.finish_kinetic_turn(dim, p);
            world.flush_kinetic_callbacks(dim);
        }
        if stage <= Stage::Breaks && world.dims[dim].kinetics.has_pending_breaks() {
            self.resume = Some((p, Stage::Wheels));
            return Some(EntityTurn::Breaks(
                world.dims[dim].kinetics.take_pending_events(),
            ));
        }
        if stage <= Stage::Wheels && !world.dims[dim].crusher_checks.is_empty() {
            self.resume = Some((p, Stage::Turn));
            return Some(EntityTurn::Wheels);
        }
        let block = world.block_at(dim, p)?;
        self.turn(world, p, block)
    }

    /// What the entity at `p` does at its turn, after its base tick; None when nothing.
    fn turn(&mut self, world: &mut CreateWorld, p: [i32; 3], block: Block) -> Option<EntityTurn> {
        let dim = self.dim;
        let d = &mut world.dims[dim];
        let turn = match block {
            Block::FluidValve | Block::FluidTank | Block::CreativeFluidTank => EntityTurn::Fluid(p),
            Block::Spout => EntityTurn::Spout(p),
            Block::ItemDrain => EntityTurn::Drain(p),
            Block::MechanicalPress => {
                if !d
                    .presses
                    .get(&p)
                    .is_some_and(|x| x.running || x.operator.wants_turn())
                {
                    return None;
                }
                EntityTurn::Press(p)
            }
            Block::MechanicalMixer => {
                if !d
                    .mixers
                    .get(&p)
                    .is_some_and(|m| m.running || m.running_ticks >= 40 || m.operator.wants_turn())
                {
                    return None;
                }
                EntityTurn::Mixer(p)
            }
            Block::Basin => EntityTurn::Basin(p),
            Block::MechanicalSaw => {
                if !d.saws.contains_key(&p) && !d.drills.contains_key(&p) {
                    return None;
                }
                EntityTurn::Saw(p)
            }
            Block::MechanicalDrill => {
                d.drills.get(&p)?;
                EntityTurn::Drill(p)
            }
            Block::MechanicalPump => EntityTurn::Pump(p),
            Block::Deployer => EntityTurn::Deployer(p),
            Block::FluidPipe
            | Block::GlassFluidPipe
            | Block::EncasedFluidPipe
            | Block::SmartFluidPipe => EntityTurn::Pipe(p),
            Block::Depot | Block::TrackStation => EntityTurn::Depot(p),
            // The ejector is the depot behaviour it extends (`addBehaviours`), ticked with its
            // block entity.
            Block::WeightedEjector => EntityTurn::Ejector(p),
            Block::Millstone => {
                d.millstones.get(&p)?;
                EntityTurn::Millstone(p)
            }
            Block::EncasedFan => {
                if !d.fan_turn(p) {
                    return None;
                }
                EntityTurn::Fan(p)
            }
            Block::CrushingWheelController => {
                if !d.running_crushers.contains(&p) {
                    return None;
                }
                EntityTurn::Crusher(p)
            }
            Block::MechanicalCrafter => EntityTurn::Crafter(p),
            Block::MechanicalPiston
            | Block::StickyMechanicalPiston
            | Block::ClockworkBearing
            | Block::RopePulley
            | Block::ElevatorPulley
            | Block::GantryCarriage => {
                if !d.anchor_ticks(block, p) {
                    return None;
                }
                EntityTurn::Anchor(p)
            }
            Block::MechanicalBearing | Block::WindmillBearing => {
                if !d.anchor_ticks(block, p) {
                    world.bearing_ticked(dim, p, self.now as i64);
                    return None;
                }
                EntityTurn::Anchor(p)
            }
            Block::CartAssembler => EntityTurn::CartAssembler(p),
            Block::Belt => {
                if !Self::controller_turn(world, dim, p) {
                    return None;
                }
                EntityTurn::Belt(p)
            }
            Block::BrassTunnel => {
                if !d
                    .brass
                    .get(&p)
                    .is_some_and(|b| b.is_running() || b.progress > 0)
                {
                    return None;
                }
                EntityTurn::Brass(p)
            }
            Block::AndesiteFunnel
            | Block::BrassFunnel
            | Block::AndesiteBeltFunnel
            | Block::BrassBeltFunnel => {
                let &due = d.funnels.get(&p)?;
                // `SmartBlockEntity.tick` -> `InvManipulationBehaviour.initialize` / `tick`:
                // `findNewCapability` acquires the target inventory at the funnel's own turn,
                // before `FunnelBlockEntity.tick` acts or counts down its cooldown.
                d.funnel_inv_pending.remove(&p);
                if due > self.now {
                    return None;
                }
                EntityTurn::Funnel(p)
            }
            _ => return None,
        };
        Some(turn)
    }
}

/// Resumable walk of a level's chutes in registration order; a chute registered during the
/// walk waits for the next one, one removed before its turn is skipped.
pub struct ChuteTicks {
    dim: usize,
    entities: Walk,
}
impl ChuteTicks {
    pub fn next(&mut self, world: &CreateWorld) -> Option<[i32; 3]> {
        self.entities.next(&world.dims[self.dim].block_entities)
    }
}

/// What breaking a belt segment does to the next ones (`BeltBlock.onRemove`): each becomes a
/// shaft on the belt's axis (a pulley) or air.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeltBreak {
    pub pos: [i32; 3],
    pub shaft: Option<crate::kinetics::Axis>,
}

/// Blocks whose `powered` the host sets after the neighbour change: the adjustable chain
/// gearshift and gantry shaft, and the cart assembler (`CartAssemblerBlock.neighborChanged`).
/// Clutches and gearshifts follow theirs in the change (`transmission_neighbor_changed`).
fn follows_power(block: Block) -> bool {
    matches!(
        block,
        Block::GantryShaft
            | Block::AdjustableChainGearshift
            | Block::SmartChute
            | Block::TrackSignal
            | Block::SteamWhistle
            | Block::CartAssembler
            // `AbstractFunnelBlock.neighborChanged` → `tick`: `powered` follows the signal.
            | Block::AndesiteFunnel
            | Block::BrassFunnel
            | Block::AndesiteBeltFunnel
            | Block::BrassBeltFunnel
    )
}

/// Blocks whose speed setting is scrolled or picked on a board (`KineticScrollValueBehaviour`):
/// the creative motor's and the rotation speed controller's.
fn has_speed_setting(block: Block) -> bool {
    matches!(block, Block::CreativeMotor | Block::RotationSpeedController)
}

/// `Level.scheduleTick(pos, LARGE_WATER_WHEEL, 1)` if it is not already due: a wheel's frame and
/// flow are looked at on its next tick.
fn schedule_large_wheel(d: &mut Dimension, pos: [i32; 3]) {
    if !d.large_wheel_checks.contains(&pos) {
        d.large_wheel_checks.push(pos);
    }
}

fn is_chain_drive(block: Block) -> bool {
    matches!(
        block,
        Block::EncasedChainDrive | Block::AdjustableChainGearshift
    )
}

/// The state a clutch or gearshift took at a neighbour change, for the host to write:
/// `known_shape` for the clutch's `UPDATE_CLIENTS | UPDATE_KNOWN_SHAPE`, else `UPDATE_CLIENTS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransmissionWrite {
    pub state: u32,
    pub known_shape: bool,
}

/// Create's state for the open world: three vanilla dimensions, by index.
pub struct CreateWorld {
    pub table: StateTable,
    /// One per level, by the glue's level index (`dimension_index` for the vanilla three, then
    /// mod dimensions in the order they open).
    pub dims: Vec<Dimension>,
    /// Track, stations and signals of every level, the graph built from them, and the trains on
    /// it (`GlobalRailwayManager`).
    pub railway: crate::trains::Railway,
    /// Block entities that data copied from others came to since the last tick, with where those
    /// stood ([`Self::copy_came`]).
    copies: HashMap<(usize, [i32; 3]), [i32; 3]>,
    /// Those that were copied elsewhere since, whether or not a copy is left.
    copied: HashSet<[i32; 3]>,
    /// The server's settings; [`Self::configure`] changes them.
    config: Arc<Server>,
}

/// `minecraft:overworld` 0, `minecraft:the_nether` 1, `minecraft:the_end` 2.
pub fn dimension_index(id: &str) -> Option<usize> {
    match id {
        "minecraft:overworld" => Some(0),
        "minecraft:the_nether" => Some(1),
        "minecraft:the_end" => Some(2),
        _ => None,
    }
}

impl Dimension {
    /// Notes the kinetic entity the walk is at, one of those that [`only_turns`], so that its next
    /// turns are taken by [`Self::tick_idle`].
    fn note_idle(&mut self, walk: &Walk, pos: [i32; 3], block: Option<Block>) {
        let carried = self.belt_of.get(&pos).is_some_and(|c| *c != pos)
            && !self.belt_waiting.contains_key(&pos)
            && !self.belts.contains_key(&pos);
        let belts = (block == Some(Block::Belt)).then(|| self.belt_segments_changed());
        let idle = self.kinetics.node_at(pos).map(|node| Idle { node, belts });
        self.block_entities
            .note_idle(walk, idle.filter(|_| belts.is_none() || carried));
    }

    fn belt_segments_changed(&self) -> u64 {
        self.belt_of.changes() + self.belt_waiting.changes()
    }

    /// The whole turn of the entity the walk is at when nothing comes of it: a shaft, a cogwheel or
    /// a segment its belt carries along, with nothing new in its network. False, and nothing done,
    /// when something may.
    fn tick_idle(&mut self, walk: &Walk, pos: [i32; 3]) -> bool {
        self.crusher_checks.is_empty()
            && self.block_entities.idle(walk).is_some_and(|idle| {
                idle.belts
                    .is_none_or(|at| at == self.belt_segments_changed())
                    && self.kinetics.tick_idle(idle.node, pos)
            })
    }

    /// The server's settings, for what of them the level's parts keep.
    fn configure(&mut self, config: &Arc<Server>) {
        self.config = config.clone();
        self.kinetics.configure(config);
        self.tanks.configure(config);
        self.creative_tanks.configure(config);
        self.links.range = config.link_range;
        self.fluid_transport.range = config.mechanical_pump_range;
        for psi in self.psis.values_mut() {
            psi.timeout = config.psi_timeout;
        }
    }

    /// The stress figures of every part changed: each network counts them now.
    fn restress(&mut self, table: &StateTable) {
        for (&pos, &state) in &self.states {
            let settings = self.settings.get(&pos).copied().unwrap_or_default();
            let Some((block, info)) = table.get(state) else {
                continue;
            };
            let (Some(now), Some(part)) = (
                self.kinetics.part(pos),
                parts_with(block, info, &settings, &self.config.stress),
            ) else {
                continue;
            };
            if (now.impact, now.capacity) != (part.impact, part.capacity) {
                let (impact, capacity) = (part.impact, part.capacity);
                self.kinetics.change_addon_part(
                    pos,
                    crate::kinetics::Part {
                        impact,
                        capacity,
                        ..now
                    },
                );
            }
        }
    }
}

impl CreateWorld {
    pub fn new(table: StateTable) -> CreateWorld {
        CreateWorld {
            table,
            dims: (0..3).map(|_| Dimension::default()).collect(),
            railway: Default::default(),
            copies: HashMap::new(),
            copied: HashSet::new(),
            config: Arc::default(),
        }
    }

    pub fn config(&self) -> &Arc<Server> {
        &self.config
    }

    /// The server's settings, at its start or changed while it runs: what runs already goes by
    /// them from now on. What is built (a belt, a tank, a train) stays.
    pub fn configure(&mut self, config: Arc<Server>) {
        self.railway.configure(&config);
        let stress = config.stress != self.config.stress;
        let sails = config.windmill_sails_per_rpm != self.config.windmill_sails_per_rpm;
        self.config = config;
        for dim in 0..self.dims.len() {
            self.dims[dim].configure(&self.config);
            if stress {
                self.dims[dim].restress(&self.table);
            }
            if sails {
                self.turn_windmills(dim);
            }
        }
    }

    /// Every running windmill at the speed its sails give now.
    fn turn_windmills(&mut self, dim: usize) {
        let d = &self.dims[dim];
        let running = (d.windmills.iter())
            .filter(|(_, w)| w.kind == BearingKind::Windmill)
            .filter_map(|(pos, w)| Some((*pos, *d.states.get(pos)?, w.sails, w.clockwise)));
        for (pos, state, sails, clockwise) in running.collect::<Vec<_>>() {
            let per_rpm = self.config.windmill_sails_per_rpm;
            let windmill = crate::contraption::windmill_speed(sails, per_rpm, clockwise);
            let old = (self.dims[dim].settings.get(&pos))
                .copied()
                .unwrap_or_default();
            self.set_settings(dim, pos, state, Settings { windmill, ..old });
        }
    }

    /// The railway's graph, built again first if track or any level's curves changed.
    pub fn ensure_railway(&mut self) -> bool {
        let Self { dims, railway, .. } = self;
        railway.ensure(dims.iter().enumerate().map(|(i, d)| (i, &d.track_curves)))
    }

    /// `Railway::stale` over every level's curves.
    pub fn railway_stale(&self) -> bool {
        let curves = self.dims.iter().enumerate();
        self.railway
            .stale(curves.map(|(i, d)| (i, &d.track_curves)))
    }

    /// `Railway::idle` over every level's curves.
    pub fn railway_idle(&self) -> bool {
        self.railway.idle(
            self.dims
                .iter()
                .enumerate()
                .map(|(i, d)| (i, &d.track_curves)),
        )
    }

    /// Whether a track holding curves (`HAS_BE`) is made one that holds none by the change from
    /// `old` to `new`.
    pub fn loses_curves(&self, old: u32, new: u32) -> bool {
        let track = |s| self.table.get(s).filter(|(b, _)| *b == Block::Track);
        let portal = |i: &StateInfo| i.track.is_some_and(crate::track::TrackShape::is_portal);
        track(old).is_some()
            && self.table.has_block_entity(old)
            && track(new).is_some_and(|(_, i)| !portal(i))
            && !self.table.has_block_entity(new)
    }

    /// What stands at `pos` for the end of a curve that runs along `axis` there, its column in.
    pub fn curve_end(
        &self,
        dim: usize,
        pos: [i32; 3],
        axis: crate::bezier::Vec3,
    ) -> crate::track_curves::CurveEnd {
        use crate::track_curves::CurveEnd::{Gone, Holds, Plain};
        let state = self.state_at(dim, pos);
        let shape = state.and_then(|s| match self.table.get(s)? {
            (Block::Track, info) => info.track,
            _ => None,
        });
        match (state, shape) {
            (Some(s), Some(t)) if t.is_portal() || self.table.has_block_entity(s) => Holds,
            (_, Some(t)) if t.runs_along(axis) => Plain,
            _ => Gone,
        }
    }

    /// Level entity registration survives state changes and same-entity recolouring.
    fn register_block_entity(&mut self, dim: usize, pos: [i32; 3], old: u32, new: u32) {
        let retains = self.table.has_block_entity(new)
            && self
                .table
                .get(old)
                .zip(self.table.get(new))
                .is_some_and(|((old, _), (new, _))| keeps_block_entity(old, new));
        if !retains {
            self.dims[dim].block_entities.remove(pos);
            self.dims[dim].moved.remove(&pos);
            self.breaker_removed(dim, pos);
        }
        if self.table.has_block_entity(new) {
            let view = entity_view(self.table.get(new).unwrap().0);
            self.dims[dim].block_entities.register(pos, view);
            if !retains {
                self.mark_moved(dim, pos);
            }
        }
    }

    /// `KineticBlock.updateIndirectNeighbourShapes`: a block entity placed in the level, not
    /// loaded with its column, is warned that data given to it is another's (`warnOfMovement`).
    pub fn mark_moved(&mut self, dim: usize, pos: [i32; 3]) {
        self.dims[dim].moved.insert(pos);
    }

    /// Whether the block entity loading at `pos` was placed ([`Self::mark_moved`]): it reads no
    /// speed, source or network (`KineticBlockEntity.read` with `wasMoved`).
    pub fn take_moved(&mut self, dim: usize, pos: [i32; 3]) -> bool {
        self.dims[dim].moved.remove(&pos)
    }

    /// Whether the block entity at `pos` was placed and has not loaded since ([`Self::take_moved`]).
    pub fn was_moved(&self, dim: usize, pos: [i32; 3]) -> bool {
        self.dims[dim].moved.contains(&pos)
    }

    /// `SmartBlockEntity.setRemoved` of the breaker at `pos`: `invalidate` clears the cracks it
    /// showed.
    fn breaker_removed(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        if let Some(b) = d.drills.remove(&pos)
            && let Some(at) = b.cracks_at()
        {
            d.breaker_cracks.push((pos, at));
        }
    }

    fn place(&mut self, dim: usize, pos: [i32; 3], state: u32, skip_shape_updates: bool) {
        let Some((block, &info)) = self.table.get(state) else {
            return;
        };
        let info = &info;
        let d = &mut self.dims[dim];
        d.lifts.placed(pos, block, info);
        d.displays.placed(pos, block);
        match block {
            Block::AnalogLever => d.levers.placed(pos),
            Block::ContentObserver | Block::StockpileSwitch => {
                if let (Some(t), Some(f)) = (info.target, info.facing) {
                    let target = crate::observe::target_pos(pos, t, f);
                    d.detectors
                        .placed(pos, block == Block::StockpileSwitch, target);
                }
            }
            _ => {}
        }
        if block == Block::Millstone {
            d.millstones.entry(pos).or_default();
        }
        if block == Block::Basin {
            d.basins.entry(pos).or_default();
            // `contentsChanged = true` of a new `BasinBlockEntity`.
            d.basin_contents.insert(pos);
        }
        if matches!(block, Block::CopperBacktank | Block::NetheriteBacktank)
            && !d.backtanks.contains_key(&pos)
        {
            let saved = d.backtank_saved.remove(&pos).unwrap_or_default();
            d.backtanks.insert(pos, saved);
        }
        if block == Block::SequencedGearshift {
            d.kinetics.add_sequencer(pos, info.sequence);
        }
        if block == Block::AdjustableChainGearshift && !d.settings.contains_key(&pos) {
            // Its signal is read again when it joins (Create saves `Signal`, and its `lazyTick`
            // reads it every 40 ticks).
            d.redstone.push(pos);
        }
        if block == Block::MechanicalPress && !d.presses.contains_key(&pos) {
            // Constructed, placed or loaded: what its `read` kept, else a new press's.
            let press = d.press_saved.remove(&pos).unwrap_or_default();
            if press.running {
                d.press_changes.push(pos);
            }
            d.presses.insert(pos, press);
        }
        if latch_kind(block).is_some() {
            d.latch_checks.push(pos);
        }
        if let Some(kind) = diode_kind(block) {
            // Placed or loaded: `BrassDiodeBlockEntity.read`, or a new one at its default delay.
            // Else its block changed (`powered`, `powering`, `inverted`), which its tick reads.
            if d.diodes.get(&pos).is_none_or(|x| x.kind != kind) {
                let mut x = crate::diode::Diode::new(kind);
                // Another diode replaced here: still listed if it was.
                x.running = d.diodes.get(&pos).is_some_and(|x| x.running);
                if let Some((state, max)) = d.diode_saved.remove(&pos) {
                    x.set_delay(max);
                    x.state = state.clamp(0, x.max);
                }
                d.diodes.insert(pos, x);
                d.diode_checks.push((pos, crate::diode::PLACED_DELAY));
            }
            if let Some(x) = d.diodes.get_mut(&pos) {
                x.powered = info.powered;
                x.powering = info.powering;
                if !x.running && !x.idle() {
                    x.running = true;
                    d.diode_running.push(pos);
                }
            }
        }
        if let Some(kind) = gauge_kind(block)
            && d.gauges.get(&pos).is_none_or(|g| g.kind != kind)
        {
            // Read at the next solve (its part is new, so its network solves).
            d.gauges.insert(pos, crate::gauge::Gauge::new(kind));
            d.kinetics.watch(pos, true);
        }
        if block == Block::Deployer && !d.deployers.contains_key(&pos) {
            let saved = d.deployer_saved.remove(&pos).unwrap_or_default();
            d.deployers.insert(pos, saved);
            d.deployer_changes.push(pos);
            // `onPlace` → `redstoneUpdate`.
            d.deployer_power_checks.push(pos);
        }
        if block == Block::BrassTunnel && !d.brass.contains_key(&pos) {
            // `read`: persisted tunnel distribution and connection state, saved with the column.
            let b = d
                .brass_saved
                .remove(&pos)
                .map(crate::tunnel::Brass::from_saved)
                .unwrap_or_default();
            d.brass.insert(pos, b);
            d.brass_initialize.push(pos);
        }
        let place = crate::network::Place { dim, pos };
        match block {
            Block::TrackSignal => {
                let kind = if info.cross_signal {
                    crate::network::SignalType::Cross
                } else {
                    crate::network::SignalType::Entry
                };
                // `SignalBlock.getStateForPlacement`: its power is read when it is placed.
                if !self.railway.signals.contains_key(&place) {
                    d.redstone.push(pos);
                    self.railway.signal_placed(place);
                }
                self.railway.add_signal(place, kind, info.powered);
            }
            Block::TrackStation => self.railway.add_station(place),
            Block::TrackObserver => {
                self.railway.add_observer(place, info.powered);
                let filtered = d.observer_filters.contains_key(&pos);
                self.railway.set_observer_filtered(place, filtered);
            }
            // `initialize`: an interface or contraption controls read their power when they join
            // (their own states change only as they are placed).
            Block::PortableStorageInterface | Block::PortableFluidInterface => {
                d.psis
                    .entry(pos)
                    .or_insert_with(|| crate::psi::Stationary::new(&d.config));
                d.psi_checks.push(pos);
            }
            Block::ContraptionControls => {
                d.controls.entry(pos).or_default();
                d.controls_checks.push(pos);
            }
            Block::MechanicalRoller => {
                d.rollers.entry(pos).or_default();
            }
            // `onPlace` → `updateState`: its power.
            Block::ControllerRail => d.rail_checks.push(pos),
            Block::Track => self.railway.lay_track(
                place,
                info.track.unwrap_or(crate::track::TrackShape::Zo),
                self.table.track_materials.get(&state).cloned(),
            ),
            _ => {}
        }
        if block == Block::GantryShaft {
            d.gantry_checks.push(pos);
        }
        d.crafter_joined |= block == Block::MechanicalCrafter;
        if block == Block::MechanicalCrafter && d.crafter_inputs.contains_key(&pos) {
            d.crafter_regroup.push(pos);
        }
        if block == Block::MechanicalCrafter && !d.crafters.contains_key(&pos) {
            d.crafters.insert(pos, crate::crafter::Crafter::default());
            d.crafter_checks.push(pos);
            // Its first tick finds out whether it is powered.
            d.crafter_power_checks.push(pos);
        }
        if block == Block::GantryCarriage {
            // `checkValidGantryShaft` when it is placed.
            d.gantry_assemble.push(pos);
            // `GantryCarriageBlockEntity.initialize`.
            d.gantry_survive.push(pos);
        }
        if block == Block::RedstoneLink {
            if d.links.links.contains_key(&pos) {
                // Toggled (`receiver` changed) or its `powered` set: the same frequencies.
                let changed = d.links.set_receiver(pos, info.receiver);
                d.link_changes.extend(changed);
            } else {
                // `LinkBehaviour.initialize`, with what was saved (`read`).
                let (key, transmit) = d.link_saved.remove(&pos).unwrap_or_default();
                let link = crate::link::Link {
                    key,
                    receiver: info.receiver,
                    transmit,
                    received: 0,
                };
                if link.key != crate::link::Key::default() {
                    d.link_shown.push(pos);
                }
                let changed = d.links.add(pos, link);
                d.link_changes.extend(changed);
            }
            // `onPlace` / the scheduled tick: its input is read.
            d.link_checks.push(pos);
        }
        if block == Block::CrushingWheel {
            d.crusher_checks.push(pos);
            d.crushing_wheels
                .entry(pos)
                .or_insert_with(|| crate::block_entity::SmartBlockEntity::new(20));
        }
        if is_plumbing(block) {
            self.plumbing_placed(dim, pos, block, info);
        }
        let d = &mut self.dims[dim];
        if is_fluid_block(block) {
            // Scan geometry on load; actual block changes queue pressure invalidation
            // in block_changed. Saved Connections remain authoritative on cold load.
            d.pipe_checks.push(pos);
            for dir in crate::kinetics::Dir::ALL {
                let o = dir.offset();
                d.pipe_checks
                    .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
            }
        }
        if matches!(block, Block::Chute | Block::SmartChute) {
            // Placed, loaded or changed (powered): it may take from the inventory above it, and
            // a stack it holds (a powered smart chute's, kept in the middle) moves on.
            d.chute_pulls.wake(pos);
            d.arms.touched(pos);
            // `read`: a loading chute's stack goes on from its saved `ItemPosition`.
            let saved = d.chute_saved.remove(&pos);
            d.chutes.entry(pos).or_insert(saved.unwrap_or(0.5));
        }
        if block == Block::ItemVault
            && let Some(axis) = info.axis
        {
            if let Some(&kind) = self.table.storage_types.get(&state) {
                d.vaults.types.insert(pos, kind);
            }
            d.vaults.placed(pos, axis, info.large);
        }
        if matches!(
            block,
            Block::AndesiteFunnel
                | Block::BrassFunnel
                | Block::AndesiteBeltFunnel
                | Block::BrassBeltFunnel
        ) {
            // A fresh `FunnelBlockEntity` (placed or loaded) starts with
            // `InvManipulationBehaviour.targetCapability == null` until its first tick;
            // a state change that keeps the block entity (`keeps_block_entity`) keeps it.
            let same_funnel = d
                .states
                .get(&pos)
                .and_then(|s| self.table.get(*s))
                .is_some_and(|(b, _)| keeps_block_entity(b, block));
            if !same_funnel {
                d.funnel_inv_pending.insert(pos);
            }
            // Placed or changed (extracting, powered, shape): looked at again.
            let due = d.funnel_saved.remove(&pos).unwrap_or(0);
            d.funnels.insert(pos, due);
            // `FunnelItem.getPlacementState`: a funnel placed over a belt is its belt funnel.
            if matches!(block, Block::AndesiteFunnel | Block::BrassFunnel) {
                d.funnel_shapes.push(pos);
            }
        }
        if block == Block::MechanicalArm {
            d.arms.placed(pos, info.ceiling);
            d.arm_signals.push(pos);
        }
        if block == Block::WeightedEjector {
            if !d.ejectors.contains_key(&pos) {
                let e = d.ejector_saved.remove(&pos).unwrap_or_default();
                d.ejectors.insert(pos, e);
                d.ejector_changes.push(pos);
                // `initialize`: `updateSignal`.
                d.arm_signals.push(pos);
            }
            // Its stacks are a depot's.
            if let std::collections::hash_map::Entry::Vacant(v) = d.depots.entry(pos) {
                v.insert(None);
                d.depot_changes.push(pos);
            }
        }
        if block == Block::ItemDrain {
            d.drains.entry(pos).or_default();
        }
        if block == Block::Spout {
            d.spouts.entry(pos).or_default();
        }
        if matches!(block, Block::MechanicalDrill | Block::MechanicalSaw) {
            d.drills.entry(pos).or_default();
        }
        if block == Block::MechanicalMixer && !d.mixers.contains_key(&pos) {
            // Constructed, placed or loaded: what its `read` kept, else a new mixer's.
            d.mixers
                .insert(pos, d.mixer_saved.remove(&pos).unwrap_or_default());
        }
        // `BlazeBurnerBlock.newBlockEntity`: an empty burner (`blaze=none`) has none, so data
        // placed with it is not read; one lit later gets a new one then. One put out keeps its
        // own, as the block stays the same, also when its chunk loads (`BlockEntity.loadStatic`
        // asks the type, not the block).
        if block == Block::BlazeBurner && !d.burners.contains_key(&pos) {
            let empty = info.heat == Some(crate::fan::Heat::None);
            let saved = d.burner_saved.remove(&pos);
            match saved {
                Some((b, column)) if column || !empty => d.add_burner(pos, b),
                _ if !empty => d.add_burner(pos, crate::burner::Burner::default()),
                _ => {}
            }
        }
        if block == Block::CrushingWheelController && !d.crushers.contains_key(&pos) {
            let c = d.crusher_saved.remove(&pos).unwrap_or_default();
            d.crushers.insert(pos, (c, 0.0));
        }
        if block == Block::Nozzle
            && let Some(facing) = info.facing
        {
            d.nozzles
                .entry(pos)
                .or_insert_with(|| crate::nozzle::Nozzle::new(facing))
                .facing = facing;
        }
        if block == Block::EncasedFan {
            // Placed, loaded or turned by a wrench: its current is looked at again.
            let fan = d.fans.entry(pos).or_default();
            fan.facing = info.facing;
            fan.rebuild = true;
        }
        if block == Block::MechanicalBearing
            && !d.windmills.contains_key(&pos)
            && let Some(w) = d.windmill_saved.remove(&pos)
        {
            // `MechanicalBearingBlockEntity.read`: it goes on turning as saved, with the speed
            // its block entity loads (no `onSpeedChanged`).
            d.windmills.insert(pos, w);
            d.windmill_changes.push(pos);
        }
        if block == Block::WindmillBearing
            && !d.windmills.contains_key(&pos)
            && let Some(w) = d.windmill_saved.remove(&pos)
        {
            let speed = crate::contraption::windmill_speed(
                w.sails,
                d.config.windmill_sails_per_rpm,
                w.clockwise,
            );
            d.windmills.insert(pos, w);
            d.windmill_changes.push(pos);
            let old = d.settings.get(&pos).copied().unwrap_or_default();
            d.settings.insert(
                pos,
                Settings {
                    windmill: speed,
                    ..old
                },
            );
        }
        let engine = (block == Block::SteamEngine)
            .then(|| engine_facing(info))
            .flatten();
        // An engine turned or replaced leaves its old tank and shaft first.
        if let Some(old) = self.engine_of(self.dims[dim].states.get(&pos).copied())
            && Some(old) != engine
        {
            self.engine_removed(dim, pos, old);
        }
        if let Some(c) = engine {
            // `onPlace`: its tank's boiler counts it.
            let d = &mut self.dims[dim];
            let o = c.opposite().offset();
            d.boiler_checks
                .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
        }
        let d = &mut self.dims[dim];
        if block == Block::FluidTank {
            if let Some(&kind) = self.table.storage_types.get(&state) {
                d.tanks.types.insert(pos, kind);
            }
            d.boiler_checks.push(pos);
            // Loaded: a saved tank's controller takes its blocks back (`read`).
            let saved = d.tank_saved.remove(&pos);
            if let Some(saved) = saved {
                d.tanks.restore(pos, saved);
            } else if !d.tanks.parts.contains_key(&pos) {
                d.tanks.load(pos, None);
            }
            d.boiler_came(pos);
            d.tank_changes.push(pos);
            self.tanks_touched(dim, false);
        }
        let d = &mut self.dims[dim];
        if block == Block::CreativeFluidTank && !d.creative_tanks.parts.contains_key(&pos) {
            d.plumbing.creative_windows.remove(&pos);
            let fluid = d.plumbing.creative.get(&pos).copied().flatten();
            let saved = d.creative_tank_saved.remove(&pos).map(|mut m| {
                m.tank.fluid = fluid;
                m
            });
            d.creative_tanks.creative = true;
            d.creative_tanks.load(pos, saved);
            if let Some(m) = d.creative_tanks.multis.get_mut(&pos)
                && saved.is_none()
            {
                m.tank.fluid = fluid;
            }
            // Saved apart, and back in its tank: saved so again.
            let joined = saved.is_some() && d.creative_tanks.controller(pos) != Some(pos);
            if joined {
                d.boiler_saved.remove(&pos);
            }
            self.creative_tanks_touched(dim, joined);
        }
        if block == Block::CreativeFluidTank {
            let d = &mut self.dims[dim];
            d.boiler_checks.push(pos);
            d.boiler_came(pos);
        }
        if let Some(segment) = info.belt {
            let before = self.dims[dim].states.get(&pos);
            let before = before.and_then(|s| self.table.belt_segment(*s));
            self.dims[dim].belt_segment_came(pos, before, segment);
        }
        let d = &mut self.dims[dim];
        // A wheel loaded with its column looks at its flow in its first turn (`initialize`).
        if matches!(block, Block::WaterWheel | Block::LargeWaterWheel) {
            d.wheels
                .entry(pos)
                .or_insert_with(|| crate::block_entity::SmartBlockEntity::new(60));
        }
        if matches!(block, Block::Depot | Block::TrackStation) && !d.depots.contains_key(&pos) {
            // Placed or loaded: clients draw what its block entity holds.
            d.depots.insert(pos, None);
            d.depot_changes.push(pos);
        }
        let previous = d.states.get(&pos).and_then(|s| self.table.get(*s));
        // The block entity survives (another valve colour too); `KineticBlock.onPlace` still
        // treats a different block as non-equivalent.
        let same = previous.is_some_and(|(b, _)| keeps_block_entity(b, block));
        // `KineticBlock.updateIndirectNeighbourShapes` clears the old kinetic information.
        // A known-shape write skips it, leaving a retained block entity's information intact.
        let retain_kinetics = skip_shape_updates
            || previous.is_some_and(|(b, old)| kinetically_equivalent(b, old, block, info));
        // A state write that is not kinetically equivalent runs `clearKineticInformation`, which
        // a belt segment overrides to drop its `controller`, `beltLength` and `index` too. It is
        // no segment of a belt until `initBelt` looks again, and `getController()` is itself
        // meanwhile, so it is no neighbour of the belt's other segments.
        if same && block == Block::Belt && !retain_kinetics {
            d.belt_of.remove(&pos);
            d.belt_stale.remove(&pos);
            d.belt_waiting.remove(&pos);
            // A controller is one no longer: its segments still name it, with what they had,
            // and its `inventory` stays in the block entity, saved and moved by nothing, until
            // `initBelt` makes it a controller again.
            if let Some(belt) = d.belts.remove(&pos) {
                let length = belt.chain.len() as i32;
                for (index, m) in belt.chain.iter().enumerate() {
                    if *m != pos && d.belt_of.get(m) == Some(&pos) {
                        d.belt_stale.insert(
                            *m,
                            crate::belt::SavedSegment {
                                controller: pos,
                                index: index as i32,
                                length,
                            },
                        );
                    }
                }
                d.belt_hidden.insert(pos, belt.items);
                d.belt_changes.push(pos);
                d.belt_saved_changes.insert(pos);
            }
            if let Some(s) = d.settings.get_mut(&pos) {
                s.belt = Some(pos);
            }
        }
        // The belt reads its controller's block state as it is now (`getBeltFacing`).
        if same
            && let Some(seg) = info.belt
            && let Some(b) = d.belts.get_mut(&pos)
            && b.segment != seg
        {
            b.segment = seg;
            d.belt_changes.push(pos);
        }
        // The state a sequenced gearshift's `run` wrote, now shown: it took effect then.
        let shown = same
            && block == Block::SequencedGearshift
            && previous.is_some_and(|(_, old)| {
                StateInfo {
                    sequence: info.sequence,
                    ..*old
                } == *info
            })
            && d.kinetics
                .sequencer(pos)
                .is_some_and(|s| s.state == info.sequence);
        if shown {
            d.states.insert(pos, state);
            return;
        }
        if same && block == Block::SequencedGearshift {
            d.kinetics.sequencer_state_changed(pos, info.sequence);
        }
        let settings = d.settings.get(&pos).copied().unwrap_or_default();
        let part = parts_with(block, info, &settings, &d.config.stress);
        if !same {
            d.kinetics.remove(pos);
        }
        // A block whose state changes often (a diode) is listed in its column once.
        if d.states.insert(pos, state).is_none() {
            d.columns
                .entry((pos[0] >> 4, pos[2] >> 4))
                .or_default()
                .push(pos);
        }
        if let Some(part) = part {
            if same {
                d.kinetics.change_block_state(pos, part, retain_kinetics);
            } else {
                d.kinetics.set(pos, part);
            }
        }
    }

    /// Whether `state` is a clutch's or a gearshift's (`GearshiftBlock`).
    #[inline]
    pub fn is_transmission(&self, state: u32) -> bool {
        self.table
            .get(state)
            .is_some_and(|(b, _)| matches!(b, Block::Clutch | Block::Gearshift))
    }

    /// `GearshiftBlock.neighborChanged` and `ClutchBlock.neighborChanged`, run at the neighbour
    /// change: the transmission at `pos` follows `signal` (`hasNeighborSignal`). Its new state
    /// is set here in Java's order around `detachKinetics` and returned for the host to write;
    /// the host's block change then only shows it.
    pub fn transmission_neighbor_changed(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        signal: bool,
    ) -> Option<TransmissionWrite> {
        let state = *self.dims[dim].states.get(&pos)?;
        let (block, info) = self.table.get(state)?;
        let was = info.powered;
        if !matches!(block, Block::Clutch | Block::Gearshift) || was == signal {
            return None;
        }
        let next = self.table.with_powered(state, signal)?;
        let known_shape = block == Block::Clutch;
        if known_shape {
            // `worldIn.setBlock(pos, state.cycle(POWERED), 2 | 16)`, then
            // `detachKinetics(worldIn, pos, previouslyPowered)`.
            self.place(dim, pos, next, true);
            self.detach_transmission(dim, pos, was);
        } else {
            // `detachKinetics(worldIn, pos, true)`, then
            // `worldIn.setBlock(pos, state.cycle(POWERED), Block.UPDATE_CLIENTS)`.
            self.detach_transmission(dim, pos, true);
            self.place(dim, pos, next, false);
        }
        Some(TransmissionWrite {
            state: next,
            known_shape,
        })
    }

    /// `GearshiftBlock.detachKinetics`: `RotationPropagator.handleRemoved`, and with
    /// `reAttachNextTick` the re-attach as a block tick
    /// (`worldIn.scheduleTick(pos, this, 1, TickPriority.EXTREMELY_HIGH)`).
    fn detach_transmission(&mut self, dim: usize, pos: [i32; 3], reattach_next_tick: bool) {
        let d = &mut self.dims[dim];
        d.kinetics.detach_transmission(pos);
        if reattach_next_tick {
            d.block_ticks
                .schedule_at(pos, crate::scheduled::TickPriority::ExtremelyHigh);
        }
    }

    /// The level's block-tick phase for Create's transmissions: `GearshiftBlock.tick`, one
    /// tick after `transmission_neighbor_changed` detached the transmission. Their
    /// `EXTREMELY_HIGH` ticks run first in the level's block ticks, so hosts owe this call at
    /// the start of the level tick, before the level's own block ticks and any base tick (issue
    /// #95: after a reload, the re-attach joins the still-fresh entities to the network before
    /// the first of them initializes it). The
    /// schedule belongs to the block change, not the entities: a reload that replaces every
    /// block entity still owes it. The queue also holds the sequenced gearshifts' checks,
    /// which run after these at their `NORMAL` priority (`take_sequencer_checks`).
    pub fn reattach_scheduled_transmissions(&mut self, dim: usize, events: &mut Vec<Event>) {
        let d = &mut self.dims[dim];
        let due = d.block_ticks.due().to_vec();
        for pos in due {
            let is_transmission = d
                .states
                .get(&pos)
                .and_then(|&state| self.table.get(state))
                .is_some_and(|(block, _)| matches!(block, Block::Clutch | Block::Gearshift));
            if is_transmission {
                d.kinetics.reattach_transmission(pos, events);
            }
        }
    }

    /// `KineticBlockEntity.switchToBlockState`, before the world commits an interaction state change.
    pub fn switching_block_state(&mut self, dim: usize, pos: [i32; 3], new: u32) {
        let d = &mut self.dims[dim];
        let Some(old) = d.states.get(&pos).copied() else {
            return;
        };
        if old == new {
            return;
        }
        let (Some((a, x)), Some((b, y))) = (self.table.get(old), self.table.get(new)) else {
            return;
        };
        let equivalent = kinetically_equivalent(a, x, b, y);
        d.kinetics
            .switch_block_state(pos, equivalent, is_generating(a));
    }

    /// A host block change outside Create's state table still notifies adjacent
    /// pipes. Admission uses the changed block's current state during preparation.
    pub fn fluid_neighbour_changed(&mut self, dim: usize, pos: [i32; 3]) {
        self.dims[dim].plumbing.changed_under(pos);
        if crate::kinetics::Dir::ALL.into_iter().any(|side| {
            let o = side.offset();
            let p = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            self.dims[dim]
                .states
                .get(&p)
                .and_then(|state| self.table.get(*state))
                .is_some_and(|(block, _)| is_fluid_block(block))
        }) {
            self.dims[dim]
                .fluid_transport
                .changed
                .push(crate::fluids::runtime::Change::Block(pos));
        }
    }

    /// `AbstractFunnelBlock.neighborChanged` -> `CapManipulationBehaviourBase.onNeighborChanged`:
    /// changing the block behind a funnel invalidates its cached `targetCapability` until the
    /// funnel's next turn in `BlockEntityTicks`.
    pub fn funnel_neighbour_changed(&mut self, dim: usize, pos: [i32; 3]) {
        if self.dims[dim].funnels.is_empty() {
            return;
        }
        for dir in crate::kinetics::Dir::ALL {
            let o = dir.offset();
            let n = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            if self.dims[dim].funnels.contains_key(&n)
                && self.dims[dim]
                    .states
                    .get(&n)
                    .and_then(|s| self.table.get(*s))
                    .is_some_and(|(_, i)| i.facing == Some(dir))
            {
                self.dims[dim].funnel_inv_pending.insert(n);
            }
        }
    }

    /// `MechanicalPistonBlock.neighborChanged` and `tick`: an extension pole along `axis` placed at
    /// `pos`, behind a piston, has it forget the failure it last showed, before it starts again.
    pub fn pole_placed(&mut self, dim: usize, pos: [i32; 3], axis: crate::kinetics::Axis) {
        for d in crate::kinetics::Dir::ALL {
            if d.axis() != axis {
                continue;
            }
            let o = d.offset();
            let piston_pos = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            let piston = self.dims[dim]
                .states
                .get(&piston_pos)
                .and_then(|state| self.table.get(*state));
            if piston.is_some_and(|(block, info)| {
                matches!(
                    block,
                    Block::MechanicalPiston | Block::StickyMechanicalPiston
                ) && info.facing == Some(d)
            }) {
                self.dims[dim].piston_exception_clears.push(piston_pos);
            }
        }
    }

    /// A block was written at `pos`. Java puts a removed anchor's structure back inside the write
    /// that removes it, so what is written before the host does is written over it.
    pub fn removed_anchor_written(&mut self, dim: usize, pos: [i32; 3]) {
        for removed in &mut self.dims[dim].removed_anchors {
            removed.written.insert(pos);
        }
    }

    #[cfg(test)]
    pub(crate) fn block_changed(&mut self, dim: usize, pos: [i32; 3], old: u32, new: u32) {
        self.chain_shapes_due(dim, pos, old, new);
        self.apply_block_change(dim, pos, old, new, false);
    }

    /// A committed block change. `skip_shape_updates` means the write was applied with
    /// `UPDATE_KNOWN_SHAPE`, so its neighbor shape passes do not run.
    #[inline]
    pub fn apply_block_change(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        skip_shape_updates: bool,
    ) {
        let (old_block, new_block) = (
            self.table.get(old).map(|(b, _)| b),
            self.table.get(new).map(|(b, _)| b),
        );
        if new_block == Some(Block::PistonExtensionPole)
            && let Some(facing) = self.table.get(new).and_then(|(_, pole)| pole.facing)
        {
            self.pole_placed(dim, pos, facing.axis());
        }
        // `BeltInventory.eject` reads the speed the belt turned at before the segment left.
        let belt_rpm = self
            .table
            .belt_segment(old)
            .and_then(|_| self.speed(dim, pos))
            .unwrap_or(0.0);
        self.register_block_entity(dim, pos, old, new);
        let affects_fluid = [old, new].into_iter().any(|state| {
            self.table
                .get(state)
                .is_some_and(|(block, _)| is_fluid_block(block))
        }) || crate::kinetics::Dir::ALL.into_iter().any(|side| {
            let o = side.offset();
            let neighbour = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            self.dims[dim]
                .states
                .get(&neighbour)
                .and_then(|state| self.table.get(*state))
                .is_some_and(|(block, _)| is_fluid_block(block))
        });
        if affects_fluid {
            self.dims[dim]
                .fluid_transport
                .changed
                .push(crate::fluids::runtime::Change::Block(pos));
        }

        if self
            .table
            .get(new)
            .is_some_and(|(b, _)| b == Block::BlazeBurner)
        {
            self.dims[dim].burner_checks.push(pos);
            // `BlazeBurnerBlock.onPlace`: a burner set (lit, or its heat changed) tells the basin
            // above it, so the operator over that looks at once.
            self.dims[dim].notify_basin_contents([pos[0], pos[1] + 1, pos[2]]);
        }
        if let Some((Block::Track, n)) = self.table.get(new)
            && matches!(
                n.track,
                Some(crate::track::TrackShape::Xo | crate::track::TrackShape::Zo)
            )
            && !self
                .table
                .get(old)
                .is_some_and(|(b, o)| b == Block::Track && o == n)
        {
            self.dims[dim].portal_checks.push(pos);
        }
        // Another block: what comparators were told of the old one no longer holds.
        if !self.dims[dim].analog_levels.is_empty() {
            self.dims[dim].analog_levels.remove(&pos);
        }
        // `TrackBlock.onRemove`: a track that is gone takes its curves; a plain one in its place
        // too, without drops (`cancelDrops`).
        let track = |s: u32| self.table.get(s).is_some_and(|(b, _)| b == Block::Track);
        let plain = self.loses_curves(old, new);
        if (track(old) && !track(new) || plain) && self.dims[dim].track_curves.at.contains_key(&pos)
        {
            let d = &mut self.dims[dim];
            let others = if plain {
                d.track_curves.take_at(pos)
            } else {
                d.track_curves.remove_at(pos)
            };
            for p in others.into_iter().chain([pos]) {
                d.unsaved.push((p[0] >> 4, p[2] >> 4));
            }
        }
        // A sliding door opened or closed (or was placed): Create's rules after the tick.
        if let Some((b, n)) = self.table.get(new)
            && crate::dye::is_sliding_door(b)
        {
            let was = self
                .table
                .get(old)
                .filter(|(o, _)| *o == b)
                .map(|(_, o)| (o.open, o.powered));
            // `SlidingDoorBlock.onPlace`: its block entity, the lower half's, `deferUpdate`s.
            if was.is_none() && !n.upper {
                self.dims[dim].doors_placed.push(pos);
            }
            let (was_open, was_powered) = was.unwrap_or_default();
            if was_open != n.open {
                self.dims[dim].door_changes.push(crate::door::Change {
                    pos,
                    was_open,
                    was_powered,
                });
            }
        }
        // `AbstractChuteBlock.onPlace` / `onRemove`: the chute a chute leads into, and the
        // diagonal chutes over a chute that went, look at their shape again.
        let chute = |s: u32| {
            self.table
                .get(s)
                .filter(|(b, _)| matches!(b, Block::Chute | Block::SmartChute))
                .map(|(_, i)| i.facing.unwrap_or(crate::kinetics::Dir::Down))
        };
        // `onPlace` runs for any new state of a chute (a diagonal chute turned toward another
        // leads into it now); `onRemove` only when the block changes.
        if let Some(f) = chute(new)
            && old != new
        {
            self.dims[dim]
                .chute_shapes
                .push(crate::chute::target(pos, f));
        }
        if let Some(f) = chute(old)
            && old_block != new_block
        {
            let d = &mut self.dims[dim];
            d.chute_shapes.push(crate::chute::target(pos, f));
            for side in [
                crate::kinetics::Dir::South,
                crate::kinetics::Dir::West,
                crate::kinetics::Dir::North,
                crate::kinetics::Dir::East,
            ] {
                let o = side.offset();
                d.chute_shapes
                    .push([pos[0] + o[0], pos[1] + 1, pos[2] + o[2]]);
            }
        }
        if old != new {
            self.funnel_neighbour_changed(dim, pos);
        }
        let (was, is) = (self.table.is_kinetic(old), self.table.is_kinetic(new));
        if !was && !is {
            return;
        }
        if let Some((gone, info)) = self.table.get(old)
            && is_plumbing(gone) | (gone == Block::FluidTank)
            && Some(gone) != new_block
        {
            let info = *info;
            self.plumbing_removed(dim, pos, Some((gone, info)));
        }
        let d = &mut self.dims[dim];
        if let Some(held) = d
            .lifts
            .changed(pos, self.table.get(old), self.table.get(new))
        {
            d.anchor_removed(pos, Structure::Lift(held));
        }
        if let Some((gone, _)) = self.table.get(old)
            && Some(gone) != new_block
        {
            // A nixie tube dyed another colour keeps its block entity (`withColor`).
            let recoloured = crate::display::is_nixie(gone)
                && self
                    .table
                    .get(new)
                    .is_some_and(|(b, _)| crate::display::is_nixie(b));
            let d = &mut self.dims[dim];
            if !recoloured && d.displays.removed(pos, gone) {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
            let had = match gone {
                Block::AnalogLever => d.levers.removed(pos),
                Block::ContentObserver | Block::StockpileSwitch => d.detectors.removed(pos),
                // Replaced by another of Create's blocks (which keeps the kinetic block entity
                // type): the drain, spout, saw, mixer or press that was there is gone, as on its
                // removal.
                Block::ItemDrain => d.drains.remove(&pos).is_some_and(|drain| {
                    // `ItemDrainBlock.onRemove`: its stack drops.
                    d.drain_drops
                        .extend(drain.held.map(|h| (pos, h.item, h.count)));
                    true
                }),
                Block::Spout => d.spouts.remove(&pos).is_some(),
                Block::MechanicalMixer => d.mixers.remove(&pos).is_some(),
                Block::MechanicalPress => {
                    let had = d.presses.remove(&pos).is_some();
                    if had {
                        d.press_changes.push(pos);
                    }
                    had
                }
                // `SawBlockEntity.destroy`: its inventory drops.
                Block::MechanicalSaw => d.saws.remove(&pos).is_some_and(|s| {
                    d.removed_inventories
                        .insert(pos, crate::processing::inventory_slots(s.slots, s.applied));
                    true
                }),
                _ => false,
            };
            if had {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
        }
        // `FluidTankBlock.onPlace` / `onRemove`: tanks form or split (a tank's own state
        // changes don't).
        let tank = |s: u32| {
            self.table
                .get(s)
                .is_some_and(|(b, _)| b == Block::FluidTank)
        };
        let (was_tank, is_tank) = (tank(old), tank(new));
        if was_tank != is_tank {
            if is_tank {
                if let Some(&kind) = self.table.storage_types.get(&new) {
                    self.dims[dim].tanks.types.insert(pos, kind);
                }
                self.dims[dim].tanks.place(pos);
            } else {
                self.dims[dim].tanks.remove(pos);
            }
            self.tanks_touched(dim, true);
        }
        let creative = |s: u32| {
            self.table
                .get(s)
                .is_some_and(|(b, _)| b == Block::CreativeFluidTank)
        };
        let (was_creative, is_creative) = (creative(old), creative(new));
        if was_creative != is_creative {
            let d = &mut self.dims[dim];
            d.creative_tanks.creative = true;
            // What `read` staged for a block not placed yet (`read_creative_tank`) is taken
            // here, before `creative_tanks_touched` gives the block its entry in
            // `plumbing.creative`, as `block_loaded` takes it: a staged controller's size comes
            // back with the fluid of its block, any other block forms as placed, then takes it.
            let mut staged = None;
            if is_creative {
                staged = d.plumbing.creative_saved.remove(&pos);
                if let Some(mut m) = d.creative_tank_saved.remove(&pos) {
                    m.tank.fluid = staged.flatten();
                    d.creative_tanks.load(pos, Some(m));
                    staged = None;
                } else {
                    d.creative_tanks.place(pos);
                }
            } else {
                d.creative_tanks.remove(pos);
            }
            self.creative_tanks_touched(dim, true);
            if let Some(fluid) = staged {
                self.set_creative_fluid(dim, pos, fluid);
            }
            let window = self.dims[dim].plumbing.creative_windows.remove(&pos);
            if let Some(window) = window.filter(|_| is_creative) {
                self.read_creative_window(dim, pos, window);
            }
        }
        // Track, a station or a signal gone (placed ones are added by `place`).
        let rail = |s: u32| {
            self.table.get(s).map(|(b, _)| b).filter(|b| {
                matches!(
                    b,
                    Block::Track | Block::TrackStation | Block::TrackSignal | Block::TrackObserver
                )
            })
        };
        if let Some(b) = rail(old)
            && rail(new) != Some(b)
        {
            self.railway.remove(crate::network::Place { dim, pos });
        }
        // `BeltTunnelBlock.neighborChanged`: only a change of the block below asks `canSurvive`.
        if old != new {
            let above = [pos[0], pos[1] + 1, pos[2]];
            if matches!(
                self.dims[dim]
                    .states
                    .get(&above)
                    .and_then(|s| self.table.get(*s))
                    .map(|(b, _)| b),
                Some(Block::AndesiteTunnel | Block::BrassTunnel)
            ) {
                self.dims[dim].tunnel_survive.push(above);
            }
        }
        // `GantryCarriageBlock.neighborChanged`: only a change of the carriage's shaft asks `canSurvive`.
        if old != new && old_block == Some(Block::GantryShaft) {
            for facing in crate::kinetics::Dir::ALL {
                let carriage = crate::pos::saturating_add(pos, facing.offset());
                let faces_shaft = self.dims[dim]
                    .states
                    .get(&carriage)
                    .and_then(|s| self.table.get(*s))
                    .is_some_and(|(b, i)| b == Block::GantryCarriage && i.facing == Some(facing));
                if faces_shaft {
                    self.dims[dim].gantry_survive.push(carriage);
                }
            }
        }
        if old_block == Some(Block::ItemVault) && new_block != Some(Block::ItemVault) {
            // `ItemVaultBlock.onRemove`: its vault splits.
            self.dims[dim].vaults.removed(pos);
        }
        // `AbstractFunnelBlock.onRemove` / `FunnelBlock.onRemove`: a funnel replaced by any block
        // that does not keep the same `FunnelBlockEntity` (including another Create block) drops
        // its funnel entries before `place` runs for the new block.
        if old_block.is_some_and(crate::funnel::is_funnel)
            && !old_block
                .zip(new_block)
                .is_some_and(|(o, n)| keeps_block_entity(o, n))
        {
            let d = &mut self.dims[dim];
            d.funnels.remove(&pos);
            d.funnel_inv_pending.remove(&pos);
        }
        // The blocks whose filter slot `chute_filters` holds, by the blocks it stays with: a
        // brass funnel's filter goes with it onto a belt and off it again.
        // The basin's, the saw's and the deployer's filters are kept there too.
        let family = |b: Option<Block>| match b {
            Some(Block::Chute | Block::SmartChute) => Some(0),
            Some(Block::BrassFunnel | Block::BrassBeltFunnel) => Some(1),
            Some(Block::Basin) => Some(2),
            Some(Block::MechanicalSaw) => Some(3),
            Some(Block::Deployer) => Some(4),
            _ => None,
        };
        if family(old_block).is_some() && family(new_block) != family(old_block) {
            let d = &mut self.dims[dim];
            d.chute_pulls.forget(pos);
            if d.filter_amounts.remove(&pos).is_some() {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
            if let Some(f) = d.chute_filters.remove(&pos) {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
                if f.is_filter_item() {
                    d.dropped_filters.push((pos, f));
                }
            }
        }
        // Blocks that ride contraptions, and track observers: what they hold goes with them (a
        // filter item drops, `FilteringBehaviour.destroy`). A contraption taking them away moves
        // their settings first (`create_actors::carry`).
        if let Some(gone) = old_block
            && new_block != Some(gone)
        {
            let d = &mut self.dims[dim];
            let mut filter = None;
            let had = match gone {
                Block::PortableStorageInterface | Block::PortableFluidInterface => {
                    d.psis.remove(&pos);
                    false
                }
                Block::ContraptionControls => {
                    let controls = d.controls.remove(&pos);
                    filter = controls.as_ref().and_then(|c| c.filter.clone());
                    controls.is_some()
                }
                Block::MechanicalRoller => {
                    let roller = d.rollers.remove(&pos);
                    filter = roller.as_ref().and_then(|r| r.0.clone());
                    roller.is_some()
                }
                Block::TrackObserver => {
                    filter = d.observer_filters.remove(&pos);
                    filter.is_some()
                }
                _ => false,
            };
            if let Some(f) = filter.filter(crate::filter::Filter::is_filter_item) {
                d.dropped_filters.push((pos, f));
            }
            if had {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
        }
        // What the block that was here kept goes with it, whatever replaces it: air, another
        // mod's block or another of Create's blocks.
        if old_block == Some(Block::Basin) && new_block != Some(Block::Basin) {
            // `BasinBlockEntity.remove` -> `onEmptied`, as when it is simply broken.
            self.dims[dim].basin_contents.remove(&pos);
            self.dims[dim].basin_emptied(pos);
        }
        if new_block.and_then(diode_kind).is_none() && old_block.and_then(diode_kind).is_some() {
            self.diode_removed(dim, pos);
        }
        self.block_entity_removed(dim, pos, old, new);
        if self.table.is_kinetic(old) && old_block != new_block {
            self.dims[dim].kinetics.gone_unread(pos);
        }
        if new_block.is_some_and(crate::contraption::is_chassis)
            && !old_block.is_some_and(crate::contraption::is_chassis)
        {
            // `ChassisBlockEntity.addBehaviours`: `range.setValue(max / 2)`.
            let range = (self.config.max_chassis_range / 2).max(1);
            if range != crate::contraption::CHASSIS_RANGE {
                self.set_chassis_range(dim, &[pos], range);
            }
        }
        if is {
            if new_block.is_some_and(follows_power) && old_block != new_block {
                self.dims[dim].redstone.push(pos);
            }
            let tunnel = |s: u32| {
                matches!(
                    self.table.get(s).map(|(b, _)| b),
                    Some(Block::AndesiteTunnel | Block::BrassTunnel)
                )
            };
            if tunnel(new) && !tunnel(old) {
                // `onPlace`: its connections are looked at.
                self.dims[dim].tunnels_new.push(pos);
                // `BeltTunnelBlock.getStateForPlacement`: a tunnel just placed takes the shape
                // its surroundings give at once. A later state change of its own (the wrench's
                // window toggle sets `UPDATE_CLIENTS` only) runs no shape update at all, and
                // `updateShape` keeps a state whose window fits, so it is not recomputed.
                self.dims[dim].tunnel_fresh.push(pos);
            }
            if new_block == Some(Block::Millstone) {
                self.dims[dim].millstones.entry(pos).or_default();
            }
            if new_block == Some(Block::Basin) {
                self.dims[dim].basins.entry(pos).or_default();
            }
            if new_block == Some(Block::WaterWheel) && old_block != Some(Block::WaterWheel) {
                self.dims[dim]
                    .wheels
                    .entry(pos)
                    .or_insert_with(|| crate::block_entity::SmartBlockEntity::new(60));
                self.dims[dim].wheel_checks.push(pos);
            }
            if new_block == Some(Block::LargeWaterWheel)
                && old_block != Some(Block::LargeWaterWheel)
            {
                let d = &mut self.dims[dim];
                d.wheels
                    .entry(pos)
                    .or_insert_with(|| crate::block_entity::SmartBlockEntity::new(60));
                d.wheel_checks.push(pos);
                schedule_large_wheel(d, pos);
            }
            self.place(dim, pos, new, skip_shape_updates);
            if let Some(c) = self.engine_of(Some(new)) {
                self.dims[dim]
                    .engine_shafts
                    .push(crate::steam::shaft_pos(pos, c));
            }
            // `SteamEngineBlock.onPlace` powers the shaft it finds; one set after it stays plain.
            if new_block == Some(Block::Shaft) {
                self.dims[dim].engine_shafts.retain(|p| *p != pos);
            }
            if new_block == Some(Block::Belt) && old_block != new_block {
                self.belt_placed(dim, pos);
            }
        } else {
            if let Some(c) = self.engine_of(Some(old)) {
                self.engine_removed(dim, pos, c);
            }
            // What the block kept is gone already (`block_entity_removed`); what is left is
            // the position's own: its part, its state and its settings.
            let d = &mut self.dims[dim];
            d.kinetics.remove(pos);
            d.states.remove(&pos);
            if d.settings.remove(&pos).is_some() {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
            if let Some(list) = d.columns.get_mut(&(pos[0] >> 4, pos[2] >> 4)) {
                list.retain(|p| *p != pos);
            }
        }
        // `BeltBlock.onRemove` tests block identity, not whether the replacement is
        // kinetic. A pulley becomes a shaft and still removes its next belt segments.
        if let Some(seg) = self.table.belt_segment(old)
            && new_block != Some(Block::Belt)
        {
            self.belt_removed(dim, pos, seg, belt_rpm);
        }
    }

    /// The deployer at `pos`, if one stands there, is about to go: what is still in
    /// [`Dimension::removed_deployers`] of it at the next tick drops then.
    pub fn deployer_leaves(&mut self, dim: usize, pos: [i32; 3]) {
        if let Some((Block::Deployer, info)) =
            self.state_at(dim, pos).and_then(|s| self.table.get(s))
        {
            let facing = info.facing.unwrap_or(crate::kinetics::Dir::Down);
            self.dims[dim].deployers_left.push((pos, facing));
        }
    }

    /// `Clearable.tryClear` before `/setblock`, `/fill` and `/clone move` replace the block at
    /// `pos`: what its block entity holds is gone, and doesn't drop. What else the change takes
    /// down (a belt's items at its controller, a curve to another track) is not its own. Nor does
    /// it empty every block (`drops::outlives_clearing`): with `drops`, what stays in one then
    /// drops as it goes. A write that suppresses drops loses that too.
    pub fn clear_content(&mut self, dim: usize, pos: [i32; 3], drops: bool) {
        let block = self
            .state_at(dim, pos)
            .and_then(|s| self.table.get(s))
            .map(|(b, _)| b);
        let stays = drops && block.is_some_and(crate::drops::outlives_clearing);
        self.forget_slot_filter(dim, pos);
        let d = &mut self.dims[dim];
        if !drops {
            d.deployers_left.retain(|(at, _)| *at != pos);
        }
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        if stays {
            self.deployer_leaves(dim, pos);
            return;
        }
        if let Some(drain) = d.drains.get_mut(&pos) {
            drain.held = None;
        }
        if let Some(arm) = d.arms.arms.get_mut(&pos) {
            arm.held = None;
        }
        if let Some(ejector) = d.ejectors.get_mut(&pos) {
            ejector.flying.clear();
        }
        if !d.moved_away.contains_key(&pos) {
            if let Some(belt) = d.belts.get_mut(&pos) {
                belt.items = Default::default();
            }
            if let Some(staged) = d.belt_saved.get_mut(&pos) {
                staged.items = Default::default();
            }
        }
        if let Some(crafter) = d.crafters.get_mut(&pos) {
            crafter.grid.clear();
        }
        d.depot_incoming.remove(&pos);
        d.crafter_covers.remove(&pos);
        self.forget_filters(dim, pos);
        let station = crate::network::Place { dim, pos };
        self.railway.schedule_was_moved(station);
    }

    /// The filter of the one slot of the block at `pos` is gone, and doesn't drop.
    fn forget_slot_filter(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        d.chute_filters.remove(&pos);
        if d.plumbing.filters.remove(&pos).is_some() {
            d.plumbing.filter_changes.push(pos);
            d.fluid_transport
                .changed
                .push(crate::fluids::runtime::Change::Pipe(pos));
        }
    }

    /// Every filter of the block at `pos` is gone, and none drops.
    pub fn forget_filters(&mut self, dim: usize, pos: [i32; 3]) {
        self.forget_slot_filter(dim, pos);
        let d = &mut self.dims[dim];
        d.observer_filters.remove(&pos);
        if let Some(controls) = d.controls.get_mut(&pos) {
            controls.filter = None;
        }
        if let Some(roller) = d.rollers.get_mut(&pos) {
            roller.0 = None;
        }
        d.tunnel_filters.retain(|(p, _), _| *p != pos);
        d.detectors.clear_filter(pos);
    }

    /// A copy takes the place of the belt segment at `pos`, if one is there. What a belt held goes
    /// with its controller, also where the copy of another segment broke it first.
    pub fn belt_copied_over(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        if d.belt_copied_over.remove(&pos) {
            d.belt_drops.retain(|(controller, ..)| *controller != pos);
        } else if let Some(&controller) = d.belt_of.get(&pos) {
            d.belt_copied_over.insert(controller);
        }
    }

    /// The belts copied over since the last call have broken.
    pub fn settle_belt_copies(&mut self, dim: usize) {
        let d = &mut self.dims[dim];
        d.belt_copied_over.clear();
        d.belt_cuts_due.clear();
    }

    /// A write that suppresses drops clears the block entity at `pos`: `/clone move` does, and then
    /// a copy has what it held; `/fill … strict` does, and then none has. What of it drops,
    /// [`Self::settle_moves`] finds.
    pub fn moved_away(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        let items = d.belts.contains_key(&pos) || d.belt_saved.contains_key(&pos);
        *d.moved_away.entry(pos).or_default() |= items;
    }

    /// A structure clears the block at `pos` before it writes its own there. A belt and the curves
    /// of a track drop as if broken, whichever part goes first; other blocks are emptied.
    /// `BeltBlockEntity.clearContent` loses the belt's items where its controller is that part.
    pub fn structure_clears(&mut self, dim: usize, pos: [i32; 3]) {
        let state = self.state_at(dim, pos);
        let breaks = state.is_some_and(|s| self.table.belt_segment(s).is_some())
            || self.block_at(dim, pos) == Some(Block::Track);
        if !breaks {
            self.moved_away(dim, pos);
            self.clear_content(dim, pos, false);
        }
    }

    /// Data copied from the block entity at `source` came to the one at `pos`. A structure saved
    /// here and loaded here again is no copy of what it replaced.
    pub fn copy_came(&mut self, dim: usize, pos: [i32; 3], source: [i32; 3]) {
        let replaced = pos == source && self.dims[dim].moved_away.contains_key(&pos);
        if replaced && !self.copied.contains(&source) {
            return;
        }
        self.copies.insert((dim, pos), source);
        self.copied.insert(source);
    }

    /// The block at `pos` went, with the data copied to it.
    pub fn copy_gone(&mut self, dim: usize, pos: [i32; 3]) {
        self.copies.remove(&(dim, pos));
    }

    /// Whether the block at `pos` is the only copy of one moved away: when it goes, what that one
    /// held drops as its own ([`Self::settle_moves`]).
    pub fn is_moved_copy(&self, dim: usize, pos: [i32; 3]) -> bool {
        let Some(source) = self.copies.get(&(dim, pos)) else {
            return false;
        };
        self.dims.iter().any(|d| d.moved_away.contains_key(source))
            && self.copies.values().filter(|s| *s == source).count() == 1
    }

    /// Takes back the drops of belts and curves that are in a copy now, however many commands moved
    /// their parts since the last tick. Where the copy went again before its data was read, they
    /// drop. Where none was made, what the cleared block entity held itself is gone.
    pub fn settle_moves(&mut self) {
        let copies = std::mem::take(&mut self.copies);
        let copied = std::mem::take(&mut self.copied);
        let mut sources: HashMap<[i32; 3], Vec<(usize, [i32; 3])>> = HashMap::new();
        for (copy, source) in copies {
            sources.entry(source).or_default().push(copy);
        }
        for dim in 0..self.dims.len() {
            let away = std::mem::take(&mut self.dims[dim].moved_away);
            if away.is_empty() {
                continue;
            }
            self.dims[dim]
                .belt_drops
                .retain(|(controller, ..)| match away.get(controller) {
                    Some(_) if sources.contains_key(controller) => false,
                    Some(own) => !own || copied.contains(controller),
                    None => true,
                });
            let mut curves = std::mem::take(&mut self.dims[dim].track_curves.dropped);
            curves.retain(|c| {
                let copies = sources.get(&c.from).filter(|_| away.contains_key(&c.from));
                !copies.is_some_and(|all| all.iter().any(|at| self.curve_forms(*at, c)))
            });
            self.dims[dim].track_curves.dropped = curves;
        }
    }

    /// `TrackBlockEntity.validateConnections`: the copy of curve `c` whose first end is at `pos`
    /// holds if a track is where its other end goes.
    fn curve_forms(&self, (dim, pos): (usize, [i32; 3]), c: &crate::track_curves::Saved) -> bool {
        let other = std::array::from_fn(|i| pos[i].wrapping_add(c.to[i].wrapping_sub(c.from[i])));
        self.block_at(dim, other) == Some(Block::Track)
    }

    /// What the block entity of the block at `pos` kept goes with it (`BlockEntity.setRemoved`,
    /// `onRemove`, `destroy`): what it held drops, what it told others is undone. That follows the
    /// block's identity, not what replaces it: air, another mod's block and another of Create's
    /// blocks all end it, except one that keeps the same block entity ([`keeps_block_entity`]);
    /// a state change of the same block (a shaft turned, a funnel powered) keeps everything.
    /// `place` then makes a block entity of the new block afresh.
    ///
    /// What stays with the removal alone is the position's own: its kinetic part, its state, its
    /// settings (the powered shaft's steam output is set before the swap with a plain shaft) and
    /// its column. A block placed over another has them written by `place`.
    fn block_entity_removed(&mut self, dim: usize, pos: [i32; 3], old: u32, new: u32) {
        let Some((gone, facing)) = self.table.get(old).map(|(b, i)| (b, i.facing)) else {
            return;
        };
        let now = self.table.get(new).map(|(b, _)| b);
        if now.is_some_and(|b| keeps_block_entity(gone, b)) {
            return;
        }
        match gone {
            // `WaterWheelStructuralBlock.onRemove`: a cell that still holds its wheel takes the
            // wheel with it. One that does not just goes; the cells around it are told by their
            // own `updateShape`.
            Block::WaterWheelStructure => {
                if self.frame_still_valid(dim, pos, old)
                    && let Some(master) = self.wheel_master(dim, pos, old)
                {
                    self.dims[dim].broken_wheels.push(master);
                }
            }
            Block::FluidTank | Block::CreativeFluidTank => {
                self.dims[dim].boiler_checks.push(pos);
            }
            _ => {}
        }
        let d = &mut self.dims[dim];
        let column = (pos[0] >> 4, pos[2] >> 4);
        if gone == Block::PoweredShaft {
            d.shaft_engine.remove(&pos);
        }
        d.handles.remove(&pos);
        d.wheels.remove(&pos);
        d.millstones.remove(&pos);
        d.basins.remove(&pos);
        if d.backtanks.remove(&pos).is_some() {
            d.unsaved.push(column);
        }
        if d.gauges.remove(&pos).is_some() {
            d.kinetics.watch(pos, false);
        }
        if gone == Block::CrushingWheel {
            d.crusher_checks.push(pos);
            d.crushing_wheels.remove(&pos);
        }
        if is_fluid_block(gone) {
            d.fluid_transport
                .changed
                .push(crate::fluids::runtime::Change::Block(pos));
            for dir in crate::kinetics::Dir::ALL {
                let o = dir.offset();
                d.pipe_checks
                    .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
            }
            d.fluid_transport.remove(pos);
        }
        // A chute and a smart chute stay one family, as their filters do (`family` in
        // `apply_block_change`).
        if !matches!(now, Some(Block::Chute | Block::SmartChute)) {
            d.chutes.remove(&pos);
        }
        if gone == Block::SequencedGearshift {
            d.kinetics.remove_sequencer(pos);
        }
        if let Some((item, n)) = d.arms.removed(pos) {
            // `ArmBlockEntity.destroy`: its held stack drops.
            d.arm_drops.push((pos, item, n));
            d.unsaved.push(column);
        }
        if let Some(mut e) = d.ejectors.remove(&pos) {
            d.ejector_changes.push(pos);
            d.unsaved.push(column);
            // `destroy` -> `dropFlyingItems`.
            if let Some(f) = facing {
                for (at, v, fl) in e.drop_flying(pos, f) {
                    d.ejector_drops.push((at, v, fl.item, fl.count));
                }
            }
        }
        if d.links.links.contains_key(&pos) {
            let changed = d.links.remove(pos);
            d.link_changes.extend(changed);
            d.link_shown.push(pos);
            d.unsaved.push(column);
        }
        if d.basin_fluids.remove(&pos).is_some() {
            d.unsaved.push(column);
        }
        if d.chassis_range.remove(&pos).is_some() {
            d.unsaved.push(column);
        }
        // Its side filters go (a filter item drops, `FilteringBehaviour.destroy`).
        for side in crate::kinetics::Dir::ALL {
            if d.tunnel_filters.is_empty() {
                break;
            }
            if let Some(f) = d.tunnel_filters.remove(&(pos, side)) {
                d.unsaved.push(column);
                if f.is_filter_item() {
                    d.dropped_filters.push((pos, f));
                }
            }
        }
        if d.scroll_options.remove(&pos).is_some() {
            d.unsaved.push(column);
        }
        // What it held drops with its block entity's slot (`BrassTunnelBlockEntity.destroy`).
        d.brass.remove(&pos);
        if d.crafter_inputs.contains_key(&pos) {
            d.regroup_crafters(pos);
            match facing {
                Some(f) => crate::crafter_input::remove(&mut d.crafter_inputs, pos, f),
                None => {
                    d.crafter_inputs.remove(&pos);
                }
            }
            d.unsaved.push(column);
        }
        // `onRemove`: its slot cover drops.
        d.crafter_unpowered.remove(&pos);
        if d.crafter_covers.remove(&pos) {
            d.crafter_drops.push((
                pos,
                crate::crafter::Stack::plain("create:crafter_slot_cover", 1),
            ));
            d.unsaved.push(column);
        }
        if let Some(c) = d.crafters.remove(&pos) {
            d.crafting.retain(|p| *p != pos);
            d.crafter_removed.push(pos);
            // Its work was saved with its block: the column is saved again without it, so a
            // crafter placed here later starts empty.
            d.unsaved.push(column);
            d.crafter_drops
                .extend(c.grid.into_iter().map(|(_, stack)| (pos, stack)));
            // `onRemove` → `ejectWholeGrid`: the chain as it stood, this crafter still in it. Its
            // own slot drops with its block entity.
            let thrown = d.crafter_ejected.remove(&pos) && !d.crafter_joined;
            let left = d.crafter_left.remove(&pos);
            let moved = d.moved_away.contains_key(&pos);
            if !(thrown || left && moved) {
                let info = self.table.get(old).map(|(_, i)| i);
                let was = info.and_then(|i| Some((i.facing?, i.pointing?)));
                let chain = self.crafter_chain(dim, pos, was, None);
                self.cut_chain(dim, &chain, was, true);
                if moved {
                    let others = chain.into_iter().filter(|p| *p != pos);
                    self.dims[dim].crafter_left.extend(others);
                } else {
                    self.throw_out(dim, chain.into_iter().filter(|p| *p != pos), true);
                }
            }
        }
        let d = &mut self.dims[dim];
        if let Some(dp) = d.deployers.remove(&pos) {
            d.deployer_changes.push(pos);
            d.unsaved.push(column);
            // `DeployerFakePlayer.remove` (`discardPlayer`): its cracks go.
            if let Some((at, _)) = dp.breaking {
                d.deployer_cracks.push((pos, at));
            }
            // `DeployerBlockEntity.discardPlayer`: its fake player's stacks drop where it
            // stands, with their components and wear.
            d.removed_deployers.insert(pos, dp);
        }
        if d.burners.remove(&pos).is_some() {
            d.burning.retain(|p| *p != pos);
            d.unsaved.push(column);
        }
        if let Some((c, _)) = d.crushers.remove(&pos) {
            d.running_crushers.retain(|p| *p != pos);
            d.unsaved.push(column);
            d.removed_inventories
                .insert(pos, crate::processing::inventory_slots(c.slots, c.applied));
        }
        if d.fans.remove(&pos).is_some() {
            d.running_fans.remove(&pos);
        }
        d.nozzles.remove(&pos);
        if let Some(m) = d.pistons.remove(&pos) {
            d.anchor_removed(pos, Structure::Piston(m));
        }
        // Its column may have come in and its block not been told of yet.
        let waited = d.windmill_saved.remove(&pos);
        if let Some(w) = d.windmills.remove(&pos).or(waited) {
            d.anchor_removed(pos, Structure::Bearing(facing, w));
            d.windmill_changes.push(pos);
            d.unsaved.push(column);
        }
        if d.depots.remove(&pos).is_some() {
            d.sliding.retain(|p| *p != pos);
            d.depot_changes.push(pos);
        }
        for i in d.depot_incoming.remove(&pos).unwrap_or_default() {
            d.depot_drops.push((pos, i.item, i.count));
        }
    }

    /// `CuckooClockBlockEntity.tick` on the server at `hours:minutes` of a natural dimension:
    /// turning clocks with nothing running start what is due, running ones go on. Each start
    /// (to tell the clients) and each surprise going off. Nothing is looked at without turning
    /// clocks, nor outside the two times unless one runs.
    pub fn tick_cuckoos(
        &mut self,
        dim: usize,
        hours: i32,
        minutes: i32,
    ) -> Vec<([i32; 3], crate::cuckoo::Animation, bool)> {
        use crate::cuckoo;
        let table = &self.table;
        let d = &mut self.dims[dim];
        if d.cuckoo_turning.is_empty() && d.cuckoos.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if cuckoo::due(hours, minutes, false).is_some() {
            // Gone, broken or replaced clocks leave the list here.
            d.cuckoo_turning.retain(|p| {
                d.states
                    .get(p)
                    .and_then(|&s| table.get(s))
                    .is_some_and(|(b, _)| {
                        matches!(b, Block::CuckooClock | Block::MysteriousCuckooClock)
                    })
            });
            for &pos in &d.cuckoo_turning {
                if d.cuckoos.contains_key(&pos) {
                    continue;
                }
                let mysterious = d
                    .states
                    .get(&pos)
                    .and_then(|&s| table.get(s))
                    .is_some_and(|(b, _)| b == Block::MysteriousCuckooClock);
                if let Some(a) = cuckoo::due(hours, minutes, mysterious) {
                    d.cuckoos.insert(pos, (a, 0));
                    out.push((pos, a, false));
                }
            }
        }
        // Started this tick, they run from the next (`startAnimation` is in the else's
        // sibling branch).
        let started: Vec<[i32; 3]> = out.iter().map(|o| o.0).collect();
        let turning = &d.cuckoo_turning;
        let states = &d.states;
        d.cuckoos.retain(|pos, (kind, progress)| {
            let clock = states
                .get(pos)
                .and_then(|&s| table.get(s))
                .is_some_and(|(b, _)| {
                    matches!(b, Block::CuckooClock | Block::MysteriousCuckooClock)
                });
            if !clock {
                return false;
            }
            if started.contains(pos) {
                return true;
            }
            // `getSpeed() == 0` returns before the animation goes on; a clock that stopped is
            // left as it is until it turns again.
            if !turning.contains(pos) {
                return true;
            }
            let (running, boom) = cuckoo::step(*kind, progress);
            if boom {
                out.push((*pos, *kind, true));
            }
            running
        });
        out
    }

    /// `SmartBlockEntity.tick` of the basin at `pos` at its turn: whether its `lazyTick` runs.
    pub fn tick_basin_lazy(&mut self, dim: usize, pos: [i32; 3]) -> bool {
        self.dims[dim]
            .basins
            .get_mut(&pos)
            .is_some_and(|be| be.tick())
    }

    /// Makes sure level `dim` has its state (a mod dimension opening).
    pub fn ensure_dimension(&mut self, dim: usize) {
        while self.dims.len() <= dim {
            let mut d = Dimension::default();
            d.configure(&self.config);
            self.dims.push(d);
        }
    }

    /// One block the world keeps came into a loaded level (its block entity loaded), as
    /// `section_loaded` finds them in a section.
    pub fn block_loaded(&mut self, dim: usize, pos: [i32; 3], state: u32) {
        if self.table.has_block_entity(state) {
            let view = entity_view(self.table.get(state).unwrap().0);
            self.dims[dim].block_entities.register(pos, view);
        }
        if self.table.is_kinetic(state) {
            let before = self.dims[dim].boiler_checks.len();
            self.place(dim, pos, state, false);
            // A loaded tank, engine or whistle isn't placed: its boiler isn't evaluated.
            let d = &mut self.dims[dim];
            let loaded: Vec<[i32; 3]> = d.boiler_checks.drain(before..).collect();
            d.boiler_load_checks.extend(loaded);
        }
    }

    /// The kinetic part of another mod's block at `pos` (`create::api::kinetics::register_part`):
    /// placed, changed while it runs (`Kinetics::change_addon_part`), or gone with `None`. It
    /// leaves the level with its column. `None` is only for a position another mod's block
    /// held, which the caller knows: it also clears what a part the solve already broke left
    /// listed.
    ///
    /// The block's state changed, so Create's chain drives beside it are told
    /// (`Level.setBlock` → `updateNeighbourShapes` → `ChainDriveBlock.updateShape`): they take an
    /// addon chain drive into their chain as they would a `ChainDriveBlock` subclass, and end a
    /// chain toward one that isn't. [`Self::set_addon_part_quietly`] is for the changes that
    /// tell no one.
    pub fn set_addon_part(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        part: Option<crate::kinetics::Part>,
    ) {
        let mut shapes = std::mem::take(&mut self.dims[dim].chain_shapes);
        shapes.changed(pos, |at| self.creates_chain_drive(dim, at));
        self.dims[dim].chain_shapes = shapes;
        self.set_addon_part_quietly(dim, pos, part);
    }

    /// [`Self::set_addon_part`] without telling Create's chain drives beside it: a part whose
    /// block entity loaded with its chunk (Java shapes nothing on a load, so a chain is as it was
    /// saved), or a change written with `UPDATE_KNOWN_SHAPE` (as a contraption takes blocks
    /// from the level), which skips `updateNeighbourShapes`.
    pub fn set_addon_part_quietly(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        part: Option<crate::kinetics::Part>,
    ) {
        let d = &mut self.dims[dim];
        let column = (pos[0] >> 4, pos[2] >> 4);
        match part {
            Some(part) => {
                let list = d.columns.entry(column).or_default();
                if !list.contains(&pos) {
                    list.push(pos);
                }
                if d.block_entities.registration_order(pos).is_none() {
                    d.block_entities.register(pos, None);
                }
                d.kinetics.change_addon_part(pos, part);
                let told = d.kinetics.take_addon_generated();
                d.generator_changes.extend(told);
            }
            None => {
                d.kinetics.gone_unread(pos);
                d.kinetics.remove(pos);
                d.block_entities.remove(pos);
                d.moved.remove(&pos);
                if let Some(list) = d.columns.get_mut(&column) {
                    list.retain(|p| *p != pos);
                }
            }
        }
    }

    /// One section of a column that joined the level: `base` is its lowest corner, `states` its
    /// 4,096 states in vanilla's index order (`y << 8 | z << 4 | x`).
    pub fn section_loaded(&mut self, dim: usize, base: [i32; 3], states: &[u32; 4096]) {
        for (i, &s) in states.iter().enumerate() {
            if self.table.is_kinetic(s) || self.table.has_block_entity(s) {
                let pos = [
                    base[0] + (i & 15) as i32,
                    base[1] + (i >> 8) as i32,
                    base[2] + ((i >> 4) & 15) as i32,
                ];
                self.block_loaded(dim, pos, s);
            }
        }
    }

    /// A column loaded: kinetic positions in it answer `Level.isLoaded` (`validateKinetics`).
    pub fn column_loaded(&mut self, dim: usize, cx: i32, cz: i32) {
        let d = &mut self.dims[dim];
        d.kinetics.column_loaded(cx, cz);
        d.belts_came = true;
        d.chains_came = true;
    }

    /// A column left the level: invalidate entities without detaching their networks.
    pub fn column_unloaded(&mut self, dim: usize, cx: i32, cz: i32) {
        let d = &mut self.dims[dim];
        d.kinetics.column_unloaded(cx, cz);
        d.lifts.column_unloaded(cx, cz);
        d.displays.column_unloaded(cx, cz);
        d.levers.column_unloaded(cx, cz);
        d.detectors.column_unloaded(cx, cz);
        if !d.analog_levels.is_empty() {
            d.analog_levels
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        }
        // `LinkBehaviour.unload`: links (including addon participants absent from `d.columns`)
        // leave their networks on chunk unload and notify surviving receivers in other chunks.
        if !d.link_saved.is_empty() {
            d.link_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        }
        if !d.links.links.is_empty() {
            let gone: Vec<[i32; 3]> = d
                .links
                .links
                .keys()
                .filter(|p| (p[0] >> 4, p[2] >> 4) == (cx, cz))
                .copied()
                .collect();
            for p in gone {
                let changed = d.links.remove(p);
                d.link_changes.extend(changed);
            }
        }
        if !d.link_checks.is_empty() {
            d.link_checks.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        }
        if !d.link_changes.is_empty() {
            d.link_changes
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        }
        if !d.link_shown.is_empty() {
            d.link_shown.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        }
        // Addon hinges are not in `columns`.
        d.windmills
            .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        // Other mods' air sources are not in `columns`: theirs go here; the glue asks their
        // block entities again when the column loads.
        if !d.addon_fans.is_empty() {
            let gone: Vec<[i32; 3]> = d
                .addon_fans
                .iter()
                .filter(|p| (p[0] >> 4, p[2] >> 4) == (cx, cz))
                .copied()
                .collect();
            for p in gone {
                d.addon_fans.remove(&p);
                d.fans.remove(&p);
                d.running_fans.remove(&p);
            }
        }
        if let Some(list) = d.columns.remove(&(cx, cz)) {
            for pos in list {
                d.kinetics.unload(pos);
                d.states.remove(&pos);
                d.handles.remove(&pos);
            }
            d.wheels.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crushing_wheels
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.millstones
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.basins.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.backtanks
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.backtank_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.depots.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.depot_incoming
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.presses.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.press_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.gauges.retain(|p, _| {
                let keep = (p[0] >> 4, p[2] >> 4) != (cx, cz);
                if !keep {
                    d.kinetics.watch(*p, false);
                }
                keep
            });
            d.fans.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.nozzles.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crushers.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.burners.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.mixers.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.mixer_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.basin_contents
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.chutes.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.saws.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.spouts.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.drains.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.funnels.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.funnel_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.funnel_inv_pending
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.arms.column_unloaded(cx, cz);
            d.ejectors.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.chute_pulls.column_unloaded(cx, cz);
            d.chute_filters
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.filter_amounts
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            let out = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) != (cx, cz);
            d.psis.retain(|p, _| out(p));
            d.psi_running.retain(out);
            d.controls.retain(|p, _| out(p));
            d.rollers.retain(|p, _| out(p));
            d.observer_filters.retain(|p, _| out(p));
            d.vaults.column_unloaded(cx, cz);
            d.breaker_cracks.extend(
                d.drills
                    .iter()
                    .filter(|(p, _)| !out(p))
                    .filter_map(|(p, b)| b.cracks_at().map(|at| (*p, at))),
            );
            d.drills.retain(|p, _| out(p));
            d.fluid_transport
                .pipes
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.fluid_transport
                .pumps
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.kinetics
                .retain_sequencers(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            // A gearshift's pending block tick stays: it is scheduled tick data, saved with the
            // chunk (`LevelChunkTicks`) and run again after it loads, though its block entity's
            // running state is read back with the chunk.
            // FluidTransportBehaviour.read restores pressure. Unloading a column
            // does not call FluidPropagator.propagateChangedPipe on surviving pipes.
            d.plumbing.column_unloaded(cx, cz);
            d.burning.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.burner_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.diodes.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.diode_running
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.diode_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.diode_checks
                .retain(|p| (p.0[0] >> 4, p.0[2] >> 4) != (cx, cz));
            d.diode_ticks
                .retain(|p| (p.0[0] >> 4, p.0[2] >> 4) != (cx, cz));
            d.lamp_checks.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.lamp_ticks
                .retain(|p| (p.0[0] >> 4, p.0[2] >> 4) != (cx, cz));
            d.deployers
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            let removed = &mut d.crafter_removed;
            d.crafters.retain(|p, _| {
                let keep = (p[0] >> 4, p[2] >> 4) != (cx, cz);
                if !keep {
                    removed.push(*p);
                }
                keep
            });
            d.crafter_inputs
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crafter_covers
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crafter_unpowered
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crafter_power_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.deployer_power_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crafting.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crafter_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.bearing_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.pistons.retain(|p, _| out(p));
            d.piston_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.piston_changes
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.turned_structures
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.brass_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.chute_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.deployer_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.tunnel_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.tunnels_new.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.tunnel_fresh
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.tunnel_survive
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.brass.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.brass_initialize
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.basin_fluids
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.chassis_range
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.scroll_options
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.running_crushers
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.crusher_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.running_fans
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.tanks.unload_column(cx, cz);
            d.tank_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.creative_tanks.unload_column(cx, cz);
            d.creative_tank_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            // A boiler's block entity keeps its data while its column is unloaded
            // (`FluidTankBlockEntity.write`/`read`): its controller reads it back when it loads.
            d.boiler_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            let gone: Vec<([i32; 3], _)> = d
                .boilers
                .iter()
                .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
                .map(|(p, b)| (*p, b.data.saved()))
                .collect();
            for (p, saved) in gone {
                d.boilers.remove(&p);
                d.boiler_saved.insert(p, saved);
            }
            d.boiler_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.boiler_load_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.boiler_heat_checks
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.engine_shafts
                .retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.shaft_engine
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.belt_saved
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.belt_waiting
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.belt_cuts
                .retain(|(cut, _)| (cut[0] >> 4, cut[2] >> 4) != (cx, cz));
            d.belt_stale
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.belt_written
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.belt_awaited
                .retain(|(_, c)| (c[0] >> 4, c[2] >> 4) != (cx, cz));
            d.belt_hidden
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            d.belt_landed
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
            // A belt reaching into the column stops being whole until it is back. Its
            // controller's block entity keeps the inventory while its own column stays loaded
            // (`BeltBlockEntity.write`/`read`), so that waits in `belt_saved` for the chain.
            let gone: Vec<[i32; 3]> = d
                .belt_of
                .iter()
                .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
                .map(|(_, c)| *c)
                .collect();
            for c in gone {
                if let Some(b) = d.belts.remove(&c) {
                    let length = b.chain.len() as i32;
                    for (index, p) in b.chain.iter().enumerate() {
                        if d.belt_of.get(p) != Some(&c) {
                            continue;
                        }
                        d.belt_of.remove(p);
                        if (p[0] >> 4, p[2] >> 4) != (cx, cz) {
                            d.belt_waiting.insert(*p, ());
                            d.belt_stale.entry(*p).or_insert(crate::belt::SavedSegment {
                                controller: c,
                                index: index as i32,
                                length,
                            });
                        }
                    }
                    if (c[0] >> 4, c[2] >> 4) != (cx, cz) {
                        d.belt_due.insert(c);
                        d.belt_saved_changes.insert(c);
                        d.belt_saved.insert(
                            c,
                            StagedBelt {
                                items: b.items,
                                length: Some(b.chain.len() as i32),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            let (stale, waiting) = (&d.belt_stale, &mut d.belt_waiting);
            d.belt_of.retain(|p, c| {
                if (p[0] >> 4, p[2] >> 4) == (cx, cz) {
                    return false;
                }
                let stays = (c[0] >> 4, c[2] >> 4) != (cx, cz);
                if !stays && stale.contains_key(p) {
                    waiting.insert(*p, ());
                }
                stays
            });
            d.sliding.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        }
        d.block_entities.unload(cx, cz);
        d.moved.retain(|p| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        // Each block entity's settings are the entity's own fields, which Create writes with
        // its data and reads back with it (`KineticBlockEntity.write`/`read`): a motor's speed,
        // a wheel's flow score, a powered shaft's engine, a crank's use. Nothing of them is
        // kept for an unloaded column; the glue restores them from that saved data when the
        // column loads again.
        d.settings.retain(|p, _| (p[0] >> 4, p[2] >> 4) != (cx, cz));
        // Scheduled block ticks stay: the game saves them with the chunk and runs them after
        // it loads again (`LevelChunkTicks`), as the port's pending lists do.
    }

    /// Another mod's air source at `pos` as its callback answers now: blowing from `facing` at
    /// signed `speed` ([`crate::fan::signed_speed`]) as far as `reach` says; off with a speed of
    /// 0 (it keeps its place and facing, holds a nozzle, blows nothing, and takes one final turn
    /// to clear its current); or no longer (`None`: no source, holding no nozzle either). A
    /// changed answer has its current looked at again at its next turn. Nothing for a block the
    /// world keeps as one of Create's (an encased fan, or a block acting as one), whose place is
    /// taken out of [`Self::addon_fans`] first so its own speed changes always reach it.
    pub fn set_addon_air_source(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        source: Option<(crate::kinetics::Dir, f32, Option<f32>)>,
    ) {
        let table = &self.table;
        let d = &mut self.dims[dim];
        let was_addon = d.addon_fans.remove(&pos);
        if d.states.contains_key(&pos) {
            return;
        }
        let previous_facing = if was_addon {
            d.fans.get(&pos).and_then(|f| f.facing)
        } else {
            None
        };
        let queue_nozzle = |d: &mut Dimension, facing: crate::kinetics::Dir| {
            let o = facing.offset();
            let nozzle = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            if d.states
                .get(&nozzle)
                .and_then(|&s| table.get(s))
                .is_some_and(|(b, _)| b == Block::Nozzle)
                && !d.nozzle_checks.contains(&nozzle)
            {
                d.nozzle_checks.push(nozzle);
            }
        };
        match source {
            Some((facing, speed, reach)) => {
                let fan = d.fans.entry(pos).or_default();
                if fan.facing != Some(facing) || fan.speed != speed || fan.max_distance != reach {
                    fan.facing = Some(facing);
                    fan.speed = speed;
                    fan.max_distance = reach;
                    fan.rebuild = true;
                    fan.changed = true;
                }
                if speed != 0.0 {
                    d.running_fans.insert(pos);
                } else {
                    d.running_fans.remove(&pos);
                }
                d.addon_fans.insert(pos);
                if previous_facing != Some(facing) {
                    if let Some(old) = previous_facing {
                        queue_nozzle(d, old);
                    }
                    queue_nozzle(d, facing);
                }
            }
            None => {
                if was_addon {
                    d.running_fans.remove(&pos);
                    let facing = d.fans.remove(&pos).and_then(|f| f.facing);
                    if let Some(facing) = facing {
                        queue_nozzle(d, facing);
                    }
                }
            }
        }
    }

    /// The air sources of other mods in `dim` whose turn it is this tick (`fan_turn`), in order
    /// of position, each with whether its current is due to be looked at again.
    pub fn addon_fan_turns(&mut self, dim: usize) -> Vec<([i32; 3], bool)> {
        let d = &mut self.dims[dim];
        if d.addon_fans.is_empty() {
            return Vec::new();
        }
        let mut positions: Vec<[i32; 3]> = d.addon_fans.iter().copied().collect();
        positions.sort_unstable();
        let mut turns = Vec::new();
        for p in positions {
            if d.fan_turn(p) {
                turns.push((p, d.fans.get(&p).is_some_and(|f| f.rebuild)));
            }
        }
        turns
    }

    /// A block entity setting that changes a part (a motor's speed), then re-places the block.
    pub fn set_settings(&mut self, dim: usize, pos: [i32; 3], state: u32, settings: Settings) {
        self.dims[dim].settings.insert(pos, settings);
        self.dims[dim].generator_changes.push(pos);
        if !self.table.is_kinetic(state) {
            return;
        }
        let d = &mut self.dims[dim];
        if d.states.get(&pos) == Some(&state)
            && let Some((block, info)) = self.table.get(state)
            && update_parts_in_place(
                &mut d.kinetics,
                block,
                info,
                pos,
                &settings,
                &d.config.stress,
            )
        {
            return;
        }
        self.place(dim, pos, state, false);
    }

    /// One level tick: kinetic block entities, then the states sequenced gearshifts set, for
    /// the host to show (`take_sequencer_writes`).
    pub fn tick(
        &mut self,
        dim: usize,
        events: &mut Vec<Event>,
    ) -> (SolveStats, Vec<([i32; 3], u8)>) {
        self.begin_block_entities(dim);
        let stats = self.solve(dim, events);
        let d = &mut self.dims[dim];
        // Other mods' generators whose change waited for the solve tell their clients too.
        let told = d.kinetics.take_addon_generated();
        d.generator_changes.extend(told);
        d.entities_ticking = false;
        d.cranks_ticking = false;
        (stats, self.take_sequencer_writes(dim))
    }

    /// The level's block entities begin to tick, once a tick, before the first base tick (the
    /// level's walk, [`CreateWorld::block_entity_ticks`], or else the solve): the block-tick phase
    /// is over, so a block change from here on schedules the sequenced gearshift's next tick
    /// (`LevelTicks.tick` clears the ticks it ran and the set `willTickThisTick` reads before
    /// block entities tick); the speed changes of the block-tick phase (a re-attach, a crank's
    /// turn) run their `onSpeedChanged`; the kinetic clock moves on; and the cranks being
    /// turned tick among the block entities.
    fn begin_block_entities(&mut self, dim: usize) {
        if self.dims[dim].entities_ticking {
            return;
        }
        self.dims[dim].block_ticks.phase_ended();
        self.flush_kinetic_callbacks(dim);
        let d = &mut self.dims[dim];
        d.entities_ticking = true;
        d.kinetics.advance();
        d.kinetics.migrate_saves_without_kinetic_state();
        d.cranks_ticking = std::mem::take(&mut d.cranks_due);
    }

    /// A kinetic block entity's tick at its turn in the level's walk: `KineticBlockEntity.tick`,
    /// then the subclass ticks the engine owns. A water wheel whose lazy tick came
    /// (`SmartBlockEntity.tick`, after `initialize`) stops there for the host to look at its
    /// flow: true, and [`CreateWorld::finish_kinetic_turn`] goes on.
    fn kinetic_turn(&mut self, dim: usize, pos: [i32; 3], block: Option<Block>) -> bool {
        let d = &mut self.dims[dim];
        // `BasinOperatingBlockEntity.tick` returns before its `super.tick()` in the tick it
        // hears its basin went.
        if matches!(block, Some(Block::MechanicalPress | Block::MechanicalMixer))
            && d.operator_mut(pos).is_some_and(|o| o.removed)
        {
            d.kinetics.skip_registered_base(pos);
            return false;
        }
        // `CrushingWheelBlockEntity.lazyTick`: `fixControllers`, at [`EntityTurn::Wheels`].
        if d.crushing_wheels.get_mut(&pos).is_some_and(|be| be.tick()) {
            d.crusher_checks.push(pos);
        }
        let began = d.kinetics.begin_registered_base(pos);
        // `WaterWheelBlockEntity.lazyTick`: once in `initialize`, then every 61 ticks.
        if d.wheels.get_mut(&pos).is_some_and(|be| be.tick()) {
            return true;
        }
        if began {
            self.finish_kinetic_turn(dim, pos);
        }
        false
    }

    /// The rest of a kinetic block entity's turn after `SmartBlockEntity.tick`'s lazy tick.
    fn finish_kinetic_turn(&mut self, dim: usize, pos: [i32; 3]) {
        let table = &self.table;
        let d = &mut self.dims[dim];
        d.kinetics.finish_registered_base();
        let cranks = d.cranks_ticking;
        let Dimension {
            kinetics,
            settings,
            generator_changes,
            states: block_states,
            handles,
            handle_changes,
            ..
        } = d;
        engine_subclass_tick(
            kinetics,
            pos,
            cranks.then_some(&mut HandleTick {
                stress: &self.config.stress,
                table,
                block_states,
                settings,
                generator_changes,
                handles,
                changes: handle_changes,
            }),
        );
    }

    /// Re-solves what changed in a dimension: nothing at all when nothing did.
    #[inline]
    fn solve(&mut self, dim: usize, events: &mut Vec<Event>) -> SolveStats {
        let d = &mut self.dims[dim];
        let from = events.len();
        let cranks = d.cranks_ticking;
        // A subclass tick that has work to do runs the walk even when the network is at rest:
        // a running instruction (`SequencedGearshiftBlockEntity.tick`) or a crank still turning
        // (`HandCrankBlockEntity.tick`).
        let ticking = (cranks
            && d.handles
                .values()
                .any(|h| h.saved.in_use > 0 || h.cooldown > 0))
            || d.kinetics.sequencers_tick();
        let stats = {
            let table = &self.table;
            let Dimension {
                kinetics,
                settings,
                generator_changes,
                states: block_states,
                handles,
                handle_changes,
                ..
            } = d;
            kinetics.solve_with(events, ticking, |k, pos, _| {
                engine_subclass_tick(
                    k,
                    pos,
                    cranks.then_some(&mut HandleTick {
                        stress: &self.config.stress,
                        table,
                        block_states,
                        settings,
                        generator_changes,
                        handles,
                        changes: handle_changes,
                    }),
                );
            })
        };
        self.flush_kinetic_callbacks(dim);
        let d = &mut self.dims[dim];
        for e in &events[from..] {
            if let Event::Speed { pos, .. } = *e
                && let Some(b) = d.states.get(&pos).and_then(|&s| self.table.get(s))
                && b.0 == Block::ElevatorPulley
            {
                d.lifts.speed_changed(pos, b.0);
            }
            if let Event::Speed { pos, speed, .. } = *e
                && d.states
                    .get(&pos)
                    .and_then(|&s| self.table.get(s))
                    .is_some_and(|(b, _)| {
                        matches!(b, Block::CuckooClock | Block::MysteriousCuckooClock)
                    })
            {
                d.cuckoo_turning.retain(|p| *p != pos);
                if speed != 0.0 {
                    d.cuckoo_turning.push(pos);
                }
            }
            // Hoses move when their speed changes.
            if let Event::Speed { pos, speed, .. } = *e
                && d.plumbing.hoses.contains_key(&pos)
            {
                d.plumbing.hose_speeds.push((pos, speed));
            }
        }
        // Gauges read their network after each solve of it (`onSpeedChanged`,
        // `updateFromNetwork`): a network's stress can change while their speed does not. Only
        // those in a solved network are looked at.
        let mut touched = std::mem::take(&mut d.gauges_touched);
        d.kinetics.take_touched(&mut touched);
        for pos in touched.drain(..) {
            if let Some(g) = d.gauges.get_mut(&pos)
                && let Some((speed, stress, capacity, over)) = d.kinetics.network(pos)
                && g.update(speed, stress, capacity, over, &self.config)
            {
                d.gauge_changes.push(pos);
            }
        }
        d.gauges_touched = touched;
        stats
    }

    /// Gauges whose needle clients must see again.
    pub fn take_gauge_changes(&mut self, dim: usize) -> Vec<[i32; 3]> {
        std::mem::take(&mut self.dims[dim].gauge_changes)
    }

    /// `KineticBlockEntity.read` of the part at `pos` (`Kinetics::restore_state`). An
    /// encased fan read turning ticks from its first tick on (`EncasedFanBlockEntity.tick` reads
    /// the loaded `getSpeed`), with no speed change to wait for.
    pub fn restore_kinetic_state(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        mut saved: crate::kinetics::SavedKineticState,
    ) -> bool {
        let d = &mut self.dims[dim];
        // One that turns by itself turns at what it says now, whatever it was saved at, and has
        // left the network it was saved in as Create's.
        if let Some(rpm) = d.settings.get(&pos).and_then(|s| s.own_speed) {
            saved.speed = rpm;
            if saved.source.take().is_some() {
                saved.network = None;
            }
        }
        if !d.kinetics.restore_state(pos, saved) {
            return false;
        }
        if let Some(speed) = d.kinetics.speed(pos)
            && speed != 0.0
            && !d.addon_fans.contains(&pos)
            && let Some(fan) = d.fans.get_mut(&pos)
        {
            fan.speed = speed;
            d.running_fans.insert(pos);
        }
        true
    }

    /// A player scrolls on the creative motor at `pos`: its speed moves by one per step, between
    /// -256 and 256, never 0 (Create 5's scroll value; Create 6 sets it on a value board).
    /// Returns the new speed, or None when there is no motor there.
    pub fn scroll_motor(&mut self, dim: usize, pos: [i32; 3], steps: i32) -> Option<f32> {
        if steps == 0 {
            return None;
        }
        let mut new = self.motor_setting(dim, pos)? as i32;
        for _ in 0..steps.unsigned_abs().min(512) {
            new += steps.signum();
            if new == 0 {
                new += steps.signum();
            }
        }
        self.set_motor(dim, pos, new.clamp(-256, 256) as f32)
    }

    /// The creative motor or rotation speed controller at `pos`'s speed setting, None when there
    /// is neither there.
    pub fn motor_setting(&self, dim: usize, pos: [i32; 3]) -> Option<f32> {
        let state = *self.dims[dim].states.get(&pos)?;
        let (block, _) = self.table.get(state)?;
        has_speed_setting(block).then(|| {
            self.dims[dim]
                .settings
                .get(&pos)
                .copied()
                .unwrap_or_default()
                .motor_rpm
        })
    }

    /// A player picks `s` on the value board of a creative motor or a rotation speed controller
    /// (`KineticScrollValueBehaviour`, which goes to 256 on the one and to `maxRotationSpeed` on the
    /// other). Returns the new speed, or None when there is neither there.
    pub fn board_motor(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        s: crate::board::Settings,
    ) -> Option<f32> {
        self.motor_setting(dim, pos)?;
        let most = match self.block_at(dim, pos) {
            Some(Block::RotationSpeedController) => self.dims[dim].kinetics.max_speed() as i32,
            _ => 256,
        };
        self.set_motor(dim, pos, crate::board::kinetic_value(s, most) as f32)
    }

    fn set_motor(&mut self, dim: usize, pos: [i32; 3], rpm: f32) -> Option<f32> {
        let state = *self.dims[dim].states.get(&pos)?;
        let d = &mut self.dims[dim];
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        // ScrollValueBehaviour only invokes its callback when the value changes.
        if old.motor_rpm == rpm {
            return Some(rpm);
        }
        self.set_settings(
            dim,
            pos,
            state,
            Settings {
                motor_rpm: rpm,
                ..old
            },
        );
        Some(rpm)
    }

    /// The settings of a column's blocks, to save with it: `(position, motor speed)`.
    pub fn column_settings(&self, dim: usize, cx: i32, cz: i32) -> Vec<([i32; 3], i32)> {
        let mut out: Vec<([i32; 3], i32)> = self.dims[dim]
            .settings
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .filter(|(p, _)| {
                self.dims[dim]
                    .states
                    .get(*p)
                    .and_then(|s| self.table.get(*s))
                    .is_some_and(|(b, _)| has_speed_setting(b))
            })
            .map(|(p, s)| (*p, s.motor_rpm as i32))
            .collect();
        out.sort();
        out
    }

    /// A player turns the hand crank at `pos` (`HandCrankBlockEntity.turn`): it generates for
    /// the next 10 ticks, backwards when `back` (sneaking). False when there is no crank there.
    pub fn turn_crank(&mut self, dim: usize, pos: [i32; 3], back: bool) -> bool {
        let Some(&state) = self.dims[dim].states.get(&pos) else {
            return false;
        };
        if self.table.get(state).map(|(b, _)| b) != Some(Block::HandCrank) {
            return false;
        }
        let d = &mut self.dims[dim];
        let handle = d.handles.entry(pos).or_default();
        handle.saved.in_use = 10;
        handle.saved.backwards = back;
        d.handle_changes.insert(pos);
        let crank = if back { -1 } else { 1 };
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        if old.crank != crank {
            self.set_settings(dim, pos, state, Settings { crank, ..old });
        }
        true
    }

    /// `ValueSettingsBehaviour.isActive`: evaluate the behaviour's `onlyActiveWhen`
    /// supplier against current block-entity state, independently of its hit transform.
    pub fn value_box_active(&self, dim: usize, pos: [i32; 3]) -> bool {
        let d = &self.dims[dim];
        let Some((block, info)) = d.states.get(&pos).and_then(|s| self.table.get(*s)) else {
            return true;
        };
        match crate::board::Activity::of(block) {
            crate::board::Activity::Always => true,
            crate::board::Activity::IdleValve => {
                d.handles.get(&pos).is_none_or(|h| h.saved.in_use == 0)
            }
            crate::board::Activity::UndrivenSteamShaft => {
                let Some(connected) = engine_facing(info) else {
                    return true;
                };
                let shaft = crate::steam::shaft_pos(pos, connected);
                let available = self.block_at(dim, shaft) == Some(Block::PoweredShaft)
                    && d.shaft_engine.get(&shaft).is_none_or(|e| *e == pos);
                !available || !d.kinetics.driven_elsewhere(shaft)
            }
            crate::board::Activity::DistributingTunnel => match (info.axis, info.tunnel) {
                (Some(axis), Some(shape)) => crate::tunnel::distributes(axis, shape, |side| {
                    let o = side.offset();
                    matches!(
                        self.block_at(dim, [pos[0] + o[0], pos[1], pos[2] + o[2]]),
                        Some(Block::AndesiteTunnel | Block::BrassTunnel)
                    )
                }),
                _ => false,
            },
            crate::board::Activity::BrassFilter => {
                matches!(block, Block::BrassFunnel | Block::BrassBeltFunnel)
            }
        }
    }

    /// A player uses the valve handle at `pos` (`ValveHandleBlockEntity.activate`): not while
    /// something else turns it (`getTheoreticalSpeed`), while it turns or for its cooldown;
    /// else it turns at 32 RPM, for as many ticks as its angle `value` (its value box's,
    /// negative counter-clockwise) takes and two more, backwards when `back` (sneaking), then
    /// waits 4 ticks. False when it doesn't turn or there is no valve handle there.
    pub fn use_valve(&mut self, dim: usize, pos: [i32; 3], back: bool, value: i32) -> bool {
        let Some(&state) = self.dims[dim].states.get(&pos) else {
            return false;
        };
        if !self
            .table
            .get(state)
            .is_some_and(|(b, _)| crate::dye::is_valve_handle(b))
        {
            return false;
        }
        let d = &mut self.dims[dim];
        let turning = d
            .kinetics
            .theoretical(pos)
            .is_some_and(|(speed, _)| speed != 0.0);
        if turning
            || d.handles
                .get(&pos)
                .is_some_and(|h| h.saved.in_use > 0 || h.cooldown > 0)
        {
            return false;
        }
        d.handle_changes.insert(pos);
        d.handles.insert(
            pos,
            crate::valve::Handle {
                saved: crate::valve::SavedHandle {
                    in_use: crate::valve::use_ticks(value),
                    backwards: back,
                    angle: value,
                    total_use_ticks: crate::valve::use_ticks(value),
                    start_angle: 0,
                    target_angle: crate::valve::target_angle(value),
                },
                cooldown: crate::valve::COOLDOWN,
            },
        );
        let crank = if crate::valve::clockwise(value, back) {
            -1
        } else {
            1
        };
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        // `SequenceContext.fromGearshift(TURN_ANGLE, rotationSpeed, target)`.
        let turn = value.unsigned_abs() as f32;
        let context = crate::kinetics::Context::from_gearshift(false, turn, 32.0);
        d.kinetics.set_sequence_context(pos, Some(context));
        self.set_settings(dim, pos, state, Settings { crank, ..old });
        true
    }

    /// The level's inputs were gathered: the cranks being turned tick with the level's block
    /// entities, in `tick`, where `HandleTick` runs each one in level order.
    pub fn tick_cranks(&mut self, dim: usize) {
        self.dims[dim].cranks_due = true;
    }

    /// Loaded crank/valve positions whose use data the host writes each tick.
    /// Handles whose saved use state changed since the last call (`HandCrankBlockEntity.write`
    /// runs when the entity is saved; the glue writes only what changed).
    pub fn take_handle_changes(&mut self, dim: usize) -> Vec<[i32; 3]> {
        self.dims[dim].handle_changes.drain().collect()
    }

    /// `HandCrankBlockEntity.write`, extended by `ValveHandleBlockEntity.write`.
    pub fn saved_handle(&self, dim: usize, pos: [i32; 3]) -> Option<crate::valve::SavedHandle> {
        let block = self.block_at(dim, pos)?;
        (block == Block::HandCrank || crate::dye::is_valve_handle(block)).then(|| {
            self.dims[dim]
                .handles
                .get(&pos)
                .map(|h| h.saved)
                .unwrap_or_default()
        })
    }

    /// Java `read`: restore generator inputs before restoring the kinetic snapshot.
    /// `cooldown` is not saved by Java and starts at zero.
    pub fn restore_handle(&mut self, dim: usize, pos: [i32; 3], saved: crate::valve::SavedHandle) {
        if self.saved_handle(dim, pos).is_none() {
            return;
        }
        let state = self.dims[dim].states[&pos];
        let old = self.dims[dim]
            .settings
            .get(&pos)
            .copied()
            .unwrap_or_default();
        let clockwise = if self.block_at(dim, pos) == Some(Block::HandCrank) {
            saved.backwards
        } else {
            crate::valve::clockwise(saved.angle, saved.backwards)
        };
        let crank = if saved.in_use == 0 {
            0
        } else if clockwise {
            -1
        } else {
            1
        };
        self.dims[dim]
            .handles
            .insert(pos, crate::valve::Handle { saved, cooldown: 0 });
        // HandCrankBlockEntity.read restores fields without updateGeneratedRotation.
        let settings = Settings { crank, ..old };
        self.dims[dim].settings.insert(pos, settings);
        if let Some((block, info)) = self.table.get(state)
            && let Some(part) = parts_with(block, info, &settings, &self.config.stress)
        {
            self.dims[dim].kinetics.change_block_state(pos, part, true);
        }
    }

    /// A creative motor's or speed controller's speed setting, taken from it as a moving
    /// structure carries it away (`ScrollValueBehaviour.write`); none for another block.
    pub fn take_motor_setting(&mut self, dim: usize, pos: [i32; 3]) -> Option<i32> {
        let rpm = self.motor_setting(dim, pos)?;
        self.dims[dim].settings.remove(&pos);
        Some(rpm as i32)
    }

    /// Settings saved with a column, before its blocks are scanned.
    pub fn load_settings(&mut self, dim: usize, saved: impl Iterator<Item = ([i32; 3], i32)>) {
        for (pos, rpm) in saved {
            self.dims[dim].settings.insert(
                pos,
                Settings {
                    motor_rpm: rpm as f32,
                    ..Settings::default()
                },
            );
        }
    }

    /// A creative motor's or speed controller's speed setting landing from a moving structure
    /// (`ScrollValueBehaviour.read`): a placed block takes it at once, its other settings kept
    /// and its part turned to it; one not found yet takes it when it is.
    pub fn read_motor_setting(&mut self, dim: usize, pos: [i32; 3], rpm: i32) {
        let mut settings = self.dims[dim]
            .settings
            .get(&pos)
            .copied()
            .unwrap_or_default();
        settings.motor_rpm = rpm as f32;
        if let Some(&state) = self.dims[dim].states.get(&pos) {
            self.set_settings(dim, pos, state, settings);
        } else {
            self.dims[dim].settings.insert(pos, settings);
        }
    }

    /// A neighbour of the block `state` at `pos` changed: a block that follows redstone is
    /// checked after the tick. The first line is the hot path for every other block.
    #[inline]
    pub fn neighbor_changed(&mut self, dim: usize, pos: [i32; 3], state: u32) {
        if !self.table.is_kinetic(state) {
            return;
        }
        let block = self.table.get(state).map(|(b, _)| b);
        if block.is_some_and(follows_power) {
            self.dims[dim].redstone.push(pos);
        }
        match block {
            // `updateShape`: without its tank it breaks.
            Some(Block::SteamWhistle) => self.dims[dim].plumbing.whistle_support.push(pos),
            // `WhistleExtenderBlock.updateShape`: it joins the one above, or falls.
            Some(Block::SteamWhistleExtension) => {
                self.dims[dim].plumbing.extension_checks.push(pos)
            }
            // A crafter's power may have risen (`wasPoweredBefore`).
            Some(Block::MechanicalCrafter) => self.dims[dim].crafter_power_checks.push(pos),
            // `DeployerBlock.neighborChanged` → `redstoneUpdate`.
            Some(Block::Deployer) => self.dims[dim].deployer_power_checks.push(pos),
            // `DrillBlock.neighborChanged` → `destroyNextTick`.
            Some(Block::MechanicalDrill) => {
                if let Some(b) = self.dims[dim].drills.get_mut(&pos) {
                    b.destroy_next_tick();
                }
            }
            // `SequencedGearshiftBlock.neighborChanged`: a scheduled tick, one tick later.
            Some(Block::SequencedGearshift) => {
                let ticks = &mut self.dims[dim].block_ticks;
                if !ticks.will_tick_this_tick(pos) {
                    ticks.schedule(pos);
                }
            }
            Some(Block::WaterWheel) => self.dims[dim].wheel_checks.push(pos),
            Some(Block::LargeWaterWheel) => schedule_large_wheel(&mut self.dims[dim], pos),
            // `WaterWheelStructuralBlock.updateShape`: the cell looks at its wheel now, and
            // what it decides is a scheduled block tick one later. A frame that still holds
            // its wheel schedules the wheel's tick (`LargeWaterWheelBlock.tick` rebuilds the
            // frame and looks at the flow); one that does not schedules its own, which takes
            // it away unless the frame holds it again by then (`tick`).
            Some(Block::WaterWheelStructure) => {
                if self.frame_still_valid(dim, pos, state) {
                    if let Some(master) = self.wheel_master(dim, pos, state) {
                        schedule_large_wheel(&mut self.dims[dim], master);
                    }
                } else if !self.dims[dim].frame_ticks.contains(&pos) {
                    self.dims[dim].frame_ticks.push(pos);
                }
            }
            Some(b) if latch_kind(b).is_some() => self.dims[dim].latch_checks.push(pos),
            Some(b) if diode_kind(b).is_some() => self.dims[dim]
                .diode_checks
                .push((pos, crate::diode::BLOCK_DELAY)),
            Some(Block::RoseQuartzLamp) => self.dims[dim].lamp_checks.push(pos),
            Some(Block::Nozzle) => self.dims[dim].nozzle_checks.push(pos),
            Some(Block::Sticker) => self.dims[dim].sticker_checks.push(pos),
            Some(Block::PortableStorageInterface | Block::PortableFluidInterface) => {
                self.dims[dim].psi_checks.push(pos)
            }
            Some(Block::ContraptionControls) => self.dims[dim].controls_checks.push(pos),
            Some(Block::ControllerRail) => self.dims[dim].rail_checks.push(pos),
            Some(Block::ElevatorContact | Block::RedstoneContact) => {
                self.dims[dim].lifts.contact_checks.push(pos)
            }
            Some(Block::RedstoneLink) => self.dims[dim].link_checks.push(pos),
            Some(Block::DisplayLink) => self.dims[dim].displays.checks.push(pos),
            Some(b) if crate::display::is_nixie(b) => {
                self.dims[dim].displays.nixie_checks.push(pos)
            }
            Some(Block::ContentObserver | Block::StockpileSwitch) => {
                self.dims[dim].detectors.neighbor_changed(pos)
            }
            Some(Block::AndesiteTunnel | Block::BrassTunnel) => {
                self.dims[dim].tunnel_checks.push(pos)
            }
            Some(Block::GantryShaft) => self.dims[dim].gantry_checks.push(pos),
            // Something above a smart chute may have become an inventory.
            Some(Block::Chute | Block::SmartChute) => self.dims[dim].chute_pulls.wake(pos),
            Some(Block::MechanicalArm | Block::WeightedEjector) => {
                self.dims[dim].arm_signals.push(pos)
            }
            Some(
                Block::AndesiteFunnel
                | Block::BrassFunnel
                | Block::AndesiteBeltFunnel
                | Block::BrassBeltFunnel,
            ) => self.dims[dim].funnel_shapes.push(pos),
            // `BeltBlock.updateShape`: the tunnel over a belt follows its neighbours.
            Some(Block::Belt) => self.dims[dim]
                .tunnel_fresh
                .push([pos[0], pos[1] + 1, pos[2]]),
            _ => {}
        }
    }

    /// The water wheels whose block tick came (`WaterWheelBlock.tick`): placed, or a neighbour
    /// changed. With their axis, and whether they are large.
    pub fn take_wheel_checks(
        &mut self,
        dim: usize,
    ) -> Vec<([i32; 3], crate::kinetics::Axis, bool)> {
        let mut list = std::mem::take(&mut self.dims[dim].wheel_checks);
        list.sort();
        list.dedup();
        list.into_iter()
            .filter_map(|p| {
                let (axis, large) = self.wheel_axis(dim, p)?;
                Some((p, axis, large))
            })
            .collect()
    }

    /// The axis of the water wheel at `pos`, and whether it is large.
    fn wheel_axis(&self, dim: usize, pos: [i32; 3]) -> Option<(crate::kinetics::Axis, bool)> {
        let (block, info) = self.table.get(*self.dims[dim].states.get(&pos)?)?;
        match block {
            Block::WaterWheel => Some((info.facing?.axis(), false)),
            Block::LargeWaterWheel => Some((info.axis?, true)),
            _ => None,
        }
    }

    /// The lazy tick of the water wheel at `pos` in its turn, if it still is one.
    fn wheel_flow_turn(&self, dim: usize, pos: [i32; 3]) -> Option<EntityTurn> {
        let (axis, large) = self.wheel_axis(dim, pos)?;
        Some(EntityTurn::WheelFlow { pos, axis, large })
    }

    /// `WaterWheelStructuralBlock.getMaster` of the structure block `state` at `pos`: the block
    /// it points at, through another structure block; Some only when that is a large wheel.
    pub fn wheel_master(&self, dim: usize, pos: [i32; 3], state: u32) -> Option<[i32; 3]> {
        let (mut at, mut state) = (pos, state);
        for _ in 0..2 {
            let (block, info) = self.table.get(state)?;
            if block != Block::WaterWheelStructure {
                return None;
            }
            let o = info.facing?.offset();
            at = [at[0] + o[0], at[1] + o[1], at[2] + o[2]];
            state = *self.dims[dim].states.get(&at)?;
            if self.table.get(state).map(|(b, _)| b) == Some(Block::LargeWaterWheel) {
                return Some(at);
            }
        }
        None
    }

    /// `WaterWheelStructuralBlock.stillValid(level, pos, state, false)`: whether the frame cell
    /// `state` at `pos` reaches a large wheel, directly or through the cell beside it.
    pub fn frame_still_valid(&self, dim: usize, pos: [i32; 3], state: u32) -> bool {
        self.frame_holds(dim, pos, state, false)
    }

    /// `WaterWheelStructuralBlock.onSneakWrenched`: what a sneak wrench at `pos` takes — the
    /// block's own `IWrenchable.onSneakWrenched` override. A frame cell that still holds its
    /// wheel (`stillValid`) hands the click to the wheel `getMaster` finds: the wheel is taken
    /// (its drops, then `destroyBlock`), and its frame cells go through their own
    /// `updateShape`/`tick`. A cell whose frame no longer holds a wheel is taken itself.
    pub fn sneak_wrenched(&self, dim: usize, pos: [i32; 3], state: u32) -> [i32; 3] {
        if self.frame_still_valid(dim, pos, state)
            && let Some(master) = self.wheel_master(dim, pos, state)
        {
            return master;
        }
        pos
    }

    /// `stillValid` with its `directlyAdjacent`: a cell beside the wheel holds it when it points
    /// at one that turns on another axis, a corner cell when the cell it points at does.
    fn frame_holds(&self, dim: usize, pos: [i32; 3], state: u32, directly_adjacent: bool) -> bool {
        let Some((Block::WaterWheelStructure, info)) = self.table.get(state) else {
            return false;
        };
        let Some(facing) = info.facing else {
            return false;
        };
        let o = facing.offset();
        let target = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        let target_state = self.dims[dim].states.get(&target).copied();
        if !directly_adjacent
            && let Some(inner) = target_state
            && self.frame_holds(dim, target, inner, true)
        {
            return true;
        }
        target_state.is_some_and(|s| {
            self.table.get(s).is_some_and(|(b, i)| {
                b == Block::LargeWaterWheel && i.axis.is_some_and(|a| a != facing.axis())
            })
        })
    }

    /// Wheels whose frame cell went while it still held them
    /// (`WaterWheelStructuralBlock.onRemove`), for the host to break with drops.
    pub fn take_broken_wheels(&mut self, dim: usize) -> Vec<[i32; 3]> {
        std::mem::take(&mut self.dims[dim].broken_wheels)
    }

    /// Frame cells whose scheduled tick came (`WaterWheelStructuralBlock.tick`): the ones that
    /// no longer hold their wheel go; a frame that holds them again leaves them be.
    pub fn take_frame_ticks(&mut self, dim: usize) -> Vec<[i32; 3]> {
        let due = std::mem::take(&mut self.dims[dim].frame_ticks);
        due.into_iter()
            .filter(|p| {
                let Some(state) = self.dims[dim].states.get(p) else {
                    return false;
                };
                self.table.get(*state).is_some_and(|(b, _)| {
                    b == Block::WaterWheelStructure && !self.frame_holds(dim, *p, *state, false)
                })
            })
            .collect()
    }

    /// `WaterWheelBlockEntity.setFlowScoreAndUpdate`: a new flow score; the wheel turns again
    /// when its generated speed (the score clamped to -1..=1) changed.
    pub fn set_wheel_flow(&mut self, dim: usize, pos: [i32; 3], score: i32) {
        let flow = score as i8;
        let d = &mut self.dims[dim];
        let Some(&state) = d.states.get(&pos) else {
            return;
        };
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        if old.flow != flow {
            self.set_settings(dim, pos, state, Settings { flow, ..old });
        }
    }

    /// Blocks to check for redstone power, with whether each is powered now.
    pub fn take_redstone(&mut self, dim: usize) -> Vec<[i32; 3]> {
        let mut v = std::mem::take(&mut self.dims[dim].redstone);
        v.sort();
        v.dedup();
        v
    }

    /// Whether the block `state` is powered (`powered`), for a block that follows redstone.
    pub fn powered(&self, state: u32) -> Option<bool> {
        let (block, info) = self.table.get(state)?;
        follows_power(block).then_some(info.powered)
    }

    /// Whether the block `state` reads how strong its signal is (an adjustable chain gearshift),
    /// besides whether it is powered.
    pub fn reads_signal(&self, state: u32) -> bool {
        self.table
            .get(state)
            .is_some_and(|(b, _)| b == Block::AdjustableChainGearshift)
    }

    /// `ChainGearshiftBlockEntity.analogSignalChanged`: the strongest signal into the adjustable
    /// chain gearshift at `pos` (`getBestNeighborSignal`); its chain turns again when it changed.
    pub fn set_chain_signal(&mut self, dim: usize, pos: [i32; 3], signal: i32) {
        let d = &mut self.dims[dim];
        if !d.states.contains_key(&pos) {
            return;
        }
        let signal = signal.clamp(0, 15) as i8;
        let known = d.settings.get(&pos).copied();
        if known.unwrap_or_default().signal != signal {
            let old = known.unwrap_or_default();
            d.settings.insert(pos, Settings { signal, ..old });
            d.kinetics
                .chain_signal_changed(pos, crate::chain::modifier_for_signal(i32::from(signal)));
        }
    }

    /// `ChainGearshiftBlockEntity.write`: the entity's persisted analog input.
    pub fn saved_chain_signal(&self, dim: usize, pos: [i32; 3]) -> Option<i32> {
        (self.block_at(dim, pos) == Some(Block::AdjustableChainGearshift)).then(|| {
            i32::from(
                self.dims[dim]
                    .settings
                    .get(&pos)
                    .copied()
                    .unwrap_or_default()
                    .signal,
            )
        })
    }

    /// `ChainGearshiftBlockEntity.read`: restore Signal before base kinetic attachment.
    pub fn restore_chain_signal(&mut self, dim: usize, pos: [i32; 3], signal: i32) {
        if self.block_at(dim, pos) != Some(Block::AdjustableChainGearshift) {
            return;
        }
        let state = self.dims[dim].states[&pos];
        let old = self.dims[dim]
            .settings
            .get(&pos)
            .copied()
            .unwrap_or_default();
        self.set_settings(
            dim,
            pos,
            state,
            Settings {
                signal: signal.clamp(0, 15) as i8,
                ..old
            },
        );
    }

    /// The chain-drive shape updates of a block change about to be applied: a drive placed takes
    /// its placement shape (`ChainDriveBlock.getStateForPlacement`), then the drives beside the
    /// change are told (`Level.setBlock` → `updateNeighbourShapes` → `updateShape`). For a host
    /// without the game's level, which asks the drives itself as it makes the change.
    pub fn chain_shapes_due(&mut self, dim: usize, pos: [i32; 3], old: u32, new: u32) {
        if old == new || self.dims[dim].states.get(&pos) == Some(&new) {
            return;
        }
        let drive = |s: u32| {
            self.table
                .get(s)
                .map(|(b, _)| b)
                .filter(|&b| is_chain_drive(b))
        };
        let mut shapes = std::mem::take(&mut self.dims[dim].chain_shapes);
        if drive(new).is_some() && drive(old) != drive(new) {
            shapes.placed(pos);
        }
        let states = &self.dims[dim].states;
        shapes.changed(pos, |at| {
            states.get(&at).is_some_and(|&s| drive(s).is_some())
        });
        self.dims[dim].chain_shapes = shapes;
    }

    /// The encased chain drive at `pos` as its chain rules read it, Create's or another mod's
    /// part with a chain (a `ChainDriveBlock` subclass to Create); None for any other block.
    fn chain_drive(&self, dim: usize, pos: [i32; 3]) -> Option<crate::chain::Drive> {
        if let Some(&state) = self.dims[dim].states.get(&pos)
            && let Some((block, info)) = self.table.get(state)
        {
            return crate::chain::Drive::of(block, info);
        }
        let part = self.dims[dim].kinetics.part(pos)?;
        let chain = part.chain?;
        Some(crate::chain::Drive::of_chain(
            part.axis,
            chain.along,
            chain.positive,
            chain.negative,
        ))
    }

    /// Whether `pos` holds one of Create's own chain drives, whose state its chain rules write.
    fn creates_chain_drive(&self, dim: usize, pos: [i32; 3]) -> bool {
        self.dims[dim]
            .states
            .get(&pos)
            .and_then(|&s| self.table.get(s))
            .is_some_and(|(b, _)| is_chain_drive(b))
    }

    /// The chain drives whose shape updates are due changed by them as Create changes them inside
    /// the block change (`ChainDriveBlock.updateShape`, each change telling its neighbours in
    /// turn): those whose `part` or `axis_along_first` must change, with what they become.
    pub fn take_chain_shapes(&mut self, dim: usize) -> Vec<([i32; 3], crate::chain::Drive)> {
        if self.dims[dim].chain_shapes.is_empty() {
            return Vec::new();
        }
        let mut shapes = std::mem::take(&mut self.dims[dim].chain_shapes);
        let changed = shapes.run(
            |pos| self.chain_drive(dim, pos),
            |pos| self.creates_chain_drive(dim, pos),
        );
        self.dims[dim].chain_shapes = shapes;
        changed
    }

    /// `ChainDriveBlock.updateAfterWrenched`: the drive at `pos`, wrenched onto `axis`, from
    /// its default state shaped by the drives beside it.
    pub fn chain_after_wrenched(
        &self,
        dim: usize,
        pos: [i32; 3],
        axis: crate::kinetics::Axis,
    ) -> crate::chain::Drive {
        crate::chain::Drive::update_after_wrenched(axis, |d| {
            let o = d.offset();
            self.chain_drive(dim, [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]])
        })
    }

    /// The states the sequenced gearshifts' `run` and `onRedstoneUpdate` set, for the host to
    /// show: their kinetic effect is done, so the host's write of each only mirrors it. One per
    /// gearshift, its last; none that the world already shows, and none where no sequenced
    /// gearshift stands any more.
    pub fn take_sequencer_writes(&mut self, dim: usize) -> Vec<([i32; 3], u8)> {
        let d = &mut self.dims[dim];
        let mut out: Vec<([i32; 3], u8)> = Vec::new();
        for (pos, value) in d.kinetics.take_sequencer_writes() {
            match out.iter_mut().find(|(p, _)| *p == pos) {
                Some(w) => w.1 = value,
                None => out.push((pos, value)),
            }
        }
        out.retain(|&(pos, value)| {
            d.states
                .get(&pos)
                .and_then(|&s| self.table.get(s))
                .is_some_and(|(b, info)| b == Block::SequencedGearshift && info.sequence != value)
        });
        out
    }

    /// `level.hasNeighborSignal(pos)` of the sequenced gearshift at `pos`, which its `run` and
    /// `onRedstoneUpdate` read: hosts report it at the start of each level tick and before an
    /// interaction that may turn it.
    pub fn set_sequencer_signal(&mut self, dim: usize, pos: [i32; 3], signal: bool) {
        self.dims[dim].kinetics.set_sequencer_signal(pos, signal);
    }

    /// The loaded sequenced gearshifts.
    pub fn sequencer_positions(&self, dim: usize) -> Vec<[i32; 3]> {
        self.dims[dim].kinetics.sequencer_positions()
    }

    /// The sequenced gearshifts whose scheduled tick is due, their block-tick phase
    /// (`SequencedGearshiftBlock.tick`), with whether each runs (its block's `state` is not 0).
    /// Runs after `reattach_scheduled_transmissions`: the gearshifts' `EXTREMELY_HIGH` ticks
    /// come before these `NORMAL` ones in the level's queue.
    pub fn take_sequencer_checks(&mut self, dim: usize) -> Vec<([i32; 3], bool)> {
        let d = &mut self.dims[dim];
        d.block_ticks.due();
        let mut checks = Vec::new();
        for &pos in d.block_ticks.running() {
            let Some(&state) = d.states.get(&pos) else {
                continue;
            };
            if let Some((Block::SequencedGearshift, _)) = self.table.get(state)
                && let Some(s) = d.kinetics.sequencer(pos)
            {
                checks.push((pos, s.state != 0));
            }
        }
        checks
    }

    /// `SequencedGearshiftBlock.tick`: the sequenced gearshift at `pos` is `powered` or not, its
    /// block `running` (`state` not 0) (`SequencedGearshiftBlockEntity.onRedstoneUpdate`).
    pub fn sequencer_redstone(&mut self, dim: usize, pos: [i32; 3], powered: bool, running: bool) {
        self.dims[dim]
            .kinetics
            .sequencer_redstone(pos, powered, running);
    }

    /// Where the sequence of the sequenced gearshift at `pos` is, to save with it.
    pub fn sequencer_run(&self, dim: usize, pos: [i32; 3]) -> Option<crate::sequencer::Run> {
        Some(self.dims[dim].kinetics.sequencer(pos)?.saved_run())
    }

    /// `SequencedGearshiftBlockEntity.read`: the sequenced gearshift at `pos` goes on from `run`,
    /// its output face at the running instruction's modifier. It runs no instruction, detaches
    /// nothing and calls no `onSpeedChanged`; restore the saved kinetic state first.
    pub fn restore_sequencer(&mut self, dim: usize, pos: [i32; 3], run: crate::sequencer::Run) {
        self.dims[dim].kinetics.restore_sequencer(pos, run);
    }

    /// `SequencedGearshiftBlockEntity.getModifier`: the speed its output face turns at relative
    /// to its source's (0 idle). None where there is no sequenced gearshift.
    pub fn sequencer_modifier(&self, dim: usize, pos: [i32; 3]) -> Option<f32> {
        Some(self.dims[dim].kinetics.sequencer(pos)?.modifier() as f32)
    }

    /// The instructions of the sequenced gearshift at `pos`.
    pub fn sequencer_instructions(
        &self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<Vec<crate::sequencer::Instruction>> {
        Some(self.dims[dim].kinetics.sequencer(pos)?.instructions.clone())
    }

    /// `ConfigureSequencedGearshiftPacket.applySettings`: the running sequence stops
    /// (`run(-1)`) and the new instructions are its own; the host shows the state the stop
    /// writes (`take_sequencer_writes`) with the packet, before the next kinetic tick. With
    /// `stop` false (its block entity loading them) nothing else changes.
    pub fn set_sequencer_instructions(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        instructions: Vec<crate::sequencer::Instruction>,
        stop: bool,
    ) {
        let k = &mut self.dims[dim].kinetics;
        if k.sequencer(pos).is_none() {
            return;
        }
        if stop {
            k.run_sequencer(pos, -1);
        }
        k.sequencer_mut(pos).unwrap().instructions = if instructions.is_empty() {
            crate::sequencer::default_instructions()
        } else {
            instructions
        };
    }

    /// `DepotBehaviour.write`: slots retain item identity; this saves its transport state.
    pub fn saved_depot(&self, dim: usize, pos: [i32; 3]) -> Option<crate::depot::SavedDepot> {
        let d = self.dims.get(dim)?;
        let held = *d.depots.get(&pos)?;
        if let Some(crate::journal::Image::Depot(held, incoming)) =
            self.tx_committed(dim, crate::journal::Store::Depot, pos)
        {
            return Some(crate::depot::SavedDepot {
                held: *held,
                incoming: incoming.clone(),
            });
        }
        Some(crate::depot::SavedDepot {
            held,
            incoming: d.depot_incoming.get(&pos).cloned().unwrap_or_default(),
        })
    }

    /// `DepotBehaviour.read`, after block_loaded and before the first depot tick.
    pub fn restore_depot(&mut self, dim: usize, pos: [i32; 3], saved: crate::depot::SavedDepot) {
        self.depot_put(dim, pos, saved.held);
        self.railway
            .schedule_was_moved(crate::network::Place { dim, pos });
        let d = &mut self.dims[dim];
        if !d.depots.contains_key(&pos) {
            return;
        }
        if saved.incoming.is_empty() {
            d.depot_incoming.remove(&pos);
        } else {
            d.depot_incoming.insert(pos, saved.incoming);
        }
    }

    /// The stacks sliding onto the depot at `pos` (`DepotBehaviour.incoming`), oldest first.
    pub fn depot_incoming(&self, dim: usize, pos: [i32; 3]) -> &[crate::depot::Incoming] {
        self.dims[dim]
            .depot_incoming
            .get(&pos)
            .map_or(&[], Vec::as_slice)
    }

    /// `incoming.add`: a stack put on the merging depot at `pos` while it held one.
    pub fn depot_add_incoming(&mut self, dim: usize, pos: [i32; 3], i: crate::depot::Incoming) {
        let d = &mut self.dims[dim];
        if d.depots.contains_key(&pos) {
            d.depot_incoming.entry(pos).or_default().push(i);
            d.depot_changes.push(pos);
        }
    }

    /// The depot at `pos`'s incoming stacks as they are now (an ejector's funnel took from them,
    /// `launchItems` took them all).
    pub fn depot_set_incoming(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        incoming: Vec<crate::depot::Incoming>,
    ) {
        let d = &mut self.dims[dim];
        if !d.depots.contains_key(&pos) {
            return;
        }
        if incoming.is_empty() {
            if d.depot_incoming.remove(&pos).is_some() {
                d.depot_changes.push(pos);
            }
        } else if d.depot_incoming.get(&pos) != Some(&incoming) {
            d.depot_incoming.insert(pos, incoming);
            d.depot_changes.push(pos);
        }
    }

    /// `DepotBehaviour.tick`'s first part: each incoming stack slides
    /// (`tick(TransportedItemStack)`, `upright` saying which items stand), and each that reaches
    /// the centre leaves the list: it becomes the held stack when there is none (taking its
    /// motion), else it is for the held slot's owner to join or drop. In the list's order.
    pub fn tick_incoming(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        upright: impl Fn(&str) -> bool,
    ) -> Vec<crate::depot::Arrival> {
        use crate::depot::Arrival;
        let d = &mut self.dims[dim];
        let Some(list) = d.depot_incoming.get_mut(&pos) else {
            return Vec::new();
        };
        let Some(held) = d.depots.get_mut(&pos) else {
            return Vec::new();
        };
        let mut arrivals = Vec::new();
        let mut new_held = None;
        list.retain_mut(|i| {
            if !i.motion.slide(upright(&i.item)) {
                return true;
            }
            let item = std::mem::take(&mut i.item);
            if held.is_none() {
                *held = Some(i.motion);
                new_held = Some(i.motion);
                arrivals.push(Arrival::Held {
                    item,
                    count: i.count,
                });
            } else {
                arrivals.push(Arrival::Onto {
                    item,
                    count: i.count,
                });
            }
            false
        });
        if list.is_empty() {
            d.depot_incoming.remove(&pos);
        }
        if !arrivals.is_empty() {
            d.depot_changes.push(pos);
        }
        if new_held.is_some_and(|h| h.sliding()) && !d.sliding.contains(&pos) {
            d.sliding.push(pos);
        }
        arrivals
    }

    /// A stack was put on the depot at `pos` with this motion (it slides from now on), or its
    /// held stack left (None).
    pub fn depot_put(&mut self, dim: usize, pos: [i32; 3], held: Option<crate::depot::Held>) {
        let d = &mut self.dims[dim];
        if let Some(h) = d.depots.get_mut(&pos) {
            *h = held;
            if held.is_some_and(|h| h.sliding()) && !d.sliding.contains(&pos) {
                d.sliding.push(pos);
            }
            d.depot_changes.push(pos);
        }
    }

    /// A belt segment left (`BeltBlock.onRemove`): its belt drops its items, and the segments
    /// next to it break in turn (a pulley leaves its shaft). Leaving with a moving structure or
    /// the slicer (`isMoving`), it takes its belt out of the tables and nothing else.
    fn belt_removed(&mut self, dim: usize, pos: [i32; 3], seg: crate::belt::Segment, rpm: f32) {
        let d = &mut self.dims[dim];
        d.belt_waiting.remove(&pos);
        d.belt_stale.remove(&pos);
        d.belt_written.remove(&pos);
        d.belt_hidden.remove(&pos);
        let refused = d.belt_landed.remove(&pos);
        if d.belt_quiet.remove(&pos) {
            if let Some(c) = d.belt_of.remove(&pos)
                && let Some(belt) = d.belts.remove(&c)
            {
                for p in &belt.chain {
                    d.belt_of.remove(p);
                    d.kinetics.detach_kinetics(*p);
                }
                self.belt_mutated(dim, c);
            }
            return;
        }
        if let Some(c) = d.belt_of.remove(&pos)
            && let Some(belt) = d.belts.remove(&c)
        {
            let length = belt.chain.len() as i32;
            for item in belt.items.items {
                d.belt_drops.push((c, belt.segment, length, item, rpm));
            }
            for p in &belt.chain {
                d.belt_of.remove(p);
            }
            self.belt_mutated(dim, c);
        }
        let d = &mut self.dims[dim];
        // A controller whose chain is not whole (a member's column is unloaded) holds its items
        // in `belt_saved`; they drop with it.
        if let Some(staged) = d.belt_saved.remove(&pos) {
            for mut item in staged.items.items {
                let length = match staged.length {
                    Some(length) => length,
                    None => {
                        item.position = 0.5;
                        1
                    }
                };
                d.belt_drops.push((pos, seg, length, item, 0.0));
            }
            d.belt_saved_changes.insert(pos);
        }
        for forward in [true, false] {
            let Some(next) = seg.next(pos, forward) else {
                continue;
            };
            if refused.as_ref().is_some_and(|r| r.contains(&next)) {
                continue;
            }
            if d.belt_cuts_due.remove(&(next, pos)) {
                continue;
            }
            if d.states
                .get(&next)
                .and_then(|s| self.table.belt_segment(*s))
                .is_some()
            {
                d.belt_breaks.push(next);
            } else if !d.is_loaded(next) {
                d.belt_cuts.insert((pos, next));
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
        }
    }

    /// A segment placed where one was to break, or beside one: `BeltBlock.onRemove` had broken
    /// those already, so they don't take this one along.
    fn belt_placed(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        d.belt_cuts_due.retain(|(_, next)| *next != pos);
        d.belt_breaks.retain(|p| *p != pos);
        for &p in &d.belt_breaks {
            let segment = d.states.get(&p).and_then(|s| self.table.belt_segment(*s));
            if segment.is_some_and(|s| [true, false].iter().any(|f| s.next(p, *f) == Some(pos))) {
                d.belt_cuts_due.insert((pos, p));
            }
        }
    }

    /// `getAllCraftersOfChain` of the crafter at `root`, which `was` there before it went, without
    /// what is reached through `hidden`; none for a loop.
    fn crafter_chain(
        &self,
        dim: usize,
        root: [i32; 3],
        was: Option<(crate::kinetics::Dir, crate::crafter::Pointing)>,
        hidden: Option<[i32; 3]>,
    ) -> Vec<[i32; 3]> {
        let at = |p| match was {
            Some(was) if p == root => Some(was),
            _ if hidden == Some(p) => None,
            _ => self.crafter_facing(dim, p),
        };
        crate::crafter::chain(root, at, |_| true, true).unwrap_or_default()
    }

    /// How the crafter at `pos` faces and points.
    fn crafter_facing(
        &self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<(crate::kinetics::Dir, crate::crafter::Pointing)> {
        let state = self.dims[dim].states.get(&pos)?;
        match self.table.get(*state)? {
            (Block::MechanicalCrafter, info) => Some((info.facing?, info.pointing?)),
            _ => None,
        }
    }

    /// `eject` of each of `crafters`: its grid drops, with `slots` also what waits in its slot, and
    /// it is idle.
    fn throw_out(&mut self, dim: usize, crafters: impl Iterator<Item = [i32; 3]>, slots: bool) {
        let d = &mut self.dims[dim];
        if d.crafter_ejected.is_empty() {
            d.crafter_joined = false;
        }
        let mut worked = HashSet::new();
        for p in crafters {
            let Some(c) = d.crafters.get_mut(&p) else {
                continue;
            };
            if slots {
                d.crafter_ejected.insert(p);
            }
            if c.phase == crate::crafter::Phase::Idle && c.grid.is_empty() {
                continue;
            }
            c.phase = crate::crafter::Phase::Idle;
            let grid = std::mem::take(&mut c.grid);
            d.crafter_drops
                .extend(grid.into_iter().map(|(_, stack)| (p, stack)));
            worked.insert(p);
            d.unsaved.push((p[0] >> 4, p[2] >> 4));
        }
        if !worked.is_empty() {
            d.crafting.retain(|p| !worked.contains(p));
            d.crafter_shown.extend(worked);
        }
    }

    /// Keeps where `chain`, thrown out now, may go on in columns that are not loaded: Create loads
    /// them. `was`: how its first crafter stood, if it is gone.
    pub fn cut_chain(
        &mut self,
        dim: usize,
        chain: &[[i32; 3]],
        was: Option<(crate::kinetics::Dir, crate::crafter::Pointing)>,
        slots: bool,
    ) {
        let column = |p: [i32; 3]| (p[0] >> 4, p[2] >> 4);
        for (i, &from) in chain.iter().enumerate() {
            let info = was.filter(|_| i == 0);
            let Some((facing, pointing)) = info.or_else(|| self.crafter_facing(dim, from)) else {
                continue;
            };
            let own = crate::crafter::target(facing, pointing);
            for toward in crate::kinetics::Dir::ALL {
                let cut = crate::crafter::Cut {
                    from,
                    toward,
                    facing,
                    points: toward == own,
                    slots,
                };
                let d = &mut self.dims[dim];
                if toward.axis() != facing.axis()
                    && column(cut.next()) != column(from)
                    && !d.is_loaded(cut.next())
                {
                    d.crafter_cuts.insert(cut);
                    d.unsaved.push(column(from));
                }
            }
        }
    }

    /// The rest of chains cut where it was not loaded, thrown out once it came. `there`: the state
    /// the level has at a cell and whether the block entity there is read; None where its column is
    /// not loaded.
    pub fn cut_chains_came(&mut self, dim: usize, there: impl Fn([i32; 3]) -> Option<(u32, bool)>) {
        let d = &mut self.dims[dim];
        if !std::mem::take(&mut d.chains_came) || d.crafter_cuts.is_empty() {
            return;
        }
        let cuts: Vec<_> = d.crafter_cuts.iter().copied().collect();
        for cut in cuts {
            let next = cut.next();
            let Some((state, _)) = there(next) else {
                continue;
            };
            let crafter = |s| matches!(self.table.get(s), Some((Block::MechanicalCrafter, _)));
            // The level may have a column's blocks before they are told of here.
            let untold = crafter(state) && self.crafter_facing(dim, next).is_none();
            let chain = match self.crafter_facing(dim, next) {
                Some(is) if cut.joins(is) => self.crafter_chain(dim, next, None, Some(cut.from)),
                _ => Vec::new(),
            };
            if untold || (chain.iter()).any(|p| there(*p).is_some_and(|(_, read)| !read)) {
                self.dims[dim].chains_came = true;
                continue;
            }
            let d = &mut self.dims[dim];
            d.crafter_cuts.remove(&cut);
            d.unsaved.push((cut.from[0] >> 4, cut.from[2] >> 4));
            self.cut_chain(dim, &chain, None, cut.slots);
            self.throw_out(dim, chain.into_iter(), cut.slots);
        }
    }

    /// What `/clone move` left of chains throws out what it holds.
    pub fn settle_chains(&mut self, dim: usize) {
        let left = std::mem::take(&mut self.dims[dim].crafter_left);
        self.throw_out(dim, left.into_iter(), true);
    }

    /// The cut chains to save with the world: the rest of one goes as soon as its column comes,
    /// whether or not the column it was cut in is loaded.
    pub fn crafter_cuts(&self, dim: usize) -> impl Iterator<Item = crate::crafter::Cut> + '_ {
        self.dims[dim].crafter_cuts.iter().copied()
    }

    /// What [`Self::crafter_cuts`] saved.
    pub fn load_crafter_cuts(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = crate::crafter::Cut>,
    ) {
        let d = &mut self.dims[dim];
        d.crafter_cuts.extend(saved);
        d.chains_came = true;
    }

    /// `BeltBlock.onRemove` loads the next segment and breaks it at once. The port cannot, so the
    /// rest of a belt that was cut breaks here, once the column it goes on in came. So does a part
    /// left without its start by an older version, which did not keep where it was cut
    /// ([`Self::orphaned_belt`]). `level`: the state the level has at a cell, None where its
    /// column is not loaded.
    pub fn cut_belts_came(&mut self, dim: usize, level: impl Fn([i32; 3]) -> Option<u32>) {
        let d = &mut self.dims[dim];
        if !std::mem::take(&mut d.belts_came) {
            return;
        }
        for (cut, next) in d.belt_cuts.clone() {
            let Some(state) = level(next) else {
                continue;
            };
            let d = &mut self.dims[dim];
            let segment = d
                .states
                .get(&next)
                .and_then(|s| self.table.belt_segment(*s));
            if segment.is_none() && self.table.belt_segment(state).is_some() {
                // Its block entity is yet to be read.
                d.belts_came = true;
                continue;
            }
            d.belt_cuts.remove(&(cut, next));
            d.unsaved.push((cut[0] >> 4, cut[2] >> 4));
            // A belt built across the cut since, kept by a column saved before the cut was settled.
            let joins = |state: u32| {
                let s = self.table.belt_segment(state);
                s.is_some_and(|s| [true, false].iter().any(|f| s.next(cut, *f) == Some(next)))
            };
            if d.states
                .get(&cut)
                .copied()
                .or_else(|| level(cut))
                .is_some_and(joins)
            {
                continue;
            }
            if segment.is_some_and(|s| [true, false].iter().any(|f| s.next(next, *f) == Some(cut)))
            {
                d.belt_cuts_due.insert((cut, next));
                d.belt_breaks.push(next);
            }
        }
        let orphans: Vec<[i32; 3]> = self.dims[dim]
            .belt_stale
            .iter()
            .filter(|(p, s)| self.orphaned_belt(dim, **p, s, &level))
            .map(|(p, _)| *p)
            .collect();
        self.dims[dim].belt_breaks.extend(orphans);
    }

    /// Whether the segment at `pos`, whose block entity reads `saved`, is the first of what is left
    /// of a belt whose start is gone: the cell before it and the controller's are empty of belts,
    /// and every column what is left reaches is there.
    fn orphaned_belt(
        &self,
        dim: usize,
        pos: [i32; 3],
        saved: &crate::belt::SavedSegment,
        level: impl Fn([i32; 3]) -> Option<u32>,
    ) -> bool {
        let d = &self.dims[dim];
        let segment = |p: [i32; 3]| {
            let state = d.states.get(&p)?;
            self.table.belt_segment(*state)
        };
        let belt_at = |p| Some(self.table.belt_segment(level(p)?).is_some());
        let empty = |p| segment(p).is_none() && belt_at(p) == Some(false);
        let before = segment(pos).and_then(|s| s.next(pos, false));
        if !before.is_some_and(empty) || !empty(saved.controller) {
            return false;
        }
        let mut at = pos;
        for _ in 0..crate::belt::MAX_CHAIN_LENGTH {
            let Some(next) = segment(at).and_then(|s| s.next(at, true)) else {
                return true;
            };
            match belt_at(next) {
                None => return false,
                Some(false) => return true,
                Some(true) => at = next,
            }
        }
        false
    }

    /// The belts of column `chunk` cut where the rest was not loaded, to save with it.
    pub fn belt_cuts(&self, dim: usize, chunk: [i32; 2]) -> impl Iterator<Item = BeltCut> + '_ {
        let cuts = self.dims[dim].belt_cuts.iter().copied();
        cuts.filter(move |(cut, _)| [cut[0] >> 4, cut[2] >> 4] == chunk)
    }

    /// What [`Self::belt_cuts`] saved.
    pub fn load_belt_cuts(&mut self, dim: usize, saved: impl Iterator<Item = BeltCut>) {
        let d = &mut self.dims[dim];
        d.belt_cuts.extend(saved);
        d.belts_came = true;
    }

    /// Whether the belt segment at `pos` goes with one broken since the last tick: there
    /// `BeltBlock.onRemove` has made the belt's pulleys shafts and the rest air already, and the
    /// port does at the next one.
    pub fn belt_breaking(&self, dim: usize, pos: [i32; 3]) -> bool {
        let d = &self.dims[dim];
        if d.belt_breaks.is_empty() {
            return false;
        }
        let segment = |p| {
            let state = d.states.get(&p)?;
            self.table.belt_segment(*state)
        };
        [true, false].into_iter().any(|forward| {
            let mut at = Some(pos);
            while let Some((p, seg)) = at.and_then(|p| Some((p, segment(p)?))) {
                if d.belt_breaks.contains(&p) {
                    return true;
                }
                at = seg
                    .next(p, forward)
                    .filter(|next| !d.belt_cuts_due.contains(&(p, *next)));
            }
            false
        })
    }

    /// `BeltBlockEntity.tick` of a segment with `beltLength == 0`: `BeltBlock.initBelt` on its
    /// own turn, after the base ticks of every entity registered before it and before its own
    /// `super.tick()` ([`BlockEntityTicks`]). The cell to break with its drops
    /// (`world.destroyBlock(pos, true)`), for the host.
    fn init_belt(&mut self, dim: usize, pos: [i32; 3]) -> Option<[i32; 3]> {
        if self.dims[dim].belt_waiting.contains_key(&pos) {
            if !self.saved_too_short(dim, pos) {
                return None;
            }
        } else if self.dims[dim].belt_of.contains_key(&pos) {
            return None;
        }
        let d = &self.dims[dim];
        let refused = d.belt_landed.get(&pos).cloned();
        let table = &self.table;
        let segment_at = |p: [i32; 3]| {
            if refused.as_ref().is_some_and(|r| r.contains(&p)) {
                return None;
            }
            d.states.get(&p).and_then(|s| table.belt_segment(*s))
        };
        let loaded = |p: [i32; 3]| d.is_loaded(p);
        segment_at(pos)?;
        let mut current = pos;
        for _ in 0..crate::belt::MAX_CHAIN_LENGTH {
            let Some(s) = segment_at(current) else {
                return Some(pos);
            };
            let Some(next) = s.next(current, false) else {
                break;
            };
            if !loaded(next) {
                return None;
            }
            current = next;
        }
        let chain = crate::belt::chain(current, segment_at);
        // The port cannot load a column as `getBlockState` does: the chain waits for it.
        if chain
            .last()
            .and_then(|&p| segment_at(p)?.next(p, true))
            .is_some_and(|next| !loaded(next))
        {
            return None;
        }
        if chain.len() < 2 {
            return Some(current);
        }
        let segment = segment_at(current)?;
        let d = &mut self.dims[dim];
        let (items, passengers) = match d.belts.get_mut(&current) {
            Some(old) => (
                std::mem::take(&mut old.items),
                std::mem::take(&mut old.passengers),
            ),
            None => match d.belt_saved.remove(&current) {
                Some(staged) => (staged.items, staged.passengers),
                None => (
                    d.belt_hidden.remove(&current).unwrap_or_default(),
                    Default::default(),
                ),
            },
        };
        self.form_belt(dim, current, &chain, segment, items, passengers);
        None
    }

    /// Whether the waiting controller at `pos` read a `Length` that ends at a segment leading on
    /// to one that still names `pos`: versions up to 0.2.5 ran `initBelt` up to the edge of the
    /// loaded area and saved that. Create's reaches the whole chain, so it runs again. Where
    /// nothing of the belt follows, it forms as it was read.
    fn saved_too_short(&mut self, dim: usize, pos: [i32; 3]) -> bool {
        let d = &self.dims[dim];
        let Some(saved) = d.belt_stale.get(&pos).copied() else {
            return false;
        };
        if saved.controller != pos {
            return false;
        }
        let Ok((_, Some(next))) = self.saved_chain(dim, pos, saved.length) else {
            return false;
        };
        if !d.is_loaded(next) {
            return false;
        }
        if d.belt_stale
            .get(&next)
            .is_some_and(|s| s.controller == pos && s.index == saved.length)
        {
            return true;
        }
        self.form_restored_belt(dim, pos, saved.length, true);
        false
    }

    /// The `length` segments leading on from the controller at `pos`, as `getBeltChain` walks
    /// them, and the cell after them. Unless all of them are loaded, the cell it stops at.
    fn saved_chain(&self, dim: usize, pos: [i32; 3], length: i32) -> Result<SavedChain, [i32; 3]> {
        let d = &self.dims[dim];
        let mut chain = Vec::new();
        let mut next = Some(pos);
        while chain.len() < length as usize {
            let p = next.ok_or(*chain.last().unwrap_or(&pos))?;
            let state = d.states.get(&p);
            let mut segment = state.and_then(|s| self.table.belt_segment(*s)).ok_or(p)?;
            if p == pos {
                segment.part = crate::belt::Part::Start;
            }
            chain.push(p);
            next = segment.next(p, true);
        }
        Ok((chain, next))
    }

    /// `BeltBlock.initBelt`'s loop over the chain (`BeltBlock.java:449-468`): every segment
    /// joins the belt of `controller`, which keeps `items` (`initBelt` leaves the controller's
    /// inventory alone: one it already had survives the chain changing under it, F4), and
    /// throws them off when it cannot carry them.
    fn form_belt(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        chain: &[[i32; 3]],
        segment: crate::belt::Segment,
        mut items: crate::belt::Inventory,
        passengers: crate::belt::Passengers,
    ) {
        let d = &mut self.dims[dim];
        let mut replaced = Vec::new();
        for p in chain {
            d.belt_of.insert(*p, controller);
            d.belt_landed.remove(p);
            d.belt_waiting.remove(p);
            d.belt_stale.remove(p);
            // `initBelt` points every segment at `currentPos`; a segment that was a controller
            // is one no longer, and its inventory (`BeltBlockEntity.inventory`) stays with its
            // block entity, with the items the slicer did not move.
            if *p != controller
                && let Some(old) = d.belts.remove(p)
            {
                d.belt_hidden.insert(*p, old.items);
                replaced.push((*p, old.chain));
            }
        }
        if let Some(old) = d.belts.get(&controller) {
            replaced.push((controller, old.chain.clone()));
        }
        for (c, old) in replaced {
            for (index, m) in old.iter().enumerate() {
                if !chain.contains(m) && d.belt_of.get(m) == Some(&c) {
                    d.belt_stale.insert(
                        *m,
                        crate::belt::SavedSegment {
                            controller: c,
                            index: index as i32,
                            length: old.len() as i32,
                        },
                    );
                }
            }
        }
        d.belt_hidden.remove(&controller);
        if !segment.transports() {
            let length = chain.len() as i32;
            for item in items.eject_all() {
                d.belt_drops.push((controller, segment, length, item, 0.0));
            }
        }
        d.belts.insert(
            controller,
            Belt {
                chain: chain.to_vec(),
                segment,
                items,
                passengers,
            },
        );
        self.belt_mutated(dim, controller);
        for p in chain {
            let Some(&state) = self.dims[dim].states.get(p) else {
                continue;
            };
            let old = self.dims[dim].settings.get(p).copied().unwrap_or_default();
            self.dims[dim].settings.insert(
                *p,
                Settings {
                    belt: Some(controller),
                    ..old
                },
            );
            self.place(dim, *p, state, false);
            // BeltBlock.initBelt attaches each member before inventory.tick.
            self.dims[dim].kinetics.attach_belt(*p);
        }
    }

    /// `Contraption.addBlocksToWorld` wrote the belt segments `landed` and could not write the
    /// cells `refused`. The segments come back as moved block entities (`warnOfMovement`, so
    /// `BeltBlockEntity.read` skips `Controller`, `Index` and `Length`) and run `initBelt` at
    /// their first turn, where a refused cell is the block `addBlocksToWorld` skips: never a
    /// belt, though the port's may still hold one.
    pub fn land_belt_segments(&mut self, dim: usize, landed: &[[i32; 3]], refused: &[[i32; 3]]) {
        let d = &mut self.dims[dim];
        let refused: std::sync::Arc<std::collections::HashSet<[i32; 3]>> =
            std::sync::Arc::new(refused.iter().copied().collect());
        for p in landed {
            d.belt_waiting.remove(p);
            if !refused.is_empty() {
                d.belt_landed.insert(*p, refused.clone());
            }
        }
    }

    /// `BeltBlock.getBeltChain` of the belt segment `pos` belongs to.
    pub fn belt_chain(&self, dim: usize, pos: [i32; 3]) -> Option<Vec<[i32; 3]>> {
        let d = &self.dims[dim];
        let c = *d.belt_of.get(&pos)?;
        Some(d.belts.get(&c)?.chain.clone())
    }

    /// `BeltBlock.getCollisionShape` for a query by `entity` (None: no entity) at the belt
    /// segment `pos`, in whichever level has one there: whether it answers with the whole
    /// outline ([`crate::belt::collides_whole`]).
    pub fn belt_collides_whole(&self, pos: [i32; 3], entity: Option<u32>) -> bool {
        let mut controlled = false;
        for d in &self.dims {
            let Some(belt) = d.belt_of.get(&pos).and_then(|c| d.belts.get(c)) else {
                continue;
            };
            if crate::belt::collides_whole(entity, Some(&|id| belt.passengers.contains(id))) {
                return true;
            }
            controlled = true;
        }
        !controlled
    }

    /// One segment of `BeltSlicer`'s first loop over a chain (`BeltSlicer.java:86`, `:209`,
    /// `:290`, `:317`): `detachKinetics()` and `beltLength = 0`, so the segment finds its chain
    /// again at its own tick (`initBelt`). The controller's inventory stays where it is.
    pub fn detach_belt_segment(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        d.belt_of.remove(&pos);
        d.kinetics.detach_kinetics(pos);
    }

    /// `BeltSlicer`'s first step over a belt (`BeltSlicer.java:86`, `:209`, `:290`): every
    /// segment `detachKinetics()`, and `beltLength = 0` (`BeltBlockEntity.tick` then runs
    /// `initBelt` at each segment's own turn). The controller's inventory and the chain are
    /// handed back; the segments form belts again from their states then.
    pub fn take_belt(&mut self, dim: usize, pos: [i32; 3]) -> Option<([i32; 3], Belt)> {
        let d = &mut self.dims[dim];
        let c = *d.belt_of.get(&pos)?;
        let b = d.belts.remove(&c)?;
        for p in &b.chain {
            d.belt_of.remove(p);
            d.kinetics.detach_kinetics(*p);
        }
        self.belt_mutated(dim, c);
        Some((c, b))
    }

    /// The staged controller's last formed length, to keep if the controller stays in place.
    pub fn staged_belt_length(&self, dim: usize, pos: [i32; 3]) -> Option<i32> {
        self.dims[dim].belt_saved.get(&pos)?.length
    }

    /// The inventory the controller at `pos` keeps while its chain is not whole, left in place.
    pub fn staged_belt_items(&self, dim: usize, pos: [i32; 3]) -> Option<&crate::belt::Inventory> {
        Some(&self.dims[dim].belt_saved.get(&pos)?.items)
    }

    /// The inventory of the controller at `pos` while its chain is not whole (a member's column is
    /// unloaded), for a structure carrying the controller away.
    pub fn take_staged_belt_items(
        &mut self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<crate::belt::Inventory> {
        let d = &mut self.dims[dim];
        let staged = d.belt_saved.remove(&pos)?;
        d.belt_saved_changes.insert(pos);
        Some(staged.items)
    }

    /// Give a standing controller its inventory back, retaining its drop geometry if not formed.
    pub fn restore_staged_belt(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        items: crate::belt::Inventory,
        length: Option<i32>,
    ) {
        self.write_belt_items(dim, pos, items, length, true);
    }

    /// Writes a controller's inventory: a formed belt takes it at once, otherwise it is staged
    /// (and marked for saving when `mark_staged_dirty`).
    fn write_belt_items(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        items: crate::belt::Inventory,
        length: Option<i32>,
        mark_staged_dirty: bool,
    ) {
        let d = &mut self.dims[dim];
        if let Some(belt) = d.belts.get_mut(&controller) {
            belt.items = items;
            self.belt_mutated(dim, controller);
        } else {
            d.belt_saved.insert(
                controller,
                StagedBelt {
                    items,
                    length,
                    ..Default::default()
                },
            );
            if mark_staged_dirty {
                d.belt_saved_changes.insert(controller);
            }
        }
    }

    /// The belt segment at `pos` leaves without breaking its neighbours or dropping anything
    /// (the slicer's `UPDATE_MOVE_BY_PISTON`).
    pub fn remove_belt_quietly(&mut self, dim: usize, pos: [i32; 3]) {
        self.dims[dim].belt_quiet.insert(pos);
    }

    /// Clears a pending quiet-removal marker when a belt segment stays standing (for example,
    /// after a refused contraption removal).
    pub fn cancel_belt_quiet(&mut self, dim: usize, pos: [i32; 3]) {
        self.dims[dim].belt_quiet.remove(&pos);
    }

    /// `BeltBlockEntity.destroy` while the slicer sets the clicked START to air: the block
    /// entity is still the controller, so `getInventory().ejectAll()` takes every item off the
    /// belt and drops it where it is (against the `beltLength` the slicer has just zeroed).
    pub fn destroy_belt(&mut self, dim: usize, belt: &mut Belt) {
        let controller = belt.chain[0];
        let rpm = self.speed(dim, controller).unwrap_or(0.0);
        let d = &mut self.dims[dim];
        for item in belt.items.eject_all() {
            d.belt_drops.push((controller, belt.segment, 0, item, rpm));
        }
        d.belt_saved_changes.insert(controller);
    }

    /// `BeltInventory.addItem` on the belt whose controller is `controller`: the items are on it
    /// from its next tick.
    pub fn belt_add_items(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        items: impl IntoIterator<Item = crate::belt::Item>,
    ) {
        if let Some(belt) = self.dims[dim].belts.get_mut(&controller) {
            belt.items.add_all(items);
            self.belt_mutated(dim, controller);
        }
    }

    /// `BeltInventory.getTransportedItems` of the belt whose controller is `controller`, to
    /// edit in place (`BeltSlicer`'s flipped join moves every item on the other belt).
    pub fn belt_items_mut(
        &mut self,
        dim: usize,
        controller: [i32; 3],
    ) -> Option<&mut Vec<crate::belt::Item>> {
        let d = &mut self.dims[dim];
        if !d.belts.contains_key(&controller) {
            return Some(&mut d.belt_hidden.get_mut(&controller)?.items);
        }
        d.belt_saved_changes.insert(controller);
        Some(&mut d.belts.get_mut(&controller)?.items.items)
    }

    /// `BeltSlicer.java:311` `controllerBE.inventory = null`: the controller's items leave with
    /// the returned list and its inventory starts over — a fresh `BeltInventory`, whose
    /// `beltMovementPositive` is false until it ticks.
    pub fn replace_belt_inventory(
        &mut self,
        dim: usize,
        controller: [i32; 3],
    ) -> Vec<crate::belt::Item> {
        let d = &mut self.dims[dim];
        let Some(belt) = d.belts.get_mut(&controller) else {
            return d
                .belt_hidden
                .remove(&controller)
                .map(|hidden| hidden.items)
                .unwrap_or_default();
        };
        let items = std::mem::take(&mut belt.items);
        belt.items = crate::belt::Inventory::fresh(Vec::new());
        d.belt_saved_changes.insert(controller);
        items.items
    }

    /// The belt whose controller will be `controller` takes `items` once its chain forms. An
    /// empty inventory is kept: its direction flag is part of what `BeltBlockEntity.write` saves
    /// (`BeltSlicer` lengthening a belt at its END keeps the controller's `BeltInventory`).
    pub fn reform_belt(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        items: crate::belt::Inventory,
        passengers: crate::belt::Passengers,
    ) {
        self.dims[dim].belt_saved.insert(
            controller,
            StagedBelt {
                items,
                length: None,
                passengers,
            },
        );
    }

    /// The segments whose `BeltBlockEntity.write` of `Controller`, `Index` and `Length` a change
    /// of the belt at `controller` touches, each with what it writes now (none: the segment is
    /// in no chain, `beltLength` 0) where its block entity isn't known to hold that: the
    /// controller, its chain, and the segments that still name it from before.
    pub fn take_belt_records(
        &mut self,
        dim: usize,
        controller: [i32; 3],
    ) -> Vec<([i32; 3], Option<crate::belt::SavedSegment>)> {
        let d = &self.dims[dim];
        let mut cells = vec![controller];
        if let Some(b) = d.belts.get(&controller) {
            cells.extend(b.chain.iter().filter(|p| **p != controller));
        }
        let stale: Vec<[i32; 3]> = d
            .belt_stale
            .iter()
            .filter(|(p, s)| s.controller == controller && !cells.contains(p))
            .map(|(p, _)| *p)
            .collect();
        cells.extend(stale);
        let records: Vec<_> = cells
            .into_iter()
            .filter(|p| {
                d.states
                    .get(p)
                    .and_then(|s| self.table.belt_segment(*s))
                    .is_some()
            })
            .map(|p| (p, self.saved_belt_segment(dim, p)))
            .filter(|(p, now)| d.belt_written.get(p) != Some(now))
            .collect();
        self.dims[dim].belt_written.extend(records.iter().copied());
        records
    }

    /// The kinetic parts whose block entities have fields to write: one that holds what the part has
    /// now gets none, unless its block keeps more than the part. The caller tells which it wrote
    /// ([`CreateWorld::kinetic_written`]).
    pub fn take_kinetic_changes(&mut self, dim: usize) -> std::collections::HashSet<[i32; 3]> {
        let k = &mut self.dims[dim].kinetics;
        let mut changed = k.take_saved_changes();
        changed.retain(|p| {
            !self.dims[dim].kinetics.is_held(*p)
                || matches!(
                    self.block_at(dim, *p),
                    Some(Block::WaterWheel | Block::LargeWaterWheel | Block::PoweredShaft)
                )
                || self.saved_valve_pointer(dim, *p).is_some()
                || self.saved_chain_signal(dim, *p).is_some()
        });
        changed
    }

    /// The block entities at `written` hold what their parts have now.
    pub fn kinetic_written(&mut self, dim: usize, written: &[[i32; 3]]) {
        for pos in written {
            self.dims[dim].kinetics.note_held(*pos);
        }
    }

    /// The block entity at `pos` was given data the world did not read.
    pub fn data_given(&mut self, dim: usize, pos: [i32; 3]) {
        if let Some(d) = self.dims.get_mut(dim) {
            d.belt_written.remove(&pos);
            d.kinetics.forget_held(pos);
        }
    }

    /// The block entity of the segment at `pos` holds `record` of its chain; none: what it holds
    /// is not known.
    pub fn belt_record_read(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        record: Option<crate::belt::SavedSegment>,
    ) {
        if let Some(d) = self.dims.get_mut(dim) {
            match record {
                Some(record) => d.belt_written.insert(pos, Some(record)),
                None => d.belt_written.remove(&pos),
            };
        }
    }

    /// `BeltBlockEntity.write`: save membership even for empty inventories.
    pub fn saved_belt_segment(
        &self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<crate::belt::SavedSegment> {
        let d = &self.dims[dim];
        if let Some(stale) = d.belt_stale.get(&pos) {
            return Some(*stale);
        }
        let controller = *d.belt_of.get(&pos)?;
        let b = d.belts.get(&controller)?;
        Some(crate::belt::SavedSegment {
            controller,
            index: b.chain.iter().position(|p| *p == pos)? as i32,
            length: b.chain.len() as i32,
        })
    }

    /// `BeltBlockEntity.read`: restore membership before restoring kinetic state.
    /// A loaded belt has a nonzero length and does not run `initBelt`/attachKinetics.
    ///
    /// The live [`Belt`] forms only once every segment of the saved chain is loaded, from
    /// whichever segment restores last: the controller's inventory waits in `belt_saved` until
    /// then, and a controller whose chain is not whole yet waits for it (`belt_waiting`).
    pub fn restore_belt_segment(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        saved: crate::belt::SavedSegment,
    ) {
        // `BeltBlock.java:563` caps the chain at 1,000 segments.
        if saved.length < 2
            || saved.length as usize > crate::belt::MAX_CHAIN_LENGTH
            || saved.index < 0
            || saved.index >= saved.length
            || !crate::sane::place(pos)
            || !crate::sane::place(saved.controller)
        {
            return;
        }
        let Some(state) = self.dims[dim].states.get(&pos).copied() else {
            return;
        };
        if self.table.belt_segment(state).is_none() {
            return;
        }
        // The segment's part needs its controller (`parts`), so the kinetic node registers as
        // the segment is placed; `belt_of` is the live belt's, so a controller waits for it.
        let d = &mut self.dims[dim];
        // What the block entity read, until a chain of its controller runs through it so.
        let formed = d.belts.get(&saved.controller).is_some_and(|b| {
            b.chain.get(saved.index as usize) == Some(&pos) && b.chain.len() as i32 == saved.length
        });
        if pos != saved.controller {
            d.belt_of.insert(pos, saved.controller);
        } else if !formed {
            d.belt_of.remove(&pos);
            d.belt_waiting.insert(pos, ());
        }
        if !formed {
            d.belt_stale.insert(pos, saved);
        }
        d.settings.entry(pos).or_default().belt = Some(saved.controller);
        self.form_restored_belt(dim, saved.controller, saved.length, false);
        // A controller still waiting may run its chain through this segment though the
        // segment names another (a belt joined from the side).
        for controller in std::mem::take(&mut self.dims[dim].belt_due) {
            let d = &mut self.dims[dim];
            let Some(own) = d.belt_stale.get(&controller) else {
                continue;
            };
            let (names, length) = (own.controller, own.length);
            if controller == saved.controller {
                if length != saved.length {
                    d.belt_due.insert(controller);
                }
            } else if names == controller {
                self.form_restored_belt(dim, controller, length, false);
            }
        }
        self.place(dim, pos, state, false);
    }

    /// Forms the belt of the saved `length` whose controller is `controller` when every one of
    /// its segments is loaded and it is not formed yet, giving it the inventory staged for the
    /// controller. Like `init_belt`, a belt that forms is journalled as changed.
    /// One that leads on past its `length` waits for its controller's turn
    /// ([`Self::saved_too_short`]), which says `as_read`.
    fn form_restored_belt(&mut self, dim: usize, controller: [i32; 3], length: i32, as_read: bool) {
        #[cfg(test)]
        {
            self.dims[dim].belt_walks += 1;
        }
        let d = &self.dims[dim];
        if d.belts.contains_key(&controller)
            || d.belt_stale
                .get(&controller)
                .is_some_and(|s| s.controller == controller && s.length != length)
        {
            return;
        }
        let (chain, _) = match self.saved_chain(dim, controller, length) {
            Ok((_, Some(at))) if !as_read => return self.await_belt(dim, controller, at),
            Ok(whole) => whole,
            Err(at) => return self.await_belt(dim, controller, at),
        };
        let Some(mut segment) = d
            .states
            .get(&controller)
            .and_then(|s| self.table.belt_segment(*s))
        else {
            return;
        };
        segment.part = crate::belt::Part::Start;
        let d = &mut self.dims[dim];
        for (index, p) in chain.iter().enumerate() {
            // A segment whose own block entity names another controller keeps it.
            let own = if d.belt_waiting.contains_key(p) {
                d.belt_stale.get(p).map_or(controller, |s| s.controller)
            } else {
                d.belt_of.get(p).copied().unwrap_or(controller)
            };
            if own != controller {
                continue;
            }
            d.belt_of.insert(*p, controller);
            d.belt_waiting.remove(p);
            if d.belt_stale.get(p).is_some_and(|s| {
                s.controller == controller && s.index == index as i32 && s.length == length
            }) {
                d.belt_stale.remove(p);
            }
            d.settings.entry(*p).or_default().belt = Some(controller);
        }
        let items = d.belt_saved.remove(&controller).unwrap_or_default().items;
        d.belts.insert(
            controller,
            Belt {
                chain,
                segment,
                items,
                passengers: crate::belt::Passengers::default(),
            },
        );
        d.belt_changes.push(controller);
    }

    /// The chain of the waiting controller at `controller` stops at `at`.
    fn await_belt(&mut self, dim: usize, controller: [i32; 3], at: [i32; 3]) {
        let d = &mut self.dims[dim];
        let own = d.belt_stale.get(&controller);
        if own.is_some_and(|s| s.controller == controller) {
            d.belt_awaited.insert((at, controller));
        }
    }

    /// What the turn of the belt controlled from `controller` (`BeltInventory.tick`, its items
    /// taken out for it) leaves, put back. Stacks put on it meanwhile, by another belt or by a
    /// machine asked in the turn, wait to go on, as `addItem` leaves them. A controller rewritten
    /// during its turn (by a machine over it) keeps them all in its block entity, as one
    /// rewritten between turns does. A belt broken during its turn ejects them
    /// (`BeltBlockEntity.destroy`'s `ejectAll`, which found them taken out) from `segment` of a
    /// belt of `length` turning at `rpm`: whether it did.
    pub fn belt_turn_done(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        mut items: crate::belt::Inventory,
        segment: crate::belt::Segment,
        length: i32,
        rpm: f32,
    ) -> bool {
        let d = &mut self.dims[dim];
        d.belt_turn = None;
        if let Some(b) = d.belts.get_mut(&controller) {
            let added = std::mem::replace(&mut b.items, items);
            b.items.absorb(added);
            return false;
        }
        if let Some(hidden) = d.belt_hidden.get_mut(&controller) {
            let added = std::mem::replace(hidden, items);
            hidden.absorb(added);
            return false;
        }
        let ejected = items.eject_all();
        let dropped = !ejected.is_empty();
        for item in ejected {
            d.belt_drops.push((controller, segment, length, item, rpm));
        }
        dropped
    }

    /// `BeltBlockEntity.read` of a controller's `Inventory`: a formed belt's items are replaced
    /// at once; one whose chain has not formed takes them when it does.
    pub fn read_belt_items(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        items: crate::belt::Inventory,
    ) {
        self.write_belt_items(dim, controller, items, None, false);
    }

    /// `BrassTunnelBlockEntity.read`: a placed tunnel's distribution state is replaced at once,
    /// but for `newItemArrived`, which is not saved; the assembly progress of the stack goes on
    /// with it when the stack stays. One not found yet takes it when it is.
    pub fn read_brass(&mut self, dim: usize, pos: [i32; 3], saved: crate::tunnel::SavedBrass) {
        let d = &mut self.dims[dim];
        match d.brass.get_mut(&pos) {
            Some(live) => {
                let mut read = crate::tunnel::Brass::from_saved(saved);
                read.new_item = live.new_item;
                if read.stack == live.stack {
                    read.stack_progress = live.stack_progress.take();
                }
                *live = read;
            }
            None => {
                d.brass_saved.insert(pos, saved);
            }
        }
    }

    /// `ChuteBlockEntity.read`'s `ItemPosition`, at once for a placed chute.
    pub fn read_chute(&mut self, dim: usize, pos: [i32; 3], at: f32) {
        let d = &mut self.dims[dim];
        match d.chutes.get_mut(&pos) {
            Some(live) => *live = at,
            None => {
                d.chute_saved.insert(pos, at);
            }
        }
    }

    /// `FunnelBlockEntity.read`'s `TransferCooldown` at game time `now`, at once for a placed
    /// funnel.
    pub fn read_funnel(&mut self, dim: usize, pos: [i32; 3], cooldown: u32, now: u64) {
        let due = crate::funnel::due_after(cooldown, now);
        let d = &mut self.dims[dim];
        match d.funnels.get_mut(&pos) {
            Some(live) => *live = due,
            None => {
                d.funnel_saved.insert(pos, due);
            }
        }
    }

    /// `MechanicalBearingBlockEntity.read`: a turning bearing takes the saved `Angle` at once.
    /// A placed bearing turning nothing reads no structure: the saved one is the world's
    /// elsewhere (Create's is an entity of its own). One not found yet takes all of `saved`.
    pub fn read_windmill(&mut self, dim: usize, pos: [i32; 3], saved: Windmill) {
        let d = &mut self.dims[dim];
        if let Some(live) = d.windmills.get_mut(&pos) {
            live.turn = saved.turn;
            d.windmill_changes.push(pos);
        } else if !d.states.contains_key(&pos) {
            d.windmill_saved.insert(pos, saved);
        }
    }

    /// `FluidTankBlockEntity.read`'s `Boiler` (`BoilerData.read`): a placed controller's boiler
    /// takes it at once, its engines and whistles counted again; a tank not found yet when it is.
    pub fn read_boiler(&mut self, dim: usize, pos: [i32; 3], saved: crate::steam::SavedBoiler) {
        let d = &mut self.dims[dim];
        let Some(controller) = d.tank_controller(pos) else {
            d.boiler_saved.insert(pos, saved);
            return;
        };
        if controller != pos {
            return;
        }
        let boiler = d.boilers.entry(pos).or_insert_with(|| SteamBoiler {
            data: crate::steam::Boiler::default(),
            engines: Vec::new(),
            whistles: Vec::new(),
            size: 0,
        });
        boiler.data = saved.read();
        d.boiler_load_checks.push(pos);
    }

    /// `HosePulleyBlockEntity.read`: a placed pulley's hose `Offset` and tank at once.
    pub fn read_hose(&mut self, dim: usize, pos: [i32; 3], saved: crate::plumbing::SavedHose) {
        let p = &mut self.dims[dim].plumbing;
        match p.hoses.get_mut(&pos) {
            Some(live) => {
                live.offset = saved.offset;
                live.tank = saved.tank;
                live.landed = saved.landed;
                p.hose_changes.push(pos);
            }
            None => {
                p.hose_saved.insert(pos, saved);
            }
        }
    }

    /// The pulley at `pos` whose hose was taken stands after all: it has one again, turning as its
    /// network does, for [`Self::read_hose`] to fill.
    pub fn stand_hose(&mut self, dim: usize, pos: [i32; 3]) {
        let speed = self.speed(dim, pos).unwrap_or(0.0);
        let p = &mut self.dims[dim].plumbing;
        p.hoses.entry(pos).or_default();
        if speed != 0.0 {
            p.hose_speeds.push((pos, speed));
        }
    }

    /// `CreativeFluidTankBlockEntity.read`: a placed tank's fluid at once, its tank's too when it
    /// is the controller (its shape is the world's); one not found yet takes `fluid` and `multi`
    /// when it is.
    pub fn read_creative_tank(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        fluid: Option<crate::tank::Fluid>,
        multi: Option<crate::tank::Multi>,
    ) {
        let d = &mut self.dims[dim];
        if !d.plumbing.creative.contains_key(&pos) {
            d.plumbing.creative_saved.insert(pos, fluid);
            if let Some(m) = multi {
                d.creative_tank_saved.insert(pos, m);
            }
            return;
        }
        if d.creative_tanks.multis.contains_key(&pos) {
            self.set_creative_fluid(dim, pos, fluid);
            return;
        }
        // Part of a tank, it has the tank's fluid; only an empty tank takes its own.
        let empty = |(_, m): ([i32; 3], &crate::tank::Multi)| m.tank.fluid.is_none();
        if fluid.is_some() && d.creative_tanks.get(pos).is_some_and(empty) {
            self.set_creative_fluid(dim, pos, fluid);
        }
    }

    /// `FluidTankBlockEntity.read` of a placed creative tank's `Window`: the tank it leads shows
    /// its windows or hides them. One not found yet takes it when it is.
    pub fn read_creative_window(&mut self, dim: usize, pos: [i32; 3], window: bool) {
        let d = &mut self.dims[dim];
        let Some(part) = d.creative_tanks.parts.get_mut(&pos) else {
            d.plumbing.creative_windows.insert(pos, window);
            return;
        };
        part.window = window;
        if let Some(m) = d.creative_tanks.multis.get_mut(&pos)
            && m.window != window
        {
            m.window = window;
            let blocks = crate::tank::blocks(pos, m.width, m.height);
            d.tank_states.extend(blocks);
            d.plumbing.creative_changes.push(pos);
        }
    }

    /// `MechanicalMixerBlockEntity.read`: a constructed mixer takes `running`, `runningTicks` and
    /// its `basinChecker`'s `NeedsUpdate` at once and keeps `processingTicks`, `currentRecipe` and
    /// `basinRemoved`, which `read` never touches; until its block loads, what it read.
    pub fn read_mixer(&mut self, dim: usize, pos: [i32; 3], saved: crate::basin::Mixer) {
        let d = &mut self.dims[dim];
        match d.mixers.get_mut(&pos) {
            Some(live) => {
                live.running = saved.running;
                live.running_ticks = saved.running_ticks;
                live.operator.checker = saved.operator.checker;
            }
            None => {
                d.mixer_saved.insert(pos, saved);
            }
        }
    }

    /// `PressingBehaviour.read`: a constructed press takes `running`, `mode`, `finished`,
    /// `runningTicks` and its `basinChecker`'s `NeedsUpdate` at once, a running one shown to its
    /// clients again, and keeps `currentRecipe` and `basinRemoved`, which `read` never touches;
    /// until its block loads, what it read.
    pub fn read_press(&mut self, dim: usize, pos: [i32; 3], saved: crate::press::Press) {
        let d = &mut self.dims[dim];
        match d.presses.get_mut(&pos) {
            Some(live) => {
                live.running = saved.running;
                live.mode = saved.mode;
                live.finished = saved.finished;
                live.ticks = saved.ticks;
                live.operator.checker = saved.operator.checker;
                if saved.running {
                    d.press_changes.push(pos);
                }
            }
            None => {
                d.press_saved.insert(pos, saved);
            }
        }
    }

    /// The basin operator at `pos` (`BasinOperatingBlockEntity`): the mixer's or the press's.
    pub fn basin_operator(
        &self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<&crate::basin_operator::Operator> {
        match self.dims[dim].mixers.get(&pos) {
            Some(m) => Some(&m.operator),
            None => self.dims[dim].presses.get(&pos).map(|p| &p.operator),
        }
    }

    /// The deployer at `pos` has a new block entity: its first `read` fills its player's hand and
    /// slots (`initHandler`), those of one that holds nothing yet.
    pub fn new_deployer(&mut self, dim: usize, pos: [i32; 3]) {
        if let Some(live) = self.dims[dim].deployers.get_mut(&pos)
            && live.held.is_none()
            && live.inventory.is_empty()
        {
            live.initialized = false;
        }
    }

    /// `DeployerBlockEntity.read`: a placed deployer takes `State`, `Mode`, `Timer`, `Powered`
    /// and `Owner` (when saved) at once. Its hand and inventory are its fake player's, which
    /// `read` fills only before the fake player exists (`deferredInventoryList`,
    /// `initHandler`). Its reach, fist bump and the rest are not read.
    pub fn read_deployer(&mut self, dim: usize, pos: [i32; 3], saved: crate::deployer::Deployer) {
        let d = &mut self.dims[dim];
        let Some(live) = d.deployers.get_mut(&pos) else {
            d.deployer_saved.insert(pos, saved);
            return;
        };
        live.state = saved.state;
        live.mode = saved.mode;
        live.timer = saved.timer;
        live.locked = saved.locked;
        if saved.owner.is_some() {
            live.owner = saved.owner;
        }
        if !live.initialized {
            live.held = saved.held;
            live.held_damage = saved.held_damage;
            live.held_components = saved.held_components;
            live.inventory = saved.inventory;
        }
        d.deployer_changes.push(pos);
    }

    /// `CrushingWheelControllerBlockEntity.read`: a placed controller's contents at once; the
    /// entity it holds stays.
    pub fn read_crusher(&mut self, dim: usize, pos: [i32; 3], saved: crate::crusher::Crusher) {
        let d = &mut self.dims[dim];
        let Some((live, _)) = d.crushers.get_mut(&pos) else {
            d.crusher_saved.insert(pos, saved);
            return;
        };
        let entity = live.entity;
        *live = crate::crusher::Crusher { entity, ..saved };
    }

    /// `BlazeBurnerBlockEntity.read`: a placed burner takes `fuelLevel`, `burnTimeRemaining` and
    /// `isCreative` at once, keeping its lazy tick and `stockKeeper`; its next tick shows its
    /// heat on its block if Create's would (`tick` → `updateBlockState`).
    pub fn read_burner(&mut self, dim: usize, pos: [i32; 3], saved: crate::burner::Burner) {
        let empty = self.dims[dim]
            .states
            .get(&pos)
            .and_then(|s| self.table.get(*s))
            .is_some_and(|(b, info)| {
                b == Block::BlazeBurner && info.heat == Some(crate::fan::Heat::None)
            });
        let d = &mut self.dims[dim];
        let Some(live) = d.burners.get_mut(&pos) else {
            // An empty burner has no block entity to read it (`newBlockEntity`).
            if !empty {
                d.burner_saved.insert(pos, (saved, false));
            }
            return;
        };
        live.fuel = saved.fuel;
        live.remaining = saved.remaining;
        live.creative = saved.creative;
        if live.burning() && !d.burning.contains(&pos) {
            d.burning.push(pos);
        }
        d.burner_checks.push(pos);
        d.burners_told.push(pos);
    }

    /// [`Self::read_burner`] of one that came with its column: it had a block entity when it was
    /// saved, so it has one also where its block shows an empty burner.
    pub fn load_burner(&mut self, dim: usize, pos: [i32; 3], saved: crate::burner::Burner) {
        let there = self.block_at(dim, pos) == Some(Block::BlazeBurner);
        let d = &mut self.dims[dim];
        if d.burners.contains_key(&pos) {
            self.read_burner(dim, pos, saved);
        } else if there {
            d.add_burner(pos, saved);
            d.burner_checks.push(pos);
        } else {
            d.burner_saved.insert(pos, (saved, true));
        }
    }

    /// `BlazeBurnerBlockEntity.applyCreativeFuel` on the burner at `pos`, whose block shows
    /// `shown`: the heat it holds now.
    pub fn creative_burner_fuel(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        shown: crate::fan::Heat,
    ) -> Option<crate::fan::Heat> {
        let d = &mut self.dims[dim];
        let next = d.burners.get_mut(&pos)?.creative_fuel(shown);
        d.burners_told.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        Some(next)
    }

    /// Items saved with belts in a column (`chunk_data_save`), for when their chains form.
    pub fn load_belt_items(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::belt::Inventory)>,
    ) {
        self.dims[dim].belt_saved.extend(saved.map(|(c, items)| {
            (
                c,
                StagedBelt {
                    items,
                    ..Default::default()
                },
            )
        }));
    }

    /// Extract from a live belt's segment, publishing only a committed, nonempty extraction.
    pub fn extract_belt_item(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        index: i32,
        amount: u8,
        simulate: bool,
    ) -> Option<(String, u8)> {
        let b = self.dims[dim].belts.get_mut(&controller)?;
        let out = b.items.extract_at(index, amount, simulate)?;
        if !simulate && out.1 > 0 {
            self.belt_mutated(dim, controller);
        }
        Some(out)
    }

    /// Take `count` of a live belt item and publish it, only if it still matches the caller's
    /// snapshot.
    pub fn take_belt_item_at(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        index: usize,
        expected: &crate::belt::Item,
        count: u8,
    ) -> bool {
        let Some(b) = self.dims[dim].belts.get_mut(&controller) else {
            return false;
        };
        let Some(item) = b.items.items.get_mut(index).filter(|i| *i == expected) else {
            return false;
        };
        item.count = item.count.saturating_sub(count);
        if item.count == 0 {
            b.items.items.remove(index);
        }
        self.belt_mutated(dim, controller);
        true
    }

    /// Queue a belt controller's client update and journal the change for saving.
    pub fn belt_mutated(&mut self, dim: usize, controller: [i32; 3]) {
        self.dims[dim].belt_changes.push(controller);
        self.belt_inventory_changed(dim, controller);
    }

    /// Journal a mutation of `BeltInventory.write`'s items or PositiveOrder.
    pub fn belt_inventory_changed(&mut self, dim: usize, controller: [i32; 3]) {
        self.dims[dim].belt_saved_changes.insert(controller);
    }

    /// Journal ordinary transport, each tick: the items are the same, elsewhere on the belt.
    pub fn belt_items_moved(&mut self, dim: usize, controller: [i32; 3]) {
        self.dims[dim].belt_moves.insert(controller);
    }

    /// `ItemHandlerBeltSegment.insertItem` inside a host transaction: `item` onto segment
    /// `index` from above while `canInsertAt` allows, told to no one until the commit.
    pub fn belt_tx_insert(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        index: i32,
        movement: crate::kinetics::Dir,
        item: crate::belt::Item,
    ) -> bool {
        let up = crate::kinetics::Dir::Up;
        if self.belt_can_insert(dim, controller, index, up, movement) != Some(true) {
            return false;
        }
        let Some(b) = self.dims[dim].belts.get_mut(&controller) else {
            return false;
        };
        b.items.add(item);
        true
    }

    /// `canInsertAtFromSide` of segment `index` of the belt `controller`, against its stacks as
    /// they stand: while its turn runs and another mod's machine over it is asked, those of the
    /// turn and what was put on since (which waits in `items` until the turn ends). None when no
    /// belt is controlled from there.
    pub fn belt_can_insert(
        &self,
        dim: usize,
        controller: [i32; 3],
        index: i32,
        side: crate::kinetics::Dir,
        movement: crate::kinetics::Dir,
    ) -> Option<bool> {
        let d = &self.dims[dim];
        let b = d.belts.get(&controller)?;
        Some(match &d.belt_turn {
            Some((c, live)) if *c == controller => {
                live.can_insert_with(&b.items, index, side, movement)
            }
            _ => b.items.can_insert_at_from_side(index, side, movement),
        })
    }

    /// `beltMovementPositive` of the belt `controller`, as it stands during its turn too.
    pub fn belt_positive(&self, dim: usize, controller: [i32; 3]) -> Option<bool> {
        let d = &self.dims[dim];
        match &d.belt_turn {
            Some((c, live)) if *c == controller => Some(live.positive),
            _ => d.belts.get(&controller).map(|b| b.items.positive),
        }
    }

    /// The belt `controller`'s stacks as they stand while another mod's machine over it is asked
    /// in its turn (`live`), or None once it has answered.
    pub fn set_belt_turn(&mut self, dim: usize, turn: Option<([i32; 3], crate::belt::Inventory)>) {
        self.dims[dim].belt_turn = turn;
    }

    /// `ItemHandlerBeltSegment.extractItem` inside a host transaction: up to `amount` split off
    /// the stack at segment `index`, told to no one until the commit.
    pub fn belt_tx_extract(
        &mut self,
        dim: usize,
        controller: [i32; 3],
        index: i32,
        amount: u8,
    ) -> Option<(String, u8)> {
        self.dims[dim]
            .belts
            .get_mut(&controller)?
            .items
            .extract_at(index, amount, false)
    }

    /// Consume inventory publications at the completed-tick boundary, before flushing columns.
    pub fn take_belt_saved_changes(&mut self, dim: usize) -> std::collections::HashSet<[i32; 3]> {
        std::mem::take(&mut self.dims[dim].belt_saved_changes)
    }

    /// The same of the belts whose items only moved.
    pub fn take_belt_moves(&mut self, dim: usize) -> std::collections::HashSet<[i32; 3]> {
        std::mem::take(&mut self.dims[dim].belt_moves)
    }

    /// The items of the belt whose controller is at `pos`, to save, also while its chain is not
    /// whole.
    pub fn belt_to_save(&self, dim: usize, pos: [i32; 3]) -> Option<crate::belt::Inventory> {
        let d = &self.dims[dim];
        let Some(belt) = d.belts.get(&pos) else {
            return Some(d.belt_saved.get(&pos)?.items.to_save());
        };
        let items = match self.tx_committed(dim, crate::journal::Store::Belt, pos) {
            Some(crate::journal::Image::Belt { items, .. }) => items,
            _ => &belt.items,
        };
        Some(items.to_save())
    }

    /// The belts whose controller is in a column, with their items, to save.
    pub fn column_belts(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::belt::Inventory)> {
        let d = &self.dims[dim];
        let inside = |c: &[i32; 3]| (c[0] >> 4, c[2] >> 4) == (cx, cz);
        let mut out: Vec<_> = d
            .belts
            .keys()
            .filter(|c| inside(c))
            .filter_map(|c| Some((*c, self.belt_to_save(dim, *c)?)))
            .collect();
        // A controller whose chain is not whole keeps its inventory (`BeltBlockEntity.write`).
        out.extend(
            d.belt_saved
                .iter()
                .filter(|(c, _)| {
                    inside(c)
                        && !d.belts.contains_key(*c)
                        && d.states
                            .get(*c)
                            .is_some_and(|s| self.table.belt_segment(*s).is_some())
                })
                .map(|(c, staged)| (*c, staged.items.to_save())),
        );
        out.sort_by_key(|(c, _)| *c);
        out
    }

    /// A windmill's sails were assembled (`assemble`): it generates from the next solve on.
    /// A mechanical bearing assembled what is in front of it: it turns at the network's speed,
    /// generating nothing.
    pub fn bearing_assembled(&mut self, dim: usize, pos: [i32; 3], w: Windmill) {
        let d = &mut self.dims[dim];
        d.windmills.insert(pos, w);
        d.windmill_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }

    pub fn windmill_assembled(&mut self, dim: usize, pos: [i32; 3], state: u32, w: Windmill) {
        let d = &mut self.dims[dim];
        let per_rpm = d.config.windmill_sails_per_rpm;
        let speed = crate::contraption::windmill_speed(w.sails, per_rpm, w.clockwise);
        d.windmills.insert(pos, w);
        d.windmill_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        self.set_settings(
            dim,
            pos,
            state,
            Settings {
                windmill: speed,
                ..old
            },
        );
    }

    /// A running windmill's direction was set (`onDirectionChanged` → `updateGeneratedRotation`):
    /// it generates its speed the other way. Nothing for a windmill not running.
    pub fn windmill_direction(&mut self, dim: usize, pos: [i32; 3], state: u32, clockwise: bool) {
        let d = &mut self.dims[dim];
        let Some(w) = d
            .windmills
            .get_mut(&pos)
            .filter(|w| w.kind == BearingKind::Windmill)
        else {
            return;
        };
        if w.clockwise == clockwise {
            return;
        }
        w.clockwise = clockwise;
        let per_rpm = d.config.windmill_sails_per_rpm;
        let speed = crate::contraption::windmill_speed(w.sails, per_rpm, clockwise);
        d.windmill_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        self.set_settings(
            dim,
            pos,
            state,
            Settings {
                windmill: speed,
                ..old
            },
        );
    }

    /// A windmill was taken apart (`disassemble`): its structure, to put back; it stops.
    pub fn windmill_disassembled(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        state: u32,
    ) -> Option<Windmill> {
        let d = &mut self.dims[dim];
        let w = d.windmills.remove(&pos)?;
        d.windmill_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        // A mechanical bearing turns at its network's speed, which goes on; a windmill's sails
        // stop generating (`updateGeneratedRotation` with none running). An addon hinge's
        // structure never set a network's speed.
        if matches!(w.kind, BearingKind::Mechanical | BearingKind::Hinge) {
            return Some(w);
        }
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        self.set_settings(
            dim,
            pos,
            state,
            Settings {
                windmill: 0.0,
                ..old
            },
        );
        Some(w)
    }

    /// An addon hinge's structure was read with its block entity: it goes on as saved, without
    /// marking the column unsaved. One already live at `pos` stays as it is.
    pub fn hinge_loaded(&mut self, dim: usize, pos: [i32; 3], w: Windmill) {
        let d = &mut self.dims[dim];
        if d.windmills.contains_key(&pos) {
            return;
        }
        d.windmills.insert(pos, w);
        d.windmill_changes.push(pos);
    }

    /// The addon block of a hinge at `pos` went at game time `now` while it held a structure:
    /// the structure is put back at the next safe turn, as a Create bearing's is, by the facing
    /// it kept and from where it stands now. False when it held none.
    pub fn hinge_removed(&mut self, dim: usize, pos: [i32; 3], now: i64) -> bool {
        let d = &mut self.dims[dim];
        let is_hinge = |w: &Windmill| w.kind == BearingKind::Hinge;
        if !d.windmills.get(&pos).is_some_and(is_hinge) {
            return false;
        }
        let Some(mut w) = d.windmills.remove(&pos) else {
            return false;
        };
        w.turn.settle(now);
        let facing = w.hinge.map(|h| h.facing);
        d.anchor_removed(pos, Structure::Bearing(facing, w));
        d.windmill_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        true
    }

    /// The end of `MechanicalBearingBlockEntity.tick` at game time `now`, the tick that assembled
    /// it included: the angle of the structure the bearing or windmill at `pos` holds steps at the
    /// speed it turns at ([`crate::bearing::Turn::step`]).
    pub fn bearing_ticked(&mut self, dim: usize, pos: [i32; 3], now: i64) {
        // An assembling windmill's `updateGeneratedRotation` ran first.
        self.flush_kinetic_callbacks(dim);
        let speed = self.speed(dim, pos).unwrap_or(0.0);
        let d = &mut self.dims[dim];
        if let Some(m) = d.windmills.get_mut(&pos) {
            if m.goes_on(now, speed, d.config.windmill_sails_per_rpm) {
                d.windmill_changes.push(pos);
            }
            m.turn.step(now);
        }
    }

    /// Windmills saved with a column, for when their bearings are found.
    pub fn load_windmills(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], Windmill)>,
    ) {
        self.dims[dim].windmill_saved.extend(saved);
    }

    /// The assembled windmills of a column, to save.
    pub fn column_windmills(&self, dim: usize, cx: i32, cz: i32) -> Vec<([i32; 3], Windmill)> {
        let mut out: Vec<_> = self.dims[dim]
            .windmills
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|(p, w)| (*p, w.clone()))
            .collect();
        out.sort_by_key(|(p, _)| *p);
        out
    }

    /// Fuel put in the burner at `pos` (`tryUpdateFuel`); true when it took it.
    pub fn fuel_burner(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        fuel: crate::burner::Fuel,
        time: i32,
        overflow: bool,
    ) -> bool {
        let d = &mut self.dims[dim];
        let Some(b) = d.burners.get_mut(&pos) else {
            return false;
        };
        if !b.try_fuel(fuel, time, overflow) {
            return false;
        }
        if !d.burning.contains(&pos) {
            d.burning.push(pos);
        }
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        true
    }

    /// `BlazeBurnerHandler.thrownEggsGetEatenByBurner`: the egg feeds the lit burner at `pos`
    /// (`crate::burner::munch`); none when no burner has a block entity there (an empty one).
    /// The heat it shows now.
    pub fn feed_burner_egg(&mut self, dim: usize, pos: [i32; 3]) -> Option<crate::fan::Heat> {
        let d = &mut self.dims[dim];
        let b = d.burners.get_mut(&pos)?;
        let before = b.heat();
        let heat = crate::burner::munch(b);
        if b.burning() && !d.burning.contains(&pos) {
            d.burning.push(pos);
        }
        if heat != before {
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
        Some(heat)
    }

    /// One tick of the burning burners: those whose tick sets their block's heat
    /// (`updateBlockState`), with that heat, for their block to show if it doesn't. A burner
    /// whose fuel ran out leaves the list.
    pub fn tick_burners(&mut self, dim: usize) -> Vec<([i32; 3], crate::fan::Heat)> {
        let d = &mut self.dims[dim];
        let mut shown = Vec::new();
        let mut changed = Vec::new();
        let burners = &mut d.burners;
        d.burning.retain(|pos| {
            let Some(b) = burners.get_mut(pos) else {
                return false;
            };
            let before = b.heat();
            if b.tick() {
                shown.push((*pos, b.heat()));
            }
            if b.heat() != before {
                changed.push((pos[0] >> 4, pos[2] >> 4));
            }
            b.burning()
        });
        d.unsaved.extend(changed);
        shown
    }

    /// The slots of the block at `pos` changed: the detectors looking at it (or at another
    /// block of its vault) look again. One test when no detector is in the dimension.
    pub fn detectors_contents_changed(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        if d.detectors.watching.is_empty() {
            return;
        }
        match d.vaults.inventory(pos) {
            Some(parts) => d.detectors.contents_changed(parts),
            None => d.detectors.contents_changed([pos]),
        }
    }

    /// Tanks whose contents changed this tick (`tank_changes`, read, not taken): the detectors
    /// looking at any of their blocks look again.
    pub fn detectors_tanks_changed(&mut self, dim: usize) {
        let d = &mut self.dims[dim];
        if d.detectors.watching.is_empty() || d.tank_changes.is_empty() {
            return;
        }
        for c in &d.tank_changes {
            match d.tanks.multis.get(c) {
                Some(m) => d
                    .detectors
                    .contents_changed(crate::tank::blocks(*c, m.width, m.height)),
                None => d.detectors.contents_changed([*c]),
            }
        }
    }

    /// A transmitter's input read (`transmit`): its receivers' new signals are queued, the column
    /// saved when it changed.
    pub fn link_transmit(&mut self, dim: usize, pos: [i32; 3], power: i32) {
        let d = &mut self.dims[dim];
        if d.links.links.get(&pos).is_some_and(|l| l.transmit != power) {
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
        let changed = d.links.transmit(pos, power);
        d.link_changes.extend(changed);
    }

    /// A player's controller buttons' frequencies pressed or released at `pos`
    /// (`receivePressed`): receivers whose signal changed update in the level's tick.
    pub fn controller_input(
        &mut self,
        dim: usize,
        player: u128,
        pos: [i32; 3],
        keys: &[crate::link::Key],
        pressed: bool,
    ) -> bool {
        let d = &mut self.dims[dim];
        // A newly pressed frequency heard by a receiver (`LINKED_CONTROLLER`).
        let heard = pressed
            && keys.iter().any(|k| {
                !d.controllers
                    .held
                    .iter()
                    .any(|h| h.player == player && h.key == *k)
                    && d.links.listened(k)
            });
        let changed = d
            .controllers
            .receive(&mut d.links, player, pos, keys, pressed);
        d.link_changes.extend(changed);
        heard
    }

    /// `LinkedControllerServerHandler.tick` of a level; whether any frequency is still held.
    pub fn tick_controllers(&mut self, dim: usize) -> bool {
        let d = &mut self.dims[dim];
        if d.controllers.is_empty() {
            return false;
        }
        let changed = d.controllers.tick(&mut d.links);
        d.link_changes.extend(changed);
        !d.controllers.is_empty()
    }

    /// A slot tuned (`setFrequency`).
    pub fn link_frequency(&mut self, dim: usize, pos: [i32; 3], first: bool, item: &str) {
        let d = &mut self.dims[dim];
        let changed = d.links.set_frequency(pos, first, item);
        d.link_changes.extend(changed);
        d.link_shown.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }

    /// Registers an addon virtual transmitter in `dim` and queues affected receivers.
    pub fn add_virtual_link(
        &mut self,
        dim: usize,
        id: u64,
        pos: [i32; 3],
        key: crate::link::Key,
        strength: i32,
    ) -> bool {
        let Some(d) = self.dims.get_mut(dim) else {
            return false;
        };
        let changed = d.links.add_virtual_with_strength(id, pos, key, strength);
        d.link_changes.extend(changed);
        true
    }

    /// Moves/updates an addon virtual transmitter in `dim` and queues affected receivers.
    pub fn update_virtual_link(
        &mut self,
        dim: usize,
        id: u64,
        pos: [i32; 3],
        strength: i32,
    ) -> bool {
        let Some(d) = self.dims.get_mut(dim) else {
            return false;
        };
        let Some(changed) = d.links.update_virtual(id, pos, strength) else {
            return false;
        };
        d.link_changes.extend(changed);
        true
    }

    /// Removes an addon virtual transmitter in `dim` and queues affected receivers.
    pub fn remove_virtual_link(&mut self, dim: usize, id: u64) -> bool {
        let Some(d) = self.dims.get_mut(dim) else {
            return false;
        };
        if !d.links.has_virtual(id) {
            return false;
        }
        let changed = d.links.remove_virtual(id);
        d.link_changes.extend(changed);
        true
    }

    /// Whether any loaded dimension has a transmitter on `key` (`hasAnyLoadedPower`).
    pub fn any_link_power(&self, key: &crate::link::Key) -> bool {
        self.dims.iter().any(|d| d.links.any_power(key))
    }

    /// A deployer's held stack or stroke changed: clients see it, its column is saved.
    pub fn set_deployer(&mut self, dim: usize, pos: [i32; 3], d: crate::deployer::Deployer) {
        let dd = &mut self.dims[dim];
        dd.deployers.insert(pos, d);
        dd.deployer_changes.push(pos);
        dd.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }

    pub fn load_brass(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::tunnel::SavedBrass)>,
    ) {
        self.dims[dim].brass_saved.extend(saved);
    }

    /// The brass tunnels of a column whose persisted state differs from a fresh tunnel
    /// (`BrassTunnelBlockEntity.write`: stack, entry side, progress, previous index, synced,
    /// connections, and selection mode), to save.
    pub fn column_brass(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::tunnel::SavedBrass)> {
        let mut out: Vec<_> = self.dims[dim]
            .brass
            .iter()
            .filter_map(|(p, b)| {
                if (p[0] >> 4, p[2] >> 4) != (cx, cz) {
                    return None;
                }
                let saved = match self.tx_committed(dim, crate::journal::Store::Tunnel, *p) {
                    Some(crate::journal::Image::Tunnel(b)) => b.to_saved(),
                    _ => b.to_saved(),
                };
                (!saved.is_default()).then_some((*p, saved))
            })
            .collect();
        out.sort_by_key(|e| e.0);
        out
    }

    pub fn load_deployers(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::deployer::Deployer)>,
    ) {
        self.dims[dim].deployer_saved.extend(saved);
    }

    /// The deployers of a column (`State`, `Timer`, `Reach`, the held stack), to save.
    pub fn column_deployers(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::deployer::Deployer)> {
        let mut out: Vec<_> = self.dims[dim]
            .deployers
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(
                |(p, d)| match self.tx_committed(dim, crate::journal::Store::Deployer, *p) {
                    Some(crate::journal::Image::Deployer(d)) => (*p, d.clone()),
                    _ => (*p, d.clone()),
                },
            )
            .collect();
        out.sort_by_key(|e| e.0);
        out
    }

    /// Chassis ranges set for `group`, saved with their columns.
    pub fn set_chassis_range(&mut self, dim: usize, group: &[[i32; 3]], range: i32) {
        let d = &mut self.dims[dim];
        for p in group {
            d.chassis_range.insert(*p, range);
            d.chassis_told.push(*p);
            d.unsaved.push((p[0] >> 4, p[2] >> 4));
        }
    }

    /// A basin's tanks changed: its mixer or press looks again, its clients are told, its
    /// column is saved.
    pub fn set_basin_fluids(&mut self, dim: usize, pos: [i32; 3], t: crate::basin::Tanks) {
        let d = &mut self.dims[dim];
        if t == crate::basin::Tanks::default() {
            d.basin_fluids.remove(&pos);
        } else {
            d.basin_fluids.insert(pos, t);
        }
        d.notify_basin_contents(pos);
        d.basin_changes.push(pos);
        d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }

    /// A diode left the world: its block entity goes; a set delay or count is saved no more.
    fn diode_removed(&mut self, dim: usize, pos: [i32; 3]) {
        let d = &mut self.dims[dim];
        if let Some(x) = d.diodes.remove(&pos) {
            if x.running {
                d.diode_running.retain(|p| *p != pos);
            }
            if x.state != 0 || x.max != x.kind.default_delay() {
                d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
            }
        }
    }

    /// `BrassDiodeBlockEntity.tick` for the diodes whose tick changes something: the ones whose
    /// block must change, with their new `powering` (`setBlockAndUpdate`). Diodes with nothing
    /// left to do leave the list.
    pub fn tick_diodes(&mut self, dim: usize) -> Vec<([i32; 3], bool)> {
        let d = &mut self.dims[dim];
        let mut out = Vec::new();
        let diodes = &mut d.diodes;
        d.diode_running.retain(|pos| {
            let Some(x) = diodes.get_mut(pos) else {
                return false;
            };
            if let Some(p) = x.tick() {
                out.push((*pos, p));
            }
            x.running = !x.idle();
            x.running
        });
        out
    }

    /// The delay set on a diode's value box (`ScrollValueBehaviour.setValue`); its column is
    /// saved.
    pub fn set_diode_delay(&mut self, dim: usize, pos: [i32; 3], value: i32) -> Option<i32> {
        let d = &mut self.dims[dim];
        let x = d.diodes.get_mut(&pos)?;
        if x.set_delay(value) {
            if !x.running && !x.idle() {
                x.running = true;
                d.diode_running.push(pos);
            }
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
        Some(x.max)
    }

    pub fn load_diodes(&mut self, dim: usize, saved: impl Iterator<Item = ([i32; 3], (i32, i32))>) {
        self.dims[dim].diode_saved.extend(saved);
    }

    /// `BrassDiodeBlockEntity.read` (`State`, and the delay's `ScrollValue`): a placed diode
    /// takes them at once, one not found yet when it is.
    pub fn read_diode(&mut self, dim: usize, pos: [i32; 3], state: i32, max: i32) {
        let d = &mut self.dims[dim];
        let Some(x) = d.diodes.get_mut(&pos) else {
            d.diode_saved.insert(pos, (state, max));
            return;
        };
        x.set_delay(max);
        x.state = state.clamp(0, x.max);
        if !x.running && !x.idle() {
            x.running = true;
            d.diode_running.push(pos);
        }
        d.diode_checks.push((pos, crate::diode::PLACED_DELAY));
    }

    /// The diodes of a column not at rest at their default delay (`BrassDiodeBlockEntity.write`:
    /// `State`, and the delay), to save.
    pub fn column_diodes(&self, dim: usize, cx: i32, cz: i32) -> Vec<([i32; 3], i32, i32)> {
        let mut out: Vec<_> = self.dims[dim]
            .diodes
            .iter()
            .filter(|(p, x)| {
                (p[0] >> 4, p[2] >> 4) == (cx, cz)
                    && (x.state != 0 || x.max != x.kind.default_delay())
            })
            .map(|(p, x)| (*p, x.state, x.max))
            .collect();
        out.sort_by_key(|e| e.0);
        out
    }

    /// The Create block at `pos` as this world last saw it, for blocks it keeps.
    pub fn block_at(&self, dim: usize, pos: [i32; 3]) -> Option<Block> {
        let state = *self.dims.get(dim)?.states.get(&pos)?;
        self.table.get(state).map(|(b, _)| b)
    }

    /// The Create state at `pos` as this world last saw it, for blocks it keeps.
    pub fn state_at(&self, dim: usize, pos: [i32; 3]) -> Option<u32> {
        self.dims.get(dim)?.states.get(&pos).copied()
    }

    pub fn load_links(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], (crate::link::Key, i32))>,
    ) {
        self.dims[dim].link_saved.extend(saved);
    }

    /// `EjectorBlockEntity.read`: a placed ejector takes `e`'s launcher, state, lid, `Powered`,
    /// launched items (new stacks, so none is the one it tracked: `trackedItem` is compared by
    /// identity, `EjectorBlockEntity.java:314`) and early target at once, keeping its pending
    /// launch and scan cooldown; one not found yet takes `e` when it is.
    pub fn read_ejector(&mut self, dim: usize, pos: [i32; 3], e: crate::ejector::Ejector) {
        let d = &mut self.dims[dim];
        match d.ejectors.get_mut(&pos) {
            Some(live) => {
                live.launcher = e.launcher;
                live.state = e.state;
                live.lid = e.lid;
                live.powered = e.powered;
                live.max_stack = e.max_stack;
                live.early = e.early;
                live.tracked = None;
                live.flying = e
                    .flying
                    .into_iter()
                    .map(|mut f| {
                        f.id = live.next_id;
                        live.next_id = live.next_id.wrapping_add(1);
                        f
                    })
                    .collect();
                d.ejector_changes.push(pos);
            }
            None => {
                d.ejector_saved.insert(pos, e);
            }
        }
    }

    /// `RedstoneLinkBlockEntity.read`: a placed link takes its frequencies and `Transmit` at
    /// once, leaving its network for the new one; one not found yet when it is.
    pub fn read_link(&mut self, dim: usize, pos: [i32; 3], key: crate::link::Key, transmit: i32) {
        let d = &mut self.dims[dim];
        let Some(live) = d.links.links.get(&pos).cloned() else {
            d.link_saved.insert(pos, (key, transmit));
            return;
        };
        let mut changed = d.links.remove(pos);
        changed.extend(d.links.add(
            pos,
            crate::link::Link {
                key,
                transmit,
                ..live
            },
        ));
        d.link_changes.extend(changed);
        d.link_shown.push(pos);
    }

    /// The links of a column (`LinkBehaviour.write`: frequencies; `Transmit`), to save.
    pub fn column_links(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::link::Key, i32)> {
        let mut out: Vec<_> = self.dims[dim]
            .links
            .links
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|(p, l)| (*p, l.key.clone(), l.transmit))
            .collect();
        out.sort_by_key(|e| e.0);
        out
    }

    pub fn load_burners(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::burner::Burner)>,
    ) {
        let saved = saved.map(|(pos, b)| (pos, (b, true)));
        self.dims[dim].burner_saved.extend(saved);
    }

    /// The burners of a column, to save: each writes its fuel or that it is creative
    /// (`BlazeBurnerBlockEntity.write`), one without fuel too.
    pub fn column_burners(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::burner::Burner)> {
        let mut out: Vec<_> = self.dims[dim]
            .burners
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|(p, b)| (*p, *b))
            .collect();
        out.sort_by_key(|(p, _)| *p);
        out
    }

    /// A controller's crushing speed (`updateSpeed`): it ticks while not 0.
    pub fn set_crusher_speed(&mut self, dim: usize, pos: [i32; 3], speed: f32) {
        let d = &mut self.dims[dim];
        let Some(c) = d.crushers.get_mut(&pos) else {
            return;
        };
        c.1 = speed;
        d.running_crushers.retain(|p| *p != pos);
        if speed != 0.0 {
            d.running_crushers.push(pos);
        }
    }

    /// Controller contents saved with a column, for when their controllers are found.
    pub fn load_crushers(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::crusher::Crusher)>,
    ) {
        self.dims[dim].crusher_saved.extend(saved);
    }

    /// The controllers of a column that hold something, to save.
    pub fn column_crushers(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::crusher::Crusher)> {
        let mut out: Vec<_> = self.dims[dim]
            .crushers
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(
                |(p, c)| match self.tx_committed(dim, crate::journal::Store::Crusher, *p) {
                    Some(crate::journal::Image::Crusher(c)) => (*p, c.clone()),
                    _ => (*p, c.0.clone()),
                },
            )
            .filter(|(_, c)| !c.slots.is_empty())
            .collect();
        out.sort_by_key(|(p, _)| *p);
        out
    }

    /// Trains saved: each gets a fresh id, and legacy trains without a key get one using `salt`.
    pub fn load_trains(&mut self, saved: Vec<TrainOnTrack>, salt: u64) -> Vec<u32> {
        self.railway.load_trains(saved, salt)
    }

    /// FluidTankBlockEntity.read state staged until each column member is found.
    pub fn load_tanks(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::tank::SavedTank)>,
    ) {
        self.dims[dim].tank_saved.extend(saved);
    }

    /// `FluidTankBlockEntity.read` of a placed tank: its windows and a controller's contents
    /// change at once (its shape is the world's); a tank not found yet takes all of `saved` when
    /// it is. A turned copy may be led by another block than the one saved with the fluid: it pours
    /// into its tank, as a controller's joining another's does.
    pub fn read_tank(&mut self, dim: usize, pos: [i32; 3], mut saved: crate::tank::SavedTank) {
        let d = &mut self.dims[dim];
        let a_block = d.tanks.a_block;
        if let Some(m) = &mut saved.multi {
            m.tank.truncate(m.capacity(a_block));
        }
        let Some(part) = d.tanks.parts.get_mut(&pos) else {
            d.tank_saved.insert(pos, saved);
            return;
        };
        part.window = saved.part.window;
        if let Some(live) = d.tanks.multis.get_mut(&pos) {
            if live.window != saved.part.window {
                live.window = saved.part.window;
                (d.tank_states).extend(crate::tank::blocks(pos, live.width, live.height));
            }
            if let Some(m) = saved.multi {
                live.tank = m.tank;
            }
            d.tank_changes.push(pos);
        } else if let Some(m) = saved.multi
            && let Some(fluid) = m.tank.fluid
        {
            let lead = part.controller;
            if let Some(live) = d.tanks.multis.get_mut(&lead) {
                let capacity = live.capacity(a_block);
                live.tank.fill_amount(fluid, m.tank.amount, capacity);
                d.tank_changes.push(lead);
            }
        }
    }

    /// FluidTankBlockEntity.write for every column member, including pending connectivity.
    pub fn column_tanks(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::tank::SavedTank)> {
        let mut out: Vec<_> = self.dims[dim]
            .tanks
            .parts
            .keys()
            .filter(|p| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .filter_map(|p| self.dims[dim].tanks.saved(*p).map(|saved| (*p, saved)))
            .map(|(p, mut saved)| {
                if let (Some(m), Some(crate::journal::Image::Tank(tank, _))) = (
                    saved.multi.as_mut(),
                    self.tx_committed(dim, crate::journal::Store::Tank, p),
                ) {
                    m.tank = *tank;
                }
                (p, saved)
            })
            .collect();
        out.sort_by_key(|(p, _)| *p);
        out
    }

    /// `FluidTankBlockEntity.read`: the boiler data saved with a column's tank controllers.
    pub fn load_boilers(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::steam::SavedBoiler)>,
    ) {
        self.dims[dim].boiler_saved.extend(saved);
    }

    /// `FluidTankBlockEntity.write`: the boiler data of a column's tank controllers.
    pub fn column_boilers(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::steam::SavedBoiler)> {
        let mut out: Vec<_> = self.dims[dim]
            .boilers
            .iter()
            .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|(p, b)| (*p, b.data.saved()))
            .collect();
        out.sort_by_key(|(p, _)| *p);
        out
    }

    /// A water wheel's flow score (`WaterWheelBlockEntity.flowScore`), which its block entity
    /// writes (`FlowScore`) and reads back before its first tick.
    pub fn wheel_flow(&self, dim: usize, pos: [i32; 3]) -> Option<i8> {
        Some(self.dims[dim].settings.get(&pos)?.flow)
    }

    /// `WaterWheelBlockEntity.read`: the saved flow score is the wheel's field again, without
    /// an attachment or a speed-change notification (its first tick attaches it).
    pub fn restore_wheel_flow(&mut self, dim: usize, pos: [i32; 3], score: i32) {
        self.read_settings(dim, pos, |s| s.flow = score as i8);
    }

    /// `PoweredShaftBlockEntity.read`: the saved engine and its power are the shaft's fields
    /// again, before its first tick (`updateGeneratedRotation` is not run here).
    pub fn restore_shaft_steam(&mut self, dim: usize, pos: [i32; 3], out: crate::steam::Output) {
        self.read_settings(dim, pos, |s| s.steam = out);
    }

    /// A block entity setting read back with it: the part follows, without detaching or
    /// notifying as a runtime change does (`KineticBlockEntity.read`).
    fn read_settings(&mut self, dim: usize, pos: [i32; 3], update: impl FnOnce(&mut Settings)) {
        let d = &mut self.dims[dim];
        let settings = {
            let s = d.settings.entry(pos).or_default();
            update(s);
            *s
        };
        let Some((block, info)) = d.states.get(&pos).and_then(|state| self.table.get(*state))
        else {
            return;
        };
        if let Some(part) = parts_with(block, info, &settings, &d.config.stress) {
            d.kinetics.read_part(pos, part);
        }
    }

    /// Another mod's pump at `pos` turns by itself at `rpm`, joined to no network.
    pub fn set_own_speed(&mut self, dim: usize, pos: [i32; 3], rpm: f32) {
        let d = &self.dims[dim];
        let Some(&state) = d.states.get(&pos) else {
            return;
        };
        let old = d.settings.get(&pos).copied().unwrap_or_default();
        let own_speed = Some(rpm);
        if old.own_speed != own_speed {
            self.set_settings(dim, pos, state, Settings { own_speed, ..old });
        } else {
            // Turned to another axis, it was stopped (`clearKineticInformation`).
            self.dims[dim].kinetics.generate_again(pos);
        }
    }

    /// [`Self::set_own_speed`] as its block entity loads.
    pub fn load_own_speed(&mut self, dim: usize, pos: [i32; 3], rpm: f32) {
        self.read_settings(dim, pos, |s| s.own_speed = Some(rpm));
    }

    /// Creative tanks' sizes saved with a column (by controller).
    pub fn load_creative_tanks(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::tank::Multi)>,
    ) {
        self.dims[dim].creative_tank_saved.extend(saved);
    }

    /// The controllers of a column's creative tanks bigger than a block or without windows, to
    /// save (their fluid is saved with each block).
    pub fn column_creative_tanks(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::tank::Multi)> {
        let mut out: Vec<_> = self.dims[dim]
            .creative_tanks
            .multis
            .iter()
            .filter(|(p, m)| {
                (p[0] >> 4, p[2] >> 4) == (cx, cz) && (m.width, m.height, m.window) != (1, 1, true)
            })
            .map(|(p, m)| (*p, *m))
            .collect();
        out.sort_by_key(|(p, _)| *p);
        out
    }

    /// Creative tank blocks whose part changed: each takes its tank's fluid, its state, drawing
    /// and boiler follow, its column is saved again unless just loaded.
    fn creative_tanks_touched(&mut self, dim: usize, save: bool) {
        let d = &mut self.dims[dim];
        let cleared = std::mem::take(&mut d.creative_tanks.cleared);
        d.clear_boilers(cleared);
        for p in std::mem::take(&mut d.creative_tanks.touched) {
            if let Some((_, m)) = d.creative_tanks.get(p) {
                let fluid = m.tank.fluid;
                d.plumbing.creative.insert(p, fluid);
            }
            d.plumbing.creative_changes.push(p);
            d.tank_states.push(p);
            d.boiler_checks.push(p);
            if save {
                d.unsaved.push((p[0] >> 4, p[2] >> 4));
            }
        }
    }

    /// The creative tank the block at `pos` is part of: its controller and tank.
    pub fn creative_tank(
        &self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<([i32; 3], crate::tank::Multi)> {
        self.dims[dim].creative_tanks.get(pos).map(|(c, m)| (c, *m))
    }

    /// `CreativeSmartFluidTank.setContainedFluid` on the creative tank of the block at `pos`:
    /// each of its blocks gives `fluid` (none: empty). Whether it changed.
    pub fn set_creative_fluid(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        fluid: Option<crate::tank::Fluid>,
    ) -> bool {
        let d = &mut self.dims[dim];
        let Some((c, m)) = d.creative_tanks.get_mut(pos) else {
            return false;
        };
        if m.tank.fluid == fluid {
            return false;
        }
        m.tank.fluid = fluid;
        let (w, h) = (m.width, m.height);
        for p in crate::tank::blocks(c, w, h) {
            if let Some(f) = d.plumbing.creative.get_mut(&p) {
                *f = fluid;
                d.plumbing.creative_changes.push(p);
                d.analog_checks.push(p);
            }
            d.unsaved.push((p[0] >> 4, p[2] >> 4));
        }
        true
    }

    /// Tank blocks whose part changed (formed, split or loaded): their states, drawing and
    /// boilers follow, and their columns are saved again unless just loaded
    /// (`removeController`'s `boiler.clear()` for blocks split off).
    fn tanks_touched(&mut self, dim: usize, save: bool) {
        let d = &mut self.dims[dim];
        let cleared = std::mem::take(&mut d.tanks.cleared);
        d.clear_boilers(cleared);
        for p in d.tanks.touched.drain(..) {
            d.tank_changes.push(p);
            d.tank_forced.push(p);
            d.tank_states.push(p);
            d.boiler_checks.push(p);
            if save {
                d.unsaved.push((p[0] >> 4, p[2] >> 4));
            }
        }
    }

    /// The tank the block at `pos` is part of: its controller and tank.
    pub fn tank(&self, dim: usize, pos: [i32; 3]) -> Option<([i32; 3], crate::tank::Multi)> {
        self.dims[dim].tanks.get(pos).map(|(c, m)| (c, *m))
    }

    /// `FluidTankBlock.onWrenched` (`toggleWindows`): the tank at `pos` shows its windows or hides
    /// them, unless it is an active boiler. Whether it changed.
    pub fn toggle_tank_windows(&mut self, dim: usize, pos: [i32; 3]) -> bool {
        let d = &mut self.dims[dim];
        if d.boiler_of(pos).is_some_and(|b| b.data.is_active()) {
            return false;
        }
        if let Some((c, m)) = d.creative_tanks.get_mut(pos) {
            m.window = !m.window;
            let (width, height) = (m.width, m.height);
            d.tank_states.extend(crate::tank::blocks(c, width, height));
            d.plumbing.creative_changes.push(c);
            d.unsaved.push((c[0] >> 4, c[2] >> 4));
            return true;
        }
        let Some((c, m)) = d.tanks.get_mut(pos) else {
            return false;
        };
        m.window = !m.window;
        let (width, height) = (m.width, m.height);
        d.tank_states.extend(crate::tank::blocks(c, width, height));
        d.tank_changes.push(c);
        d.unsaved.push((c[0] >> 4, c[2] >> 4));
        true
    }

    /// The `top`, `bottom` and `shape` the tank block at `pos` should have.
    pub fn tank_shape(&self, dim: usize, pos: [i32; 3]) -> Option<crate::tank::BlockShape> {
        let d = &self.dims[dim];
        d.tanks
            .block_shape(pos)
            .or_else(|| d.creative_tanks.block_shape(pos))
    }

    /// Tank blocks whose states must follow their tank, each once.
    pub fn take_tank_states(&mut self, dim: usize) -> Vec<[i32; 3]> {
        let d = &mut self.dims[dim];
        if d.tank_states.is_empty() {
            return Vec::new();
        }
        let mut v = std::mem::take(&mut d.tank_states);
        v.sort();
        v.dedup();
        v
    }

    /// The tank of the block at `pos` set to `tank` (a bucket used on it).
    pub fn set_tank(&mut self, dim: usize, pos: [i32; 3], tank: crate::tank::Tank) {
        let d = &mut self.dims[dim];
        let Some((c, m)) = d.tanks.get_mut(pos) else {
            return;
        };
        m.tank = tank;
        d.tank_changes.push(c);
        d.unsaved.push((c[0] >> 4, c[2] >> 4));
    }

    /// Fluid poured into the tank of the block at `pos` (`FluidTank.fill`): what it took.
    pub fn fill_tank(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        fluid: crate::tank::Fluid,
        amount: u32,
    ) -> u32 {
        let d = &mut self.dims[dim];
        let a_block = d.tanks.a_block;
        let Some((c, m)) = d.tanks.get_mut(pos) else {
            return 0;
        };
        let capacity = m.capacity(a_block);
        let took = m.tank.fill_amount(fluid, amount, capacity);
        if took > 0 {
            d.tank_changes.push(c);
            d.unsaved.push((c[0] >> 4, c[2] >> 4));
        }
        took
    }

    /// Fluid drawn from the tank of the block at `pos` (`FluidTank.drain`): what came out.
    pub fn drain_tank(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        amount: u32,
    ) -> Option<(crate::tank::Fluid, u32)> {
        let d = &mut self.dims[dim];
        let (c, m) = d.tanks.get_mut(pos)?;
        let out = m.tank.drain_amount(amount);
        if out.is_some() {
            d.tank_changes.push(c);
            d.unsaved.push((c[0] >> 4, c[2] >> 4));
        }
        out
    }

    /// The way the steam engine of `state` points (`SteamEngineBlock.getFacing`), if it is one.
    fn engine_of(&self, state: Option<u32>) -> Option<crate::kinetics::Dir> {
        match self.table.get(state?)? {
            (Block::SteamEngine, info) => engine_facing(info),
            _ => None,
        }
    }

    /// The way the steam engine at `pos` points, if there is one.
    pub fn engine_at(&self, dim: usize, pos: [i32; 3]) -> Option<crate::kinetics::Dir> {
        self.engine_of(self.dims[dim].states.get(&pos).copied())
    }

    /// `SteamEngineBlock.onRemove` (or turned away): its tank's boiler counts again, its shaft is
    /// looked at, and it stops driving it (`PoweredShaftBlockEntity.remove`).
    fn engine_removed(&mut self, dim: usize, pos: [i32; 3], connected: crate::kinetics::Dir) {
        let d = &mut self.dims[dim];
        let o = connected.opposite().offset();
        d.boiler_checks
            .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
        d.engine_shafts
            .push(crate::steam::shaft_pos(pos, connected));
        self.stop_engine(dim, pos);
    }

    /// The shaft the engine at `engine` drives, if any, is let go and stops.
    fn stop_engine(&mut self, dim: usize, engine: [i32; 3]) {
        let d = &mut self.dims[dim];
        let Some(shaft) = d
            .shaft_engine
            .iter()
            .find(|(_, e)| **e == engine)
            .map(|(s, _)| *s)
        else {
            return;
        };
        d.shaft_engine.remove(&shaft);
        let stopped = crate::steam::Output {
            direction: 0,
            efficiency: 0.0,
        };
        self.set_shaft_output(dim, shaft, stopped);
    }

    /// The axis and speed of the powered shaft the steam engine at `engine` moves on (`getShaft`):
    /// none while another engine drives it (`canBePoweredBy`).
    pub fn engine_shaft(
        &self,
        dim: usize,
        engine: [i32; 3],
    ) -> Option<(crate::kinetics::Axis, f32)> {
        let shaft = crate::steam::shaft_pos(engine, self.engine_at(dim, engine)?);
        let d = &self.dims[dim];
        let (block, info) = self.table.get(*d.states.get(&shaft)?)?;
        let its = d.shaft_engine.get(&shaft).is_none_or(|e| *e == engine);
        (block == Block::PoweredShaft && its)
            .then_some((info.axis?, self.speed(dim, shaft).unwrap_or(0.0)))
    }

    /// What drives the powered shaft at `pos` (its engine's direction and efficiency).
    pub fn shaft_steam(&self, dim: usize, pos: [i32; 3]) -> crate::steam::Output {
        self.dims[dim]
            .settings
            .get(&pos)
            .map(|s| s.steam)
            .unwrap_or_default()
    }

    /// A powered shaft's engine output, re-placed when it changed (`PoweredShaftBlockEntity
    /// .update`: `updateGeneratedRotation`).
    fn set_shaft_output(&mut self, dim: usize, shaft: [i32; 3], out: crate::steam::Output) {
        let d = &mut self.dims[dim];
        let Some(&state) = d.states.get(&shaft) else {
            return;
        };
        let old = d.settings.get(&shaft).copied().unwrap_or_default();
        if old.steam.differs(&out) {
            self.set_settings(dim, shaft, state, Settings { steam: out, ..old });
        }
    }

    /// `FluidTankBlock.updateShape` of tank block `tank`, told by its neighbour on side `from`,
    /// `same_block` when that neighbour is the tank's own block: from below and another block,
    /// the boiler reads its heat again (`updateBoilerTemperature`). The game calls it on each
    /// write that updates shapes, and the glue for each cell a moving structure takes out under
    /// a tank (`Contraption.removeBlocksFromWorld`'s `markAndNotifyBlock`); no other neighbour's
    /// change reads the heat.
    pub fn tank_shape_updated(
        &mut self,
        dim: usize,
        tank: [i32; 3],
        from: crate::kinetics::Dir,
        same_block: bool,
    ) {
        if from == crate::kinetics::Dir::Down && !same_block {
            self.boiler_heat_changed(dim, tank);
        }
    }

    /// Something under the boiler at `tank` changed: its heat is read again
    /// (`updateBoilerTemperature`, only for an active boiler).
    fn boiler_heat_changed(&mut self, dim: usize, tank: [i32; 3]) {
        let d = &mut self.dims[dim];
        let Some(tank) = d.tank_controller(tank) else {
            return;
        };
        if let Some(b) = d.boilers.get_mut(&tank) {
            b.data.needs_heat_level_update = true;
            // Told once per write under it, perhaps many times before the boiler ticks (or
            // while the server is frozen): kept once.
            if !d.boiler_heat_checks.contains(&tank) {
                d.boiler_heat_checks.push(tank);
            }
        }
    }

    /// `updateBoilerState` for the tank blocks to look at, by their controller: the engines on
    /// every block of the tank counted (`BoilerData.evaluate`, `notifyUpdate` when they
    /// changed); a tank without engines is no boiler, a new boiler loses its windows
    /// (`setWindows(false)`), and engines no longer on a boiler stop their shafts.
    ///
    /// A tank only loaded (or whose boiler data was read) is counted the same, but isn't
    /// evaluated in Create: its heat is read again only if it was saved still to be read, or if
    /// it was saved without a boiler (a creative tank, before the port made one of it).
    pub fn evaluate_boilers(&mut self, dim: usize) {
        let d = &mut self.dims[dim];
        if d.boiler_checks.is_empty() && d.boiler_load_checks.is_empty() {
            return;
        }
        // `(pos, loaded)`, a position both placed and loaded counted as placed.
        let mut checks: Vec<([i32; 3], bool)> = std::mem::take(&mut d.boiler_checks)
            .into_iter()
            .map(|p| (p, false))
            .chain(
                std::mem::take(&mut d.boiler_load_checks)
                    .into_iter()
                    .map(|p| (p, true)),
            )
            .collect();
        checks.sort();
        checks.dedup_by_key(|c| c.0);
        let mut stopped = Vec::new();
        for (p, loaded) in checks {
            let controller = self.dims[dim].tank_controller(p);
            // A boiler whose tank went or joined another (`BoilerData.clear`).
            if controller != Some(p)
                && let Some(b) = self.dims[dim].boilers.remove(&p)
            {
                self.dims[dim].unsaved.push((p[0] >> 4, p[2] >> 4));
                stopped.extend(b.engines);
                self.dims[dim]
                    .plumbing
                    .sound_checks
                    .extend_from_slice(&b.whistles);
            }
            let Some(c) = controller else {
                continue;
            };
            let Some(m) = self.dims[dim].led_tank(c).copied() else {
                continue;
            };
            let d = &self.dims[dim];
            let creative = d.creative_tanks.multis.contains_key(&c);
            let parts = if creative {
                &d.creative_tanks.parts
            } else {
                &d.tanks.parts
            };
            let engines = crate::steam::attached_engines(
                crate::tank::blocks(c, m.width, m.height).filter(|q| parts.contains_key(q)),
                |q| self.engine_at(dim, q),
            );
            let whistles = crate::steam::attached_whistles(
                crate::tank::blocks(c, m.width, m.height).filter(|q| parts.contains_key(q)),
                |q| self.whistle_at(dim, q),
            );
            // Loaded before a column beside it: the engines saved there still count.
            let saved = (self.dims[dim].boilers.get(&c))
                .filter(|_| loaded && !self.tank_surroundings_loaded(dim, c, m))
                .map_or((0, 0), |b| {
                    (b.data.attached_engines, b.data.attached_whistles)
                });
            let count = (
                saved.0.max(engines.len() as i32),
                saved.1.max(whistles.len() as i32),
            );
            let d = &mut self.dims[dim];
            if count == (0, 0) {
                if let Some(b) = d.boilers.remove(&c) {
                    d.unsaved.push((c[0] >> 4, c[2] >> 4));
                    stopped.extend(b.engines);
                    d.plumbing.sound_checks.extend_from_slice(&b.whistles);
                }
                continue;
            }
            let unread = !d.boilers.contains_key(&c);
            let b = d.boilers.entry(c).or_default();
            let was_active = b.data.is_active();
            let attached = (b.data.attached_engines, b.data.attached_whistles);
            stopped.extend(b.engines.iter().filter(|e| !engines.contains(e)).copied());
            d.plumbing.sound_checks.extend_from_slice(&b.whistles);
            d.plumbing.sound_checks.extend_from_slice(&whistles);
            b.size = m.blocks();
            (b.data.attached_engines, b.data.attached_whistles) = count;
            if !loaded || unread {
                b.data.needs_heat_level_update = true;
            }
            let changed = attached != (b.data.attached_engines, b.data.attached_whistles);
            b.engines = engines;
            b.whistles = whistles;
            if b.data.needs_heat_level_update {
                d.boiler_heat_checks.push(c);
            }
            if changed {
                d.unsaved.push((c[0] >> 4, c[2] >> 4));
            }
            if !was_active && m.window {
                let tanks = if creative {
                    &mut d.creative_tanks
                } else {
                    &mut d.tanks
                };
                if let Some(m) = tanks.multis.get_mut(&c) {
                    m.window = false;
                }
                d.tank_states
                    .extend(crate::tank::blocks(c, m.width, m.height));
                if creative {
                    d.plumbing.creative_changes.push(c);
                } else {
                    d.tank_changes.push(c);
                }
                d.unsaved.push((c[0] >> 4, c[2] >> 4));
            }
        }
        // Engines on no boiler now stop (an engine moved to another boiler keeps going).
        stopped.retain(|e| {
            !self.dims[dim]
                .boilers
                .values()
                .any(|b| b.engines.contains(e))
        });
        for e in stopped {
            self.stop_engine(dim, e);
        }
    }

    /// Whether the columns of the tank `m` at `c` and of what may hang on it are all loaded.
    fn tank_surroundings_loaded(&self, dim: usize, c: [i32; 3], m: crate::tank::Multi) -> bool {
        let w = i32::from(m.width);
        [[-1, 0], [w, 0], [0, -1], [0, w], [-1, w - 1], [w, w - 1]]
            .into_iter()
            .chain([[w - 1, -1], [w - 1, w]])
            .all(|[x, z]| self.dims[dim].is_loaded([c[0] + x, c[1], c[2] + z]))
    }

    /// Boilers whose heat must be read again: their controllers and widths (the heaters are
    /// the blocks under the tank's bottom layer). One with a column still to load waits for it.
    pub fn take_heat_checks(&mut self, dim: usize) -> Vec<([i32; 3], u8)> {
        let d = &mut self.dims[dim];
        if d.boiler_heat_checks.is_empty() {
            return Vec::new();
        }
        let mut v = std::mem::take(&mut d.boiler_heat_checks);
        v.sort();
        v.dedup();
        let mut out = Vec::new();
        for p in v {
            let needed = (d.boilers.get(&p)).is_some_and(|b| b.data.needs_heat_level_update);
            let Some(m) = d.led_tank(p).filter(|_| needed) else {
                continue;
            };
            let end = i32::from(m.width) - 1;
            let mut corners = [[0, 0], [end, 0], [0, end], [end, end]].into_iter();
            if corners.all(|[x, z]| d.is_loaded([p[0] + x, p[1], p[2] + z])) {
                out.push((p, m.width));
            } else {
                d.boiler_heat_checks.push(p);
            }
        }
        out
    }

    /// The heat of each block under the boiler at `tank` (`updateTemperature`, `notifyUpdate`
    /// when it changed); its engines follow.
    pub fn set_boiler_heat(&mut self, dim: usize, tank: [i32; 3], heats: &[f32]) {
        let Some(b) = self.dims[dim].boilers.get_mut(&tank) else {
            return;
        };
        if b.data.update_temperature(heats.iter().copied()) {
            self.mark_unsaved(dim, tank);
            // Its whistles sound only while it is heated.
            self.boiler_whistles_changed(dim, tank);
        }
        self.drive_engines(dim, tank);
    }

    /// One tick of the boilers (`BoilerData.tick`): each samples its water supply every 5 ticks
    /// (`notifyUpdate`), and its engines follow. Tanks without engines are not here.
    pub fn tick_boilers(&mut self, dim: usize) {
        let d = &mut self.dims[dim];
        if d.boilers.is_empty() {
            return;
        }
        let mut sampled = std::mem::take(&mut d.boiler_sampled);
        for (tank, b) in d.boilers.iter_mut() {
            // A creative tank's boiler has all the water it can use.
            let creative = d.creative_tanks.multis.get(tank);
            let m = creative.or_else(|| d.tanks.multis.get(tank));
            let capacity = m.map_or(0, |m| m.capacity(d.tanks.a_block));
            if b.data.tick(capacity, creative.is_some()) {
                sampled.push(*tank);
            }
        }
        for &tank in &sampled {
            self.mark_unsaved(dim, tank);
            self.drive_engines(dim, tank);
        }
        sampled.clear();
        self.dims[dim].boiler_sampled = sampled;
    }

    /// Water pumped into the tank at `tank`: a boiler takes it all as supply
    /// (`BoilerFluidHandler.fill`); None when the tank is no boiler.
    pub fn fill_boiler(
        &mut self,
        dim: usize,
        tank: [i32; 3],
        fluid: crate::tank::Fluid,
        amount: u32,
    ) -> Option<u32> {
        let d = &mut self.dims[dim];
        let c = d.tank_controller(tank)?;
        let b = d.boilers.get_mut(&c)?;
        Some(b.data.fill(fluid == crate::tank::Fluid::Water, amount))
    }

    /// BoilerFluidHandler.fill(SIMULATE) validates the same resource without
    /// contributing to gatheredSupply.
    pub fn simulate_fill_boiler(
        &self,
        dim: usize,
        tank: [i32; 3],
        fluid: crate::tank::Fluid,
        amount: u32,
    ) -> Option<u32> {
        let mut data = self.dims[dim].boiler_of(tank)?.data.clone();
        Some(data.fill(fluid == crate::tank::Fluid::Water, amount))
    }

    /// Whether the tank at `tank` is a boiler (its fluid handler is the boiler's: nothing can be
    /// drawn from it).
    pub fn is_boiler(&self, dim: usize, tank: [i32; 3]) -> bool {
        self.dims[dim].boiler_of(tank).is_some()
    }

    /// The fluid the creative tank of the block at `pos` gives without end (none: empty), and that
    /// it takes any. None for another block, and for a boiler, whose handler is the boiler's.
    pub fn creative_store(&self, dim: usize, pos: [i32; 3]) -> Option<Option<crate::tank::Fluid>> {
        let fluid = self.dims[dim].plumbing.creative_fluid(pos)?;
        (!self.is_boiler(dim, pos)).then_some(fluid)
    }

    /// `SteamEngineBlockEntity.tick` for the engines of the boiler at `tank`: each drives the
    /// powered shaft in front of it, unless another engine does (`canBePoweredBy`), at the
    /// boiler's efficiency. An engine on a creative tank drives nothing (`isValid` asks for a
    /// fluid tank behind it), and the shaft it drove before stops.
    fn drive_engines(&mut self, dim: usize, tank: [i32; 3]) {
        let creative = self.dims[dim].creative_tanks.multis.contains_key(&tank);
        let Some(b) = self.dims[dim].boilers.get(&tank) else {
            return;
        };
        let efficiency = b.data.engine_efficiency(b.size).clamp(0.0, 1.0);
        for i in 0..b.engines.len() {
            // By index: driving a shaft does not touch the boilers, and nothing is cloned.
            let Some(&engine) = self.dims[dim]
                .boilers
                .get(&tank)
                .and_then(|b| b.engines.get(i))
            else {
                break;
            };
            let Some((Block::SteamEngine, info)) = self.dims[dim]
                .states
                .get(&engine)
                .and_then(|s| self.table.get(*s))
            else {
                continue;
            };
            let (Some(connected), Some(facing)) = (engine_facing(info), info.facing) else {
                continue;
            };
            let shaft = crate::steam::shaft_pos(engine, connected);
            let Some((Block::PoweredShaft, shaft_info)) = self.dims[dim]
                .states
                .get(&shaft)
                .and_then(|s| self.table.get(*s))
            else {
                continue;
            };
            let Some(axis) = shaft_info.axis else {
                continue;
            };
            let d = &mut self.dims[dim];
            if creative {
                if d.shaft_engine.get(&shaft) == Some(&engine) {
                    let stopped = crate::steam::Output {
                        direction: 0,
                        efficiency: 0.0,
                    };
                    self.set_shaft_output(dim, shaft, stopped);
                }
                continue;
            }
            if d.shaft_engine.get(&shaft).is_some_and(|e| *e != engine) {
                continue;
            }
            d.shaft_engine.insert(shaft, engine);
            // `movementDirection` (its value box: 0 clockwise, 1 counter-clockwise).
            let counter = d.scroll_options.get(&engine) == Some(&1);
            let mut direction =
                crate::steam::conveyed_direction(efficiency, connected, facing, axis, counter);
            // A shaft another source turns the other way turns the engine round to it
            // (`hasSource`, `setValue(1 - ordinal)`).
            let shaft_speed = d.kinetics.theoretical(shaft).map_or(0.0, |t| t.0);
            if shaft_speed != 0.0
                && (shaft_speed > 0.0) != (direction > 0)
                && d.kinetics.driven_elsewhere(shaft)
            {
                if counter {
                    d.scroll_options.remove(&engine);
                } else {
                    d.scroll_options.insert(engine, 1);
                }
                d.unsaved.push((engine[0] >> 4, engine[2] >> 4));
                direction = -direction;
            }
            self.set_shaft_output(
                dim,
                shaft,
                crate::steam::Output {
                    direction,
                    efficiency,
                },
            );
        }
    }

    /// Shafts in front of engines that changed: `(position, powered)` for each that becomes a
    /// powered shaft (`SteamEngineBlock.onPlace`: `PoweredShaftBlock.getEquivalent`) or a plain
    /// one again (`PoweredShaftBlock.tick` when not `stillValid`).
    pub fn shaft_changes(&mut self, dim: usize) -> Vec<([i32; 3], bool)> {
        if self.dims[dim].engine_shafts.is_empty() {
            return Vec::new();
        }
        let mut checks = std::mem::take(&mut self.dims[dim].engine_shafts);
        checks.sort();
        checks.dedup();
        let mut out = Vec::new();
        for p in checks {
            let Some((block, info)) = self.dims[dim]
                .states
                .get(&p)
                .and_then(|s| self.table.get(*s))
            else {
                continue;
            };
            let Some(axis) = info.axis else {
                continue;
            };
            let valid = crate::steam::still_valid(p, axis, |q| self.engine_at(dim, q));
            match block {
                Block::Shaft if valid => out.push((p, true)),
                Block::PoweredShaft if !valid => {
                    let d = &mut self.dims[dim];
                    d.shaft_engine.remove(&p);
                    if let Some(s) = d.settings.get_mut(&p) {
                        s.steam = crate::steam::Output::default();
                    }
                    out.push((p, false));
                }
                _ => {}
            }
        }
        out
    }

    /// `SidedFilteringBehaviour.updateFilterPresence`: the brass tunnel at `pos` keeps the
    /// filters of its open sides `sides` only, a filter item on another side dropping
    /// (`removeFilter` → `FilteringBehaviour.destroy`). True when one went.
    pub fn keep_side_filters(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        sides: &[crate::kinetics::Dir],
    ) -> bool {
        let d = &mut self.dims[dim];
        let mut removed = false;
        for side in crate::kinetics::Dir::ALL {
            if sides.contains(&side) {
                continue;
            }
            if let Some(f) = d.tunnel_filters.remove(&(pos, side)) {
                removed = true;
                if f.is_filter_item() {
                    d.dropped_filters.push((pos, f));
                }
            }
        }
        if removed {
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
        removed
    }

    /// The column of `pos` must be saved again (its belt's items moved).
    pub fn mark_unsaved(&mut self, dim: usize, pos: [i32; 3]) {
        self.dims[dim].unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }

    /// The level's block entities at game tick `now`, in `Level.blockEntityTickers` order, each
    /// with its base tick first ([`BlockEntityTicks`]); it begins the block-entity phase. Call
    /// next only after applying the previous entity's turn.
    pub fn block_entity_ticks(&mut self, dim: usize, now: u64) -> BlockEntityTicks {
        self.begin_block_entities(dim);
        self.dims[dim].kinetics.level_walks();
        BlockEntityTicks {
            dim,
            now,
            entities: self.dims[dim].block_entities.walk(View::All),
            resume: None,
        }
    }

    /// The level's chutes in block-entity registration order (`ChuteBlockEntity.tick` on
    /// `Level.blockEntityTickers`): one chute registered after another moves the stack that one
    /// hands down to it within the same level tick.
    pub fn chute_ticks(&self, dim: usize) -> ChuteTicks {
        ChuteTicks {
            dim,
            entities: self.dims[dim].block_entities.walk(View::Chute),
        }
    }

    /// `BasinBlockEntity.tick`'s end, after the spout's hand-off at the basin's turn: a change of contents asks the operator
    /// two above to look (`basinChecker.scheduleUpdate`) and the basins beside the level above,
    /// whose spouts face this one, to do the same at their turns.
    pub fn tick_basin(&mut self, dim: usize, pos: [i32; 3]) {
        use crate::kinetics::Dir;
        if !self.dims[dim].basin_contents.remove(&pos) {
            return;
        }
        self.dims[dim].schedule_basin_check([pos[0], pos[1] + 2, pos[2]]);
        for facing in [Dir::North, Dir::East, Dir::South, Dir::West] {
            let o = facing.offset();
            let beside = [pos[0] + o[0], pos[1] + 1, pos[2] + o[2]];
            let spouts_here = self
                .state_at(dim, beside)
                .and_then(|s| self.table.get(s))
                .is_some_and(|(b, i)| b == Block::Basin && i.facing == Some(facing.opposite()));
            if spouts_here {
                self.dims[dim].basin_contents.insert(beside);
            }
        }
    }

    /// `PressingBehaviour.tick` of the running press at `pos` on its turn, at its shaft's speed:
    /// its mode and what the tick did (clients are told when the head is down or the cycle
    /// ends). None without a press there.
    pub fn tick_press(
        &mut self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<(crate::press::Mode, crate::press::Tick)> {
        use crate::press::Tick;
        let speed = self.speed(dim, pos).unwrap_or(0.0);
        let d = &mut self.dims[dim];
        let p = d.presses.get_mut(&pos)?;
        let tick = p.tick(speed);
        if tick != Tick::Moving {
            d.press_changes.push(pos);
        }
        Some((p.mode, tick))
    }

    /// `SpoutBlockEntity.tick` on the spout's turn: its fill runs down. Java saves
    /// `ProcessingTicks` with whatever else the chunk holds when it is written; the port writes
    /// a column when it changes, so the spout's column is marked each tick its fill runs.
    pub fn tick_spout(&mut self, dim: usize, pos: [i32; 3]) {
        let Some(s) = self.dims[dim].spouts.get_mut(&pos) else {
            return;
        };
        let before = s.processing;
        crate::spout::tick(s);
        if s.processing != before {
            self.mark_unsaved(dim, pos);
        }
    }

    /// One DepotBehaviour.tick, including a stack inserted by an earlier belt this tick.
    /// Returns its arrival test, before movement, so received/held callbacks run on this turn.
    pub fn tick_depot(&mut self, dim: usize, pos: [i32; 3], upright: bool) -> bool {
        let d = &mut self.dims[dim];
        let Some(Some(h)) = d.depots.get_mut(&pos) else {
            return false;
        };
        let arrived = h.slide(upright);
        if !h.sliding() {
            d.sliding.retain(|p| *p != pos);
        }
        arrived
    }

    /// Belts currently holding items, for observation only. Use `block_entity_ticks` to tick.
    pub fn busy_belts(&self, dim: usize) -> Vec<[i32; 3]> {
        self.dims[dim]
            .belts
            .iter()
            .filter(|(_, b)| !b.items.is_empty())
            .map(|(c, _)| *c)
            .collect()
    }

    /// The depot at `pos` changed in a way clients must see (`notifyUpdate`).
    pub fn depot_changed(&mut self, dim: usize, pos: [i32; 3]) {
        if self.dims[dim].depots.contains_key(&pos) {
            self.dims[dim].depot_changes.push(pos);
        }
    }

    /// Depots whose contents changed since the last call, once each.
    pub fn take_depot_changes(&mut self, dim: usize) -> Vec<[i32; 3]> {
        let mut v = std::mem::take(&mut self.dims[dim].depot_changes);
        v.sort();
        v.dedup();
        v
    }

    pub fn take_unsaved(&mut self, dim: usize) -> Vec<(i32, i32)> {
        let mut v = std::mem::take(&mut self.dims[dim].unsaved);
        v.sort();
        v.dedup();
        v
    }

    /// `IRotate.hasShaftTowards`: whether the kinetic block at `pos` has a shaft on `face`.
    pub fn has_shaft_towards(&self, dim: usize, pos: [i32; 3], face: crate::kinetics::Dir) -> bool {
        let d = &self.dims[dim];
        let Some((block, info)) = d.states.get(&pos).and_then(|&s| self.table.get(s)) else {
            return false;
        };
        crate::parts::has_shaft_towards(block, info, face)
    }

    /// The cog at `pos` (`ICogWheel.isSmallCog` / `isLargeCog`): whether it is large, and its
    /// axis; None for a block without one.
    pub fn cog_at(&self, dim: usize, pos: [i32; 3]) -> Option<(bool, crate::kinetics::Axis)> {
        let d = &self.dims[dim];
        let (block, info) = d.states.get(&pos).and_then(|&s| self.table.get(s))?;
        if d.settings.get(&pos).is_some_and(|s| s.own_speed.is_some()) {
            return None;
        }
        crate::parts::cog(block, info)
    }

    /// `CogWheelBlock.isValidCogwheelPosition`: no large cog (nor, for a large one, a small cog)
    /// beside `pos` off `axis`, unless that neighbour's own axis points at it.
    pub fn valid_cog_position(
        &self,
        dim: usize,
        pos: [i32; 3],
        large: bool,
        axis: crate::kinetics::Axis,
    ) -> bool {
        let d = &self.dims[dim];
        let read = |at| {
            if d.settings.get(&at).is_some_and(|s| s.own_speed.is_some()) {
                return None;
            }
            self.table.get(*d.states.get(&at)?).map(|(b, i)| (b, *i))
        };
        crate::place::Neighbours(&read).valid_cog_position(pos, large, axis)
    }

    /// `KineticBlockEntity.getSpeed` of the kinetic block at `pos`: 0 while its network is
    /// overstressed.
    pub fn speed(&self, dim: usize, pos: [i32; 3]) -> Option<f32> {
        self.dims[dim].kinetics.speed(pos)
    }

    /// `KineticBlockEntity.getTheoreticalSpeed` of the kinetic block at `pos`: its `speed` field,
    /// which overstress leaves ([`Self::speed`] is `getSpeed`).
    pub fn theoretical(&self, dim: usize, pos: [i32; 3]) -> Option<f32> {
        self.dims[dim]
            .kinetics
            .theoretical(pos)
            .map(|(speed, _)| speed)
    }

    /// Backtanks saved with a column (`BacktankBlockEntity.read`): those already placed take
    /// their air now, the others when their block is found.
    pub fn load_backtanks(
        &mut self,
        dim: usize,
        saved: impl Iterator<Item = ([i32; 3], crate::equipment::Backtank)>,
    ) {
        let d = &mut self.dims[dim];
        for (pos, b) in saved {
            match d.backtanks.get_mut(&pos) {
                Some(placed) => *placed = b,
                None => {
                    d.backtank_saved.insert(pos, b);
                }
            }
        }
    }

    /// The backtanks of a column holding air or waiting, to save, sorted by position.
    pub fn column_backtanks(
        &self,
        dim: usize,
        cx: i32,
        cz: i32,
    ) -> Vec<([i32; 3], crate::equipment::Backtank)> {
        let mut v: Vec<_> = self.dims[dim]
            .backtanks
            .iter()
            .filter(|(p, b)| (p[0] >> 4, p[2] >> 4) == (cx, cz) && **b != Default::default())
            .map(|(p, b)| (*p, *b))
            .collect();
        v.sort_by_key(|e| e.0);
        v
    }

    /// The backtanks whose tick does something (turning, dry, waiting or not full), with their
    /// speed: the only ones ticked.
    pub fn filling_backtanks(&self, dim: usize) -> Vec<([i32; 3], f32)> {
        let d = &self.dims[dim];
        d.backtanks
            .iter()
            .filter_map(|(p, b)| {
                let speed = d.kinetics.speed(*p)?;
                let state = *d.states.get(p)?;
                let waterlogged = self.table.get(state)?.1.waterlogged;
                b.ticks(speed, waterlogged, &self.config)
                    .then_some((*p, speed))
            })
            .collect()
    }

    /// A backtank's air changed: its column saves again.
    pub fn backtank_changed(&mut self, dim: usize, pos: [i32; 3]) {
        self.dims[dim].unsaved.push((pos[0] >> 4, pos[2] >> 4));
    }

    /// The blocks comparators read the same output from as the block at `pos`: a vault's
    /// (`ItemVaultBlockEntity.updateComparators`) or a fluid tank's blocks, else the block.
    pub fn analog_unit(&self, dim: usize, pos: [i32; 3]) -> Vec<[i32; 3]> {
        let d = &self.dims[dim];
        if let Some(parts) = d.vaults.inventory(pos) {
            return parts;
        }
        if let Some((c, m)) = d.tanks.get(pos) {
            return crate::tank::blocks(c, m.width, m.height).collect();
        }
        vec![pos]
    }
}

/// A block entity's setting changed in place: Create's block entity keeps its speed, source and
/// network (`updateGeneratedRotation`, `run`), where a new block state starts them again
/// (`KineticBlock.updateIndirectNeighbourShapes`). False when it gained or lost its part.
fn update_parts_in_place(
    k: &mut Kinetics,
    block: Block,
    info: &StateInfo,
    pos: [i32; 3],
    settings: &Settings,
    stress: &Stress,
) -> bool {
    let part = parts_with(block, info, settings, stress);
    if part.is_some() != k.has_part(pos) {
        return false;
    }
    if let Some(part) = part {
        k.set(pos, part);
    }
    true
}

/// The subclass ticks the engine owns, after the entity's `super.tick()` (the kinetic base) and
/// before any entity registered after it has ticked: `SequencedGearshiftBlockEntity.tick`, and
/// `HandCrankBlockEntity.tick` when the cranks tick.
fn engine_subclass_tick(k: &mut Kinetics, pos: [i32; 3], cranks: Option<&mut HandleTick<'_>>) {
    k.tick_sequencer(pos);
    if let Some(cranks) = cranks {
        cranks.apply(k, pos);
    }
}

/// `HandCrankBlockEntity.tick` and `ValveHandleBlockEntity.tick`: the use a turned handle
/// counts down, and the crank it stops turning (`updateGeneratedRotation`).
struct HandleTick<'a> {
    stress: &'a Stress,
    table: &'a StateTable,
    block_states: &'a HashMap<[i32; 3], u32>,
    settings: &'a mut HashMap<[i32; 3], Settings>,
    generator_changes: &'a mut Vec<[i32; 3]>,
    handles: &'a mut HashMap<[i32; 3], crate::valve::Handle>,
    changes: &'a mut HashSet<[i32; 3]>,
}
impl HandleTick<'_> {
    fn apply(&mut self, k: &mut Kinetics, pos: [i32; 3]) {
        let Some(handle) = self.handles.get_mut(&pos) else {
            return;
        };
        let mut stopped = false;
        if handle.saved.in_use > 0 {
            handle.saved.in_use -= 1;
            self.changes.insert(pos);
            stopped = handle.saved.in_use == 0;
        }
        // ValveHandleBlockEntity.tick, after the crank's: the cooldown runs once it stopped.
        if handle.saved.in_use == 0 && handle.cooldown > 0 {
            handle.cooldown -= 1;
        }
        if !stopped {
            return;
        }
        // HandCrankBlockEntity.tick: the sequence context goes and the crank stops turning.
        k.set_sequence_context(pos, None);
        let old = self.settings.get(&pos).copied().unwrap_or_default();
        let settings = Settings { crank: 0, ..old };
        self.settings.insert(pos, settings);
        self.generator_changes.push(pos);
        if let Some(&state) = self.block_states.get(&pos)
            && let Some((block, info)) = self.table.get(state)
        {
            update_parts_in_place(k, block, info, pos, &settings, self.stress);
        }
    }
}

/// Valves, smart pipes, hose pulleys, creative tanks and whistles.
impl CreateWorld {
    /// Deliver KineticBlockEntity subclass onSpeedChanged callbacks before publishing
    /// entity data. Java invokes these synchronously during rotation propagation;
    /// pointer.chase changes the saved target without advancing the pointer.
    pub fn flush_kinetic_callbacks(&mut self, dim: usize) {
        let notified = self.dims[dim].kinetics.take_speed_notifications();
        if notified.is_empty() {
            return;
        }
        let d = &mut self.dims[dim];
        let mut bearings = Vec::new();
        for (pos, previous, speed) in notified {
            if let Some(pointer) = d.plumbing.valves.get_mut(&pos) {
                pointer.speed_changed(speed);
                d.kinetics.mark_saved_changed(pos);
            }
            // `BasinOperatingBlockEntity.onSpeedChanged`.
            if let Some(operator) = d.operator_mut(pos) {
                operator.on_speed_changed();
            }
            // `EncasedFanBlockEntity.onSpeedChanged`: `updateAirFlow`.
            if !d.addon_fans.contains(&pos)
                && let Some(fan) = d.fans.get_mut(&pos)
                && fan.speed != speed
            {
                fan.speed = speed;
                fan.rebuild = true;
                d.running_fans.insert(pos);
            }
            // `CrushingWheelBlockEntity.onSpeedChanged`: `fixControllers`, which the host runs
            // at [`EntityTurn::Wheels`].
            if d.states
                .get(&pos)
                .and_then(|&s| self.table.get(s))
                .is_some_and(|(b, _)| b == Block::CrushingWheel)
            {
                d.crusher_checks.push(pos);
            }
            // `MechanicalBearingBlockEntity.onSpeedChanged`: `assembleNextTick` for the bearing's
            // next tick (a windmill's keeps the flag it had). A bearing loaded with its speed
            // (`KineticBlockEntity.read`) has none, so a powered one standing apart stays apart
            // across a reload.
            match d
                .states
                .get(&pos)
                .and_then(|&s| self.table.get(s))
                .map(|(b, _)| b)
            {
                Some(Block::MechanicalBearing) => d.bearing_checks.push(pos),
                Some(Block::WindmillBearing) => {}
                Some(
                    b @ (Block::MechanicalPiston
                    | Block::StickyMechanicalPiston
                    | Block::RopePulley),
                ) => {
                    d.actuator_speed_changed(pos, b, previous, speed);
                    continue;
                }
                // `ClockworkBearingBlockEntity.onSpeedChanged`, whose `tick` then decides by
                // the `speed` field: a change of `getSpeed` alone, as overstress makes, counts.
                Some(Block::ClockworkBearing) => {
                    d.lifts.speed_changed(pos, Block::ClockworkBearing);
                    continue;
                }
                _ => continue,
            }
            bearings.push((pos, previous, speed));
        }
        for (pos, previous, speed) in bearings {
            self.bearing_speed_changed(dim, pos, previous, speed);
        }
    }

    /// `MechanicalBearingBlockEntity.onSpeedChanged(prevSpeed)` on the turn of the structure the
    /// bearing at `pos` holds, a windmill's too (`WindmillBearingBlockEntity.onSpeedChanged`
    /// keeps the flag and no more): the angle, as its tick left it ([`crate::bearing::Turn::settle`]),
    /// is rounded where the speed changed sign from a turning one, and its actors stop; the
    /// structure turns at the new speed from here; its sequenced limit starts again from the context it has now. Nothing for
    /// a bearing holding no structure.
    fn bearing_speed_changed(&mut self, dim: usize, pos: [i32; 3], previous: f32, speed: f32) {
        let d = &mut self.dims[dim];
        let Some(m) = d.windmills.get_mut(&pos) else {
            return;
        };
        let windmill = m.kind == BearingKind::Windmill;
        let angular = m.angular_speed(speed, d.config.windmill_sails_per_rpm);
        m.turn.speed_changed(previous, speed, angular, m.stalled);
        if crate::bearing::sign_changed(previous, speed) {
            d.turned_structures.push(pos);
        }
        m.turn.limit = if windmill {
            None
        } else {
            d.kinetics.sequence_limit(pos, false)
        };
        d.windmill_changes.push(pos);
    }

    /// FluidValveBlockEntity.write / LerpedFloat.writeNBT: value, chase target and speed.
    pub fn saved_valve_pointer(&self, dim: usize, pos: [i32; 3]) -> Option<crate::fluids::Pointer> {
        self.dims[dim].plumbing.valves.get(&pos).copied()
    }

    /// FluidValveBlockEntity.read / LerpedFloat.readNBT, before the first entity tick.
    pub fn restore_valve_pointer(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        saved: crate::fluids::Pointer,
    ) {
        if let Some(pointer) = self.dims[dim].plumbing.valves.get_mut(&pos) {
            *pointer = saved;
            self.dims[dim].kinetics.mark_saved_changed(pos);
        }
    }

    /// Fluid tank connectivity and FluidValveBlockEntity.tick in shared registration order.
    /// The kinetic base tick and onSpeedChanged run before the valve pointer advances.
    pub fn tick_fluid_entities(
        &mut self,
        dim: usize,
        open: impl Fn([i32; 3]) -> Option<bool>,
    ) -> Vec<([i32; 3], bool)> {
        let mut positions = self.dims[dim].block_entities.walk(View::All);
        let mut out = Vec::new();
        while let Some(pos) = positions.next(&self.dims[dim].block_entities) {
            if matches!(
                self.block_at(dim, pos),
                Some(Block::FluidValve | Block::FluidTank | Block::CreativeFluidTank)
            ) && let Some(next) = self.tick_fluid_entity(dim, pos, open(pos))
            {
                out.push((pos, next));
            }
        }
        out
    }

    /// One FluidValveBlockEntity/FluidTankBlockEntity turn, interleaved with transfers.
    pub fn tick_fluid_entity(
        &mut self,
        dim: usize,
        pos: [i32; 3],
        open: Option<bool>,
    ) -> Option<bool> {
        let d = &mut self.dims[dim];
        if d.plumbing.valves.contains_key(&pos) {
            d.kinetics.tick_base_through(pos);
        }
        self.flush_kinetic_callbacks(dim);
        let d = &mut self.dims[dim];
        d.tanks.tick(pos);
        d.creative_tanks.tick(pos);
        let mut out = None;
        if let Some(pointer) = d.plumbing.valves.get_mut(&pos)
            && let Some(enabled) = open
        {
            let before = *pointer;
            out = pointer.tick(enabled);
            if *pointer != before {
                d.kinetics.mark_saved_changed(pos);
            }
        }
        self.tanks_touched(dim, true);
        self.creative_tanks_touched(dim, true);
        out
    }

    /// Pipe behaviours tick in Level.blockEntityTickers registration order.
    pub fn fluid_transport_positions(&self, dim: usize) -> Vec<[i32; 3]> {
        let order = &self.dims[dim].block_entities;
        let mut walk = order.walk(View::Pipe);
        std::iter::from_fn(|| walk.next(order))
            .filter(|pos| self.block_at(dim, *pos).and_then(entity_view) == Some(View::Pipe))
            .collect()
    }

    /// A valve, smart pipe, hose pulley, creative tank, whistle or extension placed, loaded or
    /// changed.
    fn plumbing_placed(&mut self, dim: usize, pos: [i32; 3], block: Block, info: &StateInfo) {
        let d = &mut self.dims[dim];
        let p = &mut d.plumbing;
        match block {
            Block::FluidValve => p.valve_placed(pos),
            Block::HosePulley if !p.hoses.contains_key(&pos) => {
                let saved = p.hose_saved.remove(&pos).unwrap_or_default();
                p.hoses.insert(
                    pos,
                    crate::hose::Hose {
                        offset: saved.offset,
                        tank: saved.tank,
                        landed: saved.landed,
                        ..Default::default()
                    },
                );
                p.hose_changes.push(pos);
            }
            Block::CreativeFluidTank if !p.creative.contains_key(&pos) => {
                let fluid = p.creative_saved.remove(&pos).flatten();
                p.creative.insert(pos, fluid);
                p.creative_changes.push(pos);
            }
            Block::SteamWhistle => {
                p.whistles.entry(pos).or_default();
                // `onPlace`: its tank counts it (`updateBoilerState`), its pitch is counted;
                // placed or powered, it may sound.
                p.whistle_checks.push(pos);
                p.sound_checks.push(pos);
                if let Some(a) = whistle_attached(info) {
                    let o = a.offset();
                    d.boiler_checks
                        .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
                }
            }
            Block::SteamWhistleExtension => p.extension_checks.push(pos),
            _ => {}
        }
    }

    /// A whistle or extension left `pos`: its tank counts again, the stack's root counts its
    /// pitch again, the extension above may fall.
    fn plumbing_removed(&mut self, dim: usize, pos: [i32; 3], old: Option<(Block, StateInfo)>) {
        let d = &mut self.dims[dim];
        if d.plumbing.removed(pos, &mut d.dropped_filters) {
            d.unsaved.push((pos[0] >> 4, pos[2] >> 4));
        }
        match old {
            Some((Block::SteamWhistle, info)) => {
                if let Some(a) = whistle_attached(&info) {
                    let o = a.offset();
                    d.boiler_checks
                        .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
                }
                d.plumbing
                    .extension_checks
                    .push([pos[0], pos[1] + 1, pos[2]]);
            }
            Some((Block::SteamWhistleExtension, _)) => {
                // `onRemove`: the root below counts again; above, an extension may fall.
                d.plumbing.extension_checks.push(pos);
                d.plumbing
                    .extension_checks
                    .push([pos[0], pos[1] + 1, pos[2]]);
            }
            Some((Block::FluidTank | Block::CreativeFluidTank, _)) => {
                // Whistles on a tank that went break (`updateShape`, `canSurvive`).
                for dir in crate::kinetics::Dir::ALL {
                    let o = dir.offset();
                    d.plumbing
                        .whistle_support
                        .push([pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]);
                }
            }
            _ => {}
        }
    }

    /// The steam whistle at `pos` is attached this way, if it is one.
    pub fn whistle_at(&self, dim: usize, pos: [i32; 3]) -> Option<crate::kinetics::Dir> {
        match self.table.get(*self.dims[dim].states.get(&pos)?)? {
            (Block::SteamWhistle, info) => whistle_attached(info),
            _ => None,
        }
    }

    /// Whistles whose pitch is counted again (`queuePitchUpdate`), each once.
    pub fn take_whistle_checks(&mut self, dim: usize) -> Vec<[i32; 3]> {
        let p = &mut self.dims[dim].plumbing;
        if p.whistle_checks.is_empty() {
            return Vec::new();
        }
        let mut v = std::mem::take(&mut p.whistle_checks);
        v.sort();
        v.dedup();
        v
    }

    /// The boiler of the tank the whistle at `pos` is on, if that tank is one.
    pub fn whistle_boiler(&self, dim: usize, pos: [i32; 3]) -> Option<&crate::steam::Boiler> {
        let a = self.whistle_at(dim, pos)?.offset();
        let tank = [pos[0] + a[0], pos[1] + a[1], pos[2] + a[2]];
        self.dims[dim].boiler_of(tank).map(|b| &b.data)
    }

    /// Whistles that may start or stop sounding (placed, powered, their boiler's heat or
    /// engines changed), each once.
    pub fn take_sound_checks(&mut self, dim: usize) -> Vec<[i32; 3]> {
        let p = &mut self.dims[dim].plumbing;
        if p.sound_checks.is_empty() {
            return Vec::new();
        }
        let mut v = std::mem::take(&mut p.sound_checks);
        v.sort();
        v.dedup();
        v
    }

    /// The whistles of the boiler at `tank` look again at whether they sound.
    fn boiler_whistles_changed(&mut self, dim: usize, tank: [i32; 3]) {
        let d = &mut self.dims[dim];
        if let Some(b) = d.boilers.get(&tank) {
            d.plumbing.sound_checks.extend_from_slice(&b.whistles);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piston_s_client_stops_it_at_the_ends_of_its_range() {
        let mut m = Moving {
            offset: 60.0,
            range: 61,
            ..Moving::default()
        };
        assert_eq!(m.reach(), (0.0, 61.0));
        m.limit = Some(4.0);
        assert_eq!(m.reach(), (56.0, 61.0));
    }

    /// A host showing the states sequencers set: the same block with that `state`, written with
    /// `UPDATE_ALL`.
    fn show_writes(w: &mut CreateWorld, writes: Vec<([i32; 3], u8)>) {
        for (pos, value) in writes {
            let old = w.state_at(0, pos).unwrap();
            let (block, info) = w.table.get(old).unwrap();
            let want = StateInfo {
                sequence: value,
                ..*info
            };
            let new = (w.table.first..w.table.first + w.table.block.len() as u32)
                .find(|&s| w.table.get(s) == Some((block, &want)))
                .unwrap();
            w.block_changed(0, pos, old, new);
        }
    }

    /// One level tick of a host: the solve, then the states it set shown.
    fn level_tick(w: &mut CreateWorld) {
        let (_, writes) = w.tick(0, &mut Vec::new());
        show_writes(w, writes);
    }

    /// A changed `stressValues` holds for what stands already, and back again.
    #[test]
    fn changed_stress_values_reach_a_running_network() {
        let mut w = motor_and("create:millstone", &[]);
        w.block_changed(0, [0, 64, 0], 0, 10);
        w.block_changed(0, [0, 65, 0], 0, 11);
        let mut totals = |rules: &str| {
            let (rules, trouble) = <Server as crate::config::Settings>::read(rules);
            assert_eq!(trouble, []);
            w.configure(Arc::new(rules));
            w.tick(0, &mut Vec::new());
            w.dims[0].kinetics.network_totals([0, 65, 0])
        };
        assert_eq!(totals(""), Some((4.0 * 16.0, 16384.0 * 16.0)));
        let changed = "[kinetics.stressValues.v2.impact]\nmillstone = 0.5\n\
                       [kinetics.stressValues.v2.capacity]\ncreative_motor = 2";
        assert_eq!(totals(changed), Some((8.0, 32.0)));
        assert_eq!(totals(""), Some((4.0 * 16.0, 16384.0 * 16.0)));
    }

    /// `ChassisBlockEntity.addBehaviours`: a new chassis starts at half of `maxChassisRange`.
    #[test]
    fn a_chassis_put_down_starts_at_half_the_largest_range() {
        let props = [
            ("axis", "x"),
            ("sticky_bottom", "false"),
            ("sticky_top", "false"),
        ];
        let chassis = ("create:linear_chassis", props.into_iter());
        let table = StateTable::new(10, [chassis].into_iter());
        let mut w = CreateWorld::new(table);
        w.ensure_dimension(0);
        w.block_changed(0, [0; 3], 0, 10);
        assert_eq!(w.dims[0].chassis_range.get(&[0; 3]), None);
        w.configure(Arc::new(Server {
            max_chassis_range: 40,
            ..Server::default()
        }));
        w.block_changed(0, [1, 0, 0], 0, 10);
        assert_eq!(w.dims[0].chassis_range.get(&[1, 0, 0]), Some(&20));
        assert_eq!(
            w.dims[0].chassis_range.get(&[0; 3]),
            None,
            "the older one stays at 8"
        );
    }

    /// What keeps a rule of its own follows a change, in each level.
    #[test]
    fn links_and_pumps_go_by_the_changed_ranges() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ));
        w.configure(Arc::new(Server {
            link_range: 10,
            mechanical_pump_range: 4,
            ..Server::default()
        }));
        for d in &w.dims {
            assert_eq!((d.links.range, d.fluid_transport.range), (10, 4));
        }
    }

    #[test]
    fn state_tables_use_their_own_ranges() {
        use crate::kinetics::Axis;
        let earlier = StateTable::new(
            10,
            [
                ("create:andesite_casing", None),
                ("create:shaft", Some(("axis", "z"))),
            ]
            .into_iter()
            .map(|(name, property)| (name, property.into_iter())),
        );
        let later = StateTable::new(
            11,
            [("create:andesite_casing", std::iter::empty())].into_iter(),
        );

        assert_eq!(
            earlier.get(11).map(|(block, info)| (block, info.axis)),
            Some((Block::Shaft, Some(Axis::Z)))
        );
        assert_eq!(
            later.get(11).map(|(block, _)| block),
            Some(Block::AndesiteCasing)
        );
        assert!(earlier.is_kinetic(11));
        assert!(!later.is_kinetic(11));
        assert!(earlier.has_block_entity(11));
        assert!(!later.has_block_entity(11));

        for (table, id) in [(&earlier, 9), (&earlier, 12), (&later, 10), (&later, 12)] {
            assert!(table.get(id).is_none());
            assert!(!table.is_kinetic(id));
            assert!(!table.has_block_entity(id));
        }
    }

    fn transport_walk(w: &mut CreateWorld) {
        let mut turns = w.block_entity_ticks(0, 0);
        while turns.next(w).is_some() {}
    }

    /// A tiny registry: two vanilla states, then Create's shaft (x, y, z) and creative motor
    /// facing east and west.
    fn world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:shaft", vec![("axis", "x")]),
            ("create:shaft", vec![("axis", "y")]),
            ("create:shaft", vec![("axis", "z")]),
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:creative_motor", vec![("facing", "west")]),
            ("create:andesite_casing", vec![]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        CreateWorld::new(table)
    }

    /// The glue tells by it whether a block's entity came yet (#1250).
    #[test]
    fn every_kept_block_has_a_state_once_it_loaded() {
        for &block in Block::ALL.iter().filter(|b| keeps_state(**b)) {
            let name = format!("create:{}", block.name());
            let table = StateTable::new(2, [(name.as_str(), std::iter::empty())].into_iter());
            let mut w = CreateWorld::new(table);
            w.block_loaded(0, [0, 64, 0], 2);
            assert_eq!(w.state_at(0, [0, 64, 0]), Some(2), "{block:?}");
        }
    }

    /// Another mod's motor at the origin turning east into Create's shaft along x beside it.
    fn addon_motor(w: &mut CreateWorld) -> ([i32; 3], [i32; 3]) {
        use crate::kinetics::{Dir, Part};
        let (motor, shaft) = ([0, 64, 0], [1, 64, 0]);
        w.column_loaded(0, 0, 0);
        w.block_changed(0, shaft, 0, 2);
        let part = Part {
            generated: 16.0,
            capacity: 4.0,
            ..Part::half(Dir::East)
        };
        w.set_addon_part(0, motor, Some(part));
        level_tick(w);
        (motor, shaft)
    }

    #[test]
    fn another_mods_part_turns_create_shafts() {
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        assert_eq!(w.dims[0].kinetics.speed(motor).map(f32::abs), Some(16.0));
        assert_eq!(w.dims[0].kinetics.speed(shaft).map(f32::abs), Some(16.0));
    }

    #[test]
    fn another_mods_part_placed_after_the_level_walk_turns_on_its_next_turn() {
        use crate::kinetics::{Dir, Part};
        let mut w = world();
        let (motor, shaft) = ([0, 64, 0], [1, 64, 0]);
        w.column_loaded(0, 0, 0);
        w.block_changed(0, shaft, 0, 2);
        let game_tick = |w: &mut CreateWorld| {
            transport_walk(w);
            level_tick(w);
        };
        game_tick(&mut w);
        let part = Part {
            generated: 16.0,
            capacity: 4.0,
            ..Part::half(Dir::East)
        };
        w.set_addon_part(0, motor, Some(part));
        game_tick(&mut w);
        game_tick(&mut w);
        assert_eq!(w.dims[0].kinetics.speed(motor).map(f32::abs), Some(16.0));
        assert_eq!(w.dims[0].kinetics.speed(shaft).map(f32::abs), Some(16.0));
        w.set_addon_part(0, motor, None);
        assert_eq!(w.dims[0].block_entities.registration_order(motor), None);
    }

    #[test]
    fn another_mods_part_that_goes_stops_what_it_turned() {
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        w.set_addon_part(0, motor, None);
        level_tick(&mut w);
        assert!(!w.dims[0].kinetics.has_part(motor));
        assert_eq!(w.dims[0].kinetics.speed(shaft), Some(0.0));
        assert_eq!(w.dims[0].columns[&(0, 0)], [shaft]);
    }

    #[test]
    fn another_mods_part_changes_in_place_and_leaves_with_its_column() {
        use crate::kinetics::{Dir, Part};
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        let faster = Part {
            generated: 32.0,
            capacity: 4.0,
            ..Part::half(Dir::East)
        };
        w.set_addon_part(0, motor, Some(faster));
        level_tick(&mut w);
        assert_eq!(w.dims[0].kinetics.speed(shaft).map(f32::abs), Some(32.0));
        assert_eq!(w.dims[0].columns[&(0, 0)], [shaft, motor], "listed once");
        w.column_unloaded(0, 0, 0);
        assert!(!w.dims[0].kinetics.has_part(motor));
        // Nothing there: nothing to remove.
        w.set_addon_part(0, motor, None);
    }

    /// Two lines of Create's own blocks that meet head-on, run for 40 game ticks with a shaft
    /// broken and put back and a motor taken away: every part's speed, network and overstress
    /// after each tick, and every event, hashed (FNV-1a).
    fn solve_trace(w: &mut CreateWorld) -> u64 {
        const SHAFT_X: u32 = 2;
        const EAST: u32 = 5;
        const WEST: u32 = 6;
        for cx in -1..=1 {
            for cz in -1..=1 {
                w.column_loaded(0, cx, cz);
            }
        }
        for z in [0, 2] {
            w.block_changed(0, [0, 64, z], 0, EAST);
            for x in 1..8 {
                w.block_changed(0, [x, 64, z], 0, SHAFT_X);
            }
        }
        w.block_changed(0, [8, 64, 2], 0, WEST);
        let (mut trace, mut turned) = (String::new(), false);
        for t in 0..40 {
            match t {
                10 => w.block_changed(0, [4, 64, 0], SHAFT_X, 0),
                20 => w.block_changed(0, [4, 64, 0], 0, SHAFT_X),
                30 => w.block_changed(0, [0, 64, 0], EAST, 0),
                _ => {}
            }
            transport_walk(w);
            let mut events = Vec::new();
            let (_, writes) = w.tick(0, &mut events);
            show_writes(w, writes);
            let mut parts: Vec<_> = w.dims[0].kinetics.parts().collect();
            parts.sort_by_key(|p| p.0);
            for (pos, speed, over) in parts {
                turned |= speed != 0.0;
                let net = w.dims[0].kinetics.network(pos);
                trace += &format!("{t} {pos:?} {} {over} {net:?}\n", speed.to_bits());
            }
            trace += &format!("{events:?}\n");
        }
        assert!(turned);
        trace.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        })
    }

    #[test]
    fn another_mods_part_can_overstress_a_network_and_free_it() {
        use crate::kinetics::{Dir, Part};
        let mut w = world();
        // 64 SU of capacity: 4 per RPM at 16 RPM.
        let (motor, shaft) = addon_motor(&mut w);
        let game_tick = |w: &mut CreateWorld| {
            transport_walk(w);
            level_tick(w);
        };
        let load = [2, 64, 0];
        let impact = |impact| Part {
            impact,
            ..Part::half(Dir::West)
        };
        w.set_addon_part(0, load, Some(impact(8.0)));
        game_tick(&mut w);
        game_tick(&mut w);
        for p in [motor, shaft, load] {
            assert_eq!(
                w.dims[0].kinetics.network(p),
                Some((16.0, 128.0, 64.0, true))
            );
            assert_eq!(w.dims[0].kinetics.speed(p), Some(0.0));
        }
        w.set_addon_part(0, load, Some(impact(2.0)));
        game_tick(&mut w);
        game_tick(&mut w);
        let (_, stress, _, over) = w.dims[0].kinetics.network(load).unwrap();
        assert_eq!((stress, over), (32.0, false));
        assert_eq!(w.dims[0].kinetics.speed(load).map(f32::abs), Some(16.0));
    }

    /// A game tick of a host: the level's block-entity walk, then its solve. Another mod's
    /// part the solve broke goes as its block would (`addon_parts::removed`).
    fn addon_tick(w: &mut CreateWorld) -> Vec<[i32; 3]> {
        let mut events = Vec::new();
        let mut turns = w.block_entity_ticks(0, 0);
        while let Some(turn) = turns.next(w) {
            if let EntityTurn::Breaks(breaks) = turn {
                events.extend(breaks);
            }
        }
        let (_, writes) = w.tick(0, &mut events);
        show_writes(w, writes);
        events.extend(w.dims[0].kinetics.take_pending_events());
        let broken: Vec<[i32; 3]> = events
            .iter()
            .filter_map(|e| match e {
                crate::kinetics::Event::Break { pos } => Some(*pos),
                _ => None,
            })
            .collect();
        for &pos in &broken {
            if w.state_at(0, pos).is_none() {
                w.set_addon_part(0, pos, None);
            }
        }
        broken
    }

    const NO_BREAKS: &[[i32; 3]] = &[];

    fn addon_ticks(w: &mut CreateWorld, n: usize) -> Vec<[i32; 3]> {
        (0..n).flat_map(|_| addon_tick(w)).collect()
    }

    fn generator(face: crate::kinetics::Dir, rpm: f32, capacity: f32) -> crate::kinetics::Part {
        crate::kinetics::Part {
            generated: rpm,
            capacity,
            ..crate::kinetics::Part::half(face)
        }
    }

    #[test]
    fn another_mods_running_motor_turned_to_another_face_drives_from_there() {
        use crate::kinetics::Dir;
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        let above = [0, 65, 0];
        w.block_changed(0, above, 0, 3);
        addon_ticks(&mut w, 2);
        w.set_addon_part(0, motor, Some(generator(Dir::Up, 16.0, 4.0)));
        assert_eq!(addon_ticks(&mut w, 40), NO_BREAKS);
        let k = &w.dims[0].kinetics;
        assert_eq!(k.speed(motor).map(f32::abs), Some(16.0));
        assert_eq!(k.speed(above).map(f32::abs), Some(16.0));
        assert_eq!(k.speed(shaft), Some(0.0), "no longer touched");
    }

    #[test]
    fn another_mods_running_motor_keeps_turning_when_its_stress_figures_change() {
        use crate::kinetics::{Dir, Part};
        for (capacity, impact) in [(8.0, 0.0), (4.0, 1.0), (2.0, 0.5)] {
            let mut w = world();
            let (motor, shaft) = addon_motor(&mut w);
            addon_ticks(&mut w, 2);
            let part = Part {
                impact,
                ..generator(Dir::East, 16.0, capacity)
            };
            w.set_addon_part(0, motor, Some(part));
            assert_eq!(addon_ticks(&mut w, 40), NO_BREAKS);
            let k = &w.dims[0].kinetics;
            assert_eq!(
                k.speed(motor).map(f32::abs),
                Some(16.0),
                "{capacity} {impact}"
            );
            assert_eq!(
                k.speed(shaft).map(f32::abs),
                Some(16.0),
                "{capacity} {impact}"
            );
            let (_, stress, cap, over) = k.network(shaft).unwrap();
            assert_eq!((stress, cap, over), (impact * 16.0, capacity * 16.0, false));
        }
    }

    #[test]
    fn another_mods_load_whose_impact_changes_every_tick_is_never_broken() {
        use crate::kinetics::{Dir, Part};
        let mut w = world();
        let (_, shaft) = addon_motor(&mut w);
        let load = [2, 64, 0];
        let part = |impact| Part {
            impact,
            ..Part::half(Dir::West)
        };
        w.set_addon_part(0, load, Some(part(1.0)));
        addon_ticks(&mut w, 2);
        for t in 0..400 {
            let impact = if t % 2 == 0 { 2.0 } else { 1.0 };
            w.set_addon_part(0, load, Some(part(impact)));
            assert_eq!(addon_tick(&mut w), NO_BREAKS, "tick {t}");
            let k = &w.dims[0].kinetics;
            assert_eq!(k.speed(load).map(f32::abs), Some(16.0), "tick {t}");
            assert_eq!(
                k.network(shaft).map(|n| n.1),
                Some(impact * 16.0),
                "tick {t}"
            );
        }
        assert_eq!(w.dims[0].kinetics.flicker_score(load), 0);
    }

    /// Another mod's 8 RPM motor at 0 64 0, facing west, driven at 16 through that face by
    /// another at -2 64 0 across a shaft.
    fn driven_addon_motor(w: &mut CreateWorld) -> ([i32; 3], [i32; 3]) {
        use crate::kinetics::Dir;
        let (driver, shaft, motor) = ([-2, 64, 0], [-1, 64, 0], [0, 64, 0]);
        w.column_loaded(0, -1, 0);
        w.column_loaded(0, 0, 0);
        w.block_changed(0, shaft, 0, 2);
        w.set_addon_part(0, driver, Some(generator(Dir::East, 16.0, 4.0)));
        w.set_addon_part(0, motor, Some(generator(Dir::West, 8.0, 4.0)));
        assert_eq!(addon_ticks(w, 4), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(motor), Some(16.0));
        (motor, shaft)
    }

    #[test]
    fn another_mods_driven_motor_turned_away_runs_on_its_own() {
        use crate::kinetics::Dir;
        for (face, rpm) in [(Dir::East, -8.0), (Dir::Up, 4.0)] {
            let mut w = world();
            let (motor, shaft) = driven_addon_motor(&mut w);
            w.set_addon_part(0, motor, Some(generator(face, rpm, 4.0)));
            assert_eq!(addon_ticks(&mut w, 40), NO_BREAKS, "{face:?}");
            let k = &w.dims[0].kinetics;
            assert_eq!(k.speed(motor), Some(rpm), "{face:?}");
            assert_eq!(k.speed(shaft), Some(16.0), "{face:?}: still the driver's");
        }
    }

    #[test]
    fn another_mods_large_cog_that_loses_its_cog_lets_its_small_cog_go() {
        use crate::kinetics::{Axis, Part};
        let mut w = world();
        w.column_loaded(0, 0, 0);
        let (large, small) = ([0, 64, 0], [1, 65, 0]);
        let cog = |large: bool, rpm| Part {
            generated: rpm,
            capacity: if rpm == 0.0 { 0.0 } else { 4.0 },
            initialization: crate::kinetics::GeneratorInitialization::EveryLoad,
            ..Part::cog(Axis::Z, large)
        };
        w.set_addon_part(0, large, Some(cog(true, 16.0)));
        w.set_addon_part(0, small, Some(cog(false, 0.0)));
        assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(small), Some(-32.0));
        let bare = Part {
            generated: 8.0,
            capacity: 4.0,
            initialization: crate::kinetics::GeneratorInitialization::EveryLoad,
            ..Part::shaft(Axis::Z)
        };
        w.set_addon_part(0, large, Some(bare));
        assert_eq!(addon_ticks(&mut w, 40), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(large), Some(8.0));
        assert_eq!(w.dims[0].kinetics.speed(small), Some(0.0));
    }

    #[test]
    fn another_mods_motor_loads_at_the_speed_its_mod_now_gives() {
        use crate::kinetics::Dir;
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        addon_ticks(&mut w, 4);
        let (saved, was) = addon_save(&w, motor);
        let shaft_saved = w.dims[0].kinetics.saved_state(shaft).unwrap();
        for rpm in [64.0, 8.0, -16.0, 16.0] {
            let mut w = world();
            w.column_loaded(0, 0, 0);
            w.block_changed(0, shaft, 0, 2);
            w.restore_kinetic_state(0, shaft, shaft_saved);
            load_addon(&mut w, motor, generator(Dir::East, rpm, 4.0), (saved, was));
            addon_ticks(&mut w, 600);
            let k = &w.dims[0].kinetics;
            assert_eq!(k.speed(motor), Some(rpm), "{rpm}");
            assert_eq!(k.speed(shaft), Some(rpm), "{rpm}");
        }
    }

    #[test]
    fn another_mods_motor_stops_and_starts_in_place() {
        use crate::kinetics::Dir;
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        addon_ticks(&mut w, 2);
        w.set_addon_part(0, motor, Some(generator(Dir::East, 0.0, 4.0)));
        assert_eq!(addon_ticks(&mut w, 20), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(shaft), Some(0.0));
        w.set_addon_part(0, motor, Some(generator(Dir::East, 24.0, 4.0)));
        assert_eq!(addon_ticks(&mut w, 20), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(shaft), Some(24.0));
        assert_eq!(w.dims[0].kinetics.network(shaft).map(|n| n.2), Some(96.0));
    }

    #[test]
    fn another_mods_driven_load_that_changes_shape_is_driven_again() {
        use crate::kinetics::{Axis, Dir, Part};
        let mut w = world();
        let (_, shaft) = addon_motor(&mut w);
        let load = [2, 64, 0];
        w.set_addon_part(
            0,
            load,
            Some(Part {
                impact: 1.0,
                ..Part::half(Dir::West)
            }),
        );
        addon_ticks(&mut w, 4);
        assert_eq!(w.dims[0].kinetics.speed(load), Some(16.0));
        // A shaft through it now, then a gearbox: still on the motor's line, never broken.
        for part in [Part::shaft(Axis::X), Part::gearbox(Axis::Y)] {
            w.set_addon_part(
                0,
                load,
                Some(Part {
                    impact: 1.0,
                    ..part
                }),
            );
            assert_eq!(addon_ticks(&mut w, 20), NO_BREAKS);
            assert_eq!(w.dims[0].kinetics.speed(load).map(f32::abs), Some(16.0));
            assert_eq!(w.dims[0].kinetics.network(shaft).map(|n| n.1), Some(16.0));
        }
    }

    #[test]
    fn another_mods_part_turns_again_after_its_column_unloads_and_loads() {
        use crate::kinetics::Dir;
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        addon_ticks(&mut w, 4);
        let (saved, was) = addon_save(&w, motor);
        let shaft_saved = w.dims[0].kinetics.saved_state(shaft).unwrap();
        w.column_unloaded(0, 0, 0);
        assert!(!w.dims[0].kinetics.has_part(motor));
        assert_eq!(w.dims[0].block_entities.registration_order(motor), None);
        // The column again, as a host loads it: its blocks, then each block entity's load.
        w.column_loaded(0, 0, 0);
        w.block_changed(0, shaft, 0, 2);
        w.restore_kinetic_state(0, shaft, shaft_saved);
        load_addon(&mut w, motor, generator(Dir::East, 16.0, 4.0), (saved, was));
        assert_eq!(addon_ticks(&mut w, 20), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(shaft), Some(16.0));
        let listed = w.dims[0].columns[&(0, 0)]
            .iter()
            .filter(|&&p| p == motor)
            .count();
        assert_eq!(listed, 1);
    }

    #[test]
    fn another_mods_part_whose_state_is_not_kinetic_goes_and_comes_back() {
        use crate::kinetics::Dir;
        let mut w = world();
        let (motor, shaft) = addon_motor(&mut w);
        addon_ticks(&mut w, 2);
        // `refresh` of a state the mod says isn't kinetic, then of one that is again.
        w.set_addon_part(0, motor, None);
        addon_ticks(&mut w, 4);
        assert_eq!(w.dims[0].kinetics.speed(shaft), Some(0.0));
        w.set_addon_part(0, motor, Some(generator(Dir::East, 16.0, 4.0)));
        assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
        assert_eq!(w.dims[0].kinetics.speed(shaft), Some(16.0));
    }

    /// Another mod's block entity loading at `pos`, as `addon_parts` loads it: the part its mod
    /// gives now, then the kinetic state and generated speed its save holds.
    fn load_addon(
        w: &mut CreateWorld,
        pos: [i32; 3],
        part: crate::kinetics::Part,
        (saved, was): (crate::kinetics::SavedKineticState, crate::kinetics::Part),
    ) {
        w.set_addon_part(0, pos, Some(part));
        if w.restore_kinetic_state(0, pos, saved) {
            w.dims[0].kinetics.restore_addon_part(pos, Some(was));
        }
    }

    /// What another mod's block entity at `pos` saves: its kinetic state and part.
    fn addon_save(
        w: &CreateWorld,
        pos: [i32; 3],
    ) -> (crate::kinetics::SavedKineticState, crate::kinetics::Part) {
        let k = &w.dims[0].kinetics;
        (k.saved_state(pos).unwrap(), k.part(pos).unwrap())
    }

    /// An addon motor at the origin, Create's shaft and an addon load on x, saved from `w` and
    /// loaded into a new world in the order `motor_first` says, the motor and load as their
    /// mod gives them `now`.
    fn reload_addon_line(
        w: &CreateWorld,
        motor_first: bool,
        motor: crate::kinetics::Part,
        load: crate::kinetics::Part,
    ) -> CreateWorld {
        let (m, shaft, l) = ([0, 64, 0], [1, 64, 0], [2, 64, 0]);
        let (motor_saved, load_saved) = (addon_save(w, m), addon_save(w, l));
        let shaft_saved = w.dims[0].kinetics.saved_state(shaft).unwrap();
        let mut w = world();
        w.column_loaded(0, 0, 0);
        if motor_first {
            load_addon(&mut w, m, motor, motor_saved);
        }
        w.block_changed(0, shaft, 0, 2);
        w.restore_kinetic_state(0, shaft, shaft_saved);
        load_addon(&mut w, l, load, load_saved);
        if !motor_first {
            load_addon(&mut w, m, motor, motor_saved);
        }
        w
    }

    /// A shaft goes before the mod reads the column it came with: what it turned stops in the same
    /// tick, in that column and in one read before, however the rest is read.
    #[test]
    fn a_line_cut_before_it_is_read_stops_at_once() {
        use crate::kinetics::Dir;
        let motor = generator(Dir::East, 16.0, 8.0);
        let line: Vec<[i32; 3]> = (11..20).map(|x| [x, 64, 0]).collect();
        let mut before = world();
        before.column_loaded(0, 0, 0);
        before.column_loaded(0, 1, 0);
        before.set_addon_part(0, [10, 64, 0], Some(motor));
        for p in &line {
            before.block_changed(0, *p, 0, 2);
        }
        addon_ticks(&mut before, 4);
        let saved = |p: [i32; 3]| before.dims[0].kinetics.saved_state(p).unwrap();
        for cut in [13, 15] {
            for forward in [true, false] {
                let mut w = world();
                let read = |w: &mut CreateWorld, column: i32| {
                    let there = line.iter().filter(|p| p[0] >> 4 == column && p[0] != cut);
                    let mut there: Vec<_> = there.collect();
                    if !forward {
                        there.reverse();
                    }
                    for p in there {
                        w.block_loaded(0, *p, 2);
                        assert!(w.restore_kinetic_state(0, *p, saved(*p)));
                    }
                };
                w.column_loaded(0, 1, 0);
                read(&mut w, 1);
                assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
                assert_eq!(w.dims[0].kinetics.speed([19, 64, 0]), Some(16.0));
                w.block_changed(0, [cut, 64, 0], 2, 0);
                w.column_loaded(0, 0, 0);
                let motor_saved = addon_save(&before, [10, 64, 0]);
                load_addon(&mut w, [10, 64, 0], motor, motor_saved);
                read(&mut w, 0);
                assert_eq!(addon_tick(&mut w), NO_BREAKS);
                for p in line.iter().filter(|p| p[0] != cut) {
                    let want = if p[0] < cut { 16.0 } else { 0.0 };
                    let speed = w.dims[0].kinetics.speed(*p);
                    assert_eq!(speed, Some(want), "{p:?} cut at {cut}, {forward}");
                }
            }
        }
    }

    fn addon_load(impact: f32) -> crate::kinetics::Part {
        crate::kinetics::Part {
            impact,
            ..crate::kinetics::Part::half(crate::kinetics::Dir::West)
        }
    }

    /// The network's stress and capacity at Create's shaft, and whether it is overstressed.
    fn line_figures(w: &CreateWorld) -> (f32, f32, bool) {
        let (_, stress, capacity, over) = w.dims[0].kinetics.network([1, 64, 0]).unwrap();
        (stress, capacity, over)
    }

    #[test]
    fn another_mods_load_changing_as_its_chunk_loads_is_counted_once() {
        use crate::kinetics::Dir;
        let motor = generator(Dir::East, 16.0, 8.0);
        for motor_first in [true, false] {
            let mut w = world();
            w.column_loaded(0, 0, 0);
            w.set_addon_part(0, [0, 64, 0], Some(motor));
            w.block_changed(0, [1, 64, 0], 0, 2);
            w.set_addon_part(0, [2, 64, 0], Some(addon_load(2.0)));
            let mut t = 0;
            for reload in 0..4 {
                if reload > 0 {
                    let now = addon_load(if t % 2 == 0 { 2.0 } else { 3.0 });
                    w = reload_addon_line(&w, motor_first, motor, now);
                }
                // The load's own ticker changes its impact every tick, the first one before
                // Create's first tick after the load.
                for _ in 0..101 {
                    t += 1;
                    let impact = if t % 2 == 0 { 2.0 } else { 3.0 };
                    w.set_addon_part(0, [2, 64, 0], Some(addon_load(impact)));
                    assert_eq!(addon_tick(&mut w), NO_BREAKS);
                    let at = format!("reload {reload}, tick {t}, motor first {motor_first}");
                    assert_eq!(line_figures(&w), (impact * 16.0, 128.0, false), "{at}");
                    let speed = w.dims[0].kinetics.speed([2, 64, 0]).map(f32::abs);
                    assert_eq!(speed, Some(16.0), "{at}");
                }
            }
        }
    }

    #[test]
    fn another_mods_motor_loading_at_a_new_speed_leaves_right_totals() {
        use crate::kinetics::Dir;
        let load = addon_load(6.0);
        for motor_first in [true, false] {
            let mut w = world();
            w.column_loaded(0, 0, 0);
            w.set_addon_part(0, [0, 64, 0], Some(generator(Dir::East, 16.0, 8.0)));
            w.block_changed(0, [1, 64, 0], 0, 2);
            w.set_addon_part(0, [2, 64, 0], Some(load));
            addon_ticks(&mut w, 4);
            assert_eq!(line_figures(&w), (96.0, 128.0, false));
            for rpm in [-16.0, 8.0, 32.0, 16.0, -4.0] {
                w = reload_addon_line(&w, motor_first, generator(Dir::East, rpm, 8.0), load);
                assert_eq!(addon_ticks(&mut w, 20), NO_BREAKS);
                let at = format!("{rpm} RPM, motor first {motor_first}");
                let figures = (6.0 * f32::abs(rpm), 8.0 * f32::abs(rpm), false);
                assert_eq!(line_figures(&w), figures, "{at}");
                assert_eq!(w.dims[0].kinetics.speed([1, 64, 0]), Some(rpm), "{at}");
                // And as many ticks again: nothing drifts.
                assert_eq!(addon_ticks(&mut w, 200), NO_BREAKS);
                assert_eq!(line_figures(&w), figures, "{at}");
            }
        }
    }

    #[test]
    fn another_mods_generator_tells_its_clients_each_speed_it_generates() {
        use crate::kinetics::Dir;
        // What the glue tells clients after the level's solve (`sources::tell_generated`).
        fn told(w: &mut CreateWorld) -> Vec<[i32; 3]> {
            let mut t = std::mem::take(&mut w.dims[0].generator_changes);
            t.sort();
            t.dedup();
            t
        }
        let (m, l) = ([0, 64, 0], [2, 64, 0]);
        let load = addon_load(6.0);
        for motor_first in [true, false] {
            let mut w = world();
            w.column_loaded(0, 0, 0);
            w.set_addon_part(0, m, Some(generator(Dir::East, 16.0, 8.0)));
            assert_eq!(told(&mut w), [m], "placed generating");
            w.block_changed(0, [1, 64, 0], 0, 2);
            w.set_addon_part(0, l, Some(load));
            assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
            assert!(told(&mut w).is_empty(), "a load generates nothing");
            // Its capacity alone, or the same part again (`refresh` each tick): nothing to tell.
            w.set_addon_part(0, m, Some(generator(Dir::East, 16.0, 4.0)));
            w.set_addon_part(0, m, Some(generator(Dir::East, 16.0, 4.0)));
            assert_eq!(addon_ticks(&mut w, 2), NO_BREAKS);
            assert!(told(&mut w).is_empty());
            w.set_addon_part(0, m, Some(generator(Dir::East, 32.0, 4.0)));
            assert_eq!(told(&mut w), [m], "a new speed while running");
            assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
            told(&mut w);
            // Loaded at a new speed, the motor's change waits for the solve. Told before that,
            // its clients heard the saved speed; they hear the new one once it applies.
            w = reload_addon_line(&w, motor_first, generator(Dir::East, -16.0, 4.0), load);
            told(&mut w);
            assert_eq!(w.dims[0].kinetics.generated(m), Some(32.0), "as saved");
            assert_eq!(addon_ticks(&mut w, 1), NO_BREAKS);
            let at = format!("motor first {motor_first}");
            assert_eq!(told(&mut w), [m], "{at}");
            assert_eq!(w.dims[0].kinetics.generated(m), Some(-16.0), "{at}");
            // A change while it loads waits too, and is told once it applies.
            w = reload_addon_line(&w, motor_first, generator(Dir::East, -16.0, 4.0), load);
            w.set_addon_part(0, m, Some(generator(Dir::East, 8.0, 4.0)));
            told(&mut w);
            assert_eq!(addon_ticks(&mut w, 1), NO_BREAKS);
            assert_eq!(told(&mut w), [m], "{at}");
            assert_eq!(w.dims[0].kinetics.generated(m), Some(8.0), "{at}");
            // It stops generating: its clients hear 0.
            w.set_addon_part(0, m, Some(generator(Dir::East, 0.0, 4.0)));
            assert_eq!(told(&mut w), [m], "{at}");
            assert_eq!(w.dims[0].kinetics.generated(m), Some(0.0), "{at}");
            assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
            assert_eq!(line_figures(&w), (0.0, 0.0, false), "{at}");
        }
    }

    #[test]
    fn another_mods_parts_changing_shape_or_capacity_across_loads_leave_right_totals() {
        use crate::kinetics::{Axis, Dir, Part};
        // Each load, the motor as its mod now gives it, with the figures the line should have.
        let through = |rpm: f32, capacity: f32| Part {
            generated: rpm,
            capacity,
            ..Part::shaft(Axis::X)
        };
        let loads = [
            (generator(Dir::East, 16.0, 4.0), (96.0, 64.0, true)),
            (generator(Dir::East, 16.0, 8.0), (96.0, 128.0, false)),
            (through(16.0, 8.0), (96.0, 128.0, false)),
            (through(-8.0, 16.0), (48.0, 128.0, false)),
            (generator(Dir::East, 16.0, 8.0), (96.0, 128.0, false)),
        ];
        for motor_first in [true, false] {
            let mut w = world();
            w.column_loaded(0, 0, 0);
            w.set_addon_part(0, [0, 64, 0], Some(generator(Dir::East, 16.0, 8.0)));
            w.block_changed(0, [1, 64, 0], 0, 2);
            w.set_addon_part(0, [2, 64, 0], Some(addon_load(6.0)));
            addon_ticks(&mut w, 4);
            for (motor, figures) in loads {
                w = reload_addon_line(&w, motor_first, motor, addon_load(6.0));
                assert_eq!(addon_ticks(&mut w, 40), NO_BREAKS);
                let at = format!("{motor:?}, motor first {motor_first}");
                assert_eq!(line_figures(&w), figures, "{at}");
            }
        }
    }

    /// Random changes of an addon motor and load on Create's shaft between them, with saves and
    /// loads in either order between some of them, and changes in the tick of a load: once the
    /// line settles, its network counts what its parts give now, once.
    #[test]
    fn another_mods_parts_changing_at_random_across_loads_keep_right_totals() {
        use crate::kinetics::{Axis, Dir, Part};
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as usize
        };
        let (m, shaft, l) = ([0, 64, 0], [1, 64, 0], [2, 64, 0]);
        let rpms = [-32.0, -16.0, -8.0, 0.0, 8.0, 16.0, 32.0];
        for run in 0..200 {
            let mut w = world();
            w.column_loaded(0, 0, 0);
            w.block_changed(0, shaft, 0, 2);
            let mut motor = generator(Dir::East, 16.0, 8.0);
            let mut load = addon_load(1.0);
            w.set_addon_part(0, m, Some(motor));
            w.set_addon_part(0, l, Some(load));
            addon_ticks(&mut w, 2);
            for step in 0..60 {
                let mut changed_motor = motor;
                let rpm = rpms[next(7)];
                let capacity = [0.0, 4.0, 8.0, 16.0][next(4)];
                changed_motor = match next(6) {
                    0 => Part {
                        generated: rpm,
                        capacity,
                        ..Part::shaft(Axis::X)
                    },
                    1 => generator(Dir::Up, rpm, capacity),
                    2 => generator(Dir::East, rpm, capacity),
                    3 => Part {
                        generated: rpm,
                        ..changed_motor
                    },
                    4 => Part {
                        capacity,
                        ..changed_motor
                    },
                    _ => changed_motor,
                };
                let changed_load = addon_load([0.0, 1.0, 2.0, 3.0, 6.0][next(5)]);
                let reload = next(4) == 0;
                if reload {
                    // The parts change while unloaded: they load as their mod gives them now.
                    w = reload_addon_line(&w, next(2) == 0, changed_motor, changed_load);
                    motor = changed_motor;
                    load = changed_load;
                }
                // Changes in the tick (the first after a load), from the mods' tickers.
                if next(2) == 0 {
                    motor = changed_motor;
                    w.set_addon_part(0, m, Some(motor));
                }
                if next(2) == 0 {
                    load = addon_load([0.0, 1.0, 2.0, 3.0, 6.0][next(5)]);
                    w.set_addon_part(0, l, Some(load));
                }
                addon_ticks(&mut w, 1 + next(3));
                let broken = addon_ticks(&mut w, 30);
                assert_eq!(broken, NO_BREAKS, "run {run}, step {step}");
                let k = &w.dims[0].kinetics;
                assert_eq!(k.part(m), Some(motor), "run {run}, step {step}");
                assert_eq!(k.part(l), Some(load), "run {run}, step {step}");
                let Some((net, _)) = k.network_membership(shaft) else {
                    continue;
                };
                let (mut stress, mut capacity) = (0.0, 0.0);
                for (pos, part) in [(m, motor), (l, load)] {
                    if k.network_membership(pos).map(|n| n.0) != Some(net) {
                        continue;
                    }
                    let theoretical = k.network(pos).unwrap().0;
                    stress += part.impact * theoretical.abs();
                    capacity += part.capacity * part.generated.abs();
                }
                let (_, now_stress, now_capacity, over) = k.network(shaft).unwrap();
                let at = format!("run {run}, step {step}, {motor:?}, {load:?}");
                assert_eq!((now_stress, now_capacity), (stress, capacity), "{at}");
                assert_eq!(over, capacity < stress, "{at}");
                assert_eq!(k.network_totals(shaft), Some((stress, capacity)), "{at}");
            }
        }
    }

    #[test]
    fn another_mods_part_the_solve_breaks_leaves_nothing_behind() {
        use crate::kinetics::Dir;
        let mut w = world();
        w.column_loaded(0, 0, 0);
        let (east, shaft, west) = ([0, 64, 0], [1, 64, 0], [2, 64, 0]);
        w.block_changed(0, shaft, 0, 2);
        w.set_addon_part(0, east, Some(generator(Dir::East, 16.0, 4.0)));
        addon_ticks(&mut w, 2);
        for round in 0..5 {
            // Past the speed limit: the propagation breaks it (`RotationPropagator`).
            w.set_addon_part(0, west, Some(generator(Dir::West, 512.0, 4.0)));
            let broken = addon_ticks(&mut w, 4);
            assert_eq!(broken.len(), 1, "round {round}");
            let gone = broken[0];
            assert!(!w.dims[0].kinetics.has_part(gone));
            assert_eq!(w.dims[0].block_entities.registration_order(gone), None);
            for p in [east, west] {
                let listed = w.dims[0].columns[&(0, 0)]
                    .iter()
                    .filter(|&&q| q == p)
                    .count();
                assert_eq!(listed, usize::from(p != gone), "round {round} {p:?}");
            }
            assert_eq!(gone, west, "round {round}");
            assert_eq!(w.dims[0].kinetics.speed(shaft), Some(16.0), "round {round}");
        }
    }

    #[test]
    fn worlds_without_another_mods_part_solve_as_before() {
        // `solve_trace` on main before other mods' parts (#812, `0df36eb`).
        const BEFORE: u64 = 0x61bc_07dd_5bc8_8b79;
        assert_eq!(solve_trace(&mut world()), BEFORE);
        // One that came and went, in a column of its own, leaves nothing behind.
        let mut w = world();
        let part = crate::kinetics::Part {
            generated: 16.0,
            capacity: 4.0,
            ..crate::kinetics::Part::half(crate::kinetics::Dir::East)
        };
        w.column_loaded(0, 4, 4);
        w.set_addon_part(0, [64, 64, 64], Some(part));
        level_tick(&mut w);
        w.set_addon_part(0, [64, 64, 64], None);
        assert_eq!(solve_trace(&mut w), BEFORE);
    }

    #[test]
    fn an_engine_powers_the_shaft_it_finds_not_one_set_after_it() {
        // `SteamEngineBlock.onPlace` converts the shaft standing at `getShaftPos`; no rule of
        // Create's looks at a shaft set by a command later, in the same tick or not.
        let engine = vec![
            ("face", "wall"),
            ("facing", "east"),
            ("waterlogged", "false"),
        ];
        let axis = |a| vec![("axis", a), ("waterlogged", "false")];
        let names = [
            ("create:steam_engine", engine),
            ("create:shaft", axis("z")),
            ("create:powered_shaft", axis("z")),
        ];
        let table = || StateTable::new(10, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let (engine, shaft, powered) = (10, 11, 12);
        let (e, s) = ([1, 64, 0], [3, 64, 0]);
        let mut w = CreateWorld::new(table());
        w.apply_block_change(0, s, 0, shaft, false);
        w.apply_block_change(0, e, 0, engine, false);
        assert_eq!(w.shaft_changes(0), vec![(s, true)], "the shaft stood first");
        w.apply_block_change(0, s, shaft, powered, false);
        w.apply_block_change(0, e, engine, 0, false);
        assert_eq!(w.shaft_changes(0), vec![(s, false)], "the engine went");

        let mut w = CreateWorld::new(table());
        w.apply_block_change(0, e, 0, engine, false);
        w.apply_block_change(0, s, 0, shaft, false);
        assert_eq!(w.shaft_changes(0), vec![], "set after it, in its tick");
        w.apply_block_change(0, s, shaft, 0, false);
        w.apply_block_change(0, s, 0, shaft, false);
        assert_eq!(w.shaft_changes(0), vec![], "set a tick later");

        // Loaded, neither is placed: the shaft stays as it was saved.
        let mut w = CreateWorld::new(table());
        w.column_loaded(0, 0, 0);
        w.block_loaded(0, e, engine);
        w.block_loaded(0, s, shaft);
        assert_eq!(w.shaft_changes(0), vec![], "loaded");
    }

    #[test]
    fn chutes_tick_in_their_registration_order() {
        // Java issue #139: `ChuteBlockEntity.tick` runs on the level's block-entity ticker in
        // registration order, so a stack a chute hands down during its own tick (`handleDownwardOutput`
        // sets the target chute's item at the top) moves on in the same level tick when the
        // target is registered after it, and waits a tick when it is registered before it.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:chute",
                vec![("facing", "down"), ("shape", "normal")],
            ),
            ("create:smart_chute", vec![]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        // Registration order, not position: the chute below is placed first, so it ticks
        // before the one above it (whose stack then waits a tick); the one at z 6 last.
        w.apply_block_change(0, [0, 8, 5], 0, 10, false);
        w.apply_block_change(0, [0, 9, 5], 0, 10, false);
        w.apply_block_change(0, [0, 8, 6], 0, 11, false);
        let order = |mut phase: ChuteTicks, w: &CreateWorld| {
            let mut out = Vec::new();
            while let Some(p) = phase.next(w) {
                out.push(p);
            }
            out
        };
        assert_eq!(
            order(w.chute_ticks(0), &w),
            vec![[0, 8, 5], [0, 9, 5], [0, 8, 6]]
        );
        // One removed leaves the walk; the transport walk never holds them.
        w.apply_block_change(0, [0, 8, 5], 10, 0, false);
        assert_eq!(order(w.chute_ticks(0), &w), vec![[0, 9, 5], [0, 8, 6]]);
        let mut phase = w.block_entity_ticks(0, 0);
        assert!(phase.next(&mut w).is_none());
    }

    #[test]
    fn a_chute_s_stack_goes_on_from_its_saved_position() {
        // Java issue #161: `ChuteBlockEntity.write` saves `ItemPosition` and `read` starts the
        // stack there again (`ChuteBlockEntity.java:554`, `:565`). Observed in Java: a stack
        // that entered at the top, four ticks down (0.2) when the world reloads, is at
        // 2.9802322e-8 the tick after and leaves the next; the port started it again at 0.5.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:chute",
            vec![("facing", "down"), ("shape", "normal")],
        )];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [0, 7, 5];
        w.apply_block_change(0, pos, 0, 10, false);
        let mut at = 1.0;
        w.set_chute_position(0, pos, at);
        for _ in 0..4 {
            let crate::chute::Fall::At(next) = crate::chute::fall(at, true) else {
                panic!("still in the chute");
            };
            at = next;
            w.set_chute_position(0, pos, at);
        }
        // Each move marks the column, so the tick's flush writes it.
        assert_eq!(w.take_unsaved(0), vec![(0, 0)]);
        let saved = w.column_chutes(0, 0, 0);
        assert_eq!(saved, vec![(pos, at)]);
        w.column_unloaded(0, 0, 0);
        w.load_chutes(0, saved.into_iter());
        w.block_loaded(0, pos, 10);
        let loaded = w.dims[0].chutes[&pos];
        assert_eq!(loaded, at);
        assert_eq!(
            crate::chute::fall(loaded, true),
            crate::chute::Fall::At(2.9802322e-8)
        );
        assert_eq!(
            crate::chute::fall(2.9802322e-8, true),
            crate::chute::Fall::Out
        );
    }

    #[test]
    fn only_a_newly_placed_tunnel_takes_a_fresh_shape() {
        // Java issue #134: `BeltTunnelBlock.onWrenched` sets the window with `UPDATE_CLIENTS`
        // alone, so no shape update runs on the tunnel; `updateShape`, when a neighbour does
        // change, keeps a state whose `hasWindow` fits (`BeltTunnelBlock.java:117-127`,
        // `:196-204`). A fresh shape is only `getStateForPlacement`'s, for a tunnel just
        // placed — not for a state change of its own, nor for one loaded with the world.
        let shape = |s| ("create:andesite_tunnel", vec![("axis", "z"), ("shape", s)]);
        let names = [shape("straight"), shape("window"), shape("closed")];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let at = [0, 9, 5];
        // Placed: the placement state is computed fresh (`getStateForPlacement`).
        w.apply_block_change(0, at, 0, 10, false);
        assert_eq!(w.dims[0].tunnel_fresh, vec![at]);
        assert_eq!(w.dims[0].tunnels_new, vec![at]);
        w.dims[0].tunnel_fresh.clear();
        // The wrench toggles the window (`UPDATE_CLIENTS`): no shape update runs at all.
        w.apply_block_change(0, at, 10, 11, false);
        w.apply_block_change(0, at, 11, 12, false);
        assert!(w.dims[0].tunnel_fresh.is_empty());
        // A neighbour's change asks `updateShape`, which keeps a window that fits: that queue
        // (`neighbor_changed`) is not the fresh one.
        w.neighbor_changed(0, at, 12);
        assert!(w.dims[0].tunnel_fresh.is_empty());
        assert_eq!(w.dims[0].tunnel_checks, vec![at]);
    }

    #[test]
    fn a_tunnel_asks_can_survive_only_when_the_block_below_changes() {
        // `BeltTunnelBlock.neighborChanged` (`:95-107`) checks `canSurvive` only for
        // `fromPos.equals(pos.below())`; `onPlace` and `getStateForPlacement` never destroy.
        let names = [(
            "create:andesite_tunnel",
            [("axis", "z"), ("shape", "straight")],
        )];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let at = [0, 9, 5];
        w.apply_block_change(0, at, 0, 10, false);
        w.dims[0].states.insert(at, 10);
        assert_eq!(w.dims[0].tunnel_fresh, vec![at]);
        assert!(w.dims[0].tunnel_survive.is_empty());
        // The block below it changes (a `/setblock` over the belt).
        w.apply_block_change(0, [0, 8, 5], 0, 10, false);
        assert_eq!(w.dims[0].tunnel_survive, vec![at]);
    }

    #[test]
    fn a_brass_tunnel_drops_the_filters_of_sides_it_lost() {
        // Seed 6382: a `cross` tunnel along z with an iron ingot on its west filter loses the
        // depot west of its belt; Java's tunnel then has sides east, north and south and no west
        // filter, so the west slot is empty when the depot comes back.
        use crate::filter::{Filter, Spec};
        use crate::kinetics::Dir;
        let mut w = CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ));
        let at = [0, 9, 2];
        let d = &mut w.dims[0];
        d.tunnel_filters
            .insert((at, Dir::West), Filter::item("minecraft:iron_ingot"));
        d.tunnel_filters.insert(
            (at, Dir::North),
            Filter::compile(&Spec::item("create:filter")),
        );
        let all = [Dir::North, Dir::South, Dir::West, Dir::East];
        assert!(!w.keep_side_filters(0, at, &all));
        assert_eq!(w.dims[0].tunnel_filters.len(), 2);
        let sides = crate::tunnel::sides(crate::kinetics::Axis::Z, crate::tunnel::Shape::TRight);
        assert!(!sides.contains(&Dir::West));
        assert!(w.keep_side_filters(0, at, &sides));
        assert!(!w.dims[0].tunnel_filters.contains_key(&(at, Dir::West)));
        assert!(w.dims[0].dropped_filters.is_empty());
        assert!(w.keep_side_filters(0, at, &[]));
        assert!(w.dims[0].tunnel_filters.is_empty());
        assert_eq!(w.dims[0].dropped_filters.len(), 1);
        assert_eq!(w.dims[0].dropped_filters[0].0, at);
    }

    fn item_belt_world(rpm: f32) -> CreateWorld {
        let belt = |part| {
            (
                "create:belt",
                vec![("facing", "south"), ("slope", "horizontal"), ("part", part)],
            )
        };
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            belt("start"),
            belt("middle"),
            belt("end"),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        for (start, length) in [(0, 5), (-4, 4)] {
            for i in 0..length {
                w.block_changed(
                    0,
                    [0, 8, start + i],
                    0,
                    if i == 0 {
                        11
                    } else if i == length - 1 {
                        13
                    } else {
                        12
                    },
                );
            }
            w.block_changed(0, [-1, 8, start], 0, 10);
            w.set_motor(0, [-1, 8, start], rpm);
        }
        transport_walk(&mut w);
        w.tick(0, &mut Vec::new());
        w
    }

    #[test]
    fn a_belt_broken_anywhere_goes_whole_and_another_does_not() {
        let mut w = item_belt_world(32.0);
        let at = |z| [0, 8, z];
        let (belt, other) = (0..5, -4..0);
        assert!(belt.clone().all(|z| !w.belt_breaking(0, at(z))));
        // Both ends blown up before the middle.
        for (z, state) in [(0, 11), (4, 13)] {
            w.block_changed(0, at(z), state, 0);
            assert!((1..4).all(|z| w.belt_breaking(0, at(z))));
            assert_eq!(w.belt_breaking(0, at(4)), z == 0);
        }
        assert!(other.clone().all(|z| !w.belt_breaking(0, at(z))));
        w.dims[0].belt_breaks.clear();
        assert!(other.chain(belt).all(|z| !w.belt_breaking(0, at(z))));
    }

    /// The columns around the origin loaded, as a host tells of them.
    fn near_columns_loaded(mut w: CreateWorld) -> CreateWorld {
        for cx in -1..=1 {
            for cz in -1..=1 {
                w.column_loaded(0, cx, cz);
            }
        }
        w
    }

    /// An empty world whose states are a creative motor facing east (10) and belt segments
    /// facing south (`BELT_START`, `BELT_MIDDLE`, `BELT_END`).
    fn belt_states_world() -> CreateWorld {
        let belt = |part| {
            (
                "create:belt",
                vec![("facing", "south"), ("slope", "horizontal"), ("part", part)],
            )
        };
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            belt("start"),
            belt("middle"),
            belt("end"),
        ];
        near_columns_loaded(CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        )))
    }

    /// The parts of `long_belt_world`'s belt states.
    const BELT_START: u32 = 11;
    const BELT_MIDDLE: u32 = 12;
    const BELT_END: u32 = 13;

    /// One belt of `length` segments along +z from `[0, 8, 0]` (facing south), its creative
    /// motor at `[-1, 8, 0]` turning the START.
    fn long_belt_world(length: i32, rpm: f32) -> CreateWorld {
        let mut w = belt_states_world();
        for i in 0..length {
            let state = if i == 0 {
                BELT_START
            } else if i == length - 1 {
                BELT_END
            } else {
                BELT_MIDDLE
            };
            w.block_changed(0, [0, 8, i], 0, state);
        }
        w.block_changed(0, [-1, 8, 0], 0, 10);
        w.set_motor(0, [-1, 8, 0], rpm);
        transport_walk(&mut w);
        w.tick(0, &mut Vec::new());
        w
    }

    #[test]
    fn restore_belt_segment_rejects_invalid_geometry_before_publishing_membership() {
        let at = [0, 8, 0];
        for (pos, controller, index, length) in [
            (at, [30_000_000, 8, 0], 1, 2),
            ([0, 2032, 0], at, 1, 2),
            (at, at, 0, 1001),
        ] {
            let mut w = belt_states_world();
            let state = if index == 0 { BELT_START } else { BELT_END };
            w.dims[0].states.insert(pos, state);
            w.restore_belt_segment(
                0,
                pos,
                crate::belt::SavedSegment {
                    controller,
                    index,
                    length,
                },
            );
            let d = &w.dims[0];
            assert!(d.belt_of.is_empty());
            assert!(d.settings.get(&pos).is_none_or(|s| s.belt.is_none()));
            assert!(d.belts.is_empty());
            assert!(!d.kinetics.has_part(pos));
        }
    }

    #[test]
    fn restore_belt_segment_accepts_a_controller_at_the_chain_limit() {
        let at = [29_999_999, 2031, -30_000_000];
        let mut w = belt_states_world();
        for i in 0..1000 {
            let state = match i {
                0 => BELT_START,
                999 => BELT_END,
                _ => BELT_MIDDLE,
            };
            w.dims[0].states.insert([at[0], at[1], at[2] + i], state);
        }
        w.restore_belt_segment(
            0,
            at,
            crate::belt::SavedSegment {
                controller: at,
                index: 0,
                length: 1000,
            },
        );
        let d = &w.dims[0];
        assert_eq!(d.belt_of.get(&at), Some(&at));
        assert_eq!(d.settings[&at].belt, Some(at));
        let chain = &d.belts[&at].chain;
        assert_eq!(chain.len(), 1000);
        assert_eq!(chain.first(), Some(&at));
        assert_eq!(chain.last(), Some(&[29_999_999, 2031, -29_999_001]));
        assert!(d.kinetics.has_part(at));
    }

    /// Passing over the shafts, cogwheels and segments with nothing to do changes nothing: two
    /// worlds are built up, cut, turned, stopped, unloaded and loaded alike, and one of them looks
    /// at every block entity in full in each tick.
    #[test]
    fn a_walk_that_passes_over_idle_entities_ends_as_a_full_one() {
        const AREA: i32 = 20;
        let states = || {
            let axis = |name, axis| (name, vec![("axis", axis)]);
            let belt = |part| {
                let facing = ("facing", "south");
                let props = vec![facing, ("slope", "horizontal"), ("part", part)];
                ("create:belt", props)
            };
            let names = [
                ("create:creative_motor", vec![("facing", "east")]),
                belt("start"),
                belt("middle"),
                belt("end"),
                axis("create:shaft", "x"),
                axis("create:shaft", "z"),
                axis("create:cogwheel", "x"),
                axis("create:large_cogwheel", "x"),
                axis("create:gearbox", "y"),
            ];
            let table = StateTable::new(10, names.iter().map(|(n, p)| (*n, p.iter().copied())));
            let mut w = near_columns_loaded(CreateWorld::new(table));
            w.column_loaded(0, 0, 2);
            w
        };
        let set = |w: &mut CreateWorld, at, new| {
            let old = w.dims[0].states.get(&at).copied().unwrap_or(0);
            if old != new {
                w.block_changed(0, at, old, new);
            }
        };
        let walk = |w: &mut CreateWorld, now| {
            let mut log = Vec::new();
            let mut turns = w.block_entity_ticks(0, now);
            while let Some(turn) = turns.next(w) {
                log.push(format!("{turn:?}"));
                match turn {
                    EntityTurn::DestroyBelt(at) => set(w, at, 0),
                    EntityTurn::Breaks(events) => {
                        for event in events {
                            if let Event::Break { pos } = event {
                                set(w, pos, 0);
                            }
                        }
                    }
                    _ => {}
                }
                crate::belt::break_cascade(&mut BeltBreakGround(
                    w,
                    |w: &mut CreateWorld, b: BeltBreak| set(w, b.pos, 0),
                ));
            }
            let mut events = Vec::new();
            w.tick(0, &mut events);
            log.push(format!("{events:?}"));
            for event in events {
                if let Event::Break { pos } = event {
                    set(w, pos, 0);
                }
            }
            log
        };
        let (mut seed, mut passed, mut turning) = (7_u64, 0, 0);
        let mut random = |n: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as i32
        };
        for _ in 0..60 {
            let mut worlds = [states(), states()];
            for now in 0..160 {
                let kind = random(12);
                let at = [random(5), 8 + random(2), random(AREA)];
                let (length, state) = (2 + random(12), 14 + random(5) as u32);
                let rpm = [0.0, 16.0, -32.0, 256.0][random(4) as usize];
                for w in &mut worlds {
                    match kind {
                        0..=2 => {
                            for i in 0..length {
                                let part = if i == 0 {
                                    BELT_START
                                } else if i == length - 1 {
                                    BELT_END
                                } else {
                                    BELT_MIDDLE
                                };
                                set(w, [at[0], at[1], at[2] + i], part);
                            }
                        }
                        3 | 4 => {
                            set(w, at, 10);
                            w.set_motor(0, at, rpm);
                        }
                        5 | 6 => set(w, at, state),
                        7 => set(w, at, 0),
                        8 if w.state_at(0, at) == Some(10) => {
                            w.set_motor(0, at, rpm);
                        }
                        9 if length < 4 => {
                            let column = [0, 1, 2][at[2] as usize % 3];
                            let there: Vec<_> = (w.dims[0].states.iter())
                                .filter(|(p, _)| (p[0] >> 4, p[2] >> 4) == (0, column))
                                .map(|(p, s)| (*p, *s))
                                .collect();
                            let mut there: Vec<_> = there
                                .into_iter()
                                .map(|(p, s)| (p, s, w.saved_belt_segment(0, p)))
                                .collect();
                            there.sort_by_key(|(p, ..)| *p);
                            w.column_unloaded(0, 0, column);
                            w.column_loaded(0, 0, column);
                            for (p, s, saved) in there {
                                w.block_loaded(0, p, s);
                                if let Some(saved) = saved {
                                    w.restore_belt_segment(0, p, saved);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                worlds[1].dims[0].block_entities.forget_idle();
                let logs = worlds.each_mut().map(|w| walk(w, now));
                assert_eq!(logs[0], logs[1], "tick {now}");
                let ends = worlds.each_ref().map(|w| {
                    let d = &w.dims[0];
                    let mut all: Vec<_> = (d.states.iter())
                        .map(|(p, s)| {
                            let kinetics = (w.speed(0, *p), d.kinetics.network(*p));
                            let belt = (
                                d.belt_of.get(p).copied(),
                                d.belts.get(p).map(|b| b.chain.clone()),
                            );
                            (*p, *s, kinetics, belt)
                        })
                        .collect();
                    all.sort_by_key(|at| at.0);
                    all
                });
                assert_eq!(ends[0], ends[1], "tick {now}");
                passed += worlds[0].dims[0].block_entities.idle_count();
                turning += ends[0]
                    .iter()
                    .filter(|p| p.2.0.is_some_and(|s| s != 0.0))
                    .count();
            }
        }
        assert!(passed > 10_000 && turning > 10_000, "{passed} {turning}");
    }

    /// Chains between two conveyors change neither block: the walk that passed over both finds them
    /// to attach again.
    #[test]
    fn conveyors_passed_over_turn_as_their_chains_come_and_go() {
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:chain_conveyor", vec![]),
        ];
        let table = StateTable::new(10, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = near_columns_loaded(CreateWorld::new(table));
        let (motor, near, far) = ([0, 8, 0], [0, 9, 0], [6, 9, 0]);
        let conveyor = 11;
        w.block_changed(0, motor, 0, 10);
        w.set_motor(0, motor, 16.0);
        for at in [near, far] {
            w.block_changed(0, at, 0, conveyor);
        }
        let tick = |w: &mut CreateWorld, now| {
            let mut turns = w.block_entity_ticks(0, now);
            while turns.next(w).is_some() {}
            w.tick(0, &mut Vec::new());
        };
        (0..5).for_each(|now| tick(&mut w, now));
        assert_eq!(w.dims[0].block_entities.idle_count(), 3);
        assert_eq!(w.speed(0, far), Some(0.0));
        let turns = w.speed(0, near).unwrap();
        assert!(turns != 0.0);
        w.dims[0].kinetics.set_far(near, vec![far]);
        w.dims[0].kinetics.set_far(far, vec![near]);
        (5..8).for_each(|now| tick(&mut w, now));
        assert_eq!(w.speed(0, far), Some(turns));
        w.dims[0].kinetics.set_far(near, Vec::new());
        w.dims[0].kinetics.set_far(far, Vec::new());
        (8..11).for_each(|now| tick(&mut w, now));
        assert_eq!(w.speed(0, far), Some(0.0));
        assert_eq!(w.speed(0, near), Some(turns));
    }

    #[test]
    fn pipes_are_walked_in_the_order_of_all_block_entities() {
        const PIPES: [&str; 6] = [
            "create:fluid_pipe",
            "create:glass_fluid_pipe",
            "create:encased_fluid_pipe",
            "create:smart_fluid_pipe",
            "create:fluid_valve",
            "create:mechanical_pump",
        ];
        let names = PIPES.into_iter().chain(["create:shaft", "create:chute"]);
        let mut w = near_columns_loaded(CreateWorld::new(StateTable::new(
            10,
            names.map(|name| (name, None::<(&str, &str)>.into_iter())),
        )));
        let mut now = [0; 24];
        for step in 0..200_u32 {
            let x = (step * 7 % 24) as usize;
            let next = [10, 16, 13, 0, 11, 15, 17, 14, 12][(step * 5 % 9) as usize];
            w.block_changed(0, [x as i32, 8, 0], now[x], next);
            now[x] = next;
            let mut walk = w.dims[0].block_entities.walk(View::All);
            let all: Vec<_> = std::iter::from_fn(|| walk.next(&w.dims[0].block_entities))
                .filter(|p| (10..16).contains(&now[p[0] as usize]))
                .collect();
            assert_eq!(
                all.len(),
                now.iter().filter(|s| (10..16).contains(*s)).count()
            );
            assert_eq!(w.fluid_transport_positions(0), all);
        }
    }

    /// The block entity walk as a host takes it: `initBelt`'s destroys break the cell (the
    /// break cascade leaving air) and drop nothing; what each turn's segment dropped is returned.
    fn init_walk(w: &mut CreateWorld) -> Vec<[i32; 3]> {
        let mut destroyed = Vec::new();
        let mut turns = w.block_entity_ticks(0, 0);
        while let Some(turn) = turns.next(w) {
            if let EntityTurn::DestroyBelt(at) = turn {
                destroyed.push(at);
                let old = w.dims[0].states[&at];
                w.block_changed(0, at, old, 0);
                crate::belt::break_cascade(&mut BeltBreakGround(
                    w,
                    |w: &mut CreateWorld, b: BeltBreak| {
                        let old = w.dims[0].states[&b.pos];
                        w.block_changed(0, b.pos, old, 0);
                    },
                ));
            }
        }
        destroyed
    }

    /// An empty world with a creative motor facing east (10), then each `(facing, part)` belt
    /// state in order from 11.
    fn facing_belts_world(belts: &[(&str, &str)]) -> CreateWorld {
        let mut names = vec![("create:creative_motor", vec![("facing", "east")])];
        for &(facing, part) in belts {
            names.push((
                "create:belt",
                vec![("facing", facing), ("slope", "horizontal"), ("part", part)],
            ));
        }
        near_columns_loaded(CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        )))
    }

    #[test]
    fn a_restored_segment_keeps_the_controller_its_block_entity_read() {
        let (old, new, end) = ([1, 8, 1], [1, 8, 0], [2, 8, 0]);
        let saved = |controller, index| crate::belt::SavedSegment {
            controller,
            index,
            length: 2,
        };
        let records = [
            (old, 11, saved(old, 0)),
            (new, 12, saved(new, 0)),
            (end, 13, saved(new, 1)),
        ];
        for order in [[0, 1, 2], [1, 0, 2], [1, 2, 0], [2, 1, 0]] {
            let mut w =
                facing_belts_world(&[("north", "start"), ("east", "start"), ("east", "end")]);
            for i in order {
                let (p, state, saved) = records[i];
                w.block_loaded(0, p, state);
                w.restore_belt_segment(0, p, saved);
            }
            let d = &w.dims[0];
            assert_eq!(d.settings[&old].belt, Some(old));
            assert_eq!(d.settings[&new].belt, Some(new));
            assert_eq!(d.settings[&end].belt, Some(new));
            assert_eq!(d.belt_of[&new], new);
            assert_eq!(d.belts[&new].chain, [new, end]);
            assert_eq!(w.saved_belt_segment(0, new), Some(saved(new, 0)));
        }
    }

    #[test]
    fn rewriting_a_controller_in_place_turns_its_belt_the_other_way() {
        let (start, end) = ([0, 8, 0], [1, 8, 0]);
        let mut w = facing_belts_world(&[("east", "start"), ("east", "end"), ("west", "start")]);
        w.block_changed(0, start, 0, 11);
        w.block_changed(0, end, 0, 12);
        transport_walk(&mut w);
        assert_eq!(
            w.dims[0].belts[&start].segment.facing,
            crate::kinetics::Dir::East
        );
        w.block_changed(0, start, 11, 13);
        assert_eq!(
            w.dims[0].belts[&start].segment.facing,
            crate::kinetics::Dir::West
        );
    }

    #[test]
    fn a_segment_its_own_init_belt_destroys_finishes_its_tick_in_the_network() {
        let (motor, start, end, pulley, lone) =
            ([-1, 8, 0], [0, 8, 0], [0, 8, 1], [0, 8, 2], [1, 8, 0]);
        let mut w = facing_belts_world(&[
            ("south", "start"),
            ("south", "end"),
            ("south", "pulley"),
            ("north", "start"),
        ]);
        w.block_changed(0, motor, 0, 10);
        w.block_changed(0, start, 0, 11);
        w.block_changed(0, end, 0, 12);
        w.set_motor(0, motor, 16.0);
        transport_walk(&mut w);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, pulley, 0, 13);
        assert!(init_walk(&mut w).is_empty());
        assert_eq!(w.dims[0].kinetics.network_membership(motor).unwrap().1, 3);
        w.block_changed(0, lone, 0, 14);
        assert_eq!(init_walk(&mut w), [lone]);
        assert!(!w.dims[0].states.contains_key(&lone));
        assert_eq!(w.dims[0].kinetics.network_membership(motor).unwrap().1, 4);
    }

    #[test]
    fn a_segment_its_own_init_belt_destroys_joins_nothing_through_its_pulley() {
        let (motor, start, end, lone) = ([-1, 8, 0], [0, 8, 0], [0, 8, 1], [1, 8, 0]);
        let mut w = facing_belts_world(&[("south", "start"), ("south", "end"), ("north", "start")]);
        w.block_changed(0, motor, 0, 10);
        w.block_changed(0, start, 0, 11);
        w.block_changed(0, end, 0, 12);
        w.set_motor(0, motor, 16.0);
        transport_walk(&mut w);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, lone, 0, 13);
        assert_eq!(init_walk(&mut w), [lone]);
        assert_eq!(w.dims[0].kinetics.network_membership(motor).unwrap().1, 3);
    }

    #[test]
    fn init_belt_destroys_a_lone_segment_or_the_controller_of_a_chain_of_one() {
        let (a, b) = ([0, 8, 0], [0, 8, 1]);
        for part in [BELT_START, BELT_MIDDLE, BELT_END] {
            let mut w = belt_states_world();
            w.block_changed(0, a, 0, part);
            // A lone START is its own controller; a MIDDLE or END finds no belt behind it.
            assert_eq!(init_walk(&mut w), [a]);
            assert!(w.dims[0].states.is_empty());
        }
        // A START and MIDDLE form a chain of two: no END is needed (`getBeltChain`).
        let mut w = belt_states_world();
        w.block_changed(0, a, 0, BELT_START);
        w.block_changed(0, b, 0, BELT_MIDDLE);
        assert!(init_walk(&mut w).is_empty());
        assert_eq!(w.dims[0].belts[&a].chain, [a, b]);
    }

    #[test]
    fn a_belt_is_whole_to_what_its_controller_carries_and_cut_to_the_rest() {
        let (a, b, elsewhere) = ([0, 8, 0], [0, 8, 1], [5, 8, 5]);
        let mut w = belt_states_world();
        w.block_changed(0, a, 0, BELT_START);
        w.block_changed(0, b, 0, BELT_MIDDLE);
        assert!(init_walk(&mut w).is_empty());
        // Create's passengers map is null until the controller first ticks while turning, and
        // nothing joins it before.
        let on = crate::belt::Segment {
            facing: crate::kinetics::Dir::South,
            slope: crate::belt::Slope::Horizontal,
            part: crate::belt::Part::Middle,
        };
        assert!(
            !w.dims[0]
                .belts
                .get_mut(&a)
                .unwrap()
                .passengers
                .inside(7, b, on, b)
        );
        assert!(!w.belt_collides_whole(b, Some(7)));
        let passengers = &mut w.dims[0].belts.get_mut(&a).unwrap().passengers;
        passengers.tick(true, true, |_| true);
        assert!(passengers.inside(7, b, on, b));
        // It is the controller's passengers that count, at any of its segments.
        assert!(w.belt_collides_whole(a, Some(7)) && w.belt_collides_whole(b, Some(7)));
        assert!(!w.belt_collides_whole(b, Some(8)));
        // No entity in the query, or no belt there.
        assert!(w.belt_collides_whole(b, None));
        assert!(w.belt_collides_whole(elsewhere, Some(8)));
    }

    #[test]
    fn a_lone_start_in_front_of_a_belt_joins_it_and_orphans_its_items() {
        let (lone, start, end) = ([0, 8, 0], [0, 8, 1], [0, 8, 2]);
        let mut w = belt_states_world();
        w.block_changed(0, start, 0, BELT_START);
        w.block_changed(0, end, 0, BELT_END);
        transport_walk(&mut w);
        let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        w.dims[0].belts.get_mut(&start).unwrap().items =
            crate::belt::Inventory::from_saved(vec![item], false);
        w.block_changed(0, lone, 0, BELT_START);
        assert!(init_walk(&mut w).is_empty());
        let d = &w.dims[0];
        assert_eq!(d.belts.len(), 1);
        assert_eq!(d.belts[&lone].chain, [lone, start, end]);
        assert!(d.belts[&lone].items.is_empty());
        assert!(d.belt_drops.is_empty());
    }

    #[test]
    fn a_lone_middle_behind_a_belt_is_destroyed_and_takes_the_belt_with_it() {
        let (lone, start, end) = ([0, 8, 0], [0, 8, 1], [0, 8, 2]);
        let mut w = belt_states_world();
        w.block_changed(0, start, 0, BELT_START);
        w.block_changed(0, end, 0, BELT_END);
        transport_walk(&mut w);
        w.block_changed(0, lone, 0, BELT_MIDDLE);
        assert_eq!(init_walk(&mut w), [lone]);
        let d = &w.dims[0];
        assert!(d.belts.is_empty() && d.belt_of.is_empty());
        assert!(d.states.is_empty());
    }

    #[test]
    fn a_landed_segment_walks_past_no_refused_cell_and_breaks_nothing_there() {
        let (landed, refused, beyond) = ([0, 8, 0], [0, 8, 1], [0, 8, 2]);
        let mut w = belt_states_world();
        // The refused cell holds a standing belt's START, which Create's skipped block never is.
        w.block_changed(0, refused, 0, BELT_START);
        w.block_changed(0, beyond, 0, BELT_END);
        transport_walk(&mut w);
        w.block_changed(0, landed, 0, BELT_START);
        w.land_belt_segments(0, &[landed], &[refused]);
        assert_eq!(init_walk(&mut w), [landed]);
        let d = &w.dims[0];
        assert_eq!(d.belts[&refused].chain, [refused, beyond]);
        assert!(!d.states.contains_key(&landed));
        assert!(d.belt_landed.is_empty());
    }

    #[test]
    fn a_restored_controller_waits_for_its_chain_and_forms_with_its_items() {
        let (start, end) = ([0, 8, 0], [0, 8, 1]);
        let mut w = belt_states_world();
        w.block_loaded(0, start, BELT_START);
        let saved = |index| crate::belt::SavedSegment {
            controller: start,
            index,
            length: 2,
        };
        w.restore_belt_segment(0, start, saved(0));
        let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        w.read_belt_items(
            0,
            start,
            crate::belt::Inventory::from_saved(vec![item.clone()], false),
        );
        assert!(init_walk(&mut w).is_empty());
        assert!(w.dims[0].states.contains_key(&start));
        assert!(w.dims[0].belts.is_empty());
        w.block_loaded(0, end, BELT_END);
        w.restore_belt_segment(0, end, saved(1));
        assert!(init_walk(&mut w).is_empty());
        assert_eq!(w.dims[0].belts[&start].chain, [start, end]);
        assert_eq!(w.dims[0].belts[&start].items.items, [item]);
    }

    /// A belt of 40 from x = 8 over the columns 0 (8 segments), 1 (16) and 2 (16), and what each
    /// segment's block entity and the controller's inventory have saved.
    struct SavedBelt {
        records: Vec<([i32; 3], u32, Option<crate::belt::SavedSegment>)>,
        items: crate::belt::Inventory,
    }

    impl SavedBelt {
        fn new(slope: &str) -> Self {
            let mut w = Self::world(slope);
            let rise = i32::from(slope == "upward");
            let cells: Vec<([i32; 3], u32)> = (0..40)
                .map(|i| ([8 + i, 8 + i * rise, 0], [11, 12, 13][Self::part(i)]))
                .collect();
            for &(p, state) in &cells {
                w.block_changed(0, p, 0, state);
            }
            for cx in 0..3 {
                w.column_loaded(0, cx, 0);
            }
            assert!(init_walk(&mut w).is_empty());
            let c = cells[0].0;
            let items = (0..5)
                .map(|i| {
                    let mut item = crate::belt::Item::new("minecraft:iron_ingot", i + 1, 0, false);
                    item.position = 2.5 + 8.0 * f32::from(i);
                    item
                })
                .collect();
            w.dims[0].belts.get_mut(&c).unwrap().items =
                crate::belt::Inventory::from_saved(items, false);
            let mut belt = Self {
                records: cells.into_iter().map(|(p, s)| (p, s, None)).collect(),
                items: Default::default(),
            };
            belt.save(&w, &[0, 1, 2]);
            belt
        }

        fn part(i: i32) -> usize {
            match i {
                0 => 0,
                39 => 2,
                _ => 1,
            }
        }

        fn world(slope: &str) -> CreateWorld {
            let belt = |part| {
                (
                    "create:belt",
                    vec![("facing", "east"), ("slope", slope), ("part", part)],
                )
            };
            let names = [
                ("create:creative_motor", vec![("facing", "east")]),
                belt("start"),
                belt("middle"),
                belt("end"),
            ];
            CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ))
        }

        fn controller(&self) -> [i32; 3] {
            [8, 8, 0]
        }

        fn save(&mut self, w: &CreateWorld, columns: &[i32]) {
            for (p, _, saved) in &mut self.records {
                if columns.contains(&(p[0] >> 4)) {
                    *saved = w.saved_belt_segment(0, *p);
                }
            }
            if columns.contains(&0) {
                self.items = w.belt_to_save(0, self.controller()).unwrap_or_default();
            }
        }

        fn load(&self, w: &mut CreateWorld, cx: i32) {
            w.column_loaded(0, cx, 0);
            for &(p, state, saved) in self.records.iter().filter(|(p, ..)| p[0] >> 4 == cx) {
                w.block_loaded(0, p, state);
                if let Some(saved) = saved {
                    w.restore_belt_segment(0, p, saved);
                }
                if p == self.controller() {
                    w.read_belt_items(0, p, self.items.clone());
                }
            }
        }

        /// Versions up to 0.2.5 saved the segments of column 0 as a belt of their own, or with
        /// only the controller still naming one.
        fn damage(&mut self, short: bool) {
            for (_, _, saved) in &mut self.records[..8] {
                match saved {
                    Some(saved) if short => saved.length = 8,
                    Some(saved) if saved.index == 0 => {}
                    _ => *saved = None,
                }
            }
        }

        fn assert_whole(&self, w: &CreateWorld) {
            let c = self.controller();
            let d = &w.dims[0];
            assert_eq!(d.belts.len(), 1);
            assert_eq!(d.belts[&c].chain.len(), 40);
            assert_eq!(d.belts[&c].items.items, self.items.items);
            assert!(d.belt_drops.is_empty() && d.belt_saved.is_empty());
            assert!(d.belt_waiting.is_empty() && d.belt_stale.is_empty());
            for (index, (p, ..)) in (0..).zip(&self.records) {
                let saved = crate::belt::SavedSegment {
                    controller: c,
                    index,
                    length: 40,
                };
                assert_eq!(w.saved_belt_segment(0, *p), Some(saved));
                assert_eq!(d.settings[p].belt, Some(c));
            }
        }
    }

    const COLUMN_ORDERS: [[i32; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];

    #[test]
    fn a_belt_keeps_its_length_whichever_part_of_it_loads_first() {
        for slope in ["horizontal", "upward"] {
            for damage in [None, Some(false), Some(true)] {
                for order in COLUMN_ORDERS {
                    let mut belt = SavedBelt::new(slope);
                    if let Some(short) = damage {
                        belt.damage(short);
                    }
                    let mut w = SavedBelt::world(slope);
                    for (i, cx) in order.into_iter().enumerate() {
                        belt.load(&mut w, cx);
                        run_breaks(&mut w);
                        assert!(init_walk(&mut w).is_empty());
                        assert_eq!(w.dims[0].belts.len(), usize::from(i == 2));
                        assert!(w.dims[0].belt_drops.is_empty());
                        if i < 2 {
                            let before: Vec<_> = belt.records.iter().map(|r| r.2).collect();
                            belt.save(&w, &order[..=i]);
                            assert!(before.iter().eq(belt.records.iter().map(|r| &r.2)));
                        }
                    }
                    belt.assert_whole(&w);
                }
            }
        }
    }

    #[test]
    fn a_belts_records_are_written_once_and_only_where_the_block_entity_lacks_them() {
        let belt = SavedBelt::new("horizontal");
        let c = belt.controller();
        let mut w = SavedBelt::world("horizontal");
        for cx in 0..3 {
            belt.load(&mut w, cx);
        }
        let (fourth, state, record) = belt.records[3];
        for &(p, _, saved) in &belt.records {
            w.belt_record_read(0, p, saved.filter(|_| p != fourth));
        }
        assert_eq!(w.take_belt_records(0, c), [(fourth, record)]);
        assert_eq!(w.take_belt_records(0, c), []);
        // Data given to it by a command, and another block entity in its place.
        w.belt_record_read(0, fourth, None);
        assert_eq!(w.take_belt_records(0, c), [(fourth, record)]);
        w.block_changed(0, fourth, state, 0);
        run_breaks(&mut w);
        assert!(w.dims[0].belt_written.is_empty());
    }

    #[test]
    fn restoring_a_segment_walks_only_the_belts_it_can_join() {
        let mut w = SavedBelt::world("horizontal");
        let length = 24;
        for z in 0..100 {
            // What is restored last is what every one of the belts waits for.
            for x in (0..length).filter(|x| *x != 8) {
                let part = [BELT_START, BELT_MIDDLE][usize::from(x != 0)];
                w.block_loaded(0, [x, 8, z], if x == length - 1 { BELT_END } else { part });
                let saved = |index| crate::belt::SavedSegment {
                    controller: [0, 8, z],
                    index,
                    length,
                };
                w.restore_belt_segment(0, [x, 8, z], saved(x));
            }
        }
        let restored = 100 * (length as usize - 1);
        assert!(w.dims[0].belts.is_empty());
        assert!(
            w.dims[0].belt_walks <= 2 * restored,
            "{}",
            w.dims[0].belt_walks
        );
    }

    /// The segment at `x` with `part` (11 start, 12 middle, 13 end) comes with its column.
    fn comes(w: &mut CreateWorld, x: i32, part: u32, controller: i32, index: i32, length: i32) {
        w.block_loaded(0, [x, 8, 0], part);
        let saved = crate::belt::SavedSegment {
            controller: [controller, 8, 0],
            index,
            length,
        };
        w.restore_belt_segment(0, [x, 8, 0], saved);
    }

    #[test]
    fn a_belt_that_runs_through_anothers_segments_forms_in_any_order() {
        // The segments from x = 16 on still name a belt that starts there.
        fn load(w: &mut CreateWorld, x: i32) {
            match x {
                11 => comes(w, x, 11, 11, 0, 8),
                12..16 => comes(w, x, 12, 11, x - 11, 8),
                18 => comes(w, x, 13, 16, 2, 3),
                _ => comes(w, x, 12, 16, x - 16, 3),
            }
        }
        for shift in 0..8 {
            for back in [false, true] {
                let mut order: Vec<i32> = (11..19).collect();
                order.rotate_left(shift);
                if back {
                    order.reverse();
                }
                let mut w = SavedBelt::world("horizontal");
                for cx in 0..2 {
                    w.column_loaded(0, cx, 0);
                }
                for &x in &order {
                    load(&mut w, x);
                }
                let formed = &w.dims[0].belts[&[11, 8, 0]];
                assert_eq!(formed.chain.len(), 8, "{order:?}");
            }
        }
    }

    #[test]
    fn a_belt_whose_chain_became_whole_forms_with_the_next_segment_restored() {
        let formed = |w: &mut CreateWorld| {
            comes(w, 9, 12, 8, 1, 4);
            w.dims[0].belts.get(&[0, 8, 0]).map(|b| b.chain.len())
        };
        // Its last segment led on, and is an end now.
        let mut w = SavedBelt::world("horizontal");
        for (x, part) in [(0, 11), (1, 12), (2, 12)] {
            comes(&mut w, x, part, 0, x, 3);
        }
        assert_eq!(formed(&mut w), None);
        w.block_changed(0, [2, 8, 0], 12, 13);
        assert_eq!(formed(&mut w), Some(3));
        // What was let go of it comes back naming another, or none.
        let mut w = SavedBelt::world("horizontal");
        for cx in 0..2 {
            w.column_loaded(0, cx, 0);
        }
        for x in 14..18 {
            let part = [11, 12, 12, 13][x as usize - 14];
            comes(&mut w, x, part, 14, x - 14, 4);
        }
        w.column_unloaded(0, 1, 0);
        assert!(w.dims[0].belts.is_empty());
        w.column_loaded(0, 1, 0);
        w.block_loaded(0, [16, 8, 0], 12);
        comes(&mut w, 17, 13, 16, 1, 2);
        assert_eq!(w.dims[0].belts[&[14, 8, 0]].chain.len(), 4);
        // Its last segment names it with another length.
        let mut w = SavedBelt::world("horizontal");
        comes(&mut w, 0, 11, 0, 0, 3);
        comes(&mut w, 1, 12, 0, 1, 3);
        comes(&mut w, 2, 13, 0, 2, 5);
        assert!(w.dims[0].belts.is_empty());
        assert_eq!(formed(&mut w), Some(3));
    }

    #[test]
    fn a_belt_let_go_and_back_ten_times_keeps_its_length_and_items() {
        let mut belt = SavedBelt::new("horizontal");
        let mut w = SavedBelt::world("horizontal");
        for cx in 0..3 {
            belt.load(&mut w, cx);
        }
        for round in 0..10 {
            let order = COLUMN_ORDERS[round % 6];
            for leaving in 1..=3 {
                for &cx in &order[..leaving] {
                    belt.save(&w, &[cx]);
                    w.column_unloaded(0, cx, 0);
                    assert!(init_walk(&mut w).is_empty());
                    // What stays still knows its belt, should it be saved now.
                    for (p, _, saved) in &belt.records {
                        if w.dims[0].is_loaded(*p) {
                            assert_eq!(w.saved_belt_segment(0, *p), *saved, "{p:?}");
                        }
                    }
                }
                for &cx in order[..leaving].iter().rev() {
                    belt.load(&mut w, cx);
                    run_breaks(&mut w);
                    assert!(init_walk(&mut w).is_empty());
                }
                belt.assert_whole(&w);
            }
        }
    }

    /// Breaks what is queued as the host does, pulleys leaving air here.
    fn run_breaks(w: &mut CreateWorld) {
        let states = w.dims[0].states.clone();
        let loaded: Vec<bool> = (0..3)
            .map(|cx| w.dims[0].kinetics.is_column_loaded(cx, 0))
            .collect();
        w.cut_belts_came(0, |p| {
            let there = loaded.get((p[0] >> 4) as usize) == Some(&true);
            there.then(|| states.get(&p).copied().unwrap_or(0))
        });
        crate::belt::break_cascade(&mut BeltBreakGround(
            w,
            |w: &mut CreateWorld, b: BeltBreak| {
                let old = w.dims[0].states[&b.pos];
                w.block_changed(0, b.pos, old, 0);
            },
        ));
        w.settle_belt_copies(0);
    }

    /// A structure or `/clone` writes a belt cell by cell over another: `BeltBlock.onRemove` has
    /// taken the whole old one away at its first cell, so none of the new one goes with it.
    #[test]
    fn a_belt_placed_over_another_stands_and_the_other_goes() {
        let parts = [BELT_START, BELT_MIDDLE, BELT_MIDDLE, BELT_END];
        for by in -4..=4 {
            for backwards in [false, true] {
                // `/clone move` clears all it takes first.
                for first in [false, true] {
                    let mut w = belt_states_world();
                    for (z, part) in (4..).zip(parts) {
                        w.block_changed(0, [0, 8, z], 0, part);
                    }
                    transport_walk(&mut w);
                    if first {
                        for (z, part) in (4..).zip(parts) {
                            w.block_changed(0, [0, 8, z], part, 0);
                        }
                    }
                    let mut new: Vec<_> = (4 + by..).zip(parts).collect();
                    if backwards {
                        new.reverse();
                    }
                    for (z, part) in &new {
                        let pos = [0, 8, *z];
                        if let Some(&old) = w.dims[0].states.get(&pos) {
                            w.block_changed(0, pos, old, 0);
                        }
                        w.block_changed(0, pos, 0, *part);
                        assert!(!w.belt_breaking(0, pos), "{by} {backwards} {first}");
                    }
                    run_breaks(&mut w);
                    if by.abs() == 4 && !first {
                        // Beside it, not over it.
                        new.extend((4..).zip(parts));
                    }
                    new.sort_unstable();
                    let mut left: Vec<_> =
                        w.dims[0].states.iter().map(|(p, s)| (p[2], *s)).collect();
                    left.sort_unstable();
                    assert_eq!(left, new, "{by} {backwards} {first}");
                }
            }
        }
    }

    fn cut(w: &mut CreateWorld, x: i32) {
        let old = w.dims[0].states[&[x, 8, 0]];
        w.block_changed(0, [x, 8, 0], old, 0);
        run_breaks(w);
    }

    /// Column `cx` leaves with what it holds, as the game saved it.
    fn leave(
        w: &mut CreateWorld,
        belt: &mut SavedBelt,
        cuts: &mut HashMap<i32, Vec<BeltCut>>,
        cx: i32,
    ) {
        belt.save(w, &[cx]);
        let d = &w.dims[0];
        belt.records
            .retain(|(p, ..)| p[0] >> 4 != cx || d.states.contains_key(p));
        cuts.insert(cx, w.belt_cuts(0, [cx, 0]).collect());
        w.column_unloaded(0, cx, 0);
    }

    fn come(w: &mut CreateWorld, belt: &SavedBelt, cuts: &mut HashMap<i32, Vec<BeltCut>>, cx: i32) {
        w.load_belt_cuts(0, cuts.remove(&cx).unwrap_or_default().into_iter());
        belt.load(w, cx);
        run_breaks(w);
        assert!(init_walk(w).is_empty());
    }

    #[test]
    fn a_belt_cut_while_the_rest_is_away_breaks_whole_once_that_comes() {
        // Which columns are there, where it is cut, and the order the columns come in after.
        for (there, at) in [
            (vec![0], 8),
            (vec![0], 11),
            (vec![0], 15),
            (vec![1], 16),
            (vec![1], 20),
            (vec![2], 45),
            (vec![2], 47),
            (vec![0, 1], 20),
            (vec![1, 2], 33),
            (vec![0, 2], 8),
            (vec![0, 2], 47),
        ] {
            for order in COLUMN_ORDERS {
                for reopened in [false, true] {
                    let mut belt = SavedBelt::new("horizontal");
                    let count = belt.items.items.len();
                    let mut w = SavedBelt::world("horizontal");
                    let mut cuts = HashMap::new();
                    for &cx in &there {
                        belt.load(&mut w, cx);
                    }
                    assert!(init_walk(&mut w).is_empty());
                    cut(&mut w, at);
                    let mut dropped = std::mem::take(&mut w.dims[0].belt_drops);
                    if reopened {
                        for &cx in &there {
                            leave(&mut w, &mut belt, &mut cuts, cx);
                        }
                        w = SavedBelt::world("horizontal");
                    } else {
                        belt.records.retain(|(p, ..)| !there.contains(&(p[0] >> 4)));
                    }
                    for cx in order {
                        if reopened || !there.contains(&cx) {
                            come(&mut w, &belt, &mut cuts, cx);
                            dropped.append(&mut w.dims[0].belt_drops);
                        }
                    }
                    let d = &w.dims[0];
                    let case = format!("{there:?} cut at {at}, {order:?}, {reopened}");
                    assert!(d.states.is_empty(), "{case}: {:?}", d.states.keys());
                    assert!(d.belts.is_empty() && d.belt_saved.is_empty(), "{case}");
                    assert!(d.belt_cuts.is_empty() && d.belt_stale.is_empty(), "{case}");
                    assert_eq!(dropped.len(), count, "{case}");
                }
            }
        }
    }

    #[test]
    fn a_new_belt_up_to_the_cut_stands_when_the_old_rest_breaks() {
        let mut belt = SavedBelt::new("horizontal");
        let mut w = SavedBelt::world("horizontal");
        belt.load(&mut w, 0);
        cut(&mut w, 11);
        belt.records.retain(|(p, ..)| p[0] >= 16);
        for (x, state) in [(13, 11), (14, 12), (15, 13)] {
            w.block_changed(0, [x, 8, 0], 0, state);
        }
        assert!(init_walk(&mut w).is_empty());
        for cx in [1, 2] {
            belt.load(&mut w, cx);
            run_breaks(&mut w);
            assert!(init_walk(&mut w).is_empty());
        }
        let d = &w.dims[0];
        assert_eq!(d.states.len(), 3);
        assert_eq!(d.belts[&[13, 8, 0]].chain.len(), 3);
    }

    #[test]
    fn a_belt_built_over_an_old_cut_stands() {
        for order in COLUMN_ORDERS {
            let belt = SavedBelt::new("horizontal");
            let mut w = SavedBelt::world("horizontal");
            for cx in order {
                // Kept with the column of the cell that broke.
                if cx == 0 {
                    w.load_belt_cuts(0, [([15, 8, 0], [16, 8, 0])].into_iter());
                }
                belt.load(&mut w, cx);
                run_breaks(&mut w);
                assert!(init_walk(&mut w).is_empty());
            }
            belt.assert_whole(&w);
            assert!(w.dims[0].belt_cuts.is_empty());
        }
    }

    #[test]
    fn a_rest_left_by_an_older_version_breaks_once_all_of_it_is_there() {
        for order in COLUMN_ORDERS {
            let mut belt = SavedBelt::new("horizontal");
            belt.records.drain(..8);
            let mut w = SavedBelt::world("horizontal");
            for (i, cx) in order.into_iter().enumerate() {
                belt.load(&mut w, cx);
                run_breaks(&mut w);
                assert!(init_walk(&mut w).is_empty());
                let left = w.dims[0].states.len();
                let came = belt.records.iter();
                let came = came.filter(|(p, ..)| order[..=i].contains(&(p[0] >> 4)));
                assert_eq!(left, if i == 2 { 0 } else { came.count() }, "{order:?}");
            }
        }
    }

    #[test]
    fn a_part_whose_start_the_level_still_has_stands() {
        let belt = SavedBelt::new("horizontal");
        let mut w = SavedBelt::world("horizontal");
        for cx in 0..3 {
            w.column_loaded(0, cx, 0);
        }
        belt.load(&mut w, 1);
        belt.load(&mut w, 2);
        // The level has the first column, whose block entities are not read yet.
        w.cut_belts_came(0, |p| Some(if p[0] < 16 { 12 } else { 0 }));
        assert!(w.dims[0].belt_breaks.is_empty());
        belt.load(&mut w, 0);
        run_breaks(&mut w);
        assert!(init_walk(&mut w).is_empty());
        belt.assert_whole(&w);
    }

    #[test]
    fn segments_without_a_belt_wait_for_the_column_before_them() {
        let mut belt = SavedBelt::new("horizontal");
        for (p, _, saved) in &mut belt.records {
            if p[0] >> 4 == 1 {
                *saved = None;
            }
        }
        let mut w = SavedBelt::world("horizontal");
        for cx in [1, 2, 0] {
            belt.load(&mut w, cx);
            assert!(init_walk(&mut w).is_empty());
        }
        belt.assert_whole(&w);
    }

    #[test]
    fn a_belt_saved_short_does_not_take_in_the_segments_of_another() {
        let other = [30, 8, 5];
        for (controller, index) in [(Some(other), 8), (None, 9)] {
            let mut belt = SavedBelt::new("horizontal");
            belt.damage(true);
            let c = belt.controller();
            belt.records[8].2 = Some(crate::belt::SavedSegment {
                controller: controller.unwrap_or(c),
                index,
                length: 40,
            });
            let mut w = SavedBelt::world("horizontal");
            for cx in [0, 1] {
                belt.load(&mut w, cx);
                assert!(init_walk(&mut w).is_empty());
            }
            assert_eq!(w.dims[0].belts[&c].chain.len(), 8);
        }
    }

    #[test]
    fn a_belt_saved_short_with_nothing_after_it_forms_as_it_was_read() {
        let mut belt = SavedBelt::new("horizontal");
        belt.damage(true);
        let mut w = SavedBelt::world("horizontal");
        belt.load(&mut w, 0);
        assert!(init_walk(&mut w).is_empty());
        assert!(w.dims[0].belts.is_empty());
        w.column_loaded(0, 1, 0);
        assert!(init_walk(&mut w).is_empty());
        assert_eq!(w.dims[0].belts[&belt.controller()].chain.len(), 8);
        assert!(w.dims[0].belt_waiting.is_empty());
    }

    #[test]
    fn a_taken_belt_formed_again_before_its_cells_leave_leaves_with_them() {
        let (start, end) = ([0, 8, 0], [0, 8, 1]);
        let mut w = belt_states_world();
        w.block_changed(0, start, 0, BELT_START);
        w.block_changed(0, end, 0, BELT_END);
        transport_walk(&mut w);
        w.remove_belt_quietly(0, start);
        w.take_belt(0, start).unwrap();
        w.remove_belt_quietly(0, end);
        transport_walk(&mut w);
        w.block_changed(0, start, BELT_START, 0);
        w.block_changed(0, end, BELT_END, 0);
        let d = &w.dims[0];
        assert!(d.belts.is_empty() && d.belt_of.is_empty());
        assert!(d.belt_breaks.is_empty() && d.belt_drops.is_empty());
    }

    #[test]
    fn a_track_state_has_a_block_entity_only_with_turn() {
        let table = StateTable::new(
            10,
            [
                ("create:track", vec![("turn", "false")]),
                ("create:track", vec![("turn", "true")]),
            ]
            .iter()
            .map(|(name, props)| (*name, props.iter().copied())),
        );
        assert!(!table.has_block_entity(10));
        assert!(table.has_block_entity(11));
    }

    #[test]
    fn registrations_include_only_create_block_entities() {
        let names = [
            ("create:depot", vec![]),
            ("create:depot", vec![("waterlogged", "true")]),
            ("create:shaft", vec![("axis", "x")]),
            ("create:andesite_casing", vec![]),
            ("create:redstone_contact", vec![]),
            ("create:steam_whistle_extension", vec![]),
            ("create:clipboard", vec![]),
            ("create:track", vec![("turn", "false")]),
            ("create:track", vec![("turn", "true")]),
            ("create:train_door", vec![("half", "upper")]),
            ("create:train_door", vec![("half", "lower")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names
                .iter()
                .map(|(name, props)| (*name, props.iter().copied())),
        ));
        for (i, _) in names.iter().enumerate() {
            let state = 10 + i as u32;
            let pos = [i as i32, 0, 0];
            w.block_loaded(0, pos, state);
            assert_eq!(
                w.dims[0].block_entities.registration_order(pos).is_some(),
                matches!(state, 10 | 11 | 12 | 16 | 18 | 20)
            );
        }
        let a = [0, 0, 0];
        let original = w.dims[0].block_entities.registration_order(a);
        w.block_changed(0, a, 10, 11);
        assert_eq!(w.dims[0].block_entities.registration_order(a), original);
        w.block_changed(0, a, 11, 12);
        assert!(w.dims[0].block_entities.registration_order(a) > original);
        w.block_changed(0, [6, 0, 0], 16, 13);
        assert_eq!(w.dims[0].block_entities.registration_order([6, 0, 0]), None);
    }

    #[test]
    fn a_straight_track_placed_looks_for_a_portal_beside_it() {
        let names = [
            ("create:track", vec![("shape", "xo")]),
            ("create:track", vec![("shape", "zo")]),
            ("create:track", vec![("shape", "te")]),
            ("create:track", vec![("shape", "pd")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        for (state, due) in [(10, true), (11, true), (12, false), (13, false)] {
            let pos = [state as i32, 0, 0];
            w.block_changed(0, pos, 0, state);
            assert_eq!(w.dims[0].portal_checks.contains(&pos), due, "{state}");
        }
        // Set to what it already is, it is not placed again.
        w.dims[0].portal_checks.clear();
        w.block_changed(0, [10, 0, 0], 10, 10);
        assert!(w.dims[0].portal_checks.is_empty());
        // A portal end laid over it by the glue is not looked at.
        w.block_changed(0, [10, 0, 0], 10, 12);
        assert!(w.dims[0].portal_checks.is_empty());
    }

    /// A command's change of `pos` to air: `/setblock` and `/fill`, or `/clone move` (`moved`).
    fn cleared(w: &mut CreateWorld, pos: [i32; 3], old: u32, moved: bool) {
        if moved {
            w.moved_away(0, pos);
        }
        w.clear_content(0, pos, !moved);
        w.copy_gone(0, pos);
        w.block_changed(0, pos, old, 0);
    }

    /// Commands of one tick, on a belt at z 0 to 2 or a curve's two ends at 0 and 1.
    enum Command {
        /// `/setblock`, or `/fill … strict`, which suppresses drops.
        Air(&'static [usize], bool),
        /// `/clone … move` of these parts by so far.
        Move(&'static [usize], i32),
        /// What was moved so far goes, with drops.
        Break(&'static [usize], i32),
        /// A structure's write, with data saved so far below.
        Structure(&'static [usize], i32),
    }
    use Command::*;

    fn run(
        w: &mut CreateWorld,
        commands: &[Command],
        at: &[[i32; 3]],
        states: &[u32],
        data: usize,
    ) {
        let there = |i: usize, by: i32| [at[i][0], at[i][1] + by, at[i][2]];
        // A belt's copy is another belt, of no matter here.
        let tracks = w.table.belt_segment(states[0]).is_none();
        for command in commands {
            match command {
                Air(parts, strict) => {
                    for &i in *parts {
                        cleared(w, at[i], states[i], *strict);
                    }
                }
                Move(parts, by) => {
                    for &i in *parts {
                        cleared(w, at[i], states[i], true);
                    }
                    for &i in *parts {
                        if tracks {
                            w.block_changed(0, there(i, *by), 0, states[i]);
                        }
                        if i < data {
                            w.copy_came(0, there(i, *by), at[i]);
                        }
                    }
                }
                Break(parts, by) => {
                    for &i in *parts {
                        w.copy_gone(0, there(i, *by));
                        if tracks {
                            w.block_changed(0, there(i, *by), states[i], 0);
                        }
                    }
                }
                Structure(parts, by) => {
                    for &i in *parts {
                        w.structure_clears(0, at[i]);
                        w.copy_gone(0, at[i]);
                        w.block_changed(0, at[i], states[i], 0);
                        if tracks {
                            w.block_changed(0, at[i], 0, states[i]);
                        }
                        if i < data {
                            w.copy_came(0, there(i, *by), at[i]);
                        }
                    }
                }
            }
        }
        w.settle_moves();
        assert!(w.copies.is_empty() && w.copied.is_empty() && w.dims[0].moved_away.is_empty());
    }

    #[test]
    fn a_command_takes_a_belt_s_items_only_with_its_controller() {
        let at = [0, 1, 2].map(|z| [0, 8, z]);
        let parts = [BELT_START, BELT_MIDDLE, BELT_END];
        let cases: &[(&[Command], usize)] = &[
            (&[Air(&[1], false)], 1),
            (&[Air(&[2], false)], 1),
            (&[Air(&[1, 2], false)], 1),
            (&[Air(&[0], false)], 0),
            (&[Air(&[0, 1, 2], false)], 0),
            (&[Air(&[2, 1, 0], true)], 1),
            // #1440: a structure breaks it, whichever part goes first.
            (&[Structure(&[2, 1, 0], 0)], 1),
            (&[Structure(&[0, 1, 2], 0)], 1),
            (&[Structure(&[1, 0, 2], 0)], 1),
            (&[Structure(&[0], 0)], 1),
            (&[Structure(&[0, 1, 2], 2)], 1),
            (&[Move(&[1], 3)], 1),
            (&[Move(&[2, 1], 3)], 1),
            (&[Move(&[0, 1], 3)], 0),
            (&[Move(&[0, 1, 2], 3)], 0),
            (&[Move(&[2, 1, 0], 3)], 0),
            // Several in one tick.
            (&[Air(&[1], false), Move(&[0], 3)], 0),
            (&[Move(&[2], 3), Move(&[0, 1], 3)], 0),
            (&[Move(&[0, 1], 3), Move(&[2], 3)], 0),
            (&[Air(&[2], true), Air(&[0], true)], 1),
            (&[Move(&[0, 1, 2], 3), Break(&[0, 1, 2], 3)], 1),
            (&[Move(&[2, 1, 0], 3), Break(&[0, 1, 2], 3)], 1),
        ];
        for (n, (commands, dropped)) in cases.iter().enumerate() {
            let mut w = belt_states_world();
            for (pos, part) in at.iter().zip(parts) {
                w.block_changed(0, *pos, 0, part);
            }
            transport_walk(&mut w);
            let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
            w.dims[0]
                .belts
                .get_mut(&at[0])
                .unwrap()
                .items
                .items
                .push(item);
            run(&mut w, commands, &at, &parts, 1);
            let drops = &w.dims[0].belt_drops;
            assert_eq!(drops.len(), *dropped, "case {n}");
            assert!(drops.iter().all(|d| d.0 == at[0] && d.3.count == 3));
        }
    }

    /// #1440: the controller of a belt that is not whole keeps the items for it.
    #[test]
    fn a_structure_over_a_half_loaded_belt_drops_its_items() {
        for parts in [&[0, 1][..], &[1, 0]] {
            let mut w = belt_states_world();
            let at = [[0, 8, 0], [0, 8, 1]];
            let states = [BELT_START, BELT_MIDDLE];
            for i in 0..2 {
                w.block_changed(0, at[i], 0, states[i]);
            }
            let mut items = crate::belt::Inventory::default();
            items
                .items
                .push(crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false));
            w.dims[0].belt_saved.insert(
                at[0],
                StagedBelt {
                    items,
                    length: Some(3),
                    passengers: Default::default(),
                },
            );
            for &i in parts {
                w.structure_clears(0, at[i]);
                w.block_changed(0, at[i], states[i], 0);
            }
            w.settle_moves();
            assert_eq!(w.dims[0].belt_drops.len(), 1);
        }
    }

    /// #1376: also for a block that isn't Create's.
    #[test]
    fn a_change_under_a_landed_hose_reaches_it() {
        let mut w = belt_states_world();
        let hose = crate::hose::Hose {
            offset: 3.67,
            landed: true,
            ..Default::default()
        };
        w.dims[0].plumbing.hoses.insert([3, 10, 0], hose);
        w.fluid_neighbour_changed(0, [3, 6, 0]);
        assert_eq!(w.dims[0].plumbing.hose_busy, [[3, 10, 0]]);
    }

    #[test]
    fn a_belt_moved_there_and_back_in_one_tick_drops_nothing() {
        let mut w = belt_states_world();
        let [here, there] = [[0, 8, 0], [0, 11, 0]];
        for (z, part) in (0..).zip([BELT_START, BELT_MIDDLE, BELT_END]) {
            w.block_changed(0, [0, 8, z], 0, part);
        }
        transport_walk(&mut w);
        let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        w.dims[0]
            .belts
            .get_mut(&here)
            .unwrap()
            .items
            .items
            .push(item);
        cleared(&mut w, [0, 8, 2], BELT_END, true);
        cleared(&mut w, here, BELT_START, true);
        w.copy_came(0, there, here);
        w.copy_gone(0, there);
        w.copy_came(0, here, here);
        w.settle_moves();
        assert!(w.dims[0].belt_drops.is_empty());
    }

    #[test]
    fn a_belt_moved_to_the_same_place_of_another_level_drops_nothing() {
        let mut w = belt_states_world();
        let here = [0, 8, 0];
        for (z, part) in (0..).zip([BELT_START, BELT_MIDDLE, BELT_END]) {
            w.block_changed(0, [0, 8, z], 0, part);
        }
        transport_walk(&mut w);
        let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        w.dims[0]
            .belts
            .get_mut(&here)
            .unwrap()
            .items
            .items
            .push(item);
        cleared(&mut w, [0, 8, 2], BELT_END, true);
        cleared(&mut w, here, BELT_START, true);
        w.copy_came(1, here, here);
        w.settle_moves();
        assert!(w.dims[0].belt_drops.is_empty());
    }

    #[test]
    fn a_command_drops_a_curve_unless_both_ends_move_alike() {
        let at = [[0, 64, 0], [20, 64, 8]];
        let cases: &[(&[Command], usize)] = &[
            (&[Air(&[0], false)], 1),
            (&[Air(&[1], false)], 1),
            (&[Air(&[0, 1], false)], 1),
            (&[Air(&[0, 1], true)], 1),
            (&[Structure(&[0, 1], 0)], 1),
            (&[Structure(&[0, 1], 3)], 1),
            (&[Move(&[0], 3)], 1),
            (&[Move(&[1], 3)], 1),
            (&[Move(&[0, 1], 3)], 0),
            (&[Move(&[1, 0], 3)], 0),
            // Several in one tick.
            (&[Move(&[0], 3), Move(&[1], 3)], 0),
            (&[Move(&[1], 3), Move(&[0], 3)], 0),
            (&[Move(&[0], 3), Move(&[1], 4)], 1),
            (&[Air(&[0], false), Move(&[1], 3)], 1),
            (&[Move(&[0, 1], 3), Break(&[0, 1], 3)], 1),
            (&[Move(&[0, 1], 3), Break(&[1], 3)], 1),
            (&[Move(&[0, 1], 3), Break(&[0], 3)], 1),
        ];
        for (n, (commands, dropped)) in cases.iter().enumerate() {
            let props = [("shape", "zo"), ("turn", "true")];
            let table = StateTable::new(10, std::iter::once(("create:track", props.into_iter())));
            let mut w = CreateWorld::new(table);
            for pos in at {
                w.block_changed(0, pos, 0, 10);
            }
            w.dims[0].track_curves.add(crate::track_curves::Saved {
                from: at[0],
                to: at[1],
                starts: [[0.5, 64.0, 1.0], [20.0, 64.0, 8.5]],
                axes: [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
                normals: [[0.0, 1.0, 0.0]; 2],
                girder: false,
                material: crate::track::STOCK_MATERIAL.to_owned(),
            });
            w.dims[0].unsaved.clear();
            // Only its first end's data has it.
            run(&mut w, commands, &at, &[10, 10], 1);
            let d = &w.dims[0];
            assert_eq!(d.track_curves.dropped.len(), *dropped, "case {n}");
            for [x, _, z] in at {
                let column = (x >> 4, z >> 4);
                assert!(d.unsaved.contains(&column), "case {n}: both ends change");
            }
        }
    }

    /// #1330: `TrackBlock.onRemove`.
    #[test]
    fn a_plain_track_over_an_end_takes_its_curves_without_drops() {
        let at = [[0, 64, 0], [20, 64, 8]];
        const TURN: u32 = 10;
        const PLAIN: u32 = 11;
        const PORTAL: u32 = 12;
        const WET: u32 = 13;
        let states = [
            [("shape", "zo"), ("turn", "true"), ("waterlogged", "false")],
            [("shape", "zo"), ("turn", "false"), ("waterlogged", "false")],
            [("shape", "tn"), ("turn", "false"), ("waterlogged", "false")],
            [("shape", "zo"), ("turn", "true"), ("waterlogged", "true")],
        ];
        for (new, end, goes) in [
            (PLAIN, 0, true),
            (PLAIN, 1, true),
            (PORTAL, 0, false),
            (WET, 1, false),
        ] {
            let states = states.map(|props| ("create:track", props.into_iter()));
            let mut w = CreateWorld::new(StateTable::new(TURN, states.into_iter()));
            for pos in at {
                w.block_changed(0, pos, 0, TURN);
            }
            let curve = crate::track_curves::Saved {
                from: at[0],
                to: at[1],
                starts: [[0.5, 64.0, 1.0], [20.0, 64.0, 8.5]],
                axes: [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
                normals: [[0.0, 1.0, 0.0]; 2],
                girder: false,
                material: crate::track::STOCK_MATERIAL.to_owned(),
            };
            w.dims[0].track_curves.add(curve.clone());
            w.dims[0].unsaved.clear();
            w.block_changed(0, at[end], TURN, new);
            let d = &w.dims[0];
            let case = format!("{new} over end {end}");
            assert_eq!(d.track_curves.connected(at[0], at[1]), !goes, "{case}");
            assert!(d.track_curves.dropped.is_empty(), "{case}");
            let taken: &[_] = if goes {
                std::slice::from_ref(&curve)
            } else {
                &[]
            };
            assert_eq!(d.track_curves.taken, taken, "{case}");
            assert_eq!(d.unsaved.len(), if goes { 2 } else { 0 }, "{case}");
            if goes {
                // The other end is made plain by the port itself, and a curve laid after stays.
                w.dims[0].track_curves.taken.clear();
                w.block_changed(0, at[1 - end], TURN, PLAIN);
                assert!(w.dims[0].track_curves.taken.is_empty(), "{case}");
                for pos in at {
                    w.block_changed(0, pos, PLAIN, TURN);
                }
                w.dims[0].track_curves.add(curve);
                assert!(w.dims[0].track_curves.connected(at[1], at[0]), "{case}");
            }
        }
    }

    #[test]
    fn cancel_belt_quiet_restores_normal_belt_removal_cleanup() {
        let mut w = belt_states_world();
        let (start, end) = ([0, 8, 0], [0, 8, 1]);
        w.block_changed(0, start, 0, BELT_START);
        w.block_changed(0, end, 0, BELT_END);
        transport_walk(&mut w);
        let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        w.dims[0].belts.get_mut(&start).unwrap().items =
            crate::belt::Inventory::from_saved(vec![item.clone()], false);

        w.remove_belt_quietly(0, start);
        w.remove_belt_quietly(0, end);
        w.cancel_belt_quiet(0, start);
        w.block_changed(0, start, BELT_START, 0);

        let [drop] = w.dims[0].belt_drops.as_slice() else {
            panic!("normal removal should drop the belt inventory");
        };
        assert_eq!(drop.3, item);
        assert_eq!(w.dims[0].belt_breaks, [end]);
    }

    const SPLIT_CONTROLLER: [i32; 3] = [15, 8, 0];
    const SPLIT_END: [i32; 3] = [16, 8, 0];

    /// An empty world whose states are the east-facing belt parts of `split_belt_world`.
    fn split_belt_table_world() -> CreateWorld {
        let belt = |part| {
            (
                "create:belt",
                vec![("facing", "east"), ("slope", "horizontal"), ("part", part)],
            )
        };
        let names = [belt("start"), belt("end")];
        CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    const SPLIT_SAVED_CONTROLLER: crate::belt::SavedSegment = crate::belt::SavedSegment {
        controller: SPLIT_CONTROLLER,
        index: 0,
        length: 2,
    };
    const SPLIT_SAVED_END: crate::belt::SavedSegment = crate::belt::SavedSegment {
        controller: SPLIT_CONTROLLER,
        index: 1,
        length: 2,
    };

    fn split_saved_item() -> crate::belt::Item {
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        item.position = 1.5;
        item
    }

    #[test]
    fn restoring_a_controller_before_its_member_column_keeps_the_inventory_staged() {
        for restore_member in [true, false] {
            let mut w = split_belt_table_world();
            let item = split_saved_item();
            w.block_loaded(0, SPLIT_CONTROLLER, 10);
            w.read_belt_items(
                0,
                SPLIT_CONTROLLER,
                crate::belt::Inventory::from_saved(vec![item.clone()], false),
            );
            w.restore_belt_segment(0, SPLIT_CONTROLLER, SPLIT_SAVED_CONTROLLER);
            for _ in 0..3 {
                transport_walk(&mut w);
            }
            let d = &w.dims[0];
            assert!(d.belts.is_empty());
            assert!(d.belt_of.is_empty());
            assert!(d.belt_drops.is_empty());
            assert_eq!(
                d.belt_saved[&SPLIT_CONTROLLER].items.items.as_slice(),
                std::slice::from_ref(&item)
            );
            assert_eq!(w.column_belts(0, 0, 0).len(), 1);

            w.block_loaded(0, SPLIT_END, 11);
            if restore_member {
                w.restore_belt_segment(0, SPLIT_END, SPLIT_SAVED_END);
            }
            transport_walk(&mut w);
            let d = &w.dims[0];
            let belt = &d.belts[&SPLIT_CONTROLLER];
            assert_eq!(belt.chain, [SPLIT_CONTROLLER, SPLIT_END]);
            assert_eq!(belt.items.items, [item]);
            assert!(d.belt_saved.is_empty());
            assert!(d.belt_drops.is_empty());
            assert_eq!(d.belt_of[&SPLIT_END], SPLIT_CONTROLLER);
            assert_eq!(d.belt_of[&SPLIT_CONTROLLER], SPLIT_CONTROLLER);
        }
    }

    #[test]
    fn restoring_a_member_column_first_forms_the_belt_with_the_controller() {
        let mut w = split_belt_table_world();
        let item = split_saved_item();
        w.block_loaded(0, SPLIT_END, 11);
        w.restore_belt_segment(0, SPLIT_END, SPLIT_SAVED_END);
        assert!(w.dims[0].belts.is_empty());
        w.block_loaded(0, SPLIT_CONTROLLER, 10);
        w.restore_belt_segment(0, SPLIT_CONTROLLER, SPLIT_SAVED_CONTROLLER);
        w.read_belt_items(
            0,
            SPLIT_CONTROLLER,
            crate::belt::Inventory::from_saved(vec![item.clone()], false),
        );
        let d = &w.dims[0];
        let belt = &d.belts[&SPLIT_CONTROLLER];
        assert_eq!(belt.chain, [SPLIT_CONTROLLER, SPLIT_END]);
        assert_eq!(belt.items.items, [item]);
        assert!(d.belt_saved.is_empty());
    }

    #[test]
    fn restoring_a_whole_belt_forms_it_with_its_staged_inventory() {
        let mut w = split_belt_table_world();
        let item = split_saved_item();
        w.load_belt_items(
            0,
            std::iter::once((
                SPLIT_CONTROLLER,
                crate::belt::Inventory::from_saved(vec![item.clone()], false),
            )),
        );
        w.block_loaded(0, SPLIT_CONTROLLER, 10);
        w.block_loaded(0, SPLIT_END, 11);
        w.restore_belt_segment(0, SPLIT_CONTROLLER, SPLIT_SAVED_CONTROLLER);
        let d = &w.dims[0];
        assert_eq!(d.belts[&SPLIT_CONTROLLER].items.items, [item]);
        assert!(d.belt_saved.is_empty());
    }

    /// A stopped two-segment belt facing east across columns 0 and 1 (states 10 start,
    /// 11 end), holding one item on the end segment.
    fn split_belt_world() -> (CreateWorld, crate::belt::Item) {
        let mut w = split_belt_table_world();
        w.block_changed(0, SPLIT_CONTROLLER, 0, 10);
        w.block_changed(0, SPLIT_END, 0, 11);
        transport_walk(&mut w);
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        item.position = 1.5;
        w.dims[0].belts.get_mut(&SPLIT_CONTROLLER).unwrap().items =
            crate::belt::Inventory::from_saved(vec![item.clone()], false);
        (w, item)
    }

    fn quiet_split_belt() -> (CreateWorld, crate::belt::Inventory) {
        let (mut w, _) = split_belt_world();
        w.dims[0].belt_changes.clear();
        w.take_belt_saved_changes(0);
        let before = w.dims[0].belts[&SPLIT_CONTROLLER].items.clone();
        (w, before)
    }

    fn put_from_above(segment: i32, count: u8) -> crate::belt::Item {
        let mut i = crate::belt::Item::new("minecraft:gold_ingot", count, 0, false);
        i.inserted_at = segment;
        i.inserted_from = Some(crate::kinetics::Dir::Up);
        i.position = segment as f32 + 0.5 + 1.0 / 16.0;
        i
    }

    fn saved_counts(w: &CreateWorld) -> Vec<(String, u8)> {
        let mut out: Vec<_> = w.column_belts(0, 0, 0)[0]
            .1
            .items
            .iter()
            .map(|i| (i.item.to_string(), i.count))
            .collect();
        out.sort();
        out
    }

    const EAST: crate::kinetics::Dir = crate::kinetics::Dir::East;

    #[test]
    fn a_belt_write_in_an_aborted_transaction_is_put_back_and_told_to_no_one() {
        let (mut w, before) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        assert_eq!(
            w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 2),
            Some(("minecraft:iron_ingot".to_owned(), 2))
        );
        assert!(w.belt_tx_insert(0, SPLIT_CONTROLLER, 0, EAST, put_from_above(0, 5)));
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());

        w.tx_revert(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert_eq!(w.dims[0].belts[&SPLIT_CONTROLLER].items, before);
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn a_save_inside_a_belt_transaction_writes_what_was_committed() {
        let (mut w, _) = quiet_split_belt();
        let committed = saved_counts(&w);
        assert_eq!(committed, [("minecraft:iron_ingot".to_owned(), 3)]);
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 3);
        assert!(w.belt_tx_insert(0, SPLIT_CONTROLLER, 0, EAST, put_from_above(0, 5)));
        assert_eq!(saved_counts(&w), committed);

        w.tx_commit(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert_eq!(
            saved_counts(&w),
            [("minecraft:gold_ingot".to_owned(), 5)],
            "after the commit a save writes the new items"
        );
        assert_eq!(w.dims[0].belt_changes, [SPLIT_CONTROLLER]);
        assert_eq!(w.take_belt_saved_changes(0), [SPLIT_CONTROLLER].into());
    }

    /// The stacks on the belt `c` and waiting to go on, by item and count.
    fn on_belt(w: &CreateWorld, c: [i32; 3]) -> Vec<(String, u8)> {
        let mut out: Vec<_> = w.dims[0].belts[&c]
            .items
            .transported()
            .items
            .into_iter()
            .map(|i| (i.item.to_string(), i.count))
            .collect();
        out.sort();
        out
    }

    /// While a belt's turn runs (its items taken out of the world) and a machine over it is
    /// asked, an insert onto it checks against the turn's stacks, as Java's `canInsertAt` reads
    /// the live inventory, and waits to go on until the turn ends; nothing put on is lost.
    #[test]
    fn an_insert_during_a_belts_turn_checks_its_stacks_and_waits_for_its_end() {
        let (mut w, _) = quiet_split_belt();
        let c = SPLIT_CONTROLLER;
        let mut turn = std::mem::take(&mut w.dims[0].belts.get_mut(&c).unwrap().items);
        // Put on segment 0 from above before the turn, still where it went on.
        turn.add(put_from_above(0, 5));
        w.set_belt_turn(0, Some((c, turn.clone())));
        assert!(!w.belt_tx_insert(0, c, 0, EAST, put_from_above(0, 1)));
        assert!(w.belt_tx_insert(0, c, 1, EAST, put_from_above(1, 2)));
        assert!(!w.belt_tx_insert(0, c, 1, EAST, put_from_above(1, 2)));
        let segment = w.dims[0].belts[&c].segment;
        assert!(!w.belt_turn_done(0, c, turn, segment, 2, 0.0));
        assert_eq!(w.dims[0].belt_turn, None);
        let gold = |n| ("minecraft:gold_ingot".to_owned(), n);
        let iron = ("minecraft:iron_ingot".to_owned(), 3);
        assert_eq!(on_belt(&w, c), [gold(2), gold(5), iron]);
        // A controller rewritten during its turn keeps the turn's stacks, those waiting to go
        // on and those put on in it.
        let mut turn = crate::belt::Inventory::from_saved(Vec::new(), true);
        w.dims[0].belts.get_mut(&c).unwrap().items = crate::belt::Inventory::default();
        turn.add(put_from_above(0, 7));
        w.set_belt_turn(0, Some((c, turn.clone())));
        assert!(w.belt_tx_insert(0, c, 1, EAST, put_from_above(1, 4)));
        let b = w.dims[0].belts.remove(&c).unwrap();
        w.dims[0].belt_hidden.insert(c, b.items);
        assert!(!w.belt_turn_done(0, c, turn, segment, 2, 0.0));
        let mut kept: Vec<_> = w.dims[0].belt_hidden[&c]
            .transported()
            .items
            .into_iter()
            .map(|i| (i.item.to_string(), i.count))
            .collect();
        kept.sort();
        assert_eq!(kept, [gold(4), gold(7)]);
    }

    #[test]
    fn a_second_insert_on_a_segment_in_one_transaction_is_refused_as_in_create() {
        let (mut w, _) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        assert!(w.belt_tx_insert(0, SPLIT_CONTROLLER, 0, EAST, put_from_above(0, 5)));
        assert!(!w.belt_tx_insert(0, SPLIT_CONTROLLER, 0, EAST, put_from_above(0, 5)));
        w.tx_commit(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert_eq!(
            saved_counts(&w),
            [
                ("minecraft:gold_ingot".to_owned(), 5),
                ("minecraft:iron_ingot".to_owned(), 3)
            ]
        );
    }

    #[test]
    fn an_aborted_nested_belt_write_keeps_the_outer_one_and_its_committed_image() {
        let (mut w, before) = quiet_split_belt();
        let outer = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 1);
        let after_outer = w.dims[0].belts[&SPLIT_CONTROLLER].items.clone();
        let inner = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 1);
        w.tx_revert(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, inner);
        assert_eq!(w.dims[0].belts[&SPLIT_CONTROLLER].items, after_outer);
        assert_eq!(saved_counts(&w), [("minecraft:iron_ingot".to_owned(), 3)]);

        w.tx_revert(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, outer);
        assert_eq!(w.dims[0].belts[&SPLIT_CONTROLLER].items, before);
        assert!(w.dims[0].tx_committed.is_empty());
        assert!(w.dims[0].belt_changes.is_empty());
    }

    #[test]
    fn a_belt_gone_before_its_transaction_closes_is_not_brought_back() {
        let (mut w, _) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 1);
        w.dims[0].belts.remove(&SPLIT_CONTROLLER);
        w.tx_revert(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert!(!w.dims[0].belts.contains_key(&SPLIT_CONTROLLER));
        assert_eq!(dropped(&w), [("minecraft:iron_ingot".to_owned(), 3)]);
        assert!(w.dims[0].tx_committed.is_empty());

        let (mut w, _) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        w.dims[0].belts.remove(&SPLIT_CONTROLLER);
        w.tx_commit(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.dims[0].tx_committed.is_empty());
    }

    /// What a broken belt drops, as (item, count); a stack emptied in place drops nothing.
    fn dropped(w: &CreateWorld) -> Vec<(String, u8)> {
        let mut out: Vec<_> = w.dims[0]
            .belt_drops
            .iter()
            .filter(|e| e.3.count > 0)
            .map(|e| (e.3.item.to_string(), e.3.count))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_belt_broken_inside_an_aborted_transaction_drops_only_what_it_held_before() {
        let (mut w, _) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        assert!(w.belt_tx_insert(0, SPLIT_CONTROLLER, 0, EAST, put_from_above(0, 5)));
        w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 1);
        w.block_changed(0, SPLIT_END, 11, 0);
        assert!(!w.dims[0].belts.contains_key(&SPLIT_CONTROLLER));
        w.tx_revert(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert_eq!(dropped(&w), [("minecraft:iron_ingot".to_owned(), 3)]);
        let (_, segment, length, _, _) = &w.dims[0].belt_drops[0];
        assert_eq!((*length, segment.facing), (2, EAST));
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn a_belt_emptied_then_broken_inside_an_aborted_transaction_still_drops_what_it_held() {
        let (mut w, _) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        assert_eq!(
            w.belt_tx_extract(0, SPLIT_CONTROLLER, 1, 3),
            Some(("minecraft:iron_ingot".to_owned(), 3))
        );
        w.block_changed(0, SPLIT_END, 11, 0);
        assert!(dropped(&w).is_empty());
        w.tx_revert(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot);
        assert_eq!(dropped(&w), [("minecraft:iron_ingot".to_owned(), 3)]);
    }

    /// `BeltInventory.ejectAll` ejects `items` only: what waits in `toInsert` is lost with the
    /// belt, committed or not.
    #[test]
    fn a_belt_broken_after_a_committed_insert_drops_what_was_on_it() {
        let (mut w, _) = quiet_split_belt();
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, SPLIT_CONTROLLER);
        assert!(w.belt_tx_insert(0, SPLIT_CONTROLLER, 0, EAST, put_from_above(0, 5)));
        w.block_changed(0, SPLIT_END, 11, 0);
        assert!(!w.tx_commit(0, crate::journal::Store::Belt, SPLIT_CONTROLLER, snapshot));
        assert_eq!(dropped(&w), [("minecraft:iron_ingot".to_owned(), 3)]);
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn extract_belt_item_marks_controller_saved_changes_on_stopped_cross_column_belt() {
        let (mut w, _) = split_belt_world();
        w.dims[0].belt_changes.clear();
        w.take_belt_saved_changes(0);

        assert_eq!(
            w.extract_belt_item(0, SPLIT_CONTROLLER, 1, 3, true),
            Some(("minecraft:iron_ingot".to_owned(), 3))
        );
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());

        assert_eq!(w.extract_belt_item(0, SPLIT_CONTROLLER, 1, 0, false), None);
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());

        assert_eq!(
            w.extract_belt_item(0, SPLIT_CONTROLLER, 1, 3, false),
            Some(("minecraft:iron_ingot".to_owned(), 3))
        );
        assert_eq!(w.dims[0].belt_changes, [SPLIT_CONTROLLER]);
        assert_eq!(w.take_belt_saved_changes(0), [SPLIT_CONTROLLER].into());
        let saved = w.column_belts(0, 0, 0);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].0, SPLIT_CONTROLLER);
        assert!(saved[0].1.items.is_empty());
    }

    #[test]
    fn take_belt_item_at_marks_controller_saved_changes_on_stopped_belt() {
        let (mut w, item) = split_belt_world();
        w.dims[0].belt_changes.clear();
        w.take_belt_saved_changes(0);

        let wrong = crate::belt::Item {
            count: 2,
            ..item.clone()
        };
        assert!(!w.take_belt_item_at(0, SPLIT_CONTROLLER, 0, &wrong, 2));
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());

        assert!(w.take_belt_item_at(0, SPLIT_CONTROLLER, 0, &item, 1));
        let item = crate::belt::Item { count: 2, ..item };
        assert_eq!(
            w.dims[0].belts[&SPLIT_CONTROLLER].items.items,
            std::slice::from_ref(&item)
        );
        assert_eq!(w.take_belt_saved_changes(0), [SPLIT_CONTROLLER].into());
        w.dims[0].belt_changes.clear();

        assert!(w.take_belt_item_at(0, SPLIT_CONTROLLER, 0, &item, 2));
        assert_eq!(w.dims[0].belt_changes, [SPLIT_CONTROLLER]);
        assert_eq!(w.take_belt_saved_changes(0), [SPLIT_CONTROLLER].into());
        let saved = w.column_belts(0, 0, 0);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].0, SPLIT_CONTROLLER);
        assert!(saved[0].1.items.is_empty());
    }

    #[test]
    fn member_column_unload_keeps_the_controller_inventory_for_save_and_reform() {
        for restored in [false, true] {
            let (mut w, item) = split_belt_world();
            w.column_unloaded(0, 1, 0);
            assert!(w.dims[0].belts.is_empty());
            let saved = w.column_belts(0, 0, 0);
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].0, SPLIT_CONTROLLER);
            assert_eq!(saved[0].1.items.as_slice(), std::slice::from_ref(&item));

            w.dims[0].belt_changes.clear();
            w.block_loaded(0, SPLIT_END, 11);
            if restored {
                w.restore_belt_segment(
                    0,
                    SPLIT_END,
                    crate::belt::SavedSegment {
                        controller: SPLIT_CONTROLLER,
                        index: 1,
                        length: 2,
                    },
                );
            }
            transport_walk(&mut w);
            let d = &w.dims[0];
            assert_eq!(d.belts[&SPLIT_CONTROLLER].items.items, [item]);
            assert!(d.belt_saved.is_empty());
            assert!(d.belt_changes.contains(&SPLIT_CONTROLLER));
        }
    }

    #[test]
    fn repeated_member_unload_before_reform_leaves_no_stale_belt_membership() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            ["start", "middle", "end"].into_iter().map(|part| {
                (
                    "create:belt",
                    [("facing", "east"), ("slope", "horizontal"), ("part", part)].into_iter(),
                )
            }),
        ));
        let (controller, member, end) = ([15, 8, 0], [16, 8, 0], [32, 8, 0]);
        let middle_state = 11;
        w.block_loaded(0, controller, 10);
        for x in 16..=31 {
            w.block_loaded(0, [x, 8, 0], middle_state);
        }
        w.block_loaded(0, end, 12);
        transport_walk(&mut w);
        let item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        w.dims[0].belts.get_mut(&controller).unwrap().items =
            crate::belt::Inventory::fresh(vec![item.clone()]);

        w.column_unloaded(0, 1, 0);
        w.column_unloaded(0, 2, 0);
        let d = &w.dims[0];
        assert!(d.belts.is_empty());
        assert!(d.belt_of.is_empty());
        assert_eq!(
            d.belt_saved[&controller].items.items.as_slice(),
            std::slice::from_ref(&item)
        );

        w.block_loaded(0, member, middle_state);
        w.restore_belt_segment(
            0,
            member,
            crate::belt::SavedSegment {
                controller,
                index: 1,
                length: 18,
            },
        );
        assert!(w.dims[0].belts.is_empty());
        assert_eq!(w.dims[0].belt_of.get(&member), Some(&controller));

        w.column_unloaded(0, 1, 0);
        let d = &w.dims[0];
        assert!(d.belt_of.is_empty());
        assert_eq!(
            d.belt_saved[&controller].items.items.as_slice(),
            std::slice::from_ref(&item)
        );

        for x in 16..=31 {
            w.block_loaded(0, [x, 8, 0], middle_state);
        }
        w.block_loaded(0, end, 12);
        transport_walk(&mut w);
        let d = &w.dims[0];
        let belt = &d.belts[&controller];
        assert_eq!(belt.chain.len(), 18);
        assert_eq!(belt.items.items, [item]);
        assert!(d.belt_saved.is_empty());
    }

    /// The far end's column leaves as the items move: the controller's record is made again with
    /// them where they are, and so is any save from then on.
    #[test]
    fn a_belt_whose_far_column_leaves_is_saved_with_its_items_where_they_are() {
        let (mut w, item) = split_belt_world();
        w.take_belt_saved_changes(0);
        w.column_unloaded(0, 1, 0);
        assert_eq!(w.take_belt_saved_changes(0), [SPLIT_CONTROLLER].into());
        let saved = w.belt_to_save(0, SPLIT_CONTROLLER).unwrap();
        assert_eq!(saved.items, std::slice::from_ref(&item));
        assert_eq!(w.column_belts(0, 0, 0), [(SPLIT_CONTROLLER, saved)]);
        // With its own column gone, nothing is left to save.
        w.column_unloaded(0, 0, 0);
        assert!(w.belt_to_save(0, SPLIT_CONTROLLER).is_none());
    }

    #[test]
    fn controller_column_unload_leaves_no_staged_inventory() {
        let (mut w, _) = split_belt_world();
        w.column_unloaded(0, 1, 0);
        assert_eq!(w.dims[0].belt_saved.len(), 1);
        w.column_unloaded(0, 0, 0);
        assert!(w.dims[0].belt_saved.is_empty());
        let (mut w, _) = split_belt_world();
        w.column_unloaded(0, 0, 0);
        assert!(w.dims[0].belts.is_empty());
        assert!(w.dims[0].belt_saved.is_empty());
    }

    fn upward_belt_world(controller: [i32; 3]) -> CreateWorld {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            ["start", "middle", "end"].into_iter().map(|part| {
                (
                    "create:belt",
                    [("facing", "east"), ("slope", "upward"), ("part", part)].into_iter(),
                )
            }),
        ));
        for i in 0..3 {
            w.block_changed(
                0,
                [controller[0] + i, controller[1] + i, 0],
                0,
                10 + i as u32,
            );
        }
        w
    }

    #[test]
    fn breaking_an_upward_controller_drops_its_staged_inventory_at_belt_height() {
        let controller = [14, 8, 0];
        let mut w = upward_belt_world(controller);
        transport_walk(&mut w);
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        item.position = 1.5;
        w.dims[0].belts.get_mut(&controller).unwrap().items =
            crate::belt::Inventory::from_saved(vec![item.clone()], false);

        w.column_unloaded(0, 1, 0);
        assert!(w.dims[0].belts.is_empty());
        w.block_changed(0, controller, 10, 0);
        let [drop] = w.dims[0].belt_drops.as_slice() else {
            panic!("the staged item should drop");
        };
        assert_eq!(drop.0, controller);
        assert_eq!(drop.3, item);
        assert_eq!(drop.2, 3);
        let height = crate::belt::vector_for_offset(drop.0, &drop.1, drop.2, drop.3.position)[1];
        assert_eq!(height, f64::from(controller[1]) + 0.5 + 1.0);
        assert!(w.dims[0].belt_saved.is_empty());
        assert!(w.column_belts(0, 0, 0).is_empty());
    }

    #[test]
    fn breaking_a_controller_whose_chain_never_formed_drops_its_items_at_its_center() {
        let controller = [14, 8, 0];
        let mut w = upward_belt_world(controller);
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 3, 0, false);
        item.position = 2.26;
        w.read_belt_items(
            0,
            controller,
            crate::belt::Inventory::from_saved(vec![item], false),
        );
        assert!(w.dims[0].belts.is_empty());
        w.block_changed(0, controller, 10, 0);
        let [drop] = w.dims[0].belt_drops.as_slice() else {
            panic!("the staged item should drop");
        };
        assert_eq!(drop.2, 1);
        assert_eq!(drop.3.position, 0.5);
        assert_eq!(
            (drop.3.item.as_str(), drop.3.count),
            ("minecraft:iron_ingot", 3)
        );
        assert_eq!(
            crate::belt::vector_for_offset(drop.0, &drop.1, drop.2, drop.3.position),
            [
                f64::from(controller[0]) + 0.5,
                f64::from(controller[1]) + 0.5,
                f64::from(controller[2]) + 0.5,
            ]
        );
        assert!(w.dims[0].belt_saved.is_empty());
    }

    #[test]
    fn a_structure_takes_the_staged_inventory_with_its_controller() {
        let (mut w, item) = split_belt_world();
        w.column_unloaded(0, 1, 0);
        let taken = w.take_staged_belt_items(0, SPLIT_CONTROLLER).unwrap();
        assert_eq!(taken.items, [item]);
        assert!(w.dims[0].belt_saved.is_empty());
        assert!(w.take_staged_belt_items(0, SPLIT_CONTROLLER).is_none());
    }

    #[test]
    fn staged_belt_items_reads_the_inventory_without_taking_it() {
        let (mut w, item) = split_belt_world();
        assert!(w.staged_belt_items(0, SPLIT_CONTROLLER).is_none());
        w.column_unloaded(0, 1, 0);
        let staged = w.staged_belt_items(0, SPLIT_CONTROLLER).unwrap();
        assert_eq!(staged.items, [item]);
        assert_eq!(w.dims[0].belt_saved.len(), 1);
        assert!(w.staged_belt_items(0, [0, 0, 0]).is_none());
    }

    /// Java #130: `BeltSlicer` sets the clicked START to air, which runs
    /// `BeltBlockEntity.destroy` -> `getInventory().ejectAll()`: the items leave the belt as
    /// entities and the transfer that follows finds an emptied inventory (f1: an iron stack of
    /// 15 at 0.1625 is gone from the shortened 3-long belt the next tick).
    #[test]
    fn slicer_shorten_from_start_ejects_the_controller_inventory() {
        let mut w = long_belt_world(5, 32.0);
        let c = [0, 8, 0];
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 15, 0, false);
        item.position = 0.16249985;
        w.dims[0].belts.get_mut(&c).unwrap().items =
            crate::belt::Inventory::from_saved(vec![item], false);
        let (_, mut taken) = w.take_belt(0, c).unwrap();
        // The slicer's `UPDATE_MOVE_BY_PISTON` write: no cascade, but `destroy` still runs.
        w.remove_belt_quietly(0, c);
        w.destroy_belt(0, &mut taken);
        assert!(taken.items.items.is_empty());
        let drops = &w.dims[0].belt_drops;
        assert_eq!(drops.len(), 1);
        assert_eq!((drops[0].0, drops[0].2), (c, 0));
        assert_eq!(
            (drops[0].3.item.as_str(), drops[0].3.count),
            ("minecraft:iron_ingot", 15)
        );
    }

    /// Java #131: the slicer detaches every segment before it changes states, and a segment whose
    /// part changed drops its controller (`clearKineticInformation`), so `propagateRotationTo`
    /// joins neither the old belt to the new half nor the two halves. f2: the second half of a
    /// split at segment 3 of an 8-long belt has speed 0 and no source while the first half
    /// keeps turning at 32.
    /// Java #131 f2b: a connector on the START of a belt driven from both ends. The END motor's
    /// base tick re-attaches it and syncs its network, then the first old segment's `initBelt`
    /// adds the new controller: only the new segment saves the full size.
    #[test]
    fn lengthening_at_the_start_saves_the_size_before_the_new_segment_joins() {
        let mut w = belt_states_world();
        let end = [0, 8, 8];
        w.block_changed(0, [-1, 8, 0], 0, 10);
        w.block_changed(0, [-1, 8, 8], 0, 10);
        w.set_motor(0, [-1, 8, 0], -32.0);
        w.set_motor(0, [-1, 8, 8], -32.0);
        w.tick(0, &mut Vec::new());
        for z in 0..=8 {
            let state = match z {
                0 => BELT_START,
                8 => BELT_END,
                _ => BELT_MIDDLE,
            };
            w.block_changed(0, [0, 8, z], 0, state);
        }
        for _ in 0..20 {
            transport_walk(&mut w);
            w.tick(0, &mut Vec::new());
        }
        let start = [0, 8, 0];
        let next = [0, 8, -1];
        let (_, taken) = w.take_belt(0, start).unwrap();
        w.switching_block_state(0, start, BELT_MIDDLE);
        w.block_changed(0, start, BELT_START, BELT_MIDDLE);
        w.block_changed(0, next, 0, BELT_START);
        w.reform_belt(0, next, taken.items, Default::default());
        transport_walk(&mut w);
        w.tick(0, &mut Vec::new());
        let size = |w: &CreateWorld, p| {
            let saved = w.dims[0].kinetics.saved_state(p).unwrap();
            saved.network.unwrap().size
        };
        assert_eq!(w.belt_chain(0, end).unwrap().len(), 10);
        assert_eq!(size(&w, [-1, 8, 8]), 10);
        for z in 0..=8 {
            assert_eq!(size(&w, [0, 8, z]), 10, "{z}");
        }
        assert_eq!(size(&w, next), 11);
    }

    #[test]
    fn slicer_split_leaves_the_cut_off_half_stopped() {
        let mut w = long_belt_world(8, 32.0);
        let middle = [0, 8, 3];
        let start_of_second = [0, 8, 4];
        // `BeltSlicer`: `detachKinetics` + `beltLength = 0`, then each half re-forms.
        let (controller, taken) = w.take_belt(0, middle).unwrap();
        w.switching_block_state(0, middle, BELT_END);
        w.block_changed(0, middle, BELT_MIDDLE, BELT_END);
        w.switching_block_state(0, start_of_second, BELT_START);
        w.block_changed(0, start_of_second, BELT_MIDDLE, BELT_START);
        assert!(!w.dims[0].belt_of.contains_key(&start_of_second));
        w.reform_belt(0, controller, taken.items, taken.passengers);
        w.reform_belt(
            0,
            start_of_second,
            crate::belt::Inventory::fresh(Vec::new()),
            Default::default(),
        );
        transport_walk(&mut w);
        assert_eq!(w.speed(0, [0, 8, 0]), Some(32.0));
        assert_eq!(w.speed(0, start_of_second), Some(0.0));
        let saved = w.dims[0].kinetics.saved_state(start_of_second).unwrap();
        assert_eq!((saved.source, saved.network), (None, None));
        assert_eq!(w.belt_chain(0, start_of_second).unwrap().len(), 4);
    }

    /// `BeltSlicer.useWrench` leaves `controllerBE.passengers` on the block entity that stays the
    /// controller of the first half; the new controller of the other half has a null map.
    #[test]
    fn slicer_split_keeps_the_old_controllers_passengers_and_gives_the_new_one_none() {
        let mut w = long_belt_world(8, 32.0);
        let (c, middle, start_of_second) = ([0, 8, 0], [0, 8, 3], [0, 8, 4]);
        let on = crate::belt::Segment {
            facing: crate::kinetics::Dir::South,
            slope: crate::belt::Slope::Horizontal,
            part: crate::belt::Part::Middle,
        };
        let passengers = &mut w.dims[0].belts.get_mut(&c).unwrap().passengers;
        passengers.tick(true, true, |_| true);
        assert!(passengers.inside(7, middle, on, middle));
        let (controller, taken) = w.take_belt(0, middle).unwrap();
        w.switching_block_state(0, middle, BELT_END);
        w.block_changed(0, middle, BELT_MIDDLE, BELT_END);
        w.switching_block_state(0, start_of_second, BELT_START);
        w.block_changed(0, start_of_second, BELT_MIDDLE, BELT_START);
        w.reform_belt(0, controller, taken.items, taken.passengers);
        w.reform_belt(
            0,
            start_of_second,
            crate::belt::Inventory::fresh(Vec::new()),
            Default::default(),
        );
        transport_walk(&mut w);
        assert!(w.dims[0].belts[&c].passengers.contains(7));
        assert!(!w.dims[0].belts[&start_of_second].passengers.contains(7));
        assert!(w.belt_collides_whole(middle, Some(7)));
        assert!(!w.belt_collides_whole(start_of_second, Some(7)));
    }

    /// Java #132: a controller the slicer makes anew gets a fresh `BeltInventory`
    /// (`beltMovementPositive` false, f3), while one that stays keeps its inventory and flag
    /// even when empty (f3b: a belt lengthened at its END stays positive).
    #[test]
    fn slicer_new_controller_starts_with_an_empty_direction_but_keeps_an_old_one() {
        let mut w = long_belt_world(4, 0.0);
        let c = [0, 8, 0];
        w.dims[0].belts.get_mut(&c).unwrap().items =
            crate::belt::Inventory::from_saved(Vec::new(), true);
        let (_, mut taken) = w.take_belt(0, c).unwrap();
        assert!(
            w.belt_chain(0, [0, 8, 1]).is_none(),
            "the belt is taken apart"
        );
        w.reform_belt(0, c, std::mem::take(&mut taken.items), Default::default());
        transport_walk(&mut w);
        let saved = w.column_belts(0, 0, 0);
        assert!(saved.iter().find(|(p, _)| *p == c).unwrap().1.positive);
        // A controller made anew: `Inventory::fresh` is `new BeltInventory`, flag false.
        let fresh = crate::belt::Inventory::fresh(Vec::new());
        assert!(!fresh.positive);
    }

    /// Java #133: the clicked belt keeps ticking with its old `beltLength` (the slicer only
    /// zeroes the other belt), so a merged item past the old end stops there instead of being
    /// ejected (f4: 13.104 -> 8.000, still on the belt).
    #[test]
    fn joined_belt_keeps_the_clicked_controller_length_for_a_tick() {
        let mut w = long_belt_world(4, 32.0);
        let c = [0, 8, 0];
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 8, 0, false);
        item.position = 9.104164;
        w.dims[0].belts.get_mut(&c).unwrap().items.add(item);
        let out = w.dims[0].belts.get_mut(&c).unwrap().items.tick(
            4,
            32.0 / 480.0,
            true,
            &mut ItemBeltSide,
        );
        assert!(out.ejected.is_empty());
        let item = &w.dims[0].belts[&c].items.items[0];
        assert!((item.position - 4.0).abs() < 1e-6);
    }

    #[test]
    fn first_empty_direction_follows_init_attachment() {
        let mut w = item_belt_world(32.0);
        let c = [0, 8, 0];
        // Remove only the belt nodes; the already ticking motor remains available.
        for i in 0..5 {
            w.dims[0].kinetics.remove([0, 8, i]);
        }
        w.take_belt(0, c);
        assert_eq!(w.block_entity_ticks(0, 0).next(&mut w), None);
        assert!(
            w.column_belts(0, 0, 0)
                .iter()
                .find(|(p, _)| *p == c)
                .unwrap()
                .1
                .positive
        );
    }

    #[test]
    fn drain_tests_room_at_its_registration_turn() {
        // ItemDrainBlockEntity.continueProcessing keeps 20 while the tank cannot
        // accept a bucket; once a pump makes room an admitted turn advances to 19.
        for pump_first in [false, true] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                [
                    ("create:item_drain", std::iter::empty()),
                    ("create:mechanical_pump", std::iter::empty()),
                ]
                .into_iter(),
            ));
            let (drain, pump) = ([0, 4, 0], [2, 4, 0]);
            for (p, state) in if pump_first {
                [(pump, 11), (drain, 10)]
            } else {
                [(drain, 10), (pump, 11)]
            } {
                w.block_changed(0, p, 0, state);
            }
            let d = w.dims[0].drains.get_mut(&drain).unwrap();
            crate::drain::insert(
                d,
                "minecraft:water_bucket",
                1,
                crate::kinetics::Dir::North,
                &[],
            );
            d.processing = 20;
            d.fluid = Some((crate::tank::Fluid::Water, 1000));
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(turn) = turns.next(&mut w) {
                let d = w.dims[0].drains.get_mut(&drain).unwrap();
                match turn {
                    EntityTurn::Drain(_) => {
                        crate::drain::tick(d, &[], || 0.0);
                    }
                    EntityTurn::Pump(_) => d.fluid = None,
                    _ => panic!("unexpected turn"),
                }
            }
            assert_eq!(
                w.dims[0].drains[&drain].processing,
                if pump_first { 19 } else { 20 }
            );
        }
    }

    #[test]
    fn spout_timer_advances_after_an_earlier_depot_callback() {
        // Java #66: an earlier transported-item callback starts at 20, then the
        // later SpoutBlockEntity.tick decrements to 19 on that same level tick.
        for spout_first in [true, false] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                [
                    ("create:spout", std::iter::empty()),
                    ("create:depot", std::iter::empty()),
                ]
                .into_iter(),
            ));
            let (spout, depot) = ([0, 6, 0], [0, 4, 0]);
            for (p, state) in if spout_first {
                [(spout, 10), (depot, 11)]
            } else {
                [(depot, 11), (spout, 10)]
            } {
                w.block_changed(0, p, 0, state);
            }
            let mut held = crate::depot::Held::new(0, false);
            held.locked = true;
            w.depot_put(0, depot, Some(held));
            crate::spout::fill(
                w.dims[0].spouts.get_mut(&spout).unwrap(),
                crate::tank::Fluid::Water,
                1000,
            );
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(turn) = turns.next(&mut w) {
                match turn {
                    EntityTurn::Spout(p) => {
                        crate::spout::tick(w.dims[0].spouts.get_mut(&p).unwrap())
                    }
                    EntityTurn::Depot(p) => {
                        assert!(w.tick_depot(0, p, false));
                        let d = &mut w.dims[0];
                        crate::spout::on_depot(
                            d.spouts.get_mut(&spout).unwrap(),
                            d.depots.get_mut(&p).unwrap().as_mut().unwrap(),
                            "minecraft:bucket",
                            &[],
                            || 0.0,
                        );
                    }
                    _ => panic!("unexpected turn"),
                }
            }
            assert_eq!(
                w.dims[0].spouts[&spout].processing,
                if spout_first { 20 } else { 19 }
            );
        }
    }

    #[test]
    fn fluid_machines_share_transport_registration_order() {
        let names = [
            "create:spout",
            "create:item_drain",
            "create:mechanical_pump",
            "create:depot",
            "create:fluid_tank",
            "create:fluid_valve",
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|n| (*n, std::iter::empty())),
        ));
        for n in 0..6 {
            w.block_changed(0, [n, 8, 0], 0, 10 + n as u32);
        }
        let mut turns = w.block_entity_ticks(0, 0);
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Spout([0, 8, 0])));
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Drain([1, 8, 0])));
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Pump([2, 8, 0])));
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Depot([3, 8, 0])));
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Fluid([4, 8, 0])));
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Fluid([5, 8, 0])));
        assert_eq!(turns.next(&mut w), None);
    }

    #[test]
    fn read_reaches_placed_chutes_funnels_burners_and_deployers_and_waits_for_the_rest() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:chute",
                vec![("facing", "down"), ("shape", "normal")],
            ),
            (
                "create:andesite_funnel",
                vec![
                    ("facing", "up"),
                    ("extracting", "false"),
                    ("powered", "false"),
                ],
            ),
            ("create:blaze_burner", vec![("blaze", "smouldering")]),
            (
                "create:deployer",
                vec![("facing", "down"), ("axis_along_first", "true")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (chute, funnel, burner, deployer) = ([0, 8, 0], [2, 8, 0], [4, 8, 0], [6, 8, 0]);
        w.read_chute(0, chute, 0.25);
        w.apply_block_change(0, chute, 0, 10, false);
        assert_eq!(w.dims[0].chutes[&chute], 0.25);
        w.read_chute(0, chute, 0.75);
        assert_eq!(w.dims[0].chutes[&chute], 0.75);
        w.apply_block_change(0, funnel, 0, 11, false);
        w.read_funnel(0, funnel, 5, 100);
        assert_eq!(w.dims[0].funnels[&funnel], crate::funnel::due_after(5, 100));
        w.apply_block_change(0, burner, 0, 12, false);
        let fed = crate::burner::Burner {
            fuel: crate::burner::Fuel::from_index(1),
            remaining: 400,
            ..crate::burner::Burner::default()
        };
        w.dims[0].burner_checks.clear();
        w.read_burner(0, burner, fed);
        assert_eq!(w.dims[0].burners[&burner].remaining, 400);
        assert!(w.dims[0].burning.contains(&burner));
        assert_eq!(w.dims[0].burner_checks, vec![burner]);
        w.apply_block_change(0, deployer, 0, 13, false);
        let saved = crate::deployer::Deployer {
            timer: 120,
            locked: true,
            ..Default::default()
        };
        w.read_deployer(0, deployer, saved);
        assert_eq!(w.dims[0].deployers[&deployer].timer, 120);
        assert!(w.dims[0].deployers[&deployer].locked);
    }

    #[test]
    fn read_turns_a_running_bearing_and_takes_no_structure_for_an_idle_one() {
        let mut w = world();
        let saved = |angle: f32| Windmill {
            blocks: vec![([0, 1, 0], 2)],
            sails: 8,
            clockwise: true,
            kind: BearingKind::Windmill,
            turn: crate::bearing::Turn {
                angle,
                ..Default::default()
            },
            stalled: false,
            extras: Default::default(),
            hinge: None,
        };
        let running = [0, 8, 0];
        w.dims[0].windmills.insert(running, saved(10.0));
        w.read_windmill(0, running, saved(90.0));
        assert_eq!(w.dims[0].windmills[&running].turn.angle, 90.0);
        let idle = [4, 8, 0];
        w.apply_block_change(0, idle, 0, 2, false);
        w.read_windmill(0, idle, saved(45.0));
        assert!(!w.dims[0].windmills.contains_key(&idle));
        assert!(!w.dims[0].windmill_saved.contains_key(&idle));
        let unloaded = [8, 8, 0];
        w.read_windmill(0, unloaded, saved(45.0));
        assert!(w.dims[0].windmill_saved.contains_key(&unloaded));
    }

    /// An addon hinge's structure, loaded from its block entity, is put back from where it stands
    /// when its block goes, by the facing it kept, and leaves with its column.
    #[test]
    fn a_hinge_loads_unloads_and_lands_by_its_own_facing_and_live_angle() {
        use crate::kinetics::Dir;
        let mut w = world();
        let hinge = |angle: f32, rpm: f32| Windmill {
            blocks: vec![([0, 0, 1], 2)],
            sails: 0,
            clockwise: true,
            kind: BearingKind::Hinge,
            turn: crate::bearing::Turn {
                angle,
                since: 0,
                rpm,
                limit: Some(90.0),
            },
            stalled: false,
            extras: Default::default(),
            hinge: Some(crate::bearing::Hinge {
                facing: Dir::South,
                rpm,
            }),
        };
        // A hinge turns at the speed it was asked to, whatever turns its block.
        assert_eq!(hinge(0.0, -8.0).angular_speed(64.0, 8), -8.0);
        let pos = [0, 8, 0];
        w.hinge_loaded(0, pos, hinge(5.0, 10.0));
        assert_eq!(w.dims[0].windmills[&pos].turn.angle, 5.0);
        // A live one keeps its turn over an older save.
        w.hinge_loaded(0, pos, hinge(1.0, 10.0));
        assert_eq!(w.dims[0].windmills[&pos].turn.angle, 5.0);
        // Another bearing's structure is not a hinge's.
        let other = [4, 8, 0];
        let mut mechanical = hinge(0.0, 0.0);
        mechanical.kind = BearingKind::Mechanical;
        w.dims[0].windmills.insert(other, mechanical);
        assert!(!w.hinge_removed(0, other, 10));
        assert!(w.dims[0].windmills.contains_key(&other));
        // One in a column with no block of Create's leaves with it.
        let away = [40, 8, 0];
        w.hinge_loaded(0, away, hinge(0.0, 10.0));
        w.column_unloaded(0, 2, 0);
        assert!(!w.dims[0].windmills.contains_key(&away));
        assert!(w.dims[0].windmills.contains_key(&pos));
        // Removed at tick 10, 10 rpm: 30 degrees on from 5, by its own facing.
        w.dims[0].windmill_changes.clear();
        assert!(w.hinge_removed(0, pos, 10));
        assert!(!w.dims[0].windmills.contains_key(&pos));
        assert_eq!(w.dims[0].windmill_changes, vec![pos]);
        let removed = w.dims[0].removed_anchors.last().expect("lands");
        match &removed.structure {
            super::Structure::Bearing(facing, m) => {
                assert_eq!(*facing, Some(Dir::South));
                assert!((m.turn.angle - 35.0).abs() < 1e-4, "{:?}", m.turn);
            }
            other => panic!("{other:?}"),
        }
        assert!(!w.hinge_removed(0, pos, 11), "once");
    }

    /// #1270: a command can take a bearing between its column coming in and its block being told of.
    #[test]
    fn a_bearing_gone_before_its_block_was_found_leaves_its_saved_structure() {
        let state = (
            "create:mechanical_bearing",
            [("facing", "east")].into_iter(),
        );
        let mut w = CreateWorld::new(StateTable::new(2, [state].into_iter()));
        let pos = [0, 8, 0];
        let saved = Windmill {
            blocks: vec![([1, 0, 0], 10)],
            sails: 0,
            clockwise: true,
            kind: BearingKind::Mechanical,
            turn: Default::default(),
            stalled: false,
            extras: Default::default(),
            hinge: None,
        };
        w.read_windmill(0, pos, saved.clone());
        w.apply_block_change(0, pos, 2, 0, false);
        let removed = std::mem::take(&mut w.dims[0].removed_anchors);
        assert_eq!(removed.len(), 1);
        let facing = Some(crate::kinetics::Dir::East);
        assert!(
            matches!(&removed[0].structure, super::Structure::Bearing(f, w) if *f == facing && *w == saved)
        );
        // The next one there has none of it.
        w.apply_block_change(0, pos, 0, 2, false);
        assert!(w.dims[0].windmills.is_empty());
    }

    #[test]
    fn a_removed_bearing_keeps_its_facing_without_a_front_block() {
        let bearing = 10;
        let names = [("create:mechanical_bearing", vec![("facing", "east")])];
        let mut w = CreateWorld::new(StateTable::new(
            bearing,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [0; 3];
        w.apply_block_change(0, pos, 0, bearing, false);
        w.dims[0].windmills.insert(
            pos,
            Windmill {
                blocks: vec![([1, 1, 0], 1)],
                sails: 0,
                clockwise: true,
                kind: BearingKind::Mechanical,
                turn: crate::bearing::Turn {
                    rpm: 16.0,
                    ..Default::default()
                },
                stalled: false,
                extras: Default::default(),
                hinge: None,
            },
        );
        w.apply_block_change(0, pos, bearing, 0, false);
        let [removed] = &w.dims[0].removed_anchors[..] else {
            panic!("{:?}", w.dims[0].removed_anchors);
        };
        assert_eq!(removed.pos, pos);
        assert!(matches!(
            removed.structure,
            super::Structure::Bearing(Some(crate::kinetics::Dir::East), _)
        ));
    }

    #[test]
    fn a_reloaded_funnel_goes_on_counting_down_its_saved_cooldown() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:brass_belt_funnel",
            vec![("facing", "south"), ("shape", "pushing")],
        )];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let funnel = [3, 9, 1];
        w.block_changed(0, funnel, 0, 10);
        w.dims[0].unsaved.clear();
        w.schedule_funnel(0, funnel, 33 + 8 + 1, 33);
        assert_eq!(
            w.dims[0].unsaved,
            [(0, 0)],
            "the cooldown goes into the column's save"
        );
        let saved = w.column_funnels(0, 0, 0, 33);
        assert_eq!(saved, [(funnel, 8)]);
        w.column_unloaded(0, 0, 0);
        w.load_funnels(0, 33, saved.into_iter());
        w.block_loaded(0, funnel, 10);
        let due = w.dims[0].funnels[&funnel];
        assert_eq!(crate::funnel::cooldown(due, 34), 7);
        let turns = |w: &mut CreateWorld, now| {
            let mut phase = w.block_entity_ticks(0, now);
            std::iter::from_fn(|| phase.next(w)).collect::<Vec<_>>()
        };
        assert_eq!(turns(&mut w, 41), []);
        assert_eq!(turns(&mut w, 42), [EntityTurn::Funnel(funnel)]);
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, funnel, 10);
        assert_eq!(w.dims[0].funnels[&funnel], 0);
    }

    #[test]
    fn funnel_inventory_acquires_at_its_turn_and_invalidates_on_behind_change() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:depot", vec![]),
            (
                "create:brass_funnel",
                vec![
                    ("facing", "up"),
                    ("extracting", "false"),
                    ("powered", "false"),
                ],
            ),
            (
                "create:brass_funnel",
                vec![
                    ("facing", "up"),
                    ("extracting", "false"),
                    ("powered", "true"),
                ],
            ),
            (
                "create:brass_belt_funnel",
                vec![
                    ("facing", "south"),
                    ("shape", "pulling"),
                    ("powered", "false"),
                ],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (depot, funnel, side) = ([0, 7, 6], [0, 8, 6], [1, 8, 6]);
        // Depot placed before funnel: on the first tick, depot ticks before funnel has acquired
        // `InvManipulationBehaviour.targetCapability`.
        w.block_changed(0, depot, 0, 10);
        w.block_changed(0, funnel, 0, 11);
        assert!(!w.funnel_inv_ready(0, funnel));
        let mut phase = w.block_entity_ticks(0, 1);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Depot(depot)));
        assert!(!w.funnel_inv_ready(0, funnel));
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Funnel(funnel)));
        assert!(w.funnel_inv_ready(0, funnel));
        assert_eq!(phase.next(&mut w), None);

        // Same-entity state updates (powered toggle, brass funnel <-> brass belt funnel) keep
        // the acquired capability.
        w.block_changed(0, funnel, 11, 12);
        assert!(w.funnel_inv_ready(0, funnel));
        w.block_changed(0, funnel, 12, 13);
        assert!(w.funnel_inv_ready(0, funnel));
        w.block_changed(0, funnel, 13, 11);
        assert!(w.funnel_inv_ready(0, funnel));

        // Changing an unrelated neighbour does not invalidate; changing the block behind the
        // funnel (`depot` below an upward funnel, Create or vanilla) invalidates until the
        // funnel's next turn.
        w.block_changed(0, side, 0, 1);
        assert!(w.funnel_inv_ready(0, funnel));
        w.block_changed(0, depot, 10, 0);
        assert!(!w.funnel_inv_ready(0, funnel));
        let mut phase = w.block_entity_ticks(0, 2);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Funnel(funnel)));
        assert!(w.funnel_inv_ready(0, funnel));
        w.funnel_neighbour_changed(0, depot);
        assert!(!w.funnel_inv_ready(0, funnel));
        let mut phase = w.block_entity_ticks(0, 3);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Funnel(funnel)));
        assert!(w.funnel_inv_ready(0, funnel));

        // Replacing a funnel directly with another Create block clears both funnel maps.
        w.block_changed(0, funnel, 11, 10);
        assert!(!w.dims[0].funnels.contains_key(&funnel));
        assert!(!w.dims[0].funnel_inv_pending.contains(&funnel));
        w.block_changed(0, funnel, 10, 11);

        // After reload with a saved cooldown (due > now), the funnel still acquires its
        // capability at its first tick's turn even though it does not extract yet.
        w.schedule_funnel(0, funnel, 20, 3);
        let saved = w.column_funnels(0, 0, 0, 3);
        w.column_unloaded(0, 0, 0);
        w.load_funnels(0, 3, saved.into_iter());
        w.block_loaded(0, funnel, 11);
        w.block_loaded(0, depot, 10);
        assert!(!w.funnel_inv_ready(0, funnel));
        // Funnel loaded before depot: its turn resolves before depot ticks.
        let mut phase = w.block_entity_ticks(0, 4);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Depot(depot)));
        assert!(w.funnel_inv_ready(0, funnel));
        assert_eq!(phase.next(&mut w), None);
    }

    #[test]
    fn brass_tunnels_and_funnels_take_their_turn_in_the_transport_walk() {
        // Java issues #145 and #154: `BrassTunnelBlockEntity.tick` and `FunnelBlockEntity.tick`
        // run on the level's block-entity ticker in registration order with
        // `DepotBehaviour.tick` and `BeltBlockEntity.tick`. In t5-brass-phase-order the depot
        // placed before the tunnel holds the stack it is handed at 0.0 that tick (the tunnel
        // hands out after the depot's turn); in f5-funnel-push-phase-order the item a belt
        // funnel pushes onto the belt placed before it is pending that tick. Only a tunnel with
        // something to do (a stack, synchronized, or `distributionProgress` counting down) and
        // a funnel whose cooldown has run out take a turn.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:depot", vec![]),
            (
                "create:brass_tunnel",
                vec![("axis", "z"), ("shape", "straight")],
            ),
            (
                "create:andesite_belt_funnel",
                vec![("facing", "north"), ("shape", "pushing")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (depot, tunnel, funnel, last) = ([0, 8, 0], [1, 9, 0], [2, 9, 0], [3, 8, 0]);
        w.block_changed(0, depot, 0, 10);
        w.block_changed(0, tunnel, 0, 11);
        w.block_changed(0, funnel, 0, 12);
        w.block_changed(0, last, 0, 10);
        let turns = |w: &mut CreateWorld, now| {
            let mut phase = w.block_entity_ticks(0, now);
            std::iter::from_fn(|| phase.next(w)).collect::<Vec<_>>()
        };
        // An idle tunnel takes no turn; the funnel just placed is due at once.
        assert_eq!(
            turns(&mut w, 40),
            [
                EntityTurn::Depot(depot),
                EntityTurn::Funnel(funnel),
                EntityTurn::Depot(last)
            ]
        );
        // The tunnel holds a stack and the funnel waits out its cooldown.
        w.dims[0].brass.get_mut(&tunnel).unwrap().stack = Some(("minecraft:iron_ingot".into(), 3));
        *w.dims[0].funnels.get_mut(&funnel).unwrap() = 49;
        assert_eq!(
            turns(&mut w, 41),
            [
                EntityTurn::Depot(depot),
                EntityTurn::Brass(tunnel),
                EntityTurn::Depot(last)
            ]
        );
        // Emptied, it still counts `distributionProgress` down.
        let b = w.dims[0].brass.get_mut(&tunnel).unwrap();
        (b.stack, b.progress) = (None, 3);
        assert_eq!(
            turns(&mut w, 49),
            [
                EntityTurn::Depot(depot),
                EntityTurn::Brass(tunnel),
                EntityTurn::Funnel(funnel),
                EntityTurn::Depot(last)
            ]
        );
    }

    #[test]
    fn depot_slides_at_its_registration_turn() {
        for depot_first in [false, true] {
            let names = [
                (
                    "create:belt",
                    vec![
                        ("facing", "south"),
                        ("slope", "horizontal"),
                        ("part", "start"),
                    ],
                ),
                (
                    "create:belt",
                    vec![
                        ("facing", "south"),
                        ("slope", "horizontal"),
                        ("part", "end"),
                    ],
                ),
                ("create:depot", vec![]),
            ];
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            let p = [0, 8, 2];
            if depot_first {
                w.block_loaded(0, p, 12);
            }
            w.block_loaded(0, [0, 8, 0], 10);
            w.block_loaded(0, [0, 8, 1], 11);
            if !depot_first {
                w.block_loaded(0, p, 12);
            }
            transport_walk(&mut w);
            // A queued belt item makes the controller require a full tick.
            w.dims[0]
                .belts
                .get_mut(&[0, 8, 0])
                .unwrap()
                .items
                .add(crate::belt::Item::new("minecraft:iron_ingot", 16, 0, false));
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(turn) = turns.next(&mut w) {
                match turn {
                    EntityTurn::Belt(_) => {
                        let mut h = crate::depot::Held::new(0, false);
                        h.position = 0.0;
                        w.depot_put(0, p, Some(h));
                    }
                    EntityTurn::Depot(p) => {
                        w.tick_depot(0, p, false);
                    }
                    _ => panic!("unexpected machine"),
                }
            }
            assert_eq!(
                w.saved_depot(0, p).unwrap().held.unwrap().position,
                if depot_first { 0.0 } else { 0.125 }
            );
        }
    }

    #[test]
    fn ejectors_tick_as_the_depots_they_are_in_the_shared_walk() {
        // e3-ejector-depot-never-slides: an ejector's stacks are a depot's, and its
        // `DepotBehaviour` ticks with its block entity — the shared walk reaches it.
        let names = [
            (
                "create:weighted_ejector",
                vec![("facing", "east"), ("waterlogged", "false")],
            ),
            ("create:depot", vec![("waterlogged", "false")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let e = [0, 8, 0];
        w.block_loaded(0, e, 10);
        w.block_loaded(0, [0, 8, 1], 11);
        assert!(w.dims[0].ejectors.contains_key(&e));
        // A stack entering at the edge (`new TransportedItemStack`): position 0.
        let mut h = crate::depot::Held::new(0, false);
        h.position = 0.0;
        w.depot_put(0, e, Some(h));
        let mut turns = w.block_entity_ticks(0, 0);
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Ejector(e)));
        // `DepotBehaviour.tick` inside `EjectorBlockEntity.tick`'s `super.tick()`: the
        // stack slides a quarter of the way left (0.125 after one tick, as Java's tick 41).
        w.tick_depot(0, e, false);
        assert_eq!(w.dims[0].depots[&e].unwrap().position, 0.125);
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Depot([0, 8, 1])));
        assert_eq!(turns.next(&mut w), None);
        // e2-ejector-idle-wind-up: the walk reaches it every tick, idle or not — an ejector
        // that began retracting while its shaft stood still still ticks, so it winds down
        // once its shaft turns.
        assert_eq!(
            w.block_entity_ticks(0, 0).next(&mut w),
            Some(EntityTurn::Ejector(e))
        );
    }

    /// An ejector with nothing on it and nothing in its arc.
    struct EmptyArc;
    impl crate::ejector::World for EmptyArc {
        fn scan_interval(&self) -> u32 {
            120
        }

        fn game_time(&self) -> i64 {
            0
        }
        fn play(&mut self, _: &[crate::sound::Played]) {}
        fn present(&mut self) -> crate::ejector::Present {
            crate::ejector::Present {
                count: 0,
                held_position: None,
            }
        }
        fn target_refuses(&mut self, _: [i32; 3]) -> bool {
            false
        }
        fn take_all(&mut self) -> Vec<(String, u8)> {
            Vec::new()
        }
        fn insert(&mut self, _: [i32; 3], _: &str, count: u8) -> Option<u8> {
            Some(count)
        }
        fn drop_item(&mut self, _: [f64; 3], _: [f64; 3], _: &str, _: u8) {}
        fn clip(
            &mut self,
            _: [f64; 3],
            _: [f64; 3],
        ) -> Option<([f64; 3], [i32; 3], crate::kinetics::Dir)> {
            None
        }
        fn extracting_funnel(&mut self, _: [i32; 3]) -> bool {
            false
        }
    }

    /// Every turn of one walk, in order.
    fn walk_turns(w: &mut CreateWorld) -> Vec<EntityTurn> {
        let mut turns = w.block_entity_ticks(0, 0);
        std::iter::from_fn(|| turns.next(w)).collect()
    }

    const SHAFT_MOTOR: [i32; 3] = [0, 63, 0];
    const ANCHOR: [i32; 3] = [0, 64, 0];

    /// A creative motor facing up (state 10, 16 rpm) and `anchor` above it (state 11), neither
    /// placed yet.
    fn motor_and(anchor: &str, props: &[(&'static str, &'static str)]) -> CreateWorld {
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            (anchor, props.to_vec()),
        ];
        CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    const PISTON_PROPS: &[(&str, &str)] = &[
        ("axis_along_first", "true"),
        ("facing", "east"),
        ("state", "retracted"),
    ];

    fn moving(offset: f32) -> Moving {
        Moving {
            anchor: ANCHOR,
            blocks: vec![([0; 3], 1)],
            offset,
            range: 5,
            facing: Some(crate::kinetics::Dir::East),
            ..Default::default()
        }
    }

    fn motor_rpm(w: &mut CreateWorld, motor_rpm: f32) {
        let old = w.dims[0]
            .settings
            .get(&SHAFT_MOTOR)
            .copied()
            .unwrap_or_default();
        w.set_settings(
            0,
            SHAFT_MOTOR,
            10,
            crate::parts::Settings { motor_rpm, ..old },
        );
        w.flush_kinetic_callbacks(0);
    }

    /// #663: `onSpeedChanged` runs inside the motor's first tick, so an anchor whose ticker comes
    /// after the motor's answers `assembleNextTick` in that very tick, one before it in the next.
    #[test]
    fn an_anchor_answers_the_motors_first_tick_in_ticker_order() {
        for (anchor, props) in [
            ("create:mechanical_piston", PISTON_PROPS),
            ("create:sticky_mechanical_piston", PISTON_PROPS),
            ("create:rope_pulley", &[("horizontal_axis", "x")]),
            ("create:mechanical_bearing", &[("facing", "up")]),
            ("create:clockwork_bearing", &[("facing", "up")]),
        ] {
            for motor_first in [true, false] {
                let mut w = motor_and(anchor, props);
                // A pulley turns on x, so its motor stands beside it, not under it: its
                // network is set by hand.
                let vertical = anchor != "create:rope_pulley" && props != PISTON_PROPS;
                let place = |w: &mut CreateWorld, motor: bool| {
                    let (pos, state) = if motor {
                        (SHAFT_MOTOR, 10)
                    } else {
                        (ANCHOR, 11)
                    };
                    w.block_changed(0, pos, 0, state);
                    if !motor && !vertical {
                        w.dims[0].kinetics.set(
                            ANCHOR,
                            crate::kinetics::Part::shaft(crate::kinetics::Axis::Y),
                        );
                    }
                };
                place(&mut w, motor_first);
                place(&mut w, !motor_first);
                let first = walk_turns(&mut w);
                assert_eq!(
                    first.contains(&EntityTurn::Anchor(ANCHOR)),
                    motor_first,
                    "{anchor}: motor first {motor_first}"
                );
                assert_eq!(w.speed(0, ANCHOR), Some(16.0));
                w.tick(0, &mut Vec::new());
                let block = w.block_at(0, ANCHOR).unwrap();
                assert!(w.dims[0].answer_assembly(block, ANCHOR));
                // No second flag from the solve that reports the speed.
                assert!(!w.dims[0].assembles_next_tick(block, ANCHOR), "{anchor}");
            }
        }
    }

    /// `LinearActuatorBlockEntity.tick` and `ClockworkBearingBlockEntity.tick` move a running
    /// anchor at its own turn; one waiting for a speed change returns first, keeping its flag.
    #[test]
    fn a_running_actuator_moves_at_its_own_turn_unless_it_waits() {
        let mut w = motor_and("create:mechanical_piston", PISTON_PROPS);
        w.block_changed(0, ANCHOR, 0, 11);
        assert!(walk_turns(&mut w).is_empty());
        w.tick(0, &mut Vec::new());
        w.dims[0].pistons.insert(ANCHOR, moving(1.5));
        assert_eq!(walk_turns(&mut w), [EntityTurn::Anchor(ANCHOR)]);
        w.tick(0, &mut Vec::new());
        w.dims[0].pistons.get_mut(&ANCHOR).unwrap().waiting = true;
        w.dims[0].piston_checks.push(ANCHOR);
        assert!(walk_turns(&mut w).is_empty());
        assert!(!w.dims[0].answer_assembly(Block::MechanicalPiston, ANCHOR));
        assert_eq!(w.dims[0].piston_checks, [ANCHOR]);
    }

    /// `LinearActuatorBlockEntity.onSpeedChanged`: a piston or pulley turned round or stopped
    /// drops to the whole block below (`Math.round(offset * 16) / 16`), not one that speeds up
    /// from a stop, nor a stalled one; it moves again if it waited, and its limit is read anew.
    #[test]
    fn a_turned_piston_or_pulley_drops_to_a_whole_offset() {
        let part = crate::kinetics::Part::shaft(crate::kinetics::Axis::Y);
        for pulley in [false, true] {
            let mut w = if pulley {
                motor_and("create:rope_pulley", &[("horizontal_axis", "x")])
            } else {
                motor_and("create:mechanical_piston", PISTON_PROPS)
            };
            w.block_changed(0, SHAFT_MOTOR, 0, 10);
            w.block_changed(0, ANCHOR, 0, 11);
            w.dims[0].kinetics.set(ANCHOR, part);
            w.tick(0, &mut Vec::new());
            let start = |w: &mut CreateWorld, offset: f32, stalled: bool| {
                let d = &mut w.dims[0];
                if pulley {
                    let mut p = crate::pulley::Pulley::new([0, 60, 0], 0, 20, vec![([0; 3], 1)]);
                    (p.offset, p.stalled, p.waiting, p.limit) = (offset, stalled, true, Some(9.0));
                    d.lifts.pulleys.insert(ANCHOR, p);
                } else {
                    let mut m = moving(offset);
                    m.carried.stalled = stalled;
                    (m.waiting, m.limit) = (true, Some(9.0));
                    d.pistons.insert(ANCHOR, m);
                }
            };
            let read = |w: &CreateWorld| {
                let d = &w.dims[0];
                if pulley {
                    let p = &d.lifts.pulleys[&ANCHOR];
                    (p.offset, p.waiting, p.limit)
                } else {
                    let m = &d.pistons[&ANCHOR];
                    (m.offset, m.waiting, m.limit)
                }
            };
            for (offset, stalled, lands) in
                [(2.75, false, 2.0), (2.98, false, 3.0), (2.75, true, 2.75)]
            {
                motor_rpm(&mut w, 16.0);
                start(&mut w, offset, stalled);
                motor_rpm(&mut w, -32.0);
                assert_eq!(read(&w), (lands, false, None), "pulley {pulley}");
                start(&mut w, offset, stalled);
                motor_rpm(&mut w, 0.0);
                assert_eq!(read(&w), (lands, false, None), "pulley {pulley}");
                start(&mut w, offset, stalled);
                motor_rpm(&mut w, 16.0);
                assert_eq!(read(&w), (offset, false, None), "from a stop");
            }
        }
    }

    /// `MechanicalBearingBlockEntity.tick` at the bearing's own turn: the speed its motor gave it
    /// earlier in the same tick is the one its angle steps at, and a motor ticking after it is
    /// heard in the next.
    #[test]
    fn a_bearings_angle_steps_at_its_turn_with_the_speed_it_has_by_then() {
        for (motor_first, angle) in [(true, 4.8), (false, 0.0)] {
            let mut w = motor_and("create:mechanical_bearing", &[("facing", "up")]);
            let mut order = [(SHAFT_MOTOR, 10), (ANCHOR, 11)];
            if !motor_first {
                order.reverse();
            }
            for (pos, state) in order {
                w.block_changed(0, pos, 0, state);
            }
            let running = Windmill {
                blocks: vec![([0, 1, 0], 1)],
                sails: 0,
                clockwise: true,
                kind: BearingKind::Mechanical,
                turn: crate::bearing::Turn {
                    since: 9,
                    ..Default::default()
                },
                stalled: false,
                extras: Default::default(),
                hinge: None,
            };
            w.bearing_assembled(0, ANCHOR, running);
            let mut turns = w.block_entity_ticks(0, 10);
            while let Some(turn) = turns.next(&mut w) {
                if turn == EntityTurn::Anchor(ANCHOR) {
                    assert!(w.dims[0].answer_assembly(Block::MechanicalBearing, ANCHOR));
                    w.bearing_ticked(0, ANCHOR, 10);
                }
            }
            let turn = w.dims[0].windmills[&ANCHOR].turn;
            assert_eq!((turn.since, turn.rpm), (10, 16.0));
            assert!((turn.angle - angle).abs() < 1e-3, "{turn:?}");
            w.tick(0, &mut Vec::new());
            w.dims[0].bearing_checks.clear();
            // With no flag the engine steps it, with no turn for the host.
            let mut turns = w.block_entity_ticks(0, 11);
            assert_eq!(turns.next(&mut w), None);
            let turn = w.dims[0].windmills[&ANCHOR].turn;
            assert!((turn.angle - angle - 4.8).abs() < 1e-3, "{turn:?}");
        }
    }

    /// `CartAssemblerBlockEntity.tick` in ticker order with the rest.
    #[test]
    fn a_cart_assembler_ticks_at_its_own_turn() {
        let names = [
            ("create:depot", vec![]),
            (
                "create:cart_assembler",
                vec![
                    ("backwards", "false"),
                    ("powered", "false"),
                    ("rail_type", "powered_rail"),
                    ("shape", "east_west"),
                ],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (near, at, far) = ([0, 64, 0], [1, 64, 0], [2, 64, 0]);
        for (pos, state) in [(far, 10), (at, 11), (near, 10)] {
            w.block_changed(0, pos, 0, state);
        }
        assert_eq!(
            walk_turns(&mut w),
            [
                EntityTurn::Depot(far),
                EntityTurn::CartAssembler(at),
                EntityTurn::Depot(near)
            ]
        );
    }

    #[test]
    fn a_flagged_anchor_assembles_at_its_own_turn_in_ticker_order() {
        // `LinearActuatorBlockEntity.tick`, `MechanicalBearingBlockEntity.tick`,
        // `ClockworkBearingBlockEntity.tick` and `GantryCarriageBlockEntity.tick` answer
        // `assembleNextTick` inside their own tick: each flagged anchor gets its turn where its
        // ticker stands, registered here from east to west; an unflagged one gets none.
        let names = [
            (
                "create:mechanical_piston",
                vec![
                    ("axis_along_first", "true"),
                    ("facing", "east"),
                    ("state", "retracted"),
                ],
            ),
            ("create:mechanical_bearing", vec![("facing", "up")]),
            ("create:windmill_bearing", vec![("facing", "up")]),
            ("create:clockwork_bearing", vec![("facing", "up")]),
            ("create:rope_pulley", vec![("horizontal_axis", "x")]),
            ("create:elevator_pulley", vec![("facing", "north")]),
            (
                "create:gantry_carriage",
                vec![("axis_along_first", "false"), ("facing", "up")],
            ),
            (
                "create:sticky_mechanical_piston",
                vec![
                    ("axis_along_first", "true"),
                    ("facing", "east"),
                    ("state", "retracted"),
                ],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let at = |i: i32| [7 - i, 64, 0];
        for i in 0..8 {
            w.block_changed(0, at(i), 0, 10 + i as u32);
        }
        let d = &mut w.dims[0];
        d.piston_checks.push(at(0));
        d.bearing_checks.push(at(1));
        d.windmill_assemble.push(at(2));
        d.lifts.clock_checks.push(at(3));
        d.lifts.pulley_checks.push(at(4));
        d.lifts.elevator_clicks.push(at(5));
        d.gantry_assemble.push(at(6));
        let assemblies: Vec<EntityTurn> = walk_turns(&mut w)
            .into_iter()
            .filter(|t| matches!(t, EntityTurn::Anchor(_)))
            .collect();
        assert_eq!(
            assemblies,
            (0..7)
                .map(|i| EntityTurn::Anchor(at(i)))
                .collect::<Vec<_>>()
        );
        assert!(w.dims[0].answer_assembly(Block::MechanicalBearing, at(1)));
        assert!(!w.dims[0].answer_assembly(Block::MechanicalBearing, at(1)));
        assert!(!w.dims[0].assembles_next_tick(Block::StickyMechanicalPiston, at(7)));
    }

    /// The shared walk for `ticks` entity turns, ticking each ejector as its block entity does:
    /// its kinetic base (the walk's), then the depot behaviour it extends, then its own tick.
    fn walk_ejectors(w: &mut CreateWorld, ticks: usize) {
        for _ in 0..ticks {
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(turn) = turns.next(w) {
                match turn {
                    EntityTurn::Ejector(p) => {
                        w.tick_depot(0, p, false);
                        let speed = w.speed(0, p).unwrap_or(0.0);
                        let Some(mut e) = w.dims[0].ejectors.remove(&p) else {
                            continue;
                        };
                        e.tick(p, crate::kinetics::Dir::East, speed, &mut EmptyArc);
                        w.dims[0].ejectors.insert(p, e);
                    }
                    EntityTurn::Depot(p) => {
                        w.tick_depot(0, p, false);
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn an_idle_ejector_winds_down_once_the_walk_turns_it() {
        // e2-ejector-idle-wind-up: a motor turns an ejector whose plate was left open; the
        // motor's speed is set the tick after it is placed, as a player scrolls it.
        let names = [
            ("create:creative_motor", vec![("facing", "south")]),
            (
                "create:weighted_ejector",
                vec![("facing", "east"), ("waterlogged", "false")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, e) = ([0, 8, -1], [0, 8, 0]);
        let mut events = Vec::new();
        // One block a tick, as the case places them: the motor ticks (and generates) before
        // the ejector, registered after it, takes its first turn.
        w.block_changed(0, motor, 0, 10);
        walk_ejectors(&mut w, 1);
        w.tick(0, &mut events);
        w.block_changed(0, e, 0, 11);
        walk_ejectors(&mut w, 1);
        w.tick(0, &mut events);
        // 16 rpm one block ahead: `getWindUpSpeed` is 16/256 a tick from its first turn. Java's
        // tick 2 shows the plate retracting at 0.9375 and tick 10 at 0.4375 after nine turns.
        assert_eq!(w.speed(0, e), Some(16.0));
        assert_eq!(
            w.dims[0].ejectors[&e].state,
            crate::ejector::State::Retracting
        );
        assert_eq!(w.dims[0].ejectors[&e].lid.value, 0.9375);
        walk_ejectors(&mut w, 8);
        assert_eq!(w.dims[0].ejectors[&e].lid.value, 0.4375);
        // Sixteen turns of winding bring it down; the next turn charges it, as Java's tick 19
        // (charged) shows.
        walk_ejectors(&mut w, 9);
        assert_eq!(w.dims[0].ejectors[&e].state, crate::ejector::State::Charged);
        assert_eq!(w.dims[0].ejectors[&e].lid.value, 0.0);
    }

    #[test]
    fn a_reloaded_ejector_attaches_after_the_entities_registered_before_it() {
        // Fuzz seed 7804 (shrunk): a motor turns a shaft; an ejector is placed beside it and
        // the world reloads in that tick. `Level.blockEntityTickers` ticks the motor and the
        // shaft first: their `initialize` restores the network (`initFromTE`, `addSilently`),
        // then the ejector's `attachKinetics` joins it and its `updateNetwork` syncs them all.
        let names = [
            ("create:creative_motor", vec![("facing", "south")]),
            (
                "create:shaft",
                vec![("axis", "z"), ("waterlogged", "false")],
            ),
            (
                "create:weighted_ejector",
                vec![("facing", "east"), ("waterlogged", "false")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, shaft, e) = ([0, 8, -2], [0, 8, -1], [0, 8, 0]);
        let settings = Settings {
            motor_rpm: 32.,
            ..Settings::default()
        };
        let mut events = Vec::new();
        // One block a tick; the motor's speed is set the tick after it is placed.
        w.block_changed(0, motor, 0, 10);
        w.tick(0, &mut events);
        w.block_changed(0, shaft, 0, 11);
        w.set_settings(0, motor, 10, settings);
        w.tick(0, &mut events);
        w.block_changed(0, e, 0, 12);
        let saved: Vec<_> = [motor, shaft, e]
            .into_iter()
            .map(|p| (p, w.dims[0].kinetics.saved_state(p)))
            .collect();
        // Java's tick 2: the motor and the shaft saved a network of 2, the motor no stress.
        let size = |s: &Option<crate::kinetics::SavedKineticState>| {
            s.as_ref().and_then(|s| s.network.as_ref()).map(|n| n.size)
        };
        assert_eq!(size(&saved[0].1), Some(2));
        assert_eq!(size(&saved[1].1), Some(2));
        w.column_unloaded(0, 0, -1);
        w.column_unloaded(0, 0, 0);
        w.load_settings(0, [(motor, 32)].into_iter());
        for ((p, saved), state) in saved.into_iter().zip([10, 11, 12]) {
            w.block_loaded(0, p, state);
            if let Some(saved) = saved {
                assert!(w.dims[0].kinetics.restore_state(p, saved));
            }
        }
        walk_ejectors(&mut w, 1);
        w.tick(0, &mut events);
        // Java's tick 3: one network of 3 with the ejector's 2 per rpm, saved by every member.
        for p in [motor, shaft, e] {
            let saved = w.dims[0].kinetics.saved_state(p).unwrap();
            let network = saved.network.unwrap();
            assert_eq!((network.size, network.stress), (3, 64.0), "{p:?}");
            assert_eq!(network.capacity, 524288.0, "{p:?}");
        }
    }

    struct ItemBeltSide;
    impl crate::belt::Surroundings for ItemBeltSide {
        fn ending(&mut self) -> crate::belt::Ending {
            crate::belt::Ending::Blocked
        }
        fn insert(&mut self, _: &crate::belt::Item) -> Option<u8> {
            None
        }
        fn process(
            &mut self,
            _: i32,
            _: &mut crate::belt::Item,
            _: bool,
            _: &crate::belt::Live<'_>,
        ) -> Option<crate::belt::Process> {
            None
        }
    }

    #[test]
    fn empty_belt_inventory_direction_is_saved() {
        let mut w = item_belt_world(32.0);
        assert_eq!(w.block_entity_ticks(0, 0).next(&mut w), None);
        let saved = w.column_belts(0, 0, 0);
        assert_eq!(saved.len(), 1);
        assert!(saved[0].1.positive);
        assert!(saved[0].1.items.is_empty());
    }

    #[test]
    fn empty_belt_direction_is_journaled_once() {
        let mut w = item_belt_world(32.0);
        for c in [[0, 8, 0], [0, 8, -4]] {
            w.dims[0].belts.get_mut(&c).unwrap().items.positive = false;
        }
        w.take_belt_saved_changes(0);
        assert_eq!(w.block_entity_ticks(0, 0).next(&mut w), None);
        assert_eq!(w.take_belt_saved_changes(0), [[0, 8, 0], [0, 8, -4]].into());
        assert_eq!(w.block_entity_ticks(0, 0).next(&mut w), None);
        assert!(w.take_belt_saved_changes(0).is_empty());
    }

    #[test]
    fn moving_belt_journals_current_saved_positions() {
        let mut w = item_belt_world(-32.0);
        let c = [0, 8, 0];
        w.take_belt_saved_changes(0);
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 16, 180, false);
        item.position = 1.4958333;
        w.dims[0].belts.get_mut(&c).unwrap().items =
            crate::belt::Inventory::from_saved(vec![item], false);
        // Java c36 ticks 42-44. No insertion or client notification is needed.
        for expected in [1.4291666, 1.3624998, 1.2958331] {
            let out = w.dims[0].belts.get_mut(&c).unwrap().items.tick(
                5,
                -32.0 / 480.0,
                true,
                &mut ItemBeltSide,
            );
            assert!(!out.changed);
            if out.saved_changed {
                w.belt_inventory_changed(0, c);
            }
            assert_eq!(w.take_belt_saved_changes(0), [c].into());
            assert!(w.take_belt_saved_changes(0).is_empty());
            let saved = w.column_belts(0, 0, 0);
            assert!((saved[0].1.items[0].position - expected).abs() < 0.000001);
        }
        let out = w.dims[0]
            .belts
            .get_mut(&c)
            .unwrap()
            .items
            .tick(5, 0.0, true, &mut ItemBeltSide);
        assert!(!out.saved_changed);
    }

    #[test]
    fn loaded_belt_moves_on_its_first_inventory_tick() {
        let mut w = item_belt_world(-32.0);
        let c = [0, 8, 0];
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 16, 180, false);
        // Java belt.min.json ticks 41 -> 42: 1.4958333 -> 1.4291666 after reload.
        item.position = 1.4958333;
        item.inserted_at = 1;
        item.inserted_from = Some(crate::kinetics::Dir::Up);
        w.dims[0].belts.get_mut(&c).unwrap().items.add(item);
        let members: Vec<_> = (0..5)
            .map(|z| {
                let p = [0, 8, z];
                (
                    p,
                    w.saved_belt_segment(0, p).unwrap(),
                    w.dims[0].kinetics.saved_state(p).unwrap(),
                )
            })
            .collect();
        let inventory = w.column_belts(0, 0, 0);
        w.column_unloaded(0, 0, 0);
        w.load_belt_items(0, inventory.into_iter());
        for (p, saved, kinetic) in members {
            let state = if saved.index == 0 {
                11
            } else if saved.index == 4 {
                13
            } else {
                12
            };
            w.block_loaded(0, p, state);
            w.restore_belt_segment(0, p, saved);
            assert!(w.dims[0].kinetics.restore_state(p, kinetic));
        }
        assert_eq!(
            w.block_entity_ticks(0, 0).next(&mut w),
            Some(EntityTurn::Belt(c))
        );
        let rpm = w.speed(0, c).unwrap();
        assert_eq!(rpm, -32.0);
        let b = w.dims[0].belts.get_mut(&c).unwrap();
        let speed = crate::belt::direction_aware_speed(rpm, b.segment.facing);
        b.items.tick(5, speed, true, &mut ItemBeltSide);
        assert!((b.items.items[0].position - 1.4291666).abs() < 0.000001);
        assert_eq!(b.items.items[0].inserted_at, 1);
        assert_eq!(
            b.items.items[0].inserted_from,
            Some(crate::kinetics::Dir::Up)
        );
    }

    #[test]
    fn an_empty_turning_belt_turns_once_something_rides_it() {
        let mut w = item_belt_world(32.0);
        assert_eq!(w.block_entity_ticks(0, 0).next(&mut w), None);
        let c = [0, 8, 0];
        let seg = w.dims[0].belts[&c].segment;
        let passengers = &mut w.dims[0].belts.get_mut(&c).unwrap().passengers;
        passengers.open(true);
        assert!(passengers.inside(7, c, seg, c));
        assert_eq!(
            w.block_entity_ticks(0, 0).next(&mut w),
            Some(EntityTurn::Belt(c))
        );
    }

    #[test]
    fn empty_belt_tick_sets_first_stack_order() {
        let mut w = item_belt_world(32.0);
        assert_eq!(w.block_entity_ticks(0, 0).next(&mut w), None);
        let b = w.dims[0].belts.get_mut(&[0, 8, 0]).unwrap();
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 16, 180, false);
        item.position = 1.5 + if b.items.positive { -1.0 } else { 1.0 } / 16.0;
        b.items.add(item);
        let mut phase = w.block_entity_ticks(0, 0);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Belt([0, 8, 0])));
        let b = w.dims[0].belts.get_mut(&[0, 8, 0]).unwrap();
        b.items.tick(
            5,
            crate::belt::direction_aware_speed(32.0, b.segment.facing),
            true,
            &mut ItemBeltSide,
        );
        assert!((b.items.items[0].position - 1.5041667).abs() < 1e-6);
    }

    #[test]
    fn empty_belt_receives_before_its_turn_in_the_same_tick() {
        let mut w = item_belt_world(-32.0);
        let sender = [0, 8, 0];
        let receiver = [0, 8, -4];
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 16, 180, false);
        item.position = 0.01;
        w.dims[0]
            .belts
            .get_mut(&sender)
            .unwrap()
            .items
            .add(item.clone());
        let mut phase = w.block_entity_ticks(0, 0);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Belt(sender)));
        item.position = 4.26; // DirectBeltInputBehaviour's start at the receiving end.
        w.dims[0].belts.get_mut(&receiver).unwrap().items.add(item);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Belt(receiver)));
        let b = w.dims[0].belts.get_mut(&receiver).unwrap();
        b.items.tick(
            4,
            crate::belt::direction_aware_speed(-32.0, b.segment.facing),
            true,
            &mut ItemBeltSide,
        );
        assert!((b.items.items[0].position - 4.1933336).abs() < 1e-6);
        b.items.tick(
            4,
            crate::belt::direction_aware_speed(-32.0, b.segment.facing),
            true,
            &mut ItemBeltSide,
        );
        assert!((b.items.items[0].position - 4.126667).abs() < 1e-6);
    }

    #[test]
    fn belt_receiving_after_its_turn_waits_until_next_tick() {
        let mut w = item_belt_world(-32.0);
        let receiver = [0, 8, -4];
        let mut phase = w.block_entity_ticks(0, 0);
        // Both empty controllers already took their turns.
        assert_eq!(phase.next(&mut w), None);
        let mut item = crate::belt::Item::new("minecraft:iron_ingot", 16, 180, false);
        item.position = 4.26;
        w.dims[0].belts.get_mut(&receiver).unwrap().items.add(item);
        assert_eq!(phase.next(&mut w), None);
        assert!(w.dims[0].belts[&receiver].items.items.is_empty());
        let mut phase = w.block_entity_ticks(0, 0);
        assert_eq!(phase.next(&mut w), Some(EntityTurn::Belt(receiver)));
        let b = w.dims[0].belts.get_mut(&receiver).unwrap();
        b.items.tick(4, -32.0 / 480.0, true, &mut ItemBeltSide);
        assert!((b.items.items[0].position - 4.1933336).abs() < 1e-6);
    }

    #[test]
    fn pulley_switch_keeps_driven_network_capacity() {
        // BeltBlock.useItemOn -> KineticBlockEntity.switchToBlockState.
        // Issue #24 Java: middle -> pulley keeps 32 rpm and 524288 capacity.
        let belt = |part| {
            (
                "create:belt",
                vec![("facing", "south"), ("slope", "horizontal"), ("part", part)],
            )
        };
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            belt("start"),
            belt("middle"),
            belt("end"),
            belt("pulley"),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let mut events = Vec::new();
        let middle = [0, 8, 1];
        for (p, id) in [
            ([-1, 8, 0], 10),
            ([0, 8, 0], 11),
            (middle, 12),
            ([0, 8, 2], 13),
        ] {
            w.block_changed(0, p, 0, id);
        }
        transport_walk(&mut w);
        w.tick(0, &mut events);
        w.set_motor(0, [-1, 8, 0], 32.0);
        for _ in 0..40 {
            w.tick(0, &mut events);
        }
        w.switching_block_state(0, middle, 14);
        w.block_changed(0, middle, 12, 14);
        // `BeltBlockEntity.clearKineticInformation` drops the segment's controller, so its next
        // tick runs `initBelt` again.
        transport_walk(&mut w);
        for _ in 0..100 {
            w.tick(0, &mut events);
            assert_eq!(w.speed(0, middle), Some(32.0));
            assert_eq!(w.dims[0].kinetics.network(middle).unwrap().2, 524288.0);
        }
    }

    #[test]
    fn motor_same_block_state_lifecycle() {
        // Java issue #13: north 32 -> south 32 keeps -32; changing axes clears
        // kinetic information without reinitializing the surviving motor entity.
        let names = ["north", "south", "west"];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names
                .iter()
                .map(|f| ("create:creative_motor", [("facing", *f)].into_iter())),
        ));
        let p = [0, 8, 1];
        let mut events = Vec::new();
        w.block_changed(0, p, 0, 10);
        w.tick(0, &mut events);
        w.set_motor(0, p, 32.0);
        w.tick(0, &mut events);
        assert_eq!(w.speed(0, p), Some(-32.0));
        w.block_changed(0, p, 10, 11);
        w.set_motor(0, p, 32.0);
        w.tick(0, &mut events);
        assert_eq!(w.speed(0, p), Some(-32.0));
        w.block_changed(0, p, 11, 12);
        w.tick(0, &mut events);
        assert_eq!(w.speed(0, p), Some(0.0));
        assert_eq!(w.dims[0].kinetics.network(p).unwrap().2, 0.0);
    }

    #[test]
    fn wrenched_shaft_leaves_network_immediately() {
        // Issue #14's Java checkpoints: size 3 at 73, size 2 at 75/77/79.
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            (
                "create:gearshift",
                vec![("axis", "x"), ("powered", "false")],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:shaft", vec![("axis", "z")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let motor = [0, 8, 0];
        let shaft = [2, 8, 0];
        let mut events = Vec::new();
        for tick in 0..160 {
            match tick {
                0 => w.block_changed(0, motor, 0, 10),
                1 => {
                    w.set_motor(0, motor, 32.0);
                }
                3 => w.block_changed(0, [1, 8, 0], 0, 11),
                4 => w.block_changed(0, shaft, 0, 12),
                74 => {
                    w.switching_block_state(0, shaft, 13);
                    assert_eq!(
                        w.dims[0].kinetics.network_membership(motor).unwrap().1,
                        2,
                        "immediately after switch"
                    );
                    w.block_changed(0, shaft, 12, 13);
                }
                _ => {}
            }
            w.tick(0, &mut events);
            if tick >= 4 {
                let expected = if tick < 74 { 3 } else { 2 };
                assert_eq!(
                    w.dims[0].kinetics.network_membership(motor).unwrap().1,
                    expected,
                    "after tick {tick}"
                );
            }
        }
    }

    #[test]
    fn wrench_reactivates_surviving_motor() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            ["north", "south"]
                .into_iter()
                .map(|f| ("create:creative_motor", [("facing", f)].into_iter())),
        ));
        let p = [0, 8, 1];
        let mut events = Vec::new();
        w.block_changed(0, p, 0, 10);
        w.tick(0, &mut events);
        w.set_motor(0, p, 32.0);
        w.tick(0, &mut events);
        w.switching_block_state(0, p, 11);
        w.block_changed(0, p, 10, 11);
        assert_eq!(w.speed(0, p), Some(-32.0));
        w.tick(0, &mut events);
        assert_eq!(w.speed(0, p), Some(32.0));
        assert_eq!(w.motor_setting(0, p), Some(32.0));
    }

    #[test]
    fn a_drain_replaced_by_another_block_of_create_s_is_gone() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:item_drain", vec![]),
            ("create:andesite_funnel", vec![("facing", "up")]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let (drain, funnel) = (2, 3);
        let pos = [0, 64, 0];
        let gold = ("minecraft:gold_ingot".to_owned(), 9);
        for (new, cleared) in [(funnel, false), (0, false), (funnel, true), (0, true)] {
            w.block_changed(0, pos, 0, drain);
            let d = w.dims[0].drains.get_mut(&pos).unwrap();
            let side = crate::kinetics::Dir::North;
            assert_eq!(crate::drain::insert(d, &gold.0, gold.1, side, &[]), 9);
            if cleared {
                w.clear_content(0, pos, true);
            }
            w.block_changed(0, pos, drain, new);
            assert!(!w.dims[0].drains.contains_key(&pos));
            let drops = std::mem::take(&mut w.dims[0].drain_drops);
            let want = (!cleared).then(|| (pos, gold.0.clone(), gold.1));
            assert_eq!(drops, Vec::from_iter(want), "{new} {cleared}");
            w.block_changed(0, pos, new, 0);
            assert!(w.dims[0].drain_drops.is_empty());
        }
    }

    /// `p1-press-depot-start-tick`: gold ingots land on a depot under a press turned at 64 rpm
    /// (8 cycle ticks a tick). The depot starts the press in tick 31 and presses one ingot at
    /// the head's lowest point in tick 46, whichever was placed first: Java's press moves at its
    /// own turn (`PressingBehaviour.tick` in the level's block-entity order), so after tick 31 it
    /// is at `Ticks` 8 when the depot ticks before it and at 0 when it ticks first (it then
    /// reaches 120 in tick 46 before the depot asks).
    #[test]
    fn a_press_moves_at_its_turn_in_the_block_entity_order() {
        use crate::press::{self, Step};
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "south")]),
            ("create:mechanical_press", vec![("facing", "north")]),
            ("create:depot", vec![("waterlogged", "false")]),
        ];
        let (motor, press_state, depot_state) = (2, 3, 4);
        let (depot, at, motor_at) = ([0, 8, 0], [0, 10, 0], [0, 10, -1]);
        let world = |depot_first: bool| {
            let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
            let mut w = CreateWorld::new(table);
            let blocks = if depot_first {
                [(depot, depot_state), (at, press_state)]
            } else {
                [(at, press_state), (depot, depot_state)]
            };
            for (p, state) in blocks {
                w.block_changed(0, p, 0, state);
            }
            w.block_changed(0, motor_at, 0, motor);
            let settings = Settings {
                motor_rpm: -64.0,
                ..Settings::default()
            };
            w.set_settings(0, motor_at, motor, settings);
            w.tick(0, &mut Vec::new());
            assert_eq!(press::tick_speed(w.speed(0, at).unwrap()), 8);
            w.depot_put(0, depot, Some(crate::depot::Held::new(0, false)));
            w
        };
        // One level tick: the depot's turn (its arrived stack starts the press, or is pressed)
        // and the running press's, in the walk's order. Whether the depot pressed.
        let level_tick = |w: &mut CreateWorld| {
            let mut pressed = false;
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(turn) = turns.next(w) {
                match turn {
                    EntityTurn::Depot(p) if w.tick_depot(0, p, false) => {
                        let speed = w.speed(0, at).unwrap();
                        let p = w.dims[0].presses[&at];
                        let held = w.dims[0].depots.get_mut(&depot).unwrap().as_mut().unwrap();
                        match press::depot_step(held, &p, speed, true) {
                            Step::Start => {
                                let p = w.dims[0].presses.get_mut(&at).unwrap();
                                p.start(press::Mode::Belt);
                            }
                            Step::Process => pressed = true,
                            Step::Wait => {}
                        }
                    }
                    EntityTurn::Press(p) => {
                        w.tick_press(0, p);
                    }
                    _ => {}
                }
            }
            pressed
        };
        for (depot_first, ticks) in [(true, 8), (false, 0)] {
            let mut w = world(depot_first);
            assert!(!level_tick(&mut w), "tick 31: started");
            assert_eq!(
                w.dims[0].presses[&at].ticks, ticks,
                "depot first: {depot_first}"
            );
            let pressed = (32..=50).find(|_| level_tick(&mut w));
            assert_eq!(pressed, Some(46), "depot first: {depot_first}");
        }
    }

    /// `p2-saw-depot-turn`: a stripped oak log cut by an upward saw at 48 rpm goes onto the
    /// depot it turns toward in the tick it leaves the saw, and Create's depot, placed after the
    /// saw, moves it 0.125 on in that same tick: the saw hands it over at its own turn in the
    /// level's block-entity order, before the depot's.
    #[test]
    fn a_saw_hands_its_results_on_at_its_turn_in_the_block_entity_order() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:mechanical_saw",
                vec![
                    ("axis_along_first", "true"),
                    ("facing", "up"),
                    ("flipped", "false"),
                ],
            ),
            ("create:depot", vec![("waterlogged", "false")]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let (saw, depot) = ([0, 8, 0], [1, 8, 0]);
        w.block_changed(0, saw, 0, 2);
        w.block_changed(0, depot, 0, 3);
        w.dims[0].saws.insert(saw, crate::saw::Saw::default());
        assert_eq!(
            walk_turns(&mut w),
            [EntityTurn::Saw(saw), EntityTurn::Depot(depot)]
        );
    }

    /// Create: a controller holding 8 cobblestone leaves its inventory for its removal to spill
    /// when a wheel goes and takes it (`CrushingWheelControllerBlock.onRemove`,
    /// `ItemHelper.dropContents`).
    #[test]
    fn a_removed_crushing_wheel_controller_hands_its_inventory_to_its_removal() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:crushing_wheel_controller",
            vec![("facing", "down"), ("valid", "true")],
        )];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let at = [0, 8, 0];
        w.block_changed(0, at, 0, 2);
        let (c, _) = w.dims[0].crushers.get_mut(&at).unwrap();
        crate::crusher::intake(c, "minecraft:cobblestone", 8, Some(250));
        w.block_changed(0, at, 2, 0);
        let removed = &w.dims[0].removed_inventories[&at];
        assert_eq!(removed.len(), crate::processing::INVENTORY_SLOTS);
        let cobblestone = crate::processing::Stack::new("minecraft:cobblestone", 8);
        assert_eq!(removed[0], Some(cobblestone));
        assert!(removed[1..].iter().all(Option::is_none));
    }

    /// Create: an upward saw cutting an oak log leaves its inventory for its removal to spill
    /// when it is broken (`SawBlockEntity.destroy`, `ItemHelper.dropContents`).
    #[test]
    fn a_broken_saw_hands_its_inventory_to_its_removal() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:mechanical_saw",
            vec![
                ("axis_along_first", "false"),
                ("facing", "up"),
                ("flipped", "false"),
            ],
        )];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let at = [0, 8, 0];
        w.block_changed(0, at, 0, 2);
        let log = crate::processing::Stack::new("minecraft:oak_log", 1);
        let partway = crate::processing::Stack {
            progress: Some(crate::sequenced::Progress {
                id: "x:cut".into(),
                step: 1,
            }),
            ..crate::processing::Stack::new("x:incomplete", 1)
        };
        for stack in [log, partway] {
            let mut s = crate::saw::Saw::default();
            s.insert(0, stack.clone(), &[], true);
            w.dims[0].saws.insert(at, s);
            w.block_changed(0, at, 2, 0);
            let removed = &w.dims[0].removed_inventories[&at];
            assert_eq!(removed[0], Some(stack));
            assert!(removed[1..].iter().all(Option::is_none));
            w.block_changed(0, at, 0, 2);
        }
    }

    #[test]
    fn gauges_change_only_when_their_network_does() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            (
                "create:stressometer",
                vec![("facing", "up"), ("axis_along_first", "true")],
            ),
            (
                "create:speedometer",
                vec![("facing", "up"), ("axis_along_first", "true")],
            ),
            ("create:mechanical_press", vec![("facing", "east")]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let (motor, stress, speed, press) = (2, 3, 4, 5);
        w.block_changed(0, [0, 64, 0], 0, motor);
        w.block_changed(0, [1, 64, 0], 0, stress);
        w.block_changed(0, [2, 64, 0], 0, speed);
        w.tick(0, &mut Vec::new());
        let mut changed = w.take_gauge_changes(0);
        changed.sort();
        assert_eq!(changed, [[1, 64, 0], [2, 64, 0]]);
        assert!(
            crate::gauge::speed_dial(16.0, &crate::config::Server::default())
                == w.dims[0].gauges[&[2, 64, 0]].shown.dial
        );
        assert_eq!(w.dims[0].gauges[&[1, 64, 0]].shown.dial, 0.0);
        // A press joins: the stressometer reads its stress, the speedometer is unchanged.
        w.block_changed(0, [3, 64, 0], 0, press);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.take_gauge_changes(0), [[1, 64, 0]]);
        assert!(w.dims[0].gauges[&[1, 64, 0]].shown.dial > 0.0);
        // Steady: nothing.
        w.tick(0, &mut Vec::new());
        assert!(w.take_gauge_changes(0).is_empty());
        w.block_changed(0, [1, 64, 0], stress, 0);
        assert!(!w.dims[0].gauges.contains_key(&[1, 64, 0]));
    }

    #[test]
    fn gauges_reset_comparators_when_their_source_stops() {
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            (
                "create:speedometer",
                vec![("facing", "up"), ("axis_along_first", "true")],
            ),
            (
                "create:stressometer",
                vec![("facing", "up"), ("axis_along_first", "true")],
            ),
            ("create:mechanical_press", vec![("facing", "east")]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        for (x, state) in [2, 3, 4, 5].into_iter().enumerate() {
            w.block_changed(0, [x as i32, 64, 0], 0, state);
            w.tick(0, &mut Vec::new());
        }
        // Java: 16 rpm gives ceil(.24 * 14) = 4; press stress / motor capacity
        // is 128 / 262144, giving comparator 1.
        for (x, expected) in [(1, 4), (2, 1)] {
            assert_eq!(
                crate::gauge::analog_output(w.dims[0].gauges[&[x, 64, 0]].shown.dial),
                expected
            );
        }
        w.take_gauge_changes(0);
        w.block_changed(0, [0, 64, 0], 2, 0);
        w.tick(0, &mut Vec::new());
        for x in [1, 2] {
            assert_eq!(
                crate::gauge::analog_output(w.dims[0].gauges[&[x, 64, 0]].shown.dial),
                0
            );
        }
        let mut changed = w.take_gauge_changes(0);
        changed.sort();
        assert_eq!(changed, [[1, 64, 0], [2, 64, 0]]);
    }

    #[test]
    fn worlds_solve_on_change_and_pay_nothing_when_steady() {
        let mut w = world();
        let (shaft_x, motor_east, casing) = (2, 5, 7);
        assert!(!w.table.is_kinetic(0) && !w.table.is_kinetic(casing));
        // Vanilla changes miss at once.
        w.block_changed(0, [5, 5, 5], 0, 1);
        assert_eq!(w.tick(0, &mut Vec::new()).0, SolveStats::default());
        w.block_changed(0, [0, 64, 0], 0, motor_east);
        w.block_changed(0, [1, 64, 0], 0, shaft_x);
        let mut e = Vec::new();
        assert_eq!(w.tick(0, &mut e).0.components, 1);
        assert_eq!(w.speed(0, [1, 64, 0]), Some(16.0));
        assert_eq!(
            w.tick(0, &mut e).0,
            SolveStats::default(),
            "steady: no work"
        );
        // The motor's speed setting re-solves it.
        w.set_settings(
            0,
            [0, 64, 0],
            motor_east,
            Settings {
                motor_rpm: 64.0,
                ..Settings::default()
            },
        );
        w.tick(0, &mut e);
        assert_eq!(w.speed(0, [1, 64, 0]), Some(64.0));
        // Breaking the motor stops the shaft.
        w.block_changed(0, [0, 64, 0], motor_east, 0);
        w.tick(0, &mut e);
        assert_eq!(w.speed(0, [1, 64, 0]), Some(0.0));
    }

    #[test]
    fn scrolling_a_motor_skips_zero_and_saves_with_its_column() {
        let mut w = world();
        let motor_east = 5;
        w.block_changed(0, [1, 64, 1], 0, motor_east);
        assert_eq!(
            w.scroll_motor(0, [1, 64, 1], -16),
            Some(-1.0),
            "16 down 16 skips 0"
        );
        assert_eq!(w.scroll_motor(0, [1, 64, 1], 1), Some(1.0));
        assert_eq!(w.scroll_motor(0, [1, 64, 1], 1000), Some(256.0));
        assert_eq!(w.scroll_motor(0, [2, 64, 1], 1), None, "no motor there");
        // The value board: row 0 turns it counter to its axis, column 0 is speed 1.
        use crate::board::Settings as Pick;
        let pick = |row, value| Pick { row, value };
        assert_eq!(w.board_motor(0, [1, 64, 1], pick(0, 0)), Some(-1.0));
        assert_eq!(w.motor_setting(0, [1, 64, 1]), Some(-1.0));
        assert_eq!(w.board_motor(0, [1, 64, 1], pick(1, 256)), Some(256.0));
        assert_eq!(
            w.board_motor(0, [2, 64, 1], pick(1, 1)),
            None,
            "no motor there"
        );
        assert_eq!(w.take_unsaved(0), [(0, 0)]);
        assert_eq!(w.column_settings(0, 0, 0), [([1, 64, 1], 256)]);
        // A reload brings the setting back before the motor is found.
        w.column_unloaded(0, 0, 0);
        assert!(w.column_settings(0, 0, 0).is_empty());
        w.load_settings(0, [([1, 64, 1], 256)].into_iter());
        w.block_changed(0, [1, 64, 1], 0, motor_east);
        w.block_changed(0, [2, 64, 1], 0, 2);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [2, 64, 1]), Some(256.0));
    }

    #[test]
    fn a_pasted_speed_is_the_setting_whatever_the_facing_and_turns_with_it() {
        use crate::board::Settings as Pick;
        use crate::kinetics::Dir;
        // `KineticScrollValueBehaviour.getValueSettings` and `setValueSettings`, which a
        // clipboard's `readFromClipboard` calls, never look at the block: its row and value are
        // one setting on a motor of any facing. `CreativeMotorBlockEntity.getGeneratedSpeed`
        // turns that setting by the facing's axis direction (`KineticBlockEntity.convertToDirection`).
        let names: Vec<(&str, Vec<(&str, &str)>)> = Dir::ALL
            .iter()
            .map(|f| {
                (
                    "create:creative_motor",
                    vec![("facing", crate::copycat::dir_name(*f))],
                )
            })
            .collect();
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let motors: Vec<(Dir, [i32; 3])> = Dir::ALL
            .into_iter()
            .enumerate()
            .map(|(i, f)| (f, [i as i32 * 4, 64, 0]))
            .collect();
        for (i, (_, pos)) in motors.iter().enumerate() {
            w.block_changed(0, *pos, 0, 10 + i as u32);
        }
        w.tick(0, &mut Vec::new());
        let setting = |w: &CreateWorld, pos| w.motor_setting(0, pos).map(|rpm| rpm as i32);
        let pick = |row, value| Pick { row, value };
        // Copied from a motor set to 32 in each orientation: the row is clockwise whatever way
        // that motor turns.
        for &(_, pos) in &motors {
            assert_eq!(w.board_motor(0, pos, pick(1, 32)), Some(32.0));
            let copied = crate::board::kinetic_settings(setting(&w, pos).unwrap());
            assert_eq!(copied, pick(1, 32));
        }
        // `Dir::ALL`'s order (down, up, north, south, west, east): a facing against its axis
        // turns the other way.
        let axis = [-1.0, 1.0, -1.0, 1.0, -1.0, 1.0];
        let paste = |w: &mut CreateWorld, row: i32, value: i32| {
            let speed = value.max(1) as f32;
            let setting = if row == 0 { -speed } else { speed };
            for &(_, pos) in &motors {
                let pasted = w.board_motor(0, pos, pick(row, value));
                assert_eq!(pasted, Some(setting), "{pos:?}");
            }
            w.tick(0, &mut Vec::new());
            for (&(facing, pos), axis) in motors.iter().zip(axis) {
                assert_eq!(w.motor_setting(0, pos), Some(setting), "{facing:?}");
                assert_eq!(w.speed(0, pos), Some(axis * setting), "{facing:?}");
            }
        };
        paste(&mut w, 1, 32);
        // Column 0 is 1 rpm: -1 on the downward-facing motor, +1 on the east-facing one.
        paste(&mut w, 1, 1);
        paste(&mut w, 0, 1);
        paste(&mut w, 1, 0);
        paste(&mut w, 0, 0);
    }

    #[test]
    fn a_removed_deployer_clears_its_cracks() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:deployer",
            vec![("axis_along_first", "false"), ("facing", "down")],
        )];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (pos, at) = ([0, 64, 0], [0, 62, 0]);
        w.block_changed(0, pos, 0, 10);
        let mut d = w.dims[0].deployers[&pos].clone();
        d.breaking = Some((at, 0.5));
        w.set_deployer(0, pos, d);
        w.block_changed(0, pos, 10, 0);
        assert_eq!(w.dims[0].deployer_cracks, [(pos, at)]);
        // One that broke nothing leaves none.
        w.dims[0].deployer_cracks.clear();
        w.block_changed(0, pos, 0, 10);
        w.block_changed(0, pos, 10, 0);
        assert!(w.dims[0].deployer_cracks.is_empty());
    }

    /// `BlockBreakingKineticBlockEntity.invalidate`: a drill or saw that goes takes its cracks
    /// along.
    #[test]
    fn a_removed_breaker_clears_its_cracks() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:mechanical_drill",
                vec![("facing", "east"), ("waterlogged", "false")],
            ),
            ("create:shaft", vec![("axis", "x")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (pos, at) = ([0, 64, 0], [1, 64, 0]);
        let place = |w: &mut CreateWorld| {
            w.block_changed(0, pos, 0, 10);
            w.dims[0].drills.insert(
                pos,
                crate::drill::Breaker {
                    progress: 3,
                    breaking_pos: Some(at),
                    ..Default::default()
                },
            );
        };
        place(&mut w);
        w.block_changed(0, pos, 10, 0);
        assert_eq!(w.dims[0].breaker_cracks, [(pos, at)]);
        assert!(w.dims[0].drills.is_empty());
        // Replaced by another of Create's blocks, which keeps the block entity type.
        w.dims[0].breaker_cracks.clear();
        place(&mut w);
        w.block_changed(0, pos, 10, 11);
        assert_eq!(w.dims[0].breaker_cracks, [(pos, at)]);
        assert!(w.dims[0].drills.is_empty());
        w.dims[0].breaker_cracks.clear();
        w.block_changed(0, pos, 11, 0);
        // Unloaded with its column.
        place(&mut w);
        w.column_unloaded(0, 0, 0);
        assert_eq!(w.dims[0].breaker_cracks, [(pos, at)]);
        assert!(w.dims[0].drills.is_empty());
        w.dims[0].breaker_cracks.clear();
        // One that broke nothing leaves none.
        w.block_changed(0, pos, 0, 10);
        w.block_changed(0, pos, 10, 0);
        assert!(w.dims[0].breaker_cracks.is_empty());
    }

    /// Every drill and saw is a `BlockBreakingKineticBlockEntity`, facing up or not, and ticks
    /// in its block entity's turn.
    #[test]
    fn every_drill_and_saw_is_a_breaker_in_block_entity_order() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:mechanical_drill",
                vec![("facing", "east"), ("waterlogged", "false")],
            ),
            (
                "create:mechanical_saw",
                vec![
                    ("axis_along_first", "true"),
                    ("facing", "up"),
                    ("flipped", "false"),
                ],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [0, 64, 0], 0, 11);
        w.block_changed(0, [2, 64, 0], 0, 10);
        w.block_changed(0, [1, 64, 0], 0, 11);
        assert_eq!(
            walk_turns(&mut w),
            [
                EntityTurn::Saw([0, 64, 0]),
                EntityTurn::Drill([2, 64, 0]),
                EntityTurn::Saw([1, 64, 0]),
            ]
        );
        // A saw keeps its breaker through a change of its block state.
        w.dims[0].drills.get_mut(&[1, 64, 0]).unwrap().progress = 2;
        w.block_changed(0, [1, 64, 0], 11, 11);
        assert_eq!(w.dims[0].drills[&[1, 64, 0]].progress, 2);
    }

    /// Create: a broken deployer leaves its state, its held stack with its damage and components
    /// among it, for its removal to spill (`DeployerBlockEntity.discardPlayer`).
    #[test]
    fn a_removed_deployer_preserves_its_held_stack_for_removal() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:deployer",
            vec![("axis_along_first", "false"), ("facing", "down")],
        )];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [0, 64, 0];
        w.block_changed(0, pos, 0, 10);
        let mut d = w.dims[0].deployers[&pos].clone();
        d.held = Some(("minecraft:shears".to_owned(), 1));
        d.held_damage = 42;
        d.held_components = vec![10, 0, 1, 2];
        w.set_deployer(0, pos, d.clone());
        w.block_changed(0, pos, 10, 0);
        assert_eq!(w.dims[0].removed_deployers.remove(&pos), Some(d));
        // An empty one too: where its fake player stood.
        w.block_changed(0, pos, 0, 10);
        w.block_changed(0, pos, 10, 0);
        assert!(w.dims[0].removed_deployers.contains_key(&pos));
    }

    #[test]
    fn a_motor_s_new_speed_keeps_its_place_on_the_network() {
        // A motor, a gearbox, and a second motor placed facing the first: through the gearbox
        // it turns its own way, so it joins as a member (create-fuzz seed 1294). Scrolled to 156,
        // faster, it takes the network over (`applyNewSpeed`), which needs it to stay the block
        // entity it was, a member, not a block just placed: then the first turns at 156 too.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:gearbox", vec![("axis", "y")]),
            ("create:creative_motor", vec![("facing", "west")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let mut e = Vec::new();
        for (x, state) in [(0, 10), (1, 11), (2, 12)] {
            w.block_changed(0, [x, 0, 0], 0, state);
            w.tick(0, &mut e);
        }
        assert_eq!(w.speed(0, [0, 0, 0]), Some(16.0));
        let fast = Settings {
            motor_rpm: 156.0,
            ..Settings::default()
        };
        w.set_settings(0, [2, 0, 0], 12, fast);
        e.clear();
        w.tick(0, &mut e);
        assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
        assert_eq!(w.speed(0, [0, 0, 0]), Some(156.0));
    }

    #[test]
    fn split_shafts_keep_injected_power_until_their_neighbour_changes() {
        // Java /setblock observes powered=true after tick 1, and false after
        // neighborChanged reads no signal. Player placement chooses power earlier.
        for name in ["create:clutch", "create:gearshift"] {
            let names = [
                (name, vec![("axis", "x"), ("powered", "false")]),
                (name, vec![("axis", "x"), ("powered", "true")]),
            ];
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            for state in [10, 11] {
                w.block_changed(0, [0, 0, 0], 0, state);
                w.tick(0, &mut Vec::new());
                assert!(
                    w.take_redstone(0).is_empty(),
                    "{name}: insertion preserves power"
                );
                assert_eq!(w.state_at(0, [0, 0, 0]), Some(state));
                w.neighbor_changed(0, [0, 0, 0], state);
                let write = w.transmission_neighbor_changed(0, [0, 0, 0], false);
                assert_eq!(write.map(|t| t.state), (state == 11).then_some(10));
                w.block_changed(0, [0, 0, 0], w.state_at(0, [0, 0, 0]).unwrap(), 0);
            }
        }
    }

    #[test]
    fn train_signals_follow_redstone_and_their_type() {
        use crate::network::SignalType;
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:track_signal",
                vec![("powered", "false"), ("type", "entry_signal")],
            ),
            (
                "create:track_signal",
                vec![("powered", "true"), ("type", "entry_signal")],
            ),
            (
                "create:track_signal",
                vec![("powered", "false"), ("type", "cross_signal")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [0, 0, 0], 0, 10);
        assert_eq!(w.take_redstone(0), [[0, 0, 0]], "placed: its power is read");
        let s = w.railway.signals[&crate::network::Place {
            dim: 0,
            pos: [0, 0, 0],
        }];
        assert_eq!((s.kind, s.powered), (SignalType::Entry, false));
        w.block_changed(0, [0, 0, 0], 10, 11);
        assert!(w.take_redstone(0).is_empty());
        assert!(
            w.railway.signals[&crate::network::Place {
                dim: 0,
                pos: [0, 0, 0]
            }]
                .powered
        );
        w.neighbor_changed(0, [0, 0, 0], 11);
        assert_eq!(w.take_redstone(0), [[0, 0, 0]], "a neighbour changed");
        assert_eq!(w.powered(11), Some(true));
        w.block_changed(0, [0, 0, 0], 11, 12);
        assert_eq!(
            w.railway.signals[&crate::network::Place {
                dim: 0,
                pos: [0, 0, 0]
            }]
                .kind,
            SignalType::Cross
        );
        w.block_changed(0, [0, 0, 0], 12, 0);
        assert!(w.railway.signals.is_empty());
    }

    #[test]
    fn depot_motion_survives_cold_load() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [("create:depot", std::iter::empty())].into_iter(),
        ));
        let pos = [0, 8, 5];
        w.block_changed(0, pos, 0, 10);
        w.depot_put(
            0,
            pos,
            Some(crate::depot::Held::put_by_player(
                90,
                false,
                crate::depot::Side::West,
            )),
        );
        for _ in 0..9 {
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(EntityTurn::Depot(p)) = turns.next(&mut w) {
                w.tick_depot(0, p, false);
            }
        }
        let saved = w.saved_depot(0, pos).unwrap();
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, pos, 10);
        w.restore_depot(0, pos, saved.clone());
        assert_eq!(w.saved_depot(0, pos), Some(saved));
        for expected in [0.48592162, 0.48944122, 0.49208093] {
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(EntityTurn::Depot(p)) = turns.next(&mut w) {
                w.tick_depot(0, p, false);
            }
            assert!(
                (w.saved_depot(0, pos).unwrap().held.unwrap().position - expected).abs()
                    < 0.0000001
            );
        }
        w.restore_depot(
            0,
            pos,
            crate::depot::SavedDepot {
                held: None,
                incoming: Vec::new(),
            },
        );
        assert_eq!(w.saved_depot(0, pos).unwrap().held, None);
    }

    #[test]
    fn an_incoming_stack_slides_in_and_joins_as_in_java() {
        // Issue #202, seed 126: an ejector holds one iron ingot at the centre; a handler puts
        // 16 more on at tick 81 (`new TransportedItemStack(stack)`: position 0, from above).
        // Java keeps them in `incoming` and shows them at these positions on ticks 82 to 89;
        // at tick 90 they join the held stack, 17 at 0.5.
        use crate::depot::{Arrival, Held, Incoming};
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [("create:depot", std::iter::empty())].into_iter(),
        ));
        let pos = [0, 8, 0];
        w.block_changed(0, pos, 0, 10);
        w.depot_put(0, pos, Some(Held::new(180, false)));
        let motion = Held {
            position: 0.0,
            ..Held::new(37, false)
        };
        w.depot_add_incoming(
            0,
            pos,
            Incoming {
                item: "minecraft:iron_ingot".into(),
                count: 16,
                motion,
            },
        );
        let java = [
            0.125, 0.21875, 0.2890625, 0.34179688, 0.38134766, 0.41101074, 0.43325806, 0.44994354,
        ];
        for expected in java {
            assert!(w.tick_incoming(0, pos, |_| false).is_empty());
            assert_eq!(w.depot_incoming(0, pos)[0].motion.position, expected);
        }
        // Saved with it (`Incoming`) and back.
        let saved = w.saved_depot(0, pos).unwrap();
        assert_eq!(saved.incoming.len(), 1);
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, pos, 10);
        w.restore_depot(0, pos, saved.clone());
        assert_eq!(w.saved_depot(0, pos), Some(saved));
        // Tick 90: within 1/16, it arrives onto the held stack.
        assert_eq!(
            w.tick_incoming(0, pos, |_| false),
            [Arrival::Onto {
                item: "minecraft:iron_ingot".into(),
                count: 16
            }]
        );
        assert!(w.depot_incoming(0, pos).is_empty());
        // With nothing held, an arriving stack is the held one, motion and all.
        w.depot_put(0, pos, None);
        w.depot_add_incoming(
            0,
            pos,
            Incoming {
                item: "minecraft:gold_ingot".into(),
                count: 2,
                motion: Held::new(5, false),
            },
        );
        w.depot_add_incoming(
            0,
            pos,
            Incoming {
                item: "minecraft:iron_ingot".into(),
                count: 3,
                motion: Held::new(9, false),
            },
        );
        assert_eq!(
            w.tick_incoming(0, pos, |_| false),
            [
                Arrival::Held {
                    item: "minecraft:gold_ingot".into(),
                    count: 2
                },
                Arrival::Onto {
                    item: "minecraft:iron_ingot".into(),
                    count: 3
                }
            ]
        );
        assert_eq!(w.dims[0].depots[&pos].unwrap().angle, 5);
        // A removed depot's incoming stacks drop (`destroy`).
        w.depot_add_incoming(
            0,
            pos,
            Incoming {
                item: "minecraft:iron_ingot".into(),
                count: 4,
                motion,
            },
        );
        w.block_changed(0, pos, 10, 0);
        assert_eq!(
            w.dims[0].depot_drops,
            [(pos, "minecraft:iron_ingot".to_string(), 4)]
        );
        assert!(w.dims[0].depot_incoming.is_empty());
    }

    #[test]
    fn a_depot_ticks_only_while_its_stack_slides() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:depot", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [0, 0, 0], 0, 10);
        assert_eq!(
            w.take_depot_changes(0),
            [[0, 0, 0]],
            "placed: clients see it"
        );
        assert!(w.dims[0].sliding.is_empty(), "an empty depot does nothing");
        let held = crate::depot::Held::put_by_player(0, false, crate::depot::Side::East);
        w.depot_put(0, [0, 0, 0], Some(held));
        assert_eq!(w.take_depot_changes(0), [[0, 0, 0]]);
        let mut ticks = 0;
        while !w.dims[0].sliding.is_empty() {
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(EntityTurn::Depot(p)) = turns.next(&mut w) {
                w.tick_depot(0, p, false);
            }
            ticks += 1;
        }
        assert!((5..30).contains(&ticks), "{ticks}");
        let at = w.dims[0].depots[&[0, 0, 0]].unwrap();
        assert!(0.5 - at.position <= 1.0 / 512.0);
        assert!(
            w.take_depot_changes(0).is_empty(),
            "arriving is no change to send"
        );
        w.column_unloaded(0, 0, 0);
        assert!(w.dims[0].depots.is_empty());
    }

    struct BeltBreakGround<'a, F>(&'a mut CreateWorld, F);

    impl<F: FnMut(&mut CreateWorld, BeltBreak)> crate::belt::BreakWorld for BeltBreakGround<'_, F> {
        fn take_breaks(&mut self) -> Vec<[i32; 3]> {
            std::mem::take(&mut self.0.dims[0].belt_breaks)
        }
        fn segment(&self, pos: [i32; 3]) -> Option<crate::belt::Segment> {
            self.0
                .state_at(0, pos)
                .and_then(|s| self.0.table.belt_segment(s))
        }
        fn replace(&mut self, b: BeltBreak) {
            (self.1)(self.0, b);
        }
    }

    #[test]
    fn a_belt_turns_as_one_and_breaks_as_create_s_does() {
        let belt = |part: &'static str| {
            (
                "create:belt",
                vec![
                    ("facing", "east"),
                    ("slope", "horizontal"),
                    ("part", part),
                    ("casing", "false"),
                    ("waterlogged", "false"),
                ],
            )
        };
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            belt("start"),
            belt("middle"),
            belt("end"),
            ("create:creative_motor", vec![("facing", "south")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        // A belt east along x from 0 to 2; its pulleys turn on z. A motor north of the start
        // faces south into it.
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [1, 0, 0], 0, 11);
        w.block_changed(0, [2, 0, 0], 0, 12);
        w.block_changed(0, [0, 0, -1], 0, 13);
        // A start pulley presents its shaft even before the belt has a controller.
        assert!(w.dims[0].belt_of.is_empty());
        assert!(w.has_shaft_towards(0, [0, 0, 0], crate::kinetics::Dir::North));
        assert!(!w.has_shaft_towards(0, [0, 0, 0], crate::kinetics::Dir::East));
        assert!(!w.has_shaft_towards(0, [1, 0, 0], crate::kinetics::Dir::North));
        transport_walk(&mut w);
        assert_eq!(w.dims[0].belts[&[0, 0, 0]].chain.len(), 3);
        assert_eq!(w.dims[0].belt_of[&[2, 0, 0]], [0, 0, 0]);
        w.tick(0, &mut Vec::new());
        // The motor turns the start's pulley; the segments carry it to the end.
        let start = w.speed(0, [0, 0, 0]).unwrap();
        assert!(start != 0.0);
        assert_eq!(w.speed(0, [1, 0, 0]), Some(start));
        assert_eq!(w.speed(0, [2, 0, 0]), Some(start));
        // Breaking the middle: the start and end become shafts (they are pulleys).
        w.block_changed(0, [1, 0, 0], 11, 0);
        assert!(w.dims[0].belts.is_empty());
        let mut breaks = Vec::new();
        crate::belt::break_cascade(&mut BeltBreakGround(
            &mut w,
            |w: &mut CreateWorld, b: BeltBreak| {
                breaks.push(b);
                let old = w.dims[0].states[&b.pos];
                w.block_changed(0, b.pos, old, 0);
            },
        ));
        assert_eq!(breaks.len(), 2);
        assert!(
            breaks
                .iter()
                .all(|b| b.shaft == Some(crate::kinetics::Axis::Z))
        );
    }

    #[test]
    fn belt_break_cascade_reaches_far_pulley_before_returning() {
        let names = ["start", "middle", "end"].map(|part| {
            (
                "create:belt",
                vec![
                    ("facing", "south"),
                    ("slope", "horizontal"),
                    ("part", part),
                    ("casing", "false"),
                    ("waterlogged", "false"),
                ],
            )
        });
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names
                .iter()
                .map(|(n, p)| (*n, p.iter().copied()))
                .chain(std::iter::once((
                    "create:shaft",
                    [("axis", "x")].iter().copied(),
                ))),
        ));
        for z in 0..3 {
            w.block_changed(0, [0, 8, z], 0, 10 + z as u32);
        }
        transport_walk(&mut w);
        w.block_changed(0, [0, 8, 0], 10, 0);
        crate::belt::break_cascade(&mut BeltBreakGround(
            &mut w,
            |w: &mut CreateWorld, b: BeltBreak| {
                let old = w.dims[0].states[&b.pos];
                assert_eq!(b.shaft, (b.pos[2] == 2).then_some(crate::kinetics::Axis::X));
                w.block_changed(0, b.pos, old, if b.shaft.is_some() { 13 } else { 0 });
            },
        ));
        // Java cascade.min.json: tick 101 has air at z=1, shaft(axis=x) at z=2.
        assert!(!w.dims[0].states.contains_key(&[0, 8, 1]));
        assert_eq!(w.dims[0].states.get(&[0, 8, 2]), Some(&13));
        assert!(w.dims[0].belt_breaks.is_empty());
    }

    #[test]
    fn belt_break_cascade_continues_through_an_intermediate_pulley() {
        let names = ["start", "pulley", "middle", "end"].map(|part| {
            (
                "create:belt",
                vec![
                    ("facing", "south"),
                    ("slope", "horizontal"),
                    ("part", part),
                    ("casing", "false"),
                    ("waterlogged", "false"),
                ],
            )
        });
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names
                .iter()
                .map(|(n, p)| (*n, p.iter().copied()))
                .chain(std::iter::once((
                    "create:shaft",
                    [("axis", "x")].iter().copied(),
                )))
                .chain(std::iter::once((
                    "create:creative_motor",
                    [("facing", "east")].iter().copied(),
                ))),
        ));
        for z in 0..4 {
            w.block_changed(0, [0, 8, z], 0, if z == 1 { 12 } else { 10 + z as u32 });
        }
        w.block_changed(0, [-1, 8, 0], 0, 15);
        transport_walk(&mut w);
        w.tick(0, &mut Vec::new());
        // Putting a shaft into the middle changes its part, without removing the belt.
        w.switching_block_state(0, [0, 8, 1], 11);
        w.block_changed(0, [0, 8, 1], 12, 11);
        assert!(w.dims[0].belt_breaks.is_empty());
        w.block_changed(0, [0, 8, 0], 10, 0);
        crate::belt::break_cascade(&mut BeltBreakGround(
            &mut w,
            |w: &mut CreateWorld, b: BeltBreak| {
                let old = w.dims[0].states[&b.pos];
                assert_eq!(
                    b.shaft,
                    matches!(b.pos[2], 1 | 3).then_some(crate::kinetics::Axis::X)
                );
                w.block_changed(0, b.pos, old, if b.shaft.is_some() { 14 } else { 0 });
            },
        ));
        // Java c23pulley.json, tick 101: air, shaft(axis=x), air, shaft(axis=x).
        assert!(!w.dims[0].states.contains_key(&[0, 8, 0]));
        assert_eq!(w.dims[0].states.get(&[0, 8, 1]), Some(&14));
        assert!(!w.dims[0].states.contains_key(&[0, 8, 2]));
        assert_eq!(w.dims[0].states.get(&[0, 8, 3]), Some(&14));
        assert!(w.dims[0].belt_breaks.is_empty());
    }

    #[test]
    fn belt_break_cascade_skips_segments_already_removed_in_same_tick() {
        let names = ["start", "middle", "pulley", "end"].map(|part| {
            (
                "create:belt",
                vec![
                    ("facing", "south"),
                    ("slope", "horizontal"),
                    ("part", part),
                    ("casing", "false"),
                    ("waterlogged", "false"),
                ],
            )
        });
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names
                .iter()
                .map(|(n, p)| (*n, p.iter().copied()))
                .chain(std::iter::once((
                    "create:shaft",
                    [("axis", "x")].iter().copied(),
                )))
                .chain(std::iter::once((
                    "create:creative_motor",
                    [
                        ("facing", "south"),
                        ("slope", "horizontal"),
                        ("part", "start"),
                    ]
                    .iter()
                    .copied(),
                ))),
        ));
        let (start, middle, pulley, end, shaft, motor) = (10, 11, 12, 13, 14, 15);
        for (z, state) in [start, middle, pulley, pulley, end].into_iter().enumerate() {
            w.block_changed(0, [0, 8, z as i32], 0, state);
        }
        transport_walk(&mut w);
        w.block_changed(0, [0, 8, 1], middle, 0);
        w.block_changed(0, [0, 8, 2], pulley, 0);
        w.block_changed(0, [0, 8, 0], start, motor);
        w.switching_block_state(0, [0, 8, 3], middle);
        w.block_changed(0, [0, 8, 3], pulley, middle);
        crate::belt::break_cascade(&mut BeltBreakGround(
            &mut w,
            |w: &mut CreateWorld, b: BeltBreak| {
                let old = w.dims[0].states.get(&b.pos).copied().unwrap_or(0);
                w.block_changed(0, b.pos, old, if b.shaft.is_some() { shaft } else { 0 });
            },
        ));
        assert_eq!(w.dims[0].states.get(&[0, 8, 0]), Some(&motor));
        assert!(!w.dims[0].states.contains_key(&[0, 8, 1]));
        assert!(!w.dims[0].states.contains_key(&[0, 8, 2]));
        assert!(!w.dims[0].states.contains_key(&[0, 8, 3]));
        assert_eq!(w.dims[0].states.get(&[0, 8, 4]), Some(&shaft));
        assert!(w.dims[0].belt_breaks.is_empty());
        assert!(w.table.belt_segment(motor).is_none());
    }

    #[test]
    fn a_sloped_belt_turns_as_one_across_its_diagonal_segments() {
        let belt = |part: &'static str| {
            (
                "create:belt",
                vec![
                    ("facing", "east"),
                    ("slope", "upward"),
                    ("part", part),
                    ("casing", "false"),
                    ("waterlogged", "false"),
                ],
            )
        };
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            belt("start"),
            belt("middle"),
            belt("end"),
            ("create:creative_motor", vec![("facing", "south")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        // Up east: each segment one over and one up from the last.
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [1, 1, 0], 0, 11);
        w.block_changed(0, [2, 2, 0], 0, 12);
        w.block_changed(0, [0, 0, -1], 0, 13);
        transport_walk(&mut w);
        assert_eq!(w.dims[0].belts[&[0, 0, 0]].chain.len(), 3);
        w.tick(0, &mut Vec::new());
        let start = w.speed(0, [0, 0, 0]).unwrap();
        assert!(start != 0.0);
        assert_eq!(w.speed(0, [1, 1, 0]), Some(start));
        assert_eq!(w.speed(0, [2, 2, 0]), Some(start));
    }

    #[test]
    fn ghost_only_network_keeps_cached_size_after_expiry() {
        loaded_handle_cache(false);
    }

    #[test]
    fn loaded_valve_first_tick_expiry_clears_capacity() {
        loaded_handle_cache(true);
    }

    fn loaded_handle_cache(valve: bool) {
        let name = if valve {
            "create:copper_valve_handle"
        } else {
            "create:hand_crank"
        };
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [(name, [("facing", "up")].into_iter())].into_iter(),
        ));
        let pos = [0, 8, 0];
        w.block_changed(0, pos, 0, 10);
        w.tick(0, &mut Vec::new());
        if valve {
            assert!(w.use_valve(0, pos, false, 1));
        } else {
            assert!(w.turn_crank(0, pos, false));
        }
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        while valve && w.saved_handle(0, pos).unwrap().in_use > 1 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        let handle = w.saved_handle(0, pos).unwrap();
        let kinetic = w.dims[0].kinetics.saved_state(pos).unwrap();
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, pos, 10);
        w.restore_handle(0, pos, handle);
        assert!(w.dims[0].kinetics.restore_state(pos, kinetic));
        for _ in 0..handle.in_use {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        // Create issue #45: super.tick enrolls before expiry, so remove resets the cache.
        assert_eq!(w.dims[0].kinetics.network(pos).unwrap().2, 0.0);
        if !valve {
            assert!(w.turn_crank(0, pos, true));
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
            // Create issue #43: no ghost tick recalculates the retained 256 capacity.
            let net = w.dims[0]
                .kinetics
                .saved_state(pos)
                .unwrap()
                .network
                .unwrap();
            assert_eq!((net.capacity, net.size), (256.0, 2));
            assert_eq!(w.dims[0].kinetics.network_membership(pos).unwrap().1, 1);
        }
    }

    #[test]
    fn crank_use_survives_cold_load() {
        cold_handle_load(false);
    }

    #[test]
    fn valve_use_survives_cold_load() {
        cold_handle_load(true);
    }

    fn cold_handle_load(valve: bool) {
        let table = || {
            StateTable::new(
                10,
                [
                    ("create:hand_crank", [("facing", "up")].into_iter()),
                    ("create:copper_valve_handle", [("facing", "up")].into_iter()),
                ]
                .into_iter(),
            )
        };
        let id = if valve { 11 } else { 10 };
        {
            for back in [false, true] {
                let pos = [0, 8, 0];
                let mut w = CreateWorld::new(table());
                w.block_loaded(0, pos, id);
                if valve {
                    assert!(w.use_valve(0, pos, back, -45));
                } else {
                    assert!(w.turn_crank(0, pos, back));
                }
                w.tick_cranks(0);
                w.tick(0, &mut Vec::new());
                let saved = w.saved_handle(0, pos).unwrap();
                assert_eq!(saved.in_use, if valve { 6 } else { 9 });
                let kinetic = w.dims[0].kinetics.saved_state(pos).unwrap();
                let rpm = if back ^ valve { -32.0 } else { 32.0 };
                assert_eq!(w.dims[0].kinetics.generated(pos), Some(rpm));
                w.column_unloaded(0, 0, 0);
                w.block_loaded(0, pos, id);
                w.restore_handle(0, pos, saved);
                w.dims[0].kinetics.restore_state(pos, kinetic);
                assert_eq!(w.dims[0].kinetics.generated(pos), Some(rpm));
                assert_eq!(w.saved_handle(0, pos), Some(saved));
                w.tick(0, &mut Vec::new());
                assert_eq!(w.speed(0, pos), Some(rpm));
                let network = w.dims[0]
                    .kinetics
                    .saved_state(pos)
                    .unwrap()
                    .network
                    .unwrap();
                assert_eq!(network.capacity, 256.0);
                // Java getSize counts the old object and the fresh object; the
                // cached size remains 1 until a changed network total causes sync.
                assert_eq!(network.size, 1);
                assert_eq!(w.dims[0].kinetics.network_membership(pos).unwrap().1, 2);
                for _ in 1..saved.in_use {
                    w.tick_cranks(0);
                    w.tick(0, &mut Vec::new());
                }
                assert_eq!(w.dims[0].kinetics.generated(pos), Some(rpm));
                w.tick_cranks(0);
                w.tick(0, &mut Vec::new());
                assert_eq!(w.dims[0].kinetics.generated(pos), Some(0.0));
                if valve {
                    assert!(
                        w.use_valve(0, pos, false, 45),
                        "Java does not save cooldown"
                    );
                }
            }
        }
    }

    #[test]
    fn a_turned_crank_drives_for_ten_ticks() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:hand_crank",
                vec![("facing", "west"), ("waterlogged", "false")],
            ),
            ("create:shaft", vec![("axis", "x")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        // Facing west, hanging from the block to its east: the shaft at x + 1.
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [1, 0, 0], 0, 11);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(0.0));
        assert!(w.turn_crank(0, [0, 0, 0], false));
        w.tick(0, &mut Vec::new());
        // convertToDirection(32, west): -32 along x.
        assert_eq!(w.speed(0, [1, 0, 0]), Some(-32.0));
        for _ in 0..9 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        assert_eq!(
            w.speed(0, [1, 0, 0]),
            Some(-32.0),
            "still turning at tick 9"
        );
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(0.0), "stopped after 10 ticks");
        assert!(!w.turn_crank(0, [1, 0, 0], false), "a shaft is no crank");
    }

    #[test]
    fn interaction_journals_include_immediate_handle_rotation() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:copper_valve_handle", [("facing", "up")].into_iter()),
                ("create:shaft", [("axis", "y")].into_iter()),
            ]
            .into_iter(),
        ));
        let (handle, shaft) = ([0, 8, 0], [0, 7, 0]);
        w.block_changed(0, shaft, 0, 11);
        w.block_changed(0, handle, 0, 10);
        w.tick(0, &mut Vec::new());
        w.take_handle_changes(0);
        w.dims[0].kinetics.take_saved_changes();
        // An unrelated interaction can publish a newly placed, stationary shaft.
        let idle = [8, 8, 0];
        w.block_changed(0, idle, 0, 11);
        assert!(
            w.dims[0]
                .kinetics
                .saved_state(idle)
                .unwrap()
                .needs_speed_update
        );
        w.dims[0].kinetics.take_saved_changes();
        w.tick(0, &mut Vec::new());
        assert!(
            !w.dims[0]
                .kinetics
                .saved_state(idle)
                .unwrap()
                .needs_speed_update
        );
        assert!(w.dims[0].kinetics.take_saved_changes().contains(&idle));
        // ValveHandleBlockEntity.activate calls updateGeneratedRotation before returning.
        assert!(w.use_valve(0, handle, false, 90));
        assert_eq!(w.saved_handle(0, handle).unwrap().in_use, 12);
        assert_eq!(w.speed(0, shaft), Some(32.0));
        assert!(w.take_handle_changes(0).contains(&handle));
        let changed = w.dims[0].kinetics.take_saved_changes();
        assert!(changed.contains(&handle) && changed.contains(&shaft));
    }

    #[test]
    fn recoloured_valve_retains_entity_and_driven_shaft() {
        let names = [
            "create:copper_valve_handle",
            "create:red_valve_handle",
            "create:white_valve_handle",
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names
                .iter()
                .map(|n| (*n, [("facing", "up")].into_iter()))
                .chain(std::iter::once((
                    "create:shaft",
                    [("axis", "y")].into_iter(),
                ))),
        ));
        let (handle, shaft) = ([0, 8, 0], [0, 7, 0]);
        w.block_changed(0, shaft, 0, 13);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, handle, 0, 10);
        w.tick(0, &mut Vec::new());
        // Issue #21 Java trace: sneaking use of 41 degrees generates -32 RPM.
        assert!(w.use_valve(0, handle, true, 41));
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(-32.0));
        w.block_changed(0, handle, 10, 11);
        for _ in 0..38 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        w.block_changed(0, handle, 11, 12);
        for _ in 0..70 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        // HandCrankBlockEntity.tick expires, but clearKineticInformation did not
        // detach the old shaft. Java retains its speed, source and sequence.
        assert_eq!(w.dims[0].handles[&handle].saved.in_use, 0);
        assert_eq!(w.speed(0, shaft), Some(-32.0));
        assert_eq!(w.dims[0].kinetics.sequence_limit(shaft, false), Some(41.0));
    }

    fn assert_recoloured_valve_reload(backwards: bool) {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:shaft", [("axis", "y")].into_iter()),
                ("create:copper_valve_handle", [("facing", "up")].into_iter()),
                ("create:red_valve_handle", [("facing", "up")].into_iter()),
            ]
            .into_iter(),
        ));
        let positions = [[0, 7, 0], [0, 8, 0], [0, 6, 0]];
        for (p, state) in positions.into_iter().zip([10, 11, 10]) {
            w.block_changed(0, p, 0, state);
            w.tick(0, &mut Vec::new());
        }
        assert!(w.use_valve(0, positions[1], backwards, -180));
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, positions[1], 11, 12);
        let handle = w.saved_handle(0, positions[1]).unwrap();
        let saved = positions.map(|p| w.dims[0].kinetics.saved_state(p).unwrap());
        // KineticBlockEntity.write after clearKineticInformation keeps Sequence,
        // but writes Speed:0 and no Source/Network on the recoloured entity.
        assert_eq!(saved[1].speed, 0.0);
        assert_eq!(saved[1].source, None);
        assert_eq!(saved[1].network, None);
        assert!(saved[1].sequence.is_some());
        w.column_unloaded(0, 0, 0);
        for ((p, state), kinetic) in positions.into_iter().zip([10, 12, 10]).zip(saved) {
            w.block_loaded(0, p, state);
            if p == positions[1] {
                w.restore_handle(0, p, handle);
            }
            assert!(w.dims[0].kinetics.restore_state(p, kinetic));
        }
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(
            w.dims[0].kinetics.sequence_limit(positions[2], false),
            Some(180.0)
        );
        // Java issue #69 checkpoint 223: the handle is the root at +/-32 RPM.
        assert_eq!(
            w.speed(0, positions[0]),
            Some(if backwards { 32.0 } else { -32.0 })
        );
        assert_eq!(
            w.dims[0].kinetics.saved_state(positions[1]).unwrap().source,
            None
        );
        assert_eq!(
            w.dims[0]
                .kinetics
                .saved_state(positions[0])
                .unwrap()
                .source
                .unwrap(),
            positions[1]
        );
    }

    #[test]
    fn recoloured_valve_reload_restores_forward_source_tree() {
        assert_recoloured_valve_reload(false);
    }

    #[test]
    fn recoloured_valve_reload_restores_reverse_source_tree() {
        assert_recoloured_valve_reload(true);
    }

    #[test]
    fn valve_same_tick_reload_keeps_owned_sequence() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [("create:copper_valve_handle", [("facing", "up")].into_iter())].into_iter(),
        ));
        let p = [0, 8, 0];
        w.block_changed(0, p, 0, 10);
        w.tick(0, &mut Vec::new());
        assert!(w.use_valve(0, p, false, -180));
        let handle = w.saved_handle(0, p).unwrap();
        let kinetic = w.dims[0].kinetics.saved_state(p).unwrap();
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, p, 10);
        w.restore_handle(0, p, handle);
        w.dims[0].kinetics.restore_state(p, kinetic);
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(
            w.dims[0]
                .kinetics
                .saved_state(p)
                .unwrap()
                .sequence
                .unwrap()
                .0
                .value,
            180.0
        );
    }

    #[test]
    fn valve_load_uses_serialized_sequence_even_when_it_disagrees_with_angle() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:copper_valve_handle", [("facing", "up")].into_iter()),
                ("create:red_valve_handle", [("facing", "up")].into_iter()),
                ("create:creative_motor", [("facing", "up")].into_iter()),
            ]
            .into_iter(),
        ));
        let p = [0, 8, 0];
        w.block_changed(0, p, 0, 10);
        w.tick(0, &mut Vec::new());
        assert!(w.use_valve(0, p, false, 180));
        let handle = w.saved_handle(0, p).unwrap();
        let mut kinetic = w.dims[0].kinetics.saved_state(p).unwrap();
        // KineticBlockEntity.read reads Sequence independently of angleInput/InUse.
        for sequence in [
            Some((
                crate::kinetics::Context {
                    distance: true,
                    value: 73.0,
                    run: 9,
                },
                -2.5,
            )),
            None,
        ] {
            kinetic.sequence = sequence;
            w.column_unloaded(0, 0, 0);
            w.block_loaded(0, p, 10);
            w.restore_handle(0, p, handle);
            assert!(w.dims[0].kinetics.restore_state(p, kinetic));
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
            w.block_changed(0, p, 10, 11);
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
            // An external source changes this owner's speed; Java setSpeed does
            // not recalculate the saved Sequence from the valve's angleInput.
            w.block_changed(0, [0, 7, 0], 0, 12);
            w.set_settings(
                0,
                [0, 7, 0],
                12,
                Settings {
                    motor_rpm: 64.0,
                    ..Default::default()
                },
            );
            w.tick(0, &mut Vec::new());
            assert_eq!(w.speed(0, p), Some(64.0));
            assert_eq!(
                w.dims[0].kinetics.saved_state(p).unwrap().sequence,
                sequence
            );
        }
    }

    #[test]
    fn a_valve_handle_turns_by_its_angle_then_cools_down() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:red_valve_handle",
                vec![("facing", "west"), ("waterlogged", "false")],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:creative_motor", vec![("facing", "west")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [1, 0, 0], 0, 11);
        w.tick(0, &mut Vec::new());
        assert!(w.value_box_active(0, [0, 0, 0]));
        assert!(w.use_valve(0, [0, 0, 0], false, 45));
        assert!(!w.value_box_active(0, [0, 0, 0]));
        assert!(!w.use_valve(0, [0, 0, 0], false, 45), "not while it turns");
        w.tick(0, &mut Vec::new());
        // HandCrankBlockEntity.getGeneratedSpeed: 32 in its facing's direction.
        assert_eq!(w.speed(0, [1, 0, 0]), Some(-32.0));
        // Every valve handle has the copper one's capacity (8 su/RPM).
        assert_eq!(
            w.dims[0].kinetics.network([1, 0, 0]).map(|n| n.2),
            Some(8.0 * 32.0)
        );
        for _ in 0..6 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        assert_eq!(w.speed(0, [1, 0, 0]), Some(-32.0), "45° takes 5 ticks, +2");
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(0.0), "stopped after 7");
        assert!(
            w.value_box_active(0, [0, 0, 0]),
            "cooldown does not hide the box"
        );
        // HandCrankBlockEntity.tick clears the valve's Sequence at expiry (issue #19).
        assert_eq!(w.dims[0].kinetics.sequence_limit([0, 0, 0], false), None);
        assert_eq!(
            w.dims[0].kinetics.saved_state([0, 0, 0]).unwrap().sequence,
            None
        );
        // The cooldown: 4, counted from the tick it stopped.
        for _ in 0..3 {
            assert!(!w.use_valve(0, [0, 0, 0], true, 45), "cooling down");
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        assert!(
            w.use_valve(0, [0, 0, 0], true, 45),
            "turns again, backwards"
        );
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(32.0));
        for _ in 0..7 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        // Something else turning it: a motor at the shaft's far end.
        for _ in 0..4 {
            w.tick_cranks(0);
            w.tick(0, &mut Vec::new());
        }
        w.block_changed(0, [2, 0, 0], 0, 12);
        w.tick(0, &mut Vec::new());
        assert_ne!(w.speed(0, [1, 0, 0]), Some(0.0));
        assert!(
            !w.use_valve(0, [0, 0, 0], false, 45),
            "driven by another source"
        );
        assert!(!w.use_valve(0, [1, 0, 0], false, 45), "a shaft is no valve");
    }

    #[test]
    fn sliding_doors_that_open_or_close_are_noted() {
        let door = |open: &'static str| {
            (
                "create:train_door",
                vec![
                    ("facing", "north"),
                    ("half", "lower"),
                    ("hinge", "left"),
                    ("open", open),
                    ("powered", "false"),
                    ("visible", "true"),
                ],
            )
        };
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![door("false"), door("true")];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [0, 0, 0], 10, 11);
        w.block_changed(0, [0, 0, 0], 11, 11);
        w.block_changed(0, [0, 0, 0], 11, 0);
        w.block_changed(0, [5, 0, 0], 0, 11);
        assert_eq!(
            w.dims[0].door_changes,
            [[0, 0, 0], [5, 0, 0]].map(|pos| crate::door::Change {
                pos,
                was_open: false,
                was_powered: false,
            }),
            "opened, and placed open; placed closed, the same state and removal are not changes"
        );
        assert_eq!(
            w.dims[0].doors_placed,
            [[0, 0, 0], [5, 0, 0]],
            "each placed door looks at redstone once"
        );
        assert!(w.dims[0].kinetics.is_empty(), "a door is no kinetic block");
    }

    #[test]
    fn a_direct_shaft_write_does_not_run_placement_selection() {
        let names = [
            (
                "create:steam_engine",
                vec![("face", "wall"), ("facing", "south")],
            ),
            ("create:shaft", vec![("axis", "x")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let engine = [0, 64, 0];
        let shaft = [0, 64, 2];
        w.block_changed(0, engine, 0, 10);
        assert!(w.shaft_changes(0).is_empty());
        w.block_changed(0, shaft, 0, 11);
        assert!(w.shaft_changes(0).is_empty());
        assert_eq!(w.state_at(0, shaft), Some(11));
    }

    #[test]
    fn an_engine_on_a_boiler_powers_the_shaft_in_front() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true")],
            ),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "south"),
                    ("waterlogged", "false"),
                ],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:powered_shaft", vec![("axis", "x")]),
            ("create:blaze_burner", vec![("blaze", "seething")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (tank, engine, shaft) = ([0, 0, 0], [0, 0, 1], [0, 0, 3]);
        w.block_changed(0, [0, -1, 0], 0, 14);
        w.block_changed(0, tank, 0, 10);
        w.block_changed(0, shaft, 0, 12);
        // On the tank's south side, pointing south: its shaft two blocks on.
        w.block_changed(0, engine, 0, 11);
        assert_eq!(w.engine_at(0, engine), Some(crate::kinetics::Dir::South));
        w.evaluate_boilers(0);
        assert_eq!(w.dims[0].boilers[&tank].engines, vec![engine]);
        assert_eq!(w.shaft_changes(0), vec![(shaft, true)]);
        w.block_changed(0, shaft, 12, 13);
        assert_eq!(w.take_heat_checks(0), vec![(tank, 1)]);
        w.set_boiler_heat(0, tank, &[2.0]);
        assert!(w.take_heat_checks(0).is_empty());
        // A neighbour update of the tank, from any side, reads no heat (only `updateShape` from
        // below does).
        w.neighbor_changed(0, tank, 10);
        assert!(w.take_heat_checks(0).is_empty());
        w.tick(0, &mut Vec::new());
        assert_eq!(
            w.speed(0, shaft),
            Some(0.0),
            "a one-block tank is too small to boil"
        );
        assert_eq!(w.dims[0].shaft_engine.get(&shaft), Some(&engine));
        // As a 2x2x2 tank, a seething burner and 20 mB a tick: level 2, full efficiency.
        w.dims[0].boilers.get_mut(&tank).unwrap().size = 8;
        let supply_before = w.dims[0].boilers[&tank].data.gathered_supply;
        assert_eq!(
            w.simulate_fill_boiler(0, tank, crate::tank::Fluid::Water, 100),
            Some(100)
        );
        assert_eq!(
            w.simulate_fill_boiler(0, tank, crate::tank::Fluid::Lava, 100),
            Some(0)
        );
        assert_eq!(w.dims[0].boilers[&tank].data.gathered_supply, supply_before);

        assert_eq!(
            w.fill_boiler(0, tank, crate::tank::Fluid::Water, 100),
            Some(100)
        );
        assert_eq!(
            w.fill_boiler(0, tank, crate::tank::Fluid::Lava, 100),
            Some(0)
        );
        assert_eq!(
            w.fill_boiler(0, [5, 0, 0], crate::tank::Fluid::Water, 1),
            None
        );
        w.tick_boilers(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(64.0));
        // The burner goes out: the engine stops. Its own change reads no heat; the tank above
        // it is told through `FluidTankBlock.updateShape` from below.
        w.block_changed(0, [0, -1, 0], 14, 0);
        assert!(w.take_heat_checks(0).is_empty());
        // From a side or above, or from a tank block below it, the heat isn't read either.
        use crate::kinetics::Dir;
        w.tank_shape_updated(0, tank, Dir::North, false);
        w.tank_shape_updated(0, tank, Dir::Up, false);
        w.tank_shape_updated(0, tank, Dir::Down, true);
        assert!(w.take_heat_checks(0).is_empty());
        // Told twice before the boiler ticks (or while the server is frozen): kept once.
        w.tank_shape_updated(0, tank, Dir::Down, false);
        w.tank_shape_updated(0, tank, Dir::Down, false);
        assert_eq!(w.dims[0].boiler_heat_checks, [tank]);
        assert_eq!(w.take_heat_checks(0), vec![(tank, 1)]);
        w.set_boiler_heat(0, tank, &[]);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(0.0));
        w.set_boiler_heat(0, tank, &[2.0]);
        // Broken: the boiler goes, the shaft is a plain one again.
        w.block_changed(0, engine, 11, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(0.0));
        w.evaluate_boilers(0);
        assert!(w.dims[0].boilers.is_empty());
        assert_eq!(w.shaft_changes(0), vec![(shaft, false)]);
        assert!(w.dims[0].shaft_engine.is_empty());
    }

    #[test]
    fn a_whistle_makes_its_tank_a_boiler_and_sounds_while_it_is_heated() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true")],
            ),
            (
                "create:steam_whistle",
                vec![
                    ("facing", "north"),
                    ("powered", "true"),
                    ("size", "small"),
                    ("wall", "false"),
                ],
            ),
            (
                "create:steam_whistle_extension",
                vec![("shape", "single"), ("size", "small")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (tank, whistle) = ([0, 0, 0], [0, 1, 0]);
        w.block_changed(0, tank, 0, 10);
        w.block_changed(0, whistle, 0, 11);
        assert_eq!(w.whistle_at(0, whistle), Some(crate::kinetics::Dir::Down));
        w.evaluate_boilers(0);
        let b = &w.dims[0].boilers[&tank];
        assert_eq!(
            (b.whistles.clone(), b.data.attached_whistles),
            (vec![whistle], 1)
        );
        assert!(b.data.is_active() && b.engines.is_empty());
        assert!(w.take_sound_checks(0).contains(&whistle));
        // Unheated: silent. A passive heater under it: it sounds; its heat changing tells it.
        assert!(!crate::whistle::sounds(true, w.whistle_boiler(0, whistle)));
        w.set_boiler_heat(0, tank, &[crate::steam::PASSIVE_HEAT as f32]);
        assert_eq!(w.take_sound_checks(0), vec![whistle]);
        assert!(crate::whistle::sounds(true, w.whistle_boiler(0, whistle)));
        // An extension placed on it: its pitch is counted again.
        w.block_changed(0, [0, 2, 0], 0, 12);
        assert_eq!(w.dims[0].plumbing.extension_checks, vec![[0, 2, 0]]);
        // The whistle goes: the tank is no boiler, the extension above may fall.
        w.block_changed(0, whistle, 11, 0);
        w.evaluate_boilers(0);
        assert!(w.dims[0].boilers.is_empty());
        assert!(w.dims[0].plumbing.whistles.is_empty());
        assert!(w.dims[0].plumbing.extension_checks.contains(&[0, 2, 0]));
    }

    #[test]
    fn valve_pointer_cold_load_and_saved_change_journal() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [(
                "create:fluid_valve",
                [("facing", "up"), ("enabled", "true")].into_iter(),
            )]
            .into_iter(),
        ));
        let pos = [0, 8, 0];
        w.block_changed(0, pos, 0, 10);
        let saved = crate::fluids::Pointer {
            value: 0.3,
            target: 1.0,
            speed: 0.1,
        };
        w.restore_valve_pointer(0, pos, saved);
        assert_eq!(w.saved_valve_pointer(0, pos), Some(saved));
        w.dims[0].kinetics.take_saved_changes();
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, pos, 10);
        w.restore_valve_pointer(0, pos, saved);
        w.dims[0].kinetics.take_saved_changes();
        assert!(w.tick_fluid_entities(0, |_| Some(true)).is_empty());
        assert_eq!(w.saved_valve_pointer(0, pos).unwrap().value, 0.4);
        assert_eq!(w.dims[0].kinetics.take_saved_changes(), [pos].into());
        assert!(w.dims[0].kinetics.take_saved_changes().is_empty());
        // onSpeedChanged(0) freezes a fully open pointer while targeting zero.
        let stopped = crate::fluids::Pointer {
            value: 1.0,
            target: 0.0,
            speed: 0.0,
        };
        w.restore_valve_pointer(0, pos, stopped);
        w.dims[0].kinetics.take_saved_changes();
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, pos, 10);
        w.restore_valve_pointer(0, pos, stopped);
        w.dims[0].kinetics.take_saved_changes();
        assert!(w.tick_fluid_entities(0, |_| Some(true)).is_empty());
        assert_eq!(w.saved_valve_pointer(0, pos), Some(stopped));
        // The base kinetic tick clears NeedsSpeedUpdate on its first loaded turn.
        assert_eq!(w.dims[0].kinetics.take_saved_changes(), [pos].into());
        assert!(w.tick_fluid_entities(0, |_| Some(true)).is_empty());
        assert!(w.dims[0].kinetics.take_saved_changes().is_empty());
    }

    #[test]
    fn ordinary_pipe_turn_runs_the_earlier_kinetic_base_prefix() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:creative_motor", vec![("facing", "east")]),
                ("create:shaft", vec![("axis", "x")]),
                (
                    "create:fluid_pipe",
                    vec![("east", "true"), ("west", "true")],
                ),
            ]
            .into_iter()
            .map(|(n, p)| (n, p.into_iter())),
        ));
        let drive = [1, 0, 0];
        let pipe = [9, 0, 0];
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, drive, 0, 11);
        w.block_changed(0, pipe, 0, 12);
        w.set_settings(
            0,
            [0, 0, 0],
            10,
            Settings {
                motor_rpm: 64.,
                ..Settings::default()
            },
        );
        w.tick(0, &mut Vec::new());
        w.dims[0].kinetics.change_block_state(
            drive,
            crate::kinetics::Part::shaft(crate::kinetics::Axis::X),
            false,
        );
        assert_eq!(w.speed(0, drive), Some(0.));
        let mut turns = w.block_entity_ticks(0, 0);
        assert_eq!(turns.next(&mut w), Some(EntityTurn::Pipe(pipe)));
        assert_eq!(w.speed(0, drive), Some(64.));
    }

    // Java's reload cases: chase speed at 32 rpm is 0.1, with targets 1/0.
    // Publication after an interaction must include onSpeedChanged's chase, even
    // though the next FluidValveBlockEntity.tick has not moved its value yet.
    fn valve_interaction_reload(rpm: f32, value: f32, target: f32) {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:creative_motor", vec![("facing", "south")]),
                (
                    "create:fluid_valve",
                    vec![
                        ("facing", "down"),
                        ("axis_along_first", "false"),
                        ("enabled", "true"),
                    ],
                ),
            ]
            .into_iter()
            .map(|(n, p)| (n, p.into_iter())),
        ));
        let (motor, valve) = ([0, 8, 1], [0, 8, 2]);
        w.block_changed(0, motor, 0, 10);
        w.block_changed(0, valve, 0, 11);
        w.tick_fluid_entities(0, |_| Some(true));
        w.tick(0, &mut Vec::new());
        w.restore_valve_pointer(
            0,
            valve,
            crate::fluids::Pointer {
                value,
                target: 1.0 - target,
                speed: 0.0,
            },
        );
        w.board_motor(
            0,
            motor,
            crate::board::Settings {
                row: i32::from(rpm >= 0.0),
                value: rpm.abs() as i32,
            },
        );
        w.flush_kinetic_callbacks(0);
        let saved = w.saved_valve_pointer(0, valve).unwrap();
        assert_eq!(
            saved,
            crate::fluids::Pointer {
                value,
                target,
                speed: 0.1
            }
        );
        let kinetics: Vec<_> = [motor, valve]
            .into_iter()
            .map(|p| (p, w.dims[0].kinetics.saved_state(p).unwrap()))
            .collect();
        w.column_unloaded(0, 0, 0);
        w.load_settings(0, [(motor, rpm as i32)].into_iter());
        for (p, state) in [(motor, 10), (valve, 11)] {
            w.block_loaded(0, p, state);
        }
        w.restore_valve_pointer(0, valve, saved);
        for (p, saved) in kinetics {
            w.dims[0].kinetics.restore_state(p, saved);
        }
        assert!(w.tick_fluid_entities(0, |_| Some(true)).is_empty());
        assert!(
            (w.saved_valve_pointer(0, valve).unwrap().value
                - if target == 1.0 { 0.1 } else { 0.9 })
            .abs()
                < 1e-6
        );
    }

    #[test]
    fn valve_placement_interaction_publishes_chase_before_reload() {
        valve_interaction_reload(32.0, 0.0, 1.0);
    }

    #[test]
    fn valve_reversal_interaction_publishes_chase_before_reload() {
        valve_interaction_reload(-32.0, 1.0, 0.0);
    }

    #[test]
    fn valve_chases_on_its_first_kinetic_tick() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:creative_motor", vec![("facing", "south")]),
                (
                    "create:fluid_valve",
                    vec![
                        ("facing", "down"),
                        ("axis_along_first", "false"),
                        ("enabled", "false"),
                    ],
                ),
            ]
            .into_iter()
            .map(|(n, p)| (n, p.into_iter())),
        ));
        let (motor, valve) = ([0, 8, 1], [0, 8, 2]);
        w.block_changed(0, motor, 0, 10);
        w.tick_fluid_entities(0, |_| Some(false));
        w.tick(0, &mut Vec::new());
        w.block_changed(0, valve, 0, 11);
        let setting = Settings {
            motor_rpm: 32.0,
            ..Settings::default()
        };
        w.set_settings(0, motor, 10, setting);
        for tick in 14..=23 {
            let changes = w.tick_fluid_entities(0, |_| Some(false));
            if tick < 23 {
                assert!(changes.is_empty());
            } else {
                assert_eq!(changes, [(valve, true)]);
            }
            w.tick(0, &mut Vec::new());
        }
    }

    #[test]
    fn valves_open_with_their_speed_and_pipes_look_again() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "west")]),
            (
                "create:fluid_valve",
                vec![
                    ("axis_along_first", "false"),
                    ("enabled", "false"),
                    ("facing", "up"),
                ],
            ),
            ("create:hose_pulley", vec![("facing", "north")]),
            ("create:creative_fluid_tank", vec![]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (valve, hose, tank) = ([0, 0, 0], [5, 0, 0], [9, 0, 0]);
        w.block_changed(0, valve, 0, 11);
        assert!(
            !w.dims[0].fluid_transport.changed.is_empty(),
            "a valve is a pipe"
        );
        assert!(w.dims[0].plumbing.valves.contains_key(&valve));
        w.dims[0].plumbing.valve_speed(valve, 32.0);
        assert!(w.dims[0].plumbing.valves[&valve].moving());
        // A hose pulley turns on x (its facing north turned clockwise), its shaft out east.
        w.block_changed(0, hose, 0, 12);
        assert!(w.dims[0].plumbing.hoses.contains_key(&hose));
        let p = crate::parts::parts(
            Block::HosePulley,
            &StateInfo::read([("facing", "north")].into_iter()),
            &Settings::default(),
        );
        assert_eq!(p.map(|p| p.axis), Some(crate::kinetics::Axis::X));
        // A motor east of the hose, facing west into its shaft: the hose is given its speed.
        w.block_changed(0, [6, 0, 0], 0, 10);
        w.tick(0, &mut Vec::new());
        let speeds = std::mem::take(&mut w.dims[0].plumbing.hose_speeds);
        assert!(
            speeds.iter().any(|(p, s)| *p == hose && s.abs() == 16.0),
            "{speeds:?}"
        );
        // Taken by a structure it then refuses to leave with: it turns on.
        assert!(w.dims[0].plumbing.take_hose(hose).is_some());
        w.stand_hose(0, hose);
        assert!(w.dims[0].plumbing.hoses.contains_key(&hose));
        assert_eq!(
            w.dims[0].plumbing.hose_speeds.first(),
            speeds.iter().find(|(p, _)| *p == hose)
        );
        w.block_changed(0, tank, 0, 13);
        assert_eq!(w.dims[0].plumbing.creative.get(&tank), Some(&None));
        w.block_changed(0, tank, 13, 0);
        assert!(w.dims[0].plumbing.creative.is_empty());
    }

    /// `FluidTankBlockEntity.read` of a tank already standing: a print's windows are taken.
    #[test]
    fn a_standing_tank_reads_its_windows() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            ["create:fluid_tank", "create:creative_fluid_tank"]
                .into_iter()
                .map(|n| (n, std::iter::empty())),
        ));
        let blocks = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        for p in blocks {
            w.block_changed(0, p, 0, 10);
            let part = crate::tank::Part {
                controller: p,
                window: false,
                update_connectivity: false,
            };
            w.read_tank(0, p, crate::tank::SavedTank { part, multi: None });
        }
        w.tick_fluid_entities(0, |_| None);
        let (_, m) = w.dims[0].tanks.get(blocks[3]).unwrap();
        assert_eq!((m.width, m.window), (2, false));
        let creative = blocks.map(|[x, y, z]| [x + 5, y, z]);
        for p in creative {
            w.block_changed(0, p, 0, 11);
            w.read_creative_window(0, p, false);
        }
        w.tick_fluid_entities(0, |_| None);
        let (_, m) = w.creative_tank(0, creative[3]).unwrap();
        assert_eq!((m.width, m.window), (2, false));
    }

    #[test]
    fn creative_tanks_join_share_their_fluid_and_split() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_fluid_tank", vec![]),
            ("create:fluid_tank", vec![]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let water = Some(crate::tank::Fluid::Water);
        w.block_changed(0, [1, 0, 0], 0, 10);
        assert!(w.set_creative_fluid(0, [1, 0, 0], water));
        // A fluid tank beside it stays a tank of its own kind.
        w.block_changed(0, [2, 0, 0], 0, 11);
        assert_eq!(w.creative_tank(0, [2, 0, 0]), None);
        for p in [
            [0, 0, 0],
            [0, 0, 1],
            [1, 0, 1],
            [0, 1, 0],
            [1, 1, 0],
            [0, 1, 1],
            [1, 1, 1],
        ] {
            w.block_changed(0, p, 0, 10);
        }
        w.tick_fluid_entities(0, |_| None);
        let (c, m) = w.creative_tank(0, [1, 1, 1]).unwrap();
        assert_eq!((c, m.width, m.height), ([0, 0, 0], 2, 2));
        // The new controller had none: it takes the fluid, and every block gives it.
        assert_eq!(m.tank.fluid, water);
        assert!(w.dims[0].plumbing.creative.values().all(|f| *f == water));
        assert_eq!(w.dims[0].plumbing.creative.len(), 8);
        let saved = w.column_creative_tanks(0, 0, 0);
        assert_eq!(saved.len(), 1);
        // A block printed into it without a fluid gives the tank's, whichever it says.
        for own in [None, Some(crate::tank::Fluid::Lava)] {
            w.read_creative_tank(0, [1, 1, 1], own, None);
            assert!(w.dims[0].plumbing.creative.values().all(|f| *f == water));
        }
        // An empty tank takes what its last block brings.
        assert!(w.set_creative_fluid(0, [0, 0, 0], None));
        w.read_creative_tank(0, [1, 1, 1], water, None);
        assert!(w.dims[0].plumbing.creative.values().all(|f| *f == water));
        // Its controller broken: the rest split and form again, each keeping the fluid.
        w.block_changed(0, [0, 0, 0], 10, 0);
        w.tick_fluid_entities(0, |_| None);
        assert_eq!(w.dims[0].plumbing.creative.len(), 7);
        assert!(w.dims[0].plumbing.creative.values().all(|f| *f == water));
        let shape = w.tank_shape(0, [1, 1, 1]).unwrap();
        assert!(shape.top);
    }

    /// A creative tank with an engine and a whistle on it (`CreativeFluidTankBlockEntity` is a
    /// `FluidTankBlockEntity`), its heaters not read yet: the world, its four blocks, the whistle,
    /// the engine and the engine's powered shaft.
    #[allow(clippy::type_complexity)]
    fn creative_boiler() -> (CreateWorld, [[i32; 3]; 4], [i32; 3], [i32; 3], [i32; 3]) {
        let tank = vec![("bottom", "true"), ("top", "true"), ("shape", "window")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_fluid_tank", tank.clone()),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "south"),
                    ("waterlogged", "false"),
                ],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:powered_shaft", vec![("axis", "x")]),
            (
                "create:steam_whistle",
                vec![("facing", "north"), ("wall", "false"), ("powered", "true")],
            ),
            ("create:fluid_tank", tank),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let square = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        for p in square {
            w.block_changed(0, p, 0, 10);
        }
        w.tick_fluid_entities(0, |_| None);
        let (whistle, engine, shaft) = ([1, 1, 1], [1, 0, 2], [1, 0, 4]);
        w.set_creative_fluid(0, [0, 0, 0], Some(crate::tank::Fluid::Lava));
        w.block_changed(0, shaft, 0, 12);
        w.block_changed(0, engine, 0, 11);
        w.block_changed(0, whistle, 0, 14);
        w.evaluate_boilers(0);
        assert_eq!(w.shaft_changes(0), vec![(shaft, true)]);
        w.block_changed(0, shaft, 12, 13);
        (w, square, whistle, engine, shaft)
    }

    /// A creative tank over a chunk border, a whistle on each side. The far column
    /// alone, saved so, then both in either order: the tank is whole again, its heat read once
    /// both are there.
    #[test]
    fn a_creative_boiler_over_a_chunk_border_is_one_tank_whichever_side_loads_first() {
        type Saved = (
            Vec<([i32; 3], crate::tank::Multi)>,
            Vec<([i32; 3], crate::steam::SavedBoiler)>,
        );
        let (c, far) = ([15, 0, 0], [16, 0, 1]);
        let whistles = [[15, 1, 0], [16, 1, 1]];
        let near = [(c, 10), ([15, 0, 1], 10), (whistles[0], 14)];
        let east = [([16, 0, 0], 10), (far, 10), (whistles[1], 14)];
        let blocks = [near, east];
        let save = |w: &CreateWorld, cx: i32| -> Saved {
            (
                w.column_creative_tanks(0, cx, 0),
                w.column_boilers(0, cx, 0),
            )
        };
        let load = |w: &mut CreateWorld, cx: i32, saved: &Saved| {
            w.load_creative_tanks(0, saved.0.iter().copied());
            w.load_boilers(0, saved.1.iter().copied());
            w.column_loaded(0, cx, 0);
            for (p, state) in blocks[cx as usize] {
                w.block_loaded(0, p, state);
            }
            w.evaluate_boilers(0);
        };
        // One saved before the port made a boiler of it has none on the disk.
        for (boiler_saved, first) in [(true, 0), (true, 1), (false, 0), (false, 1)] {
            let (mut w, ..) = creative_boiler();
            for p in [c, [16, 0, 0], [15, 0, 1], far] {
                w.block_changed(0, p, 0, 10);
            }
            w.tick_fluid_entities(0, |_| None);
            for p in whistles {
                w.block_changed(0, p, 0, 14);
            }
            w.evaluate_boilers(0);
            w.set_boiler_heat(0, c, &[1.0; 4]);
            let mut disk = [save(&w, 0), save(&w, 1)];
            if !boiler_saved {
                disk[0].1.clear();
            }
            w.column_unloaded(0, 0, 0);
            w.column_unloaded(0, 1, 0);
            load(&mut w, 1, &disk[1]);
            assert_eq!(w.creative_tank(0, far).unwrap().0, far);
            disk[1] = save(&w, 1);
            w.column_unloaded(0, 1, 0);
            w.take_heat_checks(0);
            w.dims[0].boiler_saved.clear();

            load(&mut w, first, &disk[first as usize]);
            let early = w.take_heat_checks(0);
            assert!(early.iter().all(|(p, _)| *p != c), "{first}: {early:?}");
            w.take_tank_states(0);
            w.take_unsaved(0);
            load(&mut w, 1 - first, &disk[1 - first as usize]);
            assert_eq!(
                w.creative_tank(0, far).map(|(p, m)| (p, m.width)),
                Some((c, 2))
            );
            assert_eq!(w.creative_tank(0, far), w.creative_tank(0, c));
            assert!(w.take_tank_states(0).contains(&far));
            assert!(!w.dims[0].boilers.contains_key(&far));
            if first == 0 {
                assert!(w.take_unsaved(0).contains(&(1, 0)));
                assert!(!w.dims[0].boiler_saved.contains_key(&far));
            }
            assert_eq!(w.dims[0].boilers[&c].whistles, whistles);
            let heat = w.take_heat_checks(0).contains(&(c, 2));
            assert_eq!(heat, !boiler_saved, "{first}");
        }
    }

    #[test]
    fn a_creative_tank_is_a_boiler_with_all_the_water_it_can_use() {
        use crate::fluid_handler::Reached;
        use crate::tank::Fluid;
        let (mut w, square, whistle, engine, shaft) = creative_boiler();
        let c = [0, 0, 0];
        let b = &w.dims[0].boilers[&c];
        assert_eq!((b.data.attached_engines, b.data.attached_whistles), (1, 1));
        assert_eq!(b.size, 4);
        // A new boiler loses its windows, and a wrench doesn't bring them back.
        w.dims[0].plumbing.creative_changes.clear();
        assert!(!w.creative_tank(0, c).unwrap().1.window);
        assert!(!w.toggle_tank_windows(0, [1, 0, 1]));
        assert_eq!(
            w.tank_shape(0, [1, 0, 1]).unwrap().shape,
            crate::tank::Shape::Plain
        );
        assert!(!crate::whistle::sounds(true, w.whistle_boiler(0, whistle)));
        assert_eq!(w.take_heat_checks(0), vec![(c, 2)]);
        w.take_sound_checks(0);
        w.set_boiler_heat(0, c, &[1.0; 4]);
        assert_eq!(w.take_sound_checks(0), vec![whistle]);
        assert!(crate::whistle::sounds(true, w.whistle_boiler(0, whistle)));
        // Its water, whatever it holds.
        w.tick_boilers(0);
        let b = &w.dims[0].boilers[&c];
        assert_eq!((b.data.water_supply, b.data.level(b.size)), (200.0, 1));
        assert_eq!(b.data.engine_efficiency(b.size), 1.0);
        // `SteamEngineBlockEntity.isValid`: no engine turns its shaft on a creative tank.
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(0.0));
        assert_eq!(w.dims[0].shaft_engine.get(&shaft), None);
        // `BoilerFluidHandler` in place of its own, from every block of it.
        for p in square {
            assert_eq!(w.reach_fluids(0, p), Some(Reached::Boiler(c)));
            assert_eq!(w.creative_store(0, p), None);
        }
        assert_eq!(w.fill_fluids(0, c, Fluid::Lava, 100, true), Some(0));
        assert_eq!(w.drain_fluids(0, c, None, 100, true), Some(None));
        assert_eq!(w.simulate_fill_boiler(0, c, Fluid::Water, 100), Some(100));
        let gathered = |w: &CreateWorld| w.dims[0].boilers[&c].data.gathered_supply;
        let snapshot = w.tx_snapshot(0, crate::journal::Store::Tank, c);
        assert_eq!(w.fill_fluids(0, c, Fluid::Water, 100, true), Some(100));
        assert_eq!(gathered(&w), 100);
        w.tx_revert(0, crate::journal::Store::Tank, c, snapshot);
        assert_eq!(gathered(&w), 0);
        // The block under it changed: its heat is read again.
        w.tank_shape_updated(0, [1, 0, 0], crate::kinetics::Dir::Down, false);
        assert_eq!(w.take_heat_checks(0), vec![(c, 2)]);
        // Nothing on it: a creative tank again, with the fluid it had, and windows to open.
        w.block_changed(0, engine, 11, 0);
        w.evaluate_boilers(0);
        assert!(w.is_boiler(0, c));
        w.block_changed(0, whistle, 14, 0);
        w.evaluate_boilers(0);
        assert!(w.dims[0].boilers.is_empty());
        assert_eq!(w.creative_store(0, square[3]), Some(Some(Fluid::Lava)));
        assert!(w.toggle_tank_windows(0, square[3]));
    }

    #[test]
    fn a_broken_creative_boiler_starts_over_in_what_is_left() {
        let (mut w, _, whistle, engine, _) = creative_boiler();
        w.set_boiler_heat(0, [0, 0, 0], &[1.0; 4]);
        w.tick_boilers(0);
        w.dims[0].plumbing.whistle_support.clear();
        w.block_changed(0, [0, 0, 0], 10, 0);
        w.evaluate_boilers(0);
        // The whistle and the engine are on the south-east block, a tank of its own until it
        // ticks.
        let d = &w.dims[0];
        assert_eq!(d.boilers.keys().collect::<Vec<_>>(), [&[1, 0, 1]]);
        let b = &d.boilers[&[1, 0, 1]];
        assert_eq!(
            (b.data.active_heat, b.data.water_supply, b.size),
            (0, 0.0, 1)
        );
        assert_eq!(
            (b.engines.clone(), b.whistles.clone()),
            (vec![engine], vec![whistle])
        );
        // A whistle beside the block that went looks for its tank.
        assert!(d.plumbing.whistle_support.contains(&[0, 1, 0]));
        w.block_changed(0, [1, 0, 1], 10, 0);
        w.evaluate_boilers(0);
        assert!(w.dims[0].boilers.is_empty());
    }

    #[test]
    fn a_split_creative_boiler_starts_over_where_its_controller_stays() {
        let (mut w, ..) = creative_boiler();
        let c = [0, 0, 0];
        w.block_changed(0, [0, 1, 0], 0, 14);
        w.evaluate_boilers(0);
        w.set_boiler_heat(0, c, &[1.0; 4]);
        w.tick_boilers(0);
        assert_eq!(w.dims[0].boilers[&c].data.active_heat, 4);
        // `removeController` clears the boiler of each block split off, the controller's too.
        w.block_changed(0, [1, 0, 0], 10, 0);
        w.evaluate_boilers(0);
        let b = &w.dims[0].boilers[&c];
        let water = b.data.water_supply;
        assert_eq!((b.data.active_heat, water, b.size), (0, 0.0, 1));
        assert_eq!(b.whistles, [[0, 1, 0]]);
    }

    #[test]
    fn a_creative_tank_in_a_boilers_place_stops_its_engine() {
        let (mut w, square, _, _, shaft) = creative_boiler();
        // The same tank as a plain one: its engine drives the shaft.
        for p in square {
            w.block_changed(0, p, 10, 15);
        }
        w.tick_fluid_entities(0, |_| None);
        w.evaluate_boilers(0);
        let c = [0, 0, 0];
        w.set_boiler_heat(0, c, &[1.0; 4]);
        w.fill_boiler(0, c, crate::tank::Fluid::Water, 50);
        w.tick_boilers(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(64.0));
        for p in square {
            w.block_changed(0, p, 15, 10);
        }
        w.tick_fluid_entities(0, |_| None);
        w.evaluate_boilers(0);
        for (tank, width) in w.take_heat_checks(0) {
            w.set_boiler_heat(0, tank, &vec![1.0; usize::from(width).pow(2)]);
        }
        w.tick_boilers(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(0.0));
    }

    #[test]
    fn a_creative_boiler_is_saved_and_one_from_before_reads_its_heat() {
        let (mut w, square, whistle, engine, _) = creative_boiler();
        let c = [0, 0, 0];
        w.set_boiler_heat(0, c, &[1.0; 4]);
        w.tick_boilers(0);
        let boilers = w.column_boilers(0, 0, 0);
        assert_eq!(boilers.len(), 1);
        assert_eq!(
            (boilers[0].1.water_supply, boilers[0].1.active_heat),
            (200.0, 4)
        );
        let tanks = w.column_creative_tanks(0, 0, 0);
        assert!(!tanks[0].1.window);
        let mut reload = |saved: bool| {
            w.column_unloaded(0, 0, 0);
            w.dims[0].boiler_saved.clear();
            w.load_creative_tanks(0, tanks.iter().copied());
            if saved {
                w.load_boilers(0, boilers.iter().copied());
            }
            w.column_loaded(0, 0, 0);
            for (p, state) in square
                .map(|p| (p, 10))
                .into_iter()
                .chain([(whistle, 14), (engine, 11)])
            {
                w.block_loaded(0, p, state);
            }
            w.evaluate_boilers(0);
            let b = &w.dims[0].boilers[&c];
            assert_eq!(
                (b.data.attached_engines, b.data.attached_whistles, b.size),
                (1, 1, 4)
            );
            (b.data.active_heat, w.take_heat_checks(0))
        };
        assert_eq!(reload(true), (4, vec![]));
        assert_eq!(reload(false), (0, vec![(c, 2)]));
        // What the block entity read, before its block was placed and after.
        for placed in [false, true] {
            let (mut w, ..) = creative_boiler();
            if !placed {
                w.block_changed(0, [9, 0, 0], 0, 0);
            }
            let at = if placed { c } else { [9, 0, 0] };
            w.read_boiler(0, at, boilers[0].1);
            if !placed {
                w.block_loaded(0, at, 10);
            }
            assert_eq!(w.dims[0].boilers[&at].data.active_heat, 4, "{placed}");
        }
    }

    #[test]
    fn a_two_by_two_boiler_over_kindled_burners_drives_its_engine() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true"), ("shape", "window")],
            ),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "south"),
                    ("waterlogged", "false"),
                ],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:powered_shaft", vec![("axis", "x")]),
            ("create:blaze_burner", vec![("blaze", "kindled")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let square = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        for p in square {
            w.block_changed(0, [p[0], -1, p[2]], 0, 14);
        }
        for p in square {
            w.block_changed(0, p, 0, 10);
        }
        w.tick_fluid_entities(0, |_| None);
        // One tank, its controller the north-west corner, each block its corner window.
        let c = [0, 0, 0];
        let (controller, m) = w.tank(0, [1, 0, 1]).unwrap();
        assert_eq!((controller, m.width, m.height), (c, 2, 1));
        assert_eq!(w.take_tank_states(0), {
            let mut v = square.to_vec();
            v.sort();
            v
        });
        assert_eq!(
            w.tank_shape(0, [1, 0, 1]).unwrap().shape,
            crate::tank::Shape::WindowSe
        );
        // An engine on the south side of the south-east block, its shaft two blocks on.
        let (engine, shaft) = ([1, 0, 2], [1, 0, 4]);
        w.block_changed(0, shaft, 0, 12);
        w.block_changed(0, engine, 0, 11);
        w.evaluate_boilers(0);
        assert_eq!(w.dims[0].boilers[&c].engines, vec![engine]);
        assert_eq!(w.dims[0].boilers[&c].size, 4);
        assert!(w.is_boiler(0, [1, 0, 1]) && w.is_boiler(0, c));
        // A new boiler loses its windows.
        assert_eq!(
            w.tank_shape(0, [1, 0, 1]).unwrap().shape,
            crate::tank::Shape::Plain
        );
        assert_eq!(w.shaft_changes(0), vec![(shaft, true)]);
        w.block_changed(0, shaft, 12, 13);
        // Heat from the four burners under it.
        assert_eq!(w.take_heat_checks(0), vec![(c, 2)]);
        w.set_boiler_heat(0, c, &[1.0, 1.0, 1.0, 1.0]);
        // 50 mB of water into any of its blocks: 10 mB a tick, level 1 (a 4-block tank's most).
        assert_eq!(
            w.fill_boiler(0, [1, 0, 0], crate::tank::Fluid::Water, 50),
            Some(50)
        );
        w.tick_boilers(0);
        let b = &w.dims[0].boilers[&c];
        assert_eq!((b.data.active_heat, b.data.level(b.size)), (4, 1));
        assert_eq!(b.data.engine_efficiency(b.size), 1.0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(64.0));
        // A block broken: the tank splits, the engine's block is a boiler of its own, too small.
        w.block_changed(0, [1, 0, 0], 10, 0);
        assert_eq!(w.tank(0, [1, 0, 1]).unwrap().0, [1, 0, 1]);
        w.evaluate_boilers(0);
        assert_eq!(
            w.dims[0].boilers.keys().copied().collect::<Vec<_>>(),
            vec![[1, 0, 1]]
        );
        assert_eq!(w.dims[0].boilers[&[1, 0, 1]].size, 1);
        assert_eq!(w.take_heat_checks(0), vec![([1, 0, 1], 1)]);
        w.set_boiler_heat(0, [1, 0, 1], &[1.0]);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(0.0));
        assert_eq!(w.dims[0].shaft_engine.get(&shaft), Some(&engine));
        // Saved by controller: the three tanks left are plain one-block tanks without windows.
        let saved = w.column_tanks(0, 0, 0);
        assert_eq!(saved.len(), 3);
        assert!(
            saved
                .iter()
                .all(|(_, m)| m.multi.is_some_and(|m| m.blocks() == 1 && !m.window))
        );
    }

    /// #370: a machine placed beside a turning shaft has its speed at its first turn
    /// (`KineticBlockEntity.tick`'s `attachKinetics` runs first in its own tick), and a fan has
    /// had its `onSpeedChanged`.
    #[test]
    fn a_machine_placed_beside_a_turning_shaft_turns_at_its_first_turn() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:millstone", vec![]),
            ("create:creative_motor", vec![("facing", "west")]),
            ("create:encased_fan", vec![("facing", "west")]),
            ("create:creative_motor", vec![("facing", "south")]),
            ("create:cogwheel", vec![("axis", "z")]),
            (
                "create:mechanical_crafter",
                vec![("facing", "north"), ("pointing", "up")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (millstone, fan, crafter) = ([0, 65, 0], [6, 64, 0], [11, 64, 0]);
        for (p, state) in [([0, 64, 0], 10), ([7, 64, 0], 12), ([10, 64, -1], 14)] {
            w.block_changed(0, p, 0, state);
            w.set_motor(0, p, 64.0);
        }
        w.block_changed(0, [10, 64, 0], 0, 15);
        for _ in 0..2 {
            walk_turns(&mut w);
            w.tick(0, &mut Vec::new());
        }
        w.block_changed(0, millstone, 0, 11);
        w.block_changed(0, fan, 0, 13);
        w.block_changed(0, crafter, 0, 16);
        let mut turns = w.block_entity_ticks(0, 0);
        let mut seen = Vec::new();
        while let Some(turn) = turns.next(&mut w) {
            if let EntityTurn::Millstone(p) | EntityTurn::Fan(p) | EntityTurn::Crafter(p) = turn {
                assert_ne!(w.speed(0, p), Some(0.0), "{turn:?}");
                seen.push(turn);
            }
        }
        assert_eq!(
            seen,
            [
                EntityTurn::Millstone(millstone),
                EntityTurn::Fan(fan),
                EntityTurn::Crafter(crafter),
            ]
        );
        assert_eq!(w.dims[0].fans[&fan].speed, w.speed(0, fan).unwrap());
    }

    /// #370: the kinetic network ticks its entities (`Kinetics.order`) in the level's
    /// block-entity order, through placements, a replacement by another block, a change of state
    /// that keeps the block entity, and a column unloaded and loaded again in another order.
    #[test]
    fn the_kinetic_order_is_the_level_block_entity_order() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:shaft", vec![("axis", "x")]),
            ("create:shaft", vec![("axis", "z")]),
            ("create:cogwheel", vec![("axis", "x")]),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let agree = |w: &CreateWorld| {
            let d = &w.dims[0];
            let mut walk = d.block_entities.walk(View::All);
            let level: Vec<[i32; 3]> = std::iter::from_fn(|| walk.next(&d.block_entities))
                .filter(|p| d.kinetics.has_part(*p))
                .collect();
            assert_eq!(level, d.kinetics.order());
            level
        };
        let (motor, a, b, c) = ([0, 64, 0], [1, 64, 0], [2, 64, 0], [3, 64, 0]);
        w.block_changed(0, a, 0, 10);
        w.block_changed(0, motor, 0, 13);
        w.block_changed(0, b, 0, 12);
        w.block_changed(0, c, 0, 10);
        assert_eq!(agree(&w), [a, motor, b, c]);
        w.block_changed(0, a, 10, 12);
        assert_eq!(agree(&w), [motor, b, c, a]);
        w.block_changed(0, c, 10, 11);
        assert_eq!(agree(&w), [motor, b, c, a]);
        w.column_unloaded(0, 0, 0);
        for (p, state) in [(c, 11), (a, 12), (motor, 13), (b, 12)] {
            w.block_loaded(0, p, state);
        }
        assert_eq!(agree(&w), [c, a, motor, b]);
    }

    #[test]
    fn a_reloaded_fan_blows_from_its_first_tick() {
        // Seed 2487: a fan at -64 RPM blasting a honey bottle on a depot is saved with
        // `FanProcessingTime` 3; Java's reloaded fan processes it on each of the next three ticks.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "north")]),
            ("create:encased_fan", vec![("facing", "north")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, fan) = ([0, 8, 1], [0, 8, 0]);
        w.block_changed(0, fan, 0, 11);
        w.block_changed(0, motor, 0, 10);
        w.set_motor(0, motor, 64.0);
        w.tick(0, &mut Vec::new());
        let speed = w.speed(0, fan).unwrap();
        assert!(speed != 0.0);
        let saved = [motor, fan].map(|p| w.dims[0].kinetics.saved_state(p).unwrap());
        w.column_unloaded(0, 0, 0);
        w.dims[0].kinetics = crate::kinetics::Kinetics::new();
        w.load_settings(0, std::iter::once((motor, 64)));
        w.block_loaded(0, fan, 11);
        w.block_loaded(0, motor, 10);
        for (p, s) in [motor, fan].into_iter().zip(saved) {
            assert!(w.restore_kinetic_state(0, p, s));
        }
        assert_eq!(walk_turns(&mut w), [EntityTurn::Fan(fan)]);
        assert_eq!(w.dims[0].fans[&fan].speed, speed);
        assert!(w.dims[0].fans[&fan].rebuild);
    }

    #[test]
    fn another_mods_air_source_blows_until_it_stops_and_leaves_create_fans_alone() {
        use crate::kinetics::Dir;
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "north")]),
            ("create:encased_fan", vec![("facing", "north")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, fan, source) = ([0, 8, 1], [0, 8, 0], [5, 8, 5]);
        w.block_changed(0, fan, 0, 11);
        w.block_changed(0, motor, 0, 10);
        w.set_motor(0, motor, 64.0);
        w.tick(0, &mut Vec::new());
        let speed = w.speed(0, fan).unwrap();
        // An encased fan stays Create's, whatever a mod answers for its place.
        w.set_addon_air_source(0, fan, Some((Dir::East, 32.0, Some(5.0))));
        assert_eq!(w.dims[0].fans[&fan].speed, speed);
        assert_eq!(w.dims[0].fans[&fan].max_distance, None);
        assert!(w.dims[0].addon_fans.is_empty());

        w.set_addon_air_source(0, source, Some((Dir::East, -32.0, Some(5.0))));
        let f = &w.dims[0].fans[&source];
        assert_eq!(
            (f.facing, f.speed, f.max_distance, f.rebuild, f.changed),
            (Some(Dir::East), -32.0, Some(5.0), true, true)
        );
        assert!(w.dims[0].running_fans.contains(&source));
        // It takes its turns with the glue's tick, not in the block-entity walk.
        assert!(!walk_turns(&mut w).contains(&EntityTurn::Fan(source)));
        assert_eq!(w.addon_fan_turns(0), [(source, true)]);
        let f = w.dims[0].fans.get_mut(&source).unwrap();
        (f.rebuild, f.changed) = (false, false);
        // The same answer again looks at nothing; a new one does, at once.
        w.set_addon_air_source(0, source, Some((Dir::East, -32.0, Some(5.0))));
        assert_eq!(w.addon_fan_turns(0), [(source, false)]);
        w.set_addon_air_source(0, source, Some((Dir::East, -32.0, Some(9.0))));
        assert_eq!(w.addon_fan_turns(0), [(source, true)]);
        // Every `fanBlockCheckRate` its current is due again.
        w.dims[0].fans.get_mut(&source).unwrap().rebuild = false;
        let due = (0..31)
            .filter(|_| {
                let due = w.addon_fan_turns(0) == [(source, true)];
                w.dims[0].fans.get_mut(&source).unwrap().rebuild = false;
                due
            })
            .count();
        assert_eq!(due, 1);

        // A speed of 0 is an off source: it keeps its place and facing, stays out of
        // `running_fans`, and gets one final turn to clear its current and let its nozzle go.
        w.set_addon_air_source(0, source, Some((Dir::East, 0.0, Some(5.0))));
        let f = &w.dims[0].fans[&source];
        assert_eq!((f.facing, f.speed, f.rebuild), (Some(Dir::East), 0.0, true));
        assert!(w.dims[0].addon_fans.contains(&source));
        assert!(!w.dims[0].running_fans.contains(&source));
        assert_eq!(w.addon_fan_turns(0), [(source, true)]);
        w.dims[0].fans.get_mut(&source).unwrap().rebuild = false;
        assert!(w.addon_fan_turns(0).is_empty());
        // The same off answer changes nothing; another facing gets one more turn.
        w.set_addon_air_source(0, source, Some((Dir::East, 0.0, Some(5.0))));
        assert!(w.addon_fan_turns(0).is_empty());
        w.set_addon_air_source(0, source, Some((Dir::Up, 0.0, None)));
        assert_eq!(w.dims[0].fans[&source].facing, Some(Dir::Up));
        assert!(!w.dims[0].running_fans.contains(&source));
        assert_eq!(w.addon_fan_turns(0), [(source, true)]);
        w.dims[0].fans.get_mut(&source).unwrap().rebuild = false;
        // Starting again runs it; `None` is no source here, at all.
        w.set_addon_air_source(0, source, Some((Dir::Up, 8.0, None)));
        assert!(w.dims[0].running_fans.contains(&source));
        assert_eq!(w.addon_fan_turns(0), [(source, true)]);
        w.set_addon_air_source(0, source, None);
        assert!(!w.dims[0].addon_fans.contains(&source));
        assert!(!w.dims[0].fans.contains_key(&source));
        assert!(!w.dims[0].running_fans.contains(&source));
        assert!(w.addon_fan_turns(0).is_empty());

        // A source first answered off keeps its place and facing too, and one final turn.
        let off = [7, 8, 7];
        w.set_addon_air_source(0, off, Some((Dir::North, 0.0, None)));
        assert_eq!(w.dims[0].fans[&off].facing, Some(Dir::North));
        assert!(!w.dims[0].running_fans.contains(&off));
        assert_eq!(w.addon_fan_turns(0), [(off, true)]);
        w.dims[0].fans.get_mut(&off).unwrap().rebuild = false;
        assert!(w.addon_fan_turns(0).is_empty());
        w.set_addon_air_source(0, off, None);

        // Its column unloading takes it, as it does the encased fan.
        w.set_addon_air_source(0, source, Some((Dir::Up, 8.0, None)));
        w.set_addon_air_source(0, off, Some((Dir::North, 0.0, None)));
        w.column_unloaded(0, 0, 0);
        assert!(w.dims[0].addon_fans.is_empty());
        assert!(w.dims[0].running_fans.is_empty());
        assert!(w.dims[0].fans.is_empty());
    }

    #[test]
    fn an_addon_air_sources_speed_ignores_restored_and_updated_kinetic_speed() {
        fn line() -> CreateWorld {
            let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
                ("create:creative_motor", vec![("facing", "north")]),
                ("create:encased_fan", vec![("facing", "north")]),
            ];
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            let (motor, fan) = ([0, 8, 1], [0, 8, 0]);
            w.block_changed(0, fan, 0, 11);
            w.block_changed(0, motor, 0, 10);
            w.set_motor(0, motor, 64.0);
            w.tick(0, &mut Vec::new());
            w
        }

        // `restore_kinetic_state` does not give an addon source's fan its kinetic speed.
        let mut w = line();
        let (motor, fan) = ([0, 8, 1], [0, 8, 0]);
        let speed = w.speed(0, fan).unwrap();
        let saved = [motor, fan].map(|p| w.dims[0].kinetics.saved_state(p).unwrap());
        w.column_unloaded(0, 0, 0);
        w.dims[0].kinetics = crate::kinetics::Kinetics::new();
        w.load_settings(0, std::iter::once((motor, 64)));
        w.block_loaded(0, fan, 11);
        w.block_loaded(0, motor, 10);
        w.dims[0].addon_fans.insert(fan);
        {
            let f = w.dims[0].fans.get_mut(&fan).unwrap();
            f.speed = 12.0;
            f.rebuild = false;
        }
        for (p, s) in [motor, fan].into_iter().zip(saved) {
            assert!(w.restore_kinetic_state(0, p, s));
        }
        assert_eq!(w.dims[0].kinetics.speed(fan), Some(speed));
        assert_eq!(w.dims[0].fans[&fan].speed, 12.0);
        assert!(!w.dims[0].fans[&fan].rebuild);
        assert!(!w.dims[0].running_fans.contains(&fan));

        // Its control: a Create fan takes the restored speed.
        let mut w = line();
        w.column_unloaded(0, 0, 0);
        w.dims[0].kinetics = crate::kinetics::Kinetics::new();
        w.load_settings(0, std::iter::once((motor, 64)));
        w.block_loaded(0, fan, 11);
        w.block_loaded(0, motor, 10);
        for (p, s) in [motor, fan].into_iter().zip(saved) {
            assert!(w.restore_kinetic_state(0, p, s));
        }
        assert_eq!(w.dims[0].fans[&fan].speed, speed);
        assert!(w.dims[0].running_fans.contains(&fan));

        // `flush_kinetic_callbacks` does not replace an addon source's fan speed either.
        let mut w = line();
        w.dims[0].addon_fans.insert(fan);
        {
            let f = w.dims[0].fans.get_mut(&fan).unwrap();
            f.speed = 12.0;
            f.rebuild = false;
            f.changed = false;
        }
        w.dims[0].running_fans.remove(&fan);
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -32.0,
                ..old
            },
        );
        w.flush_kinetic_callbacks(0);
        let f = &w.dims[0].fans[&fan];
        assert_eq!((f.speed, f.rebuild, f.changed), (12.0, false, false));
        assert!(!w.dims[0].running_fans.contains(&fan));

        // Its control: a Create fan's speed follows the motor's change.
        let mut w = line();
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -32.0,
                ..old
            },
        );
        w.flush_kinetic_callbacks(0);
        let f = &w.dims[0].fans[&fan];
        assert_eq!(f.speed, w.dims[0].kinetics.speed(fan).unwrap());
        assert!(f.speed != 12.0);
        assert!(f.rebuild);
        assert!(w.dims[0].running_fans.contains(&fan));
    }

    #[test]
    fn an_addon_answer_for_a_create_block_removes_the_stale_addon_entry() {
        use crate::kinetics::Dir;
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "north")]),
            ("create:encased_fan", vec![("facing", "north")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, fan) = ([0, 8, 1], [0, 8, 0]);
        w.block_changed(0, fan, 0, 11);
        w.block_changed(0, motor, 0, 10);
        w.set_motor(0, motor, 64.0);
        w.tick(0, &mut Vec::new());
        assert!(w.dims[0].running_fans.contains(&fan));
        w.dims[0].addon_fans.insert(fan);
        w.set_addon_air_source(0, fan, Some((Dir::East, 128.0, None)));
        assert!(!w.dims[0].addon_fans.contains(&fan));
        // The Create fan there still follows its motor.
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -32.0,
                ..old
            },
        );
        let before = w.dims[0].fans[&fan].speed;
        w.flush_kinetic_callbacks(0);
        let f = &w.dims[0].fans[&fan];
        assert_eq!(f.speed, w.dims[0].kinetics.speed(fan).unwrap());
        assert_ne!(f.speed, before);
        assert!(w.dims[0].running_fans.contains(&fan));
    }

    /// The level's walk of one tick, the host looking at a wheel's flow (`flow`) and recording
    /// the turns it was given.
    fn walk_with_flow(w: &mut CreateWorld, flow: i32) -> Vec<EntityTurn> {
        let mut turns = w.block_entity_ticks(0, 0);
        let mut seen = Vec::new();
        while let Some(turn) = turns.next(w) {
            if let EntityTurn::WheelFlow { pos, .. } = turn {
                assert!(
                    w.dims[0].kinetics.saved_state(pos).is_some(),
                    "the wheel's base tick began"
                );
                w.set_wheel_flow(0, pos, flow);
            }
            seen.push(turn);
        }
        seen
    }

    #[test]
    fn a_wheel_s_first_flow_comes_after_the_motor_registered_before_it_attached() {
        // #372 D6: `WaterWheelBlockEntity.lazyTick` runs in `initialize`, inside the wheel's
        // own tick. The motor registered before it has attached and drives it, so a flow
        // turning it the other way breaks the wheel (`applyNewSpeed`'s `destroyBlock`), not
        // the motor.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:water_wheel", vec![("facing", "east")]),
        ];
        let (motor, wheel) = ([0, 8, 0], [1, 8, 0]);
        let mut breaks = Vec::new();
        for flow in [-1, 1] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            w.block_changed(0, motor, 0, 10);
            w.block_changed(0, wheel, 0, 11);
            let turns = walk_with_flow(&mut w, flow);
            assert!(turns.contains(&EntityTurn::WheelFlow {
                pos: wheel,
                axis: crate::kinetics::Axis::X,
                large: false,
            }));
            breaks.extend(turns.into_iter().filter_map(|t| match t {
                EntityTurn::Breaks(events) => Some(events),
                _ => None,
            }));
        }
        assert_eq!(
            breaks,
            [vec![crate::kinetics::Event::Break { pos: wheel }]],
            "one flow opposes the motor"
        );
    }

    #[test]
    fn a_break_is_destroyed_before_the_next_entity_s_turn() {
        // #372 D12: `level.destroyBlock` runs inside the tick that decides it, here the
        // wheel's (`applyNewSpeed` with a flow against the motor driving it): the depot
        // registered after the wheel takes its turn with the block gone.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:water_wheel", vec![("facing", "east")]),
            ("create:depot", vec![]),
        ];
        let (motor, wheel, depot) = ([0, 8, 0], [1, 8, 0], [5, 8, 0]);
        let mut broke = 0;
        for flow in [-1, 1] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            w.block_changed(0, motor, 0, 10);
            w.block_changed(0, wheel, 0, 11);
            w.block_changed(0, depot, 0, 12);
            let turns = walk_with_flow(&mut w, flow);
            if turns.iter().any(|t| matches!(t, EntityTurn::Breaks(_))) {
                broke += 1;
                assert_eq!(
                    turns,
                    [
                        EntityTurn::WheelFlow {
                            pos: wheel,
                            axis: crate::kinetics::Axis::X,
                            large: false,
                        },
                        EntityTurn::Breaks(vec![crate::kinetics::Event::Break { pos: wheel }]),
                        EntityTurn::Depot(depot),
                    ]
                );
            }
        }
        assert_eq!(broke, 1);
    }

    #[test]
    fn a_reloaded_water_wheel_keeps_its_flow_network() {
        // Issue #89, Java tick 122 of create-fuzz seed 20: a flowing wheel saved with
        // network capacity 256 and size 1 comes back a one-block network at -8 RPM, its
        // capacity read out of the saved members (`KineticNetwork.addSilently`, which
        // subtracts `lastCapacityProvided * |getGeneratedSpeed()|` from the unloaded totals).
        let names: Vec<(&str, Vec<(&str, &str)>)> =
            vec![("create:water_wheel", vec![("facing", "east")])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let wheel = [0, 8, 0];
        w.block_changed(0, wheel, 0, 10);
        // The wheel's flow score: water falling on its north side (`flowScore` -1).
        w.set_wheel_flow(0, wheel, -1);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, wheel), Some(-8.0));
        let saved = w.dims[0].kinetics.saved_state(wheel).unwrap();
        assert_eq!(
            saved.network.map(|n| (n.capacity, n.size)),
            Some((256.0, 1))
        );
        // `WaterWheelBlockEntity.write`/`read`: FlowScore comes back with the entity, so the
        // wheel's network is rebuilt from that block entity alone.
        let flow = w.wheel_flow(0, wheel).unwrap();
        w.column_unloaded(0, 0, 0);
        // The reloaded case owns a new network space (`NetworkIsolation.reset`).
        w.dims[0].kinetics = crate::kinetics::Kinetics::new();
        w.block_loaded(0, wheel, 10);
        assert!(w.dims[0].kinetics.restore_state(wheel, saved));
        // `read` puts the saved score in the entity's field; it is not a runtime change.
        w.restore_wheel_flow(0, wheel, i32::from(flow));
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, wheel), Some(-8.0));
        let reloaded = w.dims[0].kinetics.saved_state(wheel).unwrap();
        assert_eq!(
            reloaded.network.map(|n| (n.capacity, n.size)),
            Some((256.0, 1)),
            "the saved member is not counted twice"
        );
        // Its flow score is no part of the kinetic state, so it is written though that is as saved.
        assert_eq!(reloaded, saved);
        assert!(w.take_kinetic_changes(0).contains(&wheel));
    }

    #[test]
    fn a_line_that_comes_back_a_column_at_a_time_writes_nothing_it_holds() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:shaft", vec![("axis", "x")]),
        ];
        let mut w = near_columns_loaded(CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        )));
        let line = |x: i32| ([x, 8, 0], if x == 0 { 10 } else { 11 });
        for (pos, state) in (0..24).map(line) {
            w.block_changed(0, pos, 0, state);
        }
        let tick = |w: &mut CreateWorld| {
            w.tick(0, &mut Vec::new());
            let changed: Vec<_> = w.take_kinetic_changes(0).into_iter().collect();
            w.kinetic_written(0, &changed);
            changed
        };
        assert_eq!(tick(&mut w).len(), 24);
        (0..4).for_each(|_| _ = tick(&mut w));
        let saved: Vec<_> = (0..24)
            .map(|x| w.dims[0].kinetics.saved_state(line(x).0).unwrap())
            .collect();
        assert!(
            saved
                .iter()
                .all(|s| s.network.is_some_and(|n| n.size == 24))
        );
        for column in 0..2 {
            w.column_unloaded(0, column, 0);
        }
        tick(&mut w);
        for column in 0..2 {
            w.column_loaded(0, column, 0);
            for (pos, state) in (column * 16..(column * 16 + 16).min(24)).map(line) {
                w.block_loaded(0, pos, state);
                assert!(
                    w.dims[0]
                        .kinetics
                        .restore_state(pos, saved[pos[0] as usize])
                );
            }
            for _ in 0..3 {
                assert_eq!(tick(&mut w), <[[i32; 3]; 0]>::default());
            }
        }
        assert!(
            (0..24).all(|x| w.dims[0].kinetics.saved_state(line(x).0) == Some(saved[x as usize]))
        );
        // What does change is written, and what was written is known.
        w.block_changed(0, line(20).0, 11, 0);
        assert!(!tick(&mut w).is_empty());
        w.data_given(0, line(3).0);
        w.dims[0].kinetics.mark_saved_changed(line(3).0);
        w.dims[0].kinetics.mark_saved_changed(line(4).0);
        assert_eq!(tick(&mut w), [line(3).0]);
    }

    #[test]
    fn a_wheel_whose_flow_stops_on_its_first_tick_keeps_java_s_capacity() {
        // create-fuzz `reload-u3.json` with the water source removed instead of the wrench
        // (both sides report capacity 256 where the wrench case reports 0): a reloaded wheel
        // holds its saved network (`KineticBlockEntity.read`) but is not in a network object
        // until `KineticBlockEntity.initialize` on its first tick, and
        // `WaterWheelBlock.tick` looks at the flow before block entities tick. A flow lost
        // there runs `setFlowScoreAndUpdate` → `updateGeneratedRotation` →
        // `applyNewSpeed(_, 0)` → `setNetwork(null)`, whose `KineticNetwork.remove` returns
        // without `updateFromNetwork(0, 0, 0)` (`!members.containsKey(be)`), so the saved
        // capacity stays. A wrench turn is what clears it first: `switchToBlockState` →
        // `KineticNetwork.remove` zeroes the live figures and `read` restores 0.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:water_wheel", vec![("facing", "east")]),
            ("create:water_wheel", vec![("facing", "south")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let wheel = [0, 8, 0];
        let (east, south) = (10, 11);
        w.block_changed(0, wheel, 0, east);
        w.set_wheel_flow(0, wheel, -1);
        w.tick(0, &mut Vec::new());
        let saved = w.dims[0].kinetics.saved_state(wheel).unwrap();
        assert_eq!(saved.network.map(|n| n.capacity), Some(256.0));
        w.column_unloaded(0, 0, 0);
        w.dims[0].kinetics = crate::kinetics::Kinetics::new();
        w.block_loaded(0, wheel, east);
        assert!(w.dims[0].kinetics.restore_state(wheel, saved));
        w.restore_wheel_flow(0, wheel, -1);
        // The block tick's flow determination comes before the entity's first tick: the
        // column is gone, so the wheel scores 0 and stops.
        w.set_wheel_flow(0, wheel, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, wheel), Some(0.0));
        assert_eq!(w.dims[0].kinetics.saved_state(wheel).unwrap().network, None);
        assert_eq!(
            w.dims[0].kinetics.network(wheel).map(|n| n.2),
            Some(256.0),
            "Java keeps the restored capacity (`KineticNetwork.remove` finds no member)"
        );
        // A wrench turn clears the live figures first: `switchToBlockState` removes the
        // entity from its network (`updateFromNetwork(0, 0, 0)`), and the state change clears
        // the rest (`KineticBlock.updateIndirectNeighbourShapes`).
        w.switching_block_state(0, wheel, south);
        w.block_changed(0, wheel, east, south);
        let cleared = w.dims[0].kinetics.saved_state(wheel).unwrap();
        assert_eq!((cleared.speed, cleared.network), (0.0, None));
        assert_eq!(w.dims[0].kinetics.network(wheel).map(|n| n.2), Some(0.0));
    }

    /// A boiler over a column border, or with its engine over one: the half that loads first
    /// keeps what was saved, as Create evaluates no boiler on a load (`BoilerData.read`).
    #[test]
    fn a_boiler_loaded_before_its_engines_column_keeps_its_heat() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true"), ("shape", "window")],
            ),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "east"),
                    ("waterlogged", "false"),
                ],
            ),
        ];
        // The tank's west side at x = 15 (over the border), then at 14 (its engine over it).
        for x in [15, 14] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            for cx in 0..=1 {
                for cz in -1..=0 {
                    w.column_loaded(0, cx, cz);
                }
            }
            let c = [x, 0, 0];
            let square = [[x, 0, 0], [x + 1, 0, 0], [x, 0, 1], [x + 1, 0, 1]];
            let engine = [x + 2, 0, 0];
            for p in square {
                w.block_changed(0, p, 0, 10);
            }
            w.tick_fluid_entities(0, |_| None);
            w.block_changed(0, engine, 0, 11);
            w.evaluate_boilers(0);
            w.take_heat_checks(0);
            w.set_boiler_heat(0, c, &[1.0; 4]);
            let (boiler, tanks) = (w.column_boilers(0, 0, 0), w.column_tanks(0, 0, 0));
            let east = w.column_tanks(0, 1, 0);
            assert_eq!(
                (boiler[0].1.active_heat, boiler[0].1.attached_engines),
                (4, 1)
            );
            for cx in 0..=1 {
                w.column_unloaded(0, cx, 0);
            }
            w.column_loaded(0, 0, 0);
            w.load_tanks(0, tanks.into_iter());
            w.load_boilers(0, boiler.into_iter());
            for p in square.into_iter().filter(|p| p[0] < 16) {
                w.block_loaded(0, p, 10);
            }
            w.evaluate_boilers(0);
            let read = |w: &CreateWorld| {
                let b = &w.dims[0].boilers[&c];
                (b.data.active_heat, b.data.attached_engines, b.engines.len())
            };
            assert_eq!(read(&w), (4, 1, 0), "west alone, tank at {x}");
            w.column_loaded(0, 1, 0);
            w.load_tanks(0, east.into_iter());
            for p in square.into_iter().filter(|p| p[0] >= 16) {
                w.block_loaded(0, p, 10);
            }
            w.block_loaded(0, engine, 11);
            w.evaluate_boilers(0);
            assert_eq!(read(&w), (4, 1, 1), "whole again, tank at {x}");
            w.block_changed(0, engine, 11, 0);
            w.evaluate_boilers(0);
            assert!(
                w.dims[0].boilers.is_empty(),
                "its engine taken, tank at {x}"
            );
        }
    }

    #[test]
    fn a_reloaded_boiler_keeps_driving_its_shaft() {
        // Issue #90, Java tick 119 of create-fuzz seed 21: a running boiler keeps its water
        // supply in its tank's block entity (`BoilerData.write`/`read`), so the next engine
        // tick drives the powered shaft again instead of letting it stop.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true"), ("shape", "window")],
            ),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "south"),
                    ("waterlogged", "false"),
                ],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:powered_shaft", vec![("axis", "x")]),
            ("create:blaze_burner", vec![("blaze", "kindled")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let square = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        for p in square {
            w.block_changed(0, [p[0], -1, p[2]], 0, 14);
        }
        for p in square {
            w.block_changed(0, p, 0, 10);
        }
        w.tick_fluid_entities(0, |_| None);
        let c = [0, 0, 0];
        let (engine, shaft) = ([1, 0, 2], [1, 0, 4]);
        w.block_changed(0, shaft, 0, 12);
        w.block_changed(0, engine, 0, 11);
        w.evaluate_boilers(0);
        let changes = w.shaft_changes(0);
        assert_eq!(changes, vec![(shaft, true)]);
        w.block_changed(0, shaft, 12, 13);
        w.set_boiler_heat(0, c, &[1.0, 1.0, 1.0, 1.0]);
        w.fill_boiler(0, [1, 0, 0], crate::tank::Fluid::Water, 50);
        w.tick_boilers(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft), Some(64.0));
        let saved = w.dims[0].kinetics.saved_state(shaft).unwrap();
        assert_eq!(
            saved.network.map(|n| (n.capacity, n.size)),
            Some((16384.0, 1))
        );
        // The block entities are re-created with what their data holds: the boiler's water
        // supply (`FluidTankBlockEntity.write`'s Boiler compound) and the shaft's kinetic state.
        let boiler = w.column_boilers(0, 0, 0)[0].1;
        assert_eq!(boiler.water_supply, 10.0);
        let tanks = w.column_tanks(0, 0, 0);
        let engine_data = [(shaft, w.shaft_steam(0, shaft))];
        w.column_unloaded(0, 0, 0);
        w.dims[0].kinetics = crate::kinetics::Kinetics::new();
        w.load_tanks(0, tanks.into_iter());
        w.load_boilers(0, std::iter::once((c, boiler)));
        for p in square {
            w.block_loaded(0, p, 10);
        }
        w.block_loaded(0, engine, 11);
        w.block_loaded(0, shaft, 13);
        assert!(w.dims[0].kinetics.restore_state(shaft, saved));
        // `PoweredShaftBlockEntity.read`: the engine comes back with its power and direction.
        for (p, out) in engine_data {
            w.restore_shaft_steam(0, p, out);
        }
        w.evaluate_boilers(0);
        // Nothing evaluates a loaded boiler in Create (`BoilerData.read`): it keeps its saved
        // heat, and reads it again only if it was saved still to be read (`Update`).
        assert_eq!(w.take_heat_checks(0), vec![]);
        assert_eq!(w.dims[0].boilers[&c].data.active_heat, 4);
        w.tick(0, &mut Vec::new());
        assert_eq!(
            w.speed(0, shaft),
            Some(64.0),
            "the engine keeps driving its shaft"
        );
        let reloaded = w.dims[0].kinetics.saved_state(shaft).unwrap();
        assert_eq!(reloaded.network.map(|n| n.size), Some(1));
        // A boiler's data read again (`/data`), saved with `Update`: its next tick reads the heat.
        let pending = crate::steam::SavedBoiler {
            needs_heat_level_update: true,
            ..boiler
        };
        w.read_boiler(0, c, pending);
        w.evaluate_boilers(0);
        assert_eq!(w.take_heat_checks(0), vec![(c, 2)]);
        // An engine placed (not loaded) evaluates it as `updateBoilerState` does.
        w.read_boiler(0, c, boiler);
        w.evaluate_boilers(0);
        assert_eq!(w.take_heat_checks(0), vec![]);
        w.block_changed(0, [0, 0, 2], 0, 11);
        w.evaluate_boilers(0);
        assert_eq!(w.take_heat_checks(0), vec![(c, 2)]);
    }

    #[test]
    fn a_boilers_changes_mark_its_column_unsaved() {
        // create-fuzz seed 619: `notifyUpdate` in `updateBoilerState`, `BoilerData.tick`'s
        // sample and its `updateTemperature`; a column saved later keeps what the boiler holds.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true"), ("shape", "plain")],
            ),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "south"),
                    ("waterlogged", "false"),
                ],
            ),
            ("create:shaft", vec![("axis", "x")]),
            ("create:powered_shaft", vec![("axis", "x")]),
            ("create:blaze_burner", vec![("blaze", "kindled")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let square = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        for p in square {
            w.block_changed(0, [p[0], -1, p[2]], 0, 14);
        }
        for p in square {
            w.block_changed(0, p, 0, 10);
        }
        w.tick_fluid_entities(0, |_| None);
        let c = [0, 0, 0];
        let (engine, shaft) = ([1, 0, 2], [1, 0, 4]);
        w.block_changed(0, shaft, 0, 12);
        w.block_changed(0, engine, 0, 11);
        w.take_unsaved(0);
        w.evaluate_boilers(0);
        assert_eq!(w.take_unsaved(0), [(0, 0)]);
        w.dims[0].boiler_checks.push(c);
        w.evaluate_boilers(0);
        assert!(w.take_unsaved(0).is_empty(), "the same engines");
        w.set_boiler_heat(0, c, &[1.0, 1.0, 1.0, 1.0]);
        assert_eq!(w.take_unsaved(0), [(0, 0)]);
        w.set_boiler_heat(0, c, &[1.0, 1.0, 1.0, 1.0]);
        assert!(w.take_unsaved(0).is_empty(), "the same heat");
        w.fill_boiler(0, [1, 0, 0], crate::tank::Fluid::Water, 50);
        w.tick_boilers(0);
        assert_eq!(w.take_unsaved(0), [(0, 0)]);
        let saved = w.column_boilers(0, 0, 0)[0].1;
        assert_eq!(
            (
                saved.water_supply,
                saved.active_heat,
                saved.attached_engines
            ),
            (10.0, 4, 1)
        );
        for _ in 1..crate::steam::SAMPLE_RATE {
            w.tick_boilers(0);
            assert!(w.take_unsaved(0).is_empty(), "between samples");
        }
        w.tick_boilers(0);
        assert_eq!(w.take_unsaved(0), [(0, 0)]);
        w.block_changed(0, engine, 11, 0);
        w.take_unsaved(0);
        w.evaluate_boilers(0);
        assert!(w.dims[0].boilers.is_empty());
        assert_eq!(w.take_unsaved(0), [(0, 0)]);
    }

    #[test]
    fn a_water_wheel_looks_at_its_flow_on_the_first_tick_and_the_sixty_first() {
        // `WaterWheelBlockEntity`: `setLazyTickRate(60)`; `lazyTick` runs in its turn on the
        // first tick (`initialize`), then after the counter of 60 ran down.
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [(
                "create:large_water_wheel",
                [("axis", "y"), ("extension", "false")],
            )]
            .iter()
            .map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [0, 0, 0], 0, 10);
        assert_eq!(w.take_wheel_checks(0).len(), 1, "WaterWheelBlock.tick");
        let mut fired = Vec::new();
        for t in 1..=61 {
            let mut turns = w.block_entity_ticks(0, t);
            while let Some(turn) = turns.next(&mut w) {
                if matches!(turn, EntityTurn::WheelFlow { pos: [0, 0, 0], .. }) {
                    fired.push(t);
                }
            }
            w.tick(0, &mut Vec::new());
        }
        assert_eq!(fired, [1, 61]);
    }

    #[test]
    fn a_large_wheels_frame_goes_a_tick_after_its_update_shape_decided() {
        // Issue #91, Java ticks 40-41 of create-fuzz seed 436: a large wheel's frame build ran
        // into a cell it could not replace and broke the wheel (`LargeWaterWheelBlock.tick`),
        // leaving the cells it had placed. `WaterWheelStructuralBlock.updateShape` decides
        // at once: the four cells beside the wheel no longer hold it and schedule their own
        // tick; the corners are not told by the wheel at all, so they go on the tick after the
        // cells beside it do (`tick`: stillValid, then air).
        let facings = ["down", "up", "north", "south", "east", "west"];
        let mut names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:large_water_wheel",
            vec![("axis", "y"), ("extension", "false")],
        )];
        names.extend(
            facings
                .iter()
                .map(|f| ("create:water_wheel_structure", vec![("facing", *f)])),
        );
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let cell = |facing: crate::kinetics::Dir| -> u32 {
            11 + facings
                .iter()
                .position(|f| *f == format!("{facing:?}").to_lowercase())
                .unwrap() as u32
        };
        let wheel = [0, 0, 0];
        w.block_changed(0, wheel, 0, 10);
        let frame = crate::waterwheel::structure(crate::kinetics::Axis::Y);
        for (o, f) in &frame {
            w.block_changed(0, [o[0], o[1], o[2]], 0, cell(*f));
        }
        // The frame still holds: a cell's shape update schedules the wheel's tick
        // (`Level.scheduleTick(master, LARGE_WATER_WHEEL, 1)`), not its own removal.
        let (side, facing) = frame
            .iter()
            .find(|(o, _)| o[0].abs() + o[2].abs() == 1)
            .map(|(o, f)| (*o, *f))
            .expect("a cell beside the wheel");
        w.neighbor_changed(0, side, cell(facing));
        assert_eq!(w.dims[0].large_wheel_checks, vec![wheel]);
        w.dims[0].large_wheel_checks.clear();
        assert!(w.take_frame_ticks(0).is_empty());
        // The build failed on the east cell: the wheel broke, telling the six blocks around it.
        w.block_changed(0, wheel, 10, 0);
        for d in crate::kinetics::Dir::ALL {
            let q = [d.offset()[0], d.offset()[1], d.offset()[2]];
            if let Some(s) = w.state_at(0, q) {
                w.neighbor_changed(0, q, s);
            }
        }
        let adjacent: Vec<[i32; 3]> = frame
            .iter()
            .map(|(o, _)| *o)
            .filter(|o| o[0].abs() + o[2].abs() == 1)
            .collect();
        let corners: Vec<[i32; 3]> = frame
            .iter()
            .map(|(o, _)| *o)
            .filter(|o| o[0].abs() == 1 && o[2].abs() == 1)
            .collect();
        let mut due = w.take_frame_ticks(0);
        due.sort();
        let mut want = adjacent.clone();
        want.sort();
        assert_eq!(due, want, "the cells beside the wheel tick next");
        assert!(
            w.take_frame_ticks(0).is_empty(),
            "the corners were not told yet"
        );
        // Their tick takes them away, which tells the corners in turn.
        for p in adjacent {
            let state = w.state_at(0, p).unwrap();
            w.block_changed(0, p, state, 0);
            for d in crate::kinetics::Dir::ALL {
                let o = d.offset();
                let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                if let Some(s) = w.state_at(0, q) {
                    w.neighbor_changed(0, q, s);
                }
            }
        }
        let mut due = w.take_frame_ticks(0);
        due.sort();
        let mut want = corners;
        want.sort();
        assert_eq!(due, want, "the corners go the tick after");
    }

    #[test]
    fn a_frame_cells_sneak_wrench_takes_the_wheel_it_holds() {
        // Issue #165, Java ticks 21-22 of create-fuzz seed 74 (`wheel-min.json`): a sneak
        // wrench on an edge cell of a large wheel's frame hands the click to the wheel
        // (`WaterWheelStructuralBlock.onSneakWrenched`: `stillValid`, then `getMaster`, then
        // `IWrenchable.onSneakWrenched` on the master). The wheel goes on the click; the four
        // cells beside it go on the next tick and the four corners on the one after, each
        // through `updateShape` scheduling its own `tick`.
        let facings = ["down", "up", "north", "south", "east", "west"];
        let mut names: Vec<(&str, Vec<(&str, &str)>)> = vec![(
            "create:large_water_wheel",
            vec![("axis", "z"), ("extension", "false")],
        )];
        names.extend(
            facings
                .iter()
                .map(|f| ("create:water_wheel_structure", vec![("facing", *f)])),
        );
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let cell = |facing: crate::kinetics::Dir| -> u32 {
            11 + facings
                .iter()
                .position(|f| *f == format!("{facing:?}").to_lowercase())
                .unwrap() as u32
        };
        let wheel = [4, 9, 0];
        w.block_changed(0, wheel, 0, 10);
        let frame = crate::waterwheel::structure(crate::kinetics::Axis::Z);
        for (o, f) in &frame {
            let p = [wheel[0] + o[0], wheel[1] + o[1], wheel[2] + o[2]];
            w.block_changed(0, p, 0, cell(*f));
        }
        // The edge cell at (5, 9, 0) faces west at the wheel.
        let clicked = [5, 9, 0];
        let clicked_state = cell(crate::kinetics::Dir::West);
        assert_eq!(w.state_at(0, clicked), Some(clicked_state));
        assert_eq!(
            w.sneak_wrenched(0, clicked, clicked_state),
            wheel,
            "the frame cell hands the sneak wrench to its wheel"
        );
        // `IWrenchable.onSneakWrenched` on the wheel: `destroyBlock(master, false)`, which
        // tells the blocks beside it.
        w.block_changed(0, wheel, 10, 0);
        for d in crate::kinetics::Dir::ALL {
            let o = d.offset();
            let q = [wheel[0] + o[0], wheel[1] + o[1], wheel[2] + o[2]];
            if let Some(s) = w.state_at(0, q) {
                w.neighbor_changed(0, q, s);
            }
        }
        assert_eq!(
            w.state_at(0, clicked),
            Some(clicked_state),
            "the clicked cell is not what the wrench takes"
        );
        assert_eq!(
            w.sneak_wrenched(0, clicked, clicked_state),
            clicked,
            "a frame that no longer holds a wheel is taken itself"
        );
        let beside: Vec<[i32; 3]> = frame
            .iter()
            .map(|(o, _)| [wheel[0] + o[0], wheel[1] + o[1], wheel[2] + o[2]])
            .filter(|o| {
                let (x, y) = (o[0] - wheel[0], o[1] - wheel[1]);
                (x != 0) != (y != 0)
            })
            .collect();
        let corners: Vec<[i32; 3]> = frame
            .iter()
            .map(|(o, _)| [wheel[0] + o[0], wheel[1] + o[1], wheel[2] + o[2]])
            .filter(|o| o[0] != wheel[0] && o[1] != wheel[1])
            .collect();
        assert_eq!((beside.len(), corners.len()), (4, 4));
        let mut due = w.take_frame_ticks(0);
        due.sort();
        let mut want = beside.clone();
        want.sort();
        assert_eq!(due, want, "the cells beside the wheel tick next");
        assert!(w.take_frame_ticks(0).is_empty(), "the corners wait");
        // Their tick takes them away, telling the corners in turn.
        for p in &beside {
            let state = w.state_at(0, *p).unwrap();
            w.block_changed(0, *p, state, 0);
            for d in crate::kinetics::Dir::ALL {
                let o = d.offset();
                let q = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                if let Some(s) = w.state_at(0, q) {
                    w.neighbor_changed(0, q, s);
                }
            }
        }
        let mut due = w.take_frame_ticks(0);
        due.sort();
        let mut want = corners;
        want.sort();
        assert_eq!(due, want, "the corners go the tick after");
    }

    #[test]
    fn no_block_entity_setting_outlives_its_unloaded_column() {
        // Create keeps a motor's speed, a wheel's flow score and a powered shaft's engine in
        // the block entity (`KineticBlockEntity.write`/`read`): none of them stays in the level
        // once the column unloads, and each comes back only from that saved data.
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:water_wheel", vec![("facing", "east")]),
            ("create:powered_shaft", vec![("axis", "x")]),
            (
                "create:adjustable_chain_gearshift",
                vec![("axis", "x"), ("powered", "false")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, wheel, shaft, shift) = ([0, 8, 0], [3, 8, 0], [6, 8, 0], [9, 8, 0]);
        w.block_changed(0, motor, 0, 10);
        w.block_changed(0, wheel, 0, 11);
        w.block_changed(0, shaft, 0, 12);
        w.block_changed(0, shift, 0, 13);
        w.board_motor(0, motor, crate::board::Settings { row: 1, value: 32 });
        w.set_wheel_flow(0, wheel, -1);
        w.set_chain_signal(0, shift, 11);
        let engine = crate::steam::Output {
            direction: -1,
            efficiency: 1.0,
        };
        w.restore_shaft_steam(0, shaft, engine);
        // What each block entity writes with its column or its own data.
        let motors = w.column_settings(0, 0, 0);
        let flow = w.wheel_flow(0, wheel);
        let engines = [(shaft, w.shaft_steam(0, shaft))];
        let signal = w.saved_chain_signal(0, shift);
        assert_eq!(motors, vec![(motor, 32)]);
        assert_eq!(flow, Some(-1));
        assert_eq!(engines.as_slice(), [(shaft, engine)]);
        assert_eq!(signal, Some(11));
        w.column_unloaded(0, 0, 0);
        assert!(
            w.dims[0].settings.is_empty(),
            "a block entity's fields do not stay behind when its column unloads"
        );
        // They come back with the saved data and the blocks.
        w.load_settings(0, motors.into_iter());
        for (p, s) in [(motor, 10), (wheel, 11), (shaft, 12), (shift, 13)] {
            w.block_loaded(0, p, s);
        }
        w.restore_wheel_flow(0, wheel, i32::from(flow.unwrap()));
        w.restore_shaft_steam(0, shaft, engine);
        w.restore_chain_signal(0, shift, signal.unwrap());
        assert_eq!(w.motor_setting(0, motor), Some(32.0));
        assert_eq!(w.wheel_flow(0, wheel), Some(-1));
        assert_eq!(w.shaft_steam(0, shaft), engine);
        assert_eq!(w.saved_chain_signal(0, shift), signal);
    }

    #[test]
    fn loaded_sections_join_and_unloaded_columns_leave() {
        let mut w = world();
        let mut states = [0u32; 4096];
        // x 0..3 at y 0, z 0 of a section at (16, 64, 32): a motor then two shafts.
        states[0] = 5;
        states[1] = 2;
        states[2] = 2;
        w.section_loaded(0, [16, 64, 32], &states);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [18, 64, 32]), Some(16.0));
        w.column_unloaded(0, 1, 2);
        assert_eq!(w.speed(0, [18, 64, 32]), None);
        assert!(w.dims[0].kinetics.is_empty());
    }

    #[test]
    fn a_bearing_loaded_with_its_speed_is_not_queued_to_assemble() {
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:mechanical_bearing", vec![("facing", "up")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, bearing) = ([0, 7, 0], [0, 8, 0]);
        w.block_changed(0, motor, 0, 10);
        w.tick(0, &mut Vec::new());
        // Placed on a turning motor: `RotationPropagator.propagateNewSource` sets its speed and
        // calls `onSpeedChanged`, so it assembles on its next tick (`assembleNextTick`).
        w.block_changed(0, bearing, 0, 11);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, bearing), Some(16.0));
        assert_eq!(std::mem::take(&mut w.dims[0].bearing_checks), vec![bearing]);
        // Taken apart (nothing running) and its column saved and loaded again: Create's
        // `KineticBlockEntity.read` restores `Speed` 16 and no `onSpeedChanged` comes, so the
        // bearing stays apart (Java: a reloaded powered bearing standing apart keeps whatever
        // is in front of it in the world).
        let saved = [motor, bearing].map(|p| w.dims[0].kinetics.saved_state(p).unwrap());
        w.column_unloaded(0, 0, 0);
        for ((p, state), kinetic) in [motor, bearing].into_iter().zip([10, 11]).zip(saved) {
            w.block_loaded(0, p, state);
            assert!(w.dims[0].kinetics.restore_state(p, kinetic));
        }
        for _ in 0..3 {
            w.tick(0, &mut Vec::new());
        }
        assert_eq!(w.speed(0, bearing), Some(16.0));
        assert!(w.dims[0].bearing_checks.is_empty());
        // Its motor removed: `removeSource` → `onSpeedChanged(16)`, queued again.
        w.block_changed(0, motor, 10, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, bearing), Some(0.0));
        assert_eq!(w.dims[0].bearing_checks, vec![bearing]);
    }

    #[test]
    fn a_bearing_told_of_a_speed_change_between_ticks_can_act_on_it_next_tick() {
        // #644: the change reaches the bearing's `onSpeedChanged` between two solves (the host
        // flushes it before the bearings' tick, as `block_ticks` does). Its new speed is the
        // part's at once, so the next tick's `tick` finds it there.
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:mechanical_bearing", vec![("facing", "up")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, bearing) = ([0, 7, 0], [0, 8, 0]);
        w.block_changed(0, motor, 0, 10);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, bearing, 0, 11);
        w.tick(0, &mut Vec::new());
        w.dims[0].bearing_checks.clear();
        // The motor's speed set on its value box: `removeSource` and `propagateNewSource` each
        // call `onSpeedChanged`, so the flag is set twice over.
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -16.0,
                ..old
            },
        );
        w.flush_kinetic_callbacks(0);
        assert_eq!(w.speed(0, bearing), Some(-16.0));
        assert_eq!(w.dims[0].bearing_checks, vec![bearing, bearing]);
        assert!(
            !w.dims[0].kinetics.unsolved(bearing),
            "the speed the propagation gave it is known before the solve reports it"
        );
        // The solve over, the flag is the bearing's own `tick`'s to consume: it stays set.
        w.tick(0, &mut Vec::new());
        assert_eq!(w.dims[0].bearing_checks, vec![bearing, bearing]);
        assert!(!w.dims[0].kinetics.unsolved(bearing));
        w.dims[0].bearing_checks.clear();
        // Its motor removed.
        w.block_changed(0, motor, 10, 0);
        w.flush_kinetic_callbacks(0);
        assert_eq!(w.speed(0, bearing), Some(0.0));
        assert_eq!(w.dims[0].bearing_checks, vec![bearing]);
        assert!(!w.dims[0].kinetics.unsolved(bearing));
    }

    #[test]
    fn a_speed_change_rebases_a_bearing_s_turn_as_its_last_tick_left_it() {
        // #652: `onSpeedChanged` runs as the speed changes, on the angle the bearing's last tick
        // left (`tick` steps it each tick), and `assembleNextTick` is its next tick's.
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:mechanical_bearing", vec![("facing", "up")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, bearing) = ([0, 7, 0], [0, 8, 0]);
        w.block_changed(0, motor, 0, 10);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, bearing, 0, 11);
        w.tick(0, &mut Vec::new());
        w.dims[0].bearing_checks.clear();
        // Assembled at game time 90 at 16 rpm; its ticks to 99 leave 43.2° (`angle += 4.8f` nine
        // times).
        let structure = |kind, sails, turn| Windmill {
            blocks: vec![([0, 1, 0], 1)],
            sails,
            clockwise: true,
            kind,
            turn,
            stalled: false,
            extras: Default::default(),
            hinge: None,
        };
        let turn = |angle, since, rpm, limit| crate::bearing::Turn {
            angle,
            since,
            rpm,
            limit,
        };
        w.bearing_assembled(
            0,
            bearing,
            structure(BearingKind::Mechanical, 0, turn(0.0, 90, 16.0, None)),
        );
        for now in 91..=99 {
            w.bearing_ticked(0, bearing, now);
            assert!(w.dims[0].bearing_checks.is_empty());
        }
        assert_eq!(
            w.dims[0].windmills[&bearing].turn,
            turn(43.199_997, 99, 16.0, None)
        );
        // A sequenced gearshift's turn of 90° on the motor, which the bearing inherits.
        let context = crate::kinetics::Context {
            distance: false,
            value: 90.0,
            run: 1,
        };
        w.dims[0]
            .kinetics
            .set_sequence_context(motor, Some((context, 90.0 / 16.0)));
        // Its motor reversed on its value box after that tick: `removeSource` →
        // `onSpeedChanged(16)`, then `propagateNewSource` → `onSpeedChanged(0)`. The angle as
        // its tick at 99 left it is rounded, and the limit starts again from the context.
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -16.0,
                ..old
            },
        );
        w.flush_kinetic_callbacks(0);
        assert_eq!(w.dims[0].bearing_checks, vec![bearing, bearing]);
        assert_eq!(
            w.dims[0].windmills[&bearing].turn,
            turn(43.0, 99, -16.0, Some(90.0))
        );
        assert!(w.dims[0].windmill_changes.contains(&bearing));
        // Its tick at 100 steps the rounded angle on, as Java's does, and uses up the limit.
        w.bearing_ticked(0, bearing, 100);
        assert_eq!(
            w.dims[0].windmills[&bearing].turn,
            turn(38.2, 100, -16.0, Some(85.2))
        );
        // Its motor's removal, whose `onSpeedChanged` finds no context, leaves no limit.
        w.block_changed(0, motor, 10, 0);
        w.flush_kinetic_callbacks(0);
        assert_eq!(w.dims[0].windmills[&bearing].turn.limit, None);
        // A stalled structure holds its angle through a reversal, rounded or not.
        w.block_changed(0, motor, 0, 10);
        w.tick(0, &mut Vec::new());
        w.dims[0].bearing_checks.clear();
        w.dims[0]
            .kinetics
            .set_sequence_context(motor, Some((context, 90.0 / 16.0)));
        let stalled = w.dims[0].windmills.get_mut(&bearing).unwrap();
        stalled.stalled = true;
        stalled.turn.angle = 50.4;
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -16.0,
                ..old
            },
        );
        w.flush_kinetic_callbacks(0);
        let turn = w.dims[0].windmills[&bearing].turn;
        assert_eq!((turn.angle, turn.rpm, turn.limit), (50.4, 0.0, Some(90.0)));
    }

    #[test]
    fn a_windmills_turn_is_rebased_by_a_speed_change_with_no_flag() {
        // `WindmillBearingBlockEntity.onSpeedChanged` keeps the flag it had, and rounds the
        // angle as its tick left it, going on at what its sails generate.
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:windmill_bearing", vec![("facing", "up")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, windmill) = ([0, 7, 0], [0, 8, 0]);
        w.block_changed(0, motor, 0, 10);
        w.tick(0, &mut Vec::new());
        w.block_changed(0, windmill, 0, 11);
        w.tick(0, &mut Vec::new());
        w.windmill_assembled(
            0,
            windmill,
            11,
            Windmill {
                blocks: vec![([0, 1, 0], 1)],
                sails: 16,
                clockwise: true,
                kind: BearingKind::Windmill,
                turn: crate::bearing::Turn {
                    angle: 10.4,
                    since: 100,
                    rpm: 2.0,
                    limit: None,
                },
                stalled: false,
                extras: Default::default(),
                hinge: None,
            },
        );
        w.tick(0, &mut Vec::new());
        w.bearing_ticked(0, windmill, 100);
        assert!(w.dims[0].bearing_checks.is_empty());
        let old = w.dims[0].settings.get(&motor).copied().unwrap_or_default();
        w.set_settings(
            0,
            motor,
            10,
            crate::parts::Settings {
                motor_rpm: -16.0,
                ..old
            },
        );
        w.flush_kinetic_callbacks(0);
        let turn = w.dims[0].windmills[&windmill].turn;
        assert_eq!((turn.angle, turn.since, turn.rpm), (10.0, 100, 2.0));
        assert!(w.dims[0].bearing_checks.is_empty());
    }

    const COG_MOTOR: [i32; 3] = [0, 7, 0];
    const COG_Y: [i32; 3] = [0, 8, 0];
    const COG_BEARING: [i32; 3] = [0, 9, 0];
    /// Beside the cogwheel, where a small cogwheel meshes with another.
    const COG_HEAVY: [i32; 3] = [0, 8, 1];

    /// A motor facing up under a small cogwheel on y, that under the bearing facing up (`third`,
    /// the third state): the motor turns the network at 16 rpm, and a mechanical bearing's flag
    /// from its placement is spent. The engine ids of the motor and of the cog, which a second
    /// one may stand beside.
    fn cogged_bearing(third: &str) -> (CreateWorld, u32, u32) {
        let names = [
            ("create:creative_motor", vec![("facing", "up")]),
            ("create:cogwheel", vec![("axis", "y")]),
            (third, vec![("facing", "up")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        for (i, pos) in [COG_MOTOR, COG_Y, COG_BEARING].into_iter().enumerate() {
            w.block_changed(0, pos, 0, 10 + i as u32);
            w.tick(0, &mut Vec::new());
        }
        w.dims[0].bearing_checks.clear();
        (w, 10, 11)
    }

    /// A second cog beside the first (`handleAdded`) with twice the impact the motor has
    /// capacity, as a line of machines would have: the network costs more than it provides.
    fn heavy_cog(w: &mut CreateWorld, cog: u32) {
        w.block_changed(0, COG_HEAVY, 0, cog);
        w.dims[0].kinetics.set(
            COG_HEAVY,
            crate::kinetics::Part {
                impact: 2.0 * Block::CreativeMotor.capacity(),
                ..crate::kinetics::Part::cog(crate::kinetics::Axis::Y, false)
            },
        );
        w.tick(0, &mut Vec::new());
    }

    /// `getSpeed` and the `speed` field (`getTheoreticalSpeed`) of the bearing.
    fn speeds(w: &CreateWorld, pos: [i32; 3]) -> (Option<f32>, Option<f32>) {
        (w.speed(0, pos), w.theoretical(0, pos))
    }

    /// #661: `MechanicalBearingBlockEntity.tick` decides by the `speed` field, which overstress
    /// leaves; the structure turns at `getSpeed`, which overstress zeroes.
    #[test]
    fn an_overstressed_bearing_keeps_its_structure_and_stands_still() {
        use crate::bearing::{Assembly, RotationMode, assemble_next_tick};
        let (mut w, motor, cog) = cogged_bearing("create:mechanical_bearing");
        let structure = |turn| Windmill {
            blocks: vec![([0, 1, 0], 1)],
            sails: 0,
            clockwise: true,
            kind: BearingKind::Mechanical,
            turn,
            stalled: false,
            extras: Default::default(),
            hinge: None,
        };
        let turn = |angle, since, rpm| crate::bearing::Turn {
            angle,
            since,
            rpm,
            limit: None,
        };
        w.bearing_assembled(0, COG_BEARING, structure(turn(0.0, 0, 16.0)));
        for now in 1..=9 {
            w.bearing_ticked(0, COG_BEARING, now);
            assert!(w.dims[0].bearing_checks.is_empty());
        }
        // Overstressed: `getSpeed` is 0 and the field 16. `onSpeedChanged(16)` rounds the angle
        // and leaves the turn at 0 rpm.
        heavy_cog(&mut w, cog);
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].bearing_checks),
            vec![COG_BEARING]
        );
        let still = turn(43.0, 9, 0.0);
        assert_eq!(w.dims[0].windmills[&COG_BEARING].turn, still);
        for now in 10..=19 {
            w.bearing_ticked(0, COG_BEARING, now);
            assert!(w.dims[0].bearing_checks.is_empty());
        }
        assert_eq!(
            assemble_next_tick(true, 16.0, RotationMode::RotatePlace, 43.0),
            Assembly::Keep
        );
        assert_eq!(w.dims[0].windmills[&COG_BEARING].turn, turn(43.0, 19, 0.0));
        // The stress gone: `onSpeedChanged(0)` sets the flag and turns it on from where it stands.
        w.block_changed(0, COG_HEAVY, cog, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(speeds(&w, COG_BEARING), (Some(16.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].bearing_checks),
            vec![COG_BEARING]
        );
        assert_eq!(w.dims[0].windmills[&COG_BEARING].turn, turn(43.0, 19, 16.0));
        w.bearing_ticked(0, COG_BEARING, 20);
        assert!(w.dims[0].bearing_checks.is_empty());
        let angle = w.dims[0].windmills[&COG_BEARING].turn.angle;
        assert!((angle - 47.8).abs() < 1e-3, "{angle}");
        // Overstressed again, then its motor gone: `removeSource` zeroes the field too, and the
        // next tick puts the structure back.
        heavy_cog(&mut w, cog);
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].bearing_checks),
            vec![COG_BEARING]
        );
        w.block_changed(0, COG_MOTOR, motor, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(0.0)));
        // `KineticNetwork.remove`'s `updateFromNetwork` and `removeSource` each call
        // `onSpeedChanged`.
        assert_eq!(
            std::mem::take(&mut w.dims[0].bearing_checks),
            vec![COG_BEARING, COG_BEARING]
        );
        let stopped = turn(48.0, 20, 0.0);
        assert_eq!(w.dims[0].windmills[&COG_BEARING].turn, stopped);
        assert_eq!(
            assemble_next_tick(true, 0.0, RotationMode::RotatePlace, stopped.angle),
            Assembly::Disassemble
        );
    }

    /// A powered bearing standing apart (as one loaded with its speed is) takes the structure in
    /// front of it when its network turns overstressed: that `onSpeedChanged` sets its flag, and
    /// the `speed` field isn't 0.
    #[test]
    fn a_bearing_standing_apart_assembles_when_its_network_turns_overstressed() {
        use crate::bearing::{Assembly, RotationMode, assemble_next_tick};
        let (mut w, _motor, cog) = cogged_bearing("create:mechanical_bearing");
        assert!(w.dims[0].bearing_checks.is_empty());
        heavy_cog(&mut w, cog);
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].bearing_checks),
            vec![COG_BEARING]
        );
        assert_eq!(
            assemble_next_tick(false, 16.0, RotationMode::RotatePlace, 0.0),
            Assembly::Assemble
        );
    }

    /// `WindmillBearingBlockEntity.onSpeedChanged` keeps the flag under overstress too: the
    /// sails stay up, stand still (`getAngularSpeed` reads `getSpeed`) and their angle is rounded.
    #[test]
    fn an_overstressed_windmill_stays_assembled_and_stands_still() {
        let (mut w, _motor, cog) = cogged_bearing("create:windmill_bearing");
        w.windmill_assembled(
            0,
            COG_BEARING,
            12,
            Windmill {
                blocks: vec![([0, 1, 0], 1)],
                sails: 16,
                clockwise: true,
                kind: BearingKind::Windmill,
                turn: crate::bearing::Turn {
                    angle: 10.4,
                    since: 0,
                    rpm: 2.0,
                    limit: None,
                },
                stalled: false,
                extras: Default::default(),
                hinge: None,
            },
        );
        w.tick(0, &mut Vec::new());
        heavy_cog(&mut w, cog);
        let turn = w.dims[0].windmills[&COG_BEARING].turn;
        assert_eq!((turn.angle, turn.since, turn.rpm), (10.0, 0, 0.0));
        assert!(w.dims[0].bearing_checks.is_empty());
        w.block_changed(0, COG_HEAVY, cog, 0);
        w.tick(0, &mut Vec::new());
        let turn = w.dims[0].windmills[&COG_BEARING].turn;
        assert_eq!((turn.angle, turn.rpm), (10.0, 2.0));
        assert!(w.dims[0].bearing_checks.is_empty());
    }

    /// A running clock is told of each change of its speed, overstress and its end included:
    /// `onSpeedChanged` sets its flag whatever `getSpeed` does, and `tick` decides by the field.
    #[test]
    fn an_overstressed_clock_is_told_of_its_speed_and_keeps_its_hands() {
        use crate::bearing::Assembly;
        use crate::clock::assemble_next_tick;
        let (mut w, motor, cog) = cogged_bearing("create:clockwork_bearing");
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING],
            "the flag from its placement"
        );
        w.dims[0].lifts.clocks.insert(
            COG_BEARING,
            crate::lifts::RunningClock {
                clock: Default::default(),
                facing: crate::kinetics::Dir::Up,
                rpm: 16.0,
                hour: vec![([0, 1, 0], 1)],
                minute: None,
            },
        );
        heavy_cog(&mut w, cog);
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING]
        );
        assert_eq!(assemble_next_tick(true, 16.0), Assembly::Keep);
        w.block_changed(0, COG_HEAVY, cog, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(speeds(&w, COG_BEARING), (Some(16.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING]
        );
        // Its motor gone while overstressed: shown 0 before and after, the field 0 now, and
        // `KineticNetwork.remove` with `removeSource` each call `onSpeedChanged`.
        heavy_cog(&mut w, cog);
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING]
        );
        w.block_changed(0, COG_MOTOR, motor, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(0.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING, COG_BEARING]
        );
        assert_eq!(assemble_next_tick(true, 0.0), Assembly::Disassemble);
    }

    /// A clock standing apart takes the hands in front of it whenever its speed changes, at
    /// any speed: its network turning overstressed, or its motor leaving while it is, each
    /// `onSpeedChanged` is a flag, and `assemble` asks for no speed.
    #[test]
    fn a_clock_standing_apart_takes_its_hands_when_its_network_turns_overstressed() {
        use crate::bearing::Assembly;
        use crate::clock::assemble_next_tick;
        let (mut w, motor, cog) = cogged_bearing("create:clockwork_bearing");
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING],
            "the flag from its placement"
        );
        heavy_cog(&mut w, cog);
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(16.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING]
        );
        assert_eq!(assemble_next_tick(false, 16.0), Assembly::Assemble);
        w.block_changed(0, COG_MOTOR, motor, 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(speeds(&w, COG_BEARING), (Some(0.0), Some(0.0)));
        assert_eq!(
            std::mem::take(&mut w.dims[0].lifts.clock_checks),
            vec![COG_BEARING, COG_BEARING]
        );
        assert_eq!(assemble_next_tick(false, 0.0), Assembly::Assemble);
    }

    #[test]
    fn a_windmills_angle_is_saved_with_its_column() {
        let names = [("create:windmill_bearing", vec![("facing", "up")])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [0, 8, 0];
        w.block_changed(0, pos, 0, 10);
        // Its sails assembled (`assemble`): sixteen turn it at 2 rpm (`getGeneratedSpeed`,
        // `windmillSailsPerRPM` 8), from game time 100 at angle 0 (`convertToAngular` is 0.3°
        // a tick, so 0.6° a tick here).
        w.windmill_assembled(
            0,
            pos,
            10,
            Windmill {
                blocks: vec![([0, 1, 0], 10)],
                sails: 16,
                clockwise: true,
                kind: BearingKind::Windmill,
                turn: crate::bearing::Turn {
                    angle: 0.0,
                    since: 100,
                    rpm: 2.0,
                    limit: None,
                },
                stalled: false,
                extras: Default::default(),
                hinge: None,
            },
        );
        w.tick(0, &mut Vec::new());
        // The column saved at game time 125 (15° turned) and loaded again (`write`'s `Angle`
        // and `read`): the windmill goes on turning from where it was, at the speed its sails
        // give it.
        let saved = w.column_windmills(0, 0, 0);
        w.column_unloaded(0, 0, 0);
        w.load_windmills(0, saved.into_iter());
        w.block_loaded(0, pos, 10);
        let m = w.dims[0].windmills.get(&pos).expect("the windmill again");
        assert_eq!(m.kind, BearingKind::Windmill);
        assert_eq!(m.turn.rpm, 2.0);
        assert!((m.turn.angle_at(125) - 15.0).abs() < 1e-3);
        assert!((m.turn.angle_at(150) - 30.0).abs() < 1e-3);
    }

    #[test]
    fn a_structure_turns_one_tick_for_each_of_its_bearing_s() {
        use crate::bearing::Turn;
        let mut t = Turn {
            angle: 10.0,
            since: 100,
            rpm: 10.0,
            limit: Some(7.0),
        };
        for (now, angle, left) in [(101, 13.0, 4.0), (500, 16.0, 1.0), (501, 17.0, 0.0)] {
            t.step(now);
            assert_eq!((t.angle, t.since, t.limit), (angle, now, Some(left)));
        }
        // The clock never goes back for it.
        t.settle(400);
        assert_eq!((t.angle, t.since), (17.0, 501));
    }

    #[test]
    fn a_structure_saved_as_an_actor_held_it_goes_on_from_its_angle() {
        use crate::bearing::Turn;
        for (kind, speed, stalled, rpm) in [
            (BearingKind::Mechanical, 4.0, false, 4.0),
            (BearingKind::Mechanical, -4.0, false, -4.0),
            (BearingKind::Windmill, 1.0, false, 2.0),
            // Stopped or overstressed, and held in its first tick already.
            (BearingKind::Mechanical, 0.0, false, 0.0),
            (BearingKind::Mechanical, 4.0, true, 0.0),
        ] {
            let mut w = Windmill {
                blocks: vec![],
                sails: 16,
                clockwise: true,
                kind,
                turn: Turn {
                    angle: 90.0,
                    since: 100,
                    rpm: 0.0,
                    limit: Some(45.0),
                },
                stalled,
                extras: Default::default(),
                hinge: None,
            };
            assert_eq!(w.goes_on(500, speed, 8), rpm != 0.0, "{kind:?} {speed}");
            assert_eq!(w.turn.angle_at(499), 90.0);
            let turned = crate::kinetics::convert_to_angular(rpm);
            assert_eq!(w.turn.angle_at(500), 90.0 + turned, "{kind:?} {speed}");
            assert_eq!(w.turn.limit, Some(45.0));
            // One that turns at its bearing's speed is left alone.
            let turn = w.turn;
            assert!(!w.goes_on(510, speed, 8));
            assert_eq!(w.turn, turn);
        }
    }

    /// The bearing's chunk came back to a line that turns at another speed: its network took it
    /// without an `onSpeedChanged`, and `tick` reads `getSpeed` all the same.
    #[test]
    fn a_bearing_back_on_a_line_that_was_reversed_turns_as_the_line_does() {
        use crate::bearing::Turn;
        let motor = [0, 8, 0];
        let pos = [0, 9, 0];
        for stalled in [false, true] {
            let mut w = world();
            w.dims[0].kinetics.set(
                motor,
                crate::kinetics::Part {
                    generated: 8.0,
                    capacity: 128.0,
                    ..crate::kinetics::Part::half(crate::kinetics::Dir::Up)
                },
            );
            let bearing = crate::kinetics::Part::half(crate::kinetics::Dir::Down);
            w.dims[0].kinetics.set(pos, bearing);
            for _ in 0..5 {
                w.tick(0, &mut Vec::new());
            }
            assert_eq!(w.speed(0, pos), Some(8.0));
            let turn = Turn {
                angle: 90.5,
                since: 100,
                rpm: if stalled { 0.0 } else { -16.0 },
                limit: None,
            };
            let m = Windmill {
                blocks: vec![([0, 1, 0], 2)],
                sails: 0,
                clockwise: true,
                kind: BearingKind::Mechanical,
                turn,
                stalled,
                extras: Default::default(),
                hinge: None,
            };
            w.dims[0].windmills.insert(pos, m);
            w.dims[0].windmill_changes.clear();
            w.bearing_ticked(0, pos, 500);
            let turn = w.dims[0].windmills[&pos].turn;
            let speed = if stalled { 0.0 } else { 8.0 };
            let step = crate::kinetics::convert_to_angular(speed);
            assert_eq!((turn.rpm, turn.angle), (speed, 90.5 + step));
            assert_eq!(w.dims[0].windmill_changes.is_empty(), stalled);
        }
    }

    #[test]
    fn analog_chain_sweep_breaks_on_tick_118() {
        let names = [
            ("create:creative_motor", vec![("facing", "east")]),
            (
                "create:adjustable_chain_gearshift",
                vec![("axis", "x"), ("powered", "false")],
            ),
            (
                "create:adjustable_chain_gearshift",
                vec![("axis", "x"), ("powered", "true")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [0, 8, 0];
        let strengths = [
            7, 5, 0, 5, 13, 1, 14, 0, 10, 12, 1, 6, 8, 5, 7, 5, 10, 14, 5, 3, 11,
        ];
        let mut state = 11;
        for tick in 0..120 {
            if tick == 1 {
                w.block_changed(0, [-1, 8, 0], 0, 10);
            }
            if tick == 2 {
                w.set_settings(
                    0,
                    [-1, 8, 0],
                    10,
                    Settings {
                        motor_rpm: 32.0,
                        ..Settings::default()
                    },
                );
            }
            if tick == 10 {
                w.block_changed(0, pos, 0, state);
            }
            if (38..=118).contains(&tick) && (tick - 38) % 4 == 0 {
                let signal = strengths[(tick - 38) / 4];
                let next = if signal == 0 { 11 } else { 12 };
                if next != state {
                    w.apply_block_change(0, pos, state, next, true);
                    state = next;
                }
                w.set_chain_signal(0, pos, signal);
            }
            let mut events = Vec::new();
            w.tick(0, &mut events);
            let broke = events
                .iter()
                .any(|e| matches!(e, Event::Break {pos: p} if *p == pos));
            assert_eq!(
                broke,
                tick == 118,
                "Java stays at 32 rpm until signal 11 on tick 118 (checkpoint 119 is air), tick {tick}"
            );
            if (10..118).contains(&tick) {
                assert_eq!(w.speed(0, pos), Some(32.0));
            }
        }
    }

    #[test]
    fn chain_drives_shape_their_chain_and_follow_the_signal() {
        let drive = |part| vec![("axis", "x"), ("axis_along_first", "false"), ("part", part)];
        let gearshift = |part, powered| {
            vec![
                ("axis", "x"),
                ("axis_along_first", "false"),
                ("part", part),
                ("powered", powered),
            ]
        };
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:encased_chain_drive", drive("none")),
            ("create:encased_chain_drive", drive("end")),
            (
                "create:adjustable_chain_gearshift",
                gearshift("none", "false"),
            ),
            (
                "create:adjustable_chain_gearshift",
                gearshift("start", "false"),
            ),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [-1, 0, 0], 0, 14);
        w.block_changed(0, [0, 0, 0], 0, 12);
        w.block_changed(0, [0, 0, 1], 0, 10);
        // Placed: both are shaped (the gearshift starts the chain south, the drive ends it),
        // and the gearshift's signal is read.
        let shapes = w.take_chain_shapes(0);
        let part = |p: [i32; 3]| shapes.iter().find(|s| s.0 == p).map(|s| s.1.part);
        assert_eq!(part([0, 0, 0]), Some(crate::chain::Part::Start));
        assert_eq!(part([0, 0, 1]), Some(crate::chain::Part::End));
        assert_eq!(w.take_redstone(0), [[0, 0, 0]]);
        assert!(w.reads_signal(12) && !w.reads_signal(10));
        // The glue sets them; nothing more to shape.
        w.block_changed(0, [0, 0, 0], 12, 13);
        w.block_changed(0, [0, 0, 1], 10, 11);
        assert!(w.take_chain_shapes(0).is_empty());
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [0, 0, 1]), Some(16.0));
        // A signal of 7: the chain turns at 1.5 times the gearshift.
        w.set_chain_signal(0, [0, 0, 0], 7);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [0, 0, 0]), Some(16.0));
        assert_eq!(w.speed(0, [0, 0, 1]), Some(24.0));
        // A neighbour's `neighborChanged` shapes nothing (`updateShape` alone does).
        w.neighbor_changed(0, [0, 0, 1], 11);
        assert!(w.take_chain_shapes(0).is_empty());
    }

    #[test]
    fn creates_chain_drives_take_another_mods_chain_drive_into_their_chain() {
        use crate::chain::{Drive, Part as P};
        use crate::kinetics::{Axis, Chain, Part};
        let (mut w, id) = chain_world();
        // Create's drive about x, its chain along z (`axis_along_first=false`), alone.
        let (create, addon) = ([0, 64, 0], [0, 64, 1]);
        w.block_changed(
            0,
            create,
            0,
            id("create:encased_chain_drive", Axis::X, false, P::None),
        );
        assert!(w.take_chain_shapes(0).is_empty());
        // Another mod's drive south of it, at the chain's end (going on north), turning at
        // 16 RPM with a modifier of 2, as an adjustable chain gearshift with a signal.
        let chain = |negative| Chain {
            along: Axis::Z,
            positive: false,
            negative,
            modifier: 2.0,
        };
        let part = |negative| Part {
            chain: Some(chain(negative)),
            generated: 16.0,
            capacity: 4.0,
            ..Part::shaft(Axis::X)
        };
        w.set_addon_part(0, addon, Some(part(true)));
        // Create's drive starts its chain toward it; the addon's state stays its mod's.
        assert_eq!(
            w.take_chain_shapes(0),
            [(
                create,
                Drive {
                    axis: Axis::X,
                    part: P::Start,
                    along_first: false,
                }
            )]
        );
        let start = id("create:encased_chain_drive", Axis::X, false, P::Start);
        w.block_changed(
            0,
            create,
            id("create:encased_chain_drive", Axis::X, false, P::None),
            start,
        );
        assert!(w.take_chain_shapes(0).is_empty());
        assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
        // `ChainDriveBlock.getRotationSpeedModifier`: the addon's modifier over Create's.
        assert_eq!(w.speed(0, addon), Some(16.0));
        assert_eq!(w.speed(0, create), Some(32.0));
        // Its chain no longer reaches north: Create's drive keeps its chain toward it, as it
        // does with any drive beside it (`updateShape` ends a chain only where no drive is),
        // but the addon, the source, conveys nothing through a chain of its own that doesn't
        // reach (`getConveyedSpeed`, `areBlocksConnected` from its side).
        w.set_addon_part(0, addon, Some(part(false)));
        assert!(w.take_chain_shapes(0).is_empty());
        assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
        assert_eq!(w.speed(0, addon), Some(16.0));
        assert_eq!(w.speed(0, create), Some(0.0));
        // Gone: Create's drive is alone again.
        w.set_addon_part(0, addon, None);
        assert_eq!(
            w.take_chain_shapes(0),
            [(
                create,
                Drive {
                    axis: Axis::X,
                    part: P::None,
                    along_first: false,
                }
            )]
        );
    }

    /// Another mod's chain drive whose block entity loads with its chunk tells no one: Java
    /// shapes nothing on a load, so Create's drives beside it keep the chain they were saved
    /// with.
    #[test]
    fn another_mods_drive_loading_leaves_a_saved_chain_as_it_was() {
        use crate::chain::Part as P;
        use crate::kinetics::{Axis, Chain, Part};
        let (mut w, id) = chain_world();
        let addon = [0, 64, 1];
        let chain = |positive, negative| Part {
            chain: Some(Chain {
                along: Axis::Z,
                positive,
                negative,
                modifier: 1.0,
            }),
            ..Part::shaft(Axis::X)
        };
        // Create's drives north (starting the chain) and south (ending it) of the addon's, in
        // the middle; then the addon's on its own between two of Create's on another axis.
        w.block_changed(
            0,
            [0, 64, 0],
            0,
            id("create:encased_chain_drive", Axis::X, false, P::Start),
        );
        w.block_changed(
            0,
            [0, 64, 2],
            0,
            id("create:encased_chain_drive", Axis::X, false, P::End),
        );
        w.block_changed(
            0,
            [5, 64, 0],
            0,
            id("create:encased_chain_drive", Axis::X, false, P::Start),
        );
        let _ = w.take_chain_shapes(0);
        w.set_addon_part_quietly(0, addon, Some(chain(true, true)));
        assert!(w.take_chain_shapes(0).is_empty());
        w.set_addon_part_quietly(0, [5, 64, 1], Some(chain(false, true)));
        assert!(w.take_chain_shapes(0).is_empty());
        // Placed whole, the chain is as Create would shape it: nothing changes.
        w.set_addon_part(0, addon, Some(chain(true, true)));
        assert!(w.take_chain_shapes(0).is_empty());
    }

    /// A save that doesn't agree with itself (Create's drive alone, another mod's drive beside it
    /// whose chain reaches it) loads as it was, as in Java, where nothing reshapes on a load; the
    /// next change to the addon's block reshapes Create's drive (`updateNeighbourShapes`), and
    /// one written with `UPDATE_KNOWN_SHAPE`, as a contraption takes the block, doesn't.
    #[test]
    fn another_mods_drive_reshapes_create_s_on_a_change_and_not_on_a_load() {
        use crate::chain::{Drive, Part as P};
        use crate::kinetics::{Axis, Chain, Part};
        let (mut w, id) = chain_world();
        let (create, addon) = ([0, 64, 0], [0, 64, 1]);
        let lone = id("create:encased_chain_drive", Axis::X, false, P::None);
        w.block_changed(0, create, 0, lone);
        assert!(w.take_chain_shapes(0).is_empty());
        let part = Part {
            chain: Some(Chain {
                along: Axis::Z,
                positive: false,
                negative: true,
                modifier: 1.0,
            }),
            ..Part::shaft(Axis::X)
        };
        w.set_addon_part_quietly(0, addon, Some(part));
        assert!(w.take_chain_shapes(0).is_empty());
        // Its block changed (or its mod refreshed it) with the same part: Create's drive starts
        // the chain toward it.
        w.set_addon_part(0, addon, Some(part));
        let start = Drive {
            axis: Axis::X,
            part: P::Start,
            along_first: false,
        };
        assert_eq!(w.take_chain_shapes(0), [(create, start)]);
        w.block_changed(
            0,
            create,
            lone,
            id("create:encased_chain_drive", Axis::X, false, P::Start),
        );
        assert!(w.take_chain_shapes(0).is_empty());
        // Taken without shape updates, Create's drive keeps its chain toward the empty space.
        w.set_addon_part_quietly(0, addon, None);
        assert!(w.take_chain_shapes(0).is_empty());
        // Another mod's block beside it that isn't a chain drive: a change to it ends the chain
        // toward it, as `updateShape` does for any block that isn't a drive.
        w.set_addon_part(0, addon, Some(Part::shaft(Axis::X)));
        assert_eq!(
            w.take_chain_shapes(0),
            [(
                create,
                Drive {
                    part: P::None,
                    ..start
                }
            )]
        );
    }

    #[test]
    fn committed_known_shape_change_keeps_the_written_state_without_reshaping_the_chain() {
        use crate::{chain::Part, kinetics::Axis};
        let (mut w, id) = chain_world();
        let state = id("create:encased_chain_drive", Axis::X, false, Part::None);
        let first = [0, 64, 0];
        let second = [0, 64, 1];
        w.block_changed(0, first, 0, state);
        assert!(w.take_chain_shapes(0).is_empty());

        w.apply_block_change(0, second, 0, state, true);
        assert_eq!(w.state_at(0, second), Some(state));
        assert!(w.take_chain_shapes(0).is_empty());

        w.block_changed(0, second, state, 0);
        w.block_changed(0, second, 0, state);
        let shapes = w.take_chain_shapes(0);
        assert!(shapes.iter().any(|(p, _)| *p == first));
        assert!(shapes.iter().any(|(p, _)| *p == second));
    }

    /// Every encased chain drive and adjustable chain gearshift state (unpowered), and the
    /// state id of one.
    fn chain_world() -> (
        CreateWorld,
        impl Fn(&str, crate::kinetics::Axis, bool, crate::chain::Part) -> u32,
    ) {
        use crate::kinetics::Axis;
        let mut names: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
        let mut keys = Vec::new();
        for block in [
            "create:encased_chain_drive",
            "create:adjustable_chain_gearshift",
        ] {
            for (axis, a) in [(Axis::X, "x"), (Axis::Y, "y"), (Axis::Z, "z")] {
                for (along, f) in [(true, "true"), (false, "false")] {
                    for part in ["start", "middle", "end", "none"] {
                        let mut props = vec![("axis", a), ("axis_along_first", f), ("part", part)];
                        if block == "create:adjustable_chain_gearshift" {
                            props.push(("powered", "false"));
                        }
                        names.push((block, props));
                        keys.push((block, axis, along, part));
                    }
                }
            }
        }
        let w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let id = move |block: &str, axis, along, part: crate::chain::Part| {
            let i = keys
                .iter()
                .position(|k| *k == (block, axis, along, part.name()))
                .unwrap();
            10 + i as u32
        };
        (w, id)
    }

    /// The host's block change (`set`): the engine told, then the neighbours' `neighborChanged`.
    fn set_chain_block(w: &mut CreateWorld, pos: [i32; 3], new: u32) {
        let old = w.state_at(0, pos).unwrap_or(0);
        w.block_changed(0, pos, old, new);
        for d in crate::kinetics::Dir::ALL {
            let o = d.offset();
            let at = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            if let Some(s) = w.state_at(0, at) {
                w.neighbor_changed(0, at, s);
            }
        }
    }

    #[test]
    fn a_drive_freed_by_its_partner_s_removal_joins_the_one_above_at_once() {
        // create-sunrise#94: Java at tick 30 and, after the gearshift north is removed, 32.
        use crate::chain::{Drive, Part};
        use crate::kinetics::Axis;
        let (mut w, id) = chain_world();
        let (gearshift, drive) = (
            "create:adjustable_chain_gearshift",
            "create:encased_chain_drive",
        );
        let (north, here, above) = ([0, 8, -1], [0, 8, 0], [0, 9, 0]);
        set_chain_block(&mut w, north, id(gearshift, Axis::X, false, Part::Start));
        set_chain_block(&mut w, here, id(drive, Axis::X, false, Part::End));
        set_chain_block(&mut w, above, id(gearshift, Axis::X, true, Part::None));
        assert!(w.take_chain_shapes(0).is_empty());
        set_chain_block(&mut w, north, 0);
        // ChainDriveBlock.updateShape: the drive loses its chain, so the gearshift above joins
        // it, so it joins the gearshift: one chain along y, in the same block change.
        let mut shapes = w.take_chain_shapes(0);
        shapes.sort_by_key(|s| s.0);
        let along_y = |part| Drive {
            axis: Axis::X,
            part,
            along_first: true,
        };
        assert_eq!(
            shapes,
            [(here, along_y(Part::Start)), (above, along_y(Part::End))]
        );
    }

    #[test]
    fn a_lone_drive_wrenched_into_line_joins_the_chain_at_once() {
        // create-sunrise#97: Java at tick 46, then 48 after the wrench on the drive's top.
        use crate::chain::{Drive, Part};
        use crate::kinetics::Axis;
        let (mut w, id) = chain_world();
        let (gearshift, drive) = (
            "create:adjustable_chain_gearshift",
            "create:encased_chain_drive",
        );
        let (shift_at, drive_at) = ([0, 8, 2], [0, 8, 3]);
        set_chain_block(&mut w, shift_at, id(gearshift, Axis::X, true, Part::None));
        set_chain_block(&mut w, drive_at, id(drive, Axis::Z, true, Part::None));
        assert!(w.take_chain_shapes(0).is_empty());
        // ChainDriveBlock.updateAfterWrenched: turned about y onto x, it ends the gearshift's
        // chain along z.
        let end = Drive {
            axis: Axis::X,
            part: Part::End,
            along_first: false,
        };
        assert_eq!(w.chain_after_wrenched(0, drive_at, Axis::X), end);
        // Set as the axis turn alone, the shape updates it causes join both.
        let turned = id(drive, Axis::X, true, Part::None);
        w.switching_block_state(0, drive_at, turned);
        set_chain_block(&mut w, drive_at, turned);
        let mut shapes = w.take_chain_shapes(0);
        shapes.sort_by_key(|s| s.0);
        let start = Drive {
            part: Part::Start,
            ..end
        };
        assert_eq!(shapes, [(shift_at, start), (drive_at, end)]);
    }

    #[test]
    fn creates_drive_wrenched_beside_another_mods_drive_joins_its_chain() {
        // `ChainDriveBlock.updateAfterWrenched` reads its neighbours through `updateShape`,
        // which takes any chain drive's state, another mod's included.
        use crate::chain::{Drive, Part as P};
        use crate::kinetics::{Axis, Chain, Part};
        let (mut w, id) = chain_world();
        let drive = "create:encased_chain_drive";
        let (addon, drive_at) = ([0, 8, 2], [0, 8, 3]);
        set_chain_block(&mut w, drive_at, id(drive, Axis::Z, true, P::None));
        // Another mod's drive about x north of it, starting a chain south along z.
        w.set_addon_part(
            0,
            addon,
            Some(Part {
                chain: Some(Chain {
                    along: Axis::Z,
                    positive: true,
                    negative: false,
                    modifier: 1.0,
                }),
                generated: 16.0,
                capacity: 4.0,
                ..Part::shaft(Axis::X)
            }),
        );
        assert!(w.take_chain_shapes(0).is_empty());
        // Turned about y onto x, Create's drive ends the addon's chain.
        let end = Drive {
            axis: Axis::X,
            part: P::End,
            along_first: false,
        };
        assert_eq!(w.chain_after_wrenched(0, drive_at, Axis::X), end);
        // Set in that state, nothing is reshaped, the addon's state stays its mod's, and its
        // speed carries through the chain.
        let turned = id(drive, Axis::X, false, P::End);
        w.switching_block_state(0, drive_at, turned);
        set_chain_block(&mut w, drive_at, turned);
        assert!(w.take_chain_shapes(0).is_empty());
        assert_eq!(addon_ticks(&mut w, 4), NO_BREAKS);
        assert_eq!(w.speed(0, drive_at), Some(16.0));
    }

    #[test]
    fn a_drive_placed_as_its_column_unloads_still_joins() {
        // create-sunrise#98: Java at tick 6 and, after the drive is placed and the column
        // reloads in the same tick, 7.
        use crate::chain::{Drive, Part};
        use crate::kinetics::Axis;
        let (mut w, id) = chain_world();
        let (gearshift, drive) = (
            "create:adjustable_chain_gearshift",
            "create:encased_chain_drive",
        );
        let (shift_at, drive_at) = ([0, 8, 0], [0, 8, 1]);
        set_chain_block(&mut w, shift_at, id(gearshift, Axis::X, true, Part::None));
        assert!(w.take_chain_shapes(0).is_empty());
        let placed = id(drive, Axis::X, true, Part::None);
        set_chain_block(&mut w, drive_at, placed);
        // The column unloads and loads again before the host carries the shapes out: they
        // belong to the change already made (`getStateForPlacement`, `updateShape`).
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, shift_at, id(gearshift, Axis::X, true, Part::None));
        w.block_loaded(0, drive_at, placed);
        let mut shapes = w.take_chain_shapes(0);
        shapes.sort_by_key(|s| s.0);
        let along_z = |part| Drive {
            axis: Axis::X,
            part,
            along_first: false,
        };
        assert_eq!(
            shapes,
            [
                (shift_at, along_z(Part::Start)),
                (drive_at, along_z(Part::End))
            ]
        );
    }

    #[test]
    fn loaded_chain_signal_precedes_base_attachment() {
        let names = [
            ("create:creative_motor", vec![("facing", "south")]),
            (
                "create:adjustable_chain_gearshift",
                vec![
                    ("axis", "z"),
                    ("axis_along_first", "true"),
                    ("part", "start"),
                    ("powered", "true"),
                ],
            ),
            (
                "create:encased_chain_drive",
                vec![("axis", "z"), ("axis_along_first", "true"), ("part", "end")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let positions = [[0, 8, -1], [0, 8, 0], [1, 8, 0]];
        for (i, p) in positions.into_iter().enumerate() {
            w.block_changed(0, p, 0, 10 + i as u32);
        }
        w.set_settings(
            0,
            positions[0],
            10,
            Settings {
                motor_rpm: 32.0,
                ..Settings::default()
            },
        );
        w.tick(0, &mut Vec::new());
        w.set_chain_signal(0, positions[1], 3);
        w.tick(0, &mut Vec::new());
        let saved = positions.map(|p| w.dims[0].kinetics.saved_state(p).unwrap());
        let signal = w.saved_chain_signal(0, positions[1]).unwrap();
        w.column_unloaded(0, 0, -1);
        w.column_unloaded(0, 0, 0);
        w.load_settings(0, [(positions[0], 32)].into_iter());
        for (i, p) in positions.into_iter().enumerate() {
            w.block_loaded(0, p, 10 + i as u32);
            w.restore_chain_signal(0, p, signal);
            assert!(w.dims[0].kinetics.restore_state(p, saved[i]));
        }
        w.set_chain_signal(0, positions[1], 3);
        w.tick(0, &mut Vec::new());
        // chain-active-tiny: completed tick 8, Java keeps 32 and 40 RPM.
        assert_eq!(w.saved_chain_signal(0, positions[1]), Some(3));
        assert_eq!(w.speed(0, positions[1]), Some(32.0));
        assert_eq!(w.speed(0, positions[2]), Some(40.0));
        assert_eq!(w.dims[0].kinetics.flicker_score(positions[1]), 0);
    }

    #[test]
    fn initial_zero_chain_poll_does_not_detach() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [
                ("create:creative_motor", vec![("facing", "east")]),
                ("create:adjustable_chain_gearshift", vec![("axis", "x")]),
            ]
            .into_iter()
            .map(|(n, p)| (n, p.into_iter())),
        ));
        w.block_loaded(0, [-1, 8, 0], 10);
        w.block_loaded(0, [0, 8, 0], 11);
        w.tick(0, &mut Vec::new());
        let before = w.dims[0].kinetics.flicker_score([0, 8, 0]);
        w.set_chain_signal(0, [0, 8, 0], 0);
        w.tick(0, &mut Vec::new());
        assert_eq!(
            w.dims[0].kinetics.flicker_score([0, 8, 0]),
            (before - 1).max(0)
        );
    }

    #[test]
    fn loaded_sequencer_continues_saved_timer() {
        use crate::sequencer::{Instruction, Kind, Run, Speed};
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [(
                "create:sequenced_gearshift",
                [("axis", "x"), ("state", "1"), ("vertical", "false")].into_iter(),
            )]
            .into_iter(),
        ));
        let pos = [0, 8, 0];
        w.block_loaded(0, pos, 10);
        w.set_sequencer_instructions(
            0,
            pos,
            vec![Instruction {
                kind: Kind::TurnAngle,
                speed: Speed::ForwardFast,
                value: 90,
            }],
            false,
        );
        let mut kinetic = w.dims[0].kinetics.saved_state(pos).unwrap();
        kinetic.speed = 32.0;
        w.dims[0].kinetics.restore_state(pos, kinetic);
        let read_state = w.dims[0].kinetics.saved_state(pos).unwrap();
        // Java c37: completed tick 22 saved these fields; read does not call
        // onSpeedChanged. The unchanged 32 RPM report must leave the timer alone.
        w.restore_sequencer(
            0,
            pos,
            Run {
                current: 0,
                duration: 7,
                progress: 19.2,
                timer: 2,
                powered_before: true,
            },
        );
        assert_eq!(w.dims[0].kinetics.saved_state(pos), Some(read_state));
        w.dims[0].kinetics.tick_sequencer(pos);
        let s = w.dims[0].kinetics.sequencer(pos).unwrap();
        assert_eq!((s.duration, s.timer), (7, 3));
        assert_eq!(s.progress, 28.800001);
    }

    #[test]
    fn replacing_a_sequencer_program_commits_before_the_next_kinetic_tick() {
        use crate::sequencer::{Instruction, Kind, Run};
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names = [
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("3")),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        // ConfigureSequencedGearshiftPacket.applySettings calls run(-1) even while
        // AWAIT's modifier is zero (no detachKinetics), then commits state 0 now.
        for kind in [Kind::Await, Kind::TurnDistance] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            let pos = [0, 8, 0];
            w.block_changed(0, [-1, 8, 0], 0, 12);
            w.set_motor(0, [-1, 8, 0], 32.0);
            w.block_changed(0, pos, 0, 11);
            let instructions = vec![
                Instruction::new(Kind::TurnAngle, 90),
                Instruction::new(Kind::Delay, 3),
                Instruction::new(kind, 1),
            ];
            w.set_sequencer_instructions(0, pos, instructions.clone(), false);
            w.restore_sequencer(
                0,
                pos,
                Run {
                    current: 2,
                    duration: if kind == Kind::Await { -1 } else { 18 },
                    progress: 0.0,
                    timer: 0,
                    powered_before: false,
                },
            );
            level_tick(&mut w);
            assert_eq!(w.speed(0, pos), Some(32.0));
            // Java transmission-sequencer tick 100: the unpowered packet stops it, and its
            // state write clears the entity at once.
            w.set_sequencer_instructions(0, pos, instructions, true);
            assert_eq!(w.speed(0, pos), Some(0.0));
            let writes = w.take_sequencer_writes(0);
            assert_eq!(writes, [(pos, 0)]);
            show_writes(&mut w, writes);
            // Tick 101: it attaches again on its own tick.
            level_tick(&mut w);
            assert_eq!(w.state_at(0, pos), Some(10));
            assert_eq!(w.speed(0, pos), Some(32.0));
            assert!(
                w.dims[0]
                    .kinetics
                    .saved_state(pos)
                    .unwrap()
                    .source
                    .is_some()
            );
            assert_eq!(w.sequencer_run(0, pos).unwrap().current, -1);
        }
    }

    #[test]
    fn sequencer_instruction_change_attaches_on_the_following_tick() {
        use crate::sequencer::{Instruction, Kind};
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names = [
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
            ("create:sequenced_gearshift", seq("2")),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        fn level_tick(w: &mut CreateWorld) -> Vec<([i32; 3], u8)> {
            let (_, writes) = w.tick(0, &mut Vec::new());
            show_writes(w, writes.clone());
            writes
        }
        let pos = [0, 8, 0];
        w.block_changed(0, [-1, 8, 0], 0, 13);
        w.set_motor(0, [-1, 8, 0], 32.0);
        w.block_changed(0, pos, 0, 10);
        w.tick(0, &mut Vec::new());
        w.set_sequencer_instructions(
            0,
            pos,
            vec![
                Instruction::new(Kind::TurnAngle, 90),
                Instruction::new(Kind::Delay, 3),
                Instruction::new(Kind::Await, -1),
            ],
            false,
        );
        w.sequencer_redstone(0, pos, true, false);
        let writes = w.take_sequencer_writes(0);
        assert_eq!(writes, [(pos, 1)]);
        show_writes(&mut w, writes);
        // Java at 32 rpm: ceil(90 / 9.6) + 2 = 12 ticks, then run(1).
        for _ in 0..12 {
            assert!(level_tick(&mut w).is_empty());
        }
        assert_eq!(level_tick(&mut w), [(pos, 2)]);
        // Java issue #20 tick 36: DELAY starts with no source or speed.
        let saved = w.dims[0].kinetics.saved_state(pos).unwrap();
        assert_eq!(saved.speed, 0.0);
        assert!(saved.source.is_none());
        let run = w.sequencer_run(0, pos).unwrap();
        assert_eq!(
            (run.current, run.duration, run.progress, run.timer),
            (1, 3, 0.0, 0)
        );
        // Tick 37: super.tick attaches before the delay counts its first tick.
        assert!(level_tick(&mut w).is_empty());
        assert_eq!(w.speed(0, pos), Some(32.0));
        assert!(
            w.dims[0]
                .kinetics
                .saved_state(pos)
                .unwrap()
                .source
                .is_some()
        );
        assert_eq!(w.sequencer_run(0, pos).unwrap().progress, 1.0);
    }

    #[test]
    fn a_reloaded_network_keeps_the_capacity_a_sequencer_had_when_its_run_ends() {
        // Java issue #173 (fuzz seed 2356): a hand crank driving a shaft, two sequenced
        // gearshifts in a row, the first powered and running its 90° turn, the crank turned
        // again, then a save and a reload. The reloaded first gearshift ends its run on its
        // first tick (`run(1)`, END: `getModifier()` is still 1, so `detachKinetics` takes its
        // output apart). The second gearshift, registered after it, has not ticked yet, so it is
        // not one of the reloaded network's members and `KineticNetwork.remove` leaves the
        // capacity its save restored: Java reports 256 there, with stress 0, speed 0 and no
        // network.
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names = [
            ("create:shaft", vec![("axis", "x")]),
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
            ("create:hand_crank", vec![("facing", "west")]),
        ];
        let (shaft, idle, crank) = (10, 11, 13);
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        fn level_tick(w: &mut CreateWorld) -> Vec<([i32; 3], u8)> {
            w.tick_cranks(0);
            let writes = w.tick(0, &mut Vec::new()).1;
            show_writes(w, writes.clone());
            writes
        }
        let (shaft_pos, gearshift, output, crank_pos) =
            ([-1, 8, 0], [0, 8, 0], [1, 8, 0], [-2, 8, 0]);
        // A player places the shaft and the two gearshifts one per tick; the crank goes on the
        // shaft's west face on tick 4.
        w.block_changed(0, shaft_pos, 0, shaft);
        level_tick(&mut w);
        w.block_changed(0, gearshift, 0, idle);
        level_tick(&mut w);
        w.block_changed(0, output, 0, idle);
        for _ in 0..2 {
            level_tick(&mut w);
        }
        w.block_changed(0, crank_pos, 0, crank);
        level_tick(&mut w);
        // Tick 35: the crank is turned.
        assert!(w.turn_crank(0, crank_pos, false));
        level_tick(&mut w);
        assert_eq!(w.speed(0, gearshift), Some(-32.0));
        level_tick(&mut w);
        // Tick 37: powered from above, its program starts.
        w.sequencer_redstone(0, gearshift, true, false);
        let writes = w.take_sequencer_writes(0);
        assert_eq!(writes, [(gearshift, 1)]);
        show_writes(&mut w, writes);
        // The 90° turn is 12 ticks long at 32 RPM: ticks 37 to 48.
        for _ in 0..7 {
            level_tick(&mut w);
        }
        // Tick 44: the crank is turned again, as a player keeps it going.
        assert!(w.turn_crank(0, crank_pos, false));
        for _ in 0..5 {
            level_tick(&mut w);
        }
        let run = w.sequencer_run(0, gearshift).unwrap();
        assert_eq!((run.current, run.timer, run.duration), (0, 12, 12));
        // The save, then a cold load: an empty network space, every entity initializing on its
        // first tick, in the order it was registered.
        let positions = [shaft_pos, gearshift, output, crank_pos];
        let state_of: Vec<u32> = positions
            .iter()
            .map(|&p| w.state_at(0, p).unwrap())
            .collect();
        let kinetic: Vec<_> = positions
            .iter()
            .map(|&p| w.dims[0].kinetics.saved_state(p))
            .collect();
        let handle = w.saved_handle(0, crank_pos).unwrap();
        w.column_unloaded(0, 0, 0);
        w.column_unloaded(0, -1, 0);
        w.dims[0].kinetics = Kinetics::new();
        for (i, &p) in positions.iter().enumerate() {
            w.block_loaded(0, p, state_of[i]);
            if p == crank_pos {
                w.restore_handle(0, p, handle);
            }
            if let Some(saved) = kinetic[i] {
                assert!(w.dims[0].kinetics.restore_state(p, saved));
            }
            if p == gearshift {
                w.restore_sequencer(0, p, run);
            }
        }
        w.set_sequencer_signal(0, gearshift, true);
        assert!(level_tick(&mut w).is_empty());
        assert_eq!(w.sequencer_run(0, gearshift).unwrap().current, -1);
        // Java at the reloaded tick: the crank and what it turns still run at 32 RPM and report
        // the 256 SU the save restored. The gearshift stays powered, so `run(1)` takes
        // `else sendData()` without `setBlock(STATE 0)` and keeps its speed and network, while
        // `detachKinetics` detaches only the downstream gearshift (`output`).
        assert_eq!(w.speed(0, crank_pos), Some(-32.0));
        assert_eq!(
            w.dims[0].kinetics.network(crank_pos),
            Some((-32.0, 0.0, 256.0, false))
        );
        assert_eq!(w.speed(0, gearshift), Some(-32.0));
        assert_eq!(
            w.dims[0].kinetics.network(gearshift),
            Some((-32.0, 0.0, 0.0, false))
        );
        assert_eq!(w.speed(0, output), Some(0.0));
        assert_eq!(
            w.dims[0].kinetics.network(output),
            Some((0.0, 0.0, 256.0, false))
        );
        let saved = w.dims[0].kinetics.saved_state(output).unwrap();
        assert_eq!(
            (saved.speed, saved.source, saved.network),
            (0.0, None, None)
        );
    }

    #[test]
    fn a_sequenced_gearshift_turns_its_output_face_through_its_sequence() {
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:shaft", vec![("axis", "x")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [-1, 0, 0], 0, 12);
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [1, 0, 0], 0, 13);
        assert!(w.tick(0, &mut Vec::new()).1.is_empty());
        assert_eq!(
            w.speed(0, [1, 0, 0]),
            Some(0.0),
            "idle: the output face is still"
        );
        // Powered: its neighbour changed, its redstone is looked at; the 90° turn starts.
        w.neighbor_changed(0, [0, 0, 0], 10);
        assert_eq!(w.take_sequencer_checks(0), [([0, 0, 0], false)]);
        w.sequencer_redstone(0, [0, 0, 0], true, false);
        let writes = w.take_sequencer_writes(0);
        assert_eq!(writes, [([0, 0, 0], 1)]);
        show_writes(&mut w, writes);
        // 21 ticks at 16 RPM, then it ends and the output face stops; still powered, its
        // state stays.
        for i in 0..21 {
            assert!(w.tick(0, &mut Vec::new()).1.is_empty());
            if i == 0 {
                assert_eq!(w.speed(0, [1, 0, 0]), Some(16.0));
            }
        }
        assert!(w.tick(0, &mut Vec::new()).1.is_empty());
        assert_eq!(w.sequencer_run(0, [0, 0, 0]).unwrap().current, -1);
        assert!(w.tick(0, &mut Vec::new()).1.is_empty());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(0.0));
        // SequencedGearshiftBlockEntity.run(-1): Sequence is absent, including on disk.
        assert_eq!(w.dims[0].kinetics.sequence_limit([0, 0, 0], false), None);
        assert_eq!(
            w.dims[0].kinetics.saved_state([0, 0, 0]).unwrap().sequence,
            None
        );
        assert!(
            w.tick(0, &mut Vec::new()).1.is_empty(),
            "idle: nothing ticks"
        );
    }

    #[test]
    fn gearshifts_powered_in_one_tick_take_the_first_one_s_tick() {
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, first, second) = ([-1, 8, 0], [0, 8, 0], [1, 8, 0]);
        w.block_changed(0, motor, 0, 12);
        w.set_motor(0, motor, 32.0);
        w.block_changed(0, first, 0, 10);
        w.block_changed(0, second, 0, 10);
        w.tick(0, &mut Vec::new());
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, first), Some(32.0));
        // Both are powered in the same tick: each block's neighbour changed, so each looks at
        // its power in this tick's block-tick phase (`SequencedGearshiftBlock.tick`).
        for pos in [first, second] {
            w.neighbor_changed(0, pos, 10);
        }
        assert_eq!(
            w.take_sequencer_checks(0),
            [(first, false), (second, false)]
        );
        for (pos, running) in [(first, false), (second, false)] {
            w.sequencer_redstone(0, pos, true, running);
            let writes = w.take_sequencer_writes(0);
            if pos == first {
                assert_eq!(writes, [(pos, 1)]);
                show_writes(&mut w, writes);
            } else {
                // Java: it turns at 0 (the first is idle), so `getSpeed() == 0` keeps it idle.
                assert!(writes.is_empty());
            }
            // A block state change notifies the block's neighbours (`Level.setBlock`), the
            // second gearshift among them (`willTickThisTick`: already due, so no second tick).
            w.neighbor_changed(0, second, 11);
        }
        w.tick(0, &mut Vec::new());
        // Java: the first turns 90° at 32 RPM (ceil(90 / 9.6) + 2 = 12 ticks).
        let run = w.sequencer_run(0, first).unwrap();
        assert_eq!((run.current, run.duration, run.timer), (0, 12, 1));
        assert!((run.progress - 9.6).abs() < 1e-4);
        // The second looked at its power while the first was idle, so it turns at 0 and
        // starts nothing: no instruction, no duration, powered all the same.
        let run = w.sequencer_run(0, second).unwrap();
        assert_eq!(
            (run.current, run.duration, run.progress, run.timer),
            (-1, -1, 0.0, 0)
        );
        assert!(run.powered_before);
        assert_eq!(w.state_at(0, second), Some(10));
        // It turns through the first now, and nothing waits to look at it again.
        assert_eq!(w.speed(0, second), Some(32.0));
        // A tick that looked at it again would start its program; Java's does not.
        assert!(w.take_sequencer_checks(0).is_empty());
        w.tick(0, &mut Vec::new());
        assert_eq!(w.sequencer_run(0, second).unwrap().current, -1);
        assert_eq!(w.state_at(0, second), Some(10));
    }

    #[test]
    fn a_gearshift_repowered_when_its_column_reloads_restarts_its_program() {
        use crate::sequencer::{Instruction, Kind, Run, Speed};
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:shaft", vec![("axis", "x")]),
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
            ("create:hand_crank", vec![("facing", "west")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (crank, shaft, gearshift) = ([-2, 8, 0], [-1, 8, 0], [0, 8, 0]);
        w.block_changed(0, shaft, 0, 10);
        w.block_changed(0, gearshift, 0, 11);
        w.block_changed(0, crank, 0, 13);
        w.tick(0, &mut Vec::new());
        assert!(w.turn_crank(0, crank, false));
        w.tick_cranks(0);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, gearshift), Some(-32.0));
        let instructions = vec![
            Instruction::new(Kind::TurnAngle, 90),
            Instruction {
                kind: Kind::End,
                speed: Speed::Forward,
                value: -1,
            },
        ];
        w.set_sequencer_instructions(0, gearshift, instructions.clone(), false);
        // Where Java is when its chunk saves: idle, unpowered, its program untouched.
        w.restore_sequencer(
            0,
            gearshift,
            Run {
                current: -1,
                duration: -1,
                progress: 0.0,
                timer: 0,
                powered_before: false,
            },
        );
        let run = w.sequencer_run(0, gearshift).unwrap();
        let saved: Vec<_> = [crank, shaft, gearshift]
            .into_iter()
            .map(|p| (p, w.dims[0].kinetics.saved_state(p)))
            .collect();
        let handle = w.saved_handle(0, crank).unwrap();
        let states: Vec<_> = [shaft, gearshift, crank]
            .into_iter()
            .map(|p| (p, w.state_at(0, p).unwrap()))
            .collect();
        // The signal comes back at the action boundary and the column reloads in the same
        // tick: `Persistence.reload` keeps blocks and scheduled block ticks, and reads the
        // block entities back from their data.
        w.neighbor_changed(0, gearshift, 11);
        w.column_unloaded(0, 0, 0);
        w.column_unloaded(0, -1, 0);
        for (p, state) in states {
            w.block_loaded(0, p, state);
        }
        for (p, state) in saved {
            if let Some(state) = state {
                assert!(w.dims[0].kinetics.restore_state(p, state));
            }
        }
        w.restore_handle(0, crank, handle);
        w.set_sequencer_instructions(0, gearshift, instructions, false);
        w.restore_sequencer(0, gearshift, run);
        // The crank's pass runs with the block entities, after this tick's block ticks.
        w.tick_cranks(0);
        assert_eq!(w.take_sequencer_checks(0), [(gearshift, false)]);
        w.sequencer_redstone(0, gearshift, true, false);
        let writes = w.take_sequencer_writes(0);
        assert_eq!(writes, [(gearshift, 1)]);
        show_writes(&mut w, writes);
        level_tick(&mut w);
        // Java: the program restarts at 32 RPM (12 ticks for 90°) and the gearshift is
        // attached again in this tick, turning its output face 9.6° a tick.
        assert_eq!(w.state_at(0, gearshift), Some(12));
        let run = w.sequencer_run(0, gearshift).unwrap();
        assert_eq!((run.current, run.duration, run.timer), (0, 12, 1));
        assert!((run.progress + 9.6).abs() < 1e-4);
        assert!(run.powered_before);
        assert_eq!(w.speed(0, gearshift), Some(-32.0));
        let saved = w.dims[0].kinetics.saved_state(gearshift).unwrap();
        assert_eq!((saved.speed, saved.needs_speed_update), (-32.0, false));
        assert_eq!(saved.source, Some(shaft));
    }

    #[test]
    fn a_turned_crank_turns_a_gearshift_before_its_scheduled_block_tick_runs() {
        use crate::sequencer::{Instruction, Kind};
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:shaft", vec![("axis", "x")]),
            ("create:sequenced_gearshift", seq("0")),
            ("create:hand_crank", vec![("facing", "west")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (crank, shaft, gearshift) = ([-2, 8, 0], [-1, 8, 0], [0, 8, 0]);
        w.block_changed(0, shaft, 0, 10);
        w.block_changed(0, gearshift, 0, 11);
        w.block_changed(0, crank, 0, 12);
        w.tick(0, &mut Vec::new());
        w.set_sequencer_instructions(
            0,
            gearshift,
            vec![
                Instruction::new(Kind::TurnAngle, 90),
                Instruction::new(Kind::End, 1),
            ],
            false,
        );
        // The gearshift's power changed in this tick's inputs: its block tick is scheduled.
        w.neighbor_changed(0, gearshift, 11);
        assert_eq!(w.speed(0, gearshift), Some(0.0));
        // `HandCrankBlockEntity.turn` -> `updateGeneratedRotation` -> `attachKinetics`: the
        // gearshift turns at once, before the level's block ticks.
        assert!(w.turn_crank(0, crank, false));
        assert_eq!(w.speed(0, gearshift), Some(-32.0));
        assert_eq!(w.take_sequencer_checks(0), [(gearshift, false)]);
        w.sequencer_redstone(0, gearshift, true, false);
        assert_eq!(
            w.take_sequencer_writes(0),
            [(gearshift, 1)],
            "`SequencedGearshiftBlock.tick` sees `getSpeed() != 0` and runs instruction 0"
        );
    }

    #[test]
    fn a_gearshifts_speed_loss_writes_its_state_before_the_base_tick_clears_the_flag() {
        use crate::sequencer::{Instruction, Kind};
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:clutch", vec![("axis", "x"), ("powered", "false")]),
            ("create:clutch", vec![("axis", "x"), ("powered", "true")]),
            ("create:shaft", vec![("axis", "x")]),
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (motor, clutch, gearshift) = ([-1, 0, 0], [0, 0, 0], [1, 0, 0]);
        w.block_changed(0, motor, 0, 13);
        w.block_changed(0, clutch, 0, 10);
        w.block_changed(0, gearshift, 0, 14);
        w.block_changed(0, [2, 0, 0], 0, 12);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, gearshift), Some(16.0));
        w.set_sequencer_instructions(
            0,
            gearshift,
            vec![
                Instruction::new(Kind::TurnAngle, 360),
                Instruction::new(Kind::End, 1),
            ],
            false,
        );
        w.sequencer_redstone(0, gearshift, true, false);
        let writes = w.take_sequencer_writes(0);
        show_writes(&mut w, writes);
        level_tick(&mut w);
        assert_eq!(w.sequencer_run(0, gearshift).map(|r| r.current), Some(0));
        // Unpowered, the clutch cuts the gearshift's source in the input phase:
        // `onSpeedChanged` ends the sequence and writes its state there, before this tick's
        // base ticks.
        w.set_sequencer_signal(0, gearshift, false);
        w.transmission_neighbor_changed(0, clutch, true);
        w.block_changed(0, clutch, 10, 11);
        assert_eq!(w.speed(0, gearshift), Some(0.0));
        let writes = w.take_sequencer_writes(0);
        assert_eq!(writes, [(gearshift, 0)]);
        show_writes(&mut w, writes);
        let (_, after) = w.tick(0, &mut Vec::new());
        assert!(after.is_empty(), "the speed loss was delivered once");
        let saved = w.dims[0].kinetics.saved_state(gearshift).unwrap();
        assert!(
            !saved.needs_speed_update,
            "the write's `updateSpeed` was cleared by the same tick's attach"
        );
    }

    #[test]
    fn a_gearshift_gone_before_its_state_is_shown_leaves_nothing_to_show() {
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:sequenced_gearshift", seq("0")),
            ("create:sequenced_gearshift", seq("1")),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let gearshift = [0, 0, 0];
        w.block_changed(0, [-1, 0, 0], 0, 10);
        w.block_changed(0, gearshift, 0, 11);
        level_tick(&mut w);
        w.sequencer_redstone(0, gearshift, true, false);
        assert_eq!(w.dims[0].kinetics.sequencer(gearshift).unwrap().state, 1);
        // Broken in the same propagation, before the host shows its state.
        w.block_changed(0, gearshift, 11, 0);
        assert!(w.take_sequencer_writes(0).is_empty());
    }

    /// A motor, a shaft, a clutch (or gearshift) at x 1, a shaft at x 2: `first` is the
    /// transmission's unpowered state, `first + 1` its powered one.
    fn transmission_line(name: &str) -> (CreateWorld, [i32; 3], [i32; 3]) {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (name, vec![("axis", "x"), ("powered", "false")]),
            (name, vec![("axis", "x"), ("powered", "true")]),
            ("create:shaft", vec![("axis", "x")]),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (transmission, out) = ([1, 0, 0], [2, 0, 0]);
        w.block_changed(0, [-1, 0, 0], 0, 13);
        w.block_changed(0, [0, 0, 0], 0, 12);
        w.block_changed(0, transmission, 0, 10);
        w.block_changed(0, out, 0, 12);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, out), Some(16.0));
        (w, transmission, out)
    }

    /// When the host's write of the new state reaches the engine.
    #[derive(Clone, Copy, Debug)]
    enum Echo {
        AtOnce,
        AfterBlockTicks,
        AfterSolve,
    }

    /// The level ticks after a neighbour change gives the transmission at `pos` `signal`: the
    /// output's speed at the end of each, the host's write shown when `echo` says.
    fn follow_signal(
        w: &mut CreateWorld,
        pos: [i32; 3],
        out: [i32; 3],
        signal: bool,
        echo: Echo,
    ) -> Vec<Option<f32>> {
        let old = w.state_at(0, pos).unwrap();
        let write = w.transmission_neighbor_changed(0, pos, signal).unwrap();
        let mut speeds = Vec::new();
        for tick in 0..3 {
            if tick == 0 && matches!(echo, Echo::AtOnce) {
                w.block_changed(0, pos, old, write.state);
            }
            w.reattach_scheduled_transmissions(0, &mut Vec::new());
            if tick == 0 && matches!(echo, Echo::AfterBlockTicks) {
                w.block_changed(0, pos, old, write.state);
            }
            w.tick(0, &mut Vec::new());
            if tick == 0 && matches!(echo, Echo::AfterSolve) {
                w.block_changed(0, pos, old, write.state);
            }
            speeds.push(w.speed(0, out));
        }
        speeds
    }

    #[test]
    fn a_clutch_follows_its_power_whenever_the_host_shows_the_write() {
        for echo in [Echo::AtOnce, Echo::AfterBlockTicks, Echo::AfterSolve] {
            let (mut w, clutch, out) = transmission_line("create:clutch");
            assert_eq!(
                follow_signal(&mut w, clutch, out, true, echo),
                [Some(0.0); 3],
                "powered, {echo:?}"
            );
            assert_eq!(w.state_at(0, clutch), Some(11));
            assert!(
                w.dims[0].block_ticks.running().is_empty(),
                "`detachKinetics(.., previouslyPowered)`: no re-attach owed"
            );
            assert_eq!(
                follow_signal(&mut w, clutch, out, false, echo),
                [Some(16.0); 3],
                "unpowered, {echo:?}"
            );
            assert_eq!(w.state_at(0, clutch), Some(10));
        }
    }

    #[test]
    fn a_gearshift_reverses_whenever_the_host_shows_the_write() {
        for echo in [Echo::AtOnce, Echo::AfterBlockTicks, Echo::AfterSolve] {
            let (mut w, gearshift, out) = transmission_line("create:gearshift");
            assert_eq!(
                follow_signal(&mut w, gearshift, out, true, echo),
                [Some(-16.0); 3],
                "powered, {echo:?}"
            );
            assert_eq!(
                follow_signal(&mut w, gearshift, out, false, echo),
                [Some(16.0); 3],
                "unpowered, {echo:?}"
            );
        }
    }

    #[test]
    fn a_transmission_detaches_at_the_neighbour_change() {
        let (mut w, gearshift, out) = transmission_line("create:gearshift");
        assert_eq!(w.transmission_neighbor_changed(0, gearshift, false), None);
        let write = w.transmission_neighbor_changed(0, gearshift, true);
        assert_eq!(
            write,
            Some(TransmissionWrite {
                state: 11,
                known_shape: false
            })
        );
        assert_eq!(
            w.state_at(0, gearshift),
            Some(11),
            "the engine holds it at once"
        );
        assert_eq!(w.speed(0, out), Some(0.0), "detached until its block tick");
        assert_eq!(w.transmission_neighbor_changed(0, gearshift, true), None);
        w.reattach_scheduled_transmissions(0, &mut Vec::new());
        assert_eq!(w.speed(0, out), Some(-16.0));
        let (mut w, clutch, _) = transmission_line("create:clutch");
        assert_eq!(
            w.transmission_neighbor_changed(0, clutch, true),
            Some(TransmissionWrite {
                state: 11,
                known_shape: true
            })
        );
    }

    #[test]
    fn a_change_after_the_block_tick_phase_reattaches_on_the_next_tick() {
        let (mut w, gearshift, out) = transmission_line("create:gearshift");
        w.transmission_neighbor_changed(0, gearshift, true);
        w.reattach_scheduled_transmissions(0, &mut Vec::new());
        assert_eq!(w.speed(0, out), Some(-16.0));
        // A repeater's tick later in the same block-tick phase turns it back
        // (`GearshiftBlock.detachKinetics` checks no `willTickThisTick`).
        w.transmission_neighbor_changed(0, gearshift, false);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, out), Some(0.0), "detached until the next tick");
        w.reattach_scheduled_transmissions(0, &mut Vec::new());
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, out), Some(16.0));
    }

    #[test]
    fn a_gearshifts_scheduled_reattach_runs_before_the_sequencers_check() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:gearshift",
                vec![("axis", "x"), ("powered", "false")],
            ),
            ("create:gearshift", vec![("axis", "x"), ("powered", "true")]),
            ("create:shaft", vec![("axis", "x")]),
            ("create:creative_motor", vec![("facing", "east")]),
            (
                "create:sequenced_gearshift",
                vec![("axis", "x"), ("state", "0"), ("vertical", "false")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let motor = [-2, 0, 0];
        let gearshift = [0, 0, 0];
        let output = [1, 0, 0];
        let sequencer = [5, 0, 0];
        w.block_changed(0, motor, 0, 13);
        w.block_changed(0, [-1, 0, 0], 0, 12);
        w.block_changed(0, gearshift, 0, 10);
        w.block_changed(0, output, 0, 12);
        w.block_changed(0, sequencer, 0, 14);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, output), Some(16.0));
        // The gearshift powers in the block change (`GearshiftBlock.neighborChanged`): its
        // re-attach is scheduled at EXTREMELY_HIGH, the sequenced gearshift's power check at
        // NORMAL and the state change commits before either runs.
        w.neighbor_changed(0, sequencer, 14);
        w.transmission_neighbor_changed(0, gearshift, true);
        w.block_changed(0, gearshift, 10, 11);
        assert_eq!(
            w.speed(0, output),
            Some(0.0),
            "detached until its block tick"
        );
        assert!(
            w.dims[0].block_ticks.running().is_empty(),
            "nothing runs before the level's block-tick phase"
        );
        let mut events = Vec::new();
        w.reattach_scheduled_transmissions(0, &mut events);
        // The queue runs the gearshift's EXTREMELY_HIGH tick before the sequencer's NORMAL
        // one, whichever was scheduled first.
        assert_eq!(w.dims[0].block_ticks.running(), [gearshift, sequencer]);
        assert_eq!(
            w.speed(0, output),
            Some(-16.0),
            "the re-attach ran with the powered state"
        );
        // The level collects the block types' ticks once: the sequencer's check is still due
        // after the earlier consumer read the phase.
        assert_eq!(w.take_sequencer_checks(0), [(sequencer, false)]);
        w.reattach_scheduled_transmissions(0, &mut events);
        assert_eq!(
            w.take_sequencer_checks(0),
            [(sequencer, false)],
            "a second read of the phase changes nothing"
        );
        w.tick(0, &mut Vec::new());
        // The phase is over: a neighbour change after it is due at the next tick's phase.
        w.neighbor_changed(0, sequencer, 14);
        w.neighbor_changed(0, sequencer, 14);
        assert_eq!(
            w.take_sequencer_checks(0),
            [(sequencer, false)],
            "one tick per position"
        );
    }

    #[test]
    fn a_sequenced_gearshift_loaded_at_an_await_goes_on_at_the_next_pulse() {
        use crate::sequencer::{Instruction, Kind, Run};
        let seq = |state| vec![("axis", "x"), ("state", state), ("vertical", "false")];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:sequenced_gearshift", seq("2")),
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:shaft", vec![("axis", "x")]),
            ("create:sequenced_gearshift", seq("1")),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [-1, 0, 0], 0, 11);
        w.block_changed(0, [0, 0, 0], 0, 13);
        w.block_changed(0, [1, 0, 0], 0, 12);
        let list = vec![
            Instruction::new(Kind::Await, -1),
            Instruction::new(Kind::TurnAngle, 90),
            Instruction::new(Kind::End, 1),
        ];
        w.set_sequencer_instructions(0, [0, 0, 0], list, false);
        // Saved waiting at the await (index 0), power gone since.
        w.restore_sequencer(
            0,
            [0, 0, 0],
            Run {
                current: 0,
                duration: -1,
                progress: 0.0,
                timer: 0,
                powered_before: false,
            },
        );
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(0.0), "waiting: still");
        assert_eq!(w.sequencer_run(0, [0, 0, 0]).map(|r| r.current), Some(0));
        // The pulse moves past the await to the turn.
        w.sequencer_redstone(0, [0, 0, 0], true, true);
        // Its state goes from 1 to 2: that write's attach turns the output.
        let writes = w.take_sequencer_writes(0);
        assert_eq!(writes, [([0, 0, 0], 2)]);
        show_writes(&mut w, writes);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [1, 0, 0]), Some(16.0));
    }

    #[test]
    fn a_speed_controller_is_set_like_a_motor() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:rotation_speed_controller", vec![("axis", "x")]),
            ("create:large_cogwheel", vec![("axis", "z")]),
            ("create:creative_motor", vec![("facing", "east")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, [-1, 0, 0], 0, 12);
        w.block_changed(0, [0, 0, 0], 0, 10);
        w.block_changed(0, [0, 1, 0], 0, 11);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.motor_setting(0, [0, 0, 0]), Some(16.0));
        assert_eq!(w.speed(0, [0, 1, 0]), Some(16.0));
        assert_eq!(w.scroll_motor(0, [0, 0, 0], 48), Some(64.0));
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, [0, 1, 0]), Some(64.0));
        assert_eq!(w.column_settings(0, 0, 0), [([0, 0, 0], 64)]);
    }

    #[test]
    fn diodes_tick_only_while_they_have_work_and_lamps_are_tracked() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:pulse_extender", vec![("facing", "north")]),
            (
                "create:pulse_extender",
                vec![("facing", "north"), ("powered", "true")],
            ),
            (
                "create:pulse_extender",
                vec![
                    ("facing", "north"),
                    ("powered", "true"),
                    ("powering", "true"),
                ],
            ),
            ("create:pulse_timer", vec![("facing", "north")]),
            ("create:rose_quartz_lamp", vec![]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let (off, powered, on, timer, lamp) = (2, 3, 4, 5, 6);
        let p = [0, 64, 0];
        // Placed at rest: no tick, a check of its input one tick later.
        w.block_changed(0, p, 0, off);
        assert!(w.dims[0].diode_running.is_empty());
        assert_eq!(w.dims[0].diode_checks, [(p, crate::diode::PLACED_DELAY)]);
        // Its input on: `powering` at the next tick, then held, idle.
        w.block_changed(0, p, off, powered);
        assert_eq!(w.tick_diodes(0), [(p, true)]);
        w.block_changed(0, p, powered, on);
        assert!(w.tick_diodes(0).is_empty());
        assert!(w.dims[0].diode_running.is_empty());
        assert_eq!(w.dims[0].columns[&(0, 0)], [p], "listed once");
        // A delay set on it is saved with its column.
        assert_eq!(w.set_diode_delay(0, p, 1), Some(2));
        assert_eq!(w.set_diode_delay(0, p, 40), Some(40));
        assert_eq!(w.column_diodes(0, 0, 0), [(p, 2, 40)]);
        // Neighbours: a check two ticks out.
        w.neighbor_changed(0, p, on);
        assert_eq!(
            w.dims[0].diode_checks.last(),
            Some(&(p, crate::diode::BLOCK_DELAY))
        );
        // Broken: gone.
        w.block_changed(0, p, on, 0);
        assert!(w.dims[0].diodes.is_empty());
        // A timer at rest still runs.
        w.block_changed(0, p, 0, timer);
        assert_eq!(w.dims[0].diode_running, [p]);
        // Listed once however often its block changes; broken, unlisted.
        w.block_changed(0, p, timer, timer);
        assert_eq!(w.set_diode_delay(0, p, 7), Some(7));
        assert_eq!(w.dims[0].diode_running, [p]);
        assert!(w.dims[0].diodes[&p].running);
        w.block_changed(0, p, timer, 0);
        assert!(w.dims[0].diode_running.is_empty());
        // A lamp is known by position for the signal hook.
        w.block_changed(0, [1, 64, 0], 0, lamp);
        assert_eq!(w.block_at(0, [1, 64, 0]), Some(Block::RoseQuartzLamp));
        w.neighbor_changed(0, [1, 64, 0], lamp);
        assert_eq!(w.dims[0].lamp_checks, [[1, 64, 0]]);
    }

    #[test]
    fn levers_and_detectors_are_kept_by_position_and_told_of_their_targets() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:analog_lever",
                vec![("face", "floor"), ("facing", "north")],
            ),
            (
                "create:content_observer",
                vec![("facing", "east"), ("powered", "false"), ("target", "wall")],
            ),
            (
                "create:content_observer",
                vec![("facing", "east"), ("powered", "true"), ("target", "wall")],
            ),
            (
                "create:stockpile_switch",
                vec![("facing", "north"), ("level", "0"), ("target", "floor")],
            ),
            ("create:fluid_tank", vec![]),
            ("create:cuckoo_clock", vec![("facing", "north")]),
        ];
        let table = StateTable::new(2, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let (lever, observer, powered, switch, tank, clock) = (2, 3, 4, 5, 6, 7);
        let (l, o, s) = ([0, 64, 0], [3, 64, 0], [8, 65, 0]);
        w.block_changed(0, l, 0, lever);
        assert_eq!(w.dims[0].levers.click(l, false, 0), Some(1));
        w.block_changed(0, o, 0, observer);
        w.block_changed(0, s, 0, switch);
        let d = &mut w.dims[0].detectors;
        assert_eq!(d.target_of[&o], [4, 64, 0]);
        assert_eq!(d.target_of[&s], [8, 64, 0]);
        assert_eq!(d.take_checks(0), [o, s]);
        // Its own `powered` changing is no reason to look again.
        w.block_changed(0, o, observer, powered);
        assert!(w.dims[0].detectors.take_checks(1).is_empty());
        // A tank under the switch: its contents changing reaches the switch.
        w.block_changed(0, [8, 64, 0], 0, tank);
        w.dims[0].tank_changes.push([8, 64, 0]);
        w.detectors_tanks_changed(0);
        w.detectors_contents_changed(0, [4, 64, 0]);
        assert_eq!(w.dims[0].detectors.take_checks(2), [o, s]);
        w.neighbor_changed(0, o, powered);
        assert_eq!(w.dims[0].detectors.take_checks(3), [o]);
        // A cuckoo clock turns on a shaft out of its back.
        w.block_changed(0, [20, 64, 0], 0, clock);
        assert!(w.has_shaft_towards(0, [20, 64, 0], crate::kinetics::Dir::South));
        assert!(!w.has_shaft_towards(0, [20, 64, 0], crate::kinetics::Dir::North));
        // Gone: their state goes, the lever with a signal updating its neighbours.
        w.block_changed(0, l, lever, 0);
        w.block_changed(0, o, powered, 0);
        assert_eq!(w.dims[0].levers.removed, [l]);
        assert!(!w.dims[0].detectors.target_of.contains_key(&o));
        assert!(w.dims[0].detectors.target_of.contains_key(&s));
    }

    /// The states of the basin operator tests, ids from 2: basins facing down, west and east, a
    /// mixer, a press, a blaze burner and one with no blaze.
    const BASIN: [u32; 3] = [2, 3, 4];
    const MIXER: u32 = 5;
    const PRESS: u32 = 6;
    const BURNER: u32 = 7;
    const COLD_BURNER: u32 = 8;

    fn basin_world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:basin", vec![("facing", "down")]),
            ("create:basin", vec![("facing", "west")]),
            ("create:basin", vec![("facing", "east")]),
            ("create:mechanical_mixer", vec![]),
            ("create:mechanical_press", vec![("facing", "north")]),
            (
                "create:blaze_burner",
                vec![("blaze", "kindled"), ("facing", "north")],
            ),
            (
                "create:blaze_burner",
                vec![("blaze", "none"), ("facing", "north")],
            ),
        ];
        CreateWorld::new(StateTable::new(
            2,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    /// One level tick's walk with the glue's part of an operator's turn: for each operator that
    /// had a turn, whether it found its basin removed, and whether it looked at its basin.
    fn operator_turns(w: &mut CreateWorld) -> Vec<([i32; 3], bool, bool)> {
        let mut out = Vec::new();
        let mut turns = w.block_entity_ticks(0, 0);
        while let Some(turn) = turns.next(w) {
            match turn {
                EntityTurn::Basin(p) => w.tick_basin(0, p),
                EntityTurn::Mixer(p) | EntityTurn::Press(p) => {
                    let o = w.dims[0].operator_mut(p).unwrap();
                    let removed = o.take_removed();
                    out.push((p, removed, !removed && o.checker.take()));
                }
                _ => {}
            }
        }
        out
    }

    fn told(w: &CreateWorld, at: [i32; 3]) -> bool {
        w.basin_operator(0, at).unwrap().checker.pending()
    }

    /// A mixer's block entity as `MechanicalMixerBlockEntity.read` fills it: `Running`, `Ticks`
    /// and its `basinChecker`'s `NeedsUpdate`; nothing else is saved.
    fn read_mixer(running: bool, ticks: i32, needs_update: bool) -> crate::basin::Mixer {
        crate::basin::Mixer {
            operator: crate::basin_operator::Operator {
                checker: crate::basin_operator::Deferral::read(needs_update),
                ..Default::default()
            },
            running,
            running_ticks: ticks,
            ..Default::default()
        }
    }

    /// The glue writes a mixer's cycle into its block entity's data for its clients, and the game
    /// reads that data back through `read` on every write: a running mixer keeps counting its
    /// processing time down and its recipe, and applies it.
    #[test]
    fn a_mixer_read_back_every_tick_still_applies_its_recipe() {
        let (basin, at) = ([0, 8, 0], [0, 10, 0]);
        let mut w = basin_world();
        w.block_changed(0, basin, 0, BASIN[0]);
        w.block_changed(0, at, 0, MIXER);
        w.dims[0].mixers.get_mut(&at).unwrap().start(4);
        let mut applied_at = None;
        for t in 0..200 {
            let m = w.dims[0].mixers.get_mut(&at).unwrap();
            if m.tick(32.0, 0, 30.0) == crate::basin::MixStep::Apply {
                applied_at = Some(t);
                break;
            }
            let saved = read_mixer(m.running, m.running_ticks, m.operator.checker.pending());
            w.read_mixer(0, at, saved);
        }
        // 20 ticks down, the tick a fresh mixer spends going to -1, then at 32 rpm
        // log2(512 / 32) * 15 + 1 = 61 ticks at the bottom.
        assert_eq!(applied_at, Some(20 + 1 + 61));
        assert_eq!(w.dims[0].mixers[&at].operator.recipe, Some(4));
    }

    /// A press's as `MechanicalPressBlockEntity.read` fills it.
    fn read_press(running: bool, ticks: i32, needs_update: bool) -> crate::press::Press {
        crate::press::Press {
            operator: crate::basin_operator::Operator {
                checker: crate::basin_operator::Deferral::read(needs_update),
                ..Default::default()
            },
            running,
            ticks,
            ..Default::default()
        }
    }

    #[test]
    fn clients_are_told_of_a_press_broken_at_work() {
        let at = [0, 10, 0];
        let mut w = basin_world();
        w.block_changed(0, at, 0, PRESS);
        w.dims[0].presses.get_mut(&at).unwrap().start_in_basin(4);
        w.dims[0].press_changes.clear();
        w.block_changed(0, at, PRESS, 0);
        assert_eq!(w.dims[0].press_changes, [at]);
    }

    /// The glue's read-back of a running press's cycle every tick keeps its `currentRecipe`.
    #[test]
    fn a_press_read_back_every_tick_keeps_its_recipe_and_cycle() {
        let at = [0, 10, 0];
        let mut w = basin_world();
        w.block_changed(0, at, 0, PRESS);
        w.dims[0].presses.get_mut(&at).unwrap().start_in_basin(4);
        let mut down_at = None;
        for t in 0..100 {
            let p = w.dims[0].presses.get_mut(&at).unwrap();
            if p.tick(32.0) == crate::press::Tick::Down {
                down_at = Some(t);
                break;
            }
            let saved = crate::press::Press {
                mode: p.mode,
                finished: p.finished,
                ..read_press(p.running, p.ticks, p.operator.checker.pending())
            };
            w.read_press(0, at, saved);
        }
        // 4 cycle ticks a game tick at 32 rpm (1 + 32 / 512 * 59), down at 120.
        assert_eq!(down_at, Some(30));
        let p = &w.dims[0].presses[&at];
        assert_eq!(p.operator.recipe, Some(4));
        assert_eq!(p.mode, crate::press::Mode::Basin);
    }

    #[test]
    fn a_burner_read_keeps_its_lazy_tick_and_stock_keeper() {
        let (burner, mut w) = ([0, 8, 0], basin_world());
        w.block_changed(0, burner, 0, 7);
        let live = w.dims[0].burners.get_mut(&burner).unwrap();
        live.stock_keeper = true;
        live.lazy = crate::block_entity::SmartBlockEntity::new(3);
        let lazy = live.lazy;
        let fed = crate::burner::Burner {
            fuel: crate::burner::Fuel::Normal,
            remaining: 90,
            ..Default::default()
        };
        w.read_burner(0, burner, fed);
        let live = &w.dims[0].burners[&burner];
        assert_eq!(
            (live.fuel, live.remaining),
            (crate::burner::Fuel::Normal, 90)
        );
        assert!(live.stock_keeper);
        assert_eq!(live.lazy, lazy);
    }

    #[test]
    fn an_empty_burner_has_no_block_entity_until_lit() {
        let (at, mut w) = ([0, 8, 0], basin_world());
        let fed = crate::burner::Burner {
            fuel: crate::burner::Fuel::Normal,
            remaining: 90,
            ..Default::default()
        };
        // `newBlockEntity` is null for `blaze=none`: data placed with it is not read, whichever
        // comes first.
        w.block_changed(0, at, 0, COLD_BURNER);
        w.read_burner(0, at, fed);
        assert!(!w.dims[0].burners.contains_key(&at));
        assert!(w.dims[0].burning.is_empty());
        let pending = [0, 8, 2];
        w.read_burner(0, pending, fed);
        w.block_changed(0, pending, 0, COLD_BURNER);
        assert!(!w.dims[0].burners.contains_key(&pending));
        assert!(!w.dims[0].burner_saved.contains_key(&pending));
        // Lit, it gets a new block entity, without fuel.
        w.block_changed(0, at, COLD_BURNER, BURNER);
        assert_eq!(w.dims[0].burners[&at].fuel, crate::burner::Fuel::None);
        // Put out, the block stays the same, so it keeps it.
        w.dims[0].burners.get_mut(&at).unwrap().remaining = 7;
        w.block_changed(0, at, BURNER, COLD_BURNER);
        assert_eq!(w.dims[0].burners[&at].remaining, 7);
    }

    /// `BlockEntity.loadStatic`: a burner put out keeps its block entity over a reload.
    #[test]
    fn a_burner_put_out_keeps_its_fuel_when_its_column_loads() {
        use crate::burner::{Burner, Fuel};
        let fed = Burner {
            fuel: Fuel::Normal,
            remaining: 900,
            ..Default::default()
        };
        let mut w = basin_world();
        let [read_first, placed_first, spent] = [[0, 8, 0], [0, 8, 2], [0, 8, 4]];
        w.load_burner(0, read_first, fed);
        w.block_changed(0, read_first, 0, COLD_BURNER);
        w.block_changed(0, placed_first, 0, COLD_BURNER);
        w.load_burner(0, placed_first, fed);
        for at in [read_first, placed_first] {
            assert_eq!(w.dims[0].burners[&at].remaining, 900);
        }
        let shown = w.tick_burners(0);
        assert_eq!(shown.len(), 2);
        assert!(shown.iter().all(|(_, h)| *h == crate::fan::Heat::Kindled));
        // Without fuel left its next tick shows that it smoulders.
        w.block_changed(0, spent, 0, COLD_BURNER);
        w.dims[0].burner_checks.clear();
        w.load_burner(0, spent, Burner::default());
        assert_eq!(w.dims[0].burner_checks, [spent]);
    }

    #[test]
    fn a_new_deployer_takes_the_hand_it_was_saved_with_unless_it_holds_something() {
        let at = [0, 8, 0];
        let hand = |id: &str| Some((id.to_string(), 3));
        for (has, reads) in [(None, "saved"), (hand("own"), "own")] {
            let mut w = basin_world();
            let live = crate::deployer::Deployer {
                held: has,
                initialized: true,
                ..Default::default()
            };
            w.dims[0].deployers.insert(at, live);
            let saved = crate::deployer::Deployer {
                held: hand("saved"),
                ..Default::default()
            };
            w.new_deployer(0, at);
            w.read_deployer(0, at, saved);
            assert_eq!(w.dims[0].deployers[&at].held, hand(reads));
        }
    }

    #[test]
    fn a_tank_read_from_a_turned_copy_keeps_the_fluid_of_its_old_lead_up_to_what_it_holds() {
        use crate::tank::{Multi, Part, SavedTank, Tank};
        let (lead, part) = ([0, 8, 0], [1, 8, 0]);
        let mut w = basin_world();
        let d = &mut w.dims[0];
        let a_block = d.tanks.a_block;
        let two = Multi {
            width: 2,
            height: 1,
            ..Multi::default()
        };
        d.tanks.multis.insert(lead, two);
        let of = |controller| Part {
            controller,
            window: true,
            update_connectivity: false,
        };
        d.tanks.parts.insert(lead, of(lead));
        d.tanks.parts.insert(part, of(lead));
        let saved = |amount| SavedTank {
            part: of(part),
            multi: Some(Multi {
                tank: Tank {
                    fluid: Some(crate::tank::Fluid::Water),
                    amount,
                },
                ..two
            }),
        };
        w.read_tank(0, part, saved(a_block * 3));
        assert_eq!(w.dims[0].tanks.multis[&lead].tank.amount, a_block * 3);
        assert_eq!(w.dims[0].tank_changes, [lead]);
        w.read_tank(0, lead, saved(u32::MAX));
        assert_eq!(w.dims[0].tanks.multis[&lead].tank.amount, a_block * 4);
    }

    #[test]
    fn a_tank_that_reads_no_windows_has_none_on_any_block() {
        let lead = [0, 8, 0];
        let mut w = basin_world();
        for p in crate::tank::blocks(lead, 2, 1) {
            w.dims[0].tanks.place(p);
        }
        w.take_tank_states(0);
        let part = crate::tank::Part {
            window: false,
            ..w.dims[0].tanks.parts[&lead]
        };
        w.read_tank(0, lead, crate::tank::SavedTank { part, multi: None });
        assert_eq!(w.take_tank_states(0).len(), 4);
        assert!(!w.dims[0].tanks.multis[&lead].window);
    }

    #[test]
    fn a_tank_read_before_its_blocks_came_forms_with_all_its_fluid() {
        use crate::tank::{Fluid, Multi, Part, SavedTank, Tank};
        let blocks: Vec<_> = crate::tank::blocks([0, 8, 0], 2, 1).collect();
        for moved in [false, true] {
            let mut w = basin_world();
            let tanks = &mut w.dims[0].tanks;
            let full = Tank {
                fluid: Some(Fluid::Water),
                amount: tanks.a_block * 4,
            };
            for &p in &blocks {
                let part = Part {
                    controller: if moved { p } else { blocks[0] },
                    window: true,
                    update_connectivity: moved,
                };
                let led = Multi {
                    width: 2,
                    height: 1,
                    tank: full,
                    ..Multi::default()
                };
                let multi = (p == blocks[0]).then_some(led);
                tanks.restore(p, SavedTank { part, multi });
            }
            for &p in &blocks {
                w.tick_fluid_entity(0, p, None);
            }
            let tanks = &w.dims[0].tanks;
            let leads: Vec<_> = tanks.multis.keys().copied().collect();
            assert_eq!(leads, [blocks[0]], "{moved}");
            assert_eq!(tanks.multis[&blocks[0]].tank.amount, full.amount);
            assert!(
                blocks
                    .iter()
                    .all(|p| tanks.controller(*p) == Some(blocks[0]))
            );
        }
    }

    #[test]
    fn a_deployer_read_keeps_the_hand_of_its_fake_player() {
        let at = [0, 8, 0];
        let mut w = basin_world();
        let hand = Some(("minecraft:dirt".to_string(), 3));
        w.dims[0].deployers.insert(
            at,
            crate::deployer::Deployer {
                held: hand.clone(),
                initialized: true,
                reach: 0.5,
                ..Default::default()
            },
        );
        let saved = crate::deployer::Deployer {
            state: crate::deployer::State::Expanding,
            timer: 500,
            ..Default::default()
        };
        w.read_deployer(0, at, saved);
        let live = &w.dims[0].deployers[&at];
        assert_eq!(
            (live.state, live.timer),
            (crate::deployer::State::Expanding, 500)
        );
        assert_eq!(
            (&live.held, live.initialized, live.reach),
            (&hand, true, 0.5)
        );
    }

    #[test]
    fn an_ejector_read_keeps_its_scan_and_pending_launch() {
        let at = [0, 8, 0];
        let mut w = basin_world();
        w.dims[0].ejectors.insert(
            at,
            crate::ejector::Ejector {
                launch: true,
                scan_cooldown: 5,
                tracked: Some(7),
                next_id: 3,
                ..Default::default()
            },
        );
        let flying = crate::ejector::Flying {
            id: 0,
            time: 2,
            item: "minecraft:dirt".into(),
            count: 1,
        };
        let saved = crate::ejector::Ejector {
            powered: true,
            flying: vec![flying],
            ..Default::default()
        };
        w.read_ejector(0, at, saved);
        let live = &w.dims[0].ejectors[&at];
        assert_eq!(
            (live.launch, live.scan_cooldown, live.tracked),
            (true, 5, None)
        );
        assert!(live.powered);
        assert_eq!(live.flying.iter().map(|f| f.id).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn a_brass_tunnel_read_keeps_its_new_item_flag() {
        let at = [0, 8, 0];
        let mut w = basin_world();
        let mut live = crate::tunnel::Brass::from_saved(Default::default());
        live.new_item = true;
        w.dims[0].brass.insert(at, live);
        let saved = crate::tunnel::SavedBrass {
            progress: 4,
            ..Default::default()
        };
        w.read_brass(0, at, saved);
        let live = &w.dims[0].brass[&at];
        assert_eq!((live.progress, live.new_item), (4, true));
    }

    /// `BasinOperatingBlockEntity.addBehaviours`: the `basinChecker` is constructed with the
    /// block entity, placed or loaded, waiting for nothing. Whichever of the entity's `read` and
    /// its block's load comes first, a loaded operator is what it read, and its basin's
    /// `contentsChanged` reaches it (issue #458).
    #[test]
    fn an_operator_is_constructed_with_its_block_entity_whatever_is_read_first() {
        let (basin, at) = ([0, 8, 0], [0, 10, 0]);
        for operator in [MIXER, PRESS] {
            for read_first in [true, false] {
                let mut w = basin_world();
                let read = |w: &mut CreateWorld| match operator {
                    MIXER => w.read_mixer(0, at, read_mixer(true, 27, true)),
                    _ => w.read_press(0, at, read_press(true, 60, true)),
                };
                if read_first {
                    read(&mut w);
                    assert!(w.basin_operator(0, at).is_none(), "not constructed yet");
                }
                w.block_loaded(0, at, operator);
                if read_first {
                    assert!(told(&w, at), "operator {operator}");
                } else {
                    assert_eq!(
                        w.basin_operator(0, at),
                        Some(&crate::basin_operator::Operator::default())
                    );
                    read(&mut w);
                    assert!(told(&w, at), "operator {operator}");
                }
                match operator {
                    MIXER => {
                        let m = &w.dims[0].mixers[&at];
                        assert_eq!(
                            (m.running, m.running_ticks, m.processing_ticks),
                            (true, 27, 0)
                        );
                    }
                    _ => {
                        let p = &w.dims[0].presses[&at];
                        assert_eq!((p.running, p.ticks, p.finished), (true, 60, false));
                        // A running press its block entity loaded is shown to its clients again.
                        assert!(w.dims[0].press_changes.contains(&at));
                    }
                }
                // Its basin's change of contents reaches the operator read before its block.
                w.dims[0].operator_mut(at).unwrap().checker.take();
                w.block_loaded(0, basin, BASIN[0]);
                w.tick_basin(0, basin);
                assert!(told(&w, at), "read first: {read_first}");
                // A read after the load is the entity's too.
                match operator {
                    MIXER => w.read_mixer(0, at, read_mixer(false, 0, false)),
                    _ => w.read_press(0, at, read_press(false, 0, false)),
                }
                assert!(!told(&w, at));
                assert!(!w.dims[0].mixers.get(&at).is_some_and(|m| m.running));
                assert!(!w.dims[0].presses.get(&at).is_some_and(|p| p.running));
            }
        }
    }

    /// Constructed, an operator waits for nothing: a new one's `NeedsUpdate` is false, and so is
    /// a loaded one's that saved none.
    #[test]
    fn a_block_entity_s_load_alone_tells_its_operator_nothing() {
        let at = [0, 10, 0];
        let mut w = basin_world();
        w.block_changed(0, at, 0, MIXER);
        assert!(!told(&w, at));
        w.dims[0]
            .mixers
            .get_mut(&at)
            .unwrap()
            .operator
            .checker
            .schedule();
        w.column_unloaded(0, 0, 0);
        w.block_loaded(0, at, MIXER);
        assert!(!told(&w, at));
        assert!(!w.dims[0].mixers[&at].running);
    }

    /// `BasinBlockEntity.tick` asks the operator above to look at the basin's own turn, and the
    /// operator's `DeferralBehaviour` runs at its own: an operator registered before its basin
    /// looks the tick after, one registered after it in the same tick.
    #[test]
    fn an_operator_looks_in_the_tick_its_basin_tells_it_or_the_next() {
        for operator in [MIXER, PRESS] {
            for operator_first in [true, false] {
                let mut w = basin_world();
                let (basin, at) = ([0, 8, 0], [0, 10, 0]);
                let blocks = if operator_first {
                    [(at, operator), (basin, BASIN[0])]
                } else {
                    [(basin, BASIN[0]), (at, operator)]
                };
                for (p, state) in blocks {
                    w.block_changed(0, p, 0, state);
                }
                // A new basin's `contentsChanged`; the operator has been told nothing yet.
                assert!(w.dims[0].basin_contents.contains(&basin));
                assert!(!told(&w, at));
                let first = operator_turns(&mut w);
                let second = operator_turns(&mut w);
                let looked = [(at, false, true)];
                if operator_first {
                    assert!(first.is_empty(), "operator {operator}");
                    assert_eq!(second, looked, "operator {operator}");
                } else {
                    assert_eq!(first, looked, "operator {operator}");
                    assert!(second.is_empty(), "operator {operator}");
                }
                assert!(w.dims[0].basin_contents.is_empty());
                assert!(!told(&w, at));
            }
        }
    }

    /// `BasinBlockEntity.tick` hands the spout's output on (`tryClearingSpoutputOverflow`) at the
    /// basin's own turn, not before the walk: the walk yields it in the level's block-entity
    /// order, after an operator registered before it and before one registered after it, so what
    /// an operator's turn puts in the basin goes out the same tick in the first case and at
    /// the basin's next turn in the second (issue #346).
    #[test]
    fn a_basin_has_its_turn_in_the_block_entity_order() {
        for operator_first in [true, false] {
            let mut w = basin_world();
            let (basin, at) = ([0, 8, 0], [0, 10, 0]);
            let blocks = if operator_first {
                [(at, MIXER), (basin, BASIN[1])]
            } else {
                [(basin, BASIN[1]), (at, MIXER)]
            };
            for (p, state) in blocks {
                w.block_changed(0, p, 0, state);
            }
            w.dims[0].mixers.get_mut(&at).unwrap().running = true;
            let mut order = Vec::new();
            let mut turns = w.block_entity_ticks(0, 0);
            while let Some(turn) = turns.next(&mut w) {
                order.push(turn);
            }
            let expected = if operator_first {
                vec![EntityTurn::Mixer(at), EntityTurn::Basin(basin)]
            } else {
                vec![EntityTurn::Basin(basin), EntityTurn::Mixer(at)]
            };
            assert_eq!(order, expected, "operator first: {operator_first}");
        }
    }

    /// The basin's `SmartBlockEntity.tick` runs at its turn: the first tick is a lazy tick, then
    /// every eleventh (`lazyTickRate + 1`), and a basin without a block entity has none.
    #[test]
    fn a_basin_s_lazy_tick_comes_at_its_turn() {
        let mut w = basin_world();
        let basin = [0, 8, 0];
        assert!(!w.tick_basin_lazy(0, basin));
        w.block_changed(0, basin, 0, BASIN[1]);
        let lazy: Vec<usize> = (0..23).filter(|_| w.tick_basin_lazy(0, basin)).collect();
        assert_eq!(lazy, [0, 10, 21]);
    }

    /// A crushing wheel looks at its controllers at its first tick, then every 21st.
    #[test]
    fn a_crushing_wheel_looks_at_its_controllers_again_every_21_ticks() {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [("create:crushing_wheel", [("axis", "x")].into_iter())].into_iter(),
        ));
        let at = [0, 8, 0];
        w.block_changed(0, at, 0, 10);
        w.dims[0].crusher_checks.clear();
        let due: Vec<usize> = (1..=42)
            .filter(|_| {
                let mut turns = w.block_entity_ticks(0, 0);
                while turns.next(&mut w).is_some() {}
                std::mem::take(&mut w.dims[0].crusher_checks) == [at]
            })
            .collect();
        assert_eq!(due, [1, 21, 42]);
    }

    /// A mixer that is running turns every tick, with nothing asked of it; one at rest does not.
    #[test]
    fn a_running_mixer_turns_and_an_idle_one_does_not() {
        let mut w = basin_world();
        let (basin, at) = ([0, 8, 0], [0, 10, 0]);
        w.block_changed(0, basin, 0, BASIN[0]);
        w.block_changed(0, at, 0, MIXER);
        w.dims[0].basin_contents.clear();
        assert!(operator_turns(&mut w).is_empty());
        w.dims[0].mixers.get_mut(&at).unwrap().running = true;
        for _ in 0..3 {
            assert_eq!(operator_turns(&mut w), [(at, false, false)]);
        }
    }

    /// `BasinBlockEntity.onEmptied`: the operator two above finds `basinRemoved` at its next
    /// turn, once, whatever it was doing; an operator over another block, or none, is not told.
    #[test]
    fn an_emptied_basin_stops_its_operator_at_the_operator_s_turn() {
        let mut w = basin_world();
        let (basin, at, other) = ([0, 8, 0], [0, 10, 0], [4, 10, 0]);
        w.block_changed(0, basin, 0, BASIN[0]);
        w.block_changed(0, at, 0, PRESS);
        w.block_changed(0, other, 0, PRESS);
        w.dims[0].basin_contents.clear();
        assert!(operator_turns(&mut w).is_empty());
        w.dims[0]
            .presses
            .get_mut(&at)
            .unwrap()
            .start(crate::press::Mode::Basin);
        w.dims[0].basin_emptied(basin);
        assert_eq!(operator_turns(&mut w), [(at, true, false)]);
        assert_eq!(operator_turns(&mut w), [(at, false, false)]);
    }

    /// `BasinBlock.onRemove` -> `BasinBlockEntity.remove` -> `onEmptied`: a basin broken or
    /// replaced stops the mixer over it, and its pending contents change goes with it.
    #[test]
    fn a_removed_basin_stops_the_mixer_over_it() {
        let mut w = basin_world();
        let (basin, at) = ([0, 8, 0], [0, 10, 0]);
        w.block_changed(0, basin, 0, BASIN[0]);
        w.block_changed(0, at, 0, MIXER);
        w.dims[0].basin_contents.clear();
        w.dims[0].mixers.get_mut(&at).unwrap().running = true;
        w.dims[0].basin_contents.insert(basin);
        w.block_changed(0, basin, BASIN[0], 0);
        assert!(w.dims[0].basin_contents.is_empty());
        assert_eq!(operator_turns(&mut w), [(at, true, false)]);
        // A basin turned to face another way is the same basin: nothing is told.
        w.block_changed(0, basin, 0, BASIN[0]);
        w.dims[0].basin_contents.clear();
        w.block_changed(0, basin, BASIN[0], BASIN[1]);
        assert!(!w.basin_operator(0, at).unwrap().removed);
    }

    /// `BlazeBurnerBlock.onPlace`: a burner placed, lit or changed under a basin tells the basin
    /// (`notifyChangeOfContents`), so the operator looks at once, not at the 200-tick backup
    /// check; a burner with nothing above it, or another block under the basin, does not.
    #[test]
    fn a_burner_set_under_a_basin_wakes_its_operator() {
        let mut w = basin_world();
        let (basin, at, burner) = ([0, 8, 0], [0, 10, 0], [0, 7, 0]);
        w.block_changed(0, basin, 0, BASIN[0]);
        w.block_changed(0, at, 0, MIXER);
        // The basin's first turn, and the mixer's behind it.
        operator_turns(&mut w);
        assert!(operator_turns(&mut w).is_empty());
        // Nothing under the basin changed its contents.
        w.block_changed(0, [6, 7, 0], 0, BURNER);
        assert!(operator_turns(&mut w).is_empty());
        // Placed, then its heat changed: each looks in the tick it happens.
        w.block_changed(0, burner, 0, COLD_BURNER);
        assert_eq!(operator_turns(&mut w), [(at, false, true)]);
        w.block_changed(0, burner, COLD_BURNER, BURNER);
        assert_eq!(operator_turns(&mut w), [(at, false, true)]);
        assert!(operator_turns(&mut w).is_empty());
    }

    /// `BasinBlockEntity.tick`: a basin whose change of contents reaches the one level above
    /// beside it, whose spout faces it, so that basin's operator looks too; a basin beside it
    /// facing away is left alone.
    #[test]
    fn a_change_of_contents_reaches_the_basin_that_pours_into_it() {
        let mut w = basin_world();
        let lower = [0, 8, 0];
        // East of it and up: facing west, it pours into the lower one. West of it, facing west,
        // it pours away.
        let (pouring, away) = ([1, 9, 0], [-1, 9, 0]);
        let (pouring_at, away_at) = ([1, 11, 0], [-1, 11, 0]);
        w.block_changed(0, lower, 0, BASIN[0]);
        w.block_changed(0, pouring, 0, BASIN[1]);
        w.block_changed(0, away, 0, BASIN[1]);
        w.block_changed(0, pouring_at, 0, MIXER);
        w.block_changed(0, away_at, 0, MIXER);
        w.dims[0].basin_contents.clear();
        w.dims[0].notify_basin_contents(lower);
        assert_eq!(operator_turns(&mut w), [(pouring_at, false, true)]);
        assert!(w.dims[0].basin_contents.is_empty());
    }

    /// After `onBasinRemoved` returns early on a running mixer (`running = false`,
    /// `runningTicks = 40`), the next transport walk must still give the mixer a turn so
    /// `Mixer::tick` resets `running_ticks` to 0 and reschedules the basin check.
    #[test]
    fn mixer_with_running_ticks_at_forty_still_gets_a_turn_after_removal() {
        let mut w = basin_world();
        let at = [0, 10, 0];
        w.block_changed(0, at, 0, MIXER);
        {
            let m = w.dims[0].mixers.get_mut(&at).unwrap();
            m.running = false;
            m.running_ticks = 40;
        }
        assert_eq!(operator_turns(&mut w), [(at, false, false)]);
    }

    /// A block entity's state is gone with it: a column that leaves takes the mixer and the
    /// press with what was not saved (`currentRecipe`, `basinRemoved`), and a block replaced by
    /// another of Create's blocks leaves a new block entity behind it.
    #[test]
    fn an_operator_s_state_does_not_outlive_its_block_entity() {
        let (at, press_at) = ([0, 10, 0], [4, 10, 0]);
        let mut w = basin_world();
        w.block_changed(0, at, 0, MIXER);
        w.block_changed(0, press_at, 0, PRESS);
        {
            let m = w.dims[0].mixers.get_mut(&at).unwrap();
            m.start(4);
            m.operator.removed = true;
            w.dims[0]
                .presses
                .get_mut(&press_at)
                .unwrap()
                .start_in_basin(3);
        }
        w.column_unloaded(0, 0, 0);
        assert!(w.basin_operator(0, at).is_none());
        assert!(w.basin_operator(0, press_at).is_none());
        w.block_loaded(0, at, MIXER);
        w.block_loaded(0, press_at, PRESS);
        assert_eq!(w.dims[0].mixers[&at], crate::basin::Mixer::default());
        assert_eq!(w.dims[0].presses[&press_at], crate::press::Press::default());
        w.dims[0].mixers.get_mut(&at).unwrap().start(4);
        w.block_changed(0, at, MIXER, BASIN[0]);
        assert!(!w.dims[0].mixers.contains_key(&at));
        w.block_changed(0, at, BASIN[0], MIXER);
        assert_eq!(w.dims[0].mixers[&at], crate::basin::Mixer::default());
    }

    /// The states the carried-data tests place, ids from 10, in this order.
    const CARRIED: [u32; 13] = [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22];
    const CARRIED_TANK: u32 = CARRIED[0];
    const CARRIED_BRASS: u32 = CARRIED[1];
    const CARRIED_ARM: u32 = CARRIED[2];
    const CARRIED_EJECTOR: u32 = CARRIED[3];
    const CARRIED_LINK: u32 = CARRIED[4];
    const CARRIED_DIODE: u32 = CARRIED[5];
    const CARRIED_LEVER: u32 = CARRIED[6];
    const CARRIED_OBSERVER: u32 = CARRIED[7];
    const CARRIED_SWITCH: u32 = CARRIED[8];
    const CARRIED_BURNER: u32 = CARRIED[9];
    const CARRIED_MOTOR: u32 = CARRIED[10];
    const CARRIED_SHAFT: u32 = CARRIED[11];
    const CARRIED_EXTENDER: u32 = CARRIED[12];

    fn carried_world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:creative_fluid_tank", vec![]),
            (
                "create:brass_tunnel",
                vec![("axis", "z"), ("shape", "straight")],
            ),
            ("create:mechanical_arm", vec![]),
            ("create:weighted_ejector", vec![("facing", "north")]),
            ("create:redstone_link", vec![("receiver", "false")]),
            ("create:pulse_repeater", vec![("facing", "north")]),
            (
                "create:analog_lever",
                vec![("face", "floor"), ("facing", "north")],
            ),
            (
                "create:content_observer",
                vec![("facing", "east"), ("powered", "false"), ("target", "wall")],
            ),
            (
                "create:stockpile_switch",
                vec![("facing", "north"), ("level", "0"), ("target", "floor")],
            ),
            ("create:blaze_burner", vec![("blaze", "smouldering")]),
            ("create:creative_motor", vec![("facing", "east")]),
            ("create:shaft", vec![("axis", "x")]),
            (
                "create:pulse_extender",
                vec![
                    ("facing", "north"),
                    ("powered", "false"),
                    ("powering", "true"),
                ],
            ),
        ];
        CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    /// `Subsystem::carry_in` lands saved data after its block is placed (a contraption
    /// disassembling writes the block first), so the readers update live entries; before the
    /// block is found they stage it, as a column load does.
    #[test]
    fn a_carried_creative_tank_fluid_reaches_a_placed_tank_and_a_pending_one() {
        let mut w = carried_world();
        let water = Some(crate::tank::Fluid::Water);
        let (placed, pending) = ([1, 8, 1], [5, 8, 1]);
        w.block_changed(0, placed, 0, CARRIED_TANK);
        assert_eq!(w.dims[0].plumbing.creative.get(&placed), Some(&None));
        // A second block joins it: the controller's fluid reaches both.
        let sibling = [1, 9, 1];
        w.block_changed(0, sibling, 0, CARRIED_TANK);
        w.tick_fluid_entities(0, |_| None);
        w.dims[0].plumbing.creative_changes.clear();
        w.dims[0].analog_checks.clear();
        w.dims[0].unsaved.clear();
        w.read_creative_tank(0, placed, water, None);
        for p in [placed, sibling] {
            assert_eq!(w.dims[0].plumbing.creative.get(&p), Some(&water));
            assert!(w.dims[0].plumbing.creative_changes.contains(&p));
            assert!(w.dims[0].analog_checks.contains(&p));
        }
        assert!(w.dims[0].unsaved.contains(&(0, 0)));
        assert!(w.dims[0].plumbing.creative_saved.is_empty());
        assert_eq!(
            w.dims[0]
                .creative_tanks
                .multis
                .get(&placed)
                .map(|m| m.tank.fluid),
            Some(water)
        );
        w.read_creative_tank(0, pending, water, None);
        assert_eq!(
            w.dims[0].plumbing.creative_saved.get(&pending),
            Some(&water)
        );
        w.block_loaded(0, pending, CARRIED_TANK);
        assert_eq!(w.dims[0].plumbing.creative.get(&pending), Some(&water));
        assert_eq!(
            w.dims[0]
                .creative_tanks
                .multis
                .get(&pending)
                .map(|m| m.tank.fluid),
            Some(water)
        );
    }

    /// A creative tank whose block entity was read before its block was placed keeps what it
    /// read when the block lands (`block_changed`), as when its column loads (`block_loaded`).
    #[test]
    fn a_staged_creative_tank_fluid_survives_its_block_being_placed() {
        let mut w = carried_world();
        let water = Some(crate::tank::Fluid::Water);
        let (alone, joined) = ([1, 8, 1], [9, 8, 1]);
        w.read_creative_tank(0, alone, water, None);
        w.block_changed(0, alone, 0, CARRIED_TANK);
        assert!(w.dims[0].plumbing.creative_saved.is_empty());
        assert_eq!(w.dims[0].plumbing.creative.get(&alone), Some(&water));
        assert_eq!(
            w.creative_tank(0, alone).map(|(_, m)| m.tank.fluid),
            Some(water)
        );
        assert!(w.dims[0].plumbing.creative_changes.contains(&alone));

        // Staged for a block that then joins a tank of another fluid: the whole tank takes it.
        w.block_changed(0, joined, 0, CARRIED_TANK);
        let above = [9, 9, 1];
        w.read_creative_tank(0, above, water, None);
        w.block_changed(0, above, 0, CARRIED_TANK);
        assert!(w.dims[0].plumbing.creative_saved.is_empty());
        let (controller, _) = w.creative_tank(0, above).unwrap();
        assert_eq!(w.creative_tank(0, joined).map(|(c, _)| c), Some(controller));
        for p in [joined, above] {
            assert_eq!(w.dims[0].plumbing.creative.get(&p), Some(&water));
        }

        // Nothing staged: placed empty, as before.
        let empty = [5, 8, 5];
        w.block_changed(0, empty, 0, CARRIED_TANK);
        assert_eq!(w.dims[0].plumbing.creative.get(&empty), Some(&None));
    }

    #[test]
    fn a_staged_creative_tank_size_survives_its_block_being_placed() {
        let mut w = carried_world();
        let water = Some(crate::tank::Fluid::Water);
        let pos = [1, 8, 1];
        let saved = crate::tank::Multi {
            width: 1,
            height: 2,
            window: false,
            ..Default::default()
        };
        w.read_creative_tank(0, pos, water, Some(saved));
        w.block_changed(0, pos, 0, CARRIED_TANK);
        assert!(w.dims[0].plumbing.creative_saved.is_empty());
        assert!(w.dims[0].creative_tank_saved.is_empty());
        let (controller, m) = w.creative_tank(0, pos).unwrap();
        assert_eq!(controller, pos);
        assert_eq!((m.width, m.height, m.window), (1, 2, false));
        assert_eq!(m.tank.fluid, water);
        assert_eq!(w.dims[0].plumbing.creative.get(&pos), Some(&water));
        assert!(w.dims[0].plumbing.creative_changes.contains(&pos));
    }

    #[test]
    fn a_carried_brass_tunnel_reaches_a_placed_tunnel_and_a_pending_one() {
        let mut w = carried_world();
        let saved = crate::tunnel::SavedBrass {
            stack: Some(("minecraft:iron_ingot".to_string(), 3)),
            mode: crate::tunnel::Mode::Randomize,
            ..Default::default()
        };
        let (placed, pending) = ([1, 9, 1], [5, 9, 1]);
        w.block_changed(0, placed, 0, CARRIED_BRASS);
        assert_eq!(w.dims[0].brass[&placed].stack, None);
        w.read_brass(0, placed, saved.clone());
        assert_eq!(w.dims[0].brass[&placed].stack, saved.stack);
        assert_eq!(w.dims[0].brass[&placed].mode, saved.mode);
        assert!(w.dims[0].brass_saved.is_empty());
        w.read_brass(0, pending, saved.clone());
        assert!(w.dims[0].brass_saved.contains_key(&pending));
        w.block_changed(0, pending, 0, CARRIED_BRASS);
        assert_eq!(w.dims[0].brass[&pending].stack, saved.stack);
    }

    #[test]
    fn a_carried_arm_and_ejector_reach_placed_blocks_and_pending_ones() {
        let mut w = carried_world();
        let (placed_arm, pending_arm) = ([1, 8, 1], [5, 8, 1]);
        let (placed_ejector, pending_ejector) = ([1, 8, 5], [5, 8, 5]);
        let mut arm = crate::arm::Arm::new(false);
        arm.held = Some(("minecraft:iron_ingot".to_string(), 2));
        let ejector = crate::ejector::Ejector {
            max_stack: 3,
            ..Default::default()
        };
        w.block_changed(0, placed_arm, 0, CARRIED_ARM);
        w.block_changed(0, placed_ejector, 0, CARRIED_EJECTOR);
        assert_eq!(w.dims[0].arms.arms[&placed_arm].held, None);
        let target = [1, 8, 3];
        arm.inputs.push(crate::arm::Point {
            pos: target,
            kind: crate::arm::Kind::Depot,
            facing: None,
        });
        w.dims[0].arms.running.clear();
        w.dims[0].arms.changes.clear();
        w.dims[0].ejector_changes.clear();
        w.dims[0].arms.read(placed_arm, arm.clone());
        w.read_ejector(0, placed_ejector, ejector.clone());
        assert_eq!(w.dims[0].arms.watch[&target], [placed_arm]);
        assert_eq!(w.dims[0].arms.running, [placed_arm]);
        assert!(w.dims[0].arms.changes.contains(&placed_arm));
        assert!(w.dims[0].ejector_changes.contains(&placed_ejector));
        assert_eq!(w.dims[0].arms.arms[&placed_arm].held, arm.held);
        assert!(w.dims[0].arms.saved.is_empty());
        assert_eq!(w.dims[0].ejectors[&placed_ejector].max_stack, 3);
        assert!(w.dims[0].ejector_saved.is_empty());
        w.dims[0].arms.read(pending_arm, arm.clone());
        w.read_ejector(0, pending_ejector, ejector);
        assert!(w.dims[0].arms.saved.contains_key(&pending_arm));
        assert!(w.dims[0].ejector_saved.contains_key(&pending_ejector));
        w.block_changed(0, pending_arm, 0, CARRIED_ARM);
        w.block_changed(0, pending_ejector, 0, CARRIED_EJECTOR);
        assert_eq!(w.dims[0].arms.arms[&pending_arm].held, arm.held);
        assert_eq!(w.dims[0].ejectors[&pending_ejector].max_stack, 3);
    }

    /// An arm whose point loads after it, its chunk later than the arm's, looks at it then.
    #[test]
    fn a_depot_ejector_or_chute_placed_later_wakes_its_arm() {
        let names: [(&str, &[(&str, &str)]); 4] = [
            ("create:mechanical_arm", &[]),
            ("create:weighted_ejector", &[("facing", "north")]),
            ("create:depot", &[]),
            ("create:chute", &[("facing", "down"), ("shape", "normal")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (pos, target) = ([1, 8, 1], [17, 8, 1]);
        let mut arm = crate::arm::Arm::new(false);
        arm.inputs.push(crate::arm::Point {
            pos: target,
            kind: crate::arm::Kind::Depot,
            facing: None,
        });
        w.block_changed(0, pos, 0, 10);
        w.dims[0].arms.read(pos, arm);
        for state in [11, 12, 13] {
            w.dims[0].arms.running.clear();
            w.dims[0].arms.arms.get_mut(&pos).unwrap().idle = true;
            w.block_changed(0, target, 0, state);
            for p in w.take_depot_changes(0) {
                w.dims[0].arms.touched(p);
            }
            assert_eq!(w.dims[0].arms.running, [pos], "{state}");
            w.block_changed(0, target, state, 0);
        }
    }

    #[test]
    fn carried_redstone_blocks_reach_placed_blocks_and_pending_ones() {
        use crate::filter::Filter;
        use crate::lever::Lever;
        use crate::observe::{Observer, Switch};
        let mut w = carried_world();
        let key = ("first".to_string(), "second".to_string());
        let filter = Filter::item("minecraft:iron_ingot");
        let observer = Observer {
            filter: Some(filter.clone()),
            off_at: Some(25),
            ..Observer::default()
        };
        let switch = Switch {
            on_above: 200,
            off_below: 30,
            ..Switch::default()
        };
        let lever = Lever {
            state: 5,
            due: Some(40),
        };
        // Placed first: each carried value replaces the placed block's own.
        let (link, diode, lev, obs, sw) = ([1, 8, 1], [3, 8, 1], [5, 8, 1], [7, 8, 1], [9, 8, 1]);
        w.block_changed(0, link, 0, CARRIED_LINK);
        w.block_changed(0, diode, 0, CARRIED_DIODE);
        w.block_changed(0, lev, 0, CARRIED_LEVER);
        w.block_changed(0, obs, 0, CARRIED_OBSERVER);
        w.block_changed(0, sw, 0, CARRIED_SWITCH);
        // A receiver on the carried frequencies hears the placed link at once.
        let rx = [2, 8, 1];
        let receiver = crate::link::Link {
            key: key.clone(),
            receiver: true,
            ..Default::default()
        };
        w.dims[0].links.add(rx, receiver);
        w.dims[0].detectors.checks.clear();
        w.read_link(0, link, key.clone(), 7);
        w.read_diode(0, diode, 1, 9);
        w.dims[0].levers.read(lev, lever);
        w.dims[0].detectors.read_observer(obs, observer.clone());
        w.dims[0].detectors.read_switch(sw, switch.clone());
        assert_eq!(w.dims[0].links.links[&link].key, key);
        assert_eq!(w.dims[0].links.links[&link].transmit, 7);
        assert_eq!(w.dims[0].links.received(rx), 7);
        assert!(w.dims[0].link_changes.contains(&rx));
        assert!(w.dims[0].link_shown.contains(&link));
        assert!(w.dims[0].link_saved.is_empty());
        assert!(w.dims[0].detectors.checks.contains(&obs));
        assert!(w.dims[0].detectors.checks.contains(&sw));
        assert_eq!(w.dims[0].detectors.take_offs(25), [obs]);
        assert_eq!(
            (w.dims[0].diodes[&diode].max, w.dims[0].diodes[&diode].state),
            (9, 1)
        );
        assert!(w.dims[0].diode_saved.is_empty());
        assert_eq!(w.dims[0].levers.state(lev), 5);
        assert!(w.dims[0].levers.due.contains(&(40, lev)));
        assert_eq!(w.dims[0].detectors.filter(obs), Some(&filter));
        assert_eq!(w.dims[0].detectors.switches[&sw], switch);
        // A settled restore with a new state tells the lever's neighbours once, at once.
        w.dims[0].levers.read(
            lev,
            Lever {
                state: 6,
                due: None,
            },
        );
        assert!(w.dims[0].levers.due.is_empty());
        assert_eq!(w.dims[0].levers.take_due(0), [lev]);
        // Not placed yet: staged, taken when the block is found.
        let (link, diode, lev, obs, sw) = ([1, 8, 5], [3, 8, 5], [5, 8, 5], [7, 8, 5], [9, 8, 5]);
        w.read_link(0, link, key.clone(), 7);
        w.read_diode(0, diode, 1, 9);
        w.dims[0].levers.read(lev, lever);
        w.dims[0].detectors.read_observer(obs, observer);
        w.dims[0].detectors.read_switch(sw, switch.clone());
        assert!(w.dims[0].link_saved.contains_key(&link));
        assert!(w.dims[0].diode_saved.contains_key(&diode));
        w.block_changed(0, link, 0, CARRIED_LINK);
        w.block_changed(0, diode, 0, CARRIED_DIODE);
        w.block_changed(0, lev, 0, CARRIED_LEVER);
        w.block_changed(0, obs, 0, CARRIED_OBSERVER);
        w.block_changed(0, sw, 0, CARRIED_SWITCH);
        assert_eq!(w.dims[0].links.links[&link].key, key);
        assert_eq!(w.dims[0].links.links[&link].transmit, 7);
        assert_eq!(
            (w.dims[0].diodes[&diode].max, w.dims[0].diodes[&diode].state),
            (9, 1)
        );
        assert_eq!(w.dims[0].levers.state(lev), 5);
        assert!(w.dims[0].levers.due.contains(&(40, lev)));
        assert_eq!(w.dims[0].detectors.filter(obs), Some(&filter));
        assert_eq!(w.dims[0].detectors.switches[&sw], switch);
    }

    #[test]
    fn a_carried_pulse_extender_counts_down_and_turns_off() {
        let mut w = carried_world();
        let ext = [1, 8, 1];
        // Unpowered and giving a signal, at rest: nothing to run until its saved count lands.
        w.block_changed(0, ext, 0, CARRIED_EXTENDER);
        assert!(w.dims[0].diode_running.is_empty());
        w.read_diode(0, ext, 2, 10);
        assert_eq!(w.dims[0].diode_running, [ext]);
        assert!(w.tick_diodes(0).is_empty());
        assert_eq!(w.tick_diodes(0), [(ext, false)]);
        assert!(w.dims[0].diode_running.is_empty());
    }

    #[test]
    fn a_carried_blaze_burner_reaches_a_placed_burner_and_a_pending_one() {
        let mut w = carried_world();
        let fed = crate::burner::Burner {
            fuel: crate::burner::Fuel::from_index(1),
            remaining: 400,
            ..crate::burner::Burner::default()
        };
        let (placed, pending) = ([1, 8, 1], [5, 8, 1]);
        w.block_changed(0, placed, 0, CARRIED_BURNER);
        assert_eq!(w.dims[0].burners[&placed].remaining, 0);
        w.dims[0].burner_checks.clear();
        w.read_burner(0, placed, fed);
        assert_eq!(w.dims[0].burners[&placed].remaining, 400);
        assert!(w.dims[0].burning.contains(&placed));
        assert!(w.dims[0].burner_checks.contains(&placed));
        w.tick_burners(0);
        assert_eq!(w.dims[0].burners[&placed].remaining, 399);
        assert!(w.dims[0].burner_saved.is_empty());
        w.read_burner(0, pending, fed);
        assert!(w.dims[0].burner_saved.contains_key(&pending));
        w.block_changed(0, pending, 0, CARRIED_BURNER);
        assert_eq!(w.dims[0].burners[&pending].remaining, 400);
        assert!(w.dims[0].burning.contains(&pending));
    }

    /// A burner's clients are told whether it is creative when it reads data, also data read
    /// before its block (a loaded chunk), and when it takes a creative blaze cake.
    #[test]
    fn a_burner_that_reads_data_or_a_creative_cake_is_told() {
        use crate::fan::Heat;
        let mut w = carried_world();
        let creative = crate::burner::Burner {
            creative: Some(Heat::Kindled),
            ..crate::burner::Burner::default()
        };
        let (placed, pending) = ([1, 8, 1], [5, 8, 1]);
        w.block_changed(0, placed, 0, CARRIED_BURNER);
        w.dims[0].burners_told.clear();
        w.read_burner(0, placed, creative);
        assert_eq!(std::mem::take(&mut w.dims[0].burners_told), [placed]);
        w.read_burner(0, pending, creative);
        assert!(w.dims[0].burners_told.is_empty());
        w.block_changed(0, pending, 0, CARRIED_BURNER);
        assert_eq!(std::mem::take(&mut w.dims[0].burners_told), [pending]);
        assert_eq!(w.dims[0].burners[&pending].creative, Some(Heat::Kindled));
        w.read_burner(0, placed, crate::burner::Burner::default());
        w.dims[0].burners_told.clear();
        assert_eq!(
            w.creative_burner_fuel(0, placed, Heat::Smouldering),
            Some(Heat::Kindled)
        );
        assert_eq!(w.dims[0].burners_told, [placed]);
        assert_eq!(w.dims[0].burners[&placed].creative, Some(Heat::Kindled));
        assert_eq!(
            w.creative_burner_fuel(0, [9, 8, 9], Heat::Smouldering),
            None
        );
    }

    #[test]
    fn a_carried_motor_speed_turns_a_placed_motor_and_waits_for_a_pending_one() {
        let mut w = carried_world();
        // Each motor faces east into a shaft, which turns at the motor's speed.
        let (placed, pending) = ([1, 64, 1], [5, 64, 1]);
        let shaft = |motor: [i32; 3]| [motor[0] + 1, motor[1], motor[2]];
        w.block_changed(0, placed, 0, CARRIED_MOTOR);
        w.block_changed(0, shaft(placed), 0, CARRIED_SHAFT);
        w.dims[0].settings.insert(
            placed,
            Settings {
                signal: 3,
                ..Settings::default()
            },
        );
        w.dims[0].generator_changes.clear();
        w.read_motor_setting(0, placed, 64);
        assert!(w.dims[0].generator_changes.contains(&placed));
        assert_eq!(w.motor_setting(0, placed), Some(64.0));
        // Its other settings are kept.
        assert_eq!(w.dims[0].settings[&placed].signal, 3);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft(placed)), Some(64.0));
        w.read_motor_setting(0, placed, -32);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft(placed)), Some(-32.0));
        // Not placed yet: staged with the other settings, the part made from it when placed.
        w.dims[0].settings.insert(
            pending,
            Settings {
                signal: 3,
                ..Settings::default()
            },
        );
        w.read_motor_setting(0, pending, 128);
        assert_eq!(w.dims[0].settings[&pending].motor_rpm, 128.0);
        assert_eq!(w.dims[0].settings[&pending].signal, 3);
        w.block_changed(0, pending, 0, CARRIED_MOTOR);
        w.block_changed(0, shaft(pending), 0, CARRIED_SHAFT);
        w.tick(0, &mut Vec::new());
        assert_eq!(w.speed(0, shaft(pending)), Some(128.0));
    }

    #[test]
    fn a_funnel_s_neighbour_change_checks_its_power_and_its_shape() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:andesite_funnel", vec![("facing", "north")]),
            ("create:brass_funnel", vec![("facing", "north")]),
            ("create:andesite_belt_funnel", vec![("facing", "north")]),
            (
                "create:brass_belt_funnel",
                vec![("facing", "south"), ("shape", "pushing")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        for state in 10..14 {
            let at = [state as i32, 64, 0];
            w.neighbor_changed(0, at, state);
            assert_eq!(w.take_redstone(0), [at], "state {state}: power looked at");
            assert_eq!(
                std::mem::take(&mut w.dims[0].funnel_shapes),
                [at],
                "state {state}: shape looked at"
            );
        }
    }

    #[test]
    fn a_gantry_shaft_s_neighbour_change_checks_its_power_and_its_chain() {
        let names: Vec<(&str, Vec<(&str, &str)>)> =
            vec![("create:gantry_shaft", vec![("facing", "up")])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let at = [0, 64, 0];
        w.neighbor_changed(0, at, 10);
        assert_eq!(w.take_redstone(0), [at]);
        assert_eq!(w.dims[0].gantry_checks, [at]);
        assert!(w.dims[0].funnel_shapes.is_empty());
    }

    /// `GantryCarriageBlock.neighborChanged` asks `canSurvive` only for a change of the block
    /// behind the carriage, and `initialize` asks it when the carriage is placed or loaded.
    #[test]
    fn a_carriage_asks_can_survive_when_placed_or_its_shaft_changes() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:gantry_shaft", vec![("facing", "east")]),
            ("create:gantry_carriage", vec![("facing", "up")]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (shaft, carriage) = ([0, 64, 0], [0, 65, 0]);
        w.block_changed(0, shaft, 0, 10);
        w.block_changed(0, carriage, 0, 11);
        assert_eq!(std::mem::take(&mut w.dims[0].gantry_survive), [carriage]);
        w.block_changed(0, [1, 64, 0], 0, 10);
        w.block_changed(0, [3, 65, 0], 0, 0);
        assert!(w.dims[0].gantry_survive.is_empty());
        w.block_changed(0, shaft, 10, 0);
        assert_eq!(w.dims[0].gantry_survive, [carriage]);
    }

    /// The states the replacement tests place, ids from 10, in this order.
    const REPLACE_ARM: u32 = 10;
    const REPLACE_ARM_CEILING: u32 = 11;
    const REPLACE_EJECTOR: u32 = 12;
    const REPLACE_EJECTOR_EAST: u32 = 13;
    const REPLACE_SHAFT: u32 = 14;

    fn replace_world() -> CreateWorld {
        let names = [
            ("create:mechanical_arm", vec![("ceiling", "false")]),
            ("create:mechanical_arm", vec![("ceiling", "true")]),
            ("create:weighted_ejector", vec![("facing", "north")]),
            ("create:weighted_ejector", vec![("facing", "east")]),
            ("create:shaft", vec![("axis", "x")]),
        ];
        CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    #[test]
    fn an_arm_replaced_by_another_block_of_create_s_is_gone_as_when_it_is_broken() {
        let (pos, target) = ([1, 8, 1], [1, 8, 3]);
        let held = ("minecraft:iron_ingot".to_string(), 2);
        // Replaced by air or by a shaft, it is the same removal.
        for new in [0, REPLACE_SHAFT] {
            let mut w = replace_world();
            w.block_changed(0, pos, 0, REPLACE_ARM);
            let mut arm = crate::arm::Arm::new(false);
            arm.held = Some(held.clone());
            arm.inputs.push(crate::arm::Point {
                pos: target,
                kind: crate::arm::Kind::Depot,
                facing: None,
            });
            w.dims[0].arms.read(pos, arm);
            assert_eq!(w.dims[0].arms.running, [pos]);
            assert_eq!(w.dims[0].arms.watch[&target], [pos]);
            w.dims[0].unsaved.clear();
            w.block_changed(0, pos, REPLACE_ARM, new);
            assert!(!w.dims[0].arms.arms.contains_key(&pos), "new {new}");
            assert!(w.dims[0].arms.running.is_empty(), "new {new}");
            assert!(w.dims[0].arms.watch.is_empty(), "new {new}");
            assert_eq!(
                w.dims[0].arm_drops,
                [(pos, held.0.clone(), held.1)],
                "new {new}: its held stack drops once"
            );
            assert!(w.dims[0].unsaved.contains(&(0, 0)), "new {new}");
            assert_eq!(w.state_at(0, pos), (new != 0).then_some(new));
        }
    }

    #[test]
    fn an_arm_whose_state_changes_keeps_what_it_holds() {
        let (pos, target) = ([1, 8, 1], [1, 8, 3]);
        let held = ("minecraft:iron_ingot".to_string(), 2);
        let mut w = replace_world();
        w.block_changed(0, pos, 0, REPLACE_ARM);
        let mut arm = crate::arm::Arm::new(false);
        arm.held = Some(held.clone());
        arm.inputs.push(crate::arm::Point {
            pos: target,
            kind: crate::arm::Kind::Depot,
            facing: None,
        });
        w.dims[0].arms.read(pos, arm);
        // Hung from the ceiling: the same block, so the same arm.
        w.block_changed(0, pos, REPLACE_ARM, REPLACE_ARM_CEILING);
        let live = &w.dims[0].arms.arms[&pos];
        assert_eq!(live.held, Some(held));
        assert!(live.ceiling);
        assert_eq!(w.dims[0].arms.watch[&target], [pos]);
        assert!(w.dims[0].arm_drops.is_empty());
        assert_eq!(w.state_at(0, pos), Some(REPLACE_ARM_CEILING));
    }

    /// Neither a brass tunnel's side filters nor a station's schedule are cleared before a command
    /// sets another block over it. Moved away, both go with it.
    #[test]
    fn a_tunnel_s_side_filters_and_a_station_s_schedule_drop_as_it_is_set_over() {
        let names = [
            (
                "create:brass_tunnel",
                vec![("axis", "z"), ("shape", "straight")],
            ),
            ("create:track_station", vec![]),
        ];
        let table = StateTable::new(10, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let mut w = CreateWorld::new(table);
        let (tunnel, station) = ([1, 8, 1], [4, 8, 1]);
        let side = crate::kinetics::Dir::North;
        for (drops, want) in [(true, 1), (false, 0)] {
            w.block_changed(0, tunnel, 0, 10);
            w.block_changed(0, station, 0, 11);
            w.dims[0].tunnel_filters.insert(
                (tunnel, side),
                crate::filter::Filter::compile(&crate::filter::Spec::item("create:filter")),
            );
            let place = crate::network::Place {
                dim: 0,
                pos: station,
            };
            w.railway.auto_schedules.insert(place, Default::default());
            for (pos, state) in [(tunnel, 10), (station, 11)] {
                w.clear_content(0, pos, drops);
                w.block_changed(0, pos, state, 0);
            }
            assert_eq!(std::mem::take(&mut w.dims[0].dropped_filters).len(), want);
            let schedules = std::mem::take(&mut w.railway.dropped_schedules);
            assert_eq!(schedules.len(), want);
            assert!(w.dims[0].tunnel_filters.is_empty() && w.railway.auto_schedules.is_empty());
        }
    }

    /// A smart pipe and a smart chute are `Clearable`: a command empties their filter slot, where a
    /// break drops what is in it.
    #[test]
    fn a_smart_pipe_s_and_a_smart_chute_s_filters_drop_only_when_broken() {
        let names = ["create:smart_fluid_pipe", "create:smart_chute"];
        let table = StateTable::new(10, names.iter().map(|n| (*n, std::iter::empty())));
        let mut w = CreateWorld::new(table);
        let pos = [1, 8, 1];
        let filter = || crate::filter::Filter::compile(&crate::filter::Spec::item("create:filter"));
        for state in [10, 11] {
            for (cleared, drops) in [(None, 1), (Some(true), 0), (Some(false), 0)] {
                w.block_changed(0, pos, 0, state);
                if state == 10 {
                    w.dims[0].plumbing.filters.insert(pos, filter());
                } else {
                    w.dims[0].chute_filters.insert(pos, filter());
                }
                if let Some(drops) = cleared {
                    w.clear_content(0, pos, drops);
                }
                w.block_changed(0, pos, state, 0);
                let dropped = std::mem::take(&mut w.dims[0].dropped_filters);
                assert_eq!(dropped.len(), drops, "{state} {cleared:?}");
            }
        }
    }

    /// Contraption controls and track observers are `Clearable`, a roller isn't: a command that sets
    /// another block over it has its filter item drop, as a break does. A plain item never drops.
    #[test]
    fn controls_rollers_and_observers_drop_their_filter_item() {
        let names = [
            "create:contraption_controls",
            "create:mechanical_roller",
            "create:track_observer",
        ];
        let table = StateTable::new(10, names.iter().map(|n| (*n, std::iter::empty())));
        let mut w = CreateWorld::new(table);
        let pos = [1, 8, 1];
        for state in [10, 11, 12] {
            for (cleared, drops) in [
                (None, 1),
                (Some(true), usize::from(state == 11)),
                (Some(false), 0),
            ] {
                for (item, drops) in [("create:filter", drops), ("minecraft:stone", 0)] {
                    w.block_changed(0, pos, 0, state);
                    let d = &mut w.dims[0];
                    match state {
                        10 => d.controls.entry(pos).or_default().filter = Some(item.into()),
                        11 => d.rollers.entry(pos).or_default().0 = Some(item.into()),
                        _ => {
                            d.observer_filters.insert(pos, item.into());
                        }
                    }
                    if let Some(drops) = cleared {
                        w.clear_content(0, pos, drops);
                    }
                    w.block_changed(0, pos, state, 0);
                    let d = &mut w.dims[0];
                    let dropped = std::mem::take(&mut d.dropped_filters);
                    assert_eq!(dropped.len(), drops, "{state} {cleared:?} {item}");
                    assert!(d.controls.is_empty() && d.rollers.is_empty());
                }
            }
        }
    }

    /// `EjectorBlockEntity` is no `Clearable`: only a moving structure, which keeps what it takes,
    /// has it drop nothing.
    #[test]
    fn an_ejector_set_over_drops_its_stacks_in_flight_and_a_moved_one_does_not() {
        let pos = [1, 8, 1];
        for drops in [true, false] {
            let mut w = replace_world();
            w.block_changed(0, pos, 0, REPLACE_EJECTOR);
            let flying = crate::ejector::Flying {
                id: 0,
                time: 2,
                item: "minecraft:gold_ingot".to_string(),
                count: 3,
            };
            let ejector = w.dims[0].ejectors.get_mut(&pos).unwrap();
            ejector.flying.push(flying);
            let earlier = (pos, "minecraft:stick".to_string(), 1);
            w.dims[0].depot_drops.push(earlier.clone());
            w.clear_content(0, pos, drops);
            w.block_changed(0, pos, REPLACE_EJECTOR, 0);
            assert!(!w.dims[0].ejectors.contains_key(&pos));
            assert_eq!(w.dims[0].ejector_drops.len(), usize::from(drops));
            assert_eq!(w.dims[0].depot_drops[0], earlier, "another's stays");
            assert_eq!(w.dims[0].depot_drops.len(), 1);
        }
    }

    #[test]
    fn an_ejector_replaced_by_another_block_of_create_s_drops_its_stacks_in_flight() {
        let pos = [1, 8, 1];
        let mut drops = Vec::new();
        for new in [0, REPLACE_SHAFT] {
            let mut w = replace_world();
            w.block_changed(0, pos, 0, REPLACE_EJECTOR);
            assert!(w.dims[0].depots.contains_key(&pos));
            w.dims[0]
                .ejectors
                .get_mut(&pos)
                .unwrap()
                .flying
                .push(crate::ejector::Flying {
                    id: 0,
                    time: 2,
                    item: "minecraft:gold_ingot".to_string(),
                    count: 3,
                });
            w.dims[0].ejector_changes.clear();
            w.dims[0].unsaved.clear();
            w.block_changed(0, pos, REPLACE_EJECTOR, new);
            let d = &w.dims[0];
            assert!(!d.ejectors.contains_key(&pos), "new {new}");
            assert!(!d.depots.contains_key(&pos), "new {new}");
            assert!(d.ejector_changes.contains(&pos), "new {new}");
            assert!(d.unsaved.contains(&(0, 0)), "new {new}");
            assert_eq!(d.ejector_drops.len(), 1, "new {new}: dropped once");
            assert_eq!(
                (&d.ejector_drops[0].2[..], d.ejector_drops[0].3),
                ("minecraft:gold_ingot", 3)
            );
            drops.push(d.ejector_drops.clone());
        }
        assert_eq!(drops[0], drops[1], "as when it is broken");
    }

    #[test]
    fn an_ejector_whose_state_changes_keeps_its_stacks_in_flight() {
        let pos = [1, 8, 1];
        let mut w = replace_world();
        w.block_changed(0, pos, 0, REPLACE_EJECTOR);
        w.dims[0]
            .ejectors
            .get_mut(&pos)
            .unwrap()
            .flying
            .push(crate::ejector::Flying {
                id: 0,
                time: 2,
                item: "minecraft:gold_ingot".to_string(),
                count: 3,
            });
        w.block_changed(0, pos, REPLACE_EJECTOR, REPLACE_EJECTOR_EAST);
        assert_eq!(w.dims[0].ejectors[&pos].flying.len(), 1);
        assert!(w.dims[0].depots.contains_key(&pos));
        assert!(w.dims[0].ejector_drops.is_empty());
        assert_eq!(w.state_at(0, pos), Some(REPLACE_EJECTOR_EAST));
    }

    /// The state each block of Create keeps at its position, by the block that keeps it: it goes
    /// when another block of Create replaces the block, and stays when its own state changes.
    #[test]
    fn what_a_block_keeps_goes_when_another_block_of_create_s_replaces_it() {
        /// A block of Create, the properties of one of its states, and where it keeps its state.
        struct Case {
            name: &'static str,
            props: &'static [(&'static str, &'static str)],
            kept: fn(&Dimension, [i32; 3]) -> bool,
        }
        let cases = [
            Case {
                name: "create:redstone_link",
                props: &[("receiver", "false")],
                kept: |d, p| d.links.links.contains_key(&p),
            },
            Case {
                name: "create:millstone",
                props: &[],
                kept: |d, p| d.millstones.contains_key(&p),
            },
            Case {
                name: "create:basin",
                props: &[],
                kept: |d, p| d.basins.contains_key(&p),
            },
            Case {
                name: "create:blaze_burner",
                props: &[("blaze", "smouldering")],
                kept: |d, p| d.burners.contains_key(&p),
            },
            Case {
                name: "create:depot",
                props: &[],
                kept: |d, p| d.depots.contains_key(&p),
            },
            Case {
                name: "create:mechanical_crafter",
                props: &[],
                kept: |d, p| d.crafters.contains_key(&p),
            },
            Case {
                name: "create:deployer",
                props: &[],
                kept: |d, p| d.deployers.contains_key(&p),
            },
            Case {
                name: "create:crushing_wheel_controller",
                props: &[],
                kept: |d, p| d.crushers.contains_key(&p),
            },
            Case {
                name: "create:speedometer",
                props: &[],
                kept: |d, p| d.gauges.contains_key(&p),
            },
            Case {
                name: "create:copper_backtank",
                props: &[],
                kept: |d, p| d.backtanks.contains_key(&p),
            },
            Case {
                name: "create:water_wheel",
                props: &[("axis", "x")],
                kept: |d, p| d.wheels.contains_key(&p),
            },
            Case {
                name: "create:crushing_wheel",
                props: &[("axis", "x")],
                kept: |d, p| d.crushing_wheels.contains_key(&p),
            },
            Case {
                name: "create:brass_tunnel",
                props: &[("axis", "z"), ("shape", "straight")],
                kept: |d, p| d.brass.contains_key(&p),
            },
        ];
        let pos = [1, 8, 1];
        for Case { name, props, kept } in cases {
            let names = [
                (name, props.to_vec()),
                ("create:shaft", vec![("axis", "x")]),
            ];
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            w.block_changed(0, pos, 0, 10);
            assert!(kept(&w.dims[0], pos), "{name} is placed");
            // The same state again: its block entity stays.
            w.block_changed(0, pos, 10, 10);
            assert!(kept(&w.dims[0], pos), "{name} stays");
            w.block_changed(0, pos, 10, 11);
            assert!(!kept(&w.dims[0], pos), "{name} is replaced by a shaft");
            assert_eq!(w.state_at(0, pos), Some(11));
        }
    }
    /// An empty backtank saves nothing, so one that goes has its column written without it: the
    /// next there would load its air.
    #[test]
    fn a_backtank_that_goes_has_its_column_saved() {
        let names = [("create:copper_backtank", Vec::new())];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [17, 8, 1];
        w.block_changed(0, pos, 0, 10);
        w.take_unsaved(0);
        w.block_changed(0, pos, 10, 0);
        assert_eq!(w.take_unsaved(0), [(1, 0)]);
        assert!(w.column_backtanks(0, 1, 0).is_empty());
    }

    /// A crafter's work is saved with its block, so one that goes has its column written without
    /// it: a crafter placed there later would otherwise load its grid again.
    #[test]
    fn a_broken_crafter_with_work_has_its_column_saved() {
        let names = [(
            "create:mechanical_crafter",
            vec![("facing", "south"), ("pointing", "up")],
        )];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let pos = [17, 8, 1];
        w.block_changed(0, pos, 0, 10);
        {
            let c = w.dims[0].crafters.get_mut(&pos).unwrap();
            c.phase = crate::crafter::Phase::Inserting;
            c.grid = vec![((0, 0), crate::crafter::Stack::plain("minecraft:bread", 1))];
        }
        w.dims[0].crafting.push(pos);
        w.take_unsaved(0);
        w.block_changed(0, pos, 10, 0);
        assert_eq!(w.take_unsaved(0), [(1, 0)]);
        assert_eq!(
            w.dims[0].crafter_drops,
            [(pos, crate::crafter::Stack::plain("minecraft:bread", 1))]
        );
        assert!(w.dims[0].crafting.is_empty());
        // One placed there again starts idle and empty.
        w.block_changed(0, pos, 0, 10);
        assert_eq!(w.dims[0].crafters[&pos], crate::crafter::Crafter::default());
    }

    /// `/clone move` takes a working chain away crafter by crafter: its copies have the grids, so
    /// none is thrown out. `/setblock` of one throws out all of theirs: a crafter is no `Clearable`.
    #[test]
    fn a_chain_moved_away_throws_out_nothing() {
        use crate::crafter::{Phase, Stack};
        let names = [(
            "create:mechanical_crafter",
            vec![("facing", "south"), ("pointing", "right")],
        )];
        for (moved, thrown) in [(true, 0), (false, 3)] {
            let mut w = CreateWorld::new(StateTable::new(
                10,
                names.iter().map(|(n, p)| (*n, p.iter().copied())),
            ));
            let chain = [[0, 64, 0], [1, 64, 0], [2, 64, 0]];
            for p in chain {
                w.block_changed(0, p, 0, 10);
            }
            for p in chain {
                let c = w.dims[0].crafters.get_mut(&p).unwrap();
                c.phase = Phase::Accepting;
                c.grid = vec![((0, 0), Stack::plain("minecraft:wheat", 1))];
            }
            for p in chain {
                cleared(&mut w, p, 10, moved);
            }
            w.settle_moves();
            assert!(w.dims[0].crafters.is_empty());
            assert_eq!(w.dims[0].crafter_drops.len(), thrown, "moved: {moved}");
        }
    }

    /// `onRemove` → `ejectWholeGrid`: breaking the middle of three crafters while the first has
    /// handed its grid over throws out the whole chain, so none is left waiting on the one that
    /// went; a crafter beside them in no chain of theirs works on.
    #[test]
    fn a_broken_crafter_throws_out_its_whole_chain() {
        use crate::crafter::{Phase, Stack};
        // Facing south, pointing right is east; pointing up, up.
        let names = [
            (
                "create:mechanical_crafter",
                vec![("facing", "south"), ("pointing", "right")],
            ),
            (
                "create:mechanical_crafter",
                vec![("facing", "south"), ("pointing", "up")],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        // A → B → C across a column border; U above A, pointing away, in a chain of its own.
        let (a, b, c, u) = ([15, 64, 0], [16, 64, 0], [17, 64, 0], [15, 65, 0]);
        for p in [a, b, c] {
            w.block_changed(0, p, 0, 10);
        }
        w.block_changed(0, u, 0, 11);
        let wheat = |n| Stack::plain("minecraft:wheat", n);
        let set = |w: &mut CreateWorld, p, phase, grid: Vec<crate::crafter::Cell>| {
            let x = w.dims[0].crafters.get_mut(&p).unwrap();
            x.phase = phase;
            x.grid = grid;
        };
        // A handed its grid to B and waits, off the working list; B assembles; C waits for B.
        set(&mut w, a, Phase::Waiting, Vec::new());
        set(
            &mut w,
            b,
            Phase::Assembling,
            vec![((0, 0), wheat(1)), ((-1, 0), wheat(1))],
        );
        set(&mut w, c, Phase::Accepting, vec![((0, 0), wheat(1))]);
        set(&mut w, u, Phase::Assembling, vec![((0, 0), wheat(2))]);
        w.dims[0].crafting = vec![b, c, u];
        w.dims[0].crafter_drops.clear();
        w.take_unsaved(0);
        w.block_changed(0, b, 10, 0);
        let d = &w.dims[0];
        assert!(!d.crafters.contains_key(&b));
        for p in [a, c] {
            assert_eq!(d.crafters[&p].phase, Phase::Idle, "{p:?}");
            assert!(d.crafters[&p].grid.is_empty(), "{p:?}");
        }
        assert_eq!(d.crafters[&u].phase, Phase::Assembling);
        assert_eq!(d.crafters[&u].grid, [((0, 0), wheat(2))]);
        assert_eq!(d.crafting, [u]);
        let mut drops = d.crafter_drops.clone();
        drops.sort_by_key(|(p, _)| *p);
        assert_eq!(drops, [(b, wheat(1)), (b, wheat(1)), (c, wheat(1))]);
        assert_eq!(d.crafter_ejected, [a, c].into());
        assert_eq!(d.crafter_shown.len(), 2);
        assert_eq!(d.crafter_removed, [b]);
        let mut unsaved = w.take_unsaved(0);
        unsaved.sort();
        unsaved.dedup();
        assert_eq!(unsaved, [(0, 0), (1, 0)]);
        // Put back, the chain has nothing of the old round: each crafter is idle and empty.
        w.block_changed(0, b, 0, 10);
        for p in [a, b, c] {
            assert_eq!(w.dims[0].crafters[&p].phase, Phase::Idle, "{p:?}");
            assert!(w.dims[0].crafters[&p].grid.is_empty(), "{p:?}");
        }
    }

    /// Crafters pointing east along x, with their columns loaded.
    fn crafter_row(w: &mut CreateWorld, xs: std::ops::Range<i32>) {
        use crate::crafter::{Phase, Stack};
        for x in xs {
            w.column_loaded(0, x >> 4, 0);
            w.block_changed(0, [x, 64, 0], 0, 10);
            let c = w.dims[0].crafters.get_mut(&[x, 64, 0]).unwrap();
            c.phase = Phase::Accepting;
            c.grid = vec![((0, 0), Stack::plain("minecraft:wheat", 1))];
        }
    }

    fn crafter_states_world() -> CreateWorld {
        let crafter = |pointing| {
            let state = vec![("facing", "south"), ("pointing", pointing)];
            ("create:mechanical_crafter", state)
        };
        let names = ["right", "up"].map(crafter);
        CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    fn working(w: &CreateWorld) -> Vec<i32> {
        let at_work =
            |(_, c): &(_, &crate::crafter::Crafter)| c.phase != crate::crafter::Phase::Idle;
        let mut xs: Vec<i32> = (w.dims[0].crafters.iter())
            .filter(at_work)
            .map(|(p, _)| p[0])
            .collect();
        xs.sort_unstable();
        xs
    }

    /// `eject` empties the slots too, of idle crafters as well: the glue takes what waits there.
    #[test]
    fn an_idle_chain_throws_out_what_waits() {
        let mut w = crafter_states_world();
        for x in 0..4 {
            w.block_changed(0, [x, 64, 0], 0, 10);
        }
        w.block_changed(0, [0, 64, 0], 10, 0);
        let thrown = [1, 2, 3].map(|x| [x, 64, 0]);
        assert_eq!(w.dims[0].crafter_ejected, thrown.into());
        assert!(w.dims[0].crafter_shown.is_empty());
        // One gone and another placed there in the same tick keeps what it is given.
        w.block_changed(0, [2, 64, 0], 10, 0);
        w.block_changed(0, [2, 64, 0], 0, 10);
        assert!(!w.dims[0].crafter_ejected.contains(&[2, 64, 0]));
        // It joins a chain that was not of the first.
        crafter_row(&mut w, 4..6);
        w.block_changed(0, [3, 64, 0], 10, 0);
        assert!(working(&w).is_empty());
    }

    #[test]
    fn a_crafter_turned_into_another_chain_takes_it_along() {
        let mut w = crafter_states_world();
        crafter_row(&mut w, 0..4);
        w.block_changed(0, [3, 65, 0], 0, 10);
        let above = w.dims[0].crafters.get_mut(&[3, 65, 0]).unwrap();
        above.phase = crate::crafter::Phase::Accepting;
        w.block_changed(0, [0, 64, 0], 10, 0);
        assert_eq!(working(&w), [3]);
        w.block_changed(0, [3, 64, 0], 10, 11);
        w.block_changed(0, [3, 64, 0], 11, 0);
        assert!(working(&w).is_empty());
    }

    /// The far part comes without the column the chain was cut in: it goes at once, so nothing built
    /// there later does.
    #[test]
    fn the_rest_of_a_broken_chain_goes_without_the_column_it_was_cut_in() {
        let mut w = crafter_states_world();
        crafter_row(&mut w, 0..16);
        w.block_changed(0, [8, 64, 0], 10, 0);
        w.column_unloaded(0, 0, 0);
        let there = |p: [i32; 3]| (p[0] >> 4 == 1).then_some((10, true));
        crafter_row(&mut w, 16..18);
        w.cut_chains_came(0, there);
        assert!(working(&w).is_empty());
        for x in 16..18 {
            w.block_changed(0, [x, 64, 0], 10, 0);
        }
        crafter_row(&mut w, 16..18);
        w.column_loaded(0, 0, 0);
        w.cut_chains_came(0, |_| Some((10, true)));
        assert_eq!(working(&w), [16, 17]);
    }

    #[test]
    fn what_a_move_leaves_of_a_chain_is_thrown_out() {
        let mut w = crafter_states_world();
        crafter_row(&mut w, 0..4);
        for x in [1, 2] {
            cleared(&mut w, [x, 64, 0], 10, true);
        }
        w.settle_chains(0);
        w.settle_moves();
        assert!(working(&w).is_empty());
        let from: Vec<i32> = w.dims[0].crafter_drops.iter().map(|(p, _)| p[0]).collect();
        assert_eq!(from.len(), 2);
        assert!(from.contains(&0) && from.contains(&3));
    }

    /// `CrafterHelper.getCrafter` loads the columns a chain goes on in. Here what was not loaded
    /// goes once it is there, with nothing that was no part of the chain.
    #[test]
    fn the_rest_of_a_broken_chain_goes_once_it_is_loaded() {
        for (broken, near, far) in [(8, 0..16, 16..48), (40, 32..48, 0..32)] {
            let mut w = crafter_states_world();
            crafter_row(&mut w, near.clone());
            w.take_unsaved(0);
            w.block_changed(0, [broken, 64, 0], 10, 0);
            assert!(working(&w).is_empty());
            let edge = near.start >> 4;
            assert!(w.take_unsaved(0).contains(&(edge, 0)));
            let cuts: Vec<_> = w.crafter_cuts(0).collect();
            let kept: Vec<_> = cuts.iter().map(|c| c.to_ints()).collect();
            let read = kept
                .iter()
                .map(|c| crate::crafter::Cut::from_ints(*c).unwrap());
            assert_eq!(read.collect::<Vec<_>>(), cuts);
            // Saved and loaded again.
            let mut w = crafter_states_world();
            w.column_loaded(0, edge, 0);
            w.load_crafter_cuts(0, cuts.into_iter());
            let loaded = |p: [i32; 3]| p[0] >> 4 == edge;
            w.cut_chains_came(0, |p| loaded(p).then_some((10, true)));
            assert!(w.crafter_cuts(0).count() > 0);
            // The nearer of the two columns comes: first the level alone has its blocks, then its
            // block entities are not read yet.
            let next = 16..32;
            let there = |p: [i32; 3]| loaded(p) || next.contains(&p[0]);
            w.column_loaded(0, 1, 0);
            w.cut_chains_came(0, |p| there(p).then_some((10, false)));
            crafter_row(&mut w, next.clone());
            w.block_changed(0, [20, 65, 0], 0, 11);
            w.cut_chains_came(0, |p| there(p).then_some((10, loaded(p))));
            assert_eq!(working(&w).len(), 16);
            w.cut_chains_came(0, |p| there(p).then_some((10, true)));
            assert!(working(&w).is_empty());
            assert_eq!(w.dims[0].crafter_drops.len(), 16);
            assert!(!w.dims[0].crafter_ejected.contains(&[20, 65, 0]));
            // The last goes with the one between.
            let last = if broken == 8 { 32..48 } else { 0..16 };
            assert!(last.clone().all(|x| far.contains(&x)));
            crafter_row(&mut w, last);
            w.column_loaded(0, -1, 0);
            w.column_loaded(0, 3, 0);
            let state = |p: [i32; 3]| if (0..48).contains(&p[0]) { 10 } else { 0 };
            w.cut_chains_came(0, |p| Some((state(p), true)));
            w.cut_chains_came(0, |p| Some((state(p), true)));
            assert!(working(&w).is_empty());
            assert!(w.crafter_cuts(0).count() == 0);
        }
    }

    #[test]
    fn a_crafter_that_does_not_belong_stays_as_a_column_comes() {
        let mut w = crafter_states_world();
        crafter_row(&mut w, 16..18);
        w.block_changed(0, [16, 64, 0], 10, 0);
        // It points up, not at the one that broke.
        crafter_row(&mut w, 15..16);
        w.block_changed(0, [15, 64, 0], 10, 11);
        w.cut_chains_came(0, |_| Some((10, true)));
        assert_eq!(working(&w), [15]);
        assert_eq!(w.crafter_cuts(0).count(), 0);
    }
}
