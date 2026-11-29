//! What the machines keep for a block that rides a moving structure (`Subsystem::carry_out`,
//! Create's block entity NBT in `StructureBlockInfo.nbt`): a blaze burner's fuel and burn time
//! or creative heat (`BlazeBurnerBlockEntity.write`), a basin's tanks, a saw's inventory, a
//! crafter's slot cover and its joined inputs (`ConnectedInput`, turned with the structure as
//! `MechanicalCrafterBlockEntity.transform` turns them), and its phase, countdown and the grid
//! it holds mid-craft (`Phase`, `CountDown`, `GroupedItems`: they ride and go back rather than
//! drop). The keys are this module's.

use super::persist::{CREATIVE_BURNER, heat_of};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::Block;
use create_engine::contraption::Transform;
use create_engine::world::Dimension;
use create_engine::{basin, burner, crafter, crafter_input, saw, tank};
use mod_api::{Compound, Tag};

const BURNER: &str = "Burner";
const BASIN: &str = "BasinTanks";
const SAW: &str = "SawItems";
const SAW_STATE: &str = "SawState";
const COVER: &str = "CrafterCovered";
const INPUT: &str = "CrafterInput";
const CRAFTING: &str = "CrafterPhase";
const GRID: &str = "CrafterGrid";

pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    let dim = lv.dim;
    with_world(|w| {
        let d = &mut w.dims[dim];
        match block {
            Block::BlazeBurner => {
                if let Some(b) = d.burners.remove(&pos) {
                    d.burning.retain(|p| *p != pos);
                    let v = match b.creative {
                        Some(h) => vec![CREATIVE_BURNER, h as i32],
                        None => vec![b.fuel.index(), b.remaining],
                    };
                    if b.saved() {
                        out.insert(BURNER.into(), Tag::IntArray(v));
                    }
                }
            }
            Block::Basin => {
                if let Some(t) = d.basin_fluids.remove(&pos) {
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
            }
            Block::MechanicalSaw => {
                if let Some(s) = d.saws.remove(&pos) {
                    let items = s
                        .slots
                        .iter()
                        .map(|(item, n)| {
                            Tag::Compound(Compound::from([
                                ("id".into(), Tag::String(item.as_str().into())),
                                ("count".into(), Tag::Int(i32::from(*n))),
                            ]))
                        })
                        .collect();
                    out.insert(SAW.into(), Tag::List(items));
                    out.insert(
                        SAW_STATE.into(),
                        Tag::IntArray(vec![
                            s.remaining.to_bits() as i32,
                            i32::from(s.applied),
                            s.index as i32,
                        ]),
                    );
                }
            }
            Block::MechanicalCrafter => {
                if d.crafter_covers.remove(&pos) {
                    out.insert(COVER.into(), Tag::Byte(1));
                }
                if let Some(i) = d.crafter_inputs.remove(&pos) {
                    let mut v = vec![i32::from(i.controller)];
                    v.extend(i.data.iter().flatten());
                    out.insert(INPUT.into(), Tag::IntArray(v));
                }
                // Taken before its block goes, so its grid rides rather than drops.
                if let Some(c) = d.crafters.remove(&pos) {
                    d.crafting.retain(|p| *p != pos);
                    if c.phase != crafter::Phase::Idle || c.count_down != 0 || !c.grid.is_empty() {
                        out.insert(
                            CRAFTING.into(),
                            Tag::IntArray(vec![c.phase as i32, c.count_down]),
                        );
                        let grid = c.grid.iter().map(|((x, y), item)| {
                            Tag::Compound(Compound::from([
                                ("x".into(), Tag::Int(*x)),
                                ("y".into(), Tag::Int(*y)),
                                ("id".into(), Tag::String(item.as_str().into())),
                            ]))
                        });
                        out.insert(GRID.into(), Tag::List(grid.collect()));
                    }
                }
            }
            _ => {}
        }
    });
}

/// The burner [`carry_out`] wrote as `[fuel, remaining]` (a creative burner's heat in place of
/// the burn time). The burn time counts down from zero.
fn burner_from([kind, value]: [i32; 2]) -> burner::Burner {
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

/// A saw's time left from its saved state's first number (a float's bits). It is negative only
/// as `-1`, waiting, but never NaN or infinite: that, like a missing one, is `0`.
fn saw_remaining(state: &[i32]) -> f32 {
    state
        .first()
        .map(|b| f32::from_bits(*b as u32))
        .filter(|r| r.is_finite())
        .unwrap_or(0.0)
}

/// A crafter's joined inputs as [`carry_out`] wrote them, turned with the structure: whether it
/// controls its group, then each crafter's offset as three ints. A record with ints left over,
/// or an offset the turn overflows, is no record.
fn crafter_input_from(v: &[i32], turn: Transform) -> Option<crafter_input::Input> {
    let (controller, rest) = v.split_first()?;
    let (offsets, trailing) = rest.as_chunks::<3>();
    if !trailing.is_empty() {
        return None;
    }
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
    let grid = match data.get(&GRID.into()) {
        Some(Tag::List(l)) => l
            .iter()
            .filter_map(|t| {
                let Tag::Compound(c) = t else { return None };
                let (Some(Tag::Int(x)), Some(Tag::Int(y)), Some(Tag::String(id))) =
                    (c.get(&"x".into()), c.get(&"y".into()), c.get(&"id".into()))
                else {
                    return None;
                };
                Some(((*x, *y), id.to_string_lossy()))
            })
            .collect(),
        _ => Vec::new(),
    };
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
            let b = burner_from(v);
            with_world(|w| w.read_burner(dim, pos, b));
        }
        Block::Basin => {
            let Some(v) = ints(BASIN).filter(|v| v.len() == 8) else {
                return;
            };
            let keys = crate::glue::fluids::fluid_keys(data, BASIN);
            let tank = |i: usize| {
                tank::Codes::fluid(&keys, v[2 * i]).map(|f| (f, v[2 * i + 1].clamp(0, 1000) as u32))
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
            let Some(Tag::List(items)) = data.get(&SAW.into()) else {
                return;
            };
            let slots = items
                .iter()
                .filter_map(|t| {
                    let Tag::Compound(c) = t else { return None };
                    let (Some(Tag::String(id)), Some(Tag::Int(n))) =
                        (c.get(&"id".into()), c.get(&"count".into()))
                    else {
                        return None;
                    };
                    Some((id.to_string_lossy(), (*n).clamp(1, 255) as u8))
                })
                .collect();
            let state = ints(SAW_STATE).unwrap_or_default();
            let s = saw::Saw {
                slots,
                remaining: saw_remaining(state),
                applied: state.get(1).is_some_and(|v| *v != 0),
                index: state.get(2).map_or(0, |v| (*v).max(0) as usize),
                ..saw::Saw::default()
            };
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
                }
                if let Some(c) = crafting {
                    land_crafter(d, pos, c);
                }
            });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quarter_turn() -> Transform {
        Transform::from_place(|[x, y, z]| [z, y, -x])
    }

    #[test]
    fn saw_remaining_rejects_non_finite_and_keeps_waiting() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(saw_remaining(&[bad.to_bits() as i32]), 0.0);
        }
        assert_eq!(saw_remaining(&[]), 0.0);
        assert_eq!(saw_remaining(&[(-1.0f32).to_bits() as i32]), -1.0);
        assert_eq!(saw_remaining(&[42.5f32.to_bits() as i32]), 42.5);
    }

    #[test]
    fn negative_burn_time_and_countdown_clamp_to_zero() {
        let b = burner_from([1, i32::MIN]);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Normal, 0));
        let b = burner_from([2, 3200]);
        assert_eq!((b.fuel, b.remaining), (burner::Fuel::Special, 3200));
        assert_eq!(burner_from([CREATIVE_BURNER, 4]).creative, Some(heat_of(4)));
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
}
