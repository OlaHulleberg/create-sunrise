//! What a block holds where a structure's block lands on it (`Contraption.addBlocksToWorld`'s
//! `world.destroyBlock`, whose `onRemove` drops it). The host runs a removal's effects once the
//! tick's writes are done and only where another block stands then, which a second landing in the
//! cell can undo, so these stacks drop here and nothing is left for it to drop.

use super::actors::{empty_slots, put_pot, put_slots, take_pot};
use super::{center, in_tag};
use crate::glue::interaction::addon_filters;
use crate::glue::names::Named as _;
use crate::glue::processing::{put_spout, stacks, take_spout};
use crate::glue::server::ServerLevel;
use crate::platform::{
    BlockEntityItemError, BlockEntityRef, BlockState, Compound, Host, ItemStack, Tag,
};

/// The copper chests, which vanilla keeps the block entity of as one turns into another
/// (`BlockState.shouldChangedStateKeepBlockEntity`).
const COPPER_CHESTS: &str = "minecraft:copper_chests";

/// Whether the host takes `new` for the block of `old` still standing, so that it drops nothing.
pub(super) fn stands_again(host: &dyn Host, old: BlockState, new: BlockState) -> bool {
    old.block() == new.block() || [old, new].iter().all(|&s| in_tag(host, s, COPPER_CHESTS))
}

/// The kinds of block entity whose block's loot carries what they hold.
const IN_LOOT: [&str; 2] = [
    "minecraft:shulker_box",
    crate::glue::processing::TOOLBOX_TYPE,
];

/// Where vanilla block entities keep the stacks they drop: a container's, campfire's or
/// bookshelf's, a jukebox's record and a lectern's book.
const STACKS: [&str; 3] = ["Items", "RecordItem", "Book"];

enum Source {
    /// One with item slots, as they were. One holding an item the game doesn't know counts as
    /// empty: the item stays in it.
    Slots(Vec<Option<ItemStack>>),
    /// One of the game's, its data as it was and the stacks in it.
    Data(Compound, Vec<ItemStack>),
    /// A decorated pot's stack.
    Pot(Vec<Option<ItemStack>>),
    Nothing,
}

/// What the block entity at a cell held, taken out of it.
pub(super) struct Held {
    from: Source,
    /// A basin's items waiting at its spout.
    spout: Vec<(String, u8)>,
    /// The filter item in an addon block's slot, with the tag it was saved as.
    filter: Option<(ItemStack, Tag)>,
    /// The data it had before its loot was rolled, when it wasn't yet.
    unrolled: Option<Compound>,
}

/// Takes what the block at `pos` drops of its block entity as it goes. Another mod's that
/// another kind of block lands on (`again` false) is left to the host, which knows whether its
/// slots drop.
pub(super) fn take(lv: &mut ServerLevel<'_>, pos: [i32; 3], again: bool) -> Option<Held> {
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return take_pot(lv, pos).map(|slots| Held {
            from: Source::Pot(slots),
            spout: Vec::new(),
            filter: None,
            unrolled: None,
        });
    };
    let id = e.kind(&*lv.host)?;
    let kind = id.name(&*lv.host);
    let known = kind.starts_with("minecraft:") || kind.starts_with("create:");
    if IN_LOOT.contains(&kind.as_str()) || !(again || known) {
        return None;
    }
    let unrolled = e
        .data(&*lv.host)
        .filter(|data| data.contains_key(&"LootTable".into()));
    let _ = e.unpack_loot_table(&mut *lv.host);
    let slots = readable_slots(&*lv.host, e);
    let from = if !slots.is_empty() {
        empty_slots(lv, e, &slots).map_or(Source::Nothing, |()| Source::Slots(slots))
    } else if kind.starts_with("minecraft:") {
        take_data(lv, e)
    } else {
        Source::Nothing
    };
    let spout = take_spout(lv, pos);
    let filter = addon_filters::take_filter_item(lv, pos);
    Some(Held {
        from,
        spout,
        filter,
        unrolled,
    })
}

fn readable_slots(host: &dyn Host, e: BlockEntityRef) -> Vec<Option<ItemStack>> {
    let slot = |i| match e.item_slot(host, i) {
        Err(BlockEntityItemError::StackRejected(_)) => Some(None),
        held => held.ok(),
    };
    (0..).map_while(slot).collect()
}

/// Takes the stacks the game can read out of the data of `e`. The others stay in it, for the host
/// to drop.
fn take_data(lv: &mut ServerLevel<'_>, e: BlockEntityRef) -> Source {
    let Some(data) = e.data(&*lv.host) else {
        return Source::Nothing;
    };
    let mut stacks = Vec::new();
    let mut left = data.clone();
    for key in STACKS {
        let key = key.into();
        match left.get_mut(&key) {
            Some(Tag::List(list)) => list.retain(|t| match readable(&*lv.host, t) {
                Some(stack) => {
                    stacks.push(stack);
                    false
                }
                None => true,
            }),
            Some(t) => {
                if let Some(stack) = readable(&*lv.host, t) {
                    stacks.push(stack);
                    left.remove(&key);
                }
            }
            None => {}
        }
    }
    if stacks.is_empty() || e.replace_data(&mut *lv.host, left) != Ok(true) {
        return Source::Nothing;
    }
    Source::Data(data, stacks)
}

fn readable(host: &dyn Host, t: &Tag) -> Option<ItemStack> {
    match t {
        Tag::Compound(c) => ItemStack::from_nbt(host, c),
        _ => None,
    }
}

impl Held {
    /// The block is gone: its stacks drop where it stood.
    pub(super) fn drop(self, lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
        let mut stacks: Vec<ItemStack> = match self.from {
            Source::Slots(slots) | Source::Pot(slots) => slots.into_iter().flatten().collect(),
            Source::Data(_, stacks) => stacks,
            Source::Nothing => Vec::new(),
        };
        let waiting = self.spout.iter();
        stacks.extend(waiting.filter_map(|(id, n)| stacks::stack(&*lv.host, id, u32::from(*n))));
        stacks.extend(self.filter.map(|(stack, _)| stack));
        for stack in stacks {
            lv.drop_stack(center(pos), [0.0; 3], stack, 10);
        }
    }

    /// The block could not be broken: it holds them again.
    pub(super) fn put_back(self, lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
        if let Source::Pot(slots) = self.from {
            for refused in put_pot(lv, pos, slots) {
                lv.drop_stack(center(pos), [0.0; 3], refused, 10);
            }
            return;
        }
        let Some(e) = lv.host.block_entity(lv.level, pos) else {
            return;
        };
        if let Some(data) = self.unrolled {
            let _ = e.replace_data(&mut *lv.host, data);
            return;
        }
        match self.from {
            Source::Slots(slots) => {
                for refused in put_slots(lv, e, slots.len(), slots) {
                    lv.drop_stack(center(pos), [0.0; 3], refused, 10);
                }
            }
            Source::Data(data, _) => {
                let _ = e.replace_data(&mut *lv.host, data);
            }
            Source::Pot(_) | Source::Nothing => {}
        }
        if let Some((_, saved)) = self.filter {
            addon_filters::put_filter_item(lv, pos, saved);
        }
        put_spout(lv, pos, self.spout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::{num, put_back_blocks};
    use crate::glue::kinetics;
    use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
    use crate::glue::world::with_test_world;

    const AT: [i32; 3] = [3, 64, 3];
    const DIRT: &str = "minecraft:dirt";
    const BARREL: &str = "minecraft:barrel[facing=up,open=false]";
    const DEPOT: &str = "create:depot";
    const BASIN: &str = "create:basin[facing=down]";

    /// A block of the game's, its other state, its block entity's type and where it keeps stacks.
    const GAMES: [(&str, &str, &str, &str); 5] = [
        (
            "minecraft:copper_chest[facing=north]",
            "minecraft:waxed_copper_chest[facing=north]",
            "minecraft:chest",
            "Items",
        ),
        (
            "minecraft:chest[facing=north,type=left]",
            "minecraft:chest[facing=east,type=single]",
            "minecraft:chest",
            "Items",
        ),
        (
            BARREL,
            "minecraft:barrel[facing=east,open=false]",
            "minecraft:barrel",
            "Items",
        ),
        (
            "minecraft:lectern[facing=north,has_book=true]",
            "minecraft:lectern[facing=east,has_book=true]",
            "minecraft:lectern",
            "Book",
        ),
        (
            "minecraft:jukebox[has_record=true]",
            "minecraft:jukebox[has_record=false]",
            "minecraft:jukebox",
            "RecordItem",
        ),
    ];
    const SHULKER: [&str; 2] = [
        "minecraft:shulker_box[facing=up]",
        "minecraft:shulker_box[facing=east]",
    ];

    fn in_level(test: &str, run: impl Fn(&mut TestServer)) {
        let test = format!("glue::contraptions::landed_on::tests::{test}");
        isolated_assembly(&test, || {
            let mut extra: Vec<_> = GAMES.iter().flat_map(|g| [(g.0, 0), (g.1, 0)]).collect();
            extra.extend(SHULKER.map(|n| (n, 0)));
            extra.extend([DEPOT, BASIN].map(|n| (n, 0)));
            let (mut s, world) = TestServer::with_extra_states_and_items(&extra, &[DIRT], |r| {
                kinetics::register_kinetics(r);
                game_kinds(r, &GAMES.map(|g| g.2));
                game_kinds(r, &["minecraft:shulker_box"]);
                for name in GAMES.iter().flat_map(|g| [g.0, g.1]).chain(SHULKER) {
                    r.block_key(crate::glue::states::split(name).0);
                }
            });
            for name in [GAMES[0].0, GAMES[0].1] {
                s.tag_block(COPPER_CHESTS, name);
            }
            with_test_world(world, || run(&mut s));
        });
    }

    fn data(s: &TestServer, key: &str) -> Compound {
        let mut stack = s.stack(DIRT, 3).to_nbt(s).unwrap();
        let held = if key == "Items" {
            stack.insert("Slot".into(), Tag::Byte(4));
            Tag::List(vec![Tag::Compound(stack)])
        } else {
            Tag::Compound(stack)
        };
        let other = ("CustomName".into(), Tag::String("kept".into()));
        Compound::from([(key.into(), held), other])
    }

    /// Lands `name` at [`AT`]; whether it landed and the counts of dirt that dropped.
    fn land(s: &mut TestServer, name: &str) -> (bool, Vec<u32>) {
        s.dropped.clear();
        s.dropped_items.clear();
        let state = num(s.state(name));
        let landed = put_back_blocks(&mut s.level(), &[(AT, state)]).contains(&AT);
        let fell = s.dropped.iter().zip(&s.dropped_items);
        let dirt = fell.filter(|(_, (_, id))| id == DIRT).map(|((_, n), _)| *n);
        (landed, dirt.collect())
    }

    #[test]
    fn a_game_block_landed_on_by_its_kind_drops_what_it_held() {
        in_level(
            "a_game_block_landed_on_by_its_kind_drops_what_it_held",
            |s| {
                for (name, other, kind, key) in GAMES {
                    for landing in [name, other] {
                        s.game_entity(AT, name, kind, data(s, key));
                        assert_eq!(land(s, landing), (true, vec![3]), "{landing} on {name}");
                    }
                    let another = if name == BARREL { DEPOT } else { BARREL };
                    s.game_entity(AT, name, kind, data(s, key));
                    assert_eq!(land(s, another), (true, vec![3]), "{another} on {name}");
                }
                // A shulker box's loot carries its items.
                for landing in SHULKER {
                    s.game_entity(AT, SHULKER[0], "minecraft:shulker_box", data(s, "Items"));
                    assert_eq!(land(s, landing), (true, vec![]), "{landing}");
                }
            },
        );
    }

    #[test]
    fn a_decorated_pot_landed_on_drops_its_stack_and_keeps_it_where_it_stays() {
        const POT: &str = "minecraft:decorated_pot";
        let name = "a_decorated_pot_landed_on_drops_its_stack_and_keeps_it_where_it_stays";
        let name = format!("glue::contraptions::landed_on::tests::{name}");
        isolated_assembly(&name, || {
            let (mut s, world) = TestServer::with_extra_states(&[], &[(POT, 0)], |r| {
                r.block_key(POT);
            });
            with_test_world(world, || {
                let stack = s.pot(AT, 3).unwrap();
                let held = take(&mut s.level(), AT, true).unwrap();
                assert!(take(&mut s.level(), AT, true).is_none(), "taken twice");
                held.put_back(&mut s.level(), AT);
                let held = take(&mut s.level(), AT, true).unwrap();
                assert!(matches!(&held.from, Source::Pot(p) if *p == [Some(stack)]));
                held.drop(&mut s.level(), AT);
                assert_eq!(s.dropped.iter().map(|d| d.1).collect::<Vec<_>>(), [3]);
            });
        });
    }

    #[test]
    fn a_block_that_stays_keeps_what_it_holds() {
        in_level("a_block_that_stays_keeps_what_it_holds", |s| {
            s.refuse.insert(AT);
            for (name, other, kind, key) in GAMES {
                s.game_entity(AT, name, kind, data(s, key));
                assert_eq!(land(s, other), (false, vec![]), "{name}");
                assert_eq!(s.entity_data[&AT], data(s, key), "{name}");
            }
            // A chest nobody opened yet keeps its table.
            let (name, other, kind, key) = GAMES[0];
            let table = Compound::from([("LootTable".into(), Tag::String("a:b".into()))]);
            s.loot = data(s, key);
            s.game_entity(AT, name, kind, table.clone());
            assert_eq!(land(s, other), (false, vec![]));
            assert_eq!(s.entity_data[&AT], table);
            s.refuse.clear();
            assert_eq!(land(s, other), (true, vec![3]));
        });
    }

    /// Create's `IBE.onRemove` (`ItemHelper.dropContents`) and `BasinBlockEntity.destroy`.
    #[test]
    fn a_create_block_landed_on_by_its_kind_drops_its_slots() {
        in_level(
            "a_create_block_landed_on_by_its_kind_drops_its_slots",
            |s| {
                s.whole_transactions = true;
                let stand = |s: &mut TestServer, name: &str| {
                    s.container(AT, name, 9);
                    s.set_entity_kind(AT, kinetics::kind().unwrap());
                    s.entity_data.insert(AT, Compound::new());
                    for (slot, n) in [(0, 5), (8, 7)] {
                        let stack = s.stack(DIRT, n);
                        s.put_slot(AT, slot, Some(stack));
                    }
                };
                for (name, another) in [(DEPOT, BASIN), (BASIN, DEPOT)] {
                    stand(s, name);
                    assert_eq!(land(s, name), (true, vec![5, 7]), "{name}");
                    stand(s, name);
                    assert_eq!(land(s, another), (true, vec![5, 7]), "{another} on {name}");
                }
                stand(s, BASIN);
                put_spout(&mut s.level(), AT, vec![(DIRT.into(), 2)]);
                assert_eq!(land(s, BASIN), (true, vec![5, 7, 2]));
            },
        );
    }

    const GEAR: &str = "nosuchmod:gear";

    fn gear() -> Tag {
        Tag::compound([
            ("id", Tag::String(GEAR.into())),
            ("count", Tag::Int(3)),
            ("Slot", Tag::Byte(0)),
        ])
    }

    /// The host keeps a stack of a removed mod's item as it is, and drops it if it is still there.
    #[test]
    fn an_item_of_a_removed_mod_stays_in_the_data_beside_those_taken() {
        in_level(
            "an_item_of_a_removed_mod_stays_in_the_data_beside_those_taken",
            |s| {
                let (name, other, kind, key) = GAMES[2];
                let mut full = data(s, key);
                let Some(Tag::List(list)) = full.get_mut(&key.into()) else {
                    panic!("no list");
                };
                let known = list[0].clone();
                for order in [[gear(), known.clone()], [known, gear()]] {
                    full.insert(key.into(), Tag::List(order.to_vec()));
                    s.game_entity(AT, name, kind, full.clone());
                    let e = s.level().entity_at(AT).unwrap();
                    let left = |s: &TestServer| s.entity_data[&AT].get(&key.into()).cloned();
                    let held = take(&mut s.level(), AT, false).unwrap();
                    assert_eq!(left(s), Some(Tag::List(vec![gear()])));
                    held.put_back(&mut s.level(), AT);
                    assert_eq!(e.data(s), Some(full.clone()));

                    for landing in [other, DEPOT] {
                        s.game_entity(AT, name, kind, full.clone());
                        assert_eq!(land(s, landing), (true, vec![3]), "{landing}");
                    }
                    s.game_entity(AT, name, kind, full.clone());
                    s.refuse.insert(AT);
                    assert_eq!(land(s, other), (false, vec![]));
                    assert_eq!(s.entity_data[&AT], full);
                    s.refuse.clear();
                }
                // Alone under its key.
                let (name, _, kind, key) = GAMES[4];
                let full = Compound::from([
                    (key.into(), gear()),
                    ("CustomName".into(), Tag::String("kept".into())),
                ]);
                s.game_entity(AT, name, kind, full.clone());
                let _ = take(&mut s.level(), AT, false);
                assert_eq!(s.entity_data[&AT], full);
            },
        );
    }

    #[test]
    fn an_item_of_a_removed_mod_stays_in_its_slot_beside_those_taken() {
        in_level(
            "an_item_of_a_removed_mod_stays_in_its_slot_beside_those_taken",
            |s| {
                s.whole_transactions = true;
                let stand = |s: &mut TestServer, unknown: u32| {
                    s.container(AT, DEPOT, 9);
                    s.set_entity_kind(AT, kinetics::kind().unwrap());
                    s.entity_data.insert(AT, Compound::new());
                    s.unknown_slots = [(AT, unknown)].into();
                    for (slot, n) in [(1, 5), (8, 7)] {
                        let stack = s.stack(DIRT, n);
                        s.put_slot(AT, slot, Some(stack));
                    }
                };
                for unknown in [0, 4] {
                    stand(s, unknown);
                    let _ = take(&mut s.level(), AT, false);
                    assert!(s.unknown_slots.contains(&(AT, unknown)));
                    assert_eq!([1, 8].map(|i| s.level().slot(AT, i)), [None, None]);
                    for landing in [DEPOT, BASIN] {
                        stand(s, unknown);
                        assert_eq!(land(s, landing), (true, vec![5, 7]), "{landing}");
                    }
                    stand(s, unknown);
                    s.refuse.insert(AT);
                    assert_eq!(land(s, DEPOT), (false, vec![]));
                    s.refuse.clear();
                    assert!(s.unknown_slots.contains(&(AT, unknown)));
                    let back = [1, 8].map(|i| s.level().slot(AT, i).map(|s| s.count()));
                    assert_eq!(back, [Some(5), Some(7)]);
                }
            },
        );
    }

    /// A slot that takes its stack back no longer.
    #[test]
    fn what_a_block_that_stays_refuses_drops() {
        in_level("what_a_block_that_stays_refuses_drops", |s| {
            s.whole_transactions = true;
            s.container(AT, DEPOT, 9);
            s.set_entity_kind(AT, kinetics::kind().unwrap());
            let stack = s.stack(DIRT, 5);
            s.put_slot(AT, 0, Some(stack));
            let held = take(&mut s.level(), AT, true).unwrap();
            s.refuse_slots.insert(AT);
            s.dropped.clear();
            held.put_back(&mut s.level(), AT);
            assert_eq!(s.dropped.len(), 1);
        });
    }
}
