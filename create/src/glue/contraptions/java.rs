//! A structure Create for Java saved ([`create_engine::java_contraption`]) as the port saves its
//! own, so all that is done with one is done with it.

use super::actors;
use super::{addon, cart_log};
use crate::glue::entity_data::MARKER;
use crate::glue::items::filters;
use crate::glue::{SUBSYSTEMS, config, fluids, logistics, processing, schematics, states};
use crate::platform::{BlockState, Compound, Host, ItemStack, Tag};
use create_engine::actors::Carried;
use create_engine::java_contents::SPILL;
use create_engine::java_contraption::{Actor, Contraption, Held, Kind, Refused};
use create_engine::schematic::Nbt;
use create_engine::{Block, dye, toolbox, vault};
use std::collections::{BTreeMap, HashMap};

type At = [i32; 3];

/// What [`from_java`] reads.
pub(crate) struct FromJava {
    /// As the port saves a cart's structure.
    pub(crate) saved: Compound,
    /// What has no place in it.
    pub(crate) left: Vec<ItemStack>,
    /// How many of its blocks this game doesn't have.
    pub(crate) missing: usize,
}

/// The structure of a cart Create for Java saved as `tag`, by the game before components if `old`.
/// The reason it isn't read otherwise.
pub(crate) fn from_java(host: &dyn Host, tag: &Tag, old: bool) -> Result<FromJava, String> {
    let java = structure(&schematics::body::to_engine(tag))?;
    let (read, blocks, missing) = Read::of(host, &java, old)?;
    say_missing(&missing);
    let blocks = blocks.iter().map(|(at, _, text)| {
        Tag::compound([
            ("Pos", ints(at)),
            ("State", Tag::String(text.as_str().into())),
        ])
    });
    let mut saved = Compound::from([("Blocks".into(), Tag::List(blocks.collect()))]);
    if let Kind::Mounted { mode, initial } = &java.kind {
        saved.insert("RotationMode".into(), Tag::String(mode.name().into()));
        if let Some(initial) = initial {
            let name = crate::glue::kinetics::dir_name(*initial);
            saved.insert("InitialOrientation".into(), Tag::String(name.into()));
        }
    }
    let mut list = |key: &str, list: Vec<Tag>| {
        if !list.is_empty() {
            saved.insert(key.into(), Tag::List(list));
        }
    };
    let glue = java.glue.iter().map(|g| [g.min, g.max].concat());
    list("Glue", glue.map(Tag::IntArray).collect());
    let storage = read.storage.into_iter();
    let storage = storage.map(|s| s.tag(["Pos", "Size", "Items", "Internal"]));
    list(cart_log::STORAGE, storage.collect());
    list(cart_log::HELD, read.held);
    actors::extras_to_nbt(&mut saved, &read.carried);
    Ok(FromJava {
        saved,
        left: read.left,
        missing: missing.values().sum(),
    })
}

/// A train's carriage of Create for Java's, as the port has one.
pub(crate) struct CarriageOfJava {
    pub(crate) blocks: Vec<(At, BlockState)>,
    /// The way the front of its train faced when it was assembled.
    pub(crate) heading: [i32; 2],
    pub(crate) seats: Vec<At>,
    /// Which ends a block of it conducts.
    pub(crate) conductors: [bool; 2],
    /// Its `Storage`, `Extras` and `Doors` as a train's cargo has them.
    pub(crate) cargo: Compound,
    /// What has no place in it.
    pub(crate) left: Vec<ItemStack>,
    pub(crate) missing: Missing,
}

/// How many blocks of each kind this game doesn't have.
pub(crate) type Missing = BTreeMap<String, usize>;

pub(crate) fn say_missing(missing: &Missing) {
    for (name, n) in missing {
        let name: String = name.chars().take(100).collect();
        log::warn!(
            "create: {n} {name:?} of a structure of Create for Java: this game has none. Items in \
             it are dropped, all else it held is lost"
        );
    }
}

/// [`from_java`] of a carriage's structure, with what its storages hold in it.
pub(crate) fn carriage_from_java(
    host: &dyn Host,
    tag: &Nbt,
    old: bool,
) -> Result<CarriageOfJava, String> {
    let java = structure(tag)?;
    let Kind::Carriage {
        assembly,
        conductors,
        ..
    } = &java.kind
    else {
        return Err("it is no carriage".to_owned());
    };
    let [x, y, z] = assembly.offset();
    if y != 0 {
        return Err("it was assembled upward".to_owned());
    }
    let (mut read, blocks, missing) = Read::of(host, &java, old)?;
    let storage = read.storage.drain(..);
    let mut storage: Vec<_> =
        (storage.map(|s| s.tag(["pos", "size", "items", "internal"]))).collect();
    storage.append(&mut read.held);
    let mut cargo = Compound::new();
    if !storage.is_empty() {
        cargo.insert("Storage".into(), Tag::List(storage));
    }
    read.carried.glue.clone_from(&java.glue);
    let mut extras = Compound::new();
    actors::extras_to_nbt(&mut extras, &read.carried);
    if !extras.is_empty() {
        cargo.insert("Extras".into(), Tag::Compound(extras));
    }
    // `SlidingDoorMovementBehaviour`'s `Open`.
    let door = |a: &Actor| {
        let open = matches!(a.data.get("Open")?, Nbt::Byte(1));
        Some([a.at[0], a.at[1], a.at[2], i32::from(open)])
    };
    let doors: Vec<i32> = java.actors.iter().filter_map(door).flatten().collect();
    if !doors.is_empty() {
        cargo.insert("Doors".into(), Tag::IntArray(doors));
    }
    Ok(CarriageOfJava {
        blocks: blocks
            .into_iter()
            .map(|(at, state, _)| (at, state))
            .collect(),
        heading: [-x, -z],
        seats: java.seats.clone(),
        conductors: *conductors,
        cargo,
        left: read.left,
        missing,
    })
}

fn structure(tag: &Nbt) -> Result<Contraption, String> {
    let most = usize::try_from(config::rules().max_blocks_moved).unwrap_or(0);
    Contraption::read(tag, most).map_err(|why| match why {
        Refused::Broken => "it isn't one, or is damaged".to_owned(),
        Refused::TooMany(n) => format!("it has {n} blocks, more than maxBlocksMoved ({most})"),
        Refused::TooFar(at) => format!("it has a block at {at:?}, apart from the others"),
        Refused::TooFull => "it holds too many stacks".to_owned(),
    })
}

fn ints(at: &At) -> Tag {
    Tag::IntArray(at.to_vec())
}

/// A block's mounted storage.
struct Stored {
    at: At,
    size: usize,
    internal: bool,
    items: Vec<Tag>,
}

impl Stored {
    fn tag(self, [at, size, items, internal]: [&'static str; 4]) -> Tag {
        let mut c = vec![
            (at, ints(&self.at)),
            (size, Tag::Int(self.size as i32)),
            (items, Tag::List(self.items)),
        ];
        c.extend(self.internal.then_some((internal, Tag::Byte(1))));
        Tag::compound(c)
    }
}

/// A block, its state and that as text.
type Placed = (At, BlockState, String);

struct Read<'a> {
    host: &'a dyn Host,
    java: &'a Contraption,
    old: bool,
    storage: Vec<Stored>,
    held: Vec<Tag>,
    carried: Carried,
    left: Vec<ItemStack>,
}

impl<'a> Read<'a> {
    /// What the blocks of `java` hold, those blocks, and the others.
    fn of(
        host: &'a dyn Host,
        java: &'a Contraption,
        old: bool,
    ) -> Result<(Read<'a>, Vec<Placed>, Missing), String> {
        let mut read = Read {
            host,
            java,
            old,
            storage: Vec::new(),
            held: Vec::new(),
            carried: Carried::default(),
            left: Vec::new(),
        };
        let mut palette = HashMap::new();
        let mut blocks = Vec::new();
        let mut missing = Missing::new();
        for (at, part) in &java.blocks {
            let state = (palette.entry(format!("{:?}", part.state)))
                .or_insert_with(|| schematics::state_from_java(host, &part.state, old));
            let state = match state {
                Ok(state) => *state,
                Err(name) => {
                    *missing.entry(name.clone()).or_default() += 1;
                    read.without_block(*at);
                    continue;
                }
            };
            let Some(text) = host.block_state_string(state) else {
                continue;
            };
            read.block(*at, state, &text);
            blocks.push((*at, state, text));
        }
        if blocks.is_empty() {
            return Err("this game has none of its blocks".to_owned());
        }
        // An empty stack is all of them.
        let off = |stack: &Nbt| match stack.get("id") {
            Some(_) => Some(Some(filters::filter_of(
                host,
                &schematics::stack_from_java(host, stack)?,
            ))),
            None => Some(None),
        };
        read.carried.disabled = java.off.iter().filter_map(off).collect();
        Ok((read, blocks, missing))
    }

    fn block(&mut self, at: At, state: BlockState, text: &str) {
        let name = states::split(text).0;
        let ours = || Block::from_name(name.strip_prefix("create:")?);
        match states::aliased(state).or_else(ours) {
            Some(block) => self.of_create(at, state, block),
            None => self.of_another(at, state, name),
        }
    }

    /// The items a block this game doesn't have held. Any other data of it goes with it.
    fn without_block(&mut self, at: At) {
        let Some(held) = self.java.held(at, None) else {
            return;
        };
        let items = |tag: Option<&Nbt>| match tag.and_then(|t| t.get("Items")) {
            Some(Nbt::List(l)) => l.clone(),
            _ => Vec::new(),
        };
        let inner = items(held.data.get("Inventory"));
        let mut all = held.slots.map_or_else(|| items(Some(&held.data)), |s| s.1);
        all.extend(inner);
        for stack in &all {
            self.leave(stack);
        }
    }

    fn leave(&mut self, stack: &Nbt) {
        let stack = schematics::stack_from_java(self.host, stack);
        self.left.extend(stack);
    }

    /// `stacks` as slots are saved: those past `size` are left over.
    fn slots(&mut self, size: usize, stacks: Vec<(usize, ItemStack)>) -> Vec<Tag> {
        let mut slots = BTreeMap::new();
        for (slot, stack) in stacks {
            if slot >= size {
                self.left.push(stack);
            } else if let Some(mut c) = stack.to_nbt(self.host) {
                c.insert("Slot".into(), Tag::Int(slot as i32));
                slots.insert(slot, Tag::Compound(c));
            }
        }
        slots.into_values().collect()
    }

    fn store(&mut self, at: At, size: usize, internal: bool, stacks: Vec<(usize, ItemStack)>) {
        let items = self.slots(size, stacks);
        self.storage.push(Stored {
            at,
            size,
            internal,
            items,
        });
    }

    fn hold(&mut self, at: At, size: usize, stacks: Vec<(usize, ItemStack)>, held: Compound) {
        let items = self.slots(size, stacks);
        self.held.push(Tag::compound([
            ("pos", ints(&at)),
            ("size", Tag::Int(size as i32)),
            ("items", Tag::List(items)),
            ("held", Tag::Compound(held)),
        ]));
    }

    /// A block of Create's: its block entity as one placed with this data would have it, taken along
    /// at once.
    fn of_create(&mut self, at: At, state: BlockState, block: Block) {
        let Some(Held { data, .. }) = self.java.held(at, Some(block)) else {
            return;
        };
        let Tag::Compound(data) = schematics::body::to_game(&data) else {
            return;
        };
        let mut own = schematics::from_java(self.host, block, &data).unwrap_or(data);
        for key in ["id", "x", "y", "z"] {
            own.remove(&key.into());
        }
        own.insert(MARKER.into(), Tag::Byte(1));
        let mut left = take_list(&mut own, SPILL);
        // What flies off a thrower or slides onto a depot falls as the block leaves.
        if let Some(Tag::Compound(ejector)) = own.get_mut(&"EjectorState".into()) {
            left.extend(take_list(ejector, "flying"));
        }
        if let Some(Tag::Compound(depot)) = own.get_mut(&"DepotState".into()) {
            let coming = take_list(depot, "Incoming").into_iter();
            left.extend(coming.filter_map(|t| match t {
                Tag::Compound(mut c) => c.remove(&"Item".into()),
                _ => None,
            }));
        }
        for stack in left {
            if let Tag::Compound(stack) = stack {
                let stack = ItemStack::from_nbt(self.host, &stack);
                self.left.extend(stack);
            }
        }
        let mut stacks = Vec::new();
        for item in take_list(&mut own, "Items") {
            if let Tag::Compound(item) = item
                && let Some(Tag::Byte(slot)) = item.get(&"Slot".into())
                && let Some(stack) = ItemStack::from_nbt(self.host, &item)
            {
                stacks.push((usize::from(*slot as u8), stack));
            }
        }
        let mut held = Compound::new();
        if matches!(block, Block::ItemVault | Block::CreativeFluidTank) {
            held.insert("vault".into(), ints(&self.java.controller(at)));
        }
        if block == Block::ItemVault {
            self.store(at, vault::SLOTS, false, stacks);
            return self.hold(at, 0, Vec::new(), held);
        }
        match block {
            Block::ContraptionControls => {
                let read = actors::saved_controls(self.host, &own);
                self.carried.controls.extend(read.map(|c| (at, c)));
            }
            Block::MechanicalRoller => {
                let read = actors::saved_roller(self.host, &own);
                self.carried.rollers.extend(read.map(|r| (at, r)));
            }
            Block::FluidTank => {
                if let Some(tank) = fluids::led_tank(&own) {
                    actors::put_tank(&mut held, tank);
                }
            }
            Block::Deployer => {
                if let Some(Tag::Compound(saved)) = own.get(&"DeployerState".into())
                    && let Some(deployer) = processing::persist::deployer_of(saved)
                {
                    super::lost_hands::mark(&mut held);
                    let list = processing::deployers_to_nbt(&[([0; 3], deployer)]);
                    held.insert("deployer".into(), list);
                }
            }
            _ => {}
        }
        let mut engine = Compound::new();
        for system in SUBSYSTEMS {
            system.carry_saved(self.host, state, block, &own, &mut engine);
        }
        if !engine.is_empty() {
            held.insert("engine".into(), Tag::Compound(engine));
        }
        own.extend(logistics::slots_shown(self.host, block, &own));
        held.insert("own".into(), Tag::Compound(own));
        held.insert("block".into(), Tag::String(block.name().into()));
        if dye::is_toolbox(block) {
            self.store(at, toolbox::SLOTS, false, stacks);
            return self.hold(at, 0, Vec::new(), held);
        }
        let size = stacks.iter().map(|s| s.0 + 1).max().unwrap_or(0);
        self.hold(at, size, stacks, held);
    }

    /// The game's own block, or another mod's.
    fn of_another(&mut self, at: At, state: BlockState, name: &str) {
        let Some(Held { mut data, slots }) = self.java.held(at, None) else {
            return;
        };
        let host = self.host;
        let kind = data.get("id").and_then(Nbt::text).map(str::to_owned);
        let storage = actors::vanilla_storage(host, state);
        let mut saved = Vec::new();
        if let Nbt::Compound(c) = &mut data
            && (storage.is_some() || name.starts_with("minecraft:"))
            && let Some(Nbt::List(items)) = c.remove("Items")
        {
            saved = items;
        }
        if name == actors::POT {
            // The game shows nothing of it but its slot.
            let item = data.get("item").cloned();
            let stack = item.and_then(|i| schematics::stack_from_java(host, &i));
            return self.hold(
                at,
                1,
                stack.map(|s| (0, s)).into_iter().collect(),
                Compound::new(),
            );
        }
        let rides = slots.is_some() || storage.is_some();
        let internal = storage.is_some_and(|s| s.internal());
        let size = match (&slots, internal) {
            (Some((size, _)), _) => (*size).min(actors::STORAGE_SLOTS_MAX),
            (None, true) => create_engine::mounted_menu::DISPENSER_SLOTS,
            (None, false) => actors::STORAGE_SLOTS as usize,
        };
        let saved = slots.map_or(saved, |s| s.1);
        let read = |tag: &Nbt| {
            let slot = match tag.get("Slot") {
                Some(Nbt::Int(slot)) => usize::try_from(*slot).ok()?,
                Some(Nbt::Byte(slot)) => usize::from(*slot as u8),
                // As `getByte`.
                _ => 0,
            };
            Some((slot, schematics::stack_from_java(host, tag)?))
        };
        let stacks: Vec<_> = saved.iter().filter_map(read).collect();
        let mut data = schematics::entity_from_java(host, &data, self.old);
        for key in ["id", "x", "y", "z"] {
            data.remove(&key.into());
        }
        if rides {
            self.store(at, size, internal, stacks);
        } else if !saved.is_empty() {
            let items = stacks.iter().filter_map(|(slot, stack)| {
                let mut c = stack.to_nbt(host)?;
                c.insert("Slot".into(), Tag::Byte(u8::try_from(*slot).ok()? as i8));
                Some(Tag::Compound(c))
            });
            data.insert("Items".into(), Tag::List(items.collect()));
        }
        let mut held = Compound::from([("data".into(), Tag::Compound(data))]);
        if let Some(kind) = kind {
            held.insert("kind".into(), Tag::String(kind.as_str().into()));
        }
        if addon::of(host, state).items.is_some() {
            held.insert(actors::ITEMS_OF.into(), Tag::String(name.into()));
        }
        self.hold(at, 0, Vec::new(), held);
    }
}

fn take_list(c: &mut Compound, key: &str) -> Vec<Tag> {
    match c.remove(&key.into()) {
        Some(Tag::List(l)) => l,
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{note_level, with_test_world};

    const VAULT: &str = "create:item_vault[axis=x,large=false]";
    const THEIRS: &str = "mymod:vault[axis=x,large=false]";
    const TOOLBOX: &str = "create:brown_toolbox[facing=north,waterlogged=false]";
    const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=down]";
    const TANK: &str = "create:fluid_tank[bottom=true,shape=window,top=true]";
    const CHEST: &str = "minecraft:chest[facing=north,type=single,waterlogged=false]";
    const FURNACE: &str = "minecraft:furnace[facing=north,lit=false]";
    const CONTROLS: &str = "create:contraption_controls[facing=north,open=false,waterlogged=false]";
    const EJECTOR: &str = "create:weighted_ejector[facing=north,powered=false]";
    const DISPENSER: &str = "minecraft:dispenser[facing=up,triggered=false]";
    const GONE: &str = "made:gone";

    fn text(s: &str) -> Tag {
        Tag::String(s.into())
    }

    fn stack(id: &str, count: i32) -> Tag {
        Tag::compound([("id", text(id)), ("count", Tag::Int(count))])
    }

    fn in_slot(slot: i8, id: &str, count: i32) -> Tag {
        Tag::compound([
            ("id", text(id)),
            ("count", Tag::Int(count)),
            ("Slot", Tag::Byte(slot)),
        ])
    }

    /// A block of `state`, a state's text, and its `Data`.
    fn block(at: At, state: &str, data: Option<Tag>) -> Tag {
        let (name, properties) = states::split(state);
        let properties = properties.into_iter().map(|(k, v)| (k, text(v)));
        let state = Tag::compound([
            ("Name", text(name)),
            ("Properties", Tag::compound(properties)),
        ]);
        let mut all = vec![("Pos", ints(&at)), ("Block", state)];
        all.extend(data.map(|data| ("Data", data)));
        Tag::compound(all)
    }

    fn store(at: At, kind: &str, items: Vec<(&str, Tag)>) -> Tag {
        let mut value = Tag::compound([("size", Tag::Int(20)), ("items", Tag::compound(items))]);
        if kind == "create:toolbox" {
            let kinds = vec![stack("minecraft:diamond", 1)];
            value = Tag::compound([("items", value), ("filters", Tag::List(kinds))]);
        }
        let storage = Tag::compound([("type", text(kind)), ("value", value)]);
        Tag::compound([("pos", ints(&at)), ("storage", storage)])
    }

    fn structure(blocks: Vec<Tag>, more: Vec<(&str, Tag)>) -> Tag {
        let mut all = vec![
            ("Type", text("create:mounted")),
            ("RotationMode", text("ROTATE")),
            ("InitialOrientation", text("WEST")),
            ("Blocks", Tag::List(blocks)),
        ];
        all.extend(more);
        Tag::compound(all)
    }

    fn in_world(test: &str, run: impl Fn(&mut TestServer)) {
        isolated_assembly(&format!("glue::contraptions::java::tests::{test}"), || {
            let names = [
                VAULT, THEIRS, TOOLBOX, DEPLOYER, TANK, CHEST, FURNACE, CONTROLS, EJECTOR,
                DISPENSER,
            ];
            let extra: Vec<_> = names.into_iter().map(|n| (n, 0)).collect();
            let items = ["minecraft:gold_ingot", "create:mechanical_drill"];
            let (mut s, world) = TestServer::with_extra_states_and_items(&extra, &items, |r| {
                let blocks = [
                    "minecraft:chest",
                    "minecraft:furnace",
                    "minecraft:dispenser",
                ];
                let _ = blocks.map(|b| r.block_key(b));
                states::add_alias(r, "mymod:vault", Block::ItemVault).unwrap();
                kinetics::register_kinetics(r);
            });
            with_test_world(world, || {
                note_level(s.level().level, 0);
                run(&mut s);
            });
        });
    }

    fn list<'a>(c: &'a Compound, key: &str) -> &'a [Tag] {
        match c.get(&key.into()) {
            Some(Tag::List(l)) => l,
            _ => &[],
        }
    }

    /// What `key` of `saved` has of the block at `at`.
    fn entry(saved: &Compound, key: &str, at: At) -> Option<Compound> {
        list(saved, key).iter().find_map(|e| match e {
            Tag::Compound(e) => [e.get(&"Pos".into()), e.get(&"pos".into())]
                .contains(&Some(&ints(&at)))
                .then(|| e.clone()),
            _ => None,
        })
    }

    fn within(c: &Compound, key: &str) -> Compound {
        match c.get(&key.into()) {
            Some(Tag::Compound(c)) => c.clone(),
            other => panic!("{key}: {other:?}"),
        }
    }

    /// How many of the item `id` the slots of `entry` have.
    fn count(entry: &Compound, key: &str, id: &str) -> i32 {
        let of = |t: &Tag| match t {
            Tag::Compound(c) if c.get(&"id".into()) == Some(&text(id)) => {
                match c.get(&"count".into()) {
                    Some(Tag::Int(n)) => *n,
                    _ => 1,
                }
            }
            _ => 0,
        };
        list(entry, key).iter().map(of).sum()
    }

    #[test]
    fn each_block_has_what_was_in_its_storage_once() {
        in_world("each_block_has_what_was_in_its_storage_once", |s| {
            let stale = || {
                let items = Tag::List(vec![in_slot(0, "minecraft:gold_ingot", 5)]);
                let inventory = Tag::compound([("Size", Tag::Int(20)), ("Items", items)]);
                Some(Tag::compound([("Inventory", inventory)]))
            };
            let chest = Tag::compound([
                ("id", text("minecraft:chest")),
                (
                    "Items",
                    Tag::List(vec![in_slot(0, "minecraft:gold_ingot", 5)]),
                ),
            ]);
            let now = |n| vec![("3", stack("minecraft:diamond", n))];
            let (vault, theirs, toolbox, box_) = ([1, 0, 0], [2, 0, 0], [3, 0, 0], [4, 0, 0]);
            let tag = structure(
                vec![
                    block([0; 3], "minecraft:stone", None),
                    block(vault, VAULT, stale()),
                    block(theirs, THEIRS, stale()),
                    block(toolbox, TOOLBOX, stale()),
                    block(box_, CHEST, Some(chest)),
                ],
                vec![
                    (
                        "items",
                        Tag::List(vec![
                            store(vault, "create:vault", now(1)),
                            store(theirs, "mymod:vault", now(2)),
                            store(toolbox, "create:toolbox", now(3)),
                            store(box_, "create:chest", now(4)),
                        ]),
                    ),
                    (
                        "CapturedMultiblocks",
                        Tag::List(vec![Tag::compound([
                            ("Controller", ints(&theirs)),
                            (
                                "Parts",
                                Tag::List(vec![Tag::compound([("Pos", ints(&vault))])]),
                            ),
                        ])]),
                    ),
                ],
            );
            let read = from_java(s, &tag, false).unwrap();
            assert_eq!(list(&read.saved, "Blocks").len(), 5);
            assert!(read.left.is_empty());
            for (at, n) in [(vault, 1), (theirs, 2), (toolbox, 3), (box_, 4)] {
                let stored = entry(&read.saved, cart_log::STORAGE, at).unwrap();
                assert_eq!(count(&stored, "Items", "minecraft:diamond"), n, "{at:?}");
                assert_eq!(count(&stored, "Items", "minecraft:gold_ingot"), 0, "{at:?}");
                let held = entry(&read.saved, cart_log::HELD, at).unwrap();
                assert!(list(&held, "items").is_empty());
                assert!(!format!("{held:?}").contains("Slot"), "{held:?}");
            }
            let held = within(&entry(&read.saved, cart_log::HELD, vault).unwrap(), "held");
            assert_eq!(held.get(&"vault".into()), Some(&ints(&theirs)));
        });
    }

    #[test]
    fn what_other_blocks_hold_rides_as_the_port_s_own() {
        in_world("what_other_blocks_hold_rides_as_the_port_s_own", |s| {
            let hand = |id| {
                Tag::compound([
                    ("HeldItem", stack(id, 1)),
                    ("State", text("WAITING")),
                    ("Mode", text("USE")),
                ])
            };
            let lava = |n| {
                let fluid = [("id", text("minecraft:lava")), ("amount", Tag::Int(n))];
                Tag::compound(fluid)
            };
            let tank = Tag::compound([
                ("TankContent", Tag::compound([("Fluid", lava(1000))])),
                ("Size", Tag::Int(1)),
                ("Height", Tag::Int(1)),
            ]);
            let furnace = Tag::compound([
                ("id", text("minecraft:furnace")),
                (
                    "Items",
                    Tag::List(vec![in_slot(1, "minecraft:gold_ingot", 7)]),
                ),
                ("x", Tag::Int(900)),
            ]);
            let off = || stack("create:mechanical_drill", 1);
            let controls = Tag::compound([("Filter", off()), ("Disabled", Tag::Byte(1))]);
            let flying = Tag::compound([
                ("Item", stack("minecraft:diamond", 6)),
                ("Location", Tag::Int(3)),
            ]);
            let ejector = Tag::compound([
                ("State", text("LAUNCHING")),
                ("LaunchedItems", Tag::List(vec![flying])),
                ("HorizontalDistance", Tag::Int(4)),
                ("VerticalDistance", Tag::Int(0)),
            ]);
            let gone =
                Tag::compound([("Items", Tag::List(vec![in_slot(0, "minecraft:diamond", 2)]))]);
            let actor = Tag::compound([
                ("Pos", ints(&[0, 1, 0])),
                ("Data", hand("minecraft:diamond")),
            ]);
            let tanked = Tag::compound([
                ("type", text("create:fluid_tank")),
                ("capacity", Tag::Int(8000)),
                ("fluid", lava(250)),
            ]);
            let tanked = Tag::compound([("pos", ints(&[1, 1, 0])), ("storage", tanked)]);
            let tag = structure(
                vec![
                    block([0, 1, 0], DEPLOYER, Some(hand("minecraft:gold_ingot"))),
                    block([1, 1, 0], TANK, Some(tank)),
                    block([2, 1, 0], FURNACE, Some(furnace)),
                    block([3, 1, 0], CONTROLS, Some(controls)),
                    block([4, 1, 0], EJECTOR, Some(ejector)),
                    block([5, 1, 0], GONE, Some(gone)),
                ],
                vec![
                    ("Actors", Tag::List(vec![actor])),
                    ("fluids", Tag::List(vec![tanked])),
                    ("DisabledActors", Tag::List(vec![off()])),
                ],
            );
            let read = from_java(s, &tag, false).unwrap();
            let held = |at| within(&entry(&read.saved, cart_log::HELD, at).unwrap(), "held");
            let hand = format!("{:?}", held([0, 1, 0]).get(&"deployer".into()));
            assert!(
                hand.contains(&format!("{:?}", text("minecraft:diamond"))),
                "{hand}"
            );
            let tank = held([1, 1, 0]).get(&"tank".into()).cloned();
            assert!(
                matches!(&tank, Some(Tag::IntArray(v)) if v[..2] == [1, 1] && v[4] == 250),
                "{tank:?}"
            );
            let furnace = held([2, 1, 0]);
            let data = within(&furnace, "data");
            assert_eq!(count(&data, "Items", "minecraft:gold_ingot"), 7);
            assert_eq!(data.get(&"x".into()), None);
            assert_eq!(
                furnace.get(&"kind".into()),
                Some(&text("minecraft:furnace"))
            );
            assert_eq!(
                read.saved.get(&"Controls".into()),
                Some(&Tag::IntArray(vec![3, 1, 0, 1]))
            );
            assert_eq!(list(&read.saved, "Off").len(), 1);
            // The ejector's in flight, and those of the block that isn't here.
            let left: Vec<_> = read.left.iter().map(ItemStack::count).collect();
            assert_eq!((left, read.missing), (vec![6, 2], 1));
            assert!(!format!("{:?}", held([4, 1, 0])).contains("minecraft:diamond"));
        });
    }

    #[test]
    fn what_has_no_slot_here_is_left_over() {
        in_world("what_has_no_slot_here_is_left_over", |s| {
            let (vault, chest, gone, dispenser, hand) =
                ([1, 0, 0], [2, 0, 0], [3, 0, 0], [4, 0, 0], [5, 0, 0]);
            let slots: Vec<_> = (0..21).map(|slot| slot.to_string()).collect();
            let full = slots.iter().map(|slot| (slot.as_str(), 1));
            let full = full.map(|(slot, n)| (slot, stack("minecraft:diamond", n)));
            let of = |at, kind, items| {
                let size = ("size", Tag::Int(2000));
                let value = Tag::compound([size, ("items", Tag::compound(items))]);
                let storage = Tag::compound([("type", text(kind)), ("value", value)]);
                Tag::compound([("pos", ints(&at)), ("storage", storage)])
            };
            let inner = Tag::List(vec![in_slot(0, "minecraft:diamond", 3)]);
            let inner = Tag::compound([("Inventory", Tag::compound([("Items", inner)]))]);
            let held = Tag::compound([
                ("HeldItem", stack("minecraft:diamond", 1)),
                ("Filter", stack("minecraft:gold_ingot", 1)),
            ]);
            let coming = Tag::compound([("Item", stack("minecraft:diamond", 5))]);
            let depot = Tag::compound([("Incoming", Tag::List(vec![coming]))]);
            let tag = structure(
                vec![
                    block(vault, VAULT, Some(Tag::Compound(Compound::new()))),
                    block(chest, CHEST, None),
                    block(gone, GONE, Some(inner)),
                    block(dispenser, DISPENSER, None),
                    block(hand, DEPLOYER, Some(held)),
                    block([6, 0, 0], EJECTOR, Some(depot)),
                ],
                vec![(
                    "items",
                    Tag::List(vec![
                        of(vault, "create:vault", full.collect()),
                        of(
                            chest,
                            "create:chest",
                            vec![("1500", stack("minecraft:diamond", 7))],
                        ),
                        of(
                            dispenser,
                            "create:dispenser",
                            vec![("2", stack("minecraft:diamond", 4))],
                        ),
                    ]),
                )],
            );
            let read = from_java(s, &tag, false).unwrap();
            let left: Vec<_> = read.left.iter().map(ItemStack::count).collect();
            assert_eq!(left, [1, 7, 3, 5]);
            let stored = |at| entry(&read.saved, cart_log::STORAGE, at).unwrap();
            assert_eq!(count(&stored(vault), "Items", "minecraft:diamond"), 20);
            let internal = stored(dispenser).get(&"Internal".into()).cloned();
            assert_eq!(internal, Some(Tag::Byte(1)));
            let held = within(&entry(&read.saved, cart_log::HELD, hand).unwrap(), "held");
            let mut marked = held.clone();
            super::super::lost_hands::mark(&mut marked);
            assert_eq!(marked, held);
            let own = within(&held, "own");
            assert_eq!(own.get(&MARKER.into()), Some(&Tag::Byte(1)));
            let shown = own.get(&logistics::FILTER_SHOWN.into());
            assert_eq!(shown, Some(&text("minecraft:gold_ingot")));
        });
    }

    #[test]
    fn a_structure_that_can_t_be_read_says_why() {
        in_world("a_structure_that_can_t_be_read_says_why", |s| {
            let refused = |blocks| from_java(s, &structure(blocks, vec![]), false).err();
            assert!(refused(vec![]).unwrap().contains("damaged"));
            let far = refused(vec![block([4000, 0, 0], "minecraft:stone", None)]);
            assert!(far.unwrap().contains("4000"));
            assert!(
                refused(vec![block([0; 3], GONE, None)])
                    .unwrap()
                    .contains("none")
            );
            let most = config::rules().max_blocks_moved;
            let many = (0..=most + 1).map(|x| block([x, 0, 0], "minecraft:stone", None));
            assert!(refused(many.collect()).unwrap().contains("maxBlocksMoved"));
        });
    }
}
