//! What the fluid blocks keep for a block that rides a moving structure
//! (`Subsystem::carry_out`, Create's block entity NBT): a spout's tank, an item drain's tank and
//! held stack (`SmartFluidTankBehaviour`, `HeldItem`, `ProcessingTicks`), a smart fluid pipe's
//! filter (`FilteringBehaviour`), a creative fluid tank's fluid and a hose pulley's hose and tank
//! (`Offset`, `Tank`). (A fluid tank's contents ride with its tank: `contraptions::actors`.)

use super::machines::stack_of;
use super::saved::{HOSE, held_to_tag, hose_of, hose_to_tag};
use crate::glue::items::filters;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, Host, ItemStack, Tag};
use create_engine::Block;
use create_engine::filter::Filter;
use create_engine::plumbing::SavedHose;
use create_engine::tank::{Codes, Fluid};

const SPOUT: &str = "SpoutTank";
const DRAIN: &str = "DrainTank";
const DRAIN_ITEM: &str = "DrainHeld";
const PIPE_FILTER: &str = "PipeFilter";
const CREATIVE: &str = "CreativeFluid";
/// Kept only for a creative tank whose windows are off.
const CREATIVE_WINDOW: &str = "CreativeWindow";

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

/// The fluid of a creative tank [`carry_out`] wrote.
pub(crate) fn creative_fluid(data: &Compound) -> Option<Fluid> {
    match data.get(&CREATIVE.into()) {
        Some(Tag::Int(f)) => Codes::fluid(&super::fluid_keys(data, CREATIVE), *f),
        _ => None,
    }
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
                    put_drain(&dr, out);
                }
            }
            Block::SmartFluidPipe => {
                let filter = d.plumbing.filters.remove(&pos);
                if let Some(f) = filter.and_then(|f| filters::filter_to_nbt(&*lv.host, &f)) {
                    out.insert(PIPE_FILTER.into(), f);
                }
            }
            Block::CreativeFluidTank => {
                if let Some(Some(f)) = d.plumbing.creative.get(&pos).copied() {
                    let code = put_fluid(out, CREATIVE, Some(f));
                    out.insert(CREATIVE.into(), Tag::Int(code));
                }
                if d.creative_tanks.get(pos).is_some_and(|(_, m)| !m.window) {
                    out.insert(CREATIVE_WINDOW.into(), Tag::Byte(0));
                }
            }
            Block::HosePulley => {
                if let Some(h) = d.plumbing.take_hose(pos) {
                    out.insert(HOSE.into(), Tag::Compound(hose_to_tag(h.saved())));
                }
            }
            _ => {}
        }
    });
}

/// [`carry_out`] of a block with the saved fields `own`.
pub(super) fn carry_saved(host: &dyn Host, block: Block, own: &Compound, out: &mut Compound) {
    use super::saved;
    let field = |key: &str| match own.get(&key.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    match block {
        Block::Spout => {
            if let Some(c) = field(saved::SPOUT) {
                put_tank(out, SPOUT, saved::fluid_tank_of(c));
            }
        }
        Block::ItemDrain => {
            if let Some(c) = field(saved::DRAIN) {
                put_drain(&saved::drain_of(c), out);
            }
        }
        Block::SmartFluidPipe => {
            if let Some(item) = field(saved::SMART_PIPE).and_then(|c| c.get(&"Item".into()))
                && filters::filter_from_nbt(host, item).is_some()
            {
                out.insert(PIPE_FILTER.into(), item.clone());
            }
        }
        Block::CreativeFluidTank => {
            let Some(c) = field(saved::CREATIVE) else {
                return;
            };
            if let Some(f) = saved::fluid_of(c) {
                let code = put_fluid(out, CREATIVE, Some(f));
                out.insert(CREATIVE.into(), Tag::Int(code));
            }
            if c.get(&"Window".into()) == Some(&Tag::Byte(0)) {
                out.insert(CREATIVE_WINDOW.into(), Tag::Byte(0));
            }
        }
        Block::HosePulley => {
            if let Some(c) = field(HOSE) {
                out.insert(HOSE.into(), Tag::Compound(hose_to_tag(hose_of(c))));
            }
        }
        _ => {}
    }
}

fn put_drain(dr: &create_engine::drain::Drain, out: &mut Compound) {
    put_tank(out, DRAIN, dr.fluid);
    if let Some(h) = &dr.held {
        let mut c = held_to_tag(h);
        c.insert("ProcessingTicks".into(), Tag::Int(dr.processing));
        out.insert(DRAIN_ITEM.into(), Tag::Compound(c));
    }
}

/// The held stack and `ProcessingTicks` [`carry_out`] wrote under `DRAIN_ITEM`, read as the
/// save loader reads a drain's (`saved::held_of`, `saved::processing_ticks`: one decoder, one
/// set of bounds).
fn held_of(c: &Compound) -> Option<(create_engine::drain::Held, i32)> {
    super::saved::held_of(c).map(|h| (h, super::saved::processing_ticks(c)))
}

/// The smart pipe's filter [`carry_out`] wrote, or as an older version did: its item's name and
/// the fluid it was then known to hold.
fn pipe_filter_of(lv: &ServerLevel<'_>, data: &Compound) -> Option<Filter> {
    match data.get(&PIPE_FILTER.into())? {
        Tag::List(v) => match v.first()? {
            Tag::String(item) => filters::filter_named(&*lv.host, &item.to_string_lossy()),
            _ => None,
        },
        saved => filters::filter_from_nbt(&*lv.host, saved),
    }
}

/// What lay on a drain that could not go back, and a smart pipe's filter item, dropped as a
/// broken one's (Create loses them there).
pub(super) fn carry_drops(lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
    let lay = match data.get(&DRAIN_ITEM.into()) {
        Some(Tag::Compound(c)) => held_of(c),
        _ => None,
    };
    let lay = lay.and_then(|(h, _)| stack_of(&*lv.host, &h.item, u32::from(h.count)));
    let filter = pipe_filter_of(lv, data)
        .filter(Filter::is_filter_item)
        .and_then(|f| filters::filter_stack(&*lv.host, &f));
    lay.into_iter().chain(filter).collect()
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
            let Some(filter) = pipe_filter_of(lv, data) else {
                return;
            };
            with_world(|w| {
                let p = &mut w.dims[dim].plumbing;
                p.filters.insert(pos, filter);
                p.filter_changes.push(pos);
            });
        }
        Block::CreativeFluidTank => {
            if let fluid @ Some(_) = creative_fluid(data) {
                with_world(|w| w.read_creative_tank(dim, pos, fluid, None));
            }
            if data.contains_key(&CREATIVE_WINDOW.into()) {
                with_world(|w| w.read_creative_window(dim, pos, false));
            }
        }
        Block::HosePulley => {
            if let Some(Tag::Compound(c)) = data.get(&HOSE.into()) {
                let hose = SavedHose {
                    landed: true,
                    ..hose_of(c)
                };
                with_world(|w| w.read_hose(dim, pos, hose));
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

    /// Create's hose pulley and a block acting as one, taken by a structure, saved with it and
    /// put back, the world told of the landed block after or before.
    #[test]
    fn a_hose_pulley_rides_with_its_hose_and_fluid() {
        use crate::glue::contraptions::actors;
        use crate::glue::states;
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        use create_engine::tank::Tank;
        isolated_assembly(
            "glue::fluids::carried::tests::a_hose_pulley_rides_with_its_hose_and_fluid",
            || {
                const NAMES: [&str; 2] = [
                    "create:hose_pulley[facing=north]",
                    "mymod:pulley[facing=north]",
                ];
                const KEY: [i32; 3] = [1, 70, 1];
                let props: states::tests::Props =
                    &[("facing", &["north", "south", "west", "east"])];
                let extra: Vec<_> = ["create:hose_pulley", "mymod:pulley"]
                    .into_iter()
                    .flat_map(|name| states::tests::every_state(name, props, &[]))
                    .collect();
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    states::add_alias(r, "mymod:pulley", Block::HosePulley).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let tank = Tank {
                        fluid: Some(Fluid::Lava),
                        amount: 1600,
                    };
                    let hose = |pos| {
                        with_world(|w| {
                            let h = w.dims[0].plumbing.hoses.get(&pos)?;
                            Some((h.offset, h.tank))
                        })
                        .flatten()
                    };
                    for name in NAMES {
                        for told_first in [false, true] {
                            let (from, to) = ([4, 64, 4], [9, 64, 4]);
                            let [air, pulley] = [AIR, name].map(|n| states::id_or_none(s.state(n)));
                            s.place(from, name);
                            with_world(|w| {
                                w.apply_block_change(0, from, air, pulley, false);
                                w.read_hose(0, from, SavedHose::new(2.25, tank));
                            });
                            assert_eq!(hose(from), Some((2.25, tank)), "{name}");

                            actors::carry_storage(&mut s.level(), KEY, from, &[([0; 3], 0)]);
                            s.place(from, AIR);
                            with_world(|w| w.apply_block_change(0, from, pulley, air, false));
                            assert_eq!(hose(from), None, "{name}");
                            let saved = actors::storage_to_nbt(&s.level(), KEY);
                            actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());

                            s.place(to, name);
                            let tell =
                                || with_world(|w| w.apply_block_change(0, to, air, pulley, false));
                            if told_first {
                                tell();
                            }
                            let at = |o: [i32; 3]| [to[0] + o[0], to[1] + o[1], to[2] + o[2]];
                            actors::release_storage(&mut s.level(), KEY, at, |_| true);
                            if !told_first {
                                tell();
                            }
                            assert_eq!(hose(to), Some((2.25, tank)), "{name} {told_first}");
                            let landed =
                                with_world(|w| w.dims[0].plumbing.hoses[&to].saved()).unwrap();
                            assert!(landed.landed, "{name} {told_first}");
                            assert!(hose_of(&hose_to_tag(landed)).landed, "saved");
                            s.place(to, AIR);
                            with_world(|w| w.apply_block_change(0, to, pulley, air, false));
                        }

                        // One that refuses to leave keeps working where it stands.
                        let (at, air) = ([4, 64, 4], states::id_or_none(s.state(AIR)));
                        let pulley = states::id_or_none(s.state(name));
                        s.place(at, name);
                        with_world(|w| {
                            w.apply_block_change(0, at, air, pulley, false);
                            w.read_hose(0, at, SavedHose::new(2.25, tank));
                        });
                        let (parts, _) =
                            actors::carry_storage(&mut s.level(), KEY, at, &[([0; 3], 0)]);
                        assert_eq!(hose(at), None, "{name}");
                        let refused = std::collections::HashSet::from([at]);
                        actors::return_refused_cargo(
                            &mut s.level(),
                            KEY,
                            at,
                            &[],
                            &parts,
                            &refused,
                        );
                        assert_eq!(hose(at), Some((2.25, tank)), "{name} refused");
                        s.place(at, AIR);
                        with_world(|w| w.apply_block_change(0, at, pulley, air, false));
                    }
                });
            },
        );
    }

    /// `FluidTankBlockEntity.write`'s `Window` and the fluid ride with a creative tank, whichever
    /// comes first where it lands: the notice of its blocks or what they held.
    #[test]
    fn a_creative_tank_rides_with_its_windows_and_fluid() {
        use crate::glue::contraptions::actors;
        use crate::glue::states;
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::fluids::carried::tests::a_creative_tank_rides_with_its_windows_and_fluid",
            || {
                const TANK: &str = "create:creative_fluid_tank[bottom=true,shape=window,top=true]";
                const KEY: [i32; 3] = [1, 70, 1];
                const SQUARE: [[i32; 3]; 4] = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
                let (mut s, world) = TestServer::with_create(&[(TANK, 0)], &[]);
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let [air, tank] = [AIR, TANK].map(|n| states::id_or_none(s.state(n)));
                    let formed = |p: [i32; 3]| {
                        with_world(|w| {
                            w.tick_fluid_entities(0, |_| None);
                            let (c, m) = w.creative_tank(0, p)?;
                            Some((c, m.width, m.window, m.tank.fluid))
                        })
                        .flatten()
                    };
                    for window in [false, true] {
                        for told_first in [false, true] {
                            let from = SQUARE.map(|o| [4 + o[0], 64, 4 + o[2]]);
                            let to = |o: [i32; 3]| [9 + o[0], 64 + o[1], 4 + o[2]];
                            for p in from {
                                s.place(p, TANK);
                                with_world(|w| w.apply_block_change(0, p, air, tank, false));
                            }
                            formed(from[0]);
                            with_world(|w| {
                                w.read_creative_tank(0, from[0], Some(Fluid::Lava), None);
                                w.read_creative_window(0, from[0], window);
                            });
                            let was = (from[0], 2, window, Some(Fluid::Lava));
                            assert_eq!(formed(from[3]), Some(was));

                            let blocks = SQUARE.map(|o| (o, 0));
                            actors::carry_storage(&mut s.level(), KEY, from[0], &blocks);
                            for p in from {
                                s.place(p, AIR);
                                with_world(|w| w.apply_block_change(0, p, tank, air, false));
                            }
                            let saved = actors::storage_to_nbt(&s.level(), KEY);
                            actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
                            let shown = actors::shown_entities(&s.level(), KEY);
                            for o in SQUARE {
                                let of = shown[&o].get(&"CreateVault".into());
                                let told = Tag::IntArray(from[0].to_vec());
                                assert_eq!(of, Some(&told), "clients join it by its controller");
                            }

                            for o in SQUARE {
                                s.place(to(o), TANK);
                            }
                            let tell = || {
                                for o in SQUARE {
                                    with_world(|w| {
                                        w.apply_block_change(0, to(o), air, tank, false);
                                    });
                                }
                            };
                            if told_first {
                                tell();
                            }
                            actors::release_storage(&mut s.level(), KEY, to, |_| true);
                            if !told_first {
                                tell();
                            }
                            let lands = (to(SQUARE[0]), 2, window, Some(Fluid::Lava));
                            assert_eq!(formed(to(SQUARE[3])), Some(lands), "{told_first}");
                            for o in SQUARE {
                                s.place(to(o), AIR);
                                with_world(|w| w.apply_block_change(0, to(o), tank, air, false));
                            }
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_carried_hose_is_read_within_its_bounds() {
        use create_engine::hose::MOST;
        for (offset, want) in [
            (f32::NAN, 0.0),
            (-2.0, 0.0),
            (f32::INFINITY, 0.0),
            (2.5, 2.5),
        ] {
            for (amount, held) in [(-1, 0), (700, 700), (1999, 1999), (i32::MAX, MOST)] {
                let c = Compound::from([
                    ("Offset".into(), Tag::Float(offset.to_bits())),
                    ("Amount".into(), Tag::Int(amount)),
                    ("FluidName".into(), Tag::String("minecraft:water".into())),
                ]);
                let h = hose_of(&c);
                assert_eq!(
                    (h.offset, h.tank.fluid, h.tank.amount),
                    (want, Some(Fluid::Water), held)
                );
            }
        }
    }
}
