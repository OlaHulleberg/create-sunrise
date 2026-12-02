//! What the fluid blocks keep for a block that rides a moving structure
//! (`Subsystem::carry_out`, Create's block entity NBT): a spout's tank, an item drain's tank and
//! held stack (`SmartFluidTankBehaviour`, `HeldItem`, `ProcessingTicks`), a smart fluid pipe's
//! filter (`FilteringBehaviour`) and a creative fluid tank's fluid. (A fluid tank's contents
//! ride with its tank: `contraptions::actors`.)

use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, Tag};
use create_engine::Block;
use create_engine::fluids::SmartFilter;
use create_engine::tank::{Codes, Fluid};

const SPOUT: &str = "SpoutTank";
const DRAIN: &str = "DrainTank";
const DRAIN_ITEM: &str = "DrainHeld";
const PIPE_FILTER: &str = "PipeFilter";
const CREATIVE: &str = "CreativeFluid";

/// A tank's fluid and amount under `key` (a potion's key beside it: `super::put_fluid_keys`).
fn put_tank(out: &mut Compound, key: &str, f: Option<(Fluid, u32)>) {
    let mut codes = Codes::default();
    let fluid = codes.code(f.map(|f| f.0));
    let n = f.map_or(0, |f| f.1 as i32);
    out.insert(key.into(), Tag::IntArray(vec![fluid, n]));
    super::put_fluid_keys(out, key, codes);
}

fn tank_of(data: &Compound, key: &str) -> Option<Option<(Fluid, u32)>> {
    match data.get(&key.into()) {
        Some(Tag::IntArray(v)) if v.len() == 2 => {
            let keys = super::fluid_keys(data, key);
            Some(Codes::fluid(&keys, v[0]).map(|f| (f, super::saved::tank_amount(v[1]))))
        }
        _ => None,
    }
}

/// A fluid under `key` as an int (a potion's key beside it).
fn put_fluid(out: &mut Compound, key: &str, f: Option<Fluid>) -> i32 {
    let mut codes = Codes::default();
    let code = codes.code(f);
    super::put_fluid_keys(out, key, codes);
    code
}

pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    let dim = lv.dim;
    with_world(|w| {
        let d = &mut w.dims[dim];
        match block {
            Block::Spout => {
                if let Some(s) = d.spouts.remove(&pos) {
                    put_tank(out, SPOUT, s.fluid);
                }
            }
            Block::ItemDrain => {
                if let Some(dr) = d.drains.remove(&pos) {
                    put_tank(out, DRAIN, dr.fluid);
                    if let Some(h) = dr.held {
                        out.insert(
                            DRAIN_ITEM.into(),
                            Tag::Compound(Compound::from([
                                ("Item".into(), Tag::String(h.item.as_str().into())),
                                ("Count".into(), Tag::Int(i32::from(h.count))),
                                ("BeltPosition".into(), Tag::Float(h.position.to_bits())),
                                ("From".into(), Tag::Int(h.from.index())),
                                ("ProcessingTicks".into(), Tag::Int(dr.processing)),
                            ])),
                        );
                    }
                }
            }
            Block::SmartFluidPipe => {
                if let Some(f) = d.plumbing.filters.remove(&pos) {
                    let fluid = put_fluid(out, PIPE_FILTER, f.fluid);
                    out.insert(
                        PIPE_FILTER.into(),
                        Tag::List(vec![Tag::String(f.item.as_str().into()), Tag::Int(fluid)]),
                    );
                }
            }
            Block::CreativeFluidTank => {
                if let Some(Some(f)) = d.plumbing.creative.get(&pos).copied() {
                    let code = put_fluid(out, CREATIVE, Some(f));
                    out.insert(CREATIVE.into(), Tag::Int(code));
                }
            }
            _ => {}
        }
    });
}

/// The held stack and `ProcessingTicks` [`carry_out`] wrote under `DRAIN_ITEM`, read as the
/// save loader reads a drain's (`saved::held_of`, `saved::processing_ticks`: one decoder, one
/// set of bounds).
fn held_of(c: &Compound) -> Option<(create_engine::drain::Held, i32)> {
    super::saved::held_of(c).map(|h| (h, super::saved::processing_ticks(c)))
}

pub(super) fn carry_in(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, data: &Compound) {
    let dim = lv.dim;
    match block {
        Block::Spout => {
            if let Some(fluid) = tank_of(data, SPOUT) {
                with_world(|w| w.dims[dim].spouts.entry(pos).or_default().fluid = fluid);
            }
        }
        Block::ItemDrain => {
            let Some(fluid) = tank_of(data, DRAIN) else {
                return;
            };
            let held = match data.get(&DRAIN_ITEM.into()) {
                Some(Tag::Compound(c)) => held_of(c),
                _ => None,
            };
            with_world(|w| {
                let dr = w.dims[dim].drains.entry(pos).or_default();
                dr.fluid = fluid;
                if let Some((h, processing)) = held {
                    dr.held = Some(h);
                    dr.processing = processing;
                }
            });
        }
        Block::SmartFluidPipe => {
            let Some(Tag::List(v)) = data.get(&PIPE_FILTER.into()) else {
                return;
            };
            let (Some(Tag::String(item)), Some(Tag::Int(f))) = (v.first(), v.get(1)) else {
                return;
            };
            let filter = SmartFilter {
                item: item.to_string_lossy(),
                fluid: Codes::fluid(&super::fluid_keys(data, PIPE_FILTER), *f),
            };
            with_world(|w| {
                let p = &mut w.dims[dim].plumbing;
                p.filters.insert(pos, filter);
                p.filter_changes.push(pos);
            });
        }
        Block::CreativeFluidTank => {
            if let Some(Tag::Int(f)) = data.get(&CREATIVE.into()) {
                let fluid = Codes::fluid(&super::fluid_keys(data, CREATIVE), *f);
                with_world(|w| w.read_creative_tank(dim, pos, fluid, None));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain_item(position: Tag, ticks: i32) -> Compound {
        Compound::from([
            ("Item".into(), Tag::String("minecraft:water_bucket".into())),
            ("Count".into(), Tag::Int(1)),
            ("BeltPosition".into(), position),
            ("From".into(), Tag::Int(2)),
            ("ProcessingTicks".into(), Tag::Int(ticks)),
        ])
    }

    #[test]
    fn valid_held_stack_reads_back_unchanged() {
        let (held, ticks) = held_of(&drain_item(Tag::Float(0.5f32.to_bits()), 17)).unwrap();
        assert_eq!((held.position, held.prev, ticks), (0.5, 0.5, 17));
        assert_eq!(
            (held.item.as_str(), held.count),
            ("minecraft:water_bucket", 1)
        );
    }

    #[test]
    fn non_finite_belt_position_is_not_stored() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let (held, _) = held_of(&drain_item(Tag::Float(bad.to_bits()), 0)).unwrap();
            assert_eq!((held.position, held.prev), (0.0, 0.0));
        }
        let (held, _) = held_of(&drain_item(Tag::Float(9.0f32.to_bits()), 0)).unwrap();
        assert_eq!(held.position, 1.0);
    }

    #[test]
    fn negative_processing_ticks_clamp_to_zero() {
        for bad in [-1, i32::MIN] {
            let (_, ticks) = held_of(&drain_item(Tag::Float(0), bad)).unwrap();
            assert_eq!(ticks, 0);
        }
    }

    /// A drain carried and the same drain saved read back with the same bounds.
    #[test]
    fn carried_and_saved_drains_agree_on_every_bound() {
        let positions = [f32::NAN, f32::INFINITY, -3.5, 0.25, 1.0, 7.0];
        for count in [i32::MIN, 0, 1, 64, 99, 100, 255, i32::MAX] {
            for position in positions {
                for ticks in [i32::MIN, -1, 0, 17, i32::MAX] {
                    let mut carried = drain_item(Tag::Float(position.to_bits()), ticks);
                    carried.insert("Count".into(), Tag::Int(count));
                    let mut held = carried.clone();
                    held.remove(&"ProcessingTicks".into());
                    let saved = Compound::from([
                        ("ProcessingTicks".into(), Tag::Int(ticks)),
                        ("HeldItem".into(), Tag::Compound(held)),
                    ]);
                    let drain = super::super::saved::drain_of(&saved);
                    let (h, t) = held_of(&carried).unwrap();
                    assert_eq!(drain.held, Some(h));
                    assert_eq!(drain.processing, t);
                }
            }
        }
    }
}
