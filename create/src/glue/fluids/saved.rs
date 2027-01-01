//! What the fluid blocks keep in their block entities: tanks and their boilers, smart pipes'
//! filters, hose pulleys, creative tanks, spouts, drains and every pipe's connections. An older
//! version kept them with the column (`tank_entities`, `boilers`, `create_fluids`,
//! `create_machines`, `Connections`), read once by the subsystems' `chunk_load`.

use super::connections;
use crate::glue::config;
use crate::glue::entity_data::Entities;
use crate::glue::items::filters;
use crate::glue::logistics::names;
use crate::glue::server::ServerLevel;
use crate::glue::unit_f32;
use crate::glue::world::with_world;
use crate::platform::{Compound, Host, Tag};
use create_engine::Block;
use create_engine::filter::Filter;
use create_engine::journal::Store;
use create_engine::plumbing::SavedHose;
use create_engine::tank::{Fluid, MAX_HEIGHT, MAX_WIDTH, Multi, Tank};

const TANK: &str = "FluidTank";
const BOILER: &str = "BoilerState";
pub(super) const SMART_PIPE: &str = "SmartPipe";
pub(super) const HOSE: &str = "HosePulley";
/// In a hose's data: its exact length is one a structure landed it with.
const HOSE_LANDED: &str = "Landed";
pub(super) const CREATIVE: &str = "CreativeTank";
pub(super) const SPOUT: &str = "SpoutTank";
pub(super) const DRAIN: &str = "DrainTank";
const CONNECTIONS: [&str; 2] = ["Connections", "ConnectionFluids"];

/// `ItemDrainBlockEntity.write`'s `ProcessingTicks` from the live drain at `pos`.
pub(super) fn live_fields(dim: usize, pos: [i32; 3], block: Block, fields: &mut Compound) {
    if block != Block::ItemDrain {
        return;
    }
    if let Some(ticks) =
        with_world(|w| w.dims[dim].drains.get(&pos).map(|d| d.processing)).flatten()
    {
        super::super::entity_data::patch(fields, DRAIN, "ProcessingTicks", Tag::Int(ticks));
    }
}

/// What a spout and a drain are processing, how far each flow and a drain's stack are, and the
/// water a boiler was given lately.
pub(super) fn steady(fields: &mut Compound) {
    use crate::glue::entity_data::strip;
    strip(fields, &[SPOUT, "ProcessingTicks"]);
    strip(fields, &[DRAIN, "ProcessingTicks"]);
    strip(fields, &[DRAIN, "HeldItem", "BeltPosition"]);
    strip(fields, &[BOILER, "Supply"]);
    strip(fields, &[CONNECTIONS[0], "*", "Flow", "Progress"]);
}

pub(super) fn saved_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::FluidTank => &[TANK, BOILER],
        Block::CreativeFluidTank => &[TANK, CREATIVE, BOILER],
        Block::Spout => &[SPOUT],
        Block::ItemDrain => &[DRAIN],
        Block::SmartFluidPipe => &[SMART_PIPE, CONNECTIONS[0], CONNECTIONS[1]],
        Block::HosePulley => &[HOSE, CONNECTIONS[0], CONNECTIONS[1]],
        b if create_engine::world::is_fluid_block(b) => &CONNECTIONS,
        _ => &[],
    }
}

fn put_fluid(c: &mut Compound, fluid: Option<Fluid>) {
    if let Some(f) = fluid {
        c.insert("FluidName".into(), names::saved_fluid(&f.key()));
    }
}

pub(super) fn fluid_of(c: &Compound) -> Option<Fluid> {
    Fluid::of_key(&names::read_fluid(c.get(&"FluidName".into()))?)
}

fn int(c: &Compound, k: &str) -> i32 {
    match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

fn float(c: &Compound, k: &str) -> f32 {
    match c.get(&k.into()) {
        Some(Tag::Float(v)) => crate::glue::finite_f32(f32::from_bits(*v)),
        _ => 0.0,
    }
}

fn flag(c: &Compound, k: &str) -> bool {
    matches!(c.get(&k.into()), Some(Tag::Byte(b)) if *b != 0)
}

fn byte(b: bool) -> Tag {
    Tag::Byte(i8::from(b))
}

fn multi_to_tag(m: &Multi) -> Compound {
    let mut c = Compound::from([
        ("Amount".into(), Tag::Int(m.tank.amount as i32)),
        ("Size".into(), Tag::Int(i32::from(m.width))),
        ("Height".into(), Tag::Int(i32::from(m.height))),
        ("Window".into(), byte(m.window)),
    ]);
    put_fluid(&mut c, m.tank.fluid);
    c
}

/// The tank the block with the saved fields `own` leads.
pub(in crate::glue) fn led_tank(own: &Compound) -> Option<Multi> {
    let Some(Tag::Compound(tank)) = own.get(&TANK.into()) else {
        return None;
    };
    match tank.get(&"Contents".into()) {
        Some(Tag::Compound(c)) => Some(multi_of(c)),
        _ => None,
    }
}

fn multi_of(c: &Compound) -> Multi {
    Multi {
        tank: Tank {
            fluid: fluid_of(c),
            amount: tank_amount(int(c, "Amount")),
        },
        width: int(c, "Size").clamp(1, MAX_WIDTH) as u8,
        height: int(c, "Height").clamp(1, MAX_HEIGHT) as u8,
        window: flag(c, "Window"),
    }
}

fn fluid_tank(fluid: Option<(Fluid, u32)>, processing: Option<i32>) -> Compound {
    let mut c = Compound::from([("Amount".into(), Tag::Int(fluid.map_or(0, |f| f.1 as i32)))]);
    put_fluid(&mut c, fluid.map(|f| f.0));
    if let Some(ticks) = processing {
        c.insert("ProcessingTicks".into(), Tag::Int(ticks));
    }
    c
}

/// A tank's saved amount: never negative.
pub(super) fn tank_amount(v: i32) -> u32 {
    v.max(0) as u32
}

pub(super) fn fluid_tank_of(c: &Compound) -> Option<(Fluid, u32)> {
    fluid_of(c).map(|f| (f, tank_amount(int(c, "Amount"))))
}

/// The most a drain's held stack can count: the item stack count's upper bound
/// (`ItemStack.CODEC`'s `1..=99`), which `TransportedItemStack.read` reads it through
/// (`ItemStack.parseOptional`). The engine keeps the count in a `u8`.
pub(super) const MAX_HELD_COUNT: i32 = 99;

/// `TransportedItemStack.read` for a drain's `HeldItem` (the one decoder, shared by the save
/// loader and a carried drain): none without an item; `Count` is `1..=`[`MAX_HELD_COUNT`] and
/// `BeltPosition` runs 0 to 1 (0 when not a finite number).
pub(super) fn held_of(h: &Compound) -> Option<create_engine::drain::Held> {
    let item = names::read(h.get(&"Item".into()))?;
    let position = unit_f32(float(h, "BeltPosition"));
    Some(create_engine::drain::Held {
        item,
        count: int(h, "Count").clamp(1, MAX_HELD_COUNT) as u8,
        position,
        prev: position,
        from: create_engine::kinetics::Dir::from_index(int(h, "From").clamp(0, 5))?,
    })
}

/// What [`held_of`] reads.
pub(super) fn held_to_tag(h: &create_engine::drain::Held) -> Compound {
    Compound::from([
        ("Item".into(), names::saved(&h.item)),
        ("Count".into(), Tag::Int(i32::from(h.count))),
        ("BeltPosition".into(), Tag::Float(h.position.to_bits())),
        ("From".into(), Tag::Int(h.from.index())),
    ])
}

/// A drain's `ProcessingTicks` in `c`: they count down from zero, so never negative.
pub(super) fn processing_ticks(c: &Compound) -> i32 {
    int(c, "ProcessingTicks").max(0)
}

/// `HosePulleyBlockEntity.write`: its hose's `Offset` and its tank.
pub(super) fn hose_to_tag(hose: SavedHose) -> Compound {
    let tank = hose.tank;
    let mut c = fluid_tank(tank.fluid.map(|f| (f, tank.amount)), None);
    c.insert("Offset".into(), Tag::Float(hose.offset.to_bits()));
    if hose.landed {
        c.insert(HOSE_LANDED.into(), byte(true));
    }
    c
}

/// What [`hose_to_tag`] wrote, the tank within the most it holds and the hose never above its pulley.
pub(super) fn hose_of(c: &Compound) -> SavedHose {
    let tank = Tank {
        fluid: fluid_of(c),
        amount: int(c, "Amount").clamp(0, create_engine::hose::MOST as i32) as u32,
    };
    SavedHose {
        offset: float(c, "Offset").max(0.0),
        tank,
        landed: c.contains_key(&HOSE_LANDED.into()),
    }
}

/// What `SpoutBlockEntity.write` saved: its fluid and `ProcessingTicks` (`int` returns `0` when
/// the key is absent; present values below `-1` clamp to `-1`, idle).
fn spout_of(c: &Compound) -> create_engine::spout::Spout {
    create_engine::spout::Spout {
        fluid: fluid_tank_of(c),
        processing: int(c, "ProcessingTicks").max(-1),
        custom_process: None,
    }
}

/// What `ItemDrainBlockEntity.write` saved: its fluid, `ProcessingTicks` and `HeldItem`.
pub(super) fn drain_of(c: &Compound) -> create_engine::drain::Drain {
    let held = match c.get(&"HeldItem".into()) {
        Some(Tag::Compound(h)) => held_of(h),
        _ => None,
    };
    create_engine::drain::Drain {
        held,
        processing: processing_ticks(c),
        fluid: fluid_tank_of(c),
        pouring: None,
    }
}

/// `FluidTankBlockEntity.write` (with its `BoilerData`), `SmartFluidPipeBlockEntity`'s filter,
/// `HosePulleyBlockEntity.write`, `CreativeFluidTankBlockEntity`'s fluid,
/// `SpoutBlockEntity.write`, `ItemDrainBlockEntity.write` and `FluidTransportBehaviour.write` of
/// column `chunk`'s block entities.
pub(super) fn save(lv: &ServerLevel<'_>, chunk: [i32; 2], out: &mut Entities) {
    let dim = lv.dim;
    let (cx, cz) = (chunk[0], chunk[1]);
    let here = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
    with_world(|w| {
        for (p, saved) in w.column_tanks(dim, cx, cz) {
            let part = saved.part;
            let mut c = Compound::from([
                ("Controller".into(), Tag::IntArray(part.controller.to_vec())),
                ("Window".into(), byte(part.window)),
                ("Uninitialized".into(), byte(part.update_connectivity)),
            ]);
            if let Some(m) = saved.multi {
                c.insert("Contents".into(), Tag::Compound(multi_to_tag(&m)));
            }
            out.entry(p)
                .or_default()
                .insert(TANK.into(), Tag::Compound(c));
        }
        for (p, b) in w.column_boilers(dim, cx, cz) {
            let c = Compound::from([
                ("Supply".into(), Tag::Float(b.water_supply.to_bits())),
                ("ActiveHeat".into(), Tag::Int(b.active_heat)),
                ("PassiveHeat".into(), byte(b.passive_heat)),
                ("Engines".into(), Tag::Int(b.attached_engines)),
                ("Whistles".into(), Tag::Int(b.attached_whistles)),
                ("Update".into(), byte(b.needs_heat_level_update)),
            ]);
            out.entry(p)
                .or_default()
                .insert(BOILER.into(), Tag::Compound(c));
        }
        let plumbing = &w.dims[dim].plumbing;
        for (p, f) in plumbing.filters.iter().filter(|(p, _)| here(p)) {
            let Some(item) = filters::filter_to_nbt(&*lv.host, f) else {
                continue;
            };
            let c = Compound::from([("Item".into(), item)]);
            out.entry(*p)
                .or_default()
                .insert(SMART_PIPE.into(), Tag::Compound(c));
        }
        let hoses = plumbing.hoses.iter().map(|(p, h)| {
            let held = h.tank.fluid.map(|f| (f, h.tank.amount));
            let held = w.committed_fluid(dim, Store::Hose, *p, held);
            let tank = Tank {
                fluid: held.map(|h| h.0),
                amount: held.map_or(0, |h| h.1),
            };
            (p, SavedHose { tank, ..h.saved() })
        });
        let staged = plumbing.hose_saved.iter().map(|(p, s)| (p, *s));
        for (p, hose) in hoses.chain(staged).filter(|(p, _)| here(p)) {
            out.entry(*p)
                .or_default()
                .insert(HOSE.into(), Tag::Compound(hose_to_tag(hose)));
        }
        let creative = plumbing.creative.iter().chain(&plumbing.creative_saved);
        for (p, f) in creative.filter(|(p, _)| here(p)) {
            let mut c = Compound::new();
            put_fluid(&mut c, *f);
            out.entry(*p)
                .or_default()
                .insert(CREATIVE.into(), Tag::Compound(c));
        }
        for (p, m) in w.column_creative_tanks(dim, cx, cz) {
            let entry = out.entry(p).or_default();
            let Tag::Compound(c) = entry
                .entry(CREATIVE.into())
                .or_insert_with(|| Tag::Compound(Compound::new()))
            else {
                continue;
            };
            c.extend([
                ("Size".into(), Tag::Int(i32::from(m.width))),
                ("Height".into(), Tag::Int(i32::from(m.height))),
                ("Window".into(), byte(m.window)),
            ]);
        }
        let d = &w.dims[dim];
        for (p, s) in d.spouts.iter().filter(|(p, _)| here(p)) {
            let held = w.committed_fluid(dim, Store::Spout, *p, s.fluid);
            let c = fluid_tank(held, Some(s.processing));
            out.entry(*p)
                .or_default()
                .insert(SPOUT.into(), Tag::Compound(c));
        }
        for (p, dr) in d.drains.iter().filter(|(p, _)| here(p)) {
            let held = w.committed_fluid(dim, Store::Drain, *p, dr.fluid);
            let mut c = fluid_tank(held, Some(dr.processing));
            if let Some(h) = w.committed_drained(dim, *p, dr.held.as_ref()) {
                c.insert("HeldItem".into(), Tag::Compound(held_to_tag(h)));
            }
            out.entry(*p)
                .or_default()
                .insert(DRAIN.into(), Tag::Compound(c));
        }
        for (p, b) in d.fluid_transport.pipes.iter().filter(|(p, _)| here(p)) {
            out.entry(*p)
                .or_default()
                .extend(connections::encode(b, super::saved_keys));
        }
    });
}

/// A smart pipe's saved filter as a print gives it.
pub(crate) fn printed_pipe(saved: &Compound) -> Compound {
    let item = saved.get(&"Item".into()).cloned();
    Compound::from_iter(item.map(|item| ("Item".into(), item)))
}

/// What a print keeps of a tank's block with its contents: no more than one block holds, as it
/// stands alone until its neighbours are there, whatever tank the file says it leads or belongs to.
pub(crate) fn alone(saved: &mut Compound) {
    saved.retain(|key, _| *key == "Window".into() || *key == "Contents".into());
    if let Some(Tag::Compound(contents)) = saved.get_mut(&"Contents".into()) {
        contents.retain(|key, _| *key != "Size".into() && *key != "Height".into());
        if let Some(Tag::Int(amount)) = contents.get_mut(&"Amount".into()) {
            let a_block = create_engine::tank::block_capacity(&config::rules());
            *amount = (*amount).min(i32::try_from(a_block).unwrap_or(i32::MAX));
        }
    }
}

/// What a print keeps of a tank's block (`FluidTankBlockEntity.writeSafe`): its windows, and the
/// size of the tank it leads.
pub(crate) fn printed_tank(saved: &Compound) -> Compound {
    // A wrench turns the windows of the tank, which its leading block's contents say.
    let tank = match saved.get(&"Contents".into()) {
        Some(Tag::Compound(contents)) => contents,
        _ => saved,
    };
    let size = |k: &'static str| {
        let own = tank.contains_key(&k.into());
        own.then(|| (k, Tag::Int(int(tank, k))))
    };
    let window = Some(("Window", byte(flag(tank, "Window"))));
    let all = [window, size("Size"), size("Height")].into_iter().flatten();
    all.map(|(k, v)| (k.into(), v)).collect()
}

/// [`tank_window`] of what a creative tank's block saved, which tells only a tank bigger than a
/// block or without windows.
pub(crate) fn creative_window(saved: &Compound) -> (bool, Option<[i32; 2]>) {
    let (window, size) = tank_window(saved);
    (window || !saved.contains_key(&"Window".into()), size)
}

/// The windows of a printed tank's block and the size of the tank it leads, for
/// [`create_engine::printed::tank_windows`].
pub(crate) fn tank_window(printed: &Compound) -> (bool, Option<[i32; 2]>) {
    let led = printed.contains_key(&"Size".into());
    let size = led.then(|| [int(printed, "Size"), int(printed, "Height")]);
    (flag(printed, "Window"), size)
}

/// A smart pipe's filter as [`save`] wrote it, or as an older version did (its item's name).
fn pipe_filter_of(host: &dyn Host, c: &Compound) -> Option<Filter> {
    match c.get(&"Item".into())? {
        Tag::String(item) => filters::filter_named(host, &item.to_string_lossy()),
        item => filters::filter_from_nbt(host, item),
    }
}

/// The `read` of a drain's fields in `tag`.
pub(super) fn read_drain(dim: usize, pos: [i32; 3], tag: &Compound) {
    if let Some(Tag::Compound(c)) = tag.get(&DRAIN.into()) {
        with_world(|w| w.dims[dim].drains.insert(pos, drain_of(c)));
    }
}

/// Drops the filter of a smart pipe gone from `pos` before its data `tag` was read.
pub(super) fn drop_pipe_filter(lv: &mut ServerLevel<'_>, pos: [i32; 3], tag: &Compound) {
    if let Some(Tag::Compound(c)) = tag.get(&SMART_PIPE.into()) {
        let filter = pipe_filter_of(&*lv.host, c);
        filters::drop_filter(lv.dim, pos, filter);
    }
}

/// The `read`s of the fields [`save`] writes.
pub(super) fn load(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
    let dim = lv.dim;
    let compound = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    let transport = connections::decode(tag);
    let filter = compound(SMART_PIPE).and_then(|c| pipe_filter_of(&*lv.host, c));
    read_drain(dim, pos, tag);
    with_world(|w| {
        if let Some(c) = compound(TANK) {
            let part = create_engine::tank::Part {
                controller: match c.get(&"Controller".into()) {
                    Some(Tag::IntArray(v)) if v.len() == 3 => [v[0], v[1], v[2]],
                    _ => pos,
                },
                window: flag(c, "Window"),
                update_connectivity: flag(c, "Uninitialized"),
            };
            let multi = match c.get(&"Contents".into()) {
                Some(Tag::Compound(m)) => Some(multi_of(m)),
                _ => None,
            };
            let saved = create_engine::tank::SavedTank { part, multi };
            w.read_tank(dim, pos, saved);
        }
        if let Some(c) = compound(BOILER) {
            let b = create_engine::steam::SavedBoiler {
                water_supply: float(c, "Supply"),
                active_heat: int(c, "ActiveHeat"),
                passive_heat: flag(c, "PassiveHeat"),
                attached_engines: int(c, "Engines"),
                attached_whistles: int(c, "Whistles"),
                needs_heat_level_update: flag(c, "Update"),
            };
            w.read_boiler(dim, pos, b);
        }
        if block == Block::CreativeFluidTank
            && let Some(c) = compound(CREATIVE)
        {
            let multi = c.contains_key(&"Size".into()).then(|| Multi {
                tank: Tank::default(),
                ..multi_of(c)
            });
            w.read_creative_tank(dim, pos, fluid_of(c), multi);
            if c.contains_key(&"Window".into()) {
                w.read_creative_window(dim, pos, flag(c, "Window"));
            }
        }
        let p = &mut w.dims[dim].plumbing;
        if let Some(f) = filter {
            p.filters.insert(pos, f);
            p.filter_changes.push(pos);
        }
        if let Some(c) = compound(HOSE) {
            w.read_hose(dim, pos, hose_of(c));
        }
        let d = &mut w.dims[dim];
        if let Some(c) = compound(SPOUT) {
            d.spouts.insert(pos, spout_of(c));
        }
        if let Some(b) = transport {
            d.fluid_transport.pipes.insert(pos, b);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::tank::Codes;

    /// A wrench changes the contents' `Window` alone, which the leading block's own then isn't.
    #[test]
    fn a_print_takes_a_tanks_windows_from_its_contents() {
        let of = |window| Compound::from([("Window".into(), byte(window))]);
        let mut contents = of(false);
        contents.insert("Size".into(), Tag::Int(2));
        contents.insert("Height".into(), Tag::Int(3));
        contents.insert("Amount".into(), Tag::Int(9000));
        let mut saved = of(true);
        saved.insert("Contents".into(), Tag::Compound(contents));
        let printed = printed_tank(&saved);
        assert_eq!(tank_window(&printed), (false, Some([2, 3])));
        assert_eq!(printed.len(), 3);
        assert_eq!(printed_tank(&printed), printed);
        assert_eq!(tank_window(&printed_tank(&of(false))), (false, None));
    }

    fn drain_with(position: Tag, ticks: i32) -> Compound {
        Compound::from([
            ("ProcessingTicks".into(), Tag::Int(ticks)),
            (
                "HeldItem".into(),
                Tag::Compound(Compound::from([
                    ("Item".into(), Tag::String("create:cogwheel".into())),
                    ("Count".into(), Tag::Int(1)),
                    ("BeltPosition".into(), position),
                    ("From".into(), Tag::Int(2)),
                ])),
            ),
        ])
    }

    fn position(c: &Compound) -> f32 {
        let held = drain_of(c).held.unwrap();
        assert_eq!(held.position, held.prev);
        held.position
    }

    #[test]
    fn drain_belt_position_is_finite_and_within_the_belt() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(position(&drain_with(Tag::Float(bad.to_bits()), 0)), 0.0);
        }
        let at = |p: f32| position(&drain_with(Tag::Float(p.to_bits()), 0));
        assert_eq!(at(-3.5), 0.0);
        assert_eq!(at(7.0), 1.0);
        assert_eq!(at(0.25), 0.25);
        assert_eq!(at(1.0), 1.0);
        // Not a float at all: as before, 0.
        assert_eq!(position(&drain_with(Tag::Int(5), 0)), 0.0);
    }

    #[test]
    fn drain_held_count_is_bounded_by_the_item_stack_count() {
        let count = |n: i32| {
            let mut c = drain_with(Tag::Float(0), 0);
            let Some(Tag::Compound(h)) = c.get_mut(&"HeldItem".into()) else {
                unreachable!()
            };
            h.insert("Count".into(), Tag::Int(n));
            drain_of(&c).held.unwrap().count
        };
        assert_eq!(count(i32::MIN), 1);
        assert_eq!(count(0), 1);
        assert_eq!(count(64), 64);
        assert_eq!(count(99), 99);
        assert_eq!(count(100), 99);
        assert_eq!(count(i32::MAX), 99);
    }

    #[test]
    fn drain_held_from_out_of_range_reads_as_the_nearest_face() {
        use create_engine::kinetics::Dir;
        let from = |n: i32| {
            let mut c = drain_with(Tag::Float(0), 0);
            let Some(Tag::Compound(h)) = c.get_mut(&"HeldItem".into()) else {
                unreachable!()
            };
            h.insert("From".into(), Tag::Int(n));
            drain_of(&c).held.unwrap().from
        };
        assert_eq!(from(i32::MIN), Dir::Down);
        assert_eq!(from(-1), Dir::Down);
        assert_eq!(from(3), Dir::South);
        assert_eq!(from(6), Dir::East);
    }

    #[test]
    fn a_long_item_on_a_drain_is_saved_whole() {
        use crate::glue::logistics::names::testing::{book, written};
        let held = create_engine::drain::Held {
            item: book(),
            ..drain_of(&drain_with(Tag::Float(0), 0)).held.unwrap()
        };
        assert_eq!(held_of(&written(&held_to_tag(&held))), Some(held));
    }

    /// In a machine's own tank, and beside the numbers of tanks, basins and pipes.
    #[test]
    fn a_long_potion_fluid_is_saved_whole_and_sent_short() {
        use crate::glue::logistics::names;
        let potion = Fluid::of_key(&names::testing::potion()).unwrap();
        let mut c = Compound::new();
        put_fluid(&mut c, Some(potion));
        assert_eq!(fluid_of(&names::testing::written(&c)), Some(potion));

        let mut codes = Codes::default();
        let code = codes.code(Some(potion));
        let mut c = Compound::new();
        crate::glue::fluids::put_fluid_keys(&mut c, "Tank", codes.clone());
        let keys = crate::glue::fluids::fluid_keys(&names::testing::written(&c), "Tank");
        assert_eq!(Codes::fluid(&keys, code), Some(potion));

        let shown = Compound::from([("Tank".into(), crate::glue::fluids::shown_keys(&codes))]);
        let bytes = Tag::Compound(shown).to_network_bytes().unwrap();
        assert!(bytes.len() <= names::SHOWN_MAX + 100, "{}", bytes.len());
    }

    /// Another mod's fluid is the same one after a save, whatever holds it and however much data it
    /// has.
    #[test]
    fn another_mods_fluid_is_saved_whole_wherever_it_is() {
        use crate::glue::contraptions::actors::{held_tanks, saved_test_tank};
        use crate::glue::logistics::names::testing::{goos, written};
        use create_engine::fluids::transport::{FluidTransportBehaviour, Source};
        use create_engine::kinetics::Dir;
        use create_engine::open_end::OpenEnd;
        let fluids: Vec<Fluid> = goos().iter().map(|k| Fluid::of_key(k).unwrap()).collect();
        let mut codes = Codes::default();
        let numbers: Vec<i32> = fluids.iter().map(|f| codes.code(Some(*f))).collect();
        for (i, fluid) in fluids.iter().copied().enumerate() {
            let held = Some((fluid, 250));
            let c = written(&fluid_tank(held, None));
            assert_eq!(fluid_tank_of(&c), held, "a machine's tank, {i}");

            let multi = Multi {
                tank: Tank {
                    fluid: Some(fluid),
                    amount: 250,
                },
                ..multi_of(&Compound::new())
            };
            let c = written(&multi_to_tag(&multi));
            assert_eq!(multi_of(&c), multi, "a tank, {i}");
            let c = written(&Compound::from([("held".into(), saved_test_tank(multi))]));
            assert_eq!(
                held_tanks(c.get(&"held".into())),
                [multi],
                "a moving tank, {i}"
            );

            let mut pipe = FluidTransportBehaviour::new(Dir::West.bit());
            let west = pipe.connection(Dir::West).unwrap();
            west.add_pressure(false, 16.);
            west.set_source(Source::open(OpenEnd {
                tank: Some((fluid, 984)),
                pulling: true,
            }));
            west.manage_flows(None, Some(fluid));
            let c = written(&connections::encode(&pipe, super::super::saved_keys));
            let read = connections::decode(&c).unwrap();
            assert_eq!(read.write(), pipe.write(), "a pipe, {i}");
        }
        let mut c = Compound::new();
        crate::glue::fluids::put_fluid_keys(&mut c, "Tank", codes);
        let keys = crate::glue::fluids::fluid_keys(&written(&c), "Tank");
        let read: Vec<Fluid> = numbers
            .iter()
            .map(|n| Codes::fluid(&keys, *n).expect("a fluid"))
            .collect();
        assert_eq!(read, fluids, "side by side");
    }

    #[test]
    fn drain_held_item_needs_an_item() {
        let mut c = drain_with(Tag::Float(0), 0);
        let Some(Tag::Compound(h)) = c.get_mut(&"HeldItem".into()) else {
            unreachable!()
        };
        h.insert("Item".into(), Tag::String("".into()));
        assert!(drain_of(&c).held.is_none());
        let Some(Tag::Compound(h)) = c.get_mut(&"HeldItem".into()) else {
            unreachable!()
        };
        h.remove(&"Item".into());
        assert!(drain_of(&c).held.is_none());
    }

    #[test]
    fn spout_processing_ticks_and_amount_are_never_negative() {
        let spout = |ticks: i32, amount: i32| {
            spout_of(&Compound::from([
                ("FluidName".into(), Tag::String(Fluid::ALL[0].id().into())),
                ("Amount".into(), Tag::Int(amount)),
                ("ProcessingTicks".into(), Tag::Int(ticks)),
            ]))
        };
        assert_eq!(spout(i32::MIN, 1).processing, -1);
        assert_eq!(spout(-1, 1).processing, -1, "idle stays the sentinel");
        assert_eq!(spout(20, 1).processing, 20);
        assert_eq!(spout(0, i32::MIN).fluid.map(|f| f.1), Some(0));
        assert_eq!(spout(0, 250).fluid.map(|f| f.1), Some(250));
    }

    #[test]
    fn saved_floats_that_are_no_number_read_as_zero() {
        let supply = |v: f32| {
            float(
                &Compound::from([("Supply".into(), Tag::Float(v.to_bits()))]),
                "Supply",
            )
        };
        assert_eq!(supply(f32::NAN), 0.0);
        assert_eq!(supply(f32::INFINITY), 0.0);
        assert_eq!(supply(f32::NEG_INFINITY), 0.0);
        assert_eq!(supply(12.5), 12.5);
    }

    #[test]
    fn drain_processing_ticks_are_never_negative() {
        let ticks = |t: i32| drain_of(&drain_with(Tag::Float(0.5f32.to_bits()), t)).processing;
        assert_eq!(ticks(i32::MIN), 0);
        assert_eq!(ticks(-1), 0);
        assert_eq!(ticks(0), 0);
        assert_eq!(ticks(17), 17);
        assert_eq!(ticks(i32::MAX), i32::MAX);
    }
}
