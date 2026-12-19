//! The filter items of creative crates, contraption controls and mechanical rollers, kept whole
//! by a click, a save, a structure and a clipboard.

use super::actors;
use crate::glue::contraptions::num;
use crate::glue::deployer_clicks::{self, PLAYER, POS, middle, run};
use crate::glue::entity_data::Entities;
use crate::glue::items::filters;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::trains::test_server::{BlockUse, ROLLER, TestServer};
use crate::glue::world::with_world;
use crate::glue::{SUBSYSTEMS, decor};
use crate::platform::{Compound, GameMode, ItemStack, Tag};
use create_engine::Block;
use create_engine::actors::{Carried, controls_slot, roller_slot};
use create_engine::filter::{BLACKLIST_KEY, Filter};
use create_engine::kinetics::Dir;

const CONTROLS: &str =
    "create:contraption_controls[facing=north,open=false,virtual=false,waterlogged=false]";
const CRATE: &str = "create:creative_crate[facing=north]";
const STATES: &[(&str, u16)] = &[(CRATE, 0), (CONTROLS, 0), (ROLLER, 0), (VAULT, 0)];
const VAULT: &str = "create:item_vault[axis=x,large=false]";
const ITEMS: &[&str] = &[
    "create:filter",
    "create:mechanical_drill",
    "create:item_vault",
    "create:clipboard",
    "minecraft:written_book",
];
const COAL: &str = "minecraft:coal";
const DRILL: &str = "create:mechanical_drill";

struct Slot {
    state: &'static str,
    block: Block,
    key: &'static str,
    at: [f64; 3],
    /// Another item the slot takes.
    takes: &'static str,
}

fn slots() -> [Slot; 3] {
    let facing = |state: &str| {
        let i = state.find("facing=").unwrap() + 7;
        let name = state[i..].split([',', ']']).next().unwrap();
        let named = |d: &Dir| format!("{d:?}").eq_ignore_ascii_case(name);
        Dir::ALL.into_iter().find(named).unwrap()
    };
    [
        Slot {
            state: CRATE,
            block: Block::CreativeCrate,
            key: "Supply",
            at: create_engine::decor::CRATE_SLOT,
            takes: COAL,
        },
        Slot {
            state: CONTROLS,
            block: Block::ContraptionControls,
            key: "Filter",
            at: controls_slot(facing(CONTROLS)).0,
            takes: DRILL,
        },
        Slot {
            state: ROLLER,
            block: Block::MechanicalRoller,
            key: "Filter",
            at: roller_slot(facing(ROLLER), true).0,
            takes: COAL,
        },
    ]
}

impl Slot {
    fn get(&self, pos: [i32; 3]) -> Option<Filter> {
        match self.block {
            Block::CreativeCrate => decor::crate_supply_of(0, pos),
            b => actors::mounted_filter(0, pos, b == Block::MechanicalRoller),
        }
    }

    fn set(&self, s: &mut TestServer, pos: [i32; 3], stack: Option<&ItemStack>) {
        let filter = stack.map(|i| filters::filter_of(s, i));
        match self.block {
            Block::CreativeCrate => drop(decor::set_crate_supply(0, pos, filter)),
            b => {
                let roller = b == Block::MechanicalRoller;
                actors::set_mounted_filter(&mut s.level(), pos, roller, filter);
            }
        }
    }

    /// Whether the slot at `pos` holds `stack`, its components too.
    fn holds(&self, s: &TestServer, pos: [i32; 3], stack: &ItemStack) -> bool {
        self.get(pos)
            .and_then(|f| filters::filter_stack(s, &f))
            .is_some_and(|i| i.is_stackable_with(stack))
    }

    fn click(&self, s: &mut TestServer, held: Option<&ItemStack>) {
        const USES: &[BlockUse] = &[
            decor::clicks::use_item,
            decor::clicks::use_empty,
            actors::click_mounted,
        ];
        let at = [0, 1, 2].map(|i| f64::from(POS[i]) + self.at[i]);
        let uses = match self.block {
            Block::CreativeCrate => &USES[..2],
            _ => &USES[2..],
        };
        assert!(
            s.click(PLAYER, held, (POS, Dir::Up, at), uses)
                .consumes_action(),
            "{}",
            self.state
        );
    }
}

fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
    deployer_clicks::clear(s, pos);
    with_world(|w| w.dims[0].dropped_filters.clear());
    deployer_clicks::place(s, pos, name);
}

/// [`run`] with the items the slots take, coal placing stone for the roller.
fn with_slots(test: &str, f: impl FnOnce(&mut TestServer)) {
    run(
        &format!("glue::contraptions::filter_tests::{test}"),
        STATES,
        ITEMS,
        |s| {
            actors::add_controlled(DRILL);
            let stone = s.state(crate::glue::trains::test_server::STONE).block();
            let vault = s.state(VAULT).block();
            let items = [COAL, "create:item_vault"].map(|i| s.stack(i, 1).item());
            s.block_items.extend([(stone, items[0]), (vault, items[1])]);
            f(s);
        },
    );
}

fn deny_list(s: &TestServer) -> ItemStack {
    let mut list = s.filter_of_items(&[s.stack(COAL, 1)]);
    crate::glue::items::set_custom(
        &mut list,
        &[
            (BLACKLIST_KEY, Some(Tag::Byte(1))),
            ("Other", Some(Tag::Int(7))),
        ],
    );
    list
}

/// `FilteringBehaviour.onShortInteract`: the filter item a slot held comes back as another item
/// takes its place or an empty hand clears it, in creative only to who has none like it.
#[test]
fn a_click_gives_back_the_filter_item_a_slot_held() {
    with_slots("a_click_gives_back_the_filter_item_a_slot_held", |s| {
        let list = deny_list(s);
        for slot in slots() {
            let name = slot.state;
            place(s, POS, name);
            let takes = s.stack(slot.takes, 3);
            for mode in [GameMode::Survival, GameMode::Creative] {
                s.set_game_mode(PLAYER, mode);
                for held in [Some(&takes), None] {
                    s.empty(PLAYER);
                    slot.set(s, POS, Some(&list));
                    slot.click(s, held);
                    assert_eq!(slot.get(POS).is_some(), held.is_some(), "{name}");
                    let mut has: Vec<_> = held
                        .map(|_| (slot.takes.to_owned(), 3))
                        .into_iter()
                        .collect();
                    has.push(("create:filter".into(), 1));
                    assert_eq!(s.carried(PLAYER), has, "{name} {mode:?}");
                    let player = crate::glue::player_of(s, PLAYER).unwrap();
                    let kept = player.inventory_slots(s).unwrap();
                    assert!(
                        kept.iter().any(|(_, i)| i.is_stackable_with(&list)),
                        "{name}"
                    );
                }
            }
        }
    });
}

#[test]
fn a_crate_takes_a_filter_item_out_of_the_hand() {
    with_slots("a_crate_takes_a_filter_item_out_of_the_hand", |s| {
        let [slot, ..] = slots();
        let list = deny_list(s);
        for (mode, left) in [(GameMode::Survival, 0), (GameMode::Creative, 1)] {
            place(s, POS, CRATE);
            slot.set(s, POS, None);
            s.empty(PLAYER);
            s.set_game_mode(PLAYER, mode);
            slot.click(s, Some(&list));
            assert!(slot.holds(s, POS, &list));
            assert_eq!(s.carried(PLAYER).len(), left, "{mode:?}");
        }
        // One of its own kind in creative: no second one.
        slot.click(s, Some(&list));
        assert_eq!(s.carried(PLAYER), [("create:filter".to_owned(), 1)]);
    });
}

/// What the controls or a roller refuse stays in the hand, and what they held stays there.
#[test]
fn a_refused_click_moves_no_item() {
    with_slots("a_refused_click_moves_no_item", |s| {
        let list = deny_list(s);
        let vault = s.stack("create:item_vault", 2);
        for slot in &slots()[1..] {
            place(s, POS, slot.state);
            s.set_game_mode(PLAYER, GameMode::Survival);
            for refused in [&list, &vault] {
                s.empty(PLAYER);
                slot.set(s, POS, Some(&list));
                slot.click(s, Some(refused));
                assert!(slot.holds(s, POS, &list), "{}", slot.state);
                let player = crate::glue::player_of(s, PLAYER).unwrap();
                let has = player.inventory_slots(s).unwrap();
                assert!(
                    matches!(&has[..], [(_, i)] if i == refused),
                    "{}",
                    slot.state
                );
            }
        }
    });
}

/// `isValidMaterial` asks the block, which the game knows no block entity of on Create's own.
#[test]
fn a_roller_paves_with_no_block_that_has_a_block_entity() {
    with_slots(
        "a_roller_paves_with_no_block_that_has_a_block_entity",
        |s| {
            let lv = s.level();
            assert!(actors::mounted_takes(&lv, true, Some(COAL)));
            assert!(!actors::mounted_takes(&lv, true, Some("create:item_vault")));
        },
    );
}

/// `RollerBlockEntity.acceptSharedValues`: rollers in line take a plain filter and the mode, and
/// no filter item; one whose place is taken falls once.
#[test]
fn rollers_in_line_make_no_second_filter_item() {
    use create_engine::actors::RollingMode;
    with_slots("rollers_in_line_make_no_second_filter_item", |s| {
        let [.., slot] = slots();
        let line = [-1, 0, 1].map(|x| [POS[0] + x, POS[1], POS[2]]);
        let list = deny_list(s);
        let coal = s.stack(COAL, 1);
        let modes =
            || line.map(|p| with_world(|w| w.dims[0].rollers.get(&p).map(|r| r.1)).flatten());
        let fell = |s: &TestServer| -> Vec<_> {
            let fell = with_world(|w| std::mem::take(&mut w.dims[0].dropped_filters)).unwrap();
            fell.iter()
                .map(|(p, f)| {
                    let stack = filters::filter_stack(s, f).unwrap();
                    (*p, stack.is_stackable_with(&list))
                })
                .collect()
        };
        for p in line {
            place(s, p, ROLLER);
            slot.set(s, p, None);
        }

        // A mode picked on the one with the list, whose own filter stays.
        with_world(|w| {
            w.dims[0].rollers.entry(line[1]).or_default().0 = Some(filters::filter_of(s, &list))
        });
        actors::set_roller_mode(&mut s.level(), line[1], 2);
        assert_eq!(modes(), [Some(RollingMode::ALL[2]); 3]);
        assert!(slot.get(line[0]).is_none() && slot.get(line[2]).is_none());
        assert!(slot.holds(s, line[1], &list));
        assert_eq!(fell(s), []);

        // A plain filter goes to all; the list falls where it was.
        slot.set(s, line[0], Some(&coal));
        assert!(line.iter().all(|p| slot.holds(s, *p, &coal)));
        assert_eq!(fell(s), [(line[1], true)]);

        // One placed beside a list takes the mode alone, then shares its empty filter.
        slot.set(s, line[0], None);
        place(s, line[2], ROLLER);
        with_world(|w| {
            w.dims[0].rollers.remove(&line[2]);
            let held = w.dims[0].rollers.entry(line[1]).or_default();
            *held = (Some(filters::filter_of(s, &list)), RollingMode::ALL[1]);
        });
        actors::ROLLERS_PLACED.with_borrow_mut(|r| *r = vec![(0, line[2])]);
        actors::tick_mounted(&mut s.level());
        assert_eq!(modes(), [Some(RollingMode::ALL[1]); 3]);
        assert!(line.iter().all(|p| slot.get(*p).is_none()));
        assert_eq!(fell(s), [(line[1], true)]);
    });
}

/// A roller counts and takes only what its filter passes, the components of a filter item's
/// entries and its deny setting too.
#[test]
fn a_roller_counts_and_takes_what_its_filter_passes() {
    use create_engine::actors::{Actor, Kind, Probe as _};
    with_slots("a_roller_counts_and_takes_what_its_filter_passes", |s| {
        let key = [40, 64, 0];
        let stacks = [s.stack(DRILL, 5), s.stack(COAL, 3)];
        actors::set_carried_storage(0, key, vec![([0; 3], stacks.map(Some).to_vec().into())]);
        let mut roller = Actor::new([0; 3], Kind::Roller, Dir::North, -1);
        for (filter, count, left) in [
            (filters::filter_of(s, &s.stack(COAL, 1)), 3, [5, 2]),
            (filters::filter_of(s, &deny_list(s)), 5, [4, 2]),
        ] {
            let lv = s.level();
            let counted = actors::Reader { lv: &lv, key }.material(Some(&filter));
            assert_eq!(counted, count);
            roller.filter = Some(filter);
            actors::pave(&mut s.level(), key, &roller, [40, 60, 0]);
            let has = actors::storage_stacks(0, key);
            assert_eq!(has.iter().map(|i| i.count()).collect::<Vec<_>>(), left);
        }
    });
}

/// `BottomlessItemHandler`: a crate gives its supply with its components.
#[test]
fn a_crate_gives_its_supply_whole() {
    with_slots("a_crate_gives_its_supply_whole", |s| {
        let [slot, ..] = slots();
        place(s, POS, CRATE);
        let mut named = s.stack(COAL, 1);
        crate::glue::items::set_custom(&mut named, &[("Other", Some(Tag::Int(7)))]);
        for stack in [named, deny_list(s)] {
            slot.set(s, POS, Some(&stack));
            let given = decor::crate_supply(&s.level(), POS).unwrap();
            assert!(given.is_stackable_with(&stack));
        }
    });
}

/// A filter item of any size is saved whole, and the id older versions saved is read.
#[test]
fn a_slot_s_filter_is_saved_whole_and_read_from_older_saves() {
    with_slots(
        "a_slot_s_filter_is_saved_whole_and_read_from_older_saves",
        |s| {
            let long = s.filter_of_items(&[s.long_book()]);
            for slot in slots() {
                let name = slot.state;
                place(s, POS, name);
                for (stack, big) in [(deny_list(s), false), (long.clone(), true)] {
                    slot.set(s, POS, Some(&stack));
                    let mut out = Entities::default();
                    for sub in SUBSYSTEMS {
                        sub.save_entities(&s.level(), [0, 0], &mut out);
                    }
                    let saved = out[&POS].clone();
                    let bytes = Tag::Compound(saved.clone()).to_network_bytes().unwrap();
                    assert_eq!(bytes.len() > 65_535, big, "{name}");
                    slot.set(s, POS, None);
                    for sub in SUBSYSTEMS {
                        sub.load_entity(&mut s.level(), POS, slot.block, &saved);
                    }
                    assert!(slot.holds(s, POS, &stack), "{name}");

                    // `/setblock` with the filter alone.
                    slot.set(s, POS, None);
                    let only = Compound::from([(slot.key.into(), saved[&slot.key.into()].clone())]);
                    for sub in SUBSYSTEMS {
                        sub.load_entity(&mut s.level(), POS, slot.block, &only);
                    }
                    assert!(slot.holds(s, POS, &stack), "{name}");

                    let mut older = saved;
                    let filter = Tag::String("create:filter".into());
                    older.insert(slot.key.into(), filter);
                    for sub in SUBSYSTEMS {
                        sub.load_entity(&mut s.level(), POS, slot.block, &older);
                    }
                    let blank = s.stack("create:filter", 1);
                    assert!(slot.holds(s, POS, &blank), "{name}");
                }
            }
        },
    );
}

/// The controls' and a roller's filter rides whole in a structure's save, lands whole, and falls
/// where its block can't go back.
#[test]
fn a_structure_brings_back_the_whole_filter() {
    with_slots("a_structure_brings_back_the_whole_filter", |s| {
        let long = s.filter_of_items(&[s.long_book()]);
        let to = [POS[0] + 5, POS[1], POS[2]];
        for slot in &slots()[1..] {
            let name = slot.state;
            let id = num(s.state(name));
            for (stack, lands) in [
                (deny_list(s), true),
                (long.clone(), true),
                (deny_list(s), false),
            ] {
                place(s, POS, name);
                slot.set(s, POS, Some(&stack));
                let blocks = [([0; 3], id)];
                let (carried, _) = actors::carry_extras(&mut s.level(), POS, &blocks, |_| false);
                assert!(slot.get(POS).is_none(), "{name}");
                let mut saved = Compound::new();
                actors::extras_to_nbt(&mut saved, &carried);
                assert!(Tag::Compound(saved.clone()).to_network_bytes().is_ok());
                let mut read: Carried = actors::extras_from_nbt(s, &saved);
                place(s, to, name);
                slot.set(s, to, None);
                let at = |_| to;
                actors::release_extras(&mut s.level(), &mut read, at, |_| lands);
                assert_eq!(slot.holds(s, to, &stack), lands, "{name}");
                let fell = with_world(|w| std::mem::take(&mut w.dims[0].dropped_filters)).unwrap();
                let fell: Vec<_> = fell
                    .iter()
                    .map(|(p, f)| {
                        (
                            *p,
                            filters::filter_stack(s, f)
                                .unwrap()
                                .is_stackable_with(&stack),
                        )
                    })
                    .collect();
                let want = if lands { vec![] } else { vec![(to, true)] };
                assert_eq!(fell, want, "{name}");
            }
        }
    });
}

/// Controls turned off by a whole item turn off what it is alone; a save's empty filter and the
/// `*` of older ones are every actor.
#[test]
fn a_structure_s_kinds_turned_off_are_saved_whole() {
    with_slots("a_structure_s_kinds_turned_off_are_saved_whole", |s| {
        let mut named = s.stack(DRILL, 1);
        crate::glue::items::set_custom(&mut named, &[("Other", Some(Tag::Int(7)))]);
        let carried = Carried {
            disabled: vec![Some(filters::filter_of(s, &named)), None],
            ..Carried::default()
        };
        let mut saved = Compound::new();
        actors::extras_to_nbt(&mut saved, &carried);
        let read = actors::extras_from_nbt(s, &saved);
        assert_eq!(read.disabled, carried.disabled);
        assert_ne!(read.disabled[0], Some(DRILL.into()));
        let older = [DRILL, "*"].map(|i| Tag::String(i.into()));
        saved.insert("Off".into(), Tag::List(older.into()));
        let read = actors::extras_from_nbt(s, &saved);
        assert_eq!(read.disabled, [Some(DRILL.into()), None]);
    });
}

/// `ClipboardValueSettingsHandler`: a filter is copied and pasted whole; what a slot refuses
/// takes no filter item and gives none.
#[test]
fn a_clipboard_copies_the_whole_filter() {
    use crate::glue::redstone::clipboard_values::copy_paste;
    with_slots("a_clipboard_copies_the_whole_filter", |s| {
        let to = [POS[0] + 2, POS[1], POS[2]];
        let clipboard = s.stack("create:clipboard", 1);
        let long = s.long_book();
        let list = deny_list(s);
        for slot in slots() {
            let name = slot.state;
            let accepts = slot.block == Block::CreativeCrate;
            let mut copied = s.stack(slot.takes, 1);
            crate::glue::items::set_custom(&mut copied, &[("Other", Some(Tag::Int(7)))]);
            let side = middle(Dir::Up).1;
            for (stack, pasted) in [(&copied, true), (&list, accepts), (&long, accepts)] {
                for pos in [POS, to] {
                    place(s, pos, name);
                }
                slot.set(s, POS, Some(stack));
                slot.set(s, to, None);
                s.empty(PLAYER);
                s.set_game_mode(PLAYER, GameMode::Survival);
                s.act(PLAYER, Some(&list));
                let player = crate::glue::player_of(s, PLAYER).unwrap();
                copy_paste(&mut s.level(), player, [POS, to], side, &clipboard);
                assert_eq!(slot.holds(s, to, stack), pasted, "{name}");
                let spent = usize::from(pasted && stack == &list);
                assert_eq!(s.carried(PLAYER).len(), 1 - spent, "{name}");
            }
        }
    });
}
