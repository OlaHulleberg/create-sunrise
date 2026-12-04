//! The machines' state, saved in their block entities: deployers, crushing wheel controllers,
//! blaze burners, basins' tanks, mechanical crafters' connections and covers, and the drills' and
//! saws' breaking. An older version kept them with the column under `deployers`, `crushers`,
//! `burners`, `basins`, `crafter_inputs` and `crafter_covers`, read once by [`load`].

use crate::glue::entity_data::Entities;
use crate::glue::world::with_world;
use crate::platform::{Compound, Tag};
use create_engine::{
    Block, basin, basin_operator, burner, crafter_input, crusher, deployer, press, tank,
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
        d.crafter_inputs.extend(inputs);
        d.crafter_covers.extend(covers);
        d.basin_fluids.extend(basins);
    });
}

const DEPLOYER: &str = "DeployerState";
const CRUSHER: &str = "CrusherState";
const BURNER: &str = "BurnerState";
const BASIN: &str = "BasinTanks";
const INPUT: &str = "ConnectedInput";
const COVER: &str = "Cover";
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
fn write_mixer(m: &basin::Mixer, out: &mut Compound) {
    out.insert(MIXER_RUNNING.into(), Tag::Byte(i8::from(m.running)));
    out.insert(MIXER_TICKS.into(), Tag::Int(m.running_ticks));
    write_checker(&m.operator, out);
}

/// `MechanicalMixerBlockEntity.read`: what it saves, the rest of a new block entity's (no
/// recipe, no processing time worked out).
fn read_mixer(tag: &Compound) -> basin::Mixer {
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
fn read_press(tag: &Compound) -> press::Press {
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
fn write_press(pr: &press::Press, out: &mut Compound) {
    out.insert(PRESS_RUNNING.into(), Tag::Byte(i8::from(pr.running)));
    out.insert(PRESS_MODE.into(), Tag::Int(i32::from(pr.mode.index())));
    out.insert(PRESS_FINISHED.into(), Tag::Byte(i8::from(pr.finished)));
    out.insert(PRESS_TICKS.into(), Tag::Int(pr.ticks));
    write_checker(&pr.operator, out);
}

pub(super) fn saved_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::Deployer => &[DEPLOYER],
        Block::CrushingWheelController => &[CRUSHER],
        Block::BlazeBurner => &[BURNER],
        Block::Basin => &[BASIN],
        Block::MechanicalCrafter => &[INPUT, COVER],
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
        c.insert("FluidName".into(), Tag::String(fluid.key().as_str().into()));
        c.insert("Amount".into(), Tag::Int(n as i32));
    }
    Tag::Compound(c)
}

fn fluid_of(t: &Tag) -> Option<(tank::Fluid, u32)> {
    let Tag::Compound(c) = t else { return None };
    let Some(Tag::String(name)) = c.get(&"FluidName".into()) else {
        return None;
    };
    let fluid = tank::Fluid::of_key(&name.to_string_lossy())?;
    Some((fluid, basin_amount(int(c, "Amount"))))
}

/// What changes in [`save_entities`]' records, from the live block entity at `pos`: the deployer
/// as it stands (`DeployerBlockEntity.write`), the crusher's `Remaining`
/// (`ProcessingInventory.remainingTime`), burner's `Remaining` (`remainingBurnTime`), saw's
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
                if let Some(b) = d.burners.get(&pos)
                    && b.creative.is_none()
                {
                    patch(fields, BURNER, "Remaining", Tag::Int(b.remaining));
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
                        ("id".into(), Tag::String(id.as_str().into())),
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
            let (fuel, remaining) = match b.creative {
                Some(h) => (CREATIVE_BURNER, h as i32),
                None => (b.fuel.index(), b.remaining),
            };
            let tag = Compound::from([
                ("Fuel".into(), Tag::Int(fuel)),
                ("Remaining".into(), Tag::Int(remaining)),
            ]);
            out.entry(p)
                .or_default()
                .insert(BURNER.into(), Tag::Compound(tag));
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
            let tag = Compound::from([
                ("Controller".into(), Tag::Byte(i8::from(i.controller))),
                (
                    "Data".into(),
                    Tag::IntArray(i.data.iter().flatten().copied().collect()),
                ),
            ]);
            out.entry(*p)
                .or_default()
                .insert(INPUT.into(), Tag::Compound(tag));
        }
        for p in d.crafter_covers.iter().filter(|p| mine(p)) {
            out.entry(*p)
                .or_default()
                .insert(COVER.into(), Tag::Byte(1));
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
                        let Some(Tag::String(id)) = s.get(&"id".into()) else {
                            return None;
                        };
                        Some((id.to_string_lossy(), slot_count(int(s, "count"))))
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
            let Some(c) = compound(BURNER) else { return };
            w.read_burner(dim, pos, burner_from(int(c, "Fuel"), int(c, "Remaining")));
        }
        Block::Basin => {
            let tanks = compound(BASIN).map(|c| {
                let pair = |k: &str| match c.get(&k.into()) {
                    Some(Tag::List(l)) => [0, 1].map(|i| l.get(i).and_then(fluid_of)),
                    _ => [None; 2],
                };
                basin::Tanks {
                    input: pair("Input"),
                    output: pair("Output"),
                }
            });
            match tanks {
                Some(t) => w.dims[dim].basin_fluids.insert(pos, t),
                None => w.dims[dim].basin_fluids.remove(&pos),
            };
        }
        Block::MechanicalCrafter => {
            let d = &mut w.dims[dim];
            match compound(INPUT) {
                Some(c) => {
                    let data = match c.get(&"Data".into()) {
                        Some(Tag::IntArray(v)) => v
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .map(|o| [o[0], o[1], o[2]])
                            .collect(),
                        _ => Vec::new(),
                    };
                    let controller =
                        matches!(c.get(&"Controller".into()), Some(Tag::Byte(b)) if *b != 0);
                    d.crafter_inputs
                        .insert(pos, crafter_input::Input { controller, data });
                }
                None => {
                    d.crafter_inputs.remove(&pos);
                }
            }
            if matches!(tag.get(&COVER.into()), Some(Tag::Byte(b)) if *b != 0) {
                d.crafter_covers.insert(pos);
            } else {
                d.crafter_covers.remove(&pos);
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

fn deployer_of(c: &Compound) -> Option<deployer::Deployer> {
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
            let Some(Tag::String(item)) = c.get(&"Item".into()) else {
                return None;
            };
            let count = (*v.get(1)?).clamp(0, 64) as u8;
            (count > 0).then(|| {
                (
                    (*v.first().unwrap_or(&1)).max(1) as u32,
                    deployer::Stack {
                        item: item.to_string_lossy(),
                        count,
                        damage: v.get(2).map_or(0, |d| (*d).max(0) as u32),
                        components: match c.get(&"Components".into()) {
                            Some(Tag::ByteArray(b)) => b.clone(),
                            _ => Vec::new(),
                        },
                    },
                )
            })
        })
        .collect()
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
            let item = match b.get(&"HeldItem".into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            };
            let n = (*v.get(6)?).clamp(0, 64) as u8;
            Some((
                [*v.first()?, *v.get(1)?, *v.get(2)?],
                deployer::Deployer {
                    state: deployer::State::from_index(*v.get(3)? as u8),
                    timer: *v.get(4)?,
                    reach: 0.0,
                    held: (!item.is_empty() && n > 0).then_some((item, n)),
                    // Saved before modes: using.
                    mode: deployer::Mode::from_index(v.get(7).copied().unwrap_or(0) as u8),
                    breaking: None,
                    locked: v.get(8).is_some_and(|l| *l != 0),
                    held_damage: v.get(9).map_or(0, |d| (*d).max(0) as u32),
                    held_components: match b.get(&"HeldComponents".into()) {
                        Some(Tag::ByteArray(c)) => c.clone(),
                        _ => Vec::new(),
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

/// The burner every path reads (the save loader, the carry path, the older column) from its
/// fuel type and `remaining`, a creative burner's heat in place of the burn time. The burn time
/// counts down from zero, so it is never negative.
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
