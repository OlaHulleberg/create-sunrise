//! What the machines keep for a block that rides a moving structure (`Subsystem::carry_out`,
//! Create's block entity NBT in `StructureBlockInfo.nbt`): a blaze burner's fuel and burn time
//! or creative heat (`BlazeBurnerBlockEntity.write`), a basin's tanks, a saw's inventory, a
//! crafter's slot cover and its joined inputs (`ConnectedInput`, turned with the structure as
//! `MechanicalCrafterBlockEntity.transform` turns them), and its phase, countdown and the grid
//! it holds mid-craft (`Phase`, `CountDown`, `GroupedItems`, each cell's whole stack: they ride
//! and go back rather than drop), and the cycle a mixer or a press is in. The keys are this
//! module's.

use super::persist::{self, CREATIVE_BURNER, basin_amount, burner_from, slot_count};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{BlockState, Compound, ItemStack, Tag};
use create_engine::Block;
use create_engine::contraption::Transform;
use create_engine::processing::Stack;
use create_engine::world::Dimension;
use create_engine::{basin, crafter, crafter_input, tank};

const BURNER: &str = "Burner";
const BASIN: &str = "BasinTanks";
const SAW: &str = "SawItems";
const SAW_STATE: &str = "SawState";
const COVER: &str = "CrafterCovered";
const INPUT: &str = "CrafterInput";
const CRAFTING: &str = "CrafterPhase";
const GRID: &str = "CrafterGrid";
const MIXER: &str = "MixerCycle";
const PRESS: &str = "PressCycle";

pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    let dim = lv.dim;
    with_world(|w| {
        let d = &mut w.dims[dim];
        match block {
            Block::BlazeBurner => {
                if let Some(b) = d.burners.remove(&pos) {
                    d.burning.retain(|p| *p != pos);
                    put_burner(&b, out);
                }
            }
            Block::Basin => {
                if let Some(t) = d.basin_fluids.remove(&pos) {
                    put_basin(&t, out);
                }
            }
            Block::MechanicalSaw => {
                if let Some(s) = d.saws.remove(&pos) {
                    let saved = super::saw::saved(dim, pos, &s);
                    out.insert(SAW.into(), Tag::Compound(saved.into_iter().collect()));
                }
            }
            Block::MechanicalCrafter => {
                if d.crafter_covers.remove(&pos) {
                    out.insert(COVER.into(), Tag::Byte(1));
                }
                d.regroup_crafters(pos);
                if let Some(i) = d.crafter_inputs.remove(&pos) {
                    put_input(&i, out);
                }
                // Taken before its block goes, so its grid rides rather than drops.
                if let Some(c) = d.crafters.remove(&pos) {
                    d.crafting.retain(|p| *p != pos);
                    d.crafter_removed.push(pos);
                    put_crafting(&c, out);
                }
            }
            Block::MechanicalMixer => {
                if let Some(m) = d.mixers.get(&pos).filter(|m| m.running) {
                    let mut c = Compound::new();
                    super::persist::write_mixer(m, &mut c);
                    out.insert(MIXER.into(), Tag::Compound(c));
                }
            }
            Block::MechanicalPress => {
                if let Some(p) = d.presses.get(&pos).filter(|p| p.running) {
                    let mut c = Compound::new();
                    super::persist::write_press(p, &mut c);
                    out.insert(PRESS.into(), Tag::Compound(c));
                }
            }
            _ => {}
        }
    });
}

/// [`carry_out`] of a block of `state` with the saved fields `own`.
pub(super) fn carry_saved(state: BlockState, block: Block, own: &Compound, out: &mut Compound) {
    let pick = |keys: &[&str]| -> Compound {
        let one = |k: &&str| Some(((*k).into(), own.get(&(*k).into())?.clone()));
        keys.iter().filter_map(one).collect()
    };
    match block {
        Block::BlazeBurner => {
            let info = crate::glue::states::id(state)
                .and_then(|id| with_world(|w| w.table.get(id).map(|(_, info)| *info)).flatten());
            put_burner(&persist::read_burner(own, info.and_then(|i| i.heat)), out);
        }
        Block::Basin => {
            if let Some(t) = persist::saved_basin(own) {
                put_basin(&t, out);
            }
        }
        Block::MechanicalSaw => {
            let saw = pick(&[super::saw::INVENTORY, super::saw::RECIPE_INDEX]);
            if !saw.is_empty() {
                out.insert(SAW.into(), Tag::Compound(saw));
            }
        }
        Block::MechanicalCrafter => {
            if matches!(own.get(&persist::COVER.into()), Some(Tag::Byte(b)) if *b != 0) {
                out.insert(COVER.into(), Tag::Byte(1));
            }
            if let Some(Tag::Compound(c)) = own.get(&persist::INPUT.into()) {
                put_input(&persist::crafter_input(c), out);
            }
            if let Some(c) = persist::read_crafter(own) {
                put_crafting(&c, out);
            }
        }
        Block::MechanicalMixer => {
            let m = persist::read_mixer(own);
            if m.running {
                let mut c = Compound::new();
                persist::write_mixer(&m, &mut c);
                out.insert(MIXER.into(), Tag::Compound(c));
            }
        }
        Block::MechanicalPress => {
            let p = persist::read_press(own);
            if p.running {
                let mut c = Compound::new();
                persist::write_press(&p, &mut c);
                out.insert(PRESS.into(), Tag::Compound(c));
            }
        }
        _ => {}
    }
}

fn put_burner(b: &create_engine::burner::Burner, out: &mut Compound) {
    let v = match b.creative {
        Some(h) => vec![CREATIVE_BURNER, h as i32],
        None => vec![b.fuel.index(), b.remaining],
    };
    if b.saved() {
        out.insert(BURNER.into(), Tag::IntArray(v));
    }
}

fn put_basin(t: &basin::Tanks, out: &mut Compound) {
    let mut codes = tank::Codes::default();
    let v = t
        .input
        .iter()
        .chain(&t.output)
        .flat_map(|f| [codes.code(f.map(|f| f.0)), f.map_or(0, |f| f.1 as i32)])
        .collect();
    out.insert(BASIN.into(), Tag::IntArray(v));
    crate::glue::fluids::put_fluid_keys(out, BASIN, codes);
}

fn put_input(i: &crafter_input::Input, out: &mut Compound) {
    let mut v = vec![i32::from(i.controller)];
    v.extend(i.data.iter().flatten());
    out.insert(INPUT.into(), Tag::IntArray(v));
}

fn put_crafting(c: &crafter::Crafter, out: &mut Compound) {
    if c.phase != crafter::Phase::Idle || c.count_down != 0 || !c.grid.is_empty() {
        let phase = vec![c.phase as i32, c.count_down];
        out.insert(CRAFTING.into(), Tag::IntArray(phase));
        out.insert(GRID.into(), super::grid_stacks::grid_tag(&c.grid));
    }
}

/// A riding crafter's joined inputs, as a client is told them.
pub(in crate::glue) fn crafter_input_shown(carried: &Compound) -> Option<crafter_input::Input> {
    match carried.get(&INPUT.into()) {
        Some(Tag::IntArray(v)) => crafter_input_from(v.as_slice(), Transform::NONE),
        _ => None,
    }
}

/// A crafter's joined inputs as [`carry_out`] wrote them, turned with the structure: whether it
/// controls its group, then each crafter's offset as three ints. A record with ints left over,
/// or an offset the turn overflows, is no record.
fn crafter_input_from(v: &[i32], turn: Transform) -> Option<crafter_input::Input> {
    let (controller, rest) = v.split_first()?;
    let offsets = crate::glue::records::<3, _>(rest)?;
    Some(crafter_input::Input {
        controller: *controller != 0,
        data: offsets
            .iter()
            .map(|o| turn.checked_vec(*o))
            .collect::<Option<_>>()?,
    })
}

/// A crafter's phase and countdown (`v`) with the grid it held (`data`), as [`carry_out`] wrote
/// them. The countdown counts down from zero.
fn crafter_from(v: &[i32], data: &Compound) -> Option<crafter::Crafter> {
    use crafter::Phase as P;
    let phase = [
        P::Idle,
        P::Accepting,
        P::Assembling,
        P::Exporting,
        P::Waiting,
        P::Crafting,
        P::Inserting,
    ]
    .get(usize::try_from(*v.first()?).ok()?)
    .copied()?;
    // Each cell's whole stack; a grid saved before stacks were kept, one plain item each.
    let grid = super::grid_stacks::grid_from_tag(data.get(&GRID.into()));
    Some(crafter::Crafter {
        phase,
        count_down: v.get(1).copied().unwrap_or(0).max(0),
        grid,
        ..crafter::Crafter::default()
    })
}

/// A crafter back in its dimension. At work again where it went back (`tick` runs on from its
/// phase), once: a position already working is not listed twice.
fn land_crafter(d: &mut Dimension, pos: [i32; 3], c: crafter::Crafter) {
    if c.phase != crafter::Phase::Idle && !d.crafting.contains(&pos) {
        d.crafting.push(pos);
    }
    d.crafters.insert(pos, c);
    d.crafter_checks.push(pos);
}

/// A saw's stacks as a version before they were kept whole wrote them.
fn plain_stacks(items: &[Tag]) -> Vec<Stack> {
    let stack = |t: &Tag| {
        let Tag::Compound(c) = t else { return None };
        let (Some(Tag::String(id)), Some(Tag::Int(n))) =
            (c.get(&"id".into()), c.get(&"count".into()))
        else {
            return None;
        };
        Some(Stack::new(id.to_string_lossy(), slot_count(*n)))
    };
    items.iter().filter_map(stack).collect()
}

/// What lay in a saw, and a crafter's grid and slot cover, that could not go back, dropped as a
/// broken one's (`SawBlockEntity.destroy`, `MechanicalCrafterBlock.onRemove`); Create loses them
/// there.
pub(super) fn carry_drops(lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
    let host = &*lv.host;
    let sawn = match data.get(&SAW.into()) {
        Some(Tag::Compound(saved)) => super::saw::stacks_of(saved),
        Some(Tag::List(items)) => plain_stacks(items),
        _ => Vec::new(),
    };
    let sawn = sawn.iter().filter_map(|s| super::saw::game_stack(host, s));
    let grid = super::grid_stacks::grid_from_tag(data.get(&GRID.into()));
    let grid = grid
        .iter()
        .filter_map(|(_, cell)| super::grid_stacks::stack_of(host, cell));
    let cover = data
        .contains_key(&COVER.into())
        .then(|| super::stacks::stack(host, "create:crafter_slot_cover", 1))
        .flatten();
    sawn.chain(cover).chain(grid).collect()
}

pub(super) fn carry_in(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    data: &Compound,
    turn: Transform,
) {
    let dim = lv.dim;
    let ints = |k: &str| match data.get(&k.into()) {
        Some(Tag::IntArray(v)) => Some(v.as_slice()),
        _ => None,
    };
    match block {
        Block::BlazeBurner => {
            let Some(&v) = ints(BURNER).and_then(|v| <&[i32; 2]>::try_from(v).ok()) else {
                return;
            };
            let b = burner_from(v[0], v[1]);
            with_world(|w| w.read_burner(dim, pos, b));
        }
        Block::Basin => {
            let Some(v) = ints(BASIN).filter(|v| v.len() == 8) else {
                return;
            };
            let keys = crate::glue::fluids::fluid_keys(data, BASIN);
            let tank = |i: usize| {
                tank::Codes::fluid(&keys, v[2 * i]).map(|f| (f, basin_amount(v[2 * i + 1])))
            };
            let t = basin::Tanks {
                input: [tank(0), tank(1)],
                output: [tank(2), tank(3)],
            };
            with_world(|w| {
                let d = &mut w.dims[dim];
                d.basin_fluids.insert(pos, t);
                d.basin_changes.push(pos);
            });
        }
        Block::MechanicalSaw => {
            let slots = match data.get(&SAW.into()) {
                Some(Tag::Compound(saved)) => return super::saw::load_saw(dim, pos, saved),
                Some(Tag::List(items)) => plain_stacks(items),
                _ => return,
            };
            // `[remaining's bits, applied, index]`, converted once here; `saw_from` bounds them.
            let state = ints(SAW_STATE).unwrap_or_default();
            let s = super::saw::saw_from(
                slots,
                state
                    .first()
                    .map_or(0.0, |b| crate::glue::f32_from_int_bits(*b)),
                state.get(1).is_some_and(|v| *v != 0),
                state.get(2).copied().unwrap_or(0),
            );
            with_world(|w| w.dims[dim].saws.insert(pos, s));
        }
        Block::MechanicalCrafter => {
            let covered = data.contains_key(&COVER.into());
            let input = ints(INPUT).and_then(|v| crafter_input_from(v, turn));
            let crafting = ints(CRAFTING).and_then(|v| crafter_from(v, data));
            with_world(|w| {
                let d = &mut w.dims[dim];
                if covered {
                    d.crafter_covers.insert(pos);
                }
                if let Some(i) = input {
                    d.crafter_inputs.insert(pos, i);
                    d.crafter_regroup.push(pos);
                }
                if let Some(c) = crafting {
                    land_crafter(d, pos, c);
                }
            });
        }
        // One still in its cycle goes on with it, or its head would stay down.
        Block::MechanicalMixer => {
            if let Some(Tag::Compound(c)) = data.get(&MIXER.into()) {
                super::persist::load_entity(dim, pos, block, c);
            }
        }
        // It presses what it held still, which passed an idle one unpressed.
        Block::MechanicalPress => {
            if let Some(Tag::Compound(c)) = data.get(&PRESS.into()) {
                super::persist::load_entity(dim, pos, block, c);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::burner;

    fn quarter_turn() -> Transform {
        Transform::from_place(|[x, y, z]| [z, y, -x])
    }

    #[test]
    fn negative_burn_time_and_countdown_clamp_to_zero() {
        use super::super::persist::heat_of;
        let b = burner_from(1, i32::MIN);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Normal, 0));
        let b = burner_from(2, 3200);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Special, 3200));
        assert_eq!(burner_from(CREATIVE_BURNER, 4).creative, Some(heat_of(4)));
        for bad in [-1, i32::MIN] {
            let c = crafter_from(&[1, bad], &Compound::new()).unwrap();
            assert_eq!((c.phase, c.count_down), (crafter::Phase::Accepting, 0));
        }
        assert_eq!(
            crafter_from(&[5, 77], &Compound::new()).unwrap().count_down,
            77
        );
        assert!(crafter_from(&[7], &Compound::new()).is_none());
    }

    #[test]
    fn crafter_input_with_trailing_ints_is_rejected() {
        let whole = [1, 0, 0, 0, 1, 0, 0];
        let i = crafter_input_from(&whole, Transform::NONE).unwrap();
        assert_eq!((i.controller, i.data), (true, vec![[0, 0, 0], [1, 0, 0]]));
        assert!(crafter_input_from(&[1, 0, 0, 0, 1], Transform::NONE).is_none());
        assert!(crafter_input_from(&[0, 0, 0, 0, 1, 2], Transform::NONE).is_none());
        assert!(crafter_input_from(&[], Transform::NONE).is_none());
        let alone = crafter_input_from(&[0], Transform::NONE).unwrap();
        assert_eq!((alone.controller, alone.data), (false, vec![]));
    }

    #[test]
    fn crafter_input_turns_offsets_and_survives_i32_min() {
        let i = crafter_input_from(&[1, 1, 0, 0], quarter_turn()).unwrap();
        assert_eq!(i.data, vec![[0, 0, -1]]);
        assert!(crafter_input_from(&[1, i32::MIN, 0, 0], quarter_turn()).is_none());
        assert!(crafter_input_from(&[1, 0, 0, i32::MIN, 0, 0, 0], quarter_turn()).is_some());
    }

    #[test]
    fn landing_a_working_crafter_twice_lists_it_once() {
        let mut d = Dimension::default();
        let pos = [3, 4, 5];
        let working = || crafter::Crafter {
            phase: crafter::Phase::Crafting,
            ..crafter::Crafter::default()
        };
        land_crafter(&mut d, pos, working());
        land_crafter(&mut d, pos, working());
        assert_eq!(d.crafting, vec![pos]);
        assert!(d.crafters.contains_key(&pos));
        let idle = [9, 9, 9];
        land_crafter(&mut d, idle, crafter::Crafter::default());
        assert_eq!(d.crafting, vec![pos]);
        assert!(d.crafters.contains_key(&idle));
    }

    #[test]
    fn a_carried_grid_keeps_each_stack_and_an_old_one_reads_as_plain_items() {
        let rest = Compound::from([
            ("id".into(), Tag::String("minecraft:diamond_sword".into())),
            (
                "components".into(),
                Tag::Compound(Compound::from([(
                    "minecraft:custom_name".into(),
                    Tag::String("Tank".into()),
                )])),
            ),
        ]);
        let named = crafter::Stack {
            id: "minecraft:diamond_sword".into(),
            count: 1,
            data: Some(Tag::Compound(rest).to_network_bytes().unwrap()),
        };
        let grid = vec![
            ((0, 0), named.clone()),
            ((1, 0), crafter::Stack::plain("minecraft:stick", 1)),
        ];
        let data = Compound::from([(GRID.into(), super::super::grid_stacks::grid_tag(&grid))]);
        let c = crafter_from(&[2, 5], &data).unwrap();
        assert_eq!(c.grid, grid);
        // Saved before stacks were kept: x, y and an id each.
        let old = Compound::from([(
            GRID.into(),
            Tag::List(vec![Tag::Compound(Compound::from([
                ("x".into(), Tag::Int(0)),
                ("y".into(), Tag::Int(1)),
                ("id".into(), Tag::String("minecraft:stick".into())),
            ]))]),
        )]);
        let c = crafter_from(&[2, 5], &old).unwrap();
        assert_eq!(
            c.grid,
            vec![((0, 1), crafter::Stack::plain("minecraft:stick", 1))]
        );
    }
}
