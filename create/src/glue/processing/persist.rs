//! The machines' state, saved in their block entities: deployers, crushing wheel controllers,
//! blaze burners, basins' tanks, mechanical crafters' connections and covers, and the drills' and
//! saws' breaking. An older version kept them with the column under `deployers`, `crushers`,
//! `burners`, `basins`, `crafter_inputs` and `crafter_covers`, read once by [`load`].

use crate::glue::entity_data::Entities;
use crate::glue::logistics::{items, names};
use crate::glue::world::{level_id, with_world};
use crate::glue::world_data;
use crate::platform::{Compound, ServerHost, Tag};
use create_engine::{
    Block, basin, basin_operator, burner, crafter, crafter_input, crusher, deployer, press, tank,
};

/// What an older version saved with the column, handed to the engine before the column's blocks
/// are found.
pub fn load(dim: usize, data: &Compound) {
    let deployers = deployers_from_nbt(data);
    let crushers = crushers_from_nbt(data);
    let burners = burners_from_nbt(data);
    let basins = basins_from_nbt(data);
    let inputs = inputs_from_nbt(data);
    let covers = covers_from_nbt(data);
    with_world(|w| {
        w.load_deployers(dim, deployers.into_iter());
        w.load_crushers(dim, crushers.into_iter());
        w.load_burners(dim, burners.into_iter());
        let d = &mut w.dims[dim];
        d.crafter_regroup.extend(inputs.iter().map(|(p, _)| *p));
        d.crafter_inputs.extend(inputs);
        d.crafter_covers.extend(covers);
        d.basin_fluids.extend(basins);
    });
}

/// The world's file for the crafter chains cut where they were not loaded ([`crafter::Cut`]),
/// four numbers each under their level's id.
const CRAFTER_CUTS: &str = "crafter_cuts.nbt";

#[derive(Default)]
struct SavedCuts {
    /// What the file holds; none while it isn't read or can't be.
    file: Option<Compound>,
    read: bool,
    /// The levels whose cuts the engine has.
    levels: Vec<usize>,
    /// A column was unloaded, and so saved, since the file was written.
    left: bool,
}

thread_local! {
    static CUTS: std::cell::RefCell<SavedCuts> = std::cell::RefCell::default();
}

pub fn forget_crafter_cuts() {
    CUTS.take();
}

/// Before the first column of level `dim` is there.
pub fn load_crafter_cuts(host: &dyn ServerHost, dim: usize) {
    let cuts = CUTS.with_borrow_mut(|saved| {
        if saved.levels.contains(&dim) {
            return None;
        }
        if !saved.read {
            saved.file = match world_data::read_file(host, CRAFTER_CUTS)? {
                Ok(file) => Some(file.unwrap_or_default()),
                Err(e) => {
                    log::error!("create: {CRAFTER_CUTS} can't be read and is not saved: {e}");
                    None
                }
            };
            saved.read = true;
        }
        saved.levels.push(dim);
        let level = level_id(dim)?;
        match saved.file.as_ref()?.get(&level.as_str().into()) {
            Some(Tag::IntArray(v)) => Some(crate::glue::records::<4, _>(v)?.to_vec()),
            _ => None,
        }
    });
    if let Some(cuts) = cuts {
        let cuts = cuts.into_iter().filter_map(crafter::Cut::from_ints);
        with_world(|w| w.load_crafter_cuts(dim, cuts));
    }
}

pub fn column_left() {
    CUTS.with_borrow_mut(|saved| saved.left = true);
}

/// The cuts go to the disk with the columns they belong to: after some were unloaded, and with
/// the world ([`save_crafter_cuts`]).
pub fn save_left_cuts(host: &dyn ServerHost) {
    if CUTS.with_borrow(|saved| saved.left) {
        save_crafter_cuts(host);
    }
}

/// Written if they changed.
pub fn save_crafter_cuts(host: &dyn ServerHost) {
    CUTS.with_borrow_mut(|saved| {
        saved.left = false;
        let Some(file) = &saved.file else {
            return;
        };
        let mut data = file.clone();
        for &dim in &saved.levels {
            let Some(level) = level_id(dim) else {
                continue;
            };
            let cuts = with_world(|w| w.crafter_cuts(dim).map(crafter::Cut::to_ints).collect());
            let mut cuts: Vec<[i32; 4]> = cuts.unwrap_or_default();
            cuts.sort_unstable();
            let cuts = (!cuts.is_empty()).then(|| Tag::IntArray(cuts.concat()));
            crate::glue::put_or_remove(&mut data, &level, cuts);
        }
        if data != *file && world_data::write_file(host, CRAFTER_CUTS, data.clone()) {
            saved.file = Some(data);
        }
    });
}

const DEPLOYER: &str = "DeployerState";
const CRUSHER: &str = "CrusherState";
/// `BlazeBurnerBlockEntity.write`: `fuelLevel` (`FuelType.ordinal`) and `burnTimeRemaining`, or
/// `isCreative` for a creative burner.
const FUEL_LEVEL: &str = "fuelLevel";
const BURN_TIME: &str = "burnTimeRemaining";
const IS_CREATIVE: &str = "isCreative";
/// What the port saved a burner as before it took Create's keys: `BurnerState`, `Fuel` (a
/// creative burner's [`CREATIVE_BURNER`]) and `Remaining` (its heat). Read when none of Create's
/// keys is there; the next save leaves it out.
const OLD_BURNER: &str = "BurnerState";
const BASIN: &str = "BasinTanks";
pub(crate) const INPUT: &str = "ConnectedInput";
pub(super) const COVER: &str = "Cover";
/// `MechanicalCrafterBlockEntity.write`: `GroupedItems` (its `Grid` of cells, each stack
/// whole), `Phase` (its name) and `CountDown`, written while it works or holds a grid.
const GROUPED: &str = "GroupedItems";
const PHASE: &str = "Phase";
const COUNT_DOWN: &str = "CountDown";
/// `MechanicalCrafterBlockEntity.Phase`'s names, in its order.
const PHASES: [(&str, crafter::Phase); 7] = [
    ("IDLE", crafter::Phase::Idle),
    ("ACCEPTING", crafter::Phase::Accepting),
    ("ASSEMBLING", crafter::Phase::Assembling),
    ("EXPORTING", crafter::Phase::Exporting),
    ("WAITING", crafter::Phase::Waiting),
    ("CRAFTING", crafter::Phase::Crafting),
    ("INSERTING", crafter::Phase::Inserting),
];
const TIMER: &str = "Timer";
const PRESS_RUNNING: &str = "Running";
const PRESS_MODE: &str = "Mode";
const PRESS_FINISHED: &str = "Finished";
const PRESS_TICKS: &str = "Ticks";
const MIXER_RUNNING: &str = "Running";
const MIXER_TICKS: &str = "Ticks";
/// `DeferralBehaviour.write`: whether the operator's `basinChecker` has an update to run.
const NEEDS_UPDATE: &str = "NeedsUpdate";

/// The basin operator's `basinChecker` as `DeferralBehaviour.write` saves it: `NeedsUpdate`.
fn write_checker(operator: &basin_operator::Operator, out: &mut Compound) {
    out.insert(
        NEEDS_UPDATE.into(),
        Tag::Byte(i8::from(operator.checker.pending())),
    );
}

/// `DeferralBehaviour.read`: `NeedsUpdate`.
fn read_checker(tag: &Compound) -> basin_operator::Deferral {
    basin_operator::Deferral::read(
        matches!(tag.get(&NEEDS_UPDATE.into()), Some(Tag::Byte(b)) if *b != 0),
    )
}

/// `MechanicalMixerBlockEntity.write`: `Running` (a boolean) and `Ticks` (`runningTicks`), then
/// its `basinChecker`'s.
pub(super) fn write_mixer(m: &basin::Mixer, out: &mut Compound) {
    out.insert(MIXER_RUNNING.into(), Tag::Byte(i8::from(m.running)));
    out.insert(MIXER_TICKS.into(), Tag::Int(m.running_ticks));
    write_checker(&m.operator, out);
}

/// `MechanicalMixerBlockEntity.read`: what it saves, the rest of a new block entity's (no
/// recipe, no processing time worked out).
pub(super) fn read_mixer(tag: &Compound) -> basin::Mixer {
    basin::Mixer {
        operator: basin_operator::Operator {
            checker: read_checker(tag),
            ..basin_operator::Operator::default()
        },
        running: matches!(tag.get(&MIXER_RUNNING.into()), Some(Tag::Byte(b)) if *b != 0),
        running_ticks: int(tag, MIXER_TICKS),
        ..basin::Mixer::default()
    }
}

/// `PressingBehaviour.read`: `Running`, `Mode`, `Finished` and `Ticks`, and the press's
/// `basinChecker`'s `NeedsUpdate`.
pub(super) fn read_press(tag: &Compound) -> press::Press {
    let flag = |k: &str| matches!(tag.get(&k.into()), Some(Tag::Byte(b)) if *b != 0);
    press::Press {
        operator: basin_operator::Operator {
            checker: read_checker(tag),
            ..basin_operator::Operator::default()
        },
        running: flag(PRESS_RUNNING),
        mode: press::Mode::from_index(int(tag, PRESS_MODE).clamp(0, 2) as u8),
        finished: flag(PRESS_FINISHED),
        ticks: int(tag, PRESS_TICKS),
    }
}

/// The press's cycle as `PressingBehaviour.write` saves it.
pub(super) fn write_press(pr: &press::Press, out: &mut Compound) {
    out.insert(PRESS_RUNNING.into(), Tag::Byte(i8::from(pr.running)));
    out.insert(PRESS_MODE.into(), Tag::Int(i32::from(pr.mode.index())));
    out.insert(PRESS_FINISHED.into(), Tag::Byte(i8::from(pr.finished)));
    out.insert(PRESS_TICKS.into(), Tag::Int(pr.ticks));
    write_checker(&pr.operator, out);
}

/// How far each machine is in what it processes. A burner's time left counts in steps of 100
/// ticks, as a copy must not burn much longer than it.
pub(super) fn steady(block: Block, fields: &mut Compound) {
    use super::saw;
    use crate::glue::entity_data::{strip, zero};
    match block {
        Block::Deployer => zero(fields, [DEPLOYER, "Values"], |i| i == 1),
        Block::CrushingWheelController => strip(fields, &[CRUSHER, "Remaining"]),
        Block::BlazeBurner => {
            if let Some(Tag::Int(left)) = fields.get_mut(&BURN_TIME.into()) {
                *left = *left / 100 + i32::from(*left % 100 > 0);
            }
        }
        Block::MechanicalDrill => {
            strip(fields, &[saw::PROGRESS]);
            strip(fields, &[saw::NEXT_TICK]);
        }
        Block::MechanicalSaw => {
            strip(fields, &[saw::INVENTORY, "ProcessingTime"]);
            strip(fields, &[saw::PROGRESS]);
            strip(fields, &[saw::NEXT_TICK]);
        }
        Block::Millstone => strip(fields, &[TIMER]),
        Block::MechanicalPress => strip(fields, &[PRESS_TICKS]),
        Block::MechanicalMixer => strip(fields, &[MIXER_TICKS]),
        _ => {}
    }
}

pub(super) fn saved_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::Deployer => &[DEPLOYER],
        Block::CrushingWheelController => &[CRUSHER],
        Block::BlazeBurner => &[FUEL_LEVEL, BURN_TIME, IS_CREATIVE, OLD_BURNER],
        Block::Basin => &[BASIN],
        Block::MechanicalCrafter => &[INPUT, COVER, GROUPED, PHASE, COUNT_DOWN],
        Block::MechanicalDrill => &[
            super::saw::PROGRESS,
            super::saw::NEXT_TICK,
            super::saw::BREAKING,
        ],
        Block::MechanicalSaw => &[
            super::saw::INVENTORY,
            super::saw::RECIPE_INDEX,
            super::saw::PROGRESS,
            super::saw::NEXT_TICK,
            super::saw::BREAKING,
        ],
        Block::Millstone => &[TIMER],
        Block::MechanicalPress => &[
            PRESS_RUNNING,
            PRESS_MODE,
            PRESS_FINISHED,
            PRESS_TICKS,
            NEEDS_UPDATE,
        ],
        Block::MechanicalMixer => &[MIXER_RUNNING, MIXER_TICKS, NEEDS_UPDATE],
        _ => &[],
    }
}

fn int(c: &Compound, k: &str) -> i32 {
    match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// The most a basin tank holds (1000 mB): a saved or carried amount is within 0 and that.
pub(super) fn basin_amount(v: i32) -> u32 {
    v.clamp(0, 1000) as u32
}

/// A crusher's or saw's slot count, as saved or carried: at least one, in the engine's `u8`.
pub(super) fn slot_count(n: i32) -> u8 {
    n.clamp(1, 255) as u8
}

fn fluid_tag(f: Option<(tank::Fluid, u32)>) -> Tag {
    let mut c = Compound::new();
    if let Some((fluid, n)) = f {
        c.insert("FluidName".into(), names::saved_fluid(&fluid.key()));
        c.insert("Amount".into(), Tag::Int(n as i32));
    }
    Tag::Compound(c)
}

fn fluid_of(t: &Tag) -> Option<(tank::Fluid, u32)> {
    let Tag::Compound(c) = t else { return None };
    let fluid = tank::Fluid::of_key(&names::read_fluid(c.get(&"FluidName".into()))?)?;
    Some((fluid, basin_amount(int(c, "Amount"))))
}

/// What changes in [`save_entities`]' records, from the live block entity at `pos`: the deployer
/// as it stands (`DeployerBlockEntity.write`), the crusher's `Remaining`
/// (`ProcessingInventory.remainingTime`), a burner's `fuelLevel` and `burnTimeRemaining`, saw's
/// `ProcessingTime`, a breaker's `Progress`, `NextTick` and `Breaking`, millstone's `Timer` or
/// press's `Running`, `Mode`, `Finished` and `Ticks`.
pub fn live_fields(dim: usize, pos: [i32; 3], block: Block, fields: &mut Compound) {
    use super::super::entity_data::patch;
    if block == Block::MechanicalSaw {
        super::saw::live_saw(dim, pos, fields);
    }
    if matches!(block, Block::MechanicalDrill | Block::MechanicalSaw) {
        super::saw::live_breaker(dim, pos, fields);
    }
    with_world(|w| {
        let d = &w.dims[dim];
        match block {
            Block::Deployer => {
                if let Some(dp) = d.deployers.get(&pos) {
                    fields.insert(DEPLOYER.into(), Tag::Compound(deployer_to_tag(dp)));
                }
            }
            Block::CrushingWheelController => {
                if let Some((c, _)) = d.crushers.get(&pos) {
                    patch(
                        fields,
                        CRUSHER,
                        "Remaining",
                        Tag::Float(c.remaining.to_bits()),
                    );
                }
            }
            Block::BlazeBurner => {
                if let Some(b) = d.burners.get(&pos) {
                    write_burner(b, fields);
                }
            }
            Block::Millstone => {
                if let Some(m) = d.millstones.get(&pos) {
                    fields.insert(TIMER.into(), Tag::Int(m.timer));
                }
            }
            Block::MechanicalPress => {
                if let Some(pr) = d.presses.get(&pos) {
                    write_press(pr, fields);
                }
            }
            Block::MechanicalMixer => {
                if let Some(m) = d.mixers.get(&pos) {
                    write_mixer(m, fields);
                }
            }
            // Its phase and grid are saved again as they change; its countdown runs on between,
            // and is written as it is now.
            Block::MechanicalCrafter => {
                if fields.contains_key(&PHASE.into())
                    && let Some(c) = d.crafters.get(&pos)
                {
                    fields.insert(COUNT_DOWN.into(), Tag::Int(c.count_down));
                }
            }
            _ => {}
        }
    });
}

/// `DeployerBlockEntity.write`, `CrushingWheelControllerBlockEntity.write`,
/// `BlazeBurnerBlockEntity.write`, `BasinBlockEntity.write`'s tanks,
/// `MechanicalCrafterBlockEntity.write`'s `ConnectedInput` and `Cover`, `SawBlockEntity.write`,
/// `BlockBreakingKineticBlockEntity.write`, `MillstoneBlockEntity.write`'s `Timer` and
/// `PressingBehaviour.write`'s `Running`, `Mode`, `Finished` and `Ticks` of column `chunk`.
pub fn save_entities(dim: usize, chunk: [i32; 2], out: &mut Entities) {
    super::saw::save_saws(dim, chunk, out);
    super::saw::save_breakers(dim, chunk, out);
    with_world(|w| {
        let (cx, cz) = (chunk[0], chunk[1]);
        let mine = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
        for (p, d) in w.column_deployers(dim, cx, cz) {
            out.entry(p)
                .or_default()
                .insert(DEPLOYER.into(), Tag::Compound(deployer_to_tag(&d)));
        }
        for (p, c) in w.column_crushers(dim, cx, cz) {
            let items = c
                .slots
                .iter()
                .map(|(id, n)| {
                    Tag::Compound(Compound::from([
                        ("id".into(), names::saved(id)),
                        ("count".into(), Tag::Int(i32::from(*n))),
                    ]))
                })
                .collect();
            let tag = Compound::from([
                ("Remaining".into(), Tag::Float(c.remaining.to_bits())),
                ("Applied".into(), Tag::Byte(i8::from(c.applied))),
                ("Items".into(), Tag::List(items)),
            ]);
            out.entry(p)
                .or_default()
                .insert(CRUSHER.into(), Tag::Compound(tag));
        }
        for (p, b) in w.column_burners(dim, cx, cz) {
            write_burner(&b, out.entry(p).or_default());
        }
        let d = &w.dims[dim];
        let basins = d.basin_fluids.keys().filter(|p| mine(p));
        for (p, t) in basins.filter_map(|p| Some((p, w.committed_basin(dim, *p)?))) {
            let tag = Compound::from([
                ("Input".into(), Tag::List(t.input.map(fluid_tag).to_vec())),
                ("Output".into(), Tag::List(t.output.map(fluid_tag).to_vec())),
            ]);
            out.entry(*p)
                .or_default()
                .insert(BASIN.into(), Tag::Compound(tag));
        }
        for (p, i) in d.crafter_inputs.iter().filter(|(p, _)| mine(p)) {
            out.entry(*p)
                .or_default()
                .insert(INPUT.into(), Tag::Compound(crafter_input_tag(i)));
        }
        for p in d.crafter_covers.iter().filter(|p| mine(p)) {
            out.entry(*p)
                .or_default()
                .insert(COVER.into(), Tag::Byte(1));
        }
        for (p, c) in d.crafters.iter().filter(|(p, _)| mine(p)) {
            write_crafter(c, out.entry(*p).or_default());
        }
        for (p, m) in d.millstones.iter().filter(|(p, _)| mine(p)) {
            out.entry(*p)
                .or_default()
                .insert(TIMER.into(), Tag::Int(m.timer));
        }
        for (p, pr) in d.presses.iter().filter(|(p, _)| mine(p)) {
            write_press(pr, out.entry(*p).or_default());
        }
        for (p, m) in d.mixers.iter().filter(|(p, _)| mine(p)) {
            write_mixer(m, out.entry(*p).or_default());
        }
    });
}

/// A crafter's work as `MechanicalCrafterBlockEntity.write` saves it; nothing for one idle and
/// empty.
fn write_crafter(c: &crafter::Crafter, out: &mut Compound) {
    if c.phase == crafter::Phase::Idle && c.grid.is_empty() {
        return;
    }
    let name = PHASES
        .iter()
        .find(|(_, p)| *p == c.phase)
        .map_or("IDLE", |(n, _)| n);
    let grouped = Compound::from([("Grid".into(), super::grid_stacks::grid_tag(&c.grid))]);
    out.insert(GROUPED.into(), Tag::Compound(grouped));
    out.insert(PHASE.into(), Tag::String(name.into()));
    out.insert(COUNT_DOWN.into(), Tag::Int(c.count_down));
}

/// [`write_crafter`], for tests elsewhere in processing.
#[cfg(test)]
pub(super) fn write_crafter_for_test(c: &crafter::Crafter, out: &mut Compound) {
    write_crafter(c, out);
}

/// `MechanicalCrafterBlockEntity.read`'s work: its grid (each cell's whole stack), its phase
/// (an unknown name is `IDLE`) and countdown; None when it saved none.
pub(super) fn read_crafter(tag: &Compound) -> Option<crafter::Crafter> {
    let phase = match tag.get(&PHASE.into()) {
        Some(Tag::String(s)) => {
            let s = s.to_string_lossy();
            PHASES
                .iter()
                .find(|(n, _)| *n == s)
                .map_or(crafter::Phase::Idle, |(_, p)| *p)
        }
        _ => crafter::Phase::Idle,
    };
    let grid = match tag.get(&GROUPED.into()) {
        Some(Tag::Compound(g)) => super::grid_stacks::grid_from_tag(g.get(&"Grid".into())),
        _ => Vec::new(),
    };
    if phase == crafter::Phase::Idle && grid.is_empty() {
        return None;
    }
    Some(crafter::Crafter {
        phase,
        count_down: int(tag, COUNT_DOWN).max(0),
        grid,
        ..crafter::Crafter::default()
    })
}

/// The tanks a basin saved.
pub(super) fn saved_basin(tag: &Compound) -> Option<basin::Tanks> {
    let Some(Tag::Compound(c)) = tag.get(&BASIN.into()) else {
        return None;
    };
    let pair = |k: &str| match c.get(&k.into()) {
        Some(Tag::List(l)) => [0, 1].map(|i| l.get(i).and_then(fluid_of)),
        _ => [None; 2],
    };
    Some(basin::Tanks {
        input: pair("Input"),
        output: pair("Output"),
    })
}

/// The `read`s of the fields [`save_entities`] writes.
pub fn load_entity(dim: usize, pos: [i32; 3], block: Block, tag: &Compound) {
    let compound = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    if matches!(block, Block::MechanicalDrill | Block::MechanicalSaw) {
        super::saw::load_breaker(dim, pos, tag);
    }
    if block == Block::MechanicalSaw {
        super::saw::load_saw(dim, pos, tag);
        return;
    }
    with_world(|w| match block {
        Block::Deployer => {
            if let Some(d) = compound(DEPLOYER).and_then(deployer_of) {
                w.read_deployer(dim, pos, d);
            }
        }
        Block::CrushingWheelController => {
            let Some(c) = compound(CRUSHER) else { return };
            let slots = match c.get(&"Items".into()) {
                Some(Tag::List(l)) => l
                    .iter()
                    .filter_map(|t| {
                        let Tag::Compound(s) = t else { return None };
                        let id = names::read(s.get(&"id".into()))?;
                        Some((id, slot_count(int(s, "count"))))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let remaining = match c.get(&"Remaining".into()) {
                Some(Tag::Float(b)) => crate::glue::finite_f32(f32::from_bits(*b)),
                _ => 0.0,
            };
            let crusher = crusher::Crusher {
                entity: None,
                slots,
                remaining,
                applied: matches!(c.get(&"Applied".into()), Some(Tag::Byte(b)) if *b != 0),
            };
            w.read_crusher(dim, pos, crusher);
        }
        Block::BlazeBurner => {
            let saved = read_burner(tag, burner_heat(w, dim, pos));
            w.read_burner(dim, pos, saved);
        }
        Block::Basin => {
            match saved_basin(tag) {
                Some(t) => w.dims[dim].basin_fluids.insert(pos, t),
                None => w.dims[dim].basin_fluids.remove(&pos),
            };
        }
        Block::MechanicalCrafter => {
            let d = &mut w.dims[dim];
            match compound(INPUT) {
                Some(c) => {
                    d.crafter_inputs.insert(pos, crafter_input(c));
                }
                None => {
                    d.crafter_inputs.remove(&pos);
                }
            }
            d.crafter_regroup.push(pos);
            if matches!(tag.get(&COVER.into()), Some(Tag::Byte(b)) if *b != 0) {
                d.crafter_covers.insert(pos);
            } else {
                d.crafter_covers.remove(&pos);
            }
            // At work again where it stopped (`tick` runs on from its phase).
            d.crafting.retain(|p| *p != pos);
            match read_crafter(tag) {
                Some(mut c) => {
                    if c.phase != crafter::Phase::Idle {
                        d.crafting.push(pos);
                    } else {
                        // A grid with no work to go on with (a phase this version doesn't
                        // know) drops where it stands, rather than be lost to the next start.
                        d.crafter_drops.extend(
                            std::mem::take(&mut c.grid)
                                .into_iter()
                                .map(|(_, s)| (pos, s)),
                        );
                    }
                    d.crafters.insert(pos, c);
                }
                None => {
                    if let Some(c) = d.crafters.get_mut(&pos) {
                        c.phase = crafter::Phase::Idle;
                        c.grid.clear();
                        c.count_down = 0;
                    }
                }
            }
        }
        Block::Millstone => {
            w.dims[dim].millstones.entry(pos).or_default().timer = int(tag, TIMER);
        }
        Block::MechanicalPress => w.read_press(dim, pos, read_press(tag)),
        Block::MechanicalMixer => w.read_mixer(dim, pos, read_mixer(tag)),
        _ => {}
    });
}

/// One deployer as [`deployers_to_nbt`] writes it, without its position.
fn deployer_to_tag(d: &deployer::Deployer) -> Compound {
    let Tag::List(mut list) = deployers_to_nbt(&[([0; 3], d.clone())]) else {
        return Compound::new();
    };
    let Some(Tag::Compound(mut c)) = list.pop() else {
        return Compound::new();
    };
    if let Some(Tag::IntArray(mut v)) = c.remove(&"pos".into()) {
        v.drain(..3);
        c.insert("Values".into(), Tag::IntArray(v));
    }
    c
}

/// `DeployerBlockEntity.writeSafe` of a saved deployer: its mode alone.
pub(crate) fn printed_deployer(saved: &Compound) -> Compound {
    let mode = deployer_of(saved).map(|d| d.mode).unwrap_or_default();
    deployer_to_tag(&deployer::Deployer {
        mode,
        ..Default::default()
    })
}

/// What a crafter saved of its group (`ConnectedInput`).
pub(crate) fn crafter_input(c: &Compound) -> crafter_input::Input {
    let data = match c.get(&"Data".into()) {
        Some(Tag::IntArray(v)) => v.as_chunks::<3>().0.to_vec(),
        _ => Vec::new(),
    };
    let controller = matches!(c.get(&"Controller".into()), Some(Tag::Byte(b)) if *b != 0);
    crafter_input::Input { controller, data }
}

pub(crate) fn crafter_input_tag(i: &crafter_input::Input) -> Compound {
    let data = i.data.iter().flatten().copied().collect();
    Compound::from([
        ("Controller".into(), Tag::Byte(i8::from(i.controller))),
        ("Data".into(), Tag::IntArray(data)),
    ])
}

/// The deployer [`deployer_to_tag`] saved.
pub(crate) fn deployer_of(c: &Compound) -> Option<deployer::Deployer> {
    let mut c = c.clone();
    if let Some(Tag::IntArray(mut v)) = c.remove(&"Values".into()) {
        v.splice(..0, [0; 3]);
        c.insert("pos".into(), Tag::IntArray(v));
    }
    let data = Compound::from([("deployers".into(), Tag::List(vec![Tag::Compound(c)]))]);
    deployers_from_nbt(&data).pop().map(|(_, d)| d)
}

/// `DeployerBlockEntity.write`: `State`, `Timer`, `Reach`, the held stack and `Mode`, per deployer.
pub(crate) fn deployers_to_nbt(list: &[([i32; 3], deployer::Deployer)]) -> Tag {
    Tag::List(
        list.iter()
            .map(|(p, d)| {
                let mut b = Compound::new();
                let (item, n) = d.held.clone().unwrap_or_default();
                b.insert(
                    "pos".into(),
                    Tag::IntArray(vec![
                        p[0],
                        p[1],
                        p[2],
                        i32::from(d.state.index()),
                        d.timer,
                        // Once `Reach`, which Create syncs but does not save.
                        0,
                        i32::from(n),
                        i32::from(d.mode.index()),
                        i32::from(d.locked),
                        d.held_damage as i32,
                    ]),
                );
                b.insert("HeldItem".into(), Tag::String(item.as_str().into()));
                if !d.held_components.is_empty() {
                    b.insert(
                        "HeldComponents".into(),
                        Tag::ByteArray(d.held_components.clone()),
                    );
                }
                if !d.inventory.is_empty() {
                    b.insert("Inventory".into(), inventory_to_nbt(&d.inventory));
                }
                if let Some(owner) = d.owner {
                    b.insert("Owner".into(), Tag::IntArray(uuid_ints(owner).to_vec()));
                }
                Tag::Compound(b)
            })
            .collect(),
    )
}

/// A UUID as `NbtUtils.createUUID` writes it: four ints, most significant first.
fn uuid_ints(u: u128) -> [i32; 4] {
    std::array::from_fn(|i| (u >> (96 - 32 * i)) as u32 as i32)
}

/// `DeployerBlockEntity.write`'s `Inventory` past the hand: each stack with its slot.
fn inventory_to_nbt(list: &[(u32, deployer::Stack)]) -> Tag {
    Tag::List(
        list.iter()
            .map(|(slot, st)| {
                let mut c = Compound::new();
                c.insert(
                    "Values".into(),
                    Tag::IntArray(vec![*slot as i32, i32::from(st.count), st.damage as i32]),
                );
                c.insert("Item".into(), Tag::String(st.item.as_str().into()));
                if !st.components.is_empty() {
                    c.insert("Components".into(), Tag::ByteArray(st.components.clone()));
                }
                Tag::Compound(c)
            })
            .collect(),
    )
}

fn inventory_from_nbt(tag: Option<&Tag>) -> Vec<(u32, deployer::Stack)> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let Some(Tag::IntArray(v)) = c.get(&"Values".into()) else {
                return None;
            };
            let stack = apart(&names::read(c.get(&"Item".into()))?);
            let count = (*v.get(1)?).clamp(0, 64) as u8;
            (count > 0).then(|| {
                (
                    (*v.first().unwrap_or(&1)).max(1) as u32,
                    deployer::Stack {
                        item: stack.item,
                        count,
                        damage: v.get(2).map_or(0, |d| (*d).max(0) as u32).max(stack.damage),
                        components: match c.get(&"Components".into()) {
                            Some(Tag::ByteArray(b)) => b.clone(),
                            _ => stack.components,
                        },
                    },
                )
            })
        })
        .collect()
}

/// The stack `name` names, its item, wear and components apart: up to 0.2.6 a hand an arm had
/// filled was saved under the arm's name for the stack, its data in it.
fn apart(name: &str) -> deployer::Stack {
    let mut nbt = names::to_nbt(name);
    let mut stack = deployer::Stack {
        item: items::base(name).to_owned(),
        ..Default::default()
    };
    if let Some(Tag::Compound(mut components)) = nbt.remove(&"components".into()) {
        if let Some(Tag::Int(damage)) = components.remove(&"minecraft:damage".into()) {
            stack.damage = damage.max(0) as u32;
        }
        if !components.is_empty() {
            stack.components = Tag::Compound(components)
                .to_network_bytes()
                .unwrap_or_default();
        }
    }
    stack
}

pub(crate) fn deployers_from_nbt(data: &Compound) -> Vec<([i32; 3], deployer::Deployer)> {
    let Some(Tag::List(list)) = data.get(&"deployers".into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|b| {
            let Tag::Compound(b) = b else { return None };
            let Some(Tag::IntArray(v)) = b.get(&"pos".into()) else {
                return None;
            };
            let item = names::read(b.get(&"HeldItem".into())).unwrap_or_default();
            let hand = apart(&item);
            let n = (*v.get(6)?).clamp(0, 64) as u8;
            Some((
                [*v.first()?, *v.get(1)?, *v.get(2)?],
                deployer::Deployer {
                    state: deployer::State::from_index(*v.get(3)? as u8),
                    timer: *v.get(4)?,
                    reach: 0.0,
                    held: (!hand.item.is_empty() && n > 0).then_some((hand.item, n)),
                    // Saved before modes: using.
                    mode: deployer::Mode::from_index(v.get(7).copied().unwrap_or(0) as u8),
                    breaking: None,
                    locked: v.get(8).is_some_and(|l| *l != 0),
                    held_damage: v.get(9).map_or(0, |d| (*d).max(0) as u32).max(hand.damage),
                    held_components: match b.get(&"HeldComponents".into()) {
                        Some(Tag::ByteArray(c)) => c.clone(),
                        _ => hand.components,
                    },
                    fist_bump: false,
                    activated: false,
                    initialized: false,
                    inventory: inventory_from_nbt(b.get(&"Inventory".into())),
                    owner: match b.get(&"Owner".into()) {
                        Some(Tag::IntArray(v)) if v.len() == 4 => Some(
                            v.iter()
                                .fold(0u128, |u, i| (u << 32) | u128::from(*i as u32)),
                        ),
                        _ => None,
                    },
                    look: create_engine::deployer::Look::default(),
                },
            ))
        })
        .collect()
}

/// The `crushers` an older version saved with the column: each controller's position, time
/// left and whether its result was applied, and its slots' ids and counts.
fn crushers_from_nbt(data: &Compound) -> Vec<([i32; 3], crusher::Crusher)> {
    let Some(Tag::List(list)) = data.get(&"crushers".into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|b| {
            let Tag::Compound(b) = b else { return None };
            let Some(Tag::IntArray(pos)) = b.get(&"pos".into()) else {
                return None;
            };
            let Some(Tag::List(ids)) = b.get(&"ids".into()) else {
                return None;
            };
            let Some(Tag::IntArray(counts)) = b.get(&"counts".into()) else {
                return None;
            };
            let slots = ids
                .iter()
                .zip(counts)
                .filter_map(|(id, n)| match id {
                    Tag::String(id) => Some((id.to_string_lossy(), slot_count(*n))),
                    _ => None,
                })
                .collect();
            let c = crusher::Crusher {
                entity: None,
                slots,
                remaining: crate::glue::f32_from_int_bits(*pos.get(3)?),
                applied: *pos.get(4)? != 0,
            };
            Some(([*pos.first()?, *pos.get(1)?, *pos.get(2)?], c))
        })
        .collect()
}

/// A saved burner's fuel type when it is creative: its heat follows.
pub(super) const CREATIVE_BURNER: i32 = 3;

pub(super) fn heat_of(i: i32) -> create_engine::fan::Heat {
    use create_engine::fan::Heat;
    match i {
        2 => Heat::Fading,
        3 => Heat::Kindled,
        4 => Heat::Seething,
        _ => Heat::Smouldering,
    }
}

/// The burner the port's own records give (its `BurnerState` before it took Create's keys, the
/// carry path, the older column) from its fuel type and `remaining`, a creative burner's heat
/// in place of the burn time. The burn time counts down from zero, so it is never negative.
pub(super) fn burner_from(kind: i32, value: i32) -> burner::Burner {
    if kind == CREATIVE_BURNER {
        burner::Burner {
            creative: Some(heat_of(value)),
            ..burner::Burner::default()
        }
    } else {
        burner::Burner {
            fuel: burner::Fuel::from_index(kind),
            remaining: value.max(0),
            ..burner::Burner::default()
        }
    }
}

/// `BlazeBurnerBlockEntity.write`: a burner's `fuelLevel` and `burnTimeRemaining`, or
/// `isCreative` alone for a creative one, written for every burner. A `BurnerState` the port
/// saved before it took Create's keys is left out.
fn write_burner(b: &burner::Burner, out: &mut Compound) {
    out.remove(&OLD_BURNER.into());
    if b.creative.is_some() {
        out.remove(&FUEL_LEVEL.into());
        out.remove(&BURN_TIME.into());
        out.insert(IS_CREATIVE.into(), Tag::Byte(1));
    } else {
        out.remove(&IS_CREATIVE.into());
        out.insert(FUEL_LEVEL.into(), Tag::Int(b.fuel.index()));
        out.insert(BURN_TIME.into(), Tag::Int(b.remaining));
    }
}

/// The heat the burner at `pos` shows (`getHeatLevelFromBlock`), which a creative one keeps.
fn burner_heat(
    w: &create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
) -> Option<create_engine::fan::Heat> {
    let (_, info) = w.table.get(w.state_at(dim, pos)?)?;
    info.heat
}

/// [`load_entity`] of a burner that came with its column.
pub fn load_burner(dim: usize, pos: [i32; 3], tag: &Compound) {
    with_world(|w| {
        let saved = read_burner(tag, burner_heat(w, dim, pos));
        w.load_burner(dim, pos, saved);
    });
}

/// `BlazeBurnerBlockEntity.read`: `fuelLevel`, `burnTimeRemaining` and `isCreative`, each 0 when
/// it is missing (`CompoundTag.getInt`, `getBoolean`), a creative burner holding the heat its
/// block shows (`shown`). A fuel level past the three `FuelType`s is none (Java's
/// `FuelType.values()[i]` throws there). A tag with none of these keys but a `BurnerState` is
/// one the port saved before it took Create's keys.
pub(super) fn read_burner(
    tag: &Compound,
    shown: Option<create_engine::fan::Heat>,
) -> burner::Burner {
    let create = [FUEL_LEVEL, BURN_TIME, IS_CREATIVE]
        .iter()
        .any(|k| tag.contains_key(&(*k).into()));
    if !create && let Some(Tag::Compound(c)) = tag.get(&OLD_BURNER.into()) {
        return burner_from(int(c, "Fuel"), int(c, "Remaining"));
    }
    if get_int(tag, IS_CREATIVE) & 0xFF != 0 {
        return burner::Burner {
            creative: Some(shown.unwrap_or(create_engine::fan::Heat::Smouldering)),
            ..burner::Burner::default()
        };
    }
    burner::Burner {
        fuel: burner::Fuel::from_index(get_int(tag, FUEL_LEVEL)),
        remaining: get_int(tag, BURN_TIME),
        ..burner::Burner::default()
    }
}

/// `CompoundTag.getInt`: any number (`NumericTag.getAsInt`: a long's low bits, a float or double
/// floored), else 0. `getBoolean` is its low byte not 0.
fn get_int(c: &Compound, k: &str) -> i32 {
    match c.get(&k.into()) {
        Some(Tag::Byte(v)) => i32::from(*v),
        Some(Tag::Short(v)) => i32::from(*v),
        Some(Tag::Int(v)) => *v,
        Some(Tag::Long(v)) => *v as i32,
        Some(Tag::Float(v)) => f32::from_bits(*v).floor() as i32,
        Some(Tag::Double(v)) => f64::from_bits(*v).floor() as i32,
        _ => 0,
    }
}

fn burners_from_nbt(data: &Compound) -> Vec<([i32; 3], burner::Burner)> {
    let Some(Tag::IntArray(v)) = data.get(&"burners".into()) else {
        return Vec::new();
    };
    v.as_chunks::<5>()
        .0
        .iter()
        .map(|c| ([c[0], c[1], c[2]], burner_from(c[3], c[4])))
        .collect()
}

fn basins_from_nbt(data: &Compound) -> Vec<([i32; 3], basin::Tanks)> {
    let Some(Tag::IntArray(v)) = data.get(&"basins".into()) else {
        return Vec::new();
    };
    let keys = crate::glue::fluids::fluid_keys(data, "basins");
    v.as_chunks::<11>()
        .0
        .iter()
        .map(|c| {
            let tank = |i: usize| {
                tank::Codes::fluid(&keys, c[3 + 2 * i]).map(|f| (f, basin_amount(c[4 + 2 * i])))
            };
            (
                [c[0], c[1], c[2]],
                basin::Tanks {
                    input: [tank(0), tank(1)],
                    output: [tank(2), tank(3)],
                },
            )
        })
        .collect()
}

/// Crafters joined with the wrench: x, y, z, controller, the count, then the offsets.
fn inputs_from_nbt(data: &Compound) -> Vec<([i32; 3], crafter_input::Input)> {
    let mut inputs = Vec::new();
    let Some(Tag::IntArray(v)) = data.get(&"crafter_inputs".into()) else {
        return inputs;
    };
    let mut rest = &v[..];
    while let [x, y, z, controller, n, more @ ..] = rest {
        let n = (*n).clamp(0, 4096) as usize;
        let Some(offsets) = more.get(..n * 3) else {
            break;
        };
        let data = offsets
            .as_chunks::<3>()
            .0
            .iter()
            .map(|o| [o[0], o[1], o[2]])
            .collect();
        inputs.push((
            [*x, *y, *z],
            crafter_input::Input {
                controller: *controller != 0,
                data,
            },
        ));
        rest = &more[n * 3..];
    }
    inputs
}

/// Crafters with a slot cover: x, y, z each.
fn covers_from_nbt(data: &Compound) -> Vec<[i32; 3]> {
    match data.get(&"crafter_covers".into()) {
        Some(Tag::IntArray(v)) => v
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2]])
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::fan::Heat;

    #[test]
    fn a_deployer_s_slots_read_a_stack_as_java_s_create_gives_it() {
        let worn = Tag::compound([("minecraft:damage", Tag::Int(3))]);
        let sword = Tag::compound([
            ("id", Tag::String("minecraft:diamond_sword".into())),
            ("count", Tag::Int(1)),
            ("components", worn),
        ]);
        let slot = [("Values", Tag::IntArray(vec![35, 1, 0])), ("Item", sword)];
        let read = inventory_from_nbt(Some(&Tag::List(vec![Tag::compound(slot)])));
        assert_eq!(read[0].0, 35);
        assert_eq!(read[0].1.item, "minecraft:diamond_sword");
        assert_eq!(read[0].1.damage, 3);
    }

    #[test]
    fn a_long_potion_in_a_basin_is_saved_whole() {
        use crate::glue::logistics::names::testing::{potion, written};
        let held = Some((tank::Fluid::of_key(&potion()).unwrap(), 250));
        let saved = written(&Compound::from([("Fluid".into(), fluid_tag(held))]));
        assert_eq!(fluid_of(saved.get(&"Fluid".into()).unwrap()), held);
    }

    #[test]
    fn another_mods_fluid_in_a_basin_is_saved_whole() {
        use crate::glue::logistics::names::testing::{goos, written};
        for key in goos() {
            let held = Some((tank::Fluid::of_key(&key).unwrap(), 250));
            let saved = written(&Compound::from([("Fluid".into(), fluid_tag(held))]));
            assert_eq!(fluid_of(saved.get(&"Fluid".into()).unwrap()), held);
        }
    }

    #[test]
    fn cut_crafter_chains_are_kept_in_a_file_of_the_world() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::processing::persist::tests::cut_crafter_chains_are_kept_in_a_file_of_the_world",
            || {
                let (s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    let kept = || {
                        let ints = |w: &mut create_engine::world::CreateWorld| {
                            w.crafter_cuts(0).map(crafter::Cut::to_ints).collect()
                        };
                        with_world(ints).unwrap_or_else(Vec::new)
                    };
                    // As a world that opens again.
                    let reopen = || {
                        forget_crafter_cuts();
                        with_world(|w| w.load_crafter_cuts(0, std::iter::empty()));
                        with_world(|w| w.cut_chains_came(0, |_| Some((0, true))));
                        assert!(kept().is_empty());
                        load_crafter_cuts(&s, 0);
                        kept()
                    };
                    assert!(reopen().is_empty());
                    let cut = crafter::Cut::from_ints([15, 64, -3, 64]).unwrap();
                    with_world(|w| w.load_crafter_cuts(0, std::iter::once(cut)));
                    column_left();
                    save_left_cuts(&s);
                    assert_eq!(reopen(), [cut.to_ints()]);
                    // One that can't be read is left alone.
                    let file = world_data::folder(&s).unwrap().join(CRAFTER_CUTS);
                    std::fs::write(&file, b"damaged").unwrap();
                    assert!(reopen().is_empty());
                    save_crafter_cuts(&s);
                    assert_eq!(std::fs::read(&file).unwrap(), b"damaged");
                });
            },
        );
    }

    fn tag(entries: &[(&str, Tag)]) -> Compound {
        entries
            .iter()
            .map(|(k, v)| ((*k).into(), v.clone()))
            .collect()
    }

    /// `BlazeBurnerBlockEntity.write`: `fuelLevel` and `burnTimeRemaining` for every burner, one
    /// without fuel too, or `isCreative` alone for a creative one; the port's old `BurnerState`
    /// goes.
    #[test]
    fn a_burner_saves_create_s_keys() {
        let fed = burner::Burner {
            fuel: burner::Fuel::Normal,
            remaining: 1553,
            ..burner::Burner::default()
        };
        let mut out = tag(&[(OLD_BURNER, Tag::Compound(Compound::new()))]);
        write_burner(&fed, &mut out);
        assert_eq!(
            out,
            tag(&[(FUEL_LEVEL, Tag::Int(1)), (BURN_TIME, Tag::Int(1553))])
        );
        let mut out = Compound::new();
        write_burner(&burner::Burner::default(), &mut out);
        assert_eq!(
            out,
            tag(&[(FUEL_LEVEL, Tag::Int(0)), (BURN_TIME, Tag::Int(0))])
        );
        let creative = burner::Burner {
            creative: Some(Heat::Seething),
            ..burner::Burner::default()
        };
        write_burner(&creative, &mut out);
        assert_eq!(out, tag(&[(IS_CREATIVE, Tag::Byte(1))]));
        // Fed again (a `/data` read): the creative flag goes.
        write_burner(&fed, &mut out);
        assert!(!out.contains_key(&IS_CREATIVE.into()));
    }

    /// `BlazeBurnerBlockEntity.read`: what `/setblock` or `/data` gives in Create's keys, each 0
    /// when missing and any number read as `CompoundTag.getInt` reads it; a creative burner holds
    /// its block's heat, whatever fuel the tag also has.
    #[test]
    fn a_burner_reads_create_s_keys() {
        let read = |entries: &[(&str, Tag)]| read_burner(&tag(entries), Some(Heat::Kindled));
        let b = read(&[(FUEL_LEVEL, Tag::Int(1)), (BURN_TIME, Tag::Int(300))]);
        assert_eq!(
            (b.fuel, b.remaining, b.creative),
            (burner::Fuel::Normal, 300, None)
        );
        let b = read(&[(FUEL_LEVEL, Tag::Byte(2)), (BURN_TIME, Tag::Short(40))]);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Special, 40));
        // `getInt` floors a float or double and takes a long's low bits; a negative time stays.
        let b = read(&[
            (FUEL_LEVEL, Tag::Double(1.9f64.to_bits())),
            (BURN_TIME, Tag::Float((-2.5f32).to_bits())),
        ]);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Normal, -3));
        let b = read(&[(BURN_TIME, Tag::Long((1 << 32) + 7))]);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::None, 7));
        // Not a number, or a fuel level past `FuelType`: none.
        let b = read(&[
            (FUEL_LEVEL, Tag::String("1".into())),
            (BURN_TIME, Tag::Int(5)),
        ]);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::None, 5));
        assert_eq!(read(&[(FUEL_LEVEL, Tag::Int(3))]).fuel, burner::Fuel::None);
        // `isCreative`: its block's heat, the fuel not kept; `getBoolean` reads the low byte.
        let b = read(&[
            (IS_CREATIVE, Tag::Byte(1)),
            (FUEL_LEVEL, Tag::Int(1)),
            (BURN_TIME, Tag::Int(300)),
        ]);
        assert_eq!(
            (b.creative, b.fuel, b.remaining),
            (Some(Heat::Kindled), burner::Fuel::None, 0)
        );
        assert_eq!(read(&[(IS_CREATIVE, Tag::Int(256))]).creative, None);
        assert_eq!(
            read_burner(&tag(&[(IS_CREATIVE, Tag::Byte(1))]), None).creative,
            Some(Heat::Smouldering)
        );
    }

    /// `load_entity` on a placed burner: Create's keys feed it (it burns), and a creative one
    /// takes the heat its block shows.
    #[test]
    fn a_placed_burner_loads_create_s_keys() {
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        const SEETHING: &str = "create:blaze_burner[blaze=seething,facing=north]";
        isolated_assembly(
            "glue::processing::persist::tests::a_placed_burner_loads_create_s_keys",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(SEETHING, 0)], |_| {});
                with_test_world(world, || {
                    let pos = [0, 64, 0];
                    let seething = s.state(SEETHING);
                    assert!(s.level().set_state(pos, seething, update_all()));
                    let fed = tag(&[(FUEL_LEVEL, Tag::Int(1)), (BURN_TIME, Tag::Int(300))]);
                    load_entity(0, pos, Block::BlazeBurner, &fed);
                    let (b, burning) =
                        with_world(|w| (w.dims[0].burners[&pos], w.dims[0].burning.contains(&pos)))
                            .unwrap();
                    assert_eq!(
                        (b.fuel, b.remaining, burning),
                        (burner::Fuel::Normal, 300, true)
                    );
                    load_entity(
                        0,
                        pos,
                        Block::BlazeBurner,
                        &tag(&[(IS_CREATIVE, Tag::Byte(1))]),
                    );
                    let b = with_world(|w| w.dims[0].burners[&pos]).unwrap();
                    assert_eq!(b.creative, Some(Heat::Seething));
                    // Saved back as Create writes it.
                    let mut out = Entities::default();
                    save_entities(0, [0, 0], &mut out);
                    assert_eq!(out[&pos], tag(&[(IS_CREATIVE, Tag::Byte(1))]));
                });
            },
        );
    }

    /// `BlazeBurnerBlockEntity.tick` after a read: normal fuel shows its heat on the block at the
    /// next tick, special fuel leaves the block until it ends, a burner without fuel smoulders,
    /// a creative one keeps its block, and an empty one reads nothing.
    #[test]
    fn a_burner_s_tick_shows_what_it_read_as_create_s_does() {
        use crate::glue::processing::basin::tick_burners;
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        const STATES: [(&str, u16); 5] = [
            ("create:blaze_burner[blaze=none,facing=north]", 0),
            ("create:blaze_burner[blaze=smouldering,facing=north]", 1),
            ("create:blaze_burner[blaze=fading,facing=north]", 2),
            ("create:blaze_burner[blaze=kindled,facing=north]", 3),
            ("create:blaze_burner[blaze=seething,facing=north]", 4),
        ];
        isolated_assembly(
            "glue::processing::persist::tests::a_burner_s_tick_shows_what_it_read_as_create_s_does",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &STATES, |_| {});
                with_test_world(world, || {
                    let heat =
                        |s: &mut TestServer, pos| s.level().info(pos).and_then(|(_, i)| i.heat);
                    let fed = |fuel: i32, time: i32| {
                        tag(&[(FUEL_LEVEL, Tag::Int(fuel)), (BURN_TIME, Tag::Int(time))])
                    };
                    let cases = [
                        (1, fed(1, 3000), Heat::Kindled, Heat::Kindled),
                        (4, fed(2, 3000), Heat::Seething, Heat::Smouldering),
                        (4, fed(0, 0), Heat::Smouldering, Heat::Smouldering),
                        (
                            3,
                            tag(&[(IS_CREATIVE, Tag::Byte(1))]),
                            Heat::Kindled,
                            Heat::Kindled,
                        ),
                        (0, fed(1, 3000), Heat::None, Heat::None),
                    ];
                    let mut placed = Vec::new();
                    for (x, (state, data, _, _)) in cases.iter().enumerate() {
                        let pos = [2 * x as i32, 64, 0];
                        let state = s.state(STATES[*state].0);
                        assert!(s.level().set_state(pos, state, update_all()));
                        load_entity(0, pos, Block::BlazeBurner, data);
                        placed.push(pos);
                    }
                    // A command set them, and they read their data.
                    tick_burners(&mut s.level());
                    for (pos, (_, _, after, _)) in placed.iter().zip(&cases) {
                        assert_eq!(heat(&mut s, *pos), Some(*after), "{pos:?}");
                    }
                    // The kindled block with special fuel set to smouldering stays so.
                    let smouldering = s.state(STATES[1].0);
                    assert!(s.level().set_state(placed[1], smouldering, update_all()));
                    tick_burners(&mut s.level());
                    assert_eq!(heat(&mut s, placed[1]), Some(Heat::Smouldering));
                    for (pos, (_, _, _, later)) in placed.iter().zip(&cases) {
                        assert_eq!(heat(&mut s, *pos), Some(*later), "{pos:?}");
                    }
                    assert!(with_world(|w| !w.dims[0].burners.contains_key(&placed[4])).unwrap());
                });
            },
        );
    }

    /// A burner the port saved before it took Create's keys (`BurnerState`) reads as it was,
    /// unless Create's keys are there too (a `/data merge` onto it).
    #[test]
    fn a_burner_saved_by_an_older_port_reads_back() {
        let old = |fuel: i32, remaining: i32| {
            (
                OLD_BURNER,
                Tag::Compound(tag(&[
                    ("Fuel", Tag::Int(fuel)),
                    ("Remaining", Tag::Int(remaining)),
                ])),
            )
        };
        let b = read_burner(&tag(&[old(1, 900)]), None);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Normal, 900));
        let b = read_burner(&tag(&[old(CREATIVE_BURNER, 4)]), Some(Heat::Kindled));
        assert_eq!(b.creative, Some(Heat::Seething));
        let b = read_burner(&tag(&[old(1, 900), (BURN_TIME, Tag::Int(20))]), None);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::None, 20));
    }

    /// A mixer mid-cycle reads back `Running`, `Ticks` and `NeedsUpdate`: what Create saves.
    /// Not saved: a reloaded mixer works its processing time out again, for a recipe it looks
    /// for again, and its basin is not removed.
    #[test]
    fn a_mixer_mid_cycle_reads_back_running_and_ticks_as_saved() {
        let mut mixer = basin::Mixer::default();
        mixer.start(4);
        mixer.running_ticks = 27;
        mixer.processing_ticks = 9;
        mixer.operator.checker.schedule();
        mixer.operator.removed = true;
        let mut saved = Compound::new();
        write_mixer(&mixer, &mut saved);
        assert_eq!(saved.get(&"Running".into()), Some(&Tag::Byte(1)));
        assert_eq!(saved.get(&"Ticks".into()), Some(&Tag::Int(27)));
        assert_eq!(saved.get(&"NeedsUpdate".into()), Some(&Tag::Byte(1)));
        let back = read_mixer(&saved);
        assert!(back.running);
        assert_eq!(back.running_ticks, 27);
        assert!(back.operator.checker.pending());
        assert_eq!(
            (
                back.processing_ticks,
                back.operator.recipe,
                back.operator.removed
            ),
            (0, None, false)
        );
        // A mixer at rest, and a tag that saves nothing for it, read as a new one.
        let mut rest = Compound::new();
        write_mixer(&basin::Mixer::default(), &mut rest);
        assert_eq!(read_mixer(&rest), basin::Mixer::default());
        assert_eq!(read_mixer(&Compound::new()), basin::Mixer::default());
    }

    /// `PressingBehaviour.read`: the press's cycle and its `basinChecker`, nothing else.
    #[test]
    fn a_press_mid_cycle_reads_back_its_cycle_and_needs_update_as_saved() {
        let mut press = press::Press::default();
        press.start_in_basin(4);
        press.ticks = 120;
        press.operator.checker.schedule();
        press.operator.removed = true;
        let mut saved = Compound::new();
        write_press(&press, &mut saved);
        let back = read_press(&saved);
        assert_eq!(
            (back.running, back.ticks, back.mode),
            (true, 120, press::Mode::Basin)
        );
        assert!(back.operator.checker.pending());
        assert_eq!((back.operator.recipe, back.operator.removed), (None, false));
        let mut ended = Compound::new();
        write_press(&press::Press::default(), &mut ended);
        assert_eq!(read_press(&ended), press::Press::default());
        assert_eq!(read_press(&Compound::new()), press::Press::default());
    }

    #[test]
    fn a_crafters_work_reads_back_and_an_old_save_has_none() {
        let named = super::super::grid_stacks::cell_from_tag(&Tag::Compound(Compound::from([
            ("x".into(), Tag::Int(0)),
            ("y".into(), Tag::Int(0)),
            (
                "item".into(),
                Tag::Compound(Compound::from([
                    ("id".into(), Tag::String("minecraft:diamond_sword".into())),
                    ("count".into(), Tag::Int(1)),
                    (
                        "components".into(),
                        Tag::Compound(Compound::from([(
                            "minecraft:custom_name".into(),
                            Tag::String("Tank".into()),
                        )])),
                    ),
                ])),
            ),
        ])))
        .unwrap();
        let c = crafter::Crafter {
            phase: crafter::Phase::Inserting,
            count_down: 3,
            grid: vec![named.clone()],
            ..crafter::Crafter::default()
        };
        let mut out = Compound::new();
        write_crafter(&c, &mut out);
        let back = read_crafter(&out).unwrap();
        assert_eq!(
            (back.phase, back.count_down, back.grid),
            (c.phase, 3, vec![named])
        );
        // Idle and empty: nothing written, nothing read.
        let mut idle = Compound::new();
        write_crafter(&crafter::Crafter::default(), &mut idle);
        assert!(idle.is_empty());
        // Saved before crafters saved their work (only `ConnectedInput` and `Cover`).
        let old = Compound::from([(COVER.into(), Tag::Byte(1))]);
        assert!(read_crafter(&old).is_none());
        // An unknown phase name reads as idle; with a grid, the grid is still read.
        let mut odd = out.clone();
        odd.insert(PHASE.into(), Tag::String("DANCING".into()));
        assert_eq!(read_crafter(&odd).unwrap().phase, crafter::Phase::Idle);
    }

    /// The record of a crafter is made as its phase begins; saved later, it has the countdown as
    /// it is then, so a reload goes on with the phase rather than start it over.
    #[test]
    fn a_crafter_saves_its_countdown_as_it_runs() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        let pos = [3, 64, 5];
        isolated_assembly(
            "glue::processing::persist::tests::a_crafter_saves_its_countdown_as_it_runs",
            || {
                let (_s, world) = TestServer::with_extra_states(&[], &[], |_| {});
                with_test_world(world, || {
                    let c = crafter::Crafter {
                        phase: crafter::Phase::Crafting,
                        count_down: 2000,
                        grid: vec![((0, 0), crafter::Stack::plain("minecraft:bread", 1))],
                        ..crafter::Crafter::default()
                    };
                    let mut record = Compound::new();
                    write_crafter(&c, &mut record);
                    with_world(|w| {
                        let d = &mut w.dims[0];
                        d.crafters.insert(pos, c);
                        d.crafters.get_mut(&pos).unwrap().count_down = 1234;
                    });
                    live_fields(0, pos, Block::MechanicalCrafter, &mut record);
                    assert_eq!(record.get(&COUNT_DOWN.into()), Some(&Tag::Int(1234)));
                    let back = read_crafter(&record).unwrap();
                    assert_eq!(
                        (back.phase, back.count_down),
                        (crafter::Phase::Crafting, 1234)
                    );
                    // A crafter whose record has no work gains no countdown.
                    let mut idle = Compound::new();
                    live_fields(0, pos, Block::MechanicalCrafter, &mut idle);
                    assert!(idle.is_empty());
                });
            },
        );
    }

    #[test]
    fn deployers_and_crafter_inputs_read_back_as_saved() {
        let d = deployer::Deployer {
            held: Some(("minecraft:stone".into(), 3)),
            timer: 120,
            reach: 0.75,
            locked: true,
            held_damage: 7,
            held_components: vec![10, 0],
            owner: Some(0x0123_4567_89ab_cdef_0011_2233_4455_6677),
            inventory: vec![(
                3,
                deployer::Stack {
                    item: "minecraft:cobblestone".into(),
                    count: 5,
                    ..Default::default()
                },
            )],
            ..Default::default()
        };
        let mut data = Compound::new();
        data.insert(
            "deployers".into(),
            deployers_to_nbt(&[([1, 2, 3], d.clone())]),
        );
        let back = deployers_from_nbt(&data);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].0, [1, 2, 3]);
        assert_eq!(back[0].1.held, d.held);
        assert_eq!(back[0].1.timer, 120);
        // `Reach` is synced, not saved.
        assert_eq!(back[0].1.reach, 0.0);
        assert!(back[0].1.locked);
        assert_eq!(back[0].1.held_damage, 7);
        assert_eq!(back[0].1.held_components, d.held_components);
        assert_eq!(back[0].1.inventory, d.inventory);
        assert_eq!(back[0].1.owner, d.owner);

        // Two crafters: one alone with no offsets, one controller with two.
        data.insert(
            "crafter_inputs".into(),
            Tag::IntArray(vec![0, 0, 0, 0, 0, 5, 6, 7, 1, 2, 1, 0, 0, 0, 1, 0]),
        );
        let inputs = inputs_from_nbt(&data);
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[1].0, [5, 6, 7]);
        assert!(inputs[1].1.controller);
        assert_eq!(inputs[1].1.data, vec![[1, 0, 0], [0, 1, 0]]);
    }
}
