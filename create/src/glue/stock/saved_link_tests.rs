use super::*;
use crate::glue::entity_data::{self, join};
use crate::glue::kinetics::{kind, register_kinetics};
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::BlockUpdateFlags;
use create_engine::contraption::Transform;

const LINK: &str = "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]";
const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
const TICKER: &str = "create:stock_ticker[facing=north]";
const GAUGE: &str = "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
const AIR: &str = "minecraft:air";
const NET: Network = 5;
const NEW: Network = 9;
const POS: [i32; 3] = [4, 64, 4];

fn in_world(test: &str, run: impl FnOnce(&mut TestServer)) {
    isolated_assembly(&format!("glue::stock::saved_link_tests::{test}"), || {
        let extra = [(LINK, 0), (REQUESTER, 0), (TICKER, 0), (GAUGE, 0)];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, register_kinetics);
        with_test_world(world, || {
            note_level(s.level().level, 0);
            run(&mut s);
        });
    });
}

fn network_of(pos: [i32; 3]) -> Option<Network> {
    with(0, |n| n.links.get(&pos).and_then(|l| l.network))
}

#[test]
fn a_link_and_a_requester_read_back_their_network() {
    in_world("a_link_and_a_requester_read_back_their_network", |s| {
        let (link, requester) = ([0, 64, 0], [1, 64, 0]);
        with(0, |n| {
            let network = Some(NET);
            n.links.insert(link, Link { network, power: 7 });
            let mut r = Req {
                network,
                ..Req::default()
            };
            r.r.address = "depot".into();
            r.r.allow_partial = true;
            n.requesters.insert(requester, r);
        });
        let entities = entities(&s.level(), &|_| true);
        chunk_unload(0, [0, 0]);
        assert_eq!(network_of(link), None);
        assert!(with(0, |n| n.requesters.is_empty()));
        for (pos, fields) in &entities {
            chunk_load(&s.level(), &join(fields, *pos, "Pos", &SAVED));
        }
        with(0, |n| {
            let l = n.links[&link];
            assert_eq!((l.network, l.power), (Some(NET), 7));
            assert!(n.unloaded.values().all(Vec::is_empty));
            let r = &n.requesters[&requester];
            assert_eq!(r.network, Some(NET));
            assert_eq!((r.r.address.as_str(), r.r.allow_partial), ("depot", true));
        });
    });
}

#[test]
fn a_link_saved_without_its_network_rejoins_it_when_its_column_loads() {
    in_world(
        "a_link_saved_without_its_network_rejoins_it_when_its_column_loads",
        |s| {
            let (link, gone, far) = ([0, 64, 0], [2, 64, 0], [40, 64, 0]);
            s.place(link, LINK);
            s.place(far, LINK);
            s.unloaded.insert([2, 0]);
            with(0, |n| {
                n.unloaded.insert(NET, vec![link, gone, far]);
                n.rejoin = true;
            });
            rejoin_links(&s.level());
            assert_eq!(network_of(link), Some(NET));
            assert!(DIRTY.get());
            assert_eq!(with(0, |n| n.unloaded.clone()), [(NET, vec![far])].into());
            s.unloaded.clear();
            Stock.chunk_load(&mut s.level(), [2, 0], &Compound::new());
            rejoin_links(&s.level());
            assert_eq!(network_of(far), Some(NET));
            assert!(with(0, |n| n.unloaded.is_empty()));
        },
    );
}

#[test]
fn networks_that_both_name_a_lost_link_keep_their_owner_until_it_is_placed_again() {
    in_world(
        "networks_that_both_name_a_lost_link_keep_their_owner_until_it_is_placed_again",
        |s| {
            const OTHER: Network = 6;
            let link = [0, 64, 0];
            s.place(link, LINK);
            with(0, |n| {
                n.unloaded.extend([(NET, vec![link]), (OTHER, vec![link])]);
                n.rejoin = true;
            });
            let ownership = Ownership {
                owner: Some(7),
                locked: true,
            };
            OWNERS.with_borrow_mut(|o| o.insert(OTHER, ownership));
            rejoin_links(&s.level());
            assert_eq!(network_of(link), None);
            let saved = || {
                let links = with(0, |n| {
                    let named = n.unloaded.iter();
                    named
                        .flat_map(|(net, l)| l.iter().map(|p| (*p, *net)))
                        .collect()
                });
                let level: LevelNetworks<Key> = LevelNetworks {
                    links,
                    ..LevelNetworks::default()
                };
                st::save_networks(&[level], &OWNERS.with_borrow(Clone::clone), 0)
            };
            let kept = saved();
            assert_eq!(kept.len(), 2);
            assert!(
                kept.iter()
                    .any(|n| n.id == OTHER && n.ownership == ownership)
            );
            write(s, link, LINK, AIR, BY_HAND);
            write(s, link, AIR, LINK, BY_HAND);
            assert!(saved().is_empty());
        },
    );
}

const BY_HAND: BlockUpdateFlags = BlockUpdateFlags::NEIGHBORS;
/// What `/setblock` writes with.
const COMMAND: BlockUpdateFlags = BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;

fn notice(s: &TestServer, pos: [i32; 3], was: &str, is: &str, flags: BlockUpdateFlags) {
    let [was, is] = [was, is].map(|n| states::id_or_none(s.state(n)));
    Stock.block_changed(0, pos, was, is, flags);
}

/// A write of the game's own, which the mod is told of at once.
fn write(s: &mut TestServer, pos: [i32; 3], was: &str, is: &str, flags: BlockUpdateFlags) {
    s.place(pos, is);
    notice(s, pos, was, is, flags);
}

fn read(s: &mut TestServer, pos: [i32; 3], block: Block, data: &Compound) {
    entity_data::merged(&s.level(), pos, block, data);
}

/// `level_tick_post`: the data loaded in the tick is read, then the stock ticks.
fn tick(s: &mut TestServer) {
    entity_data::load(&mut s.level(), [0, 0], false);
    // The fake level answers no redstone signal.
    with(0, |n| n.neighbours.clear());
    level_tick(&mut s.level());
}

fn freq_of(net: Network) -> (&'static str, Tag) {
    ("Freq", freq(Some(net)))
}

fn data(s: &TestServer, block: Block, net: Network) -> Compound {
    let diamond = Tag::Compound(s.stack("minecraft:diamond", 7).to_nbt(s).unwrap());
    let (key, entry) = match block {
        Block::StockLink => ("StockLink", Tag::compound([freq_of(net)])),
        Block::StockTicker => (
            "StockTicker",
            Tag::compound([
                freq_of(net),
                ("PreviousAddress", Tag::String("depot".into())),
                ("ReceivedPayments", Tag::List(vec![diamond])),
            ]),
        ),
        Block::RedstoneRequester => (
            "Requester",
            Tag::compound([
                freq_of(net),
                ("State", Tag::IntArray(vec![0, 0, 1])),
                ("EncodedAddress", Tag::String("depot".into())),
            ]),
        ),
        _ => (
            "GaugePanels",
            Tag::compound([
                freq_of(net),
                ("Slot", Tag::Byte(1)),
                ("RecipeAddress", Tag::String("depot".into())),
            ]),
        ),
    };
    Compound::from([(key.into(), Tag::List(vec![entry]))])
}

const ALL: [(&str, Block); 4] = [
    (LINK, Block::StockLink),
    (TICKER, Block::StockTicker),
    (REQUESTER, Block::RedstoneRequester),
    (GAUGE, Block::FactoryGauge),
];

/// The network, address and payments kept for the block at `pos`.
fn kept(pos: [i32; 3]) -> (Option<Network>, String, usize) {
    let (address, payments) = with(0, |n| {
        let ticker = n.tickers.get(&pos);
        let address = ticker
            .map(|t| t.previous.clone())
            .or_else(|| n.requesters.get(&pos).map(|r| r.r.address.clone()))
            .or_else(|| {
                let panel = n.gauges.iter().find(|(p, _)| p.0 == pos);
                panel.map(|(_, g)| g.recipe_address.clone())
            });
        (address, ticker.map_or(0, |t| t.payments.len()))
    });
    (network_at(0, pos), address.unwrap_or_default(), payments)
}

fn full(block: Block, net: Network) -> (Option<Network>, String, usize) {
    let address = if block == Block::StockLink {
        ""
    } else {
        "depot"
    };
    let payments = usize::from(block == Block::StockTicker);
    (Some(net), address.to_owned(), payments)
}

fn empty() -> (Option<Network>, String, usize) {
    (None, String::new(), 0)
}

fn network_saved(net: Network) -> bool {
    let n = with(0, |n| {
        let links = n.links.iter().filter_map(|(p, l)| Some((*p, l.network?)));
        let riding = n.riding.iter();
        LevelNetworks::<Key> {
            links: links.collect(),
            riding: riding
                .flat_map(|(net, l)| l.iter().map(|p| (*p, *net)))
                .collect(),
            ..LevelNetworks::default()
        }
    });
    let saved = st::save_networks(&[n], &HashMap::new(), 0);
    saved.iter().any(|n| n.id == net)
}

#[test]
fn a_block_placed_with_data_keeps_it() {
    in_world("a_block_placed_with_data_keeps_it", |s| {
        for (name, block) in ALL {
            let data = data(s, block, NET);
            write(s, POS, AIR, name, COMMAND);
            read(s, POS, block, &data);
            DIRTY.set(false);
            tick(s);
            assert_eq!(kept(POS), full(block, NET), "{name}");
            let link = block == Block::StockLink;
            assert_eq!((DIRTY.get(), network_saved(NET)), (link, link), "{name}");
            write(s, POS, name, AIR, COMMAND);
            write(s, POS, AIR, name, COMMAND);
            tick(s);
            assert_eq!(kept(POS), empty(), "{name} placed plainly");
            assert!(!network_saved(NET), "{name}");
            write(s, POS, name, AIR, COMMAND);
        }
        assert!(s.dropped_items.is_empty());
    });
}

/// `/clone` copies the game's own data of a block entity and asks no `saveAdditional`.
#[test]
fn the_game_s_own_data_of_a_block_follows_what_it_saves() {
    in_world(
        "the_game_s_own_data_of_a_block_follows_what_it_saves",
        |s| {
            let held = |s: &mut TestServer, pos, key: &str| {
                let lv = s.level();
                let entity = lv.host.block_entity(lv.level, pos).unwrap();
                entity.data(&*lv.host).unwrap().get(&key.into()).cloned()
            };
            for (x, (name, block)) in (0..).zip(ALL) {
                let pos = [x, 64, 4];
                let data = data(s, block, NET);
                write(s, pos, AIR, name, COMMAND);
                read(s, pos, block, &data);
                tick(s);
                s.set_entity_kind(pos, kind().unwrap());
                s.entity_data.insert(pos, data.clone());
                entity_data::save(&mut s.level(), [0, 0]);
                let (_, key) = SAVED
                    .into_iter()
                    .find(|(_, k)| data.contains_key(&(*k).into()))
                    .unwrap();
                let before = held(s, pos, key);
                assert!(before.is_some(), "{name}");
                with(0, |n| {
                    n.links.entry(pos).and_modify(|l| l.power = 3);
                    n.tickers.entry(pos).and_modify(|t| t.payments.clear());
                    n.requesters
                        .entry(pos)
                        .and_modify(|r| r.r.address = "new".into());
                    for g in n.gauges.values_mut() {
                        g.count += 1;
                    }
                });
                entity_data::save(&mut s.level(), [0, 0]);
                assert!(
                    held(s, pos, key).is_some_and(|d| Some(d) != before),
                    "{name}"
                );
                write(s, pos, name, AIR, COMMAND);
            }
        },
    );
}

#[test]
fn a_block_replaced_in_one_tick_takes_its_own_data_only() {
    in_world(
        "a_block_replaced_in_one_tick_takes_its_own_data_only",
        |s| {
            for (name, block) in ALL {
                let [old, new] = [NET, NEW].map(|net| data(s, block, net));
                write(s, POS, AIR, name, BY_HAND);
                read(s, POS, block, &old);
                tick(s);
                s.dropped.clear();
                write(s, POS, name, AIR, BY_HAND);
                write(s, POS, AIR, name, BY_HAND);
                read(s, POS, block, &new);
                tick(s);
                assert_eq!(kept(POS), full(block, NEW), "{name}");
                let payments = usize::from(block == Block::StockTicker);
                assert_eq!(s.dropped.len(), payments, "{name}: the old one's, once");
                write(s, POS, name, AIR, COMMAND);

                write(s, POS, AIR, name, COMMAND);
                read(s, POS, block, &old);
                write(s, POS, name, AIR, COMMAND);
                write(s, POS, AIR, name, COMMAND);
                tick(s);
                assert_eq!(kept(POS), empty(), "{name}: nothing of one gone unread");
                write(s, POS, name, AIR, COMMAND);
            }
        },
    );
}

#[test]
fn a_command_taking_a_ticker_drops_nothing_and_a_player_drops_it_once() {
    in_world(
        "a_command_taking_a_ticker_drops_nothing_and_a_player_drops_it_once",
        |s| {
            let data = data(s, Block::StockTicker, NET);
            for (flags, drops) in [(COMMAND, 0), (BY_HAND, 1)] {
                write(s, POS, AIR, TICKER, COMMAND);
                read(s, POS, Block::StockTicker, &data);
                tick(s);
                write(s, POS, TICKER, AIR, flags);
                tick(s);
                tick(s);
                assert_eq!(s.dropped.len(), drops);
            }
        },
    );
}

#[test]
fn a_moving_structure_carries_the_data_and_keeps_the_network() {
    in_world(
        "a_moving_structure_carries_the_data_and_keeps_the_network",
        |s| {
            let to = [7, 64, 4];
            for (name, block) in ALL {
                let [own, other] = [NET, NEW].map(|net| data(s, block, net));
                write(s, POS, AIR, name, COMMAND);
                read(s, POS, block, &own);
                write(s, to, AIR, name, COMMAND);
                read(s, to, block, &other);
                tick(s);
                s.dropped.clear();

                let mut carried = Compound::new();
                let mut lv = s.level();
                Stock.carry_begin(&mut lv, &[POS].into());
                Stock.carry_out(&mut lv, POS, block, &mut carried);
                write(s, POS, name, AIR, BY_HAND);
                tick(s);
                assert_eq!(kept(POS), empty(), "{name}");
                assert!(s.dropped.is_empty(), "{name}: its payments ride with it");
                let link = block == Block::StockLink;
                assert_eq!(network_saved(NET), link, "{name}");
                let unloaded = || with(0, |n| n.unloaded_links(NET));
                assert_eq!(unloaded(), usize::from(link), "{name}");

                // It lands on another one; the mod hears of its own write later.
                let turn = Transform::NONE;
                Stock.carry_in(&mut s.level(), to, block, &carried, turn);
                tick(s);
                notice(s, to, AIR, name, BY_HAND);
                tick(s);
                assert_eq!(kept(to), full(block, NET), "{name}");
                assert_eq!((network_saved(NET), unloaded()), (link, 0), "{name}");
                assert!(!network_saved(NEW), "{name}");
                let payments = usize::from(block == Block::StockTicker);
                assert_eq!(s.dropped.len(), payments, "{name}: the other one's, once");
                write(s, to, name, AIR, COMMAND);
            }
        },
    );
}
