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
        Block::CreativeCrate => ("Supply", filter_id(data)),
        Block::SmartFluidPipe => {
            let pipe = filter_id(data).map(|id| Nbt::compound([("Item", id)]));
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
        Block::CreativeFluidTank => ("CreativeTank", tank(data)),
        Block::Clipboard => ("ClipboardItem", clipboard(data)),
        _ => return,
    };
    if let (Nbt::Compound(c), Some(value)) = (data, value) {
        c.entry(key.to_owned()).or_insert(value);
    }
}

const FILTER: &str = "Filter";

/// The item of `FilteringBehaviour.write`'s `Filter`, for a block the port keeps no more of.
fn filter_id(data: &Nbt) -> Option<Nbt> {
    let id = data.get(FILTER)?.get("id")?.text()?;
    Some(Nbt::String(id.to_owned()))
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

/// `FactoryPanelBehaviour.writeSafe`: each active panel's settings, under its slot's name.
fn panels(data: &Nbt) -> Option<Nbt> {
    let slots = ["top_left", "top_right", "bottom_left", "bottom_right"];
    let panels: Vec<Nbt> = slots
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

fn compound(data: &Nbt, key: &str) -> Option<Nbt> {
    let value = data.get(key)?;
    matches!(value, Nbt::Compound(_)).then(|| value.clone())
}

fn scroll(data: &Nbt) -> Option<Nbt> {
    data.get("ScrollValue")?.int().map(Nbt::Int)
}

/// `FluidTankBlockEntity.write`'s `TankContent`: the one `FluidStack` in it, by its `id`. One
/// with components (a potion) is left out.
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

fn clipboard_content(content: &Nbt) -> Nbt {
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
            Some(text("minecraft:coal"))
        );
        assert_eq!(
            adopted(Block::SmartFluidPipe, "SmartPipe", with_filter()),
            Some(Nbt::compound([("Item", text("minecraft:coal"))]))
        );
        let none = vec![(FILTER, Nbt::compound([]))];
        assert_eq!(adopted(Block::CreativeCrate, "Supply", none), None);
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
