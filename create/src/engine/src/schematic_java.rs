//! What Java Create saves for a printed block (each block entity's `write`), under the keys the
//! port saves the same settings by. A file can hold anything: what isn't as Create writes it is
//! left out, and a key of the port's own is kept as it is.

use crate::Block;
use crate::schematic::Nbt;
use std::collections::BTreeMap;

/// Adds to `data`, a block entity's in a schematic, the port's keys for Java's settings of
/// `block`. A copycat's `Material` is read with the port's own
/// ([`PaletteState::saved`](crate::schematic::PaletteState::saved)).
pub fn adopt(block: Block, data: &mut Nbt) {
    let (key, value) = match block {
        Block::ItemHatch => ("HatchFilter", compound(data, FILTER)),
        Block::CreativeCrate => ("Supply", compound(data, FILTER)),
        Block::SmartFluidPipe => {
            let pipe = compound(data, FILTER).map(|f| Nbt::compound([("Item", f)]));
            ("SmartPipe", pipe)
        }
        Block::BrassTunnel => {
            let mode = scroll(data).map(|mode| Nbt::compound([("SelectionMode", mode)]));
            ("BrassTunnel", mode)
        }
        // `DeployerBlockEntity.writeSafe`'s `Mode`, where the port keeps it.
        Block::Deployer => {
            let mode = data.get("Mode").and_then(Nbt::text);
            let values = mode.map(|m| vec![0, 0, 0, 0, i32::from(m == "PUNCH"), 0, 0]);
            let state = values.map(|v| Nbt::compound([("Values", Nbt::IntArray(v))]));
            ("DeployerState", state)
        }
        Block::FactoryGauge => ("GaugePanels", panels(data)),
        Block::StockpileSwitch => return whole_amounts(data),
        Block::Track => return curves(data),
        // `PlacardBlockEntity.write`, `CopycatBlockEntity.write`.
        Block::Placard => ("PlacardItem", compound(data, "Item")),
        Block::CopycatPanel | Block::CopycatStep => ("CopycatItem", compound(data, "Item")),
        // `ScrollValueBehaviour.write`, under which Create also keeps these options.
        Block::LinearChassis | Block::SecondaryLinearChassis | Block::RadialChassis => {
            ("ChassisRange", scroll(data))
        }
        Block::MechanicalPiston
        | Block::StickyMechanicalPiston
        | Block::WindmillBearing
        | Block::MechanicalBearing
        | Block::ClockworkBearing
        | Block::RopePulley
        | Block::CartAssembler => ("ScrollOption", scroll(data)),
        Block::CreativeFluidTank => ("CreativeTank", creative_tank(data)),
        Block::Clipboard => ("ClipboardItem", clipboard(data)),
        // `SteamEngineBlockEntity.movementDirection`.
        Block::SteamEngine => ("ScrollOption", scroll(data)),
        Block::MechanicalArm => ("ArmState", arm(data)),
        Block::WeightedEjector => ("EjectorState", ejector(data)),
        Block::StockLink => ("StockLink", linked(data, &[])),
        Block::StockTicker => ("StockTicker", linked(data, &[])),
        Block::RedstoneRequester => {
            let partial = i32::from(flag(data, "AllowPartial"));
            let state = ("State", Nbt::IntArray(vec![0, 0, partial]));
            let own = |key| Some((key, data.get(key)?.clone()));
            let request = [own("EncodedAddress"), own("EncodedRequest"), Some(state)];
            ("Requester", linked(data, &request))
        }
        Block::ChainConveyor => ("ChainConveyor", chains(data)),
        Block::FluidTank => ("FluidTank", window(data)),
        Block::DisplayLink => ("DisplayLink", display(data)),
        Block::MechanicalCrafter => return crafter(data),
        Block::LecternController => return frequencies(data),
        Block::Shaft
        | Block::Cogwheel
        | Block::LargeCogwheel
        | Block::FluidPipe
        | Block::GlassFluidPipe => ("BracketState", bracket(data)),
        _ => return,
    };
    if let (Nbt::Compound(c), Some(value)) = (data, value) {
        c.entry(key.to_owned()).or_insert(value);
    }
}

const FILTER: &str = "Filter";

/// `TrackBlockEntity.writeTurns`: each `BezierConnection` as the port writes one.
fn curves(data: &mut Nbt) {
    let Nbt::Compound(c) = data else { return };
    if let Some(Nbt::List(list)) = c.get_mut("Connections") {
        for entry in list {
            if entry.get("Positions").is_some()
                && entry.get("ends").is_none()
                && let Some(read) = curve(entry)
            {
                *entry = read;
            }
        }
    }
}

/// `BezierConnection.write`. A track between two slopes is drawn tilted, with its curves' ends
/// there (`Smoothing`); they are put back as a print does (`restoreToOriginalCurve`: the ends'
/// height with [`Saved::transformed`](crate::track_curves::Saved::transformed)).
fn curve(entry: &Nbt) -> Option<Nbt> {
    let pair = |key: &str| match entry.get(key)? {
        Nbt::List(l) => <&[Nbt; 2]>::try_from(l.as_slice()).ok(),
        _ => None,
    };
    let mut ends = Vec::new();
    for tag in pair("Positions")? {
        // Create before 1.20.5 wrote the place itself.
        ends.extend(place(tag.get("Pos").unwrap_or(tag))?);
    }
    let tilted = entry.get("Smoothing").is_some();
    let mut numbers = Vec::new();
    for key in ["Starts", "Axes", "Normals"] {
        for tag in pair(key)? {
            let Nbt::List(v) = tag.get("V")? else {
                return None;
            };
            let v: Vec<f64> = (v.iter())
                .filter_map(|v| match v {
                    Nbt::Double(bits) => Some(f64::from_bits(*bits)),
                    _ => None,
                })
                .collect();
            let mut v: [f64; 3] = v.try_into().ok()?;
            if tilted && key == "Axes" {
                v = crate::bezier::normalize([v[0], 0.0, v[2]]);
            }
            numbers.extend(v.map(|v| Nbt::Double(v.to_bits())));
        }
    }
    let is = |key: &str| matches!(entry.get(key), Some(Nbt::Byte(v)) if *v != 0);
    let mut out = vec![("ends", Nbt::IntArray(ends)), ("curve", Nbt::List(numbers))];
    out.extend(entry.get("Material").map(|m| ("Material", m.clone())));
    if is("Girder") {
        out.push(("Girder", Nbt::Byte(1)));
    }
    if !is("Primary") {
        out.push(("Primary", Nbt::Byte(0)));
    }
    Some(Nbt::compound(out))
}

/// `ThresholdSwitchBlockEntity.writeCommon` writes its whole amounts as floats.
fn whole_amounts(data: &mut Nbt) {
    let Nbt::Compound(c) = data else { return };
    for key in ["OnAboveAmount", "OffBelowAmount"] {
        if let Some(v) = c.get_mut(key)
            && let Nbt::Float(bits) = v
        {
            *v = Nbt::Int(f32::from_bits(*bits) as i32);
        }
    }
}

/// `PanelSlot`'s names, each the key of its panel.
pub(crate) const PANELS: [&str; 4] = ["top_left", "top_right", "bottom_left", "bottom_right"];

/// `FactoryPanelBehaviour.writeSafe`: each active panel's settings, under its slot's name.
fn panels(data: &Nbt) -> Option<Nbt> {
    let panels: Vec<Nbt> = PANELS
        .into_iter()
        .zip(0..)
        .filter_map(|(name, slot)| {
            let panel = data.get(name)?;
            if !matches!(panel, Nbt::Compound(c) if !c.is_empty()) {
                return None;
            }
            let int = |key: &str| panel.get(key).and_then(Nbt::int).unwrap_or(0);
            let settings = vec![int("FilterAmount"), int("UpTo"), 1, -1];
            let mut out = vec![
                ("Slot", Nbt::Byte(slot)),
                ("Settings", Nbt::IntArray(settings)),
            ];
            for key in ["Freq", "RecipeAddress", FILTER] {
                out.extend(panel.get(key).map(|v| (key, v.clone())));
            }
            Some(Nbt::compound(out))
        })
        .collect();
    (!panels.is_empty()).then_some(Nbt::List(panels))
}

fn flag(data: &Nbt, key: &str) -> bool {
    matches!(data.get(key), Some(Nbt::Byte(v)) if *v != 0)
}

/// `NBTHelper.readBlockPos`: before 1.20.5 by its axes.
pub(crate) fn place(tag: &Nbt) -> Option<[i32; 3]> {
    if let Nbt::IntArray(at) = tag {
        return at.as_slice().try_into().ok();
    }
    let axis = |key| tag.get(key)?.int();
    Some([axis("X")?, axis("Y")?, axis("Z")?])
}

/// `ArmBlockEntity.writeInteractionPoints`: what it takes from first, then what it gives to. An
/// addon's point type isn't its block, so the port can't tell which it is.
fn arm(data: &Nbt) -> Option<Nbt> {
    let Nbt::List(points) = data.get("InteractionPoints")? else {
        return None;
    };
    let read = |takes: bool| {
        let mode = if takes { "TAKE" } else { "DEPOSIT" };
        (points.iter())
            .filter(move |p| p.get("Mode").and_then(Nbt::text) == Some(mode))
            .filter_map(|p| {
                let [x, y, z] = place(p.get("Pos")?)?;
                let name = p.get("Type")?.text()?.strip_prefix("create:")?;
                let kind = crate::arm::Kind::named(name)?;
                Some([x, y, z, i32::from(kind.index()), -1])
            })
            .collect::<Vec<_>>()
    };
    let (inputs, outputs) = (read(true), read(false));
    let selection = data.get("ScrollValue").and_then(Nbt::int).unwrap_or(0);
    let mut v = vec![0, 0, 0, 0, 0, 0, 0, selection, 0, inputs.len() as i32];
    v.extend(inputs.into_iter().chain(outputs).flatten());
    Some(Nbt::compound([("v", Nbt::IntArray(v))]))
}

/// `EjectorBlockEntity.writeSafe`, its `maxStackSize` under `ScrollValue`.
fn ejector(data: &Nbt) -> Option<Nbt> {
    let int = |key| data.get(key).and_then(Nbt::int);
    let (h, v) = (int("HorizontalDistance")?, int("VerticalDistance")?);
    let v = vec![0, 0, 0, h, v, 0, 0, 0, int("ScrollValue").unwrap_or(0)];
    Some(Nbt::compound([("v", Nbt::IntArray(v))]))
}

/// `LogisticallyLinkedBehaviour.writeSafe`'s `Freq` with the block's own `more`.
fn linked(data: &Nbt, more: &[Option<(&'static str, Nbt)>]) -> Option<Nbt> {
    let freq = data.get("Freq")?;
    matches!(freq, Nbt::IntArray(v) if v.len() == 4).then_some(())?;
    let more = more.iter().flatten().cloned();
    let all = [("Freq", freq.clone())].into_iter().chain(more);
    Some(Nbt::List(vec![Nbt::compound(all)]))
}

/// `ChainConveyorBlockEntity.writeSafe`.
fn chains(data: &Nbt) -> Option<Nbt> {
    let Nbt::List(list) = data.get("Connections")? else {
        return None;
    };
    let all = list.iter().filter_map(place).flatten().collect();
    let own = Nbt::compound([("Connections", Nbt::IntArray(all))]);
    Some(Nbt::List(vec![own]))
}

/// `FluidTankBlockEntity.writeSafe`, which a controller alone writes.
fn window(data: &Nbt) -> Option<Nbt> {
    let kept = ["Window", "Size", "Height"];
    data.get("Window")?;
    let kept = kept.map(|key| Some((key, data.get(key)?.clone())));
    Some(Nbt::compound(kept.into_iter().flatten()))
}

/// `DisplayLinkBlockEntity.writeGatheredData`: the source's settings are in its compound.
fn display(data: &Nbt) -> Option<Nbt> {
    let target = place(data.get("TargetOffset")?)?;
    let mut all = match data.get("Source") {
        Some(Nbt::Compound(source)) => source.clone(),
        _ => BTreeMap::new(),
    };
    let id = all.remove("Id").filter(|id| id.text().is_some());
    all.extend(id.map(|id| ("Source".to_owned(), id)));
    // `ItemThroughputDisplaySource`'s own, which the port keeps together.
    let rate = [
        "LastReceived",
        "LastReceivedAmount",
        "PrevRates",
        "Index",
        "Rate",
        "Inactive",
    ];
    let rate: BTreeMap<_, _> = rate.iter().filter_map(|k| all.remove_entry(*k)).collect();
    if !rate.is_empty() {
        all.insert("Throughput".into(), Nbt::Compound(rate));
    }
    all.insert("TargetOffset".into(), Nbt::IntArray(target.to_vec()));
    let line = data.get("TargetLine").and_then(Nbt::int).unwrap_or(0);
    all.insert("TargetLine".into(), Nbt::Int(line));
    Some(Nbt::Compound(all))
}

/// `ConnectedInput.write`: the port keeps the offsets as one array.
fn crafter(data: &mut Nbt) {
    let Nbt::Compound(c) = data else { return };
    if let Some(Nbt::Compound(input)) = c.get_mut("ConnectedInput")
        && let Some(Nbt::List(list)) = input.get("Data")
    {
        let all = list.iter().filter_map(place).flatten().collect();
        input.insert("Data".into(), Nbt::IntArray(all));
    }
}

/// `LecternControllerBlockEntity.writeSafe`'s `ItemContainerContents`: each item with its slot,
/// which the port keeps as the slots' item names.
fn frequencies(data: &mut Nbt) {
    let Nbt::Compound(c) = data else { return };
    let Some(Nbt::List(list)) = c.get("ControllerData") else {
        return;
    };
    if !list.iter().any(|e| matches!(e, Nbt::Compound(_))) {
        return;
    }
    let slots = buttons(list);
    c.insert("ControllerData".into(), slots);
}

/// The item names of a controller's slots, of the `ItemContainerContents` `list`.
pub(crate) fn buttons(list: &[Nbt]) -> Nbt {
    let mut slots = vec![String::new(); crate::controller::SLOTS];
    for e in list {
        let slot = e.get("slot").and_then(Nbt::int);
        let slot = slot.and_then(|s| slots.get_mut(usize::try_from(s).ok()?));
        let id = e.get("item").and_then(|i| i.get("id")?.text());
        if let (Some(slot), Some(id)) = (slot, id) {
            *slot = id.to_owned();
        }
    }
    Nbt::List(slots.into_iter().map(Nbt::String).collect())
}

/// `BracketedBlockEntityBehaviour.write`: the bracket's block state.
fn bracket(data: &Nbt) -> Option<Nbt> {
    let state = data.get("Bracket")?;
    let name = state.get("Name")?.text()?;
    let prop = |key: &str| state.get("Properties")?.get(key)?.text();
    let facing = crate::copycat::dir_named(prop("facing").unwrap_or("up"))?;
    let kind = match prop("type") {
        Some("cog") => 1,
        Some("shaft") => 2,
        _ => 0,
    };
    let along = prop("axis_along_first") != Some("false");
    let mut all = vec![
        ("Wooden", Nbt::Byte(i8::from(name == WOODEN))),
        ("Facing", Nbt::Int(facing.index())),
        ("AlongFirst", Nbt::Byte(i8::from(along))),
        ("Kind", Nbt::Int(kind)),
    ];
    if ![WOODEN, "create:metal_bracket"].contains(&name) {
        all.push(("Block", Nbt::String(name.to_owned())));
    }
    Some(Nbt::compound(all))
}

const WOODEN: &str = "create:wooden_bracket";

fn compound(data: &Nbt, key: &str) -> Option<Nbt> {
    let value = data.get(key)?;
    matches!(value, Nbt::Compound(_)).then(|| value.clone())
}

fn scroll(data: &Nbt) -> Option<Nbt> {
    data.get("ScrollValue")?.int().map(Nbt::Int)
}

/// `FluidTankBlockEntity.write`'s `TankContent`: the one `FluidStack` in it, by its `id`. One
/// with components (a potion) is left out.
fn creative_tank(data: &Nbt) -> Option<Nbt> {
    let (fluid, window) = (tank(data), window(data));
    let all = [fluid, window]
        .into_iter()
        .flatten()
        .filter_map(|c| match c {
            Nbt::Compound(c) => Some(c),
            _ => None,
        });
    all.reduce(|a, b| a.into_iter().chain(b).collect())
        .map(Nbt::Compound)
}

fn tank(data: &Nbt) -> Option<Nbt> {
    let Nbt::Compound(content) = data.get("TankContent")? else {
        return None;
    };
    let fluid = content.values().find(|v| v.get("id").is_some())?;
    if fluid.get("components").is_some() {
        return None;
    }
    let id = fluid.get("id")?.text()?;
    Some(Nbt::compound([("FluidName", Nbt::String(id.to_owned()))]))
}

/// The block entity's components, `ClipboardContent.CODEC` among them, as the clipboard the port
/// keeps.
fn clipboard(data: &Nbt) -> Option<Nbt> {
    const CONTENT: &str = "create:clipboard_content";
    const CUSTOM: &str = "minecraft:custom_data";
    let Nbt::Compound(saved) = data.get("components")? else {
        return None;
    };
    let mut components = saved.clone();
    if let Some(content) = components.remove(CONTENT) {
        let mut custom = match components.remove(CUSTOM) {
            Some(Nbt::Compound(c)) => c,
            _ => BTreeMap::new(),
        };
        custom.insert(CONTENT.to_owned(), clipboard_content(&content));
        components.insert(CUSTOM.to_owned(), Nbt::Compound(custom));
    }
    (!components.is_empty()).then(|| {
        Nbt::compound([
            ("id", Nbt::String("create:clipboard".into())),
            ("count", Nbt::Int(1)),
            ("components", Nbt::Compound(components)),
        ])
    })
}

pub(crate) fn clipboard_content(content: &Nbt) -> Nbt {
    let mut kept = BTreeMap::new();
    for key in ["type", "read_only", "previously_opened_page"] {
        if let Some(v) = content.get(key) {
            kept.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(Nbt::List(pages)) = content.get("pages") {
        let pages = pages.iter().map(|page| match page {
            Nbt::List(entries) => Nbt::List(entries.iter().map(entry).collect()),
            _ => Nbt::List(Vec::new()),
        });
        kept.insert("pages".to_owned(), Nbt::List(pages.collect()));
    }
    Nbt::Compound(kept)
}

/// `ClipboardEntry.CODEC`: its text component as plain text, its icon by its item alone.
fn entry(e: &Nbt) -> Nbt {
    let mut text = String::new();
    if let Some(t) = e.get("text") {
        plain(t, 16, &mut text);
    }
    let mut out = vec![("text", Nbt::String(text))];
    if let Some(checked) = e.get("checked") {
        out.push(("checked", checked.clone()));
    }
    if let Some(id) = e.get("icon").and_then(|i| i.get("id")?.text()) {
        out.push(("icon", Nbt::String(id.to_owned())));
        let amount = e.get("item_amount").and_then(Nbt::int);
        out.push(("item_amount", Nbt::Int(amount.unwrap_or(0))));
    }
    Nbt::compound(out)
}

fn plain(t: &Nbt, depth: u8, out: &mut String) {
    let Some(depth) = depth.checked_sub(1) else {
        return;
    };
    let parts = match t {
        Nbt::String(s) => {
            out.push_str(s);
            return;
        }
        Nbt::List(parts) => parts,
        _ => {
            let own = ["text", "fallback", "translate"]
                .into_iter()
                .find_map(|k| t.get(k)?.text());
            out.push_str(own.unwrap_or_default());
            let Some(Nbt::List(extra)) = t.get("extra") else {
                return;
            };
            extra
        }
    };
    for p in parts {
        plain(p, depth, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::PaletteState;

    fn text(s: &str) -> Nbt {
        Nbt::String(s.to_owned())
    }

    #[test]
    fn javas_keys_become_the_ports_and_never_replace_one() {
        let stack = Nbt::compound([("id", text("minecraft:diamond")), ("count", Nbt::Int(3))]);
        let fluid = Nbt::compound([("id", text("minecraft:lava")), ("amount", Nbt::Int(1))]);
        let tank = Nbt::compound([("Fluid", fluid)]);
        let cases = [
            (
                Block::Placard,
                "Item",
                stack.clone(),
                "PlacardItem",
                stack.clone(),
            ),
            (
                Block::CopycatStep,
                "Item",
                stack.clone(),
                "CopycatItem",
                stack,
            ),
            (
                Block::RadialChassis,
                "ScrollValue",
                Nbt::Int(5),
                "ChassisRange",
                Nbt::Int(5),
            ),
            (
                Block::RopePulley,
                "ScrollValue",
                Nbt::Int(2),
                "ScrollOption",
                Nbt::Int(2),
            ),
            (
                Block::CreativeFluidTank,
                "TankContent",
                tank,
                "CreativeTank",
                Nbt::compound([("FluidName", text("minecraft:lava"))]),
            ),
        ];
        for (block, java, value, port, read) in cases {
            let mut data = Nbt::compound([(java, value.clone())]);
            adopt(block, &mut data);
            assert_eq!(data.get(port), Some(&read), "{block:?}");
            let mut own = Nbt::compound([(java, value), (port, Nbt::Byte(7))]);
            adopt(block, &mut own);
            assert_eq!(own.get(port), Some(&Nbt::Byte(7)), "{block:?}");
            for odd in [Nbt::List(vec![]), text("x"), Nbt::compound([])] {
                adopt(block, &mut Nbt::compound([(java, odd)]));
            }
        }
        let mut motor = Nbt::compound([("ScrollValue", Nbt::Int(5))]);
        adopt(Block::CreativeMotor, &mut motor);
        assert_eq!(motor, Nbt::compound([("ScrollValue", Nbt::Int(5))]));
    }

    fn vectors(vs: [[f64; 3]; 2]) -> Nbt {
        let v = |v: [f64; 3]| Nbt::List(v.map(|v| Nbt::Double(v.to_bits())).to_vec());
        Nbt::List(vs.map(|a| Nbt::compound([("V", v(a))])).to_vec())
    }

    /// A `BezierConnection` as Java's `write` gives it: a rise of one to the east, 8 blocks long.
    fn java_curve(primary: bool, girder: bool) -> BTreeMap<String, Nbt> {
        let at = |p: [i32; 3]| Nbt::compound([("Pos", Nbt::IntArray(p.to_vec()))]);
        let up = [0.0, 1.0, 0.0];
        let entry = Nbt::compound([
            ("Girder", Nbt::Byte(i8::from(girder))),
            ("Primary", Nbt::Byte(i8::from(primary))),
            ("Positions", Nbt::List(vec![at([0; 3]), at([8, 1, 0])])),
            ("Starts", vectors([[1.0, 0.0, 0.5], [8.0, 1.0, 0.5]])),
            ("Axes", vectors([[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]])),
            ("Normals", vectors([up, up])),
            ("Material", text("create:andesite")),
        ]);
        let Nbt::Compound(entry) = entry else {
            unreachable!()
        };
        entry
    }

    fn read_curves(list: Vec<Nbt>) -> Vec<Nbt> {
        let mut data = Nbt::compound([("Connections", Nbt::List(list))]);
        adopt(Block::Track, &mut data);
        match data.get("Connections") {
            Some(Nbt::List(l)) => l.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn javas_curves_are_read_as_the_ports_entries() {
        let numbers = |starts: [[f64; 3]; 2]| {
            let (axes, up) = ([[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]], [0.0, 1.0, 0.0]);
            let all = [starts, axes, [up, up]].concat().concat();
            Nbt::List(all.iter().map(|v| Nbt::Double(v.to_bits())).collect())
        };
        let port = |starts, more: &[(&'static str, Nbt)]| {
            let own = [
                ("ends", Nbt::IntArray(vec![0, 0, 0, 8, 1, 0])),
                ("curve", numbers(starts)),
                ("Material", text("create:andesite")),
            ];
            Nbt::compound(own.into_iter().chain(more.iter().cloned()))
        };
        let flat = [[1.0, 0.0, 0.5], [8.0, 1.0, 0.5]];
        let drawn = Nbt::Compound(java_curve(true, false));
        let copy = Nbt::Compound(java_curve(false, true));
        let own = port(flat, &[]);
        let copied = port(flat, &[("Primary", Nbt::Byte(0)), ("Girder", Nbt::Byte(1))]);
        let read = read_curves(vec![drawn, copy, own.clone()]);
        assert_eq!(read, [own.clone(), copied, own.clone()]);
        // Places as the game wrote them before 1.20.5.
        let at =
            |x, y, z| Nbt::compound([("X", Nbt::Int(x)), ("Y", Nbt::Int(y)), ("Z", Nbt::Int(z))]);
        let bare = [at(0, 0, 0), at(8, 1, 0)];
        let named = bare.clone().map(|at| Nbt::compound([("Pos", at)]));
        for ends in [bare, named] {
            let mut old = java_curve(true, false);
            old.insert("Positions".into(), Nbt::List(ends.into()));
            assert_eq!(
                read_curves(vec![Nbt::Compound(old)]),
                std::slice::from_ref(&own)
            );
        }
        // Tilted at its first end, between two slopes: its axis lies flat again.
        let raised = [[1.0, 0.125, 0.5], [8.0, 1.0, 0.5]];
        let mut tilted = java_curve(true, false);
        tilted.insert("Starts".into(), vectors(raised));
        let axis = crate::bezier::normalize([1.0, 0.125, 0.0]);
        tilted.insert("Axes".into(), vectors([axis, [-1.0, 0.0, 0.0]]));
        let v = |v| Nbt::compound([("V", Nbt::Int(v))]);
        tilted.insert("Smoothing".into(), Nbt::List(vec![v(2), v(0)]));
        assert_eq!(
            read_curves(vec![Nbt::Compound(tilted)]),
            [port(raised, &[])]
        );
        // What isn't as Java writes it stays, for the port to leave out.
        for key in ["Positions", "Starts", "Axes", "Normals"] {
            for odd in [Nbt::Int(3), Nbt::List(vec![]), vectors([[0.0; 3]; 2])] {
                let mut entry = java_curve(true, false);
                if key != "Positions" && odd == vectors([[0.0; 3]; 2]) {
                    continue;
                }
                entry.insert(key.into(), odd);
                let entry = Nbt::Compound(entry);
                assert_eq!(read_curves(vec![entry.clone()]), [entry], "{key}");
            }
        }
    }

    #[test]
    fn javas_filters_and_their_blocks_settings_are_read() {
        let adopted = |block, key: &str, fields: Vec<(&str, Nbt)>| {
            let mut data = Nbt::compound(fields);
            adopt(block, &mut data);
            data.get(key).cloned()
        };
        let filter = || Nbt::compound([("id", text("minecraft:coal")), ("count", Nbt::Int(1))]);
        let with_filter = || vec![(FILTER, filter())];
        assert_eq!(
            adopted(Block::ItemHatch, "HatchFilter", with_filter()),
            Some(filter())
        );
        assert_eq!(
            adopted(Block::CreativeCrate, "Supply", with_filter()),
            Some(filter())
        );
        assert_eq!(
            adopted(Block::SmartFluidPipe, "SmartPipe", with_filter()),
            Some(Nbt::compound([("Item", filter())]))
        );
        assert_eq!(
            adopted(
                Block::BrassTunnel,
                "BrassTunnel",
                vec![("ScrollValue", Nbt::Int(4))]
            ),
            Some(Nbt::compound([("SelectionMode", Nbt::Int(4))]))
        );
        for (mode, index) in [("PUNCH", 1), ("USE", 0)] {
            let values = Nbt::IntArray(vec![0, 0, 0, 0, index, 0, 0]);
            assert_eq!(
                adopted(Block::Deployer, "DeployerState", vec![("Mode", text(mode))]),
                Some(Nbt::compound([("Values", values)]))
            );
        }
        for amount in [Nbt::Float(96f32.to_bits()), Nbt::Int(96)] {
            let data = vec![("OnAboveAmount", amount)];
            assert_eq!(
                adopted(Block::StockpileSwitch, "OnAboveAmount", data),
                Some(Nbt::Int(96))
            );
        }
    }

    #[test]
    fn javas_gauge_panels_are_read_by_slot_without_their_connections() {
        let net = Nbt::IntArray(vec![1, 2, 3, 4]);
        let filter = Nbt::compound([("id", text("minecraft:coal")), ("count", Nbt::Int(1))]);
        let panel = Nbt::compound([
            (FILTER, filter.clone()),
            ("FilterAmount", Nbt::Int(5)),
            ("UpTo", Nbt::Byte(1)),
            ("Freq", net.clone()),
            ("RecipeAddress", text("home")),
            ("RecipeOutput", Nbt::Int(9)),
            ("Craft", Nbt::List(vec![])),
            ("TargetedBy", Nbt::List(vec![])),
        ]);
        let mut data = Nbt::compound([("bottom_left", panel), ("top_left", Nbt::compound([]))]);
        adopt(Block::FactoryGauge, &mut data);
        let read = Nbt::compound([
            ("Slot", Nbt::Byte(2)),
            ("Settings", Nbt::IntArray(vec![5, 1, 1, -1])),
            ("Freq", net),
            ("RecipeAddress", text("home")),
            (FILTER, filter),
        ]);
        assert_eq!(data.get("GaugePanels"), Some(&Nbt::List(vec![read])));
    }

    #[test]
    fn javas_safe_settings_are_read() {
        let adopted = |block, key: &str, fields: Vec<(&str, Nbt)>| {
            let mut data = Nbt::compound(fields);
            adopt(block, &mut data);
            data.get(key).cloned()
        };
        let ints = |v: &[i32]| Nbt::IntArray(v.to_vec());
        let v = |v: &[i32]| Some(Nbt::compound([("v", ints(v))]));
        let point = |kind: &str, at: &[i32], mode: &str| {
            Nbt::compound([
                ("Type", text(kind)),
                ("Pos", ints(at)),
                ("Mode", text(mode)),
            ])
        };
        let points = Nbt::List(vec![
            point("create:depot", &[1, 0, 2], "DEPOSIT"),
            point("create:basin", &[0, 1, -3], "TAKE"),
            point("other:shelf", &[1, 1, 1], "TAKE"),
            point("create:made_up", &[1, 1, 1], "TAKE"),
            point("create:belt", &[1, 1], "TAKE"),
        ]);
        let arm = vec![("InteractionPoints", points), ("ScrollValue", Nbt::Int(2))];
        let want = [
            0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 1, -3, 0, -1, 1, 0, 2, 7, -1,
        ];
        assert_eq!(adopted(Block::MechanicalArm, "ArmState", arm), v(&want));
        let ejector = vec![
            ("HorizontalDistance", Nbt::Int(4)),
            ("VerticalDistance", Nbt::Int(-1)),
            ("ScrollValue", Nbt::Int(9)),
        ];
        assert_eq!(
            adopted(Block::WeightedEjector, "EjectorState", ejector),
            v(&[0, 0, 0, 4, -1, 0, 0, 0, 9])
        );
        let net = || ("Freq", ints(&[1, 2, 3, 4]));
        let one = |fields: Vec<(&str, Nbt)>| Some(Nbt::List(vec![Nbt::compound(fields)]));
        let power = || ("Power", Nbt::Int(15));
        for (block, key) in [
            (Block::StockLink, "StockLink"),
            (Block::StockTicker, "StockTicker"),
        ] {
            assert_eq!(adopted(block, key, vec![net(), power()]), one(vec![net()]));
            let odd = vec![("Freq", ints(&[1]))];
            assert_eq!(adopted(block, key, odd), None);
        }
        let request = || ("EncodedRequest", Nbt::compound([]));
        let address = || ("EncodedAddress", text("home"));
        let fields = vec![net(), address(), request(), ("AllowPartial", Nbt::Byte(1))];
        assert_eq!(
            adopted(Block::RedstoneRequester, "Requester", fields),
            one(vec![
                net(),
                address(),
                request(),
                ("State", ints(&[0, 0, 1]))
            ])
        );
        let links = Nbt::List(vec![ints(&[5, 0, 1]), ints(&[0, 2, 7])]);
        let boxes = ("LoopingPackages", Nbt::List(vec![Nbt::compound([])]));
        assert_eq!(
            adopted(
                Block::ChainConveyor,
                "ChainConveyor",
                vec![("Connections", links), boxes]
            ),
            one(vec![("Connections", ints(&[5, 0, 1, 0, 2, 7]))])
        );
        let tank = || {
            vec![
                ("Window", Nbt::Byte(0)),
                ("Size", Nbt::Int(2)),
                ("Height", Nbt::Int(3)),
            ]
        };
        let mut full = tank();
        full.push(("TankContent", Nbt::compound([])));
        assert_eq!(
            adopted(Block::FluidTank, "FluidTank", full),
            Some(Nbt::compound(tank()))
        );
        let part = vec![("Controller", ints(&[0, 0, 0]))];
        assert_eq!(adopted(Block::FluidTank, "FluidTank", part), None);
        let source = Nbt::compound([
            ("Id", text("create:time_of_day")),
            ("Label", text("Now")),
            ("Cycle", Nbt::Int(1)),
        ]);
        let link = vec![
            ("TargetOffset", ints(&[0, 3, 1])),
            ("TargetLine", Nbt::Int(2)),
            ("Source", source),
        ];
        assert_eq!(
            adopted(Block::DisplayLink, "DisplayLink", link),
            Some(Nbt::compound([
                ("TargetOffset", ints(&[0, 3, 1])),
                ("TargetLine", Nbt::Int(2)),
                ("Source", text("create:time_of_day")),
                ("Label", text("Now")),
                ("Cycle", Nbt::Int(1)),
            ]))
        );
        let rate = [
            ("LastReceived", Nbt::Long(i64::MIN)),
            ("LastReceivedAmount", Nbt::Int(4)),
            (
                "PrevRates",
                Nbt::List(vec![Nbt::Float(0.2f32.to_bits()); 10]),
            ),
            ("Index", Nbt::Int(3)),
            ("Rate", Nbt::Float(0.2f32.to_bits())),
            ("Inactive", Nbt::Byte(1)),
        ];
        let source = ("Id", text("create:item_throughput"));
        let source = rate
            .iter()
            .cloned()
            .chain([source, ("Interval", Nbt::Int(1))]);
        let link = vec![
            ("TargetOffset", ints(&[0, 3, 1])),
            ("Source", Nbt::compound(source)),
        ];
        assert_eq!(
            adopted(Block::DisplayLink, "DisplayLink", link),
            Some(Nbt::compound([
                ("TargetOffset", ints(&[0, 3, 1])),
                ("TargetLine", Nbt::Int(0)),
                ("Source", text("create:item_throughput")),
                ("Interval", Nbt::Int(1)),
                ("Throughput", Nbt::compound(rate)),
            ]))
        );
        let at = |x| Nbt::compound([("X", Nbt::Int(x)), ("Y", Nbt::Int(0)), ("Z", Nbt::Int(1))]);
        let input = |data| Nbt::compound([("Controller", Nbt::Byte(1)), ("Data", data)]);
        let old = input(Nbt::List(vec![at(0), at(-1)]));
        assert_eq!(
            adopted(
                Block::MechanicalCrafter,
                "ConnectedInput",
                vec![("ConnectedInput", old)]
            ),
            Some(input(ints(&[0, 0, 1, -1, 0, 1])))
        );
        let slot = |n, id| {
            let item = Nbt::compound([("id", text(id)), ("count", Nbt::Int(64))]);
            Nbt::compound([("slot", Nbt::Int(n)), ("item", item)])
        };
        let mut names = vec![text(""); 12];
        names[3] = text("minecraft:coal");
        for data in [
            vec![slot(3, "minecraft:coal"), slot(12, "minecraft:dirt")],
            names.clone(),
        ] {
            let data = vec![("ControllerData", Nbt::List(data))];
            let read = adopted(Block::LecternController, "ControllerData", data);
            assert_eq!(read, Some(Nbt::List(names.clone())));
        }
        for (name, wooden, other) in [
            ("create:wooden_bracket", 1, None),
            ("create:metal_bracket", 0, None),
            ("mymod:bracket", 0, Some("mymod:bracket")),
        ] {
            let props = [
                ("facing", "north"),
                ("type", "cog"),
                ("axis_along_first", "false"),
            ];
            let props = Nbt::compound(props.map(|(k, v)| (k, text(v))));
            let state = Nbt::compound([("Name", text(name)), ("Properties", props)]);
            let mut want = vec![
                ("Wooden", Nbt::Byte(wooden)),
                ("Facing", Nbt::Int(2)),
                ("AlongFirst", Nbt::Byte(0)),
                ("Kind", Nbt::Int(1)),
            ];
            want.extend(other.map(|id| ("Block", text(id))));
            let read = adopted(Block::Cogwheel, "BracketState", vec![("Bracket", state)]);
            assert_eq!(read, Some(Nbt::compound(want)), "{name}");
        }
    }

    #[test]
    fn a_java_clipboard_keeps_its_pages_as_plain_text_its_name_and_no_copied_settings() {
        let styled = Nbt::compound([
            ("text", text("a")),
            (
                "extra",
                Nbt::List(vec![text("b"), Nbt::compound([("translate", text("c"))])]),
            ),
        ]);
        let icon = Nbt::compound([("id", text("minecraft:stone")), ("components", text("x"))]);
        let java = Nbt::compound([
            ("checked", Nbt::Byte(1)),
            ("text", styled),
            ("icon", icon),
            ("item_amount", Nbt::Int(4)),
        ]);
        let content = Nbt::compound([
            ("type", text("written")),
            ("pages", Nbt::List(vec![Nbt::List(vec![java]), Nbt::Int(3)])),
            ("copied_values", Nbt::compound([("Filter", Nbt::Int(1))])),
        ]);
        let components = Nbt::compound([
            ("create:clipboard_content", content),
            ("minecraft:custom_name", text("List")),
            ("minecraft:custom_data", Nbt::compound([("a", Nbt::Int(1))])),
        ]);
        let mut data = Nbt::compound([("components", components)]);
        adopt(Block::Clipboard, &mut data);
        let entry = Nbt::compound([
            ("checked", Nbt::Byte(1)),
            ("text", text("abc")),
            ("icon", text("minecraft:stone")),
            ("item_amount", Nbt::Int(4)),
        ]);
        let kept = Nbt::compound([
            ("type", text("written")),
            (
                "pages",
                Nbt::List(vec![Nbt::List(vec![entry]), Nbt::List(vec![])]),
            ),
        ]);
        let item = data.get("ClipboardItem").unwrap();
        let custom = Nbt::compound([("a", Nbt::Int(1)), ("create:clipboard_content", kept)]);
        assert_eq!(
            item.get("components"),
            Some(&Nbt::compound([
                ("minecraft:custom_data", custom),
                ("minecraft:custom_name", text("List")),
            ]))
        );
        let name = Nbt::compound([("minecraft:custom_name", text("List"))]);
        for (components, kept) in [
            (name.clone(), Some(&name)),
            (Nbt::compound(Vec::<(&str, Nbt)>::new()), None),
        ] {
            let mut data = Nbt::compound([("components", components.clone())]);
            adopt(Block::Clipboard, &mut data);
            let item = data.get("ClipboardItem");
            assert_eq!(item.and_then(|i| i.get("components")), kept);
        }

        let mut deep = text("x");
        for _ in 0..400 {
            deep = Nbt::List(vec![deep]);
        }
        let mut out = String::new();
        plain(&deep, 16, &mut out);
        assert_eq!(out, "");
    }

    #[test]
    fn a_saved_material_is_javas_compound_or_the_ports_text() {
        let props = BTreeMap::from([("axis".to_owned(), "x".to_owned())]);
        let log = PaletteState::new("minecraft:oak_log".into(), props);
        let java = Nbt::compound([
            ("Name", text("minecraft:oak_log")),
            ("Properties", Nbt::compound([("axis", text("x"))])),
        ]);
        assert_eq!(PaletteState::saved(&java), log);
        assert_eq!(PaletteState::saved(&text("minecraft:oak_log[axis=x]")), log);
        for odd in [
            Nbt::Int(1),
            text(""),
            Nbt::compound([("Properties", text("x"))]),
        ] {
            assert_eq!(PaletteState::saved(&odd), None);
        }
    }
}
