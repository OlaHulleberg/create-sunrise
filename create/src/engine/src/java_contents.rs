//! What Java Create's blocks hold (each block entity's `write` beyond its `writeSafe`), as the port
//! keeps it: a stack in the game's slots of the block, the rest under the port's keys. Java's keys
//! are taken out as they are read, so nothing is there twice; a print has no contents
//! ([`schematic_java::adopt`] alone).

use crate::schematic::{Nbt, PaletteState};
use crate::schematicannon::{BeltPart, BeltPiece, BeltSlope};
use crate::vault::SLOTS;
use crate::{
    Block, controller, depot, dye, filter, mounted, package, schematic_java, stock, worldshaper,
};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

type Map = BTreeMap<String, Nbt>;

/// Brings a stack saved by the game Create's ran on (`false`), or by an older one (`true`), up to
/// this game's. None where the game has none.
pub type Upgrade<'a> = &'a dyn Fn(Nbt, bool) -> Option<Nbt>;

/// Adds to `data`, all Java Create saved of `block`, the port's keys for its settings and its
/// contents. A key of the port's own is kept as it is.
pub fn read(block: Block, data: &mut Nbt, up: Upgrade<'_>) {
    let Nbt::Compound(saved) = &*data else { return };
    let own: Vec<String> = saved.keys().cloned().collect();
    filters(block, data, up);
    schematic_java::adopt(block, data);
    let Nbt::Compound(c) = data else { return };
    let mut read = Read { c, own, up };
    read.contents(block);
}

/// The settings of the filter items in `data`, which a print has too.
pub fn filters(block: Block, data: &mut Nbt, up: Upgrade<'_>) {
    let Nbt::Compound(c) = data else { return };
    let set = |slot: Option<&mut Nbt>| {
        if let Some(slot) = slot
            && let Some(Nbt::Compound(components)) = slot.get("components")
            && components.keys().any(|k| k.starts_with(OURS))
            && let Some(read) = item(slot, up)
        {
            *slot = read;
        }
    };
    set(c.get_mut("Filter"));
    let sides = c.get_mut("Filters").filter(|_| block == Block::BrassTunnel);
    if let Some(Nbt::List(sides)) = sides {
        for side in sides {
            if let Nbt::Compound(side) = side {
                set(side.get_mut("Filter"));
            }
        }
    }
    if block == Block::FactoryGauge {
        for panel in schematic_java::PANELS {
            if let Some(Nbt::Compound(panel)) = c.get_mut(panel) {
                set(panel.get_mut("Filter"));
            }
        }
    }
}

const OURS: &str = "create:";
const CUSTOM: &str = "minecraft:custom_data";
/// The most a saved stack counts (`ItemStack.CODEC`): one that says more holds this many.
const MOST: i32 = 99;
/// The most `vaultCapacity` allows.
const MOST_SLOTS: i32 = 2048;
/// What a block saved has no slot for here: it is dropped at the block.
pub const SPILL: &str = "create:spill";

struct Read<'a> {
    c: &'a mut Map,
    /// The keys that were there.
    own: Vec<String>,
    up: Upgrade<'a>,
}

impl Read<'_> {
    fn put(&mut self, key: &str, value: Nbt) {
        if !self.own.iter().any(|k| k == key) {
            self.c.insert(key.to_owned(), value);
        }
    }

    /// Adds `more` to the compound the settings made under `key`, or to the one in its list.
    fn add(&mut self, key: &str, more: Map) {
        if self.own.iter().any(|k| k == key) {
            return;
        }
        match self.c.get_mut(key) {
            Some(Nbt::Compound(there)) => there.extend(more),
            Some(Nbt::List(list)) => {
                if let Some(Nbt::Compound(there)) = list.first_mut() {
                    there.extend(more);
                }
            }
            _ => {
                self.c.insert(key.to_owned(), Nbt::Compound(more));
            }
        }
    }

    /// [`Read::add`] for the keys that keep a list of one.
    fn add_listed(&mut self, key: &str, more: Map) {
        self.c
            .entry(key.to_owned())
            .or_insert_with(|| Nbt::List(vec![Nbt::Compound(Map::new())]));
        self.add(key, more);
    }

    /// Takes Java's value under `key`. One that isn't as `is` tells, the port's own of the same
    /// name, stays.
    fn take(&mut self, key: &str, is: impl Fn(&Nbt) -> bool) -> Option<Nbt> {
        is(self.c.get(key)?).then(|| self.c.remove(key))?
    }

    fn take_map(&mut self, key: &str) -> Option<Nbt> {
        self.take(key, |v| matches!(v, Nbt::Compound(_)))
    }

    fn take_list(&mut self, key: &str) -> Vec<Nbt> {
        match self.take(key, |v| matches!(v, Nbt::List(_))) {
            Some(Nbt::List(l)) => l,
            _ => Vec::new(),
        }
    }

    fn int(&self, key: &str) -> Option<i32> {
        self.c.get(key)?.int()
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.c.get(key)?.text()
    }

    fn flag(&self, key: &str) -> bool {
        self.int(key).is_some_and(|v| v != 0)
    }

    fn item(&self, tag: Option<&Nbt>) -> Option<Nbt> {
        item(tag?, self.up)
    }

    /// `ItemStackHandler.serializeNBT` under `key`: its first `size` slots.
    fn handler(&mut self, key: &str, size: usize) -> BTreeMap<usize, Nbt> {
        let tag = self.take(key, |v| matches!(v.get("Items"), Some(Nbt::List(_))));
        let Some(tag) = tag else {
            return BTreeMap::new();
        };
        slots(tag.get("Items"), size, self.up)
    }

    /// The game's slots of the block. Those the port saved stay.
    fn fill(&mut self, stacks: impl IntoIterator<Item = (usize, Nbt)>) {
        let items: Vec<Nbt> = stacks
            .into_iter()
            .filter_map(|(n, s)| in_slot(n, s))
            .collect();
        if !items.is_empty() {
            self.put("Items", Nbt::List(items));
        }
    }

    fn contents(&mut self, block: Block) {
        match block {
            Block::ItemVault => {
                let java = matches!(self.c.get("Inventory"), Some(Nbt::Compound(_)));
                self.vault();
                if java && self.moved() {
                    for key in ["Controller", "Size", "Length", "LastKnownPos"] {
                        self.c.remove(key);
                    }
                    self.c.insert("Uninitialized".into(), Nbt::Byte(1));
                }
            }
            Block::FluidTank => self.tank(),
            Block::CreativeFluidTank => {
                let content = self.take_map("TankContent");
                if let Some(mut held) = fluid(content.as_ref(), self.up) {
                    held.remove("Amount");
                    self.add("CreativeTank", held);
                }
            }
            Block::CopperBacktank | Block::NetheriteBacktank => self.backtank(),
            Block::Clipboard => self.clipboard(),
            Block::Depot | Block::TrackStation => self.depot(),
            Block::WeightedEjector => {
                self.depot();
                self.ejector();
            }
            Block::Belt => self.belt(),
            Block::Basin => self.basin(),
            b if dye::is_toolbox(b) => self.toolbox(),
            // The port reads the rest of it as Java wrote it (`ProcessingInventory`).
            Block::MechanicalSaw => {
                let up = self.up;
                if let Some(Nbt::Compound(inventory)) = self.c.get_mut("Inventory")
                    && let Some(items) = inventory.get_mut("Items")
                {
                    *items = listed(items, up);
                }
            }
            Block::MechanicalCrafter => {
                let items = self.handler("Inventory", 1);
                self.fill(items);
                self.grid();
            }
            Block::Millstone => {
                let mut items = self.handler("InputInventory", 1);
                let out = self.handler("OutputInventory", 9);
                items.extend(out.into_iter().map(|(n, s)| (n + 1, s)));
                self.fill(items);
            }
            Block::CrushingWheelController => self.crusher(),
            Block::Chute | Block::SmartChute => {
                let item = self.take_map("Item");
                let item = self.item(item.as_ref());
                self.fill(item.map(|item| (0, item)));
            }
            Block::Deployer => self.deployer(),
            Block::MechanicalArm => self.arm(),
            Block::BrassTunnel => self.tunnel(),
            Block::Spout => {
                let ticks = self.int("ProcessingTicks").unwrap_or(-1);
                if let Some(mut tank) = self.tanks("Tanks").into_iter().next().flatten() {
                    tank.insert("ProcessingTicks".into(), Nbt::Int(ticks));
                    self.put("SpoutTank", Nbt::Compound(tank));
                }
            }
            Block::ItemDrain => self.drain(),
            Block::HosePulley => self.hose(),
            Block::ChainConveyor => self.conveyor(),
            Block::Packager | Block::Repackager => self.packager(block),
            Block::PackageFrogport => self.port(true),
            b if dye::is_postbox(b) => self.port(false),
            Block::StockTicker => self.ticker(),
            b if b.name().ends_with("_table_cloth") => self.cloth(),
            Block::Schematicannon => self.cannon(),
            Block::SchematicTable => {
                let items = self.handler("Inventory", 2);
                self.fill(items);
            }
            Block::Placard => self.shown("PlacardItem"),
            Block::CopycatPanel | Block::CopycatStep => self.shown("CopycatItem"),
            _ => {}
        }
    }

    /// `ItemVaultBlockEntity.write`: what `vaultCapacity` gave it room for beyond the port's slots
    /// goes to the free ones, the rest to [`SPILL`].
    fn vault(&mut self) {
        let size = self.c.get("Inventory").and_then(|i| i.get("Size")?.int());
        let size = size.map_or(0, |n| n.clamp(0, MOST_SLOTS) as usize);
        let mut items = self.handler("Inventory", size.max(SLOTS));
        let mut more = items.split_off(&SLOTS).into_values();
        for slot in 0..SLOTS {
            if let Entry::Vacant(free) = items.entry(slot)
                && let Some(item) = more.next()
            {
                free.insert(item);
            }
        }
        let more: Vec<Nbt> = more.collect();
        self.fill(items);
        if !more.is_empty() {
            self.put(SPILL, Nbt::List(more));
        }
    }

    /// `components` of an item or a block entity as this game's, Create's own where the port keeps
    /// them.
    fn components(&self, components: Nbt) -> Option<Nbt> {
        let bearer = Nbt::compound([
            ("id", Nbt::String("minecraft:stone".into())),
            ("count", Nbt::Int(1)),
            ("components", components),
        ]);
        self.item(Some(&bearer))?.get("components").cloned()
    }

    /// `BacktankBlockEntity.write`: all the item it was placed from had but its air.
    fn backtank(&mut self) {
        let has = |v: &Nbt| matches!(v, Nbt::Compound(c) if !c.is_empty());
        let placed = self.take("Components", has);
        let Some(all) = placed.or_else(|| self.c.get("components").cloned()) else {
            return self.name();
        };
        let mut all = self.components(all);
        if let Some(Nbt::Compound(all)) = &mut all
            && let Some(Nbt::Compound(custom)) = all.get_mut(CUSTOM)
        {
            custom.remove(crate::equipment::AIR_KEY);
            if custom.is_empty() {
                all.remove(CUSTOM);
            }
        }
        self.c.remove("components");
        let all = all.filter(|all| *all != Nbt::Compound(Map::new()));
        self.c.extend(all.map(|all| ("components".to_owned(), all)));
        self.name();
    }

    /// Whether a block of a vault or a tank stands elsewhere than it was saved (`LastKnownPos`):
    /// it looks for the others again (`onPositionChanged`).
    fn moved(&self) -> bool {
        let here = ["x", "y", "z"].map(|k| self.int(k));
        let known = self.c.get("LastKnownPos").and_then(schematic_java::place);
        let led = |c: &Nbt| matches!(c, Nbt::IntArray(at) if at.len() == 3);
        known.is_none_or(|at| at.map(Some) != here) || !self.c.get("Controller").is_none_or(led)
    }

    /// `FluidTankBlockEntity.write`: the leading block has the whole tank's fluid.
    fn tank(&mut self) {
        let java = self.c.contains_key("TankContent") || self.c.contains_key("LastKnownPos");
        let content = self.take_map("TankContent");
        if !java {
            return;
        }
        let int = |k: &str| self.int(k).unwrap_or(1).max(1);
        let window = Nbt::Byte(i8::from(self.int("Window").is_none_or(|w| w != 0)));
        let mut led = fluid(content.as_ref(), self.up).unwrap_or_default();
        led.entry("Amount".into()).or_insert(Nbt::Int(0));
        led.insert("Size".into(), Nbt::Int(int("Size")));
        led.insert("Height".into(), Nbt::Int(int("Height")));
        led.insert("Window".into(), window.clone());
        let mut all = vec![("Window", window)];
        if self.moved() {
            all.push(("Uninitialized", Nbt::Byte(1)));
        } else if let Some(led_by) = self.c.get("Controller") {
            all.push(("Controller", led_by.clone()));
        }
        all.extend(content.map(|_| ("Contents", Nbt::Compound(led))));
        self.put("FluidTank", Nbt::compound(all));
    }

    /// `DepotBehaviour.write`.
    fn depot(&mut self) {
        let mut stacks = BTreeMap::new();
        let mut state = Vec::new();
        if let Some(held) = self.take_map("HeldItem")
            && let Some(item) = self.item(held.get("Item"))
        {
            stacks.insert(0, item);
            state.push(("HeldItem", Nbt::Compound(motion(&held))));
        }
        let out = self.handler("OutputBuffer", depot::SLOTS - 1);
        stacks.extend(out.into_iter().map(|(n, s)| (n + 1, s)));
        let incoming: Vec<Nbt> = (self.take_list("Incoming").iter())
            .filter_map(|t| {
                let item = self.item(t.get("Item"))?;
                let mut c = motion(t);
                c.insert("Count".into(), item.get("count")?.clone());
                c.insert("Item".into(), item);
                Some(Nbt::Compound(c))
            })
            .collect();
        if !incoming.is_empty() {
            state.push(("Incoming", Nbt::List(incoming)));
        }
        if !state.is_empty() {
            self.put("DepotState", Nbt::compound(state));
        }
        self.fill(stacks);
    }

    /// `EjectorBlockEntity.write`'s lid and state; the settings are read by now.
    fn ejector(&mut self) {
        let states = ["CHARGED", "LAUNCHING", "RETRACTING"];
        let Some(state) = index(self.text("State"), &states) else {
            return;
        };
        let lid = value(self.c.get("Lid"));
        let powered = i32::from(self.flag("Powered"));
        if self.own.iter().any(|k| k == "EjectorState") {
            return;
        }
        let launched = self.take_list("LaunchedItems");
        let early = self.early_target();
        let mut flying = Vec::new();
        for t in &launched {
            let Some(item) = self.item(t.get("Item")) else {
                continue;
            };
            let time = t.get("Location").and_then(Nbt::int).unwrap_or(0).max(0);
            let mut left = item.get("count").and_then(Nbt::int).unwrap_or(1);
            while left > 0 {
                flying.push((time, left.min(64), item.clone()));
                left -= 64;
            }
        }
        if let Some(Nbt::Compound(c)) = self.c.get_mut("EjectorState")
            && let Some(Nbt::IntArray(v)) = c.get_mut("v")
            && let [_, _, _, _, _, s, l, p, ..] = &mut v[..]
        {
            (*s, *l, *p) = (state, lid.to_bits() as i32, powered);
            v.extend(flying.iter().flat_map(|f| [f.0, f.1]));
            if !flying.is_empty() {
                let items = flying.into_iter().map(|f| f.2).collect();
                c.insert("flying".into(), Nbt::List(items));
            }
            c.extend(early.map(|early| ("early".to_owned(), early)));
        }
    }

    /// Where an obstacle ends the throw (`earlyTarget`), if that is on its way: a block saved
    /// elsewhere throws at nothing there.
    fn early_target(&self) -> Option<Nbt> {
        let block = schematic_java::place(self.c.get("EarlyTargetPos")?)?;
        let at = self.c.get("EarlyTarget")?;
        let here = [self.int("x")?, self.int("y")?, self.int("z")?];
        let reach = self.int("HorizontalDistance")?.max(1);
        let off = |i: usize| block[i].abs_diff(here[i]);
        let within = |i: usize| off(i) <= reach.unsigned_abs();
        let near = (0..3).all(|i| (at.doubles3()[i] - f64::from(block[i])).abs() <= 2.0);
        (within(0) && within(2) && near).then(|| {
            let time = float(self.c.get("EarlyTargetTime")).max(0.0).to_bits();
            Nbt::compound([
                ("pos", Nbt::IntArray(block.to_vec())),
                ("at", at.clone()),
                ("time", Nbt::Float(time)),
            ])
        })
    }

    /// `MechanicalCrafterBlockEntity.write`'s `GroupedItems`, whose keys are the port's too.
    fn grid(&mut self) {
        let up = self.up;
        if let Some(Nbt::Compound(grouped)) = self.c.get_mut("GroupedItems")
            && let Some(Nbt::List(cells)) = grouped.get_mut("Grid")
        {
            cells.retain_mut(|cell| {
                let Nbt::Compound(cell) = cell else {
                    return false;
                };
                let Some(read) = cell.get("item").and_then(|i| item(i, up)) else {
                    // The port's older ones have an `id` instead.
                    return !cell.contains_key("item");
                };
                cell.insert("item".into(), read);
                true
            });
        }
    }

    /// The settings made it of what Java kept among the block's components, but for the settings
    /// copied from another block.
    fn clipboard(&mut self) {
        let copied = self.c.get("components");
        let copied = copied.and_then(|c| c.get(CLIPBOARD)?.get(COPIED));
        let copied = copied.map(|v| copied_values(v, self.up));
        self.shown_as("ClipboardItem", "ClipboardItem");
        if self.own.iter().all(|k| k != "ClipboardItem")
            && let Some(copied) = copied
            && let Some(item) = self.c.get_mut("ClipboardItem")
        {
            each_custom(item, &mut |custom| {
                if let Nbt::Compound(custom) = custom
                    && let Some(Nbt::Compound(content)) = custom.get_mut(CLIPBOARD)
                {
                    content.insert(COPIED.into(), copied.clone());
                }
            });
        }
    }

    /// `BeltInventory.write`, `BeltBlockEntity.write`'s casing and dye.
    fn belt(&mut self) {
        let java = |v: &Nbt| matches!(v.get("Items"), Some(Nbt::List(_)));
        if let Some(Nbt::String(casing)) = self.c.get_mut("Casing") {
            *casing = match casing.as_str() {
                "NONE" => String::new(),
                other => other.to_lowercase(),
            };
        }
        if let Some(Nbt::String(dye)) = self.c.get_mut("Dye") {
            *dye = dye.to_lowercase();
        }
        let Some(saved) = self.take("Inventory", java) else {
            return;
        };
        let Some(Nbt::List(list)) = saved.get("Items") else {
            return;
        };
        let (mut numbers, mut ids, mut insertion) = (Vec::new(), Vec::new(), Vec::new());
        let (mut fan, mut assembly) = (Vec::new(), Vec::new());
        for t in list {
            let Some(mut item) = self.item(t.get("Item")) else {
                continue;
            };
            let at = ids.len() as i32;
            let int = |k: &str| t.get(k).and_then(Nbt::int).unwrap_or(0);
            let count = item.get("count").and_then(Nbt::int).unwrap_or(1);
            numbers.extend([
                float(t.get("Pos")).to_bits() as i32,
                float(t.get("Offset")).to_bits() as i32,
                int("Angle"),
                count,
                i32::from(int("Locked") != 0),
            ]);
            insertion.extend([int("InSegment"), int("InDirection").clamp(0, 5)]);
            if let Some(by) = t.get("FanProcessingType").and_then(Nbt::text) {
                fan.push(Nbt::compound([
                    ("index", Nbt::Int(at)),
                    ("FanProcessingType", Nbt::String(by.to_owned())),
                    ("FanProcessingTime", Nbt::Int(int("FanProcessingTime"))),
                ]));
            }
            if let Some((id, step)) = take_assembly(&mut item) {
                assembly.push(Nbt::compound([
                    ("at", Nbt::IntArray(vec![at, step])),
                    ("id", Nbt::String(id)),
                ]));
            }
            ids.push(item);
        }
        let positive = saved.get("PositiveOrder").and_then(Nbt::int) != Some(0);
        let mut out = vec![
            ("items", Nbt::IntArray(numbers)),
            ("ids", Nbt::List(ids)),
            ("insertion", Nbt::IntArray(insertion)),
            ("positive", Nbt::IntArray(vec![i32::from(positive)])),
        ];
        out.extend((!fan.is_empty()).then_some(("fan", Nbt::List(fan))));
        out.extend((!assembly.is_empty()).then_some(("assembly", Nbt::List(assembly))));
        self.c.insert("Inventory".into(), Nbt::compound(out));
    }

    /// `BasinBlockEntity.write`.
    fn basin(&mut self) {
        let mut items = self.handler("InputItems", 9);
        let out = self.handler("OutputItems", 9);
        items.extend(out.into_iter().map(|(n, s)| (n + 9, s)));
        self.fill(items);
        for item in self
            .c
            .get_mut("Overflow")
            .into_iter()
            .flat_map(|l| match l {
                Nbt::List(l) => l.iter_mut(),
                _ => [].iter_mut(),
            })
        {
            if let Some(read) = self::item(item, self.up) {
                *item = read;
            }
        }
        let mut two = |key: &str| {
            let mut tanks = self.tanks(key).into_iter();
            [0; 2].map(|_| Nbt::Compound(tanks.next().flatten().unwrap_or_default()))
        };
        let (input, output) = (two("InputTanks"), two("OutputTanks"));
        let empty = |t: &Nbt| matches!(t, Nbt::Compound(c) if c.is_empty());
        if !input.iter().chain(&output).all(empty) {
            let list = |tanks: [Nbt; 2]| Nbt::List(tanks.to_vec());
            let tanks = [("Input", list(input)), ("Output", list(output))];
            self.put("BasinTanks", Nbt::compound(tanks));
        }
    }

    /// `SmartFluidTankBehaviour.write` under `key`.
    fn tanks(&mut self, key: &str) -> Vec<Option<Map>> {
        let up = self.up;
        (self.take_list(key).iter())
            .map(|t| fluid(t.get("TankContent"), up))
            .collect()
    }

    /// `ToolboxInventory.serializeNBT`, `ToolboxBlockEntity.write`'s name.
    fn toolbox(&mut self) {
        let kinds = match self.c.get("Inventory").and_then(|i| i.get("Compartments")) {
            Some(Nbt::List(l)) => (l.iter())
                .map(|k| item(k, self.up).unwrap_or_else(|| Nbt::Compound(Map::new())))
                .collect(),
            _ => Vec::new(),
        };
        let items = self.handler("Inventory", crate::toolbox::STORED);
        self.fill(items);
        if !kinds.is_empty() {
            self.put("Compartments", Nbt::List(kinds));
            // What Create itself keeps there is in the keys above.
            if let Some(Nbt::Compound(mut all)) = self.c.remove("components") {
                all.retain(|key, _| !key.starts_with(OURS));
                let all = self.components(Nbt::Compound(all));
                self.c.extend(all.map(|all| ("components".to_owned(), all)));
            }
        }
        self.name();
    }

    /// `CustomName`, a text component as JSON, where the game keeps an item's name on its block.
    fn name(&mut self) {
        let Some(name) = self.take("CustomName", |n| n.text().is_some()) else {
            return;
        };
        let read = self.components(Nbt::compound([(NAME, name)]));
        let Some(name) = read.and_then(|c| c.get(NAME).cloned()) else {
            return;
        };
        let components = self.c.entry("components".into());
        if let Nbt::Compound(c) = components.or_insert_with(|| Nbt::Compound(Map::new())) {
            c.insert(NAME.into(), name);
        }
    }

    /// `CrushingWheelControllerBlockEntity.write`.
    fn crusher(&mut self) {
        let Some(saved) = self.c.get("Inventory").cloned() else {
            return;
        };
        let items = self.handler("Inventory", usize::from(u8::MAX));
        if items.is_empty() {
            return;
        }
        let items = items.into_values().map(|item| {
            let count = item.get("count").cloned().unwrap_or(Nbt::Int(1));
            Nbt::compound([("id", item), ("count", count)])
        });
        let applied = saved.get("AppliedRecipe").and_then(Nbt::int) == Some(1);
        let remaining = float(saved.get("ProcessingTime"));
        let state = Nbt::compound([
            ("Remaining", Nbt::Float(remaining.to_bits())),
            ("Applied", Nbt::Byte(i8::from(applied))),
            ("Items", Nbt::List(items.collect())),
        ]);
        self.put("CrusherState", state);
    }

    /// `DeployerBlockEntity.write`: its player's hand is the first of its slots too.
    fn deployer(&mut self) {
        if !self.c.contains_key("State") && !self.c.contains_key("HeldItem") {
            return;
        }
        let hand = self.take_map("HeldItem");
        let state = index(self.text("State"), &["WAITING", "EXPANDING", "RETRACTING"]);
        let inventory = self.take_list("Inventory");
        let mut kept = slots_of(&inventory, self.up);
        let first = kept.remove(&0);
        let held = match &hand {
            Some(hand) => self.item(Some(hand)),
            None => first,
        };
        let count = held.as_ref().and_then(|h| h.get("count")?.int());
        let values = vec![
            state.unwrap_or(0),
            self.int("Timer").unwrap_or(0),
            0,
            count.unwrap_or(0),
            i32::from(self.text("Mode") == Some("PUNCH")),
            i32::from(self.flag("Powered")),
            0,
        ];
        let mut all = vec![("Values", Nbt::IntArray(values))];
        all.extend(held.map(|held| ("HeldItem", held)));
        let kept: Vec<Nbt> = (kept.into_iter())
            .filter_map(|(slot, item)| {
                let count = item.get("count")?.int()?;
                let values = Nbt::IntArray(vec![slot as i32, count, 0]);
                Some(Nbt::compound([("Values", values), ("Item", item)]))
            })
            .collect();
        if !kept.is_empty() {
            all.push(("Inventory", Nbt::List(kept)));
        }
        if let Some(owner @ Nbt::IntArray(_)) = self.c.get("Owner") {
            all.push(("Owner", owner.clone()));
        }
        self.put("DeployerState", Nbt::compound(all));
        let over = self.take_list("Overflow");
        let over = over.iter().filter_map(|t| self.item(Some(t)));
        let over: Vec<Nbt> = over.collect();
        self.fill(over.into_iter().enumerate());
    }

    /// `ArmBlockEntity.write`; the points are read by now.
    fn arm(&mut self) {
        const PHASES: [&str; 5] = [
            "SEARCH_INPUTS",
            "MOVE_TO_INPUT",
            "SEARCH_OUTPUTS",
            "MOVE_TO_OUTPUT",
            "DANCING",
        ];
        if !self.c.contains_key("Phase") {
            return;
        }
        let held = self.take_map("HeldItem");
        let held = self.item(held.as_ref());
        let count = held.as_ref().and_then(|h| h.get("count")?.int());
        let points = match self.c.get("InteractionPoints") {
            Some(Nbt::List(l)) => l.len(),
            _ => 0,
        };
        let mut phase = index(self.text("Phase"), &PHASES).unwrap_or(0);
        let mut target = self.int("TargetPointIndex").unwrap_or(-1);
        let mut progress = float(self.c.get("MovementProgress")).to_bits() as i32;
        let powered = i32::from(self.flag("Powered"));
        let goggles = self.flag("Goggles");
        if self.own.iter().any(|k| k == "ArmState") {
            return;
        }
        let empty = Nbt::compound([("v", Nbt::IntArray(vec![0; 10]))]);
        let state = self.c.entry("ArmState".into()).or_insert(empty);
        let Nbt::Compound(state) = state else { return };
        if let Some(Nbt::IntArray(v)) = state.get_mut("v") {
            // Its target is told by its place among the points: one left out moves it.
            if v.len() != 10 + 5 * points {
                phase = if count.is_some() { 2 } else { 0 };
                (target, progress) = (-1, 0);
            }
            if let [_, _, _, p, t, m, on, _, n, ..] = &mut v[..] {
                (*p, *t, *m, *on) = (phase, target, progress, powered);
                *n = count.unwrap_or(0);
            }
        }
        state.extend(held.map(|held| ("held".to_owned(), held)));
        if goggles {
            state.insert("Goggles".into(), Nbt::Byte(1));
        }
    }

    /// `BrassTunnelBlockEntity.write`'s stack and where it is going.
    fn tunnel(&mut self) {
        let stack = self.take_map("StackToDistribute");
        let mut ways = Vec::new();
        for key in ["FilteredTargets", "Targets"] {
            let targets: Vec<i32> = (self.take_list(key).iter())
                .filter_map(|t| {
                    let [x, y, z] = schematic_java::place(t.get("Pos")?)?;
                    let face = t.get("Face")?.int()?;
                    (0..6).contains(&face).then_some([x, y, z, face])
                })
                .flatten()
                .collect();
            if !targets.is_empty() {
                ways.push((key.to_owned(), Nbt::IntArray(targets)));
            }
        }
        let left = float(self.c.get("DistributionProgress")).clamp(-1.0, 1200.0);
        let last = self.int("PreviousIndex").map(|n| Nbt::Int(n.max(0)));
        let Some(item) = self.item(stack.as_ref()) else {
            return;
        };
        let mut more = Map::new();
        let from = ["DOWN", "UP", "NORTH", "SOUTH", "WEST", "EAST"];
        if let Some(from) = index(self.text("StackEnteredFrom"), &from) {
            more.insert("StackEnteredFrom".into(), Nbt::Int(from));
        }
        more.insert(
            "Count".into(),
            item.get("count").cloned().unwrap_or(Nbt::Int(1)),
        );
        more.insert("Item".into(), item.clone());
        more.extend(last.map(|n| ("PreviousIndex".to_owned(), n)));
        if !ways.is_empty() {
            more.insert("DistributionProgress".into(), Nbt::Int(left as i32));
            more.extend(ways);
        }
        self.add("BrassTunnel", more);
        self.fill([(0, item)]);
    }

    /// `ItemDrainBlockEntity.write`.
    fn drain(&mut self) {
        let ticks = self.int("ProcessingTicks").unwrap_or(0);
        let tank = self.tanks("Tanks").into_iter().next().flatten();
        let held = self.take_map("HeldItem");
        let held = held.and_then(|h| Some((self.item(h.get("Item"))?, h)));
        if tank.is_none() && held.is_none() {
            return;
        }
        let mut drain = tank.unwrap_or_default();
        drain.insert("ProcessingTicks".into(), Nbt::Int(ticks));
        if let Some((item, held)) = held {
            let from = held.get("InDirection").and_then(Nbt::int).unwrap_or(0);
            let count = item.get("count").cloned().unwrap_or(Nbt::Int(1));
            let position = float(held.get("Pos")).to_bits();
            let held = Nbt::compound([
                ("Item", item),
                ("Count", count),
                ("BeltPosition", Nbt::Float(position)),
                ("From", Nbt::Int(from)),
            ]);
            drain.insert("HeldItem".into(), held);
        }
        self.put("DrainTank", Nbt::Compound(drain));
    }

    /// `ChainConveyorBlockEntity.write`'s packages, by the chain they hang on.
    fn conveyor(&mut self) {
        let read = |list: &[Nbt]| {
            let boxes = list.iter().filter_map(|b| {
                let mut c = parcel(self.item(b.get("Item"))?);
                let position = f64::from(float(b.get("Position")));
                c.insert("Position".into(), Nbt::Double(position.to_bits()));
                Some(Nbt::Compound(c))
            });
            boxes.collect::<Vec<_>>()
        };
        let list = |tag: Option<&Nbt>| match tag {
            Some(Nbt::List(l)) => read(l),
            _ => Vec::new(),
        };
        let looping = list(self.c.get("LoopingPackages"));
        let travelling: Vec<Nbt> = match self.c.get("TravellingPackages") {
            Some(Nbt::List(chains)) => (chains.iter())
                .filter_map(|chain| {
                    let to = schematic_java::place(chain.get("Target")?)?;
                    let boxes = list(chain.get("Packages"));
                    (!boxes.is_empty()).then(|| {
                        Nbt::compound([
                            ("Target", Nbt::IntArray(to.to_vec())),
                            ("Packages", Nbt::List(boxes)),
                        ])
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        for key in ["LoopingPackages", "TravellingPackages"] {
            self.take_list(key);
        }
        let all = [
            ("LoopingPackages", looping),
            ("TravellingPackages", travelling),
        ];
        let all: Map = (all.into_iter())
            .filter(|(_, l)| !l.is_empty())
            .map(|(k, l)| (k.to_owned(), Nbt::List(l)))
            .collect();
        if !all.is_empty() {
            self.add_listed("ChainConveyor", all);
        }
    }

    /// `HosePulleyBlockEntity.write`.
    fn hose(&mut self) {
        let is = |v: &Nbt| v.get("Value").is_some();
        let offset = self.take("Offset", is).map_or(0.0, |v| value(Some(&v)));
        let tank = self.take_map("Tank");
        let mut hose = fluid(tank.as_ref(), self.up).unwrap_or_default();
        if hose.is_empty() && offset == 0.0 {
            return;
        }
        hose.insert("Offset".into(), Nbt::Float(offset.to_bits()));
        self.put("HosePulley", Nbt::Compound(hose));
    }

    /// `PackagerBlockEntity.write`.
    fn packager(&mut self, block: Block) {
        if self.c.contains_key("Packager") || !self.c.contains_key("SignAddress") {
            return;
        }
        let inward = self.int("AnimationInward").unwrap_or(1);
        let ticks = self.int("AnimationTicks").unwrap_or(0);
        let powered = i32::from(self.flag("Active"));
        let mut all = Map::from([(
            "State".to_owned(),
            Nbt::IntArray(vec![powered, ticks, inward, 0]),
        )]);
        all.extend((self.c.get("SignAddress").cloned()).map(|a| ("SignAddress".to_owned(), a)));
        let held = self.take_map("HeldBox");
        if let Some(b) = self.item(held.as_ref()) {
            all.insert("HeldBox".to_owned(), Nbt::Compound(parcel(b)));
        }
        // `previouslyUnwrapped` is only drawn: what was in it is in the inventory already.
        self.c.remove("InsertedBox");
        let queue: Vec<Nbt> = (self.take_list("QueuedExitingPackages").iter())
            .filter_map(|e| {
                let count = e.get("count")?.int().filter(|n| *n > 0)?;
                let mut b = parcel(self.item(e.get("item_stack"))?);
                b.insert("Count".into(), Nbt::IntArray(vec![count]));
                Some(Nbt::Compound(b))
            })
            .collect();
        if !queue.is_empty() {
            all.insert("QueuedExitingPackages".into(), Nbt::List(queue));
        }
        if block == Block::Repackager {
            all.insert("Repackager".into(), Nbt::IntArray(vec![1]));
        }
        self.add_listed("Packager", all);
    }

    /// `PackagePortBlockEntity.write`, `FrogportBlockEntity.write`.
    fn port(&mut self, frog: bool) {
        if self.c.contains_key("PackagePort") || !self.c.contains_key("AddressFilter") {
            return;
        }
        let accepts = self.int("AcceptsPackages").unwrap_or(1);
        let goggles = i32::from(self.flag("Goggles"));
        let mut all = Map::from([(
            "Frog".to_owned(),
            Nbt::IntArray(vec![i32::from(frog), accepts, goggles]),
        )]);
        all.extend((self.c.get("AddressFilter").cloned()).map(|a| ("AddressFilter".to_owned(), a)));
        let boxes = self.handler("Inventory", 18).into_iter().map(|(slot, b)| {
            let mut b = parcel(b);
            b.insert("Slot".into(), Nbt::IntArray(vec![slot as i32]));
            Nbt::Compound(b)
        });
        all.insert("Inventory".into(), Nbt::List(boxes.collect()));
        let moving = self.take_map("AnimatedPackage");
        if let Some(b) = self.item(moving.as_ref()) {
            let deposit = i32::from(self.flag("Deposit"));
            all.insert("AnimatedPackage".into(), Nbt::Compound(parcel(b)));
            all.insert("Deposit".into(), Nbt::IntArray(vec![deposit]));
        }
        if let Some(target) = self.take_map("Target") {
            all.extend(port_target(&target));
        }
        self.add_listed("PackagePort", all);
    }

    /// `StockTickerBlockEntity.write`.
    fn ticker(&mut self) {
        if !self.c.contains_key("StockTicker") {
            return;
        }
        let mut more = Map::new();
        let paid = self.handler("ReceivedPayments", 27);
        if !paid.is_empty() {
            let paid = paid.into_values().collect();
            more.insert("ReceivedPayments".into(), Nbt::List(paid));
        }
        let categories = self.take_list("Categories");
        let read = |c: &Nbt| {
            self.item(Some(c))
                .unwrap_or_else(|| Nbt::Compound(Map::new()))
        };
        let categories = categories.iter().map(read).collect();
        more.insert("Categories".into(), Nbt::List(categories));
        for key in ["PreviousAddress", "HiddenCategories"] {
            more.extend(self.c.get(key).map(|v| (key.to_owned(), v.clone())));
        }
        self.add("StockTicker", more);
    }

    /// `SchematicannonBlockEntity.write` but for where its printer stood: Create starts every
    /// print over as it loads, and passes what stands already.
    fn cannon(&mut self) {
        let items = self.handler("Inventory", 5);
        self.fill(items);
        let Some(options) = self.take_map("Options") else {
            return;
        };
        let option = |key: &str| options.get(key).and_then(Nbt::int).unwrap_or(0);
        let nums = vec![
            self.int("RemainingFuel").unwrap_or(0),
            option("replace_mode"),
            option("skip_missing"),
            option("replace_block_entities"),
            self.int("AmountPlaced").unwrap_or(0).max(0),
            self.int("AmountToPlace").unwrap_or(0).max(0),
            float(self.c.get("DefaultYaw")).to_bits() as i32,
        ];
        let mut own = vec![("Nums", Nbt::IntArray(nums))];
        for key in ["State", "Status"] {
            own.extend(self.text(key).map(|v| (key, Nbt::String(v.to_owned()))));
        }
        let mut back = Vec::new();
        let flying: Vec<Nbt> = (self.take_list("FlyingBlocks").iter())
            .filter_map(|t| {
                let shot = self.shot(t);
                if shot.is_none() {
                    back.extend(self.item(t.get("Stack")));
                }
                shot
            })
            .collect();
        if !flying.is_empty() {
            own.push(("FlyingBlocks", Nbt::List(flying)));
        }
        self.put("Schematicannon", Nbt::List(vec![Nbt::compound(own)]));
        if !back.is_empty() {
            self.put(SPILL, Nbt::List(back));
        }
    }

    /// `LaunchedItem.serializeNBT` of a block or a belt. None for an entity, and for a block this
    /// game doesn't have.
    fn shot(&self, t: &Nbt) -> Option<Nbt> {
        let state = PaletteState::saved(t.get("BlockState")?)?;
        let [x, y, z] = schematic_java::place(t.get("Target")?)?;
        let ticks = |key| t.get(key).and_then(Nbt::int).unwrap_or(0).max(0);
        let target = vec![x, y, z, ticks("TicksLeft"), ticks("TotalTicks")];
        let mut out = vec![("Target", Nbt::IntArray(target))];
        if t.get("Length").is_some() {
            let Some(Nbt::IntArray(casings)) = t.get("Casing") else {
                return None;
            };
            let casings = &casings[..casings.len().min(LONGEST_BELT)];
            let to = belt_end([x, y, z], &state, casings.len() as i32 - 1)?;
            out.push(("BeltTo", Nbt::IntArray(to.to_vec())));
            out.push(("Casing", Nbt::IntArray(casings.to_vec())));
        } else if let Some(item) = self.item(t.get("Stack")) {
            let count = item.get("count").and_then(Nbt::int).unwrap_or(1);
            let id = item.get("id")?.clone();
            let stack = [("id", id), ("count", Nbt::Long(i64::from(count)))];
            out.push(("Stack", Nbt::compound(stack)));
        }
        if let Some(data @ Nbt::Compound(_)) = t.get("Data") {
            let mut data = data.clone();
            if let Some(block) = state.name().strip_prefix(OURS).and_then(Block::from_name) {
                filters(block, &mut data, self.up);
                schematic_java::adopt(block, &mut data);
            }
            out.push(("Data", data));
        }
        out.push(("BlockState", Nbt::String(state.text())));
        Some(Nbt::compound(out))
    }

    /// The one stack, `Item`, the settings left as it was under `key`.
    fn shown(&mut self, key: &str) {
        self.shown_as("Item", key);
    }

    fn shown_as(&mut self, from: &str, key: &str) {
        if self.own.iter().all(|k| k != key)
            && let Some(read) = self.item(self.c.get(from))
        {
            self.c.insert(key.to_owned(), read);
        }
    }

    /// `TableClothBlockEntity.write`, its price a `FilteringBehaviour`'s.
    fn cloth(&mut self) {
        if self.c.contains_key("ClothState") || !self.c.contains_key("RequestData") {
            return;
        }
        let items = self.take_list("Items");
        let items = items.iter().filter_map(|t| self.item(Some(t))).collect();
        let mut all = vec![
            ("Items", Nbt::List(items)),
            ("Facing", Nbt::Int(self.int("Facing").unwrap_or(0))),
        ];
        let request = self.take_map("RequestData");
        let request = request.filter(|r| r.get("is_valid").and_then(Nbt::int) == Some(1));
        if let Some(r) = request
            && let Some(wanted) = r.get("encoded_request")
        {
            let or = |key: &str, none: Nbt| r.get(key).cloned().unwrap_or(none);
            let text = || Nbt::String(String::new());
            let owner = self.c.get("OwnerUUID").cloned();
            all.push((
                "Shop",
                Nbt::compound([
                    ("Order", order(wanted, self.up)),
                    ("Address", or("encoded_target_address", text())),
                    ("Ticker", or("target_offset", Nbt::IntArray(vec![0; 3]))),
                    ("Dim", or("target_dim", text())),
                    ("Owner", owner.unwrap_or(Nbt::IntArray(vec![0; 4]))),
                ]),
            ));
        }
        if let Some(price) = self.item(self.c.get("Filter")) {
            all.push(("Price", price));
        }
        all.push((
            "PriceCount",
            Nbt::Int(self.int("FilterAmount").unwrap_or(1)),
        ));
        let all = Nbt::compound(all);
        // What its clients draw it from.
        self.put("TableCloth", all.clone());
        self.put("ClothState", Nbt::List(vec![all]));
    }
}

const NAME: &str = "minecraft:custom_name";
/// More than any belt has (`maxBeltLength`).
const LONGEST_BELT: usize = 256;

/// The other end of the belt that `LaunchedItem.ForBelt` lays from `at` over `more` blocks.
fn belt_end(at: [i32; 3], state: &PaletteState, more: i32) -> Option<[i32; 3]> {
    let property = |key: &str| state.property(key).unwrap_or_default();
    let piece = BeltPiece {
        facing: match property("facing") {
            "north" => [0, 0, -1],
            "south" => [0, 0, 1],
            "west" => [-1, 0, 0],
            "east" => [1, 0, 0],
            _ => return None,
        },
        slope: match property("slope") {
            "upward" => BeltSlope::Upward,
            "downward" => BeltSlope::Downward,
            "vertical" => BeltSlope::Vertical,
            "sideways" => BeltSlope::Sideways,
            _ => BeltSlope::Horizontal,
        },
        part: match property("part") {
            "start" => BeltPart::Start,
            _ => BeltPart::End,
        },
        shaft: 0,
    };
    let step = piece.next([0; 3], piece.part == BeltPart::Start)?;
    let mut to = at;
    for (to, step) in to.iter_mut().zip(step) {
        *to = to.checked_add(step * more.max(1))?;
    }
    Some(to)
}

/// `ClipboardCloneable.writeToClipboard`'s settings by their keys, the stacks among them as here.
fn copied_values(values: &Nbt, up: Upgrade<'_>) -> Nbt {
    let mut values = values.clone();
    let Nbt::Compound(all) = &mut values else {
        return Nbt::Compound(Map::new());
    };
    let stacks = [
        ("Filtering", "Filter"),
        ("Frequencies", "First"),
        ("Frequencies", "Last"),
    ];
    for (key, stack) in stacks {
        if let Some(Nbt::Compound(own)) = all.get_mut(key)
            && let Some(stack) = own.get_mut(stack)
        {
            *stack = item(stack, up).unwrap_or_else(|| Nbt::Compound(Map::new()));
        }
    }
    values
}

const CLIPBOARD: &str = "create:clipboard_content";
const COPIED: &str = "copied_values";

/// An enum constant's place among `names` (`NBTHelper.writeEnum`).
fn index(name: Option<&str>, names: &[&str]) -> Option<i32> {
    let at = names.iter().position(|n| Some(*n) == name)?;
    i32::try_from(at).ok()
}

fn float(tag: Option<&Nbt>) -> f32 {
    match tag {
        Some(Nbt::Float(bits)) => Some(f32::from_bits(*bits)).filter(|v| v.is_finite()),
        _ => None,
    }
    .unwrap_or(0.0)
}

/// A saved `LerpedFloat`'s `Value`.
fn value(tag: Option<&Nbt>) -> f32 {
    float(tag.and_then(|t| t.get("Value")))
}

/// `TransportedItemStack.serializeNBT` of a depot's stack, but for the stack.
fn motion(t: &Nbt) -> Map {
    let keys = [
        "Pos",
        "Offset",
        "Angle",
        "Locked",
        "FanProcessingType",
        "FanProcessingTime",
    ];
    let mut c: Map = (keys.into_iter())
        .filter_map(|k| Some((k.to_owned(), t.get(k)?.clone())))
        .collect();
    let from = t.get("InDirection").and_then(Nbt::int);
    let from = from.and_then(|d| [2, 5, 3, 4].iter().position(|side| *side == d));
    let from = from.map_or(-1, |side| side as i32);
    c.insert("InDirection".into(), Nbt::Int(from));
    c
}

/// A package as the port keeps it, its address beside it.
fn parcel(item: Nbt) -> Map {
    let custom = item.get("components").and_then(|c| c.get(CUSTOM));
    let address = custom.and_then(|c| c.get(package::ADDRESS_KEY)).cloned();
    Map::from([
        (
            "Address".to_owned(),
            address.unwrap_or(Nbt::String(String::new())),
        ),
        ("Item".to_owned(), item),
    ])
}

/// `PackagePortTarget.CODEC`. A place there is as far from the port as Java's is, so its own (`At`)
/// is the origin.
fn port_target(t: &Nbt) -> Vec<(String, Nbt)> {
    let at = |key: &str| t.get(key).and_then(schematic_java::place);
    let Some([x, y, z]) = at("relative_pos") else {
        return Vec::new();
    };
    match t.get("type").and_then(Nbt::text) {
        Some("create:chain_conveyor") => {
            let to = at("connection");
            let has = i32::from(to.is_some());
            let [a, b, c] = to.unwrap_or_default();
            let flipped = t.get("flipped").and_then(Nbt::int).unwrap_or(0);
            let pos = f64::from(float(t.get("chain_pos")));
            let target = vec![x, y, z, has, a, b, c, flipped];
            vec![
                ("At".to_owned(), Nbt::IntArray(vec![0; 3])),
                ("Target".to_owned(), Nbt::IntArray(target)),
                ("ChainPos".to_owned(), Nbt::Double(pos.to_bits())),
            ]
        }
        Some("create:train_station") => {
            vec![
                ("At".to_owned(), Nbt::IntArray(vec![0; 3])),
                ("Station".to_owned(), Nbt::IntArray(vec![x, y, z])),
            ]
        }
        _ => Vec::new(),
    }
}

/// `FluidTank.writeToNBT`: the port's name of its fluid, and its amount. None for an empty one.
fn fluid(tag: Option<&Nbt>, up: Upgrade<'_>) -> Option<Map> {
    let tag = tag?;
    let (stack, id) = match tag.get("Fluid") {
        Some(stack) => (stack, stack.get("id")?.text()?),
        None => (tag, tag.get("FluidName")?.text()?),
    };
    let amount = (stack.get("amount").or_else(|| stack.get("Amount")))?.int()?;
    if amount <= 0 || matches!(id, "" | "minecraft:empty") {
        return None;
    }
    let name = match stack.get("components") {
        Some(Nbt::Compound(c)) if !c.is_empty() => kind(id, c, up)?,
        _ => Nbt::String(id.to_owned()),
    };
    Some(Map::from([
        ("FluidName".to_owned(), name),
        ("Amount".to_owned(), Nbt::Int(amount)),
    ]))
}

/// The fluid `id` with `components`; `PotionFluid`'s is the potion in its bottle.
fn kind(id: &str, components: &Map, up: Upgrade<'_>) -> Option<Nbt> {
    let kept: Map = (components.iter())
        .filter(|(k, _)| !k.starts_with(OURS))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let all = |id: &str, kept: Map| {
        Nbt::compound([
            ("id", Nbt::String(id.to_owned())),
            ("components", Nbt::Compound(kept)),
        ])
    };
    if id != "create:potion" {
        return Some(all(id, kept));
    }
    let bottle = components.get("create:potion_fluid_bottle_type");
    let bottle = match bottle.and_then(Nbt::text) {
        Some("splash") => "minecraft:splash_potion",
        Some("lingering") => "minecraft:lingering_potion",
        _ => "minecraft:potion",
    };
    let mut item = all(bottle, kept);
    if let Nbt::Compound(c) = &mut item {
        c.insert("count".into(), Nbt::Int(1));
    }
    up(item, false)
}

/// `NBTHelper.writeItemList`'s and `Inventory.save`'s stacks by slot, the last of a slot's.
fn slots_of(list: &[Nbt], up: Upgrade<'_>) -> BTreeMap<usize, Nbt> {
    let read = |e: &Nbt| {
        let slot = e.get("Slot").or_else(|| e.get("slot"))?;
        let slot = match slot {
            Nbt::Byte(b) => usize::from(*b as u8),
            slot => usize::try_from(slot.int()?).ok()?,
        };
        Some((slot, item(e.get("item").unwrap_or(e), up)?))
    };
    list.iter().filter_map(read).collect()
}

fn slots(list: Option<&Nbt>, size: usize, up: Upgrade<'_>) -> BTreeMap<usize, Nbt> {
    let Some(Nbt::List(list)) = list else {
        return BTreeMap::new();
    };
    let mut all = slots_of(list, up);
    all.retain(|slot, _| *slot < size);
    all
}

fn in_slot(slot: usize, item: Nbt) -> Option<Nbt> {
    let Nbt::Compound(mut c) = item else {
        return None;
    };
    c.insert("Slot".into(), Nbt::Byte(u8::try_from(slot).ok()? as i8));
    Some(Nbt::Compound(c))
}

/// `ItemContainerContents.CODEC` as the lists the port keeps in an item.
fn listed(list: &Nbt, up: Upgrade<'_>) -> Nbt {
    let all = slots(Some(list), 256, up).into_iter();
    Nbt::List(all.filter_map(|(n, s)| in_slot(n, s)).collect())
}

/// `ItemStack.CODEC` with what Create keeps in it where the port keeps it. None for no stack, or one
/// the game Create's ran on doesn't read.
fn item(tag: &Nbt, up: Upgrade<'_>) -> Option<Nbt> {
    let (mut stack, old) = ported(tag, up)?;
    let mut custom = Vec::new();
    apart(&mut stack, &mut custom);
    let mut stack = up(stack, old)?;
    back(&mut stack, &mut custom);
    Some(stack)
}

/// A stack on its own, as [`read`] reads those of a block.
pub fn stack(tag: &Nbt, up: Upgrade<'_>) -> Option<Nbt> {
    item(tag, up)
}

const APART: &str = "create:apart";

/// Takes the custom data off `stack` and those it holds, a number in its place: what Create keeps
/// there is of this game by now, and would be read again for each stack it is in.
fn apart(stack: &mut Nbt, custom: &mut Vec<Nbt>) {
    each_custom(stack, &mut |data| {
        let at = Nbt::Int(custom.len() as i32);
        custom.push(std::mem::replace(data, Nbt::compound([(APART, at)])));
    });
}

/// Puts back what [`apart`] took.
fn back(stack: &mut Nbt, custom: &mut [Nbt]) {
    each_custom(stack, &mut |data| {
        let at = data.get(APART).and_then(Nbt::int);
        if let Some(own) = at.and_then(|at| custom.get_mut(at as usize)) {
            *data = std::mem::replace(own, Nbt::Compound(Map::new()));
        }
    });
}

fn each_custom(stack: &mut Nbt, with: &mut impl FnMut(&mut Nbt)) {
    let Nbt::Compound(stack) = stack else { return };
    let Some(Nbt::Compound(components)) = stack.get_mut("components") else {
        return;
    };
    if let Some(custom) = components.get_mut(CUSTOM) {
        with(custom);
    }
    for key in HOLDS {
        let Some(Nbt::List(list)) = components.get_mut(key) else {
            continue;
        };
        for e in list {
            if e.get("item").is_none() {
                each_custom(e, with);
            } else if let Nbt::Compound(slot) = e
                && let Some(inside) = slot.get_mut("item")
            {
                each_custom(inside, with);
            }
        }
    }
}

/// The game's own components whose value is a list of stacks, each alone or as `item` of its slot.
pub const HOLDS: [&str; 3] = [
    "minecraft:container",
    "minecraft:bundle_contents",
    "minecraft:charged_projectiles",
];

/// The list of one of [`HOLDS`]. Its stacks are brought up to this game's with the one they are in.
fn held(list: &[Nbt], up: Upgrade<'_>) -> Nbt {
    // The game writes no count of 1 here.
    let stack = |s: &Nbt| {
        let mut out = ported(s, up)?.0;
        if let (Nbt::Compound(out), None, None) = (&mut out, s.get("count"), s.get("Count")) {
            out.remove("count");
        }
        Some(out)
    };
    let read = |e: &Nbt| match (e, e.get("item")) {
        (Nbt::Compound(slot), Some(inside)) => {
            let mut slot = slot.clone();
            slot.insert("item".into(), stack(inside)?);
            Some(Nbt::Compound(slot))
        }
        _ => stack(e),
    };
    Nbt::List(list.iter().filter_map(read).collect())
}

/// [`item`] before it is brought up to this game's, and whether it is of a game before components.
fn ported(tag: &Nbt, up: Upgrade<'_>) -> Option<(Nbt, bool)> {
    let id = tag.get("id")?.text()?;
    let old = tag.get("Count").is_some() || tag.get("tag").is_some();
    let count = tag.get("count").or_else(|| tag.get("Count"));
    let count = count.map_or(Some(1), Nbt::int)?;
    if matches!(id, "" | "minecraft:air") || count < 1 {
        return None;
    }
    let count = count.min(MOST);
    let mut out = vec![("id", Nbt::String(id.to_owned()))];
    if old {
        out.push(("Count", Nbt::Byte(count as i8)));
        out.extend(tag.get("tag").map(|t| ("tag", t.clone())));
        return Some((Nbt::compound(out), true));
    }
    out.push(("count", Nbt::Int(count)));
    if let Some(Nbt::Compound(components)) = tag.get("components") {
        let kept = kept(components, up);
        if !kept.is_empty() {
            out.push(("components", Nbt::Compound(kept)));
        }
    }
    Some((Nbt::compound(out), false))
}

/// Create's components the port may read nothing of: a tool's or a click's passing state, and those
/// not as Create writes them.
const PASSING: [&str; 23] = [
    "belt_first_shaft",
    "chromatic_compound_collecting_light",
    "click_to_link_data",
    "inferred_from_recipe",
    "package_order_context",
    "potion_fluid_bottle_type",
    "sand_paper_jei",
    "sand_paper_polishing",
    "schematic_hash",
    "schematicannon_options",
    "shaper_swap",
    "symmetry_wand_simulate",
    "track_connecting_from",
    "track_extend_curve",
    "track_targeting_item_bezier",
    "track_targeting_item_selected_direction",
    "track_targeting_item_selected_pos",
    "linked_controller_items",
    "package_order_data",
    "placement_pattern",
    "shaper_block_used",
    "shopping_list",
    "shopping_list_address",
];

/// Whether component `name`, which [`ours`] doesn't read, is one an addon added under Create's
/// name.
fn addons(name: &str) -> bool {
    !PASSING.contains(&name) && !name.starts_with("clipboard_")
}

/// A stack's components with Create's own where the port keeps them, but for a minecart's structure
/// and what an addon keeps under Create's name, which stay.
fn kept(components: &Map, up: Upgrade<'_>) -> Map {
    let mut kept = Map::new();
    let mut custom = Map::new();
    custom.extend(old_clipboard(components, up));
    for (key, value) in components {
        if let Some(name) = key.strip_prefix(OURS) {
            if name == "auto_request_data" {
                kept.insert(GLINT.into(), Nbt::Byte(1));
            }
            if key == mounted::DATA_KEY {
                kept.insert(key.clone(), value.clone());
            }
            match ours(name, value, up) {
                Some(read) => custom.extend([read]),
                None if addons(name) => {
                    kept.insert(key.clone(), value.clone());
                }
                None => {}
            }
        } else if key == CUSTOM {
            if let Nbt::Compound(c) = value {
                custom.extend(c.clone());
            }
        } else if key == "minecraft:block_entity_data"
            && let Some(Nbt::IntArray(freq)) = value.get("Freq")
            && let Ok(freq) = <&[i32; 4]>::try_from(freq.as_slice())
        {
            // `LogisticallyLinkedBlockItem.networkFromStack`.
            let network = freq
                .iter()
                .fold(0, |id, part| id << 32 | u128::from(*part as u32));
            custom.insert("Freq".into(), Nbt::String(stock::network_text(network)));
            kept.insert(GLINT.into(), Nbt::Byte(1));
        } else if let Nbt::List(list) = value
            && HOLDS.contains(&key.as_str())
        {
            kept.insert(key.clone(), held(list, up));
        } else {
            kept.insert(key.clone(), value.clone());
        }
    }
    if !custom.is_empty() {
        kept.insert(CUSTOM.into(), Nbt::Compound(custom));
    }
    kept
}

/// The components of a stack the game has brought up to its own, with what Create for Java keeps in
/// them where the port keeps it. None where it keeps nothing there that the port reads.
pub fn carried(components: &Nbt, up: Upgrade<'_>) -> Option<Nbt> {
    let Nbt::Compound(all) = components else {
        return None;
    };
    let mut read = kept(all, up);
    for (key, value) in all {
        if let Some(name) = key.strip_prefix(OURS)
            && !name.starts_with("clipboard_")
            && ours(name, value, up).is_none()
        {
            read.insert(key.clone(), value.clone());
        }
    }
    (javas(&read) < javas(all)).then_some(Nbt::Compound(read))
}

/// How many of Create's own components `components` have, the stacks in them too.
fn javas(components: &Map) -> usize {
    let inside = |e: &Nbt| match e.get("item").unwrap_or(e).get("components") {
        Some(Nbt::Compound(components)) => javas(components),
        _ => 0,
    };
    let of = |(key, value): (&String, &Nbt)| match value {
        _ if key.starts_with(OURS) => 1,
        Nbt::List(list) if HOLDS.contains(&key.as_str()) => list.iter().map(inside).sum(),
        _ => 0,
    };
    components.iter().map(of).sum()
}

const GLINT: &str = "minecraft:enchantment_glint_override";

/// `ItemStackMixin.create$migrateOldClipboardComponents`: a clipboard's components of before
/// `clipboard_content`, as that.
fn old_clipboard(components: &Map, up: Upgrade<'_>) -> Option<(String, Nbt)> {
    if components.contains_key(CLIPBOARD) {
        return None;
    }
    let old = |key: &str| components.get(&format!("create:clipboard_{key}")).cloned();
    let mut content = Map::new();
    for key in ["pages", "type", "previously_opened_page"] {
        content.extend(old(key).map(|v| (key.to_owned(), v)));
    }
    content.extend(old("read_only").map(|_| ("read_only".to_owned(), Nbt::Byte(1))));
    content.extend(old(COPIED).map(|v| (COPIED.to_owned(), v)));
    let content = (!content.is_empty()).then_some(Nbt::Compound(content))?;
    ours("clipboard_content", &content, up)
}

/// Create's own component `name` (`AllDataComponents`) as the port keeps it in the item's custom
/// data. None for one of a tool's or a click's passing state.
fn ours(name: &str, value: &Nbt, up: Upgrade<'_>) -> Option<(String, Nbt)> {
    let key = format!("{OURS}{name}");
    Some(match name {
        "package_contents" | "filter_items" => (key, listed(value, up)),
        "package_order_data" => {
            let Nbt::Compound(mut c) = value.clone() else {
                return None;
            };
            if let Some(context) = c.get_mut("order_context") {
                *context = order(context, up);
            }
            (key, Nbt::Compound(c))
        }
        "banktank_air" => (crate::equipment::AIR_KEY.to_owned(), value.clone()),
        "clipboard_content" => {
            let mut content = schematic_java::clipboard_content(value);
            if let (Nbt::Compound(c), Some(copied)) = (&mut content, value.get(COPIED)) {
                c.insert(COPIED.into(), copied_values(copied, up));
            }
            (key, content)
        }
        "shopping_list" => (key, shopping_list(value)?),
        "shopping_list_address" => (key, Nbt::String(value.text()?.to_owned())),
        "linked_controller_items" => {
            let Nbt::List(list) = value else { return None };
            (
                controller::ITEMS_KEY.to_owned(),
                schematic_java::buttons(list),
            )
        }
        "toolbox_inventory" => (key, packed_toolbox(value, up)),
        "schematic_file" => ("File".to_owned(), value.clone()),
        "schematic_owner" => ("Owner".to_owned(), value.clone()),
        "schematic_deployed" => ("Deployed".to_owned(), value.clone()),
        "schematic_anchor" => ("Anchor".to_owned(), value.clone()),
        "schematic_bounds" => ("Bounds".to_owned(), value.clone()),
        "schematic_rotation" => ("Rotation".to_owned(), value.clone()),
        "schematic_mirror" => ("Mirror".to_owned(), value.clone()),
        "package_address" | "toolbox_uuid" | "sequenced_assembly" | "train_schedule" => {
            (key, value.clone())
        }
        "auto_request_data" => {
            let of = |from: &str| value.get(from).cloned();
            let all = [
                (
                    "EncodedRequest",
                    of("encoded_request").map(|o| order(&o, up)),
                ),
                ("EncodedAddress", of("encoded_target_address")),
                ("TargetPos", of("target_offset")),
                ("TargetDim", of("target_dim")),
            ];
            let all = all.into_iter().filter_map(|(k, v)| Some((k, v?)));
            ("AutoRequest".to_owned(), Nbt::compound(all))
        }
        "symmetry_wand"
        | "symmetry_wand_enable"
        | "shaper_block_data"
        | "shaper_brush"
        | "shaper_brush_params"
        | "shaper_tool"
        | "shaper_placement_options" => (key, value.clone()),
        // `Lang.asId` parts no words.
        "placement_pattern" if value.text() == Some("inversecheckered") => {
            let own = worldshaper::Pattern::InverseCheckered.name();
            (key, Nbt::String(own.to_owned()))
        }
        "placement_pattern" => (key, value.clone()),
        "shaper_block_used" => (key, Nbt::String(PaletteState::saved(value)?.text())),
        _ if [
            filter::RESPECT_NBT_KEY,
            filter::BLACKLIST_KEY,
            filter::MODE_KEY,
            filter::ATTRIBUTES_KEY,
        ]
        .contains(&key.as_str()) =>
        {
            (key, value.clone())
        }
        _ => return None,
    })
}

/// A postbox's buffer (`GlobalPackagePort.offlineBuffer`), as the port saves one.
pub fn offline_buffer(buffer: &Nbt, up: Upgrade<'_>) -> Nbt {
    let own = |(slot, item): (usize, Nbt)| match item {
        Nbt::Compound(mut c) => {
            c.insert("Slot".into(), Nbt::Int(slot as i32));
            Nbt::Compound(c)
        }
        item => item,
    };
    let all = slots(buffer.get("Items"), crate::port::SLOTS, up);
    Nbt::List(all.into_iter().map(own).collect())
}

/// `LogisticsNetworkSavedData.save` of the world, as the port saves the networks.
pub fn networks(data: &Nbt, up: Upgrade<'_>) -> Nbt {
    let list = |tag: Option<&Nbt>| match tag {
        Some(Nbt::List(list)) => list.clone(),
        _ => Vec::new(),
    };
    let one = |tag: Option<&Nbt>| Some(Nbt::IntArray(vec![tag?.int()?]));
    let promise = |p: &Nbt| {
        let stack = p.get("promised_stack")?;
        let stack = [
            ("item_stack", item(stack.get("item_stack")?, up)?),
            ("count", one(stack.get("count"))?),
        ];
        Some(Nbt::compound([
            ("ticks_existed", one(p.get("ticks_existed"))?),
            ("promised_stack", Nbt::compound(stack)),
        ]))
    };
    let network = |n: &Nbt| {
        let promises = list(n.get("Promises").and_then(|p| p.get("List")));
        let promises = promises.iter().take(MOST).filter_map(promise).collect();
        let mut own = vec![
            ("Id", n.get("Id")?.clone()),
            ("Links", Nbt::List(list(n.get("Links")))),
            ("Promises", Nbt::compound([("List", Nbt::List(promises))])),
        ];
        own.extend(n.get("Owner").map(|owner| ("Owner", owner.clone())));
        own.extend(one(n.get("Locked")).map(|locked| ("Locked", locked)));
        Some(Nbt::compound(own))
    };
    const MOST: usize = 1 << 16;
    let all = list(data.get("LogisticsNetworks"));
    let all = all.iter().take(MOST).filter_map(network).collect();
    Nbt::compound([("LogisticsNetworks", Nbt::List(all))])
}

/// `ShoppingList.CODEC`, its purchases `IntAttached`: how many, then of which cloth.
fn shopping_list(list: &Nbt) -> Option<Nbt> {
    let Some(Nbt::List(purchases)) = list.get("purchases") else {
        return None;
    };
    let purchase = |e: &Nbt| {
        let cloth = schematic_java::place(e.get("second")?)?;
        let amount = e.get("first")?.int().filter(|n| *n > 0)?;
        Some(Nbt::compound([
            ("pos", Nbt::IntArray(cloth.to_vec())),
            ("amount", Nbt::Int(amount)),
        ]))
    };
    Some(Nbt::compound([
        (
            "purchases",
            Nbt::List(purchases.iter().filter_map(purchase).collect()),
        ),
        ("shop_owner", list.get("shop_owner")?.clone()),
        ("shop_network", list.get("shop_network")?.clone()),
    ]))
}

/// `ToolboxInventory.BACKWARDS_COMPAT_CODEC`.
fn packed_toolbox(value: &Nbt, up: Upgrade<'_>) -> Nbt {
    let items = match value.get("items").and_then(|i| i.get("items")) {
        Some(Nbt::Compound(by_slot)) => {
            let read = |(slot, s): (&String, &Nbt)| in_slot(slot.parse().ok()?, item(s, up)?);
            Nbt::List(by_slot.iter().filter_map(read).collect())
        }
        _ => listed(value, up),
    };
    let mut out = vec![("Items", items)];
    if let Some(Nbt::List(kinds)) = value.get("filters") {
        let kind = |k| item(k, up).unwrap_or_else(|| Nbt::Compound(Map::new()));
        out.push(("Compartments", Nbt::List(kinds.iter().map(kind).collect())));
    }
    Nbt::compound(out)
}

/// `PackageOrderWithCrafts.CODEC`: each `BigItemStack` in it with its stack as here.
fn order(tag: &Nbt, up: Upgrade<'_>) -> Nbt {
    match tag {
        Nbt::Compound(c) => {
            let read = |(k, v): (&String, &Nbt)| {
                let v = match k.as_str() {
                    "item_stack" => item(v, up).unwrap_or_else(|| Nbt::Compound(Map::new())),
                    "ordered_stacks" | "ordered_crafts" | "entries" | "pattern" => order(v, up),
                    _ => v.clone(),
                };
                (k.clone(), v)
            };
            Nbt::Compound(c.iter().map(read).collect())
        }
        Nbt::List(l) => Nbt::List(l.iter().map(|v| order(v, up)).collect()),
        other => other.clone(),
    }
}

/// Takes `SequencedAssembly.CODEC` off `item`: a belt keeps it beside the stack.
fn take_assembly(item: &mut Nbt) -> Option<(String, i32)> {
    const KEY: &str = "create:sequenced_assembly";
    let Nbt::Compound(c) = item else { return None };
    let Some(Nbt::Compound(components)) = c.get_mut("components") else {
        return None;
    };
    let Some(Nbt::Compound(custom)) = components.get_mut(CUSTOM) else {
        return None;
    };
    let mark = custom.remove(KEY)?;
    if custom.is_empty() {
        components.remove(CUSTOM);
    }
    if components.is_empty() {
        c.remove("components");
    }
    let step = mark.get("step").and_then(Nbt::int).unwrap_or(0);
    Some((mark.get("id")?.text()?.to_owned(), step))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symmetry;

    fn text(s: &str) -> Nbt {
        Nbt::String(s.to_owned())
    }

    fn stack(id: &str, count: i32) -> Nbt {
        Nbt::compound([("id", text(id)), ("count", Nbt::Int(count))])
    }

    fn with(mut stack: Nbt, more: Vec<(&str, Nbt)>) -> Nbt {
        if let Nbt::Compound(c) = &mut stack {
            c.extend(more.into_iter().map(|(k, v)| (k.to_owned(), v)));
        }
        stack
    }

    fn at(slot: i32, stack: Nbt) -> Nbt {
        with(stack, vec![("Slot", Nbt::Int(slot))])
    }

    fn slot(slot: i8, stack: Nbt) -> Nbt {
        with(stack, vec![("Slot", Nbt::Byte(slot))])
    }

    fn handler(size: i32, items: Vec<Nbt>) -> Nbt {
        Nbt::compound([("Size", Nbt::Int(size)), ("Items", Nbt::List(items))])
    }

    fn tank(id: &str, amount: i32) -> Nbt {
        let fluid = Nbt::compound([("id", text(id)), ("amount", Nbt::Int(amount))]);
        Nbt::compound([("Fluid", fluid)])
    }

    fn transported(item: Nbt, pos: f32, from: i32) -> Nbt {
        Nbt::compound([
            ("Item", item),
            ("Pos", Nbt::Float(pos.to_bits())),
            ("Offset", Nbt::Float(0)),
            ("InSegment", Nbt::Int(2)),
            ("Angle", Nbt::Int(90)),
            ("InDirection", Nbt::Int(from)),
        ])
    }

    fn ints(v: &[i32]) -> Nbt {
        Nbt::IntArray(v.to_vec())
    }

    fn as_is(item: Nbt, _: bool) -> Option<Nbt> {
        Some(item)
    }

    fn read_as(block: Block, fields: Vec<(&str, Nbt)>) -> Nbt {
        let mut data = Nbt::compound(fields);
        read(block, &mut data, &as_is);
        let once = data.clone();
        read(block, &mut data, &as_is);
        assert_eq!(data, once, "{block:?} read twice");
        data
    }

    fn items(data: &Nbt) -> Vec<Nbt> {
        match data.get("Items") {
            Some(Nbt::List(l)) => l.clone(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn a_package_in_packages_is_brought_up_to_this_game_once() {
        let mut deep = stack("minecraft:diamond", 5);
        for _ in 0..60 {
            let slot = Nbt::compound([("slot", Nbt::Int(0)), ("item", deep)]);
            let inside = Nbt::compound([("create:package_contents", Nbt::List(vec![slot]))]);
            deep = with(
                stack("create:cardboard_package_10x12", 1),
                vec![("components", inside)],
            );
        }
        fn tags(n: &Nbt) -> usize {
            1 + match n {
                Nbt::Compound(c) => c.values().map(tags).sum(),
                Nbt::List(l) => l.iter().map(tags).sum(),
                _ => 0,
            }
        }
        let seen = std::cell::Cell::new(0);
        let up = |item: Nbt, _| {
            seen.set(seen.get() + tags(&item));
            Some(item)
        };
        let read = item(&deep, &up).unwrap();
        assert!(seen.get() < 2 * tags(&deep), "{} tags", seen.get());
        let text = format!("{read:?}");
        assert!(text.contains("minecraft:diamond") && !text.contains(APART));
        assert_eq!(text.matches("create:package_contents").count(), 60);
    }

    #[test]
    fn a_vault_keeps_its_stacks_and_looks_for_its_others_again() {
        let inventory = handler(
            20,
            vec![
                at(0, stack("minecraft:diamond", 64)),
                at(3, stack("minecraft:coal", 1)),
                at(3, stack("minecraft:coal", 2)),
                at(4, stack("minecraft:coal", 100)),
                at(5, stack("minecraft:coal", -1)),
                at(20, stack("minecraft:coal", 1)),
                at(-1, stack("minecraft:coal", 1)),
                Nbt::Int(1),
                Nbt::compound([
                    ("Slot", Nbt::Int(6)),
                    ("id", text("minecraft:coal")),
                    ("Count", Nbt::Byte(7)),
                ]),
            ],
        );
        let data = read_as(
            Block::ItemVault,
            vec![
                ("Inventory", inventory),
                ("Controller", ints(&[1000, 70, 1000])),
                ("LastKnownPos", ints(&[1001, 70, 1000])),
                ("StorageType", text("CombinedInv")),
            ],
        );
        let old = Nbt::compound([("id", text("minecraft:coal")), ("Count", Nbt::Byte(7))]);
        let want = vec![
            slot(0, stack("minecraft:diamond", 64)),
            slot(3, stack("minecraft:coal", 2)),
            slot(4, stack("minecraft:coal", 99)),
            slot(6, old),
        ];
        assert_eq!(items(&data), want);
        assert_eq!(data.get("Uninitialized"), Some(&Nbt::Byte(1)));
        for gone in ["Inventory", "Controller", "LastKnownPos"] {
            assert_eq!(data.get(gone), None);
        }
    }

    #[test]
    fn the_ports_own_keys_win_and_nothing_else_is_touched() {
        let mine = Nbt::List(vec![slot(1, stack("minecraft:stone", 1))]);
        let java = handler(20, vec![at(0, stack("minecraft:diamond", 64))]);
        let data = read_as(
            Block::ItemVault,
            vec![("Inventory", java), ("Items", mine.clone())],
        );
        assert_eq!(data.get("Items"), Some(&mine));
        let own = Nbt::compound([("Window", Nbt::Byte(0))]);
        let data = read_as(
            Block::FluidTank,
            vec![
                ("TankContent", tank("minecraft:water", 5)),
                ("FluidTank", own.clone()),
            ],
        );
        assert_eq!(data.get("FluidTank"), Some(&own));
        let belt = Nbt::compound([("items", ints(&[])), ("ids", Nbt::List(vec![]))]);
        let data = read_as(Block::Belt, vec![("Inventory", belt.clone())]);
        assert_eq!(data.get("Inventory"), Some(&belt));
        let controller = vec![("Controller", ints(&[1, 2, 3])), ("Size", Nbt::Int(2))];
        let data = read_as(Block::ItemVault, controller.clone());
        assert_eq!(data, Nbt::compound(controller));
        for block in Block::ALL {
            let data = read_as(block, Vec::new());
            assert_eq!(data, Nbt::compound([]), "{block:?}");
        }
    }

    #[test]
    fn a_tank_leads_with_all_its_fluid_and_its_parts_hold_none() {
        let data = read_as(
            Block::FluidTank,
            vec![
                ("TankContent", tank("minecraft:water", 90000)),
                ("Window", Nbt::Byte(1)),
                ("Size", Nbt::Int(2)),
                ("Height", Nbt::Int(3)),
                ("LastKnownPos", ints(&[0, 0, 0])),
            ],
        );
        let contents = Nbt::compound([
            ("FluidName", text("minecraft:water")),
            ("Amount", Nbt::Int(90000)),
            ("Size", Nbt::Int(2)),
            ("Height", Nbt::Int(3)),
            ("Window", Nbt::Byte(1)),
        ]);
        let led = Nbt::compound([
            ("Window", Nbt::Byte(1)),
            ("Uninitialized", Nbt::Byte(1)),
            ("Contents", contents),
        ]);
        assert_eq!(data.get("FluidTank"), Some(&led));
        let part = vec![
            ("Controller", ints(&[0, 0, 0])),
            ("LastKnownPos", ints(&[1, 0, 0])),
        ];
        let part = read_as(Block::FluidTank, part);
        assert_eq!(part.get("FluidTank").unwrap().get("Contents"), None);
    }

    /// In a world a vault and a tank stand where they were saved.
    #[test]
    fn a_block_that_did_not_move_keeps_its_controller() {
        let lead = || ints(&[0, 5, 0]);
        let of = |block, own: (&'static str, Nbt), z| {
            let fields = vec![
                own,
                ("Controller", lead()),
                ("LastKnownPos", ints(&[1, 5, 0])),
                ("x", Nbt::Int(1)),
                ("y", Nbt::Int(5)),
                ("z", Nbt::Int(z)),
            ];
            read_as(block, fields)
        };
        for (z, stays) in [(0, true), (9, false)] {
            let tank = of(Block::FluidTank, ("Luminosity", Nbt::Int(0)), z);
            let tank = tank.get("FluidTank").unwrap();
            assert_eq!(tank.get("Controller"), stays.then(lead).as_ref());
            assert_eq!(tank.get("Uninitialized").is_none(), stays);
            let vault = of(Block::ItemVault, ("Inventory", handler(20, vec![])), z);
            assert_eq!(vault.get("Controller"), stays.then(lead).as_ref());
            assert_eq!(vault.get("Uninitialized").is_none(), stays);
        }
    }

    #[test]
    fn fluids_are_named_as_the_ports_a_potion_by_its_bottle() {
        let bottle = |kind: &str| {
            let contents = Nbt::compound([("potion", text("minecraft:strength"))]);
            let components = Nbt::compound([
                ("create:potion_fluid_bottle_type", text(kind)),
                ("minecraft:potion_contents", contents),
            ]);
            let fluid = with(
                tank("create:potion", 750).get("Fluid").unwrap().clone(),
                vec![("components", components)],
            );
            Nbt::compound([("TankContent", Nbt::compound([("Fluid", fluid)]))])
        };
        for (kind, item) in [
            ("regular", "minecraft:potion"),
            ("splash", "minecraft:splash_potion"),
            ("lingering", "minecraft:lingering_potion"),
        ] {
            let data = read_as(
                Block::Spout,
                vec![
                    ("Tanks", Nbt::List(vec![bottle(kind)])),
                    ("ProcessingTicks", Nbt::Int(-1)),
                ],
            );
            let spout = data.get("SpoutTank").unwrap();
            assert_eq!(spout.get("Amount"), Some(&Nbt::Int(750)));
            let name = spout.get("FluidName").unwrap();
            assert_eq!(name.get("id"), Some(&text(item)));
            let kept = name.get("components").unwrap();
            assert!(kept.get("minecraft:potion_contents").is_some());
            assert!(kept.get("create:potion_fluid_bottle_type").is_none());
        }
        let none = [
            tank("minecraft:empty", 5),
            tank("minecraft:water", 0),
            Nbt::compound([]),
            Nbt::Int(3),
        ];
        assert!(none.iter().all(|t| fluid(Some(t), &as_is).is_none()));
        let old = Nbt::compound([
            ("FluidName", text("minecraft:lava")),
            ("Amount", Nbt::Int(9)),
        ]);
        assert_eq!(fluid(Some(&old), &as_is).map(Nbt::Compound), Some(old));
    }

    #[test]
    fn depots_basins_and_millstones_fill_their_own_slots() {
        let diamond = || stack("minecraft:diamond", 5);
        let coal = || stack("minecraft:coal", 2);
        let data = read_as(
            Block::Depot,
            vec![
                ("HeldItem", transported(diamond(), 0.25, 5)),
                ("OutputBuffer", handler(8, vec![at(7, coal())])),
                ("Incoming", Nbt::List(vec![transported(coal(), 0.1, 1)])),
            ],
        );
        assert_eq!(items(&data), [slot(0, diamond()), slot(8, coal())]);
        let state = data.get("DepotState").unwrap();
        let held = state.get("HeldItem").unwrap();
        assert_eq!(held.get("InDirection"), Some(&Nbt::Int(1)));
        assert_eq!(held.get("Pos"), Some(&Nbt::Float(0.25f32.to_bits())));
        let Some(Nbt::List(incoming)) = state.get("Incoming") else {
            panic!("{state:?}");
        };
        assert_eq!(incoming[0].get("Count"), Some(&Nbt::Int(2)));
        assert_eq!(incoming[0].get("InDirection"), Some(&Nbt::Int(-1)));
        let content = |t| Nbt::compound([("TankContent", t)]);
        let data = read_as(
            Block::Basin,
            vec![
                (
                    "InputItems",
                    handler(9, vec![at(8, diamond()), at(9, coal())]),
                ),
                ("OutputItems", handler(9, vec![at(0, coal())])),
                (
                    "InputTanks",
                    Nbt::List(vec![
                        content(Nbt::compound([])),
                        content(tank("create:tea", 7)),
                    ]),
                ),
            ],
        );
        assert_eq!(items(&data), [slot(8, diamond()), slot(9, coal())]);
        let Some(Nbt::List(input)) = data.get("BasinTanks").unwrap().get("Input") else {
            panic!("{data:?}");
        };
        assert_eq!(input[0], Nbt::compound([]));
        assert_eq!(input[1].get("FluidName"), Some(&text("create:tea")));
        let data = read_as(
            Block::Millstone,
            vec![
                ("InputInventory", handler(1, vec![at(0, diamond())])),
                ("OutputInventory", handler(9, vec![at(8, coal())])),
            ],
        );
        assert_eq!(items(&data), [slot(0, diamond()), slot(9, coal())]);
    }

    #[test]
    fn a_belt_keeps_its_items_where_they_lie_and_its_look() {
        let mark = Nbt::compound([("id", text("create:assembly")), ("step", Nbt::Int(4))]);
        let components = Nbt::compound([("create:sequenced_assembly", mark)]);
        let part = with(stack("create:part", 1), vec![("components", components)]);
        let fan = |t| {
            let by = ("FanProcessingType", text("create:splashing"));
            with(t, vec![by, ("FanProcessingTime", Nbt::Int(9))])
        };
        let list = vec![
            transported(stack("minecraft:coal", 0), 7.0, 0),
            transported(stack("minecraft:coal", 16), 6.5, 5),
            fan(transported(part, 1.5, 1)),
        ];
        let inventory =
            Nbt::compound([("Items", Nbt::List(list)), ("PositiveOrder", Nbt::Byte(0))]);
        let data = read_as(
            Block::Belt,
            vec![
                ("Inventory", inventory),
                ("Casing", text("BRASS")),
                ("Dye", text("LIGHT_BLUE")),
            ],
        );
        let bits = |v: f32| v.to_bits() as i32;
        let numbers = [bits(6.5), 0, 90, 16, 0, bits(1.5), 0, 90, 1, 0];
        let belt = Nbt::compound([
            ("items", ints(&numbers)),
            (
                "ids",
                Nbt::List(vec![stack("minecraft:coal", 16), stack("create:part", 1)]),
            ),
            ("insertion", ints(&[2, 5, 2, 1])),
            ("positive", ints(&[0])),
            (
                "fan",
                Nbt::List(vec![Nbt::compound([
                    ("index", Nbt::Int(1)),
                    ("FanProcessingType", text("create:splashing")),
                    ("FanProcessingTime", Nbt::Int(9)),
                ])]),
            ),
            (
                "assembly",
                Nbt::List(vec![Nbt::compound([
                    ("at", ints(&[1, 4])),
                    ("id", text("create:assembly")),
                ])]),
            ),
        ]);
        assert_eq!(data.get("Inventory"), Some(&belt));
        assert_eq!(data.get("Casing"), Some(&text("brass")));
        assert_eq!(data.get("Dye"), Some(&text("light_blue")));
        let bare = read_as(Block::Belt, vec![("Casing", text("NONE"))]);
        assert_eq!(bare.get("Casing"), Some(&text("")));
    }

    #[test]
    fn a_deployer_holds_its_hand_once() {
        let pick = || stack("minecraft:diamond_pickaxe", 1);
        let stone = || stack("minecraft:cobblestone", 20);
        let data = read_as(
            Block::Deployer,
            vec![
                ("Mode", text("PUNCH")),
                ("State", text("RETRACTING")),
                ("Timer", Nbt::Int(500)),
                ("Powered", Nbt::Byte(1)),
                ("Owner", ints(&[1, 2, 3, 4])),
                ("HeldItem", pick()),
                (
                    "Inventory",
                    Nbt::List(vec![slot(0, pick()), slot(3, stone())]),
                ),
                ("Overflow", Nbt::List(vec![stack("minecraft:stick", 2)])),
            ],
        );
        let kept = Nbt::compound([("Values", ints(&[3, 20, 0])), ("Item", stone())]);
        let state = Nbt::compound([
            ("Values", ints(&[2, 500, 0, 1, 1, 1, 0])),
            ("HeldItem", pick()),
            ("Inventory", Nbt::List(vec![kept])),
            ("Owner", ints(&[1, 2, 3, 4])),
        ]);
        assert_eq!(data.get("DeployerState"), Some(&state));
        assert_eq!(items(&data), [slot(0, stack("minecraft:stick", 2))]);
    }

    #[test]
    fn a_drain_keeps_its_fluid_and_its_stack() {
        let content = Nbt::compound([("TankContent", tank("minecraft:lava", 1000))]);
        let data = read_as(
            Block::ItemDrain,
            vec![
                ("ProcessingTicks", Nbt::Int(7)),
                ("Tanks", Nbt::List(vec![content])),
                (
                    "HeldItem",
                    transported(stack("minecraft:diamond", 2), 0.25, 5),
                ),
            ],
        );
        let held = Nbt::compound([
            ("Item", stack("minecraft:diamond", 2)),
            ("Count", Nbt::Int(2)),
            ("BeltPosition", Nbt::Float(0.25f32.to_bits())),
            ("From", Nbt::Int(5)),
        ]);
        let drain = Nbt::compound([
            ("FluidName", text("minecraft:lava")),
            ("Amount", Nbt::Int(1000)),
            ("ProcessingTicks", Nbt::Int(7)),
            ("HeldItem", held),
        ]);
        assert_eq!(data.get("DrainTank"), Some(&drain));
    }

    #[test]
    fn packages_hang_on_the_chains_they_hung_on() {
        let hung = |at: f32| {
            Nbt::List(vec![Nbt::compound([
                ("Position", Nbt::Float(at.to_bits())),
                ("Item", stack("create:box", 1)),
            ])])
        };
        let chain = Nbt::compound([("Target", ints(&[0, 0, 6])), ("Packages", hung(2.5))]);
        let bare = Nbt::compound([
            ("Target", ints(&[6, 0, 0])),
            ("Packages", Nbt::List(vec![])),
        ]);
        let data = read_as(
            Block::ChainConveyor,
            vec![
                (
                    "Connections",
                    Nbt::List(vec![ints(&[0, 0, 6]), ints(&[6, 0, 0])]),
                ),
                ("TravellingPackages", Nbt::List(vec![chain, bare])),
                ("LoopingPackages", hung(90.0)),
            ],
        );
        let kept = |at: f64| {
            Nbt::List(vec![Nbt::compound([
                ("Address", text("")),
                ("Item", stack("create:box", 1)),
                ("Position", Nbt::Double(at.to_bits())),
            ])])
        };
        let travelling = Nbt::compound([("Target", ints(&[0, 0, 6])), ("Packages", kept(2.5))]);
        let own = Nbt::compound([
            ("Connections", ints(&[0, 0, 6, 6, 0, 0])),
            ("LoopingPackages", kept(90.0)),
            ("TravellingPackages", Nbt::List(vec![travelling])),
        ]);
        assert_eq!(data.get("ChainConveyor"), Some(&Nbt::List(vec![own])));
    }

    #[test]
    fn an_arm_that_lost_a_point_looks_for_one_again() {
        let point = |kind: &str| {
            Nbt::compound([
                ("Type", text(kind)),
                ("Pos", ints(&[1, 0, 0])),
                ("Mode", text("TAKE")),
            ])
        };
        let arm = |points: Vec<Nbt>| {
            let data = read_as(
                Block::MechanicalArm,
                vec![
                    ("InteractionPoints", Nbt::List(points)),
                    ("Phase", text("MOVE_TO_OUTPUT")),
                    ("TargetPointIndex", Nbt::Int(1)),
                    ("MovementProgress", Nbt::Float(0.5f32.to_bits())),
                    ("HeldItem", stack("minecraft:diamond", 4)),
                    ("Goggles", Nbt::Byte(1)),
                ],
            );
            let state = data.get("ArmState").unwrap().clone();
            assert_eq!(state.get("held"), Some(&stack("minecraft:diamond", 4)));
            assert_eq!(state.get("Goggles"), Some(&Nbt::Byte(1)));
            match state.get("v") {
                Some(Nbt::IntArray(v)) => v[..10].to_vec(),
                other => panic!("{other:?}"),
            }
        };
        let half = 0.5f32.to_bits() as i32;
        let whole = arm(vec![point("create:depot"), point("create:belt")]);
        assert_eq!(whole, [0, 0, 0, 3, 1, half, 0, 0, 4, 2]);
        let less = arm(vec![point("create:depot"), point("other:shelf")]);
        assert_eq!(less, [0, 0, 0, 2, -1, 0, 0, 0, 4, 1]);
    }

    #[test]
    fn what_create_keeps_in_an_item_goes_where_the_port_keeps_it() {
        let held = |n, s| Nbt::compound([("slot", Nbt::Int(n)), ("item", s)]);
        let components = Nbt::compound([
            (
                "create:package_contents",
                Nbt::List(vec![held(4, stack("minecraft:diamond", 5))]),
            ),
            ("create:package_address", text("Home")),
            ("create:banktank_air", Nbt::Int(900)),
            ("create:schematic_hash", ints(&[1])),
            ("create:schematic_file", text("mill.nbt")),
            ("create:schematic_deployed", Nbt::Byte(1)),
            ("create:schematic_anchor", ints(&[1, 64, 3])),
            ("create:schematic_rotation", text("clockwise_90")),
            ("minecraft:damage", Nbt::Int(3)),
            ("minecraft:custom_data", Nbt::compound([("a", Nbt::Int(1))])),
        ]);
        let boxed = with(stack("create:box", 1), vec![("components", components)]);
        let custom = Nbt::compound([
            ("a", Nbt::Int(1)),
            ("File", text("mill.nbt")),
            ("Deployed", Nbt::Byte(1)),
            ("Anchor", ints(&[1, 64, 3])),
            ("Rotation", text("clockwise_90")),
            ("create:backtank_air", Nbt::Int(900)),
            ("create:package_address", text("Home")),
            (
                "create:package_contents",
                Nbt::List(vec![slot(4, stack("minecraft:diamond", 5))]),
            ),
        ]);
        let want = Nbt::compound([
            ("minecraft:custom_data", custom),
            ("minecraft:damage", Nbt::Int(3)),
        ]);
        let want = with(stack("create:box", 1), vec![("components", want)]);
        assert_eq!(item(&boxed, &as_is), Some(want.clone()));
        let data = read_as(
            Block::PackageFrogport,
            vec![
                ("AddressFilter", text("Mine*")),
                ("AcceptsPackages", Nbt::Byte(1)),
                ("Goggles", Nbt::Byte(1)),
                ("Inventory", handler(18, vec![at(17, boxed)])),
            ],
        );
        let parcel = Nbt::compound([
            ("Item", want),
            ("Address", text("Home")),
            ("Slot", ints(&[17])),
        ]);
        let port = Nbt::compound([
            ("Frog", ints(&[1, 1, 1])),
            ("AddressFilter", text("Mine*")),
            ("Inventory", Nbt::List(vec![parcel])),
        ]);
        assert_eq!(data.get("PackagePort"), Some(&Nbt::List(vec![port])));
    }

    #[test]
    fn a_tunnel_and_a_chute_hold_their_stack_in_their_slot() {
        let gem = || stack("minecraft:diamond", 8);
        let data = read_as(
            Block::BrassTunnel,
            vec![
                ("StackToDistribute", gem()),
                ("StackEnteredFrom", text("EAST")),
                ("ScrollValue", Nbt::Int(2)),
            ],
        );
        let own = Nbt::compound([
            ("SelectionMode", Nbt::Int(2)),
            ("StackEnteredFrom", Nbt::Int(5)),
            ("Count", Nbt::Int(8)),
            ("Item", gem()),
        ]);
        assert_eq!(data.get("BrassTunnel"), Some(&own));
        assert_eq!(items(&data), [slot(0, gem())]);
        let air = Nbt::compound([("id", text("minecraft:air")), ("Count", Nbt::Byte(0))]);
        let data = read_as(Block::BrassTunnel, vec![("StackToDistribute", air)]);
        assert_eq!(items(&data), []);
        let data = read_as(Block::Chute, vec![("Item", gem())]);
        assert_eq!(items(&data), [slot(0, gem())]);
    }

    #[test]
    fn a_shop_keeps_its_goods_its_price_and_its_ticker() {
        let entry = Nbt::compound([
            ("item_stack", stack("minecraft:diamond", 1)),
            ("count", Nbt::Int(20)),
        ]);
        let wanted = Nbt::compound([
            (
                "ordered_stacks",
                Nbt::compound([("entries", Nbt::List(vec![entry]))]),
            ),
            ("ordered_crafts", Nbt::List(vec![])),
        ]);
        let request = |valid| {
            Nbt::compound([
                ("encoded_request", wanted.clone()),
                ("encoded_target_address", text("Shop")),
                ("target_offset", ints(&[-9, 0, 0])),
                ("target_dim", text("minecraft:overworld")),
                ("is_valid", Nbt::Byte(valid)),
            ])
        };
        let cloth = |valid| {
            let data = read_as(
                Block::RedTableCloth,
                vec![
                    ("Items", Nbt::List(vec![stack("minecraft:cake", 1)])),
                    ("Facing", Nbt::Int(3)),
                    ("OwnerUUID", ints(&[1, 2, 3, 4])),
                    ("Filter", stack("minecraft:emerald", 1)),
                    ("FilterAmount", Nbt::Int(5)),
                    ("RequestData", request(valid)),
                ],
            );
            assert_eq!(items(&data), []);
            match data.get("ClothState") {
                Some(Nbt::List(l)) if l.len() == 1 => {
                    assert_eq!(data.get("TableCloth"), l.first());
                    l[0].clone()
                }
                other => panic!("{other:?}"),
            }
        };
        let shop = cloth(1);
        let goods = Nbt::List(vec![stack("minecraft:cake", 1)]);
        assert_eq!(shop.get("Items"), Some(&goods));
        assert_eq!(shop.get("Price"), Some(&stack("minecraft:emerald", 1)));
        assert_eq!(shop.get("PriceCount"), Some(&Nbt::Int(5)));
        let sells = shop.get("Shop").unwrap();
        assert_eq!(sells.get("Address"), Some(&text("Shop")));
        assert_eq!(sells.get("Ticker"), Some(&ints(&[-9, 0, 0])));
        assert_eq!(sells.get("Owner"), Some(&ints(&[1, 2, 3, 4])));
        assert!(format!("{:?}", sells.get("Order")).contains("minecraft:diamond"));
        assert_eq!(cloth(0).get("Shop"), None);
    }

    #[test]
    fn a_ticker_keeps_what_it_was_paid() {
        let gem = || stack("minecraft:emerald", 40);
        let data = read_as(
            Block::StockTicker,
            vec![
                ("Freq", ints(&[5, 6, 7, 8])),
                ("ReceivedPayments", handler(27, vec![at(4, gem())])),
                (
                    "Categories",
                    Nbt::List(vec![stack("create:filter", 1), Nbt::compound([])]),
                ),
                ("PreviousAddress", text("Base")),
            ],
        );
        let Some(Nbt::List(own)) = data.get("StockTicker") else {
            panic!("{data:?}");
        };
        assert_eq!(own[0].get("Freq"), Some(&ints(&[5, 6, 7, 8])));
        assert_eq!(
            own[0].get("ReceivedPayments"),
            Some(&Nbt::List(vec![gem()]))
        );
        let categories = Nbt::List(vec![stack("create:filter", 1), Nbt::compound([])]);
        assert_eq!(own[0].get("Categories"), Some(&categories));
        assert_eq!(own[0].get("PreviousAddress"), Some(&text("Base")));
    }

    #[test]
    fn a_packager_keeps_its_boxes_and_a_wheel_what_it_crushes() {
        let parcel = |n| stack("create:box", n);
        let queued = Nbt::compound([("item_stack", parcel(1)), ("count", Nbt::Int(2))]);
        let data = read_as(
            Block::Packager,
            vec![
                ("SignAddress", text("Home")),
                ("Active", Nbt::Byte(1)),
                ("AnimationTicks", Nbt::Int(3)),
                ("AnimationInward", Nbt::Byte(0)),
                ("HeldBox", parcel(1)),
                ("QueuedExitingPackages", Nbt::List(vec![queued])),
            ],
        );
        let kept = || vec![("Address", text("")), ("Item", parcel(1))];
        let mut twice = kept();
        twice.push(("Count", ints(&[2])));
        let own = Nbt::compound([
            ("State", ints(&[1, 3, 0, 0])),
            ("SignAddress", text("Home")),
            ("HeldBox", Nbt::compound(kept())),
            (
                "QueuedExitingPackages",
                Nbt::List(vec![Nbt::compound(twice)]),
            ),
        ]);
        assert_eq!(data.get("Packager"), Some(&Nbt::List(vec![own])));
        let mut inside = handler(22, vec![at(1, stack("minecraft:diamond", 6))]);
        if let Nbt::Compound(c) = &mut inside {
            c.insert("ProcessingTime".into(), Nbt::Float(20f32.to_bits()));
            c.insert("AppliedRecipe".into(), Nbt::Byte(1));
        }
        let data = read_as(Block::CrushingWheelController, vec![("Inventory", inside)]);
        let state = data.get("CrusherState").unwrap();
        assert_eq!(state.get("Remaining"), Some(&Nbt::Float(20f32.to_bits())));
        assert!(format!("{state:?}").contains("minecraft:diamond"));
    }

    #[test]
    fn a_toolbox_keeps_its_compartments_and_its_name() {
        let gem = |n| stack("minecraft:diamond", n);
        let mut inside = handler(32, vec![at(31, gem(12))]);
        if let Nbt::Compound(c) = &mut inside {
            let kinds = vec![gem(1), Nbt::compound([])];
            c.insert("Compartments".into(), Nbt::List(kinds));
        }
        let data = read_as(
            Block::BrownToolbox,
            vec![("Inventory", inside), ("UniqueId", ints(&[1, 2, 3, 4]))],
        );
        assert_eq!(items(&data), [slot(31, gem(12))]);
        let Some(Nbt::List(kinds)) = data.get("Compartments") else {
            panic!("{data:?}");
        };
        assert_eq!(kinds[0], gem(1));
        assert_eq!(data.get("UniqueId"), Some(&ints(&[1, 2, 3, 4])));
    }

    fn made(id: &str, components: Vec<(&str, Nbt)>) -> Nbt {
        with(
            stack(id, 1),
            vec![("components", Nbt::compound(components))],
        )
    }

    /// An addon may register components under Create's name: what it keeps there stays, also in a box
    /// or a shell in a block.
    #[test]
    fn what_an_addon_keeps_under_create_s_name_stays_on_a_stack_in_a_box() {
        let java = made(
            "create:filter",
            vec![
                ("create:filter_items_blacklist", Nbt::Byte(1)),
                ("create:mymod_charge", Nbt::Int(7)),
                ("create:schematic_hash", Nbt::Int(1)),
                ("create:clipboard_mymod", Nbt::Int(1)),
            ],
        );
        let own = Nbt::compound([("create:filter_items_blacklist", Nbt::Byte(1))]);
        let want = made(
            "create:filter",
            vec![("create:mymod_charge", Nbt::Int(7)), (CUSTOM, own)],
        );
        let inside = |stack: &Nbt| {
            let slot = Nbt::compound([("item", stack.clone()), ("slot", Nbt::Int(3))]);
            made(
                "minecraft:shulker_box",
                vec![(HOLDS[0], Nbt::List(vec![slot]))],
            )
        };
        let held = vec![at(0, java.clone()), at(1, inside(&java))];
        let data = read_as(Block::ItemVault, vec![("Inventory", handler(20, held))]);
        assert_eq!(
            items(&data),
            [slot(0, want.clone()), slot(1, inside(&want))]
        );
    }

    #[test]
    fn a_larger_vault_fills_its_free_slots_and_drops_the_rest() {
        let gems = |n| stack("minecraft:diamond", n);
        let full = (0..25).filter(|n| *n != 7).map(|n| at(n, gems(n + 1)));
        let held = |size, more: Vec<Nbt>| {
            let all = full.clone().chain(more).collect();
            read_as(Block::ItemVault, vec![("Inventory", handler(size, all))])
        };
        let read = held(25, vec![at(25, gems(64)), at(9999, gems(64))]);
        let own = |n: i32| slot(n as i8, gems(if n == 7 { 21 } else { n + 1 }));
        assert_eq!(items(&read), (0..20).map(own).collect::<Vec<_>>());
        let spilt = Nbt::List((22..26).map(gems).collect());
        assert_eq!(read.get(SPILL), Some(&spilt));
        assert_eq!(held(20, vec![]).get(SPILL), None);
        // More than `vaultCapacity` can be is no vault's.
        let Some(Nbt::List(spilt)) = held(i32::MAX, vec![at(9999, gems(64))]).get(SPILL).cloned()
        else {
            panic!()
        };
        assert_eq!(spilt.len(), 4);
    }

    #[test]
    fn a_placed_backtank_keeps_what_its_item_had_but_its_air() {
        let java = || {
            Nbt::compound([
                ("create:banktank_air", Nbt::Int(900)),
                ("minecraft:custom_name", text("\"Lungs\"")),
                (
                    "minecraft:enchantments",
                    Nbt::compound([("create:capacity", Nbt::Int(3))]),
                ),
            ])
        };
        let want = {
            let Nbt::Compound(mut c) = java() else {
                panic!()
            };
            c.remove("create:banktank_air");
            Nbt::Compound(c)
        };
        for key in ["Components", "components"] {
            let read = read_as(
                Block::CopperBacktank,
                vec![("Air", Nbt::Int(700)), (key, java())],
            );
            assert_eq!(read.get("components"), Some(&want), "{key}");
            assert_eq!(read.get("Air"), Some(&Nbt::Int(700)));
        }
        let plain = Nbt::compound([("create:banktank_air", Nbt::Int(900))]);
        let read = read_as(Block::NetheriteBacktank, vec![("Components", plain)]);
        assert_eq!(read.get("components"), None);
        let read = read_as(Block::CopperBacktank, vec![("CustomName", text("Old"))]);
        let name = read.get("components").and_then(|c| c.get(NAME));
        assert_eq!(name, Some(&text("Old")));
    }

    #[test]
    fn a_creative_tank_keeps_its_potion() {
        let components = Nbt::compound([
            ("create:potion_fluid_bottle_type", text("splash")),
            ("minecraft:potion_contents", Nbt::compound([])),
        ]);
        let fluid = tank("create:potion", 8000).get("Fluid").unwrap().clone();
        let fluid = with(fluid, vec![("components", components)]);
        let content = Nbt::compound([("Fluid", fluid)]);
        let read = read_as(
            Block::CreativeFluidTank,
            vec![("TankContent", content), ("Window", Nbt::Byte(0))],
        );
        let own = read.get("CreativeTank").unwrap();
        let name = own.get("FluidName").unwrap();
        assert_eq!(name.get("id"), Some(&text("minecraft:splash_potion")));
        assert_eq!(own.get("Window"), Some(&Nbt::Byte(0)));
        let water = vec![("TankContent", tank("minecraft:water", 8000))];
        let read = read_as(Block::CreativeFluidTank, water);
        let own = read.get("CreativeTank").and_then(|t| t.get("FluidName"));
        assert_eq!(own, Some(&text("minecraft:water")));
    }

    #[test]
    fn a_named_toolbox_and_clipboard_have_their_name_as_this_game_writes_it() {
        let this_game = |item: Nbt, _: bool| {
            let Nbt::Compound(mut item) = item else {
                return None;
            };
            if let Some(Nbt::Compound(c)) = item.get_mut("components")
                && let Some(Nbt::String(name)) = c.get_mut(NAME)
            {
                *name = name.trim_matches('"').to_owned();
            }
            Some(Nbt::Compound(item))
        };
        let as_here = |block, fields: Vec<(&str, Nbt)>| {
            let mut data = Nbt::compound(fields);
            read(block, &mut data, &this_game);
            data
        };
        let held = |more: Vec<(&'static str, Nbt)>| {
            Nbt::compound([(NAME, text("\"Mine\""))].into_iter().chain(more))
        };
        let inside = Nbt::compound([
            ("Items", Nbt::List(vec![])),
            ("Compartments", Nbt::List(vec![Nbt::compound([])])),
        ]);
        let twice = ("create:toolbox_inventory", Nbt::List(vec![]));
        let read = as_here(
            Block::RedToolbox,
            vec![
                ("Inventory", inside),
                ("CustomName", text("\"Mine\"")),
                ("components", held(vec![twice])),
            ],
        );
        let own = Nbt::compound([(NAME, text("Mine"))]);
        assert_eq!(read.get("components"), Some(&own));
        let content = Nbt::compound([("read_only", Nbt::Byte(1))]);
        let content = ("create:clipboard_content", content);
        let read = as_here(
            Block::Clipboard,
            vec![("components", held(vec![content.clone()]))],
        );
        let own = Nbt::compound([
            (NAME, text("Mine")),
            (CUSTOM, Nbt::compound([content.clone()])),
        ]);
        let item = read.get("ClipboardItem").and_then(|i| i.get("components"));
        assert_eq!(item, Some(&own));
    }

    #[test]
    fn clipboards_of_before_shop_cloths_tuned_links_and_wands_keep_theirs() {
        let read = |id, components| {
            let read = item(&made(id, components), &as_is).unwrap();
            read.get("components").unwrap().clone()
        };
        let line = || Nbt::compound([("text", text("\"Dig\""))]);
        let pages = || Nbt::List(vec![Nbt::List(vec![line()])]);
        let old = read(
            "create:clipboard",
            vec![
                ("create:clipboard_pages", pages()),
                ("create:clipboard_type", text("editing")),
                ("create:clipboard_read_only", Nbt::compound([])),
                ("create:clipboard_previously_opened_page", Nbt::Int(2)),
            ],
        );
        let now = Nbt::compound([
            ("pages", pages()),
            ("type", text("editing")),
            ("read_only", Nbt::Byte(1)),
            ("previously_opened_page", Nbt::Int(2)),
        ]);
        let now = read("create:clipboard", vec![("create:clipboard_content", now)]);
        assert_eq!(old, now);
        assert!(
            old.get(CUSTOM)
                .unwrap()
                .get("create:clipboard_content")
                .is_some()
        );

        let wanted = Nbt::compound([
            ("item_stack", stack("minecraft:diamond", 1)),
            ("count", Nbt::Int(20)),
        ]);
        let entries = Nbt::compound([("entries", Nbt::List(vec![wanted]))]);
        let wanted = Nbt::compound([("ordered_stacks", entries)]);
        let shop = Nbt::compound([
            ("encoded_request", wanted.clone()),
            ("encoded_target_address", text("Shop")),
            ("target_offset", ints(&[9, 64, -3])),
            ("target_dim", text("minecraft:overworld")),
            ("is_valid", Nbt::Byte(0)),
        ]);
        let cloth = read(
            "create:red_table_cloth",
            vec![("create:auto_request_data", shop)],
        );
        let own = Nbt::compound([
            ("EncodedRequest", wanted),
            ("EncodedAddress", text("Shop")),
            ("TargetPos", ints(&[9, 64, -3])),
            ("TargetDim", text("minecraft:overworld")),
        ]);
        assert_eq!(cloth.get(CUSTOM).unwrap().get("AutoRequest"), Some(&own));
        assert_eq!(cloth.get(GLINT), Some(&Nbt::Byte(1)));

        let tuned = Nbt::compound([("Freq", ints(&[1, 2, 3, -1]))]);
        let link = read(
            "create:stock_link",
            vec![("minecraft:block_entity_data", tuned)],
        );
        let own = text("00000001-0000-0002-0000-0003ffffffff");
        assert_eq!(link.get(CUSTOM).unwrap().get("Freq"), Some(&own));

        let state = Nbt::compound([
            ("Name", text("minecraft:oak_log")),
            ("Properties", Nbt::compound([("axis", text("x"))])),
        ]);
        let wand = read(
            "create:handheld_worldshaper",
            vec![
                ("create:shaper_brush", text("sphere")),
                ("create:shaper_brush_params", ints(&[4, 0, 0])),
                ("create:shaper_block_used", state),
                ("create:shaper_tool", text("replace")),
                ("create:shaper_placement_options", text("attached")),
                ("create:placement_pattern", text("inversecheckered")),
            ],
        );
        let own = Nbt::compound([
            (worldshaper::BRUSH_KEY, text("sphere")),
            (worldshaper::PARAMS_KEY, ints(&[4, 0, 0])),
            (worldshaper::BLOCK_KEY, text("minecraft:oak_log[axis=x]")),
            (worldshaper::TOOL_KEY, text("replace")),
            (worldshaper::PLACEMENT_KEY, text("attached")),
            (worldshaper::PATTERN_KEY, text("inverse_checkered")),
        ]);
        assert_eq!(wand.get(CUSTOM), Some(&own));

        let mirror = Nbt::compound([("type", text("plane")), ("orientation_index", Nbt::Int(1))]);
        let wand = read(
            "create:wand_of_symmetry",
            vec![
                (symmetry::MIRROR_KEY, mirror.clone()),
                (symmetry::ENABLE_KEY, Nbt::Byte(1)),
            ],
        );
        let own = Nbt::compound([
            (symmetry::MIRROR_KEY, mirror),
            (symmetry::ENABLE_KEY, Nbt::Byte(1)),
        ]);
        assert_eq!(wand.get(CUSTOM), Some(&own));
    }

    #[test]
    fn a_table_keeps_its_schematics() {
        let schematic = made(
            "create:schematic",
            vec![("create:schematic_file", text("a.nbt"))],
        );
        let held = handler(
            2,
            vec![at(0, stack("create:empty_schematic", 5)), at(1, schematic)],
        );
        let read = read_as(Block::SchematicTable, vec![("Inventory", held)]);
        let file = Nbt::compound([("File", text("a.nbt"))]);
        let schematic = made("create:schematic", vec![(CUSTOM, file)]);
        assert_eq!(
            items(&read),
            [
                slot(0, stack("create:empty_schematic", 5)),
                slot(1, schematic)
            ]
        );
    }

    #[test]
    fn a_saw_s_filter_item_keeps_its_settings() {
        let deny = || vec![("create:filter_items_blacklist", Nbt::Byte(1))];
        let held = handler(10, vec![at(0, made("create:filter", deny()))]);
        let read = read_as(Block::MechanicalSaw, vec![("Inventory", held)]);
        let own = made("create:filter", vec![(CUSTOM, Nbt::compound(deny()))]);
        let items = read.get("Inventory").and_then(|i| i.get("Items"));
        assert_eq!(items, Some(&Nbt::List(vec![slot(0, own)])));
    }

    #[test]
    fn boxes_nested_as_deep_as_nbt_goes_are_read() {
        const MOST: usize = 512 / 4;
        for (id, key) in [
            ("minecraft:shulker_box", "minecraft:container"),
            ("create:cardboard_package_10x12", "create:package_contents"),
        ] {
            let boxes = (0..MOST).fold(stack("minecraft:diamond", 1), |inside, _| {
                let slot = Nbt::compound([("slot", Nbt::Int(0)), ("item", inside)]);
                made(id, vec![(key, Nbt::List(vec![slot]))])
            });
            let read = read_as(
                Block::ItemVault,
                vec![("Inventory", handler(1, vec![at(0, boxes)]))],
            );
            assert_eq!(items(&read).len(), 1, "{id}");
        }
    }

    #[test]
    fn a_box_already_unpacked_is_not_there_again() {
        let read = read_as(
            Block::Packager,
            vec![
                ("SignAddress", text("")),
                ("AnimationInward", Nbt::Byte(1)),
                ("AnimationTicks", Nbt::Int(12)),
                ("HeldBox", Nbt::Compound(Map::new())),
                ("InsertedBox", stack("create:cardboard_package_10x12", 1)),
            ],
        );
        let Some(Nbt::List(all)) = read.get("Packager") else {
            panic!("{read:?}")
        };
        assert!(all[0].get("HeldBox").is_none() && all[0].get("SlidingBox").is_none());
        assert!(read.get("InsertedBox").is_none());
    }

    #[test]
    fn a_filter_item_in_a_box_in_a_box_keeps_its_settings() {
        let filter = |components| made("create:filter", components);
        let deny = || vec![("create:filter_items_blacklist", Nbt::Byte(1))];
        let boxed = |inside: Nbt| {
            let slot = Nbt::compound([("slot", Nbt::Int(3)), ("item", inside)]);
            made(
                "minecraft:shulker_box",
                vec![("minecraft:container", Nbt::List(vec![slot]))],
            )
        };
        let bundled = |inside: Nbt| {
            made(
                "minecraft:bundle",
                vec![("minecraft:bundle_contents", Nbt::List(vec![inside]))],
            )
        };
        let held = handler(20, vec![at(0, boxed(bundled(filter(deny()))))]);
        let read = read_as(Block::ItemVault, vec![("Inventory", held)]);
        let own = filter(vec![(CUSTOM, Nbt::compound(deny()))]);
        assert_eq!(items(&read), [slot(0, boxed(bundled(own)))]);
    }

    #[test]
    fn a_cannon_keeps_its_fuel_and_its_options() {
        let options = Nbt::compound([
            ("replace_mode", Nbt::Int(3)),
            ("skip_missing", Nbt::Byte(1)),
            ("replace_block_entities", Nbt::Byte(0)),
        ]);
        let powder = || stack("minecraft:gunpowder", 30);
        let data = read_as(
            Block::Schematicannon,
            vec![
                ("Inventory", handler(5, vec![at(4, powder())])),
                ("RemainingFuel", Nbt::Int(100)),
                ("Options", options),
            ],
        );
        assert_eq!(items(&data), [slot(4, powder())]);
        let own = Nbt::compound([("Nums", ints(&[100, 3, 1, 0, 0, 0, 0]))]);
        assert_eq!(data.get("Schematicannon"), Some(&Nbt::List(vec![own])));
    }

    /// A schematicannon prints the settings a block saved, never what it held.
    #[test]
    fn an_ejector_keeps_what_it_has_in_the_air() {
        let up = |n| {
            Nbt::compound([
                ("Item", stack("minecraft:diamond", n)),
                ("Location", Nbt::Int(7)),
            ])
        };
        let of = |x: i32, launched: Vec<Nbt>| {
            let at = [3.5, 70.0, 0.75].map(|v: f64| Nbt::Double(v.to_bits()));
            let fields = vec![
                ("x", Nbt::Int(x)),
                ("y", Nbt::Int(70)),
                ("z", Nbt::Int(0)),
                ("HorizontalDistance", Nbt::Int(4)),
                ("VerticalDistance", Nbt::Int(0)),
                ("State", text("LAUNCHING")),
                ("LaunchedItems", Nbt::List(launched)),
                ("EarlyTarget", Nbt::List(at.to_vec())),
                ("EarlyTargetPos", ints(&[3, 70, 0])),
                ("EarlyTargetTime", Nbt::Float(5f32.to_bits())),
            ];
            read_as(Block::WeightedEjector, fields)
        };
        let none = Nbt::compound([("Location", Nbt::Int(2))]);
        let data = of(0, vec![up(5), none, Nbt::Int(1), up(70)]);
        let state = data.get("EjectorState").unwrap();
        let want = [0, 0, 0, 4, 0, 1, 0, 0, 0, 7, 5, 7, 64, 7, 6];
        assert_eq!(state.get("v"), Some(&ints(&want)));
        let item = |n| stack("minecraft:diamond", n);
        let flying = Nbt::List(vec![item(5), item(70), item(70)]);
        assert_eq!(state.get("flying"), Some(&flying));
        assert!(data.get("LaunchedItems").is_none());
        let early = state.get("early").unwrap();
        assert_eq!(early.get("pos"), Some(&ints(&[3, 70, 0])));
        let far = of(9000, vec![up(5)]);
        assert!(far.get("EjectorState").unwrap().get("early").is_none());
    }

    #[test]
    fn a_crafter_keeps_the_grid_it_is_at_work_on() {
        let deny = || Nbt::compound([("create:filter_items_blacklist", Nbt::Byte(1))]);
        let cell =
            |x, item| Nbt::compound([("x", Nbt::Int(x)), ("y", Nbt::Int(0)), ("item", item)]);
        let filter = |components| with(stack("create:filter", 1), vec![("components", components)]);
        let grid = vec![
            cell(0, stack("minecraft:diamond", 1)),
            cell(1, Nbt::compound([])),
            cell(-1, filter(deny())),
        ];
        let grouped = Nbt::compound([("Grid", Nbt::List(grid))]);
        let fields = vec![("GroupedItems", grouped), ("Phase", text("CRAFTING"))];
        let data = read_as(Block::MechanicalCrafter, fields);
        let own = Nbt::compound([(CUSTOM, deny())]);
        let want = vec![
            cell(0, stack("minecraft:diamond", 1)),
            cell(-1, filter(own)),
        ];
        let grouped = data.get("GroupedItems").unwrap();
        assert_eq!(grouped.get("Grid"), Some(&Nbt::List(want)));
        assert_eq!(data.get("Phase"), Some(&text("CRAFTING")));
    }

    #[test]
    fn a_tunnel_goes_on_sending_its_stack_where_it_was_going() {
        let to = |x, face| Nbt::compound([("Pos", ints(&[x, 70, 0])), ("Face", Nbt::Int(face))]);
        let fields = vec![
            ("StackToDistribute", stack("minecraft:diamond", 8)),
            ("Targets", Nbt::List(vec![to(1, 3), to(2, 9), Nbt::Int(4)])),
            ("FilteredTargets", Nbt::List(vec![to(3, 2)])),
            ("DistributionProgress", Nbt::Float(6f32.to_bits())),
            ("PreviousIndex", Nbt::Int(2)),
        ];
        let data = read_as(Block::BrassTunnel, fields);
        let own = data.get("BrassTunnel").unwrap();
        assert_eq!(own.get("Targets"), Some(&ints(&[1, 70, 0, 3])));
        assert_eq!(own.get("FilteredTargets"), Some(&ints(&[3, 70, 0, 2])));
        assert_eq!(own.get("DistributionProgress"), Some(&Nbt::Int(6)));
        assert_eq!(own.get("PreviousIndex"), Some(&Nbt::Int(2)));
    }

    #[test]
    fn a_cannon_s_blocks_in_flight_land_and_what_has_no_block_comes_back() {
        let state = |name: &str, props: &[(&str, &str)]| {
            let props = props.iter().map(|(k, v)| (*k, text(v)));
            Nbt::compound([("Name", text(name)), ("Properties", Nbt::compound(props))])
        };
        let shot = |item: Nbt, more: Vec<(&str, Nbt)>| {
            let mut all = vec![
                ("TotalTicks", Nbt::Int(40)),
                ("TicksLeft", Nbt::Int(12)),
                ("Stack", item),
                ("Target", ints(&[5, 71, 6])),
            ];
            all.extend(more);
            Nbt::compound(all)
        };
        let belt = |slope, part, facing, casings| {
            let props = [("slope", slope), ("part", part), ("facing", facing)];
            let more = vec![
                ("BlockState", state("create:belt", &props)),
                ("Length", Nbt::Int(i32::MAX)),
                ("Casing", ints(casings)),
            ];
            shot(stack("create:belt_connector", 1), more)
        };
        let stone = ("BlockState", state("minecraft:stone", &[]));
        let deny = || Nbt::compound([("create:filter_items_blacklist", Nbt::Byte(1))]);
        let filter = |own| with(stack("create:filter", 1), vec![("components", own)]);
        let hatch = vec![
            ("BlockState", state("create:item_hatch", &[])),
            ("Data", Nbt::compound([("Filter", filter(deny()))])),
        ];
        let flying = vec![
            shot(stack("minecraft:stone", 1), vec![stone]),
            belt("upward", "end", "east", &[0, 2, 0]),
            belt("horizontal", "start", "west", &[0, 2, 0]),
            belt("horizontal", "start", "west", &[0; 1000]),
            shot(stack("create:item_hatch", 1), hatch),
            shot(
                stack("minecraft:armor_stand", 1),
                vec![("Entity", Nbt::compound([]))],
            ),
            Nbt::Int(3),
        ];
        let fields = vec![
            ("Options", Nbt::compound([("replace_mode", Nbt::Int(3))])),
            ("State", text("RUNNING")),
            ("Status", text("placing")),
            ("AmountPlaced", Nbt::Int(12)),
            ("AmountToPlace", Nbt::Int(30)),
            ("FlyingBlocks", Nbt::List(flying)),
        ];
        let data = read_as(Block::Schematicannon, fields);
        let Some(Nbt::List(own)) = data.get("Schematicannon") else {
            panic!("{data:?}");
        };
        assert_eq!(own[0].get("Nums"), Some(&ints(&[0, 3, 0, 0, 12, 30, 0])));
        assert_eq!(own[0].get("State"), Some(&text("RUNNING")));
        let Some(Nbt::List(flying)) = own[0].get("FlyingBlocks") else {
            panic!("{own:?}");
        };
        assert_eq!(flying.len(), 5);
        assert_eq!(flying[0].get("Target"), Some(&ints(&[5, 71, 6, 12, 40])));
        assert_eq!(flying[0].get("BlockState"), Some(&text("minecraft:stone")));
        let held = Nbt::compound([("id", text("minecraft:stone")), ("count", Nbt::Long(1))]);
        assert_eq!(flying[0].get("Stack"), Some(&held));
        assert_eq!(flying[1].get("BeltTo"), Some(&ints(&[3, 69, 6])));
        assert_eq!(flying[2].get("BeltTo"), Some(&ints(&[3, 71, 6])));
        assert_eq!(flying[3].get("BeltTo"), Some(&ints(&[-250, 71, 6])));
        assert_eq!(flying[3].get("Casing"), Some(&ints(&[0; LONGEST_BELT])));
        let own = flying[4].get("Data").and_then(|d| d.get("HatchFilter"));
        assert_eq!(own, Some(&filter(Nbt::compound([(CUSTOM, deny())]))));
        let back = Nbt::List(vec![stack("minecraft:armor_stand", 1)]);
        assert_eq!(data.get(SPILL), Some(&back));
    }

    #[test]
    fn a_shopping_list_and_the_settings_on_a_clipboard_are_kept() {
        let component = |id, name: &str, value: Nbt| {
            let of = Nbt::compound([(name, value)]);
            let read = item(&with(stack(id, 1), vec![("components", of)]), &as_is).unwrap();
            read.get("components").and_then(|c| c.get(CUSTOM)).cloned()
        };
        let bought = |n, cloth| Nbt::compound([("first", Nbt::Int(n)), ("second", cloth)]);
        let list = Nbt::compound([
            (
                "purchases",
                Nbt::List(vec![
                    bought(3, ints(&[4, 70, 5])),
                    bought(-3, ints(&[4, 70, 5])),
                    bought(1, text("x")),
                ]),
            ),
            ("shop_owner", ints(&[1, 2, 3, 4])),
            ("shop_network", ints(&[5, 6, 7, 8])),
        ]);
        let own = component("create:shopping_list", "create:shopping_list", list).unwrap();
        let cloth = Nbt::compound([("pos", ints(&[4, 70, 5])), ("amount", Nbt::Int(3))]);
        let own = own.get("create:shopping_list").unwrap();
        assert_eq!(own.get("purchases"), Some(&Nbt::List(vec![cloth])));
        assert_eq!(own.get("shop_network"), Some(&ints(&[5, 6, 7, 8])));

        let deny = || Nbt::compound([("create:filter_items_blacklist", Nbt::Byte(1))]);
        let filter = |own| with(stack("create:filter", 1), vec![("components", own)]);
        let settings = |filter: Nbt| {
            let filtering = [
                ("Value", Nbt::Int(16)),
                ("Row", Nbt::Int(0)),
                ("Filter", filter.clone()),
            ];
            let frequencies = Nbt::compound([("First", filter.clone()), ("Last", filter)]);
            let speed = Nbt::compound([("Value", Nbt::Int(32)), ("Row", Nbt::Int(1))]);
            Nbt::compound([
                ("Filtering", Nbt::compound(filtering)),
                ("Frequencies", frequencies),
                ("Speed", speed),
            ])
        };
        let want = settings(filter(Nbt::compound([(CUSTOM, deny())])));
        let content = || {
            Nbt::compound([
                ("type", text("editing")),
                (COPIED, settings(filter(deny()))),
            ])
        };
        for own in [
            component("create:clipboard", CLIPBOARD, content()),
            component(
                "create:clipboard",
                "create:clipboard_copied_values",
                settings(filter(deny())),
            ),
        ] {
            let own = own.unwrap();
            assert_eq!(own.get(CLIPBOARD).unwrap().get(COPIED), Some(&want));
        }
        let placed = Nbt::compound([(CLIPBOARD, content())]);
        let data = read_as(Block::Clipboard, vec![("components", placed.clone())]);
        let own = data
            .get("ClipboardItem")
            .and_then(|i| i.get("components")?.get(CUSTOM));
        assert_eq!(
            own.unwrap().get(CLIPBOARD).unwrap().get(COPIED),
            Some(&want)
        );
        let mut print = Nbt::compound([("components", placed)]);
        filters(Block::Clipboard, &mut print, &as_is);
        schematic_java::adopt(Block::Clipboard, &mut print);
        assert!(!format!("{:?}", print.get("ClipboardItem")).contains(COPIED));
    }

    #[test]
    fn a_carried_stack_is_read_once_and_keeps_what_isn_t_read() {
        let deny = || ("create:filter_items_blacklist", Nbt::Byte(1));
        let other = || ("create:of_an_addon", text("kept"));
        let own = || (CUSTOM, Nbt::compound([deny()]));
        let slot = |more| {
            let inside = Nbt::compound([("id", text("create:filter")), ("components", more)]);
            Nbt::compound([("slot", Nbt::Int(2)), ("item", inside)])
        };
        let boxed = |more| ("minecraft:container", Nbt::List(vec![slot(more)]));
        let java = Nbt::compound([deny(), other(), boxed(Nbt::compound([deny()]))]);
        let want = Nbt::compound([own(), other(), boxed(Nbt::compound([own()]))]);
        assert_eq!(carried(&java, &as_is), Some(want.clone()));
        assert_eq!(carried(&want, &as_is), None);
        assert_eq!(carried(&text("no components"), &as_is), None);
    }

    #[test]
    fn a_minecart_s_structure_stays_in_its_item() {
        let blocks = Nbt::compound([("Blocks", Nbt::compound([("Palette", Nbt::Int(1))]))]);
        let all = Nbt::compound([(mounted::DATA_KEY, blocks)]);
        let cart = with(
            stack("create:minecart_contraption", 1),
            vec![("components", all.clone())],
        );
        let vault = vec![("Inventory", handler(20, vec![at(3, cart)]))];
        let data = read_as(Block::ItemVault, vault);
        let Some(Nbt::List(items)) = data.get("Items") else {
            panic!("{data:?}")
        };
        assert_eq!(items[0].get("components"), Some(&all));
    }

    #[test]
    fn a_network_keeps_its_owner_its_lock_and_what_is_promised() {
        let promised = |id: &str, count| {
            Nbt::compound([
                ("ticks_existed", Nbt::Int(70)),
                (
                    "promised_stack",
                    Nbt::compound([("item_stack", stack(id, 1)), ("count", count)]),
                ),
            ])
        };
        let link = Nbt::compound([
            ("Pos", ints(&[1, 2, 3])),
            ("Dim", text("minecraft:the_nether")),
        ]);
        let promises = vec![
            promised("minecraft:diamond", Nbt::Int(640)),
            promised("nomod:gone", Nbt::Int(3)),
            promised("minecraft:diamond", text("many")),
            Nbt::Int(7),
        ];
        let network = Nbt::compound([
            ("Id", ints(&[1, 2, 3, 4])),
            ("Promises", Nbt::compound([("List", Nbt::List(promises))])),
            ("Links", Nbt::List(vec![link.clone()])),
            ("Owner", ints(&[5, 6, 7, 8])),
            ("Locked", Nbt::Byte(1)),
        ]);
        let bad = Nbt::compound([("Links", Nbt::Int(1))]);
        let bare = Nbt::compound([("Id", ints(&[9])), ("Promises", Nbt::Int(1))]);
        let saved = Nbt::List(vec![network, bad, Nbt::Byte(1), bare]);
        let here = |item: Nbt, _| (item.get("id") != Some(&text("nomod:gone"))).then_some(item);
        let read = networks(&Nbt::compound([("LogisticsNetworks", saved)]), &here);
        let Some(Nbt::List(all)) = read.get("LogisticsNetworks") else {
            panic!("{read:?}");
        };
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].get("Id"), Some(&ints(&[1, 2, 3, 4])));
        assert_eq!(all[0].get("Owner"), Some(&ints(&[5, 6, 7, 8])));
        assert_eq!(all[0].get("Locked"), Some(&ints(&[1])));
        assert_eq!(all[0].get("Links"), Some(&Nbt::List(vec![link])));
        let Some(Nbt::List(kept)) = all[0].get("Promises").and_then(|p| p.get("List")) else {
            panic!("{all:?}");
        };
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].get("ticks_existed"), Some(&ints(&[70])));
        let stack = kept[0].get("promised_stack").unwrap();
        assert_eq!(stack.get("count"), Some(&ints(&[640])));
        assert_eq!(all[1].get("Locked"), None);
        for data in [
            Nbt::Int(1),
            Nbt::compound([("LogisticsNetworks", Nbt::Int(1))]),
        ] {
            let none = Nbt::compound([("LogisticsNetworks", Nbt::List(vec![]))]);
            assert_eq!(networks(&data, &here), none);
        }
    }

    #[test]
    fn a_print_reads_no_contents() {
        let diamonds = || stack("minecraft:diamond", 5);
        let data = || {
            Nbt::compound([
                ("Inventory", handler(20, vec![at(0, diamonds())])),
                ("HeldItem", transported(diamonds(), 0.5, 1)),
                ("Item", diamonds()),
                ("InputItems", handler(9, vec![at(0, diamonds())])),
                ("TankContent", tank("minecraft:lava", 4000)),
                ("Window", Nbt::Byte(1)),
                ("Mode", text("USE")),
                ("State", text("WAITING")),
            ])
        };
        for block in [
            Block::ItemVault,
            Block::Depot,
            Block::Basin,
            Block::Chute,
            Block::FluidTank,
            Block::Deployer,
        ] {
            let mut print = data();
            let was = print.clone();
            filters(block, &mut print, &as_is);
            schematic_java::adopt(block, &mut print);
            let Nbt::Compound(print) = print else {
                unreachable!()
            };
            for (key, value) in print.iter().filter(|(k, _)| was.get(k).is_none()) {
                let text = format!("{value:?}");
                assert!(
                    !text.contains("diamond") && !text.contains("lava"),
                    "{block:?} {key}"
                );
            }
            assert!(!print.contains_key("Items"), "{block:?}");
        }
    }

    #[test]
    fn broken_data_is_left_out() {
        let odd = [
            Nbt::Int(1),
            text("x"),
            Nbt::List(vec![Nbt::Int(1)]),
            Nbt::compound([("Items", Nbt::Int(3))]),
            Nbt::compound([("Items", Nbt::List(vec![text("x")]))]),
        ];
        let keys = [
            "Inventory",
            "HeldItem",
            "OutputBuffer",
            "Incoming",
            "InputItems",
            "InputTanks",
            "TankContent",
            "Tank",
            "Tanks",
            "Offset",
            "Item",
            "Items",
            "StackToDistribute",
            "Overflow",
            "HeldBox",
            "QueuedExitingPackages",
            "Target",
            "ReceivedPayments",
            "Categories",
            "RequestData",
            "Filter",
            "Filters",
            "CustomName",
            "State",
            "Phase",
            "SignAddress",
            "AddressFilter",
            "InteractionPoints",
            "Lid",
            "LaunchedItems",
            "EarlyTarget",
            "EarlyTargetPos",
            "GroupedItems",
            "Targets",
            "FlyingBlocks",
            "Options",
            "components",
        ];
        for value in &odd {
            for block in Block::ALL {
                let mut data = Nbt::compound(keys.map(|k| (k, value.clone())));
                read(block, &mut data, &as_is);
            }
        }
    }
}
