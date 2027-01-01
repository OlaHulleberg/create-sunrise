//! A moving structure as Java Create saves it (`Contraption.writeNBT` and its subclasses'), in a
//! minecart's item or an entity's `Contraption`: its blocks, each with its block entity's data and
//! what its mounted storage and its actor hold by now. [`crate::java_contents`] reads those on.

use crate::glue::Glue;
use crate::kinetics::Dir;
use crate::mounted::Mode;
use crate::schematic::Nbt;
use crate::schematic_java::place;
use crate::{Block, dye};
use std::collections::BTreeMap;

type Map = BTreeMap<String, Nbt>;
type At = [i32; 3];

/// How much farther than one block each a structure may reach: its blocks hang together.
const SLACK: i32 = 64;
/// The most slots a block's storage is read with.
pub const MOST_SLOTS: usize = 2048;
/// The most stacks a structure is read with, those in others too: a vault block has 20.
const MOST_STACKS: usize = 1 << 16;

/// Why a structure isn't read. Nothing of it is then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not what `writeNBT` writes, or nothing in it.
    Broken,
    /// More blocks than may move.
    TooMany(usize),
    /// A block farther off than a structure of so many can reach.
    TooFar(At),
    /// More stacks than are brought up to this game's at once.
    TooFull,
}

/// What a subclass writes of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `MountedContraption`, and what `MinecartContraptionItem` adds.
    Mounted {
        mode: Mode,
        initial: Option<Dir>,
    },
    Bearing {
        facing: Dir,
        sails: i32,
    },
    Stabilized {
        facing: Dir,
    },
    Clockwork {
        facing: Dir,
        offset: i32,
        minute: bool,
    },
    Piston {
        facing: Dir,
        initial: i32,
        extension: i32,
    },
    Gantry {
        facing: Dir,
    },
    Pulley {
        offset: i32,
    },
    Elevator {
        offset: i32,
        arrived: bool,
        /// `ColumnCoords`.
        column: (i32, i32, Dir),
        contact: i32,
        lowest: i32,
        highest: i32,
    },
    /// `CarriageContraption`; its fronts first.
    Carriage {
        assembly: Dir,
        controls: [bool; 2],
        conductors: [bool; 2],
        seats: Vec<(At, [bool; 2])>,
    },
    /// An addon's.
    Other,
}

/// One block: its state as `NbtUtils.writeBlockState` has it, and `StructureBlockInfo.nbt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub state: Nbt,
    data: Option<Map>,
}

/// `MovementContext.writeToNBT`, but for how it was moving.
#[derive(Clone, Debug, PartialEq)]
pub struct Actor {
    pub at: At,
    pub stalled: bool,
    pub data: Nbt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Contraption {
    pub kind: Kind,
    pub blocks: BTreeMap<At, Part>,
    pub glue: Vec<Glue>,
    pub seats: Vec<At>,
    /// Who sits in which of `seats`.
    pub passengers: Vec<([i32; 4], usize)>,
    /// The structures its stabilized bearings hold, by entity: the bearing and its face.
    pub held: Vec<([i32; 4], At, Dir)>,
    pub actors: Vec<Actor>,
    /// The stacks whose kind of actor is off; an empty one is all.
    pub off: Vec<Nbt>,
    pub interactors: Vec<At>,
    pub anchor: At,
    pub stalled: bool,
    pub bounds: Option<[f32; 6]>,
    /// Which block leads the multiblock each of its blocks is of.
    controllers: BTreeMap<At, At>,
    stores: BTreeMap<At, Nbt>,
}

/// What a block held, as [`crate::java_contents::read`] takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub data: Nbt,
    /// The mounted storage of a block that is none of Create's: how many slots, and its stacks
    /// with their `Slot`. The `Items` of `data` are gone then.
    pub slots: Option<(usize, Vec<Nbt>)>,
}

impl Contraption {
    /// `Contraption.fromNBT`, of up to `most` blocks.
    pub fn read(tag: &Nbt, most: usize) -> Result<Contraption, Refused> {
        let blocks = blocks(tag, most)?;
        let reach = (blocks.len() as i32).saturating_add(SLACK);
        let near = |at: &At| at.iter().all(|v| v.unsigned_abs() <= reach.unsigned_abs());
        if let Some(far) = blocks.keys().find(|at| !near(at)) {
            return Err(Refused::TooFar(*far));
        }
        let stores = stores(tag);
        let held = blocks.values().filter_map(|b| b.data.as_ref());
        let held = held.flat_map(Map::values).chain(stores.values());
        if held.map(stacks).sum::<usize>() > MOST_STACKS {
            return Err(Refused::TooFull);
        }
        let glue = list(tag, "Superglue").filter_map(glue);
        let glue = glue.filter(|g| near(&g.min) && near(&g.max)).collect();
        let positions = |key: &str| {
            let at = |c: &Nbt| c.get("Pos").and_then(place).or_else(|| place(c));
            list(tag, key).filter_map(at).collect::<Vec<_>>()
        };
        let mut controllers = BTreeMap::new();
        for multiblock in list(tag, "CapturedMultiblocks") {
            let Some(controller) = multiblock.get("Controller").and_then(place) else {
                continue;
            };
            for part in list(multiblock, "Parts") {
                let at = part.get("Pos").and_then(place).or_else(|| place(part));
                controllers.extend(at.map(|at| (at, controller)));
            }
        }
        Ok(Contraption {
            kind: kind(tag),
            glue,
            seats: positions("Seats"),
            passengers: list(tag, "Passengers")
                .filter_map(|p| {
                    let seat = usize::try_from(int(p, "Seat")).ok()?;
                    Some((uuid(p.get("Id")?)?, seat))
                })
                .collect(),
            held: list(tag, "SubContraptions")
                .filter_map(|s| {
                    let on = s.get("Location")?;
                    let at = on.get("Pos").and_then(place)?;
                    Some((uuid(s.get("Id")?)?, at, side(on, "Face")))
                })
                .collect(),
            actors: list(tag, "Actors")
                .filter_map(|a| {
                    Some(Actor {
                        at: a.get("Pos").and_then(place)?,
                        stalled: flag(a, "Stall"),
                        data: a.get("Data").cloned().unwrap_or_else(empty),
                    })
                })
                .collect(),
            off: list(tag, "DisabledActors").cloned().collect(),
            interactors: positions("Interactors"),
            anchor: tag.get("Anchor").and_then(place).unwrap_or_default(),
            stalled: flag(tag, "Stalled"),
            bounds: bounds(tag),
            controllers,
            stores,
            blocks,
        })
    }

    /// The block that leads the vault or tank the one at `at` is of: itself alone.
    pub fn controller(&self, at: At) -> At {
        self.controllers.get(&at).copied().unwrap_or(at)
    }

    /// The data of the block at `at`, `block` if it is Create's or acts as one: its storage's items
    /// or fluid (`MountedStorageManager.unmount`) and what its actor has in hand
    /// (`DeployerMovementBehaviour.writeExtraData`) are in it once, in place of what the block had
    /// when it left the world.
    pub fn held(&self, at: At, block: Option<Block>) -> Option<Held> {
        let part = self.blocks.get(&at)?;
        let store = self.stores.get(&at);
        let mut slots = None;
        let mut data = match (&part.data, store) {
            (None, None) => return None,
            (data, _) => data.clone().unwrap_or_default(),
        };
        if let Some(store) = store {
            match block {
                Some(block) => stored(block, store, &mut data),
                None => {
                    slots = self::slots(store).map(|(size, items)| {
                        data.remove("Items");
                        (size, items)
                    });
                }
            }
        }
        if block == Some(Block::Deployer)
            && let Some(hand) = (self.actors.iter().rev())
                .find(|a| a.at == at)
                .and_then(|a| a.data.get("HeldItem"))
        {
            data.insert("HeldItem".into(), hand.clone());
        }
        Some(Held {
            data: Nbt::Compound(data),
            slots,
        })
    }
}

fn empty() -> Nbt {
    Nbt::Compound(Map::new())
}

/// How many stacks, or what looks like one, are in `tag`.
fn stacks(tag: &Nbt) -> usize {
    match tag {
        Nbt::Compound(c) => {
            usize::from(c.contains_key("id")) + c.values().map(stacks).sum::<usize>()
        }
        Nbt::List(l) => l.iter().map(stacks).sum(),
        _ => 0,
    }
}

/// `NBTHelper.iterateCompoundList`.
fn list<'a>(tag: &'a Nbt, key: &str) -> impl Iterator<Item = &'a Nbt> + use<'a> {
    let list = match tag.get(key) {
        Some(Nbt::List(l)) => &l[..],
        _ => &[],
    };
    list.iter().filter(|e| matches!(e, Nbt::Compound(_)))
}

fn int(tag: &Nbt, key: &str) -> i32 {
    tag.get(key).and_then(Nbt::int).unwrap_or(0)
}

fn flag(tag: &Nbt, key: &str) -> bool {
    int(tag, key) != 0
}

/// `Direction.from3DDataValue`, or a direction's name (`NBTHelper.writeEnum`).
fn side(tag: &Nbt, key: &str) -> Dir {
    named(tag, key).unwrap_or_else(|| Dir::ALL[int(tag, key).unsigned_abs() as usize % 6])
}

fn named(tag: &Nbt, key: &str) -> Option<Dir> {
    const NAMES: [&str; 6] = ["DOWN", "UP", "NORTH", "SOUTH", "WEST", "EAST"];
    let name = tag.get(key)?.text()?;
    let at = (NAMES.iter()).position(|n| n.eq_ignore_ascii_case(name))?;
    Some(Dir::ALL[at])
}

fn uuid(tag: &Nbt) -> Option<[i32; 4]> {
    match tag {
        Nbt::IntArray(v) => v.as_slice().try_into().ok(),
        _ => None,
    }
}

/// `BlockPos.of`.
fn packed(at: i64) -> At {
    [
        (at >> 38) as i32,
        (at << 52 >> 52) as i32,
        (at << 26 >> 38) as i32,
    ]
}

/// `readBlocksCompound`: over a palette, or from before there was one each with its state. The last
/// one at a place stands.
fn blocks(tag: &Nbt, most: usize) -> Result<BTreeMap<At, Part>, Refused> {
    let (palette, list) = match tag.get("Blocks") {
        Some(Nbt::List(list)) => (None, list),
        Some(c @ Nbt::Compound(_)) => match (c.get("Palette"), c.get("BlockList")) {
            (Some(Nbt::List(palette)), Some(Nbt::List(list))) => (Some(palette), list),
            _ => return Err(Refused::Broken),
        },
        _ => return Err(Refused::Broken),
    };
    // `MountedContraption.assemble` adds the cart's anchor to those that were counted.
    if list.len() > most.saturating_add(1) {
        return Err(Refused::TooMany(list.len()));
    }
    let read = |entry: &Nbt| {
        let at = match entry.get("Pos")? {
            Nbt::Long(at) => packed(*at),
            at => place(at)?,
        };
        let state = match palette {
            Some(palette) => palette.get(usize::try_from(entry.get("State")?.int()?).ok()?)?,
            None => entry.get("Block")?,
        };
        state.get("Name")?.text()?;
        let data = match entry.get("Data") {
            Some(Nbt::Compound(data)) => Some(data.clone()),
            None => None,
            Some(_) => return None,
        };
        let state = state.clone();
        Some((at, Part { state, data }))
    };
    let blocks: Option<BTreeMap<_, _>> = list.iter().map(read).collect();
    (blocks.filter(|b| !b.is_empty())).ok_or(Refused::Broken)
}

/// `SuperGlueEntity.readBoundingBox`: the blocks its box spans.
fn glue(tag: &Nbt) -> Option<Glue> {
    let corner = |key| Some(tag.get(key)?.doubles3());
    let (from, to) = (corner("From")?, corner("To")?);
    let edge = |i: usize, end: bool| {
        let v = if end {
            from[i].max(to[i]).ceil() - 1.0
        } else {
            from[i].min(to[i]).floor()
        };
        v as i32
    };
    let (min, max) = (
        [0, 1, 2].map(|i| edge(i, false)),
        [0, 1, 2].map(|i| edge(i, true)),
    );
    Some(Glue::span(min, max))
}

/// `NBTHelper.readAABB`.
fn bounds(tag: &Nbt) -> Option<[f32; 6]> {
    let Some(Nbt::List(l)) = tag.get("BoundsFront") else {
        return None;
    };
    let read = |v: &Nbt| match v {
        Nbt::Float(bits) => Some(f32::from_bits(*bits)).filter(|v| v.is_finite()),
        _ => None,
    };
    let all: Option<Vec<f32>> = l.iter().map(read).collect();
    all?.try_into().ok()
}

fn kind(tag: &Nbt) -> Kind {
    let facing = side(tag, "Facing");
    let name = tag.get("Type").and_then(Nbt::text).unwrap_or_default();
    match name.strip_prefix("create:").unwrap_or(name) {
        "mounted" => Kind::Mounted {
            mode: Mode::read(tag.get("RotationMode").and_then(Nbt::text).unwrap_or("")),
            initial: named(tag, "InitialOrientation"),
        },
        "bearing" => Kind::Bearing {
            facing,
            sails: int(tag, "Sails"),
        },
        "stabilized" => Kind::Stabilized { facing },
        "clockwork" => Kind::Clockwork {
            facing: side(tag, "facing"),
            offset: int(tag, "offset"),
            minute: tag.get("HandType").and_then(Nbt::text) == Some("MINUTE"),
        },
        "piston" => Kind::Piston {
            facing: side(tag, "Orientation"),
            initial: int(tag, "InitialLength"),
            extension: int(tag, "ExtensionLength"),
        },
        "gantry" => Kind::Gantry { facing },
        "pulley" => Kind::Pulley {
            offset: int(tag, "InitialOffset"),
        },
        "elevator" => {
            let none = empty();
            let column = tag.get("Column").unwrap_or(&none);
            Kind::Elevator {
                offset: int(tag, "InitialOffset"),
                arrived: flag(tag, "Arrived"),
                column: (int(column, "X"), int(column, "Z"), side(column, "Side")),
                contact: int(tag, "ContactY"),
                lowest: int(tag, "MinContactY"),
                highest: int(tag, "MaxContactY"),
            }
        }
        "carriage" => Kind::Carriage {
            assembly: side(tag, "AssemblyDirection"),
            controls: ["FrontControls", "BackControls"].map(|k| flag(tag, k)),
            conductors: ["FrontBlazeConductor", "BackBlazeConductor"].map(|k| flag(tag, k)),
            seats: list(tag, "ConductorSeats")
                .filter_map(|s| {
                    let at = s.get("Pos").and_then(place)?;
                    Some((at, ["Forward", "Backward"].map(|k| flag(s, k))))
                })
                .collect(),
        },
        _ => Kind::Other,
    }
}

/// `MountedStorageManager.read` and `readLegacy`: each block's storage as it is written.
fn stores(tag: &Nbt) -> BTreeMap<At, Nbt> {
    let of = |key: &str, at: &'static str, value: &'static str| {
        list(tag, key).filter_map(move |s| {
            let value = s.get(value).filter(|v| matches!(v, Nbt::Compound(_)))?;
            Some((s.get(at).and_then(place)?, value.clone()))
        })
    };
    (of("items", "pos", "storage").chain(of("fluids", "pos", "storage")))
        .chain(of("Storage", "Pos", "Data"))
        .chain(of("FluidStorage", "Pos", "Data"))
        .collect()
}

/// `CreateCodecs.ITEM_STACK_HANDLER`, or `ItemStackHandler.serializeNBT`.
fn slots(store: &Nbt) -> Option<(usize, Vec<Nbt>)> {
    let handler = store.get("value").unwrap_or(store);
    let size = |key: &str| {
        let size = usize::try_from(int(handler, key)).unwrap_or(0);
        size.min(MOST_SLOTS)
    };
    let in_slot = |slot: i32, stack: &Nbt| match stack {
        Nbt::Compound(stack) => {
            let mut stack = stack.clone();
            stack.insert("Slot".into(), Nbt::Int(slot));
            Some(Nbt::Compound(stack))
        }
        _ => None,
    };
    if let Some(Nbt::Compound(items)) = handler.get("items") {
        let items = items.iter();
        let items = items.filter_map(|(slot, stack)| in_slot(slot.parse().ok()?, stack));
        return Some((size("size"), items.collect()));
    }
    let items = list(handler, "Items");
    let items = items.filter_map(|s| in_slot(s.get("Slot")?.int()?, s));
    (handler.get("Size").is_some()).then(|| (size("Size"), items.collect()))
}

/// Puts `store` in the `data` of `block`, as the storage's `unmount` puts it in its block entity.
/// A creative one is the block's own setting.
fn stored(block: Block, store: &Nbt, data: &mut Map) {
    let handler = |(size, items): (usize, Vec<Nbt>)| {
        Nbt::compound([("Size", Nbt::Int(size as i32)), ("Items", Nbt::List(items))])
    };
    match block {
        Block::ItemVault => {
            data.extend(slots(store).map(|s| ("Inventory".to_owned(), handler(s))));
        }
        b if dye::is_toolbox(b) => {
            let value = store.get("value");
            let items = value.and_then(|v| v.get("items")).unwrap_or(store);
            let Some(mut read) = slots(items).map(handler) else {
                return;
            };
            let kinds = (data.get("Inventory").and_then(|i| i.get("Compartments")))
                .or_else(|| value.unwrap_or(store).get("filters"))
                .or_else(|| store.get("Compartments"))
                .cloned();
            if let Nbt::Compound(read) = &mut read {
                read.extend(kinds.map(|kinds| ("Compartments".to_owned(), kinds)));
            }
            data.insert("Inventory".into(), read);
        }
        Block::Depot => {
            let stack = match (store.get("value"), slots(store)) {
                (Some(stack), _) => stack.clone(),
                (None, Some((_, items))) => items.into_iter().next().unwrap_or_else(empty),
                (None, None) => return,
            };
            let was = data.remove("HeldItem");
            if stack.get("id").is_some() {
                // `DepotBlockEntity.setHeldItem`: a new stack at the old one's angle.
                let angle = was.map_or(180, |w| int(&w, "Angle"));
                let offset = (angle as f32 - 180.0) / (360.0 * 3.0);
                let held = [
                    ("Item", stack),
                    ("Pos", Nbt::Float(0.5f32.to_bits())),
                    ("Offset", Nbt::Float(offset.to_bits())),
                    ("Angle", Nbt::Int(angle)),
                    ("InDirection", Nbt::Int(1)),
                ];
                data.insert("HeldItem".into(), Nbt::compound(held));
            }
        }
        Block::FluidTank => {
            let content = match store.get("fluid") {
                Some(fluid) => Nbt::compound([("Fluid", fluid.clone())]),
                None => store.clone(),
            };
            data.insert("TankContent".into(), content);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::java_contents;

    const MOST: usize = 2048;

    fn text(s: &str) -> Nbt {
        Nbt::String(s.into())
    }

    fn pos(at: At) -> Nbt {
        Nbt::IntArray(at.to_vec())
    }

    fn long([x, y, z]: At) -> Nbt {
        let bits = |v: i32, n: u32| i64::from(v) & ((1 << n) - 1);
        Nbt::Long(bits(x, 26) << 38 | bits(z, 26) << 12 | bits(y, 12))
    }

    fn stack(id: &str, count: i32) -> Nbt {
        Nbt::compound([("id", text(id)), ("count", Nbt::Int(count))])
    }

    fn state(name: &str) -> Nbt {
        Nbt::compound([("Name", text(name))])
    }

    /// `writeBlocksCompound` of `list`, each block a state of its own.
    fn paletted(list: &[(At, &str, Option<Nbt>)]) -> Nbt {
        let palette = list.iter().map(|b| state(b.1)).collect();
        let entries = list.iter().enumerate().map(|(i, (at, _, data))| {
            let mut c = vec![("Pos", long(*at)), ("State", Nbt::Int(i as i32))];
            c.extend(data.clone().map(|d| ("Data", d)));
            Nbt::compound(c)
        });
        Nbt::compound([
            ("Palette", Nbt::List(palette)),
            ("BlockList", Nbt::List(entries.collect())),
        ])
    }

    fn with(blocks: Nbt, more: Vec<(&str, Nbt)>) -> Nbt {
        let mut all = vec![("Type", text("create:mounted")), ("Blocks", blocks)];
        all.extend(more);
        Nbt::compound(all)
    }

    fn store(at: At, storage: Vec<(&str, Nbt)>) -> Nbt {
        Nbt::compound([("pos", pos(at)), ("storage", Nbt::compound(storage))])
    }

    fn handler(size: i32, items: Vec<(&str, Nbt)>) -> Nbt {
        Nbt::compound([("size", Nbt::Int(size)), ("items", Nbt::compound(items))])
    }

    fn read_on(c: &Contraption, at: At, block: Block) -> Nbt {
        let mut data = c.held(at, Some(block)).unwrap().data;
        java_contents::read(block, &mut data, &|item, _| Some(item));
        data
    }

    #[test]
    fn a_packed_place_is_its_block() {
        for at in [
            [0, 0, 0],
            [-1, -1, -1],
            [3, -64, 7],
            [-30_000_000, 319, 29_999_999],
        ] {
            let Nbt::Long(v) = long(at) else { panic!() };
            assert_eq!(packed(v), at);
        }
    }

    #[test]
    fn blocks_are_read_over_a_palette_and_from_before_it() {
        let data = Nbt::compound([("id", text("create:deployer"))]);
        let new = with(
            paletted(&[
                ([0, 0, 0], "create:minecart_anchor", None),
                ([0, 1, -2], "create:deployer", Some(data.clone())),
            ]),
            vec![],
        );
        let at = |at: [i32; 3]| Nbt::compound(["X", "Y", "Z"].into_iter().zip(at.map(Nbt::Int)));
        let entry = |p, name, data: Option<Nbt>| {
            let mut c = vec![("Pos", at(p)), ("Block", state(name))];
            c.extend(data.map(|d| ("Data", d)));
            Nbt::compound(c)
        };
        let old = with(
            Nbt::List(vec![
                entry([0, 1, -2], "minecraft:stone", None),
                entry([0, 0, 0], "create:minecart_anchor", None),
                entry([0, 1, -2], "create:deployer", Some(data)),
            ]),
            vec![],
        );
        let new = Contraption::read(&new, MOST).unwrap();
        assert_eq!(Contraption::read(&old, MOST).unwrap().blocks, new.blocks);
        assert_eq!(new.blocks[&[0, 1, -2]].state, state("create:deployer"));
        assert!(new.held([0, 0, 0], None).is_none());
    }

    #[test]
    fn what_moved_with_a_block_replaces_what_it_had() {
        let stale = |items: Vec<Nbt>| {
            let items = Nbt::compound([("Size", Nbt::Int(20)), ("Items", Nbt::List(items))]);
            Nbt::compound([("Inventory", items)])
        };
        let mut old = stack("minecraft:dirt", 5);
        if let Nbt::Compound(c) = &mut old {
            c.insert("Slot".into(), Nbt::Int(3));
        }
        let held = Nbt::compound([
            ("Item", stack("minecraft:dirt", 1)),
            ("Angle", Nbt::Int(90)),
        ]);
        let hand = |id| Nbt::compound([("HeldItem", stack(id, 1)), ("State", text("WAITING"))]);
        let fluid = |n| Nbt::compound([("id", text("minecraft:lava")), ("amount", Nbt::Int(n))]);
        let tank = Nbt::compound([
            ("TankContent", Nbt::compound([("Fluid", fluid(1000))])),
            ("Size", Nbt::Int(2)),
            ("Height", Nbt::Int(3)),
        ]);
        let chest = Nbt::compound([
            ("id", text("minecraft:chest")),
            ("Items", Nbt::List(vec![old.clone()])),
        ]);
        let vault = [1, 1, 0];
        let tag = with(
            paletted(&[
                (vault, "create:item_vault", Some(stale(vec![old]))),
                (
                    [2, 1, 0],
                    "create:depot",
                    Some(Nbt::compound([("HeldItem", held)])),
                ),
                ([3, 1, 0], "create:deployer", Some(hand("minecraft:dirt"))),
                ([4, 1, 0], "create:fluid_tank", Some(tank)),
                ([5, 1, 0], "minecraft:chest", Some(chest)),
            ]),
            vec![
                (
                    "items",
                    Nbt::List(vec![
                        store(
                            vault,
                            vec![
                                ("type", text("create:vault")),
                                (
                                    "value",
                                    handler(20, vec![("7", stack("minecraft:stone", 9))]),
                                ),
                            ],
                        ),
                        store(
                            [2, 1, 0],
                            vec![
                                ("type", text("create:depot")),
                                ("value", stack("minecraft:stone", 2)),
                            ],
                        ),
                        store(
                            [5, 1, 0],
                            vec![
                                ("type", text("create:chest")),
                                ("value", handler(27, vec![])),
                            ],
                        ),
                    ]),
                ),
                (
                    "fluids",
                    Nbt::List(vec![store(
                        [4, 1, 0],
                        vec![
                            ("type", text("create:fluid_tank")),
                            ("capacity", Nbt::Int(8000)),
                            ("fluid", fluid(250)),
                        ],
                    )]),
                ),
                (
                    "Actors",
                    Nbt::List(vec![Nbt::compound([
                        ("Pos", pos([3, 1, 0])),
                        ("Data", hand("minecraft:stone")),
                    ])]),
                ),
            ],
        );
        let c = Contraption::read(&tag, MOST).unwrap();
        let shown = |block, at| format!("{:?}", read_on(&c, at, block));
        for (block, at) in [
            (Block::ItemVault, vault),
            (Block::Depot, [2, 1, 0]),
            (Block::Deployer, [3, 1, 0]),
        ] {
            let read = shown(block, at);
            assert_eq!(read.matches("minecraft:stone").count(), 1, "{read}");
            assert!(!read.contains("minecraft:dirt"), "{read}");
        }
        let tank = read_on(&c, [4, 1, 0], Block::FluidTank);
        let content = tank
            .get("FluidTank")
            .and_then(|t| t.get("Contents"))
            .unwrap();
        assert_eq!(content.get("Amount"), Some(&Nbt::Int(250)));
        assert_eq!(content.get("Height"), Some(&Nbt::Int(3)));
        let chest = c.held([5, 1, 0], None).unwrap();
        assert_eq!(chest.slots, Some((27, vec![])));
        assert_eq!(chest.data.get("Items"), None);
    }

    #[test]
    fn storages_from_before_components_are_read() {
        let old = |id: &str, slot| {
            Nbt::compound([
                ("Slot", Nbt::Int(slot)),
                ("id", text(id)),
                ("Count", Nbt::Byte(3)),
            ])
        };
        let of = |at, data: Vec<(&str, Nbt)>| {
            let place = ["X", "Y", "Z"].into_iter().zip(at);
            let at = Nbt::compound(place.map(|(k, v)| (k, Nbt::Int(v))));
            Nbt::compound([("Pos", at), ("Data", Nbt::compound(data))])
        };
        let holds = |mark: &'static str, size, items| {
            let mut all = vec![("Size", Nbt::Int(size)), ("Items", Nbt::List(items))];
            if !mark.is_empty() {
                all.push((mark, Nbt::Byte(1)));
            }
            all
        };
        let stone = || old("minecraft:stone", 0);
        let mut toolbox = holds("Toolbox", 32, vec![stone()]);
        toolbox.push(("Compartments", Nbt::List(vec![stone()])));
        let tag = with(
            paletted(&[
                ([0, 1, 0], "create:brown_toolbox", None),
                ([1, 1, 0], "create:item_vault", None),
                ([2, 1, 0], "create:depot", None),
                ([3, 1, 0], "minecraft:barrel", None),
                ([4, 1, 0], "create:fluid_tank", None),
            ]),
            vec![
                (
                    "Storage",
                    Nbt::List(vec![
                        of([0, 1, 0], toolbox),
                        of([1, 1, 0], holds("NoFuel", 20, vec![stone()])),
                        of([2, 1, 0], holds("Synced", 1, vec![stone()])),
                        of([3, 1, 0], holds("", 27, vec![stone()])),
                    ]),
                ),
                (
                    "FluidStorage",
                    Nbt::List(vec![of(
                        [4, 1, 0],
                        vec![
                            ("FluidName", text("minecraft:water")),
                            ("Amount", Nbt::Int(500)),
                            ("Capacity", Nbt::Int(8000)),
                        ],
                    )]),
                ),
            ],
        );
        let c = Contraption::read(&tag, MOST).unwrap();
        let items = |block, at| match read_on(&c, at, block).get("Items") {
            Some(Nbt::List(l)) => l.len(),
            _ => 0,
        };
        assert_eq!(items(Block::BrownToolbox, [0, 1, 0]), 1);
        let toolbox = read_on(&c, [0, 1, 0], Block::BrownToolbox);
        assert!(matches!(toolbox.get("Compartments"), Some(Nbt::List(l)) if l.len() == 1));
        assert_eq!(items(Block::ItemVault, [1, 1, 0]), 1);
        assert_eq!(items(Block::Depot, [2, 1, 0]), 1);
        let (size, barrel) = c.held([3, 1, 0], None).unwrap().slots.unwrap();
        assert_eq!((size, barrel.len()), (27, 1));
        let tank = format!("{:?}", read_on(&c, [4, 1, 0], Block::FluidTank));
        assert!(
            tank.contains("minecraft:water") && tank.contains("Int(500)"),
            "{tank}"
        );
    }

    #[test]
    fn what_goes_with_the_blocks_is_read() {
        let triple = |v: [f64; 3]| Nbt::List(v.map(|v| Nbt::Double(v.to_bits())).to_vec());
        let id = Nbt::IntArray(vec![1, 2, 3, 4]);
        let on = [("Pos", pos([0, 2, 0])), ("Face", text("UP"))];
        let tag = with(
            paletted(&[([0, 1, 0], "create:item_vault", None)]),
            vec![
                ("RotationMode", text("ROTATION_LOCKED")),
                ("InitialOrientation", text("WEST")),
                (
                    "Superglue",
                    Nbt::List(vec![Nbt::compound([
                        ("From", triple([-1.0, 1.0, 0.0])),
                        ("To", triple([1.0, 3.0, 1.0])),
                    ])]),
                ),
                (
                    "Seats",
                    Nbt::List(vec![Nbt::compound([("Pos", pos([0, 2, 0]))])]),
                ),
                (
                    "Passengers",
                    Nbt::List(vec![Nbt::compound([
                        ("Id", id.clone()),
                        ("Seat", Nbt::Int(0)),
                    ])]),
                ),
                (
                    "SubContraptions",
                    Nbt::List(vec![Nbt::compound([
                        ("Id", id),
                        ("Location", Nbt::compound(on)),
                    ])]),
                ),
                (
                    "CapturedMultiblocks",
                    Nbt::List(vec![Nbt::compound([
                        ("Controller", pos([-1, 1, 0])),
                        (
                            "Parts",
                            Nbt::List(vec![Nbt::compound([("Pos", pos([0, 1, 0]))])]),
                        ),
                    ])]),
                ),
                (
                    "DisabledActors",
                    Nbt::List(vec![stack("create:mechanical_drill", 1)]),
                ),
                (
                    "BoundsFront",
                    Nbt::List(vec![Nbt::Float(1f32.to_bits()); 6]),
                ),
                ("Stalled", Nbt::Byte(1)),
                ("Anchor", pos([10, 64, -3])),
            ],
        );
        let c = Contraption::read(&tag, MOST).unwrap();
        let (mode, initial) = (Mode::RotationLocked, Some(Dir::West));
        assert_eq!(c.kind, Kind::Mounted { mode, initial });
        assert_eq!(c.glue, [Glue::span([-1, 1, 0], [0, 2, 0])]);
        assert_eq!(c.seats, [[0, 2, 0]]);
        assert_eq!(c.passengers, [([1, 2, 3, 4], 0)]);
        assert_eq!(c.held, [([1, 2, 3, 4], [0, 2, 0], Dir::Up)]);
        assert_eq!(c.controller([0, 1, 0]), [-1, 1, 0]);
        assert_eq!(c.controller([5, 1, 0]), [5, 1, 0]);
        assert_eq!(c.off.len(), 1);
        assert_eq!(c.bounds, Some([1.0; 6]));
        assert!(c.stalled);
        assert_eq!(c.anchor, [10, 64, -3]);
    }

    #[test]
    fn each_kind_of_structure_has_its_own() {
        let of = |name: &str, own: Vec<(&str, Nbt)>| {
            let mut all = vec![("Type", text(name))];
            all.extend(own);
            kind(&Nbt::compound(all))
        };
        let n = Nbt::Int;
        let on = Nbt::Byte(1);
        assert_eq!(
            of("create:bearing", vec![("Facing", n(4)), ("Sails", n(12))]),
            Kind::Bearing {
                facing: Dir::West,
                sails: 12
            }
        );
        assert_eq!(
            of("create:stabilized", vec![("Facing", n(1))]),
            Kind::Stabilized { facing: Dir::Up }
        );
        let clock = vec![
            ("facing", n(2)),
            ("offset", n(3)),
            ("HandType", text("MINUTE")),
        ];
        assert_eq!(
            of("create:clockwork", clock),
            Kind::Clockwork {
                facing: Dir::North,
                offset: 3,
                minute: true
            }
        );
        let piston = vec![
            ("InitialLength", n(2)),
            ("ExtensionLength", n(5)),
            ("Orientation", n(5)),
        ];
        assert_eq!(
            of("create:piston", piston),
            Kind::Piston {
                facing: Dir::East,
                initial: 2,
                extension: 5
            }
        );
        assert_eq!(
            of("create:gantry", vec![("Facing", n(3))]),
            Kind::Gantry { facing: Dir::South }
        );
        assert_eq!(
            of("create:pulley", vec![("InitialOffset", n(7))]),
            Kind::Pulley { offset: 7 }
        );
        let column = Nbt::compound([("X", n(4)), ("Z", n(-5)), ("Side", text("EAST"))]);
        let elevator = vec![
            ("InitialOffset", n(7)),
            ("Arrived", on.clone()),
            ("Column", column),
            ("ContactY", n(1)),
            ("MaxContactY", n(90)),
            ("MinContactY", n(60)),
        ];
        assert_eq!(
            of("create:elevator", elevator),
            Kind::Elevator {
                offset: 7,
                arrived: true,
                column: (4, -5, Dir::East),
                contact: 1,
                lowest: 60,
                highest: 90
            }
        );
        let seat = Nbt::compound([("Pos", pos([0, 1, 2])), ("Forward", on.clone())]);
        let carriage = vec![
            ("AssemblyDirection", text("SOUTH")),
            ("FrontControls", on.clone()),
            ("BackBlazeConductor", on),
            ("ConductorSeats", Nbt::List(vec![seat])),
        ];
        assert_eq!(
            of("create:carriage", carriage),
            Kind::Carriage {
                assembly: Dir::South,
                controls: [true, false],
                conductors: [false, true],
                seats: vec![([0, 1, 2], [true, false])]
            }
        );
        assert_eq!(of("addon:lift", vec![]), Kind::Other);
    }

    #[test]
    fn what_is_no_structure_is_refused_whole() {
        let one = |c: Vec<(&str, Nbt)>| {
            let palette = Nbt::List(vec![state("minecraft:stone")]);
            let list = Nbt::List(vec![Nbt::compound(c)]);
            with(
                Nbt::compound([("Palette", palette), ("BlockList", list)]),
                vec![],
            )
        };
        let broken = [
            Nbt::Int(1),
            Nbt::compound([]),
            with(Nbt::Int(1), vec![]),
            with(Nbt::List(vec![]), vec![]),
            with(Nbt::List(vec![Nbt::Int(1)]), vec![]),
            with(paletted(&[]), vec![]),
            one(vec![("State", Nbt::Int(0))]),
            one(vec![("Pos", long([0; 3])), ("State", Nbt::Int(1))]),
            one(vec![("Pos", long([0; 3])), ("State", Nbt::Int(-1))]),
            one(vec![("Pos", long([0; 3])), ("State", text("0"))]),
            one(vec![
                ("Pos", long([0; 3])),
                ("State", Nbt::Int(0)),
                ("Data", Nbt::Int(1)),
            ]),
        ];
        for tag in broken {
            assert_eq!(
                Contraption::read(&tag, MOST),
                Err(Refused::Broken),
                "{tag:?}"
            );
        }
        for far in [[66, 0, 0], [0, -66, 0], [i32::MIN, 0, i32::MAX]] {
            let entry = Nbt::compound([("Pos", pos(far)), ("Block", state("minecraft:stone"))]);
            let tag = with(Nbt::List(vec![entry]), vec![]);
            assert_eq!(Contraption::read(&tag, MOST), Err(Refused::TooFar(far)));
        }
        let full = Nbt::List(vec![stack("minecraft:stone", 1); MOST_STACKS + 1]);
        let full = Nbt::compound([("Items", full)]);
        let tag = with(paletted(&[([0; 3], "minecraft:chest", Some(full))]), vec![]);
        assert_eq!(Contraption::read(&tag, MOST), Err(Refused::TooFull));
        let many = |n| {
            let blocks = vec![([0; 3], "minecraft:stone", None); n];
            Contraption::read(&with(paletted(&blocks), vec![]), MOST)
        };
        assert!(many(MOST + 1).is_ok());
        assert_eq!(many(MOST + 2), Err(Refused::TooMany(MOST + 2)));
    }

    #[test]
    fn a_storage_of_the_wrong_kind_leaves_what_the_block_had() {
        let inventory = Nbt::compound([("Size", Nbt::Int(20)), ("Items", Nbt::List(vec![]))]);
        let data = Nbt::compound([("Inventory", inventory.clone())]);
        for storage in [
            vec![],
            vec![("value", Nbt::Int(3))],
            vec![("value", Nbt::compound([("items", Nbt::List(vec![]))]))],
        ] {
            let tag = with(
                paletted(&[([0; 3], "create:item_vault", Some(data.clone()))]),
                vec![("items", Nbt::List(vec![store([0; 3], storage)]))],
            );
            let c = Contraption::read(&tag, MOST).unwrap();
            let held = c.held([0; 3], Some(Block::ItemVault)).unwrap();
            assert_eq!(held.data.get("Inventory"), Some(&inventory));
        }
        let huge = handler(i32::MAX, vec![("-1", stack("minecraft:stone", 1))]);
        let (size, items) = slots(&huge).unwrap();
        assert_eq!((size, items.len()), (MOST_SLOTS, 1));
    }
}
