use super::*;
use crate::glue::contraptions::actors;
use crate::glue::entity_data::{self, join};
use crate::glue::kinetics::{kind, register_kinetics};
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::BlockUpdateFlags;
use create_engine::contraption::Transform;

const LINK: &str = "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]";
const SIDE: &str = "create:stock_link[face=wall,facing=north,powered=false,waterlogged=false]";
const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
const TICKER: &str = "create:stock_ticker[facing=north]";
const GAUGE: &str = "create:factory_gauge[face=wall,facing=north,powered=false,waterlogged=false]";
const PACKAGER: &str = "create:packager[facing=north,linked=false,powered=false]";
const LINKED: &str = "create:packager[facing=north,linked=true,powered=false]";
const BARREL: &str = "minecraft:barrel[facing=north,open=false]";
const AIR: &str = "minecraft:air";
const NET: Network = 5;
const NEW: Network = 9;
const POS: [i32; 3] = [4, 64, 4];

fn in_world(test: &str, run: impl FnOnce(&mut TestServer)) {
    fn register(r: &mut dyn Registrar) {
        register_kinetics(r);
        NETWORKS.register(r);
    }
    isolated_assembly(&format!("glue::stock::saved_link_tests::{test}"), || {
        let extra = [
            (LINK, 0),
            (SIDE, 1),
            (REQUESTER, 0),
            (TICKER, 0),
            (GAUGE, 0),
            (PACKAGER, 0),
            (LINKED, 1),
            (BARREL, 0),
        ];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, register);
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
            SHARED.with_borrow_mut(|s| s.owners.extend([(NET, ownership), (OTHER, ownership)]));
            rejoin_links(&s.level());
            assert_eq!(network_of(link), None);
            let saved = || {
                let links = with(0, |n| {
                    let named = n.unloaded.iter();
                    named
                        .flat_map(|(net, l)| l.iter().map(|p| (*p, *net)))
                        .collect()
                });
                let level = LevelNetworks {
                    links,
                    ..LevelNetworks::default()
                };
                SHARED.with_borrow(|shared| st::save_networks(&[level], shared, 0))
            };
            let kept = saved();
            assert_eq!(kept.len(), 2);
            assert!(
                kept.iter()
                    .any(|n| n.id == OTHER && n.ownership == ownership)
            );
            // Neither was its own: breaking it ends neither, over a restart too.
            LOADED.set(true);
            write(s, link, LINK, AIR, BY_HAND);
            tick(s);
            assert!(with(0, |n| n.unloaded.is_empty()));
            let kept = saved();
            assert_eq!(kept.len(), 2);
            assert!(kept.iter().all(|n| n.ownership == ownership));
            // Another player's link tuned to it finds it as it was.
            write(s, link, AIR, LINK, BY_HAND);
            JOINS.with_borrow_mut(|j| j.push((0, Some(OTHER), link, 8)));
            tick(s);
            assert_eq!(network_of(link), Some(OTHER));
            assert_eq!(owner_of(OTHER), Some(ownership));
            write(s, link, LINK, AIR, BY_HAND);
            tick(s);
            assert_eq!(owner_of(OTHER), None);
        },
    );
}

fn owner_of(net: Network) -> Option<Ownership> {
    SHARED.with_borrow(|s| s.owners.get(&net).copied())
}

/// `net` with an owner, a lock and a promise.
fn owned(net: Network, s: &TestServer) {
    LOADED.set(true);
    let ownership = Ownership {
        owner: Some(7),
        locked: true,
    };
    let promised = Key::of(&s.stack("minecraft:diamond", 1));
    SHARED.with_borrow_mut(|s| {
        s.owners.insert(net, ownership);
        s.promises.entry(net).or_default().add(promised, 3, 0);
    });
}

/// Whether `net` has its owner and its promises, both or neither.
fn stands(net: Network) -> bool {
    let promised = SHARED.with_borrow(|s| s.promises.contains_key(&net));
    let owned = owner_of(net).is_some();
    assert_eq!(owned, promised);
    owned
}

fn ride(from: [i32; 3]) -> Ride {
    Ride { from, id: Some(1) }
}

/// `linkRemoved`.
#[test]
fn a_network_goes_with_its_last_link() {
    in_world("a_network_goes_with_its_last_link", |s| {
        let (one, two) = ([4, 64, 4], [5, 64, 4]);
        let put = |s: &mut TestServer, pos| {
            write(s, pos, AIR, LINK, COMMAND);
            let data = data(s, Block::StockLink, NET);
            read(s, pos, Block::StockLink, &data);
            tick(s);
        };
        for (flags, saving) in [(BY_HAND, false), (COMMAND, false), (BY_HAND, true)] {
            put(s, one);
            put(s, two);
            owned(NET, s);
            write(s, one, LINK, AIR, flags);
            tick(s);
            assert!(stands(NET), "another link is on it");
            DIRTY.set(false);
            write(s, two, LINK, AIR, flags);
            if saving {
                end_unlinked();
            } else {
                tick(s);
            }
            assert!(!stands(NET));
            assert!(DIRTY.get());
        }

        // A block over it is told of a link gone in the same way.
        put(s, one);
        owned(NET, s);
        write(s, one, LINK, TICKER, BY_HAND);
        tick(s);
        assert!(!stands(NET));
        write(s, one, TICKER, AIR, COMMAND);

        // One moved within a tick (`/clone .. move`) keeps it.
        put(s, one);
        owned(NET, s);
        write(s, one, LINK, AIR, COMMAND);
        put(s, two);
        assert!(stands(NET));
        write(s, two, LINK, AIR, COMMAND);
        tick(s);
        assert!(!stands(NET));
    });
}

#[test]
fn a_network_outlives_links_unloaded_riding_or_in_another_level() {
    in_world(
        "a_network_outlives_links_unloaded_riding_or_in_another_level",
        |s| {
            let far = [40, 64, 4];
            type Claim = fn(&mut Net, [i32; 3]);
            let claims: [(usize, Claim); 4] = [
                (0, |n, p| n.unloaded.entry(NET).or_default().push(p)),
                (1, |n, p| n.unloaded.entry(NET).or_default().push(p)),
                (1, |n, p| n.riding.add(NET, ride(p))),
                (1, |n, p| {
                    let network = Some(NET);
                    n.links.insert(p, Link { network, power: 0 });
                }),
            ];
            for (dim, claim) in claims {
                write(s, POS, AIR, LINK, COMMAND);
                let data = data(s, Block::StockLink, NET);
                read(s, POS, Block::StockLink, &data);
                tick(s);
                owned(NET, s);
                with(dim, |n| claim(n, far));
                write(s, POS, LINK, AIR, BY_HAND);
                tick(s);
                assert!(stands(NET));
                with(dim, |n| {
                    n.unloaded.clear();
                    n.riding = Riding::default();
                    n.links.clear();
                });
            }

            // Its column leaving is no end of a link.
            write(s, POS, AIR, LINK, COMMAND);
            let data = data(s, Block::StockLink, NET);
            read(s, POS, Block::StockLink, &data);
            tick(s);
            chunk_unload(0, [0, 0]);
            tick(s);
            assert!(stands(NET));

            // Nor is its coming back a change to save.
            DIRTY.set(false);
            read(s, POS, Block::StockLink, &data);
            tick(s);
            assert_eq!(with(0, |n| n.unloaded_links(NET)), 0);
            assert!(!DIRTY.get());
        },
    );
}

/// A link broken in the tick its column came in, its data not read.
#[test]
fn a_link_broken_before_it_is_read_ends_its_network() {
    in_world("a_link_broken_before_it_is_read_ends_its_network", |s| {
        s.place(POS, LINK);
        with(0, |n| {
            n.unloaded.insert(NET, vec![POS]);
        });
        owned(NET, s);
        write(s, POS, LINK, AIR, BY_HAND);
        tick(s);
        assert!(!stands(NET));
    });
}

#[test]
fn a_command_over_a_link_on_no_network_frees_its_place() {
    in_world("a_command_over_a_link_on_no_network_frees_its_place", |s| {
        const OTHER: Network = 6;
        write(s, POS, AIR, LINK, COMMAND);
        let name = |n: &mut Net| {
            n.unloaded.extend([(NET, vec![POS]), (OTHER, vec![POS])]);
        };
        with(0, name);
        owned(NET, s);
        // Its lamp or water changes.
        write(s, POS, LINK, SIDE, BY_HAND);
        assert_eq!(with(0, |n| n.unloaded.len()), 2);
        write(s, POS, SIDE, LINK, COMMAND);
        tick(s);
        assert!(with(0, |n| n.unloaded.is_empty()));
        assert!(stands(NET));

        // One on a network stays on it.
        let data = data(s, Block::StockLink, NET);
        read(s, POS, Block::StockLink, &data);
        tick(s);
        write(s, POS, LINK, SIDE, COMMAND);
        tick(s);
        assert_eq!(network_of(POS), Some(NET));
        assert!(stands(NET));
    });
}

/// `StockKeeperLockPacket`: a ticker left on a network without links locks nothing.
#[test]
fn only_a_network_there_is_can_be_locked() {
    in_world("only_a_network_there_is_can_be_locked", |s| {
        let lv = s.level();
        let player = lv.host.fake_player(lv.level, 7, "Owner").unwrap();
        write(s, POS, AIR, TICKER, COMMAND);
        let data = data(s, Block::StockTicker, NET);
        read(s, POS, Block::StockTicker, &data);
        tick(s);
        assert_eq!(may_administrate(0, POS, player), (true, false));
        set_locked(0, POS, player, true);
        assert_eq!(owner_of(NET), None);
        for riding in [false, true] {
            with(1, |n| {
                if riding {
                    n.riding.add(NET, ride(POS));
                } else {
                    n.unloaded.insert(NET, vec![POS]);
                }
            });
            assert_eq!(may_administrate(0, POS, player), (true, true));
            set_locked(0, POS, player, true);
            assert!(is_locked(0, POS));
            SHARED.take();
            with(1, |n| {
                n.riding = Riding::default();
                n.unloaded.clear();
            });
        }
    });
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
        LevelNetworks {
            links: links.collect(),
            riding: n.riding.iter().collect(),
        }
    });
    let saved = st::save_networks(&[n], &Shared::<Key>::default(), 0);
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

fn link_on(net: Network, s: &mut TestServer, pos: [i32; 3]) {
    write(s, pos, AIR, LINK, COMMAND);
    let data = data(s, Block::StockLink, net);
    read(s, pos, Block::StockLink, &data);
    tick(s);
}

/// The structure `key` takes the link at [`POS`].
fn takes(s: &mut TestServer, key: [i32; 3]) {
    actors::carry_storage(&mut s.level(), key, POS, &[([0; 3], 0)]);
    write(s, POS, LINK, AIR, COMMAND);
    tick(s);
    assert!(actors::has_test_held(0, key));
}

/// The structure `key` sets its link down at `to`, where there may be no room.
fn lands(s: &mut TestServer, key: [i32; 3], to: [i32; 3], room: bool) {
    if room {
        s.place(to, LINK);
    }
    actors::release_storage(&mut s.level(), key, |_| to, |_| room);
    if room {
        notice(s, to, AIR, LINK, BY_HAND);
    }
    tick(s);
    assert_eq!(network_of(to), room.then_some(NET));
}

const ONE: [i32; 3] = [100, 64, 0];
const TWO: [i32; 3] = [101, 64, 0];

/// Two structures built at one place each take a link of the network there.
#[test]
fn a_network_outlives_each_link_taken_from_one_place() {
    in_world("a_network_outlives_each_link_taken_from_one_place", |s| {
        let (here, there) = ([7, 64, 4], [9, 64, 4]);
        // The second is set with its data, or by a player.
        for by_hand in [false, true] {
            link_on(NET, s, POS);
            owned(NET, s);
            takes(s, ONE);
            if by_hand {
                write(s, POS, AIR, LINK, BY_HAND);
                JOINS.with_borrow_mut(|j| j.push((0, Some(NET), POS, 8)));
                tick(s);
            } else {
                link_on(NET, s, POS);
            }
            takes(s, TWO);
            assert_eq!(with(0, |n| n.riding.count(NET)), 2);
            lands(s, TWO, there, true);
            write(s, there, LINK, AIR, BY_HAND);
            tick(s);
            assert!(stands(NET), "the first one rides");
            // One more set there and broken changes nothing.
            link_on(NET, s, POS);
            write(s, POS, LINK, AIR, BY_HAND);
            tick(s);
            assert!(stands(NET), "the first one rides");
            lands(s, ONE, here, true);
            assert!(stands(NET));
            assert_eq!(with(0, |n| n.unloaded_links(NET)), 0);
            write(s, here, LINK, AIR, BY_HAND);
            tick(s);
            assert!(!stands(NET));
        }
    });
}

/// `Contraption.addBlocksToWorld` drops one that finds no room without `destroy`: its network keeps
/// the place it was taken from until a link of it there goes (`totalLinks` has a place once).
#[test]
fn a_link_that_can_t_land_is_let_go_where_it_was_taken() {
    in_world("a_link_that_can_t_land_is_let_go_where_it_was_taken", |s| {
        let elsewhere = [7, 64, 4];
        for by_hand in [false, true] {
            link_on(NET, s, POS);
            owned(NET, s);
            takes(s, ONE);
            link_on(NET, s, POS);
            takes(s, TWO);
            lands(s, ONE, elsewhere, false);
            link_on(NET, s, elsewhere);
            write(s, elsewhere, LINK, AIR, BY_HAND);
            link_on(NEW, s, POS);
            write(s, POS, LINK, AIR, BY_HAND);
            tick(s);
            assert!(stands(NET), "as in Create");
            assert_eq!(with(0, |n| n.unloaded_links(NET)), 2);
            DIRTY.set(false);
            if by_hand {
                write(s, POS, AIR, LINK, BY_HAND);
                JOINS.with_borrow_mut(|j| j.push((0, Some(NET), POS, 8)));
                tick(s);
            } else {
                link_on(NET, s, POS);
            }
            assert!(DIRTY.get());
            assert_eq!(with(0, |n| n.unloaded_links(NET)), 1);
            write(s, POS, LINK, AIR, BY_HAND);
            tick(s);
            assert!(stands(NET), "the other one rides");
            lands(s, TWO, elsewhere, true);
            write(s, elsewhere, LINK, AIR, BY_HAND);
            tick(s);
            assert!(!stands(NET));
        }
    });
}

#[test]
fn networks_come_back_over_a_restart() {
    in_world("networks_come_back_over_a_restart", |s| {
        use crate::platform::prelude::ConfigServerHost as _;
        assert!(s.world_dir().is_some());
        let (far, alone) = ([40, 64, 4], 6);
        link_on(NET, s, POS);
        owned(NET, s);
        for key in [ONE, TWO] {
            link_on(NET, s, POS);
            takes(s, key);
        }
        lands(s, ONE, far, false);
        // One of a version that gave a ride no number.
        let old = Ride {
            from: POS,
            id: Some(0),
        };
        with(0, |n| n.riding.add(NET, old));
        let lost = Ownership {
            owner: Some(8),
            locked: true,
        };
        SHARED.with_borrow_mut(|s| s.owners.insert(alone, lost));
        with(1, |n| {
            n.unloaded.insert(NET, vec![far]);
        });
        let rides = || {
            let mut rides: Vec<_> = with(0, |n| n.riding.iter().collect());
            rides.sort_unstable();
            rides
        };
        let before = rides();
        assert_eq!(before.len(), 3);
        level_save(&mut s.level());
        assert!(!DIRTY.get());
        Stock.world_closed();
        assert!(owner_of(NET).is_none());
        assert!(level_load(&mut s.level()));
        assert_eq!(rides(), before);
        assert_eq!(with(1, |n| n.unloaded.clone()), [(NET, vec![far])].into());
        assert_eq!(owner_of(NET).unwrap().owner, Some(7));
        assert_eq!(owner_of(alone), Some(lost));

        // Each still ends its own: the one lost, one that rides, the older one.
        link_on(NET, s, POS);
        assert_eq!(rides().len(), 2);
        lands(s, TWO, [7, 64, 4], true);
        assert_eq!(rides(), [(old, NET)]);
        let from = Tag::compound([
            ("Pos", Tag::IntArray(POS.to_vec())),
            ("Dim", Tag::String("minecraft:overworld".into())),
        ]);
        let mut carried = data(s, Block::StockLink, NET);
        carried.insert(FROM.into(), from);
        DIRTY.set(false);
        Stock.carry_lost(&carried);
        assert!(DIRTY.get());
        assert_eq!(rides()[0].0.id, None);
    });
}

fn nether(s: &mut TestServer) -> ServerLevel<'_> {
    use crate::platform::{DimensionKey, LevelRef};
    s.nether = true;
    let mut lv = s.level_as(1, "minecraft:the_nether");
    lv.level = LevelRef::new(lv.level.epoch(), DimensionKey::NETHER);
    note_level(lv.level, 1);
    lv
}

/// The overworld ticks before the Nether reads what `/clone .. move` put there.
#[test]
fn a_network_waits_for_its_link_to_come_into_another_level() {
    in_world(
        "a_network_waits_for_its_link_to_come_into_another_level",
        |s| {
            let to = [20, 64, 4];
            let link = states::id_or_none(s.state(LINK));
            let air = states::id_or_none(s.state(AIR));
            for (saved, by_hand) in [(false, false), (true, false), (false, true)] {
                link_on(NET, s, POS);
                owned(NET, s);
                if !by_hand {
                    let data = data(s, Block::StockLink, NET);
                    entity_data::merged(&nether(s), to, Block::StockLink, &data);
                } else {
                    JOINS.with_borrow_mut(|j| j.push((1, Some(NET), to, 8)));
                }
                s.place(to, LINK);
                Stock.block_changed(1, to, air, link, COMMAND);
                write(s, POS, LINK, AIR, COMMAND);
                if saved {
                    SHARED.with_borrow_mut(|s| s.owners.clear());
                    Stock.world_save_start(&mut s.level());
                    Stock.world_closed();
                    assert!(level_load(&mut s.level()));
                    LOADED.set(true);
                    let there = with(1, |n| n.unloaded.clone());
                    assert_eq!(there, [(NET, vec![to])].into());
                    assert!(SHARED.with_borrow(|s| s.promises.contains_key(&NET)));
                    owned(NET, s);
                } else {
                    tick(s);
                }
                assert!(stands(NET));

                if by_hand {
                    let joins = JOINS.with_borrow_mut(std::mem::take);
                    let (_, net, pos, _) = joins[0];
                    with(1, |n| n.links.get_mut(&pos).unwrap().network = net);
                } else {
                    entity_data::load(&mut nether(s), [1, 0], false);
                }
                tick(s);
                assert!(stands(NET));
                assert!(UNLINKED.with_borrow(Vec::is_empty));
                s.place(to, AIR);
                Stock.block_changed(1, to, link, air, COMMAND);
                tick(s);
                assert!(!stands(NET));
            }

            // One that goes again before it is read.
            link_on(NET, s, POS);
            owned(NET, s);
            let own = data(s, Block::StockLink, NET);
            entity_data::merged(&nether(s), to, Block::StockLink, &own);
            Stock.block_changed(1, to, air, link, COMMAND);
            write(s, POS, LINK, AIR, COMMAND);
            tick(s);
            assert!(stands(NET));
            Stock.block_changed(1, to, link, air, COMMAND);
            tick(s);
            assert!(!stands(NET));

            // One that waits for another network keeps none but that.
            link_on(NET, s, POS);
            owned(NET, s);
            let data = data(s, Block::StockLink, NEW);
            entity_data::merged(&nether(s), to, Block::StockLink, &data);
            write(s, POS, LINK, AIR, COMMAND);
            tick(s);
            assert!(!stands(NET));
        },
    );
}

/// `Contraption.addBlock` reads every block entity before any block goes.
#[test]
fn gauges_taken_together_stay_connected() {
    in_world("gauges_taken_together_stay_connected", |s| {
        let other = [5, 64, 4];
        let mut before = Vec::new();
        for pos in [POS, other] {
            write(s, pos, AIR, GAUGE, COMMAND);
        }
        with(0, |n| {
            let mut from = Panel::new(NET);
            from.outputs.push((other, 0));
            let mut to = Panel::new(NET);
            let input = create_engine::stock::Input::new((POS, 0), 3);
            to.inputs.push(input);
            n.gauges.extend([((POS, 0), from), ((other, 0), to)]);
        });
        for pos in [POS, other] {
            before.push(entities(&s.level(), &|p| *p == pos).remove(&pos).unwrap());
        }
        let mut lv = s.level();
        Stock.carry_begin(&mut lv, &[POS, other].into());
        for (pos, before) in [POS, other].into_iter().zip(before) {
            let mut carried = Compound::new();
            Stock.carry_out(&mut lv, pos, Block::FactoryGauge, &mut carried);
            assert_eq!(carried, before);
        }
    });
}

#[test]
fn a_packager_follows_the_links_beside_it() {
    in_world("a_packager_follows_the_links_beside_it", |s| {
        let packager = [POS[0], POS[1] - 1, POS[2]];
        s.place(packager, PACKAGER);
        for (was, is, want) in [(AIR, LINK, LINKED), (LINK, AIR, PACKAGER)] {
            write(s, POS, was, is, BY_HAND);
            tick(s);
            assert_eq!(s.blocks[&packager], s.state(want));
        }
    });
}

/// `flashLink`: the block entity's data tells the clients, whose drawing of a link stands until
/// that changes.
#[test]
fn a_request_makes_the_link_flash() {
    in_world("a_request_makes_the_link_flash", |s| {
        let packager = [POS[0], POS[1] - 1, POS[2]];
        s.place(packager, LINKED);
        s.place(POS, LINK);
        s.set_entity_kind(POS, kind().unwrap());
        s.entity_data.insert(POS, Compound::new());
        s.game_time = 77;
        let request = create_engine::stock::Request {
            item: Key::of(&s.stack("minecraft:coal", 1)),
            count: 1,
            address: String::new(),
            link_index: 0,
            final_link: Default::default(),
            counter: Default::default(),
            order_id: 1,
            context: None,
        };
        let pulse = |s: &mut TestServer| {
            let lv = s.level();
            let entity = lv.host.block_entity(lv.level, POS)?;
            entity.data(&*lv.host)?.get(&"Pulse".into()).cloned()
        };
        perform(&mut s.level(), vec![((0, packager), [].into())]);
        assert_eq!(pulse(s), None);
        perform(&mut s.level(), vec![((0, packager), [request].into())]);
        assert_eq!(pulse(s), Some(Tag::Long(77)));
    });
}

/// `/clone` over it or a structure's landing on it: what a ticker saved is not the next block's.
#[test]
fn a_ticker_landed_on_leaves_nothing_it_saved() {
    in_world("a_ticker_landed_on_leaves_nothing_it_saved", |s| {
        let data = data(s, Block::StockTicker, NET);
        write(s, POS, AIR, TICKER, COMMAND);
        read(s, POS, Block::StockTicker, &data);
        tick(s);
        assert!(entity_data::known(0, POS, Block::StockTicker));
        let old = states::id_or_none(s.state(TICKER));
        s.dropped.clear();
        Stock.broken_for_landing(&mut s.level(), POS, old);
        assert_eq!(s.dropped.len(), 1);
        assert!(!entity_data::known(0, POS, Block::StockTicker));
    });
}

/// Data an older version left under the keys of another block (`/clone` copied it with them).
#[test]
fn a_block_reads_its_own_data_only() {
    in_world("a_block_reads_its_own_data_only", |s| {
        let mut all = Compound::new();
        for (_, block) in ALL {
            all.extend(data(s, block, NET));
        }
        for (name, block) in ALL {
            let keys = Stock.saved_keys(block);
            let mine = data(s, block, NET);
            assert_eq!(keys.len(), 1, "{name}");
            assert!(mine.contains_key(&keys[0].into()), "{name}");
            write(s, POS, AIR, name, COMMAND);
            Stock.load_entity(&mut s.level(), POS, block, &all);
            let held = with(0, |n| {
                [
                    n.links.len(),
                    n.tickers.len(),
                    n.requesters.len(),
                    n.gauges.len(),
                ]
            });
            assert_eq!(held.iter().sum::<usize>(), 1, "{name}: {held:?}");
            write(s, POS, name, AIR, COMMAND);
            tick(s);
            s.dropped.clear();
            Stock.drop_unread(&mut s.level(), POS, block, &all, false);
            tick(s);
            let payments = usize::from(block == Block::StockTicker);
            assert_eq!(s.dropped.len(), payments, "{name}");
        }
    });
}

fn panels(s: &mut TestServer, list: Vec<Tag>) {
    let data = Compound::from([("GaugePanels".into(), Tag::List(list))]);
    Stock.load_entity(&mut s.level(), POS, Block::FactoryGauge, &data);
}

fn saved_panels(s: &mut TestServer) -> Vec<Tag> {
    let mut entities = entities(&s.level(), &|p| *p == POS);
    match entities
        .remove(&POS)
        .and_then(|mut c| c.remove(&"GaugePanels".into()))
    {
        Some(Tag::List(l)) => l,
        _ => Vec::new(),
    }
}

/// `FactoryPanelBehaviour.read`: a panel the data does not name is gone, and drops nothing.
#[test]
fn a_gauge_has_the_panels_its_data_names() {
    in_world("a_gauge_has_the_panels_its_data_names", |s| {
        let panel = |slot| Tag::compound([freq_of(NET), ("Slot", Tag::Byte(slot))]);
        let slots = || {
            let mut slots = with(0, |n| gauge::panels_at(n, POS));
            slots.sort_unstable();
            slots
        };
        s.place(POS, GAUGE);
        panels(s, vec![panel(0), panel(1), panel(3)]);
        assert_eq!(slots(), [0, 1, 3]);
        panels(s, vec![panel(1)]);
        assert_eq!(slots(), [1]);
        Stock.load_entity(&mut s.level(), POS, Block::FactoryGauge, &Compound::new());
        assert!(slots().is_empty());
        assert!(with(0, |n| n.left.is_empty()));
    });
}

/// What a panel has of a mod that is not there now is saved as it was, until a player sets it anew.
#[test]
fn a_gauge_keeps_what_the_game_does_not_know() {
    in_world("a_gauge_keeps_what_the_game_does_not_know", |s| {
        let item =
            |id: &str| Tag::compound([("id", Tag::String(id.into())), ("count", Tag::Int(1))]);
        let (gone, known) = (item("gone:gear"), item("minecraft:diamond"));
        let promise = Tag::compound([("Item", gone.clone()), ("Count", Tag::IntArray(vec![7, 2]))]);
        let panel = Tag::compound([
            freq_of(NET),
            ("Slot", Tag::Byte(1)),
            ("Filter", gone.clone()),
            (
                "Craft",
                Tag::List(vec![gone.clone(), known, Tag::Compound(Compound::new())]),
            ),
            ("Promises", Tag::List(vec![promise.clone()])),
        ]);
        s.place(POS, GAUGE);
        panels(s, vec![panel]);
        let field = |s: &mut TestServer, key: &str| match &saved_panels(s)[..] {
            [Tag::Compound(c)] => c.get(&key.into()).cloned(),
            _ => None,
        };
        for _ in 0..2 {
            assert_eq!(field(s, "Filter"), Some(gone.clone()));
            assert_eq!(field(s, "Promises"), Some(Tag::List(vec![promise.clone()])));
            let Some(Tag::List(craft)) = field(s, "Craft") else {
                panic!("no recipe");
            };
            assert_eq!(craft.len(), 3);
            assert_eq!(craft[0], gone);
            assert_eq!(craft[2], Tag::Compound(Compound::new()));
            // Saved, unloaded and loaded again.
            let saved = saved_panels(s);
            chunk_unload(0, [0, 0]);
            assert!(with(0, |n| n.unknown.is_empty()));
            panels(s, saved);
        }
        let diamond = Key::of(&s.stack("minecraft:diamond", 1));
        gauge::set_filter(&mut s.level(), (POS, 1), Some(diamond));
        gauge::set_filter(&mut s.level(), (POS, 1), None);
        assert_eq!(field(s, "Filter"), None);
        assert!(matches!(field(s, "Craft"), Some(Tag::List(l)) if l[0] == gone));
    });
}

#[test]
fn the_networks_of_a_world_of_java_s_are_read_once() {
    in_world("the_networks_of_a_world_of_java_s_are_read_once", |s| {
        const OWNER: u128 = 3;
        let java = |locked| {
            let link = Tag::compound([("Pos", Tag::IntArray(POS.to_vec()))]);
            let network = Tag::compound([
                ("Id", uuid_tag(NET)),
                ("Links", Tag::List(vec![link])),
                ("Owner", uuid_tag(OWNER)),
                ("Locked", Tag::Byte(locked)),
            ]);
            let wrong = Tag::compound([
                ("Id", Tag::String("a".into())),
                ("Links", Tag::List(vec![Tag::Int(1)])),
                ("Owner", Tag::Int(2)),
                ("Promises", Tag::Byte(1)),
            ]);
            let all = vec![Tag::Compound(Compound::new()), wrong, network];
            let data = Tag::compound([("LogisticsNetworks", Tag::List(all))]);
            let root = [
                ("data".into(), data),
                ("DataVersion".into(), Tag::Int(3955)),
            ];
            crate::glue::world_data::tests::javas("", Compound::from(root))
        };
        let world = s.world.as_ref().unwrap().path().to_owned();
        let own = world.join("sunrise-mod-data/create/logistics_networks.nbt");
        let of = |net| SHARED.with_borrow(|s| s.owners.get(&net).map(|o| (o.owner, o.locked)));
        let overworld = world.join("dimensions/minecraft/overworld");
        for dir in [&world, &overworld] {
            let file = dir.join("data").join("create_logistics.dat");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, java(1)).unwrap();
            assert!(level_load(&mut s.level()));
            assert_eq!(of(NET), Some((Some(OWNER), true)));
            assert_eq!(with(0, |n| n.unloaded.get(&NET).cloned()), Some(vec![POS]));
            assert!(DIRTY.get(), "saved as the port's");
            level_save(&mut s.level());
            assert!(own.is_file());
            // Read again, it is what the port saved, not Java's file.
            std::fs::write(&file, java(0)).unwrap();
            Stock.world_closed();
            assert!(level_load(&mut s.level()));
            assert_eq!(of(NET), Some((Some(OWNER), true)));
            assert!(!DIRTY.get());
            std::fs::remove_file(&own).unwrap();
            std::fs::write(&file, b"damaged").unwrap();
            Stock.world_closed();
            assert!(level_load(&mut s.level()));
            assert_eq!(of(NET), None);
            std::fs::remove_file(&file).unwrap();
            Stock.world_closed();
        }
    });
}

/// `submitNewArrivals`: what comes into a restocked inventory by any way pays off its gauge's
/// promise, also where the gauge's own look is the first to see it.
#[test]
fn what_arrives_by_hand_pays_off_a_restocker_s_promise() {
    in_world("what_arrives_by_hand_pays_off_a_restocker_s_promise", |s| {
        let [packager, barrel] = [1, 2].map(|d| [POS[0], POS[1], POS[2] + d]);
        s.place(packager, PACKAGER);
        s.container(barrel, BARREL, 1);
        s.place(POS, GAUGE);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        with(0, |n| {
            gauge::add_panel(n, (POS, 0), NET);
            let g = n.gauges.get_mut(&(POS, 0)).unwrap();
            g.filter = Some(coal.clone());
            g.count = 10;
            g.up_to = true;
            g.restocker = true;
            g.recipe_address = "Home".into();
            g.restocker_promises.add(coal.clone(), 4, 0);
        });
        let promised = || {
            with(0, |n| {
                let g = n.gauges.get_mut(&(POS, 0)).unwrap();
                (g.last_level, g.restocker_promises.total(&coal, None, 0))
            })
        };
        s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", 6)));
        gauge::look(&mut s.level(), 0, (POS, 0), 20);
        assert_eq!(promised(), (6, 4));
        with(0, |n| n.unsaved.clear());
        s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", 10)));
        gauge::look(&mut s.level(), 0, (POS, 0), 40);
        assert_eq!(promised(), (10, 0));
        // And is saved so, or the world would come back with a promise already kept.
        let saves = || {
            with(0, |n| {
                let was = std::mem::take(&mut n.unsaved);
                was.contains(&(POS[0] >> 4, POS[2] >> 4))
            })
        };
        assert!(saves());
        gauge::look(&mut s.level(), 0, (POS, 0), 60);
        assert!(!saves());
        // So is what it asks for, or the world would come back and ask again.
        s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", 3)));
        for now in (80..4000).step_by(20) {
            gauge::look(&mut s.level(), 0, (POS, 0), now);
        }
        assert!(saves());
    });
}

/// A link at `pos` in the overworld, its packager and its barrel of `coal`.
fn coal_store(s: &mut TestServer, pos: [i32; 3], coal: u32) -> [i32; 3] {
    let packager = [pos[0], pos[1] - 1, pos[2]];
    let barrel = [packager[0], packager[1], packager[2] + 1];
    s.place(packager, LINKED);
    s.container(barrel, BARREL, 1);
    s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", coal)));
    link_on(NET, s, pos);
    barrel
}

/// A server tick in which the game ticks `levels`.
fn ticked(levels: &[usize]) {
    use crate::glue::world::{begin_tick, note_ticked};
    begin_tick();
    begin_tick();
    levels.iter().for_each(|dim| note_ticked(*dim));
}

/// A server tick of `levels`, each in place in its turn only.
fn round(s: &mut TestServer, levels: &[usize]) {
    s.game_time += 1;
    ticked(levels);
    for dim in levels {
        s.parked = *dim == 1;
        if *dim == 1 {
            level_tick(&mut nether(s));
        } else {
            with(0, |n| n.neighbours.clear());
            level_tick(&mut s.level());
        }
    }
    s.parked = false;
}

/// What the Nether knows of the network's `coal` once every level had its turn.
fn nether_sees(s: &mut TestServer, coal: &Key) -> i32 {
    for _ in 0..2 {
        s.parked = true;
        levels::known(&nether(s), NET, 1);
        round(s, &[0, 1]);
    }
    s.parked = true;
    ACCURATE.take();
    assert!(levels::known(&nether(s), NET, 1));
    let seen = network_stock(&mut nether(s), NET, true).count_of(coal);
    s.parked = false;
    seen
}

/// Whether it was sent at once.
fn order_from_nether(s: &mut TestServer, coal: &Key, n: u32) -> bool {
    let order = Order::simple(vec![(coal.clone(), n)]);
    let later = || Errand::Order(NET, order.clone(), "Home".into());
    s.parked = true;
    let lv = &mut nether(s);
    let sent = levels::ready(lv, &[NET], false, later)
        && broadcast(lv, NET, RequestType::Player, &order, None, "Home");
    s.parked = false;
    sent
}

fn coal_in(s: &mut TestServer, barrel: [i32; 3]) -> u32 {
    let items = s.fake.level.block_entity(barrel).items.as_ref().unwrap();
    items.slots.iter().flatten().map(ItemStack::count).sum()
}

#[test]
fn another_level_sees_and_orders_what_a_network_has() {
    in_world("another_level_sees_and_orders_what_a_network_has", |s| {
        let barrel = coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1]);
        assert_eq!(nether_sees(s, &coal), 20);

        // Two orders at once take no more than there is, and each its own.
        assert!(order_from_nether(s, &coal, 12));
        assert!(order_from_nether(s, &coal, 5));
        round(s, &[0, 1]);
        round(s, &[0, 1]);
        assert_eq!(coal_in(s, barrel), 3);
        assert_eq!(nether_sees(s, &coal), 3);
        // Nobody looked for a while: they wait for it.
        s.game_time += 5;
        assert!(!order_from_nether(s, &coal, 2));
        assert!(!order_from_nether(s, &coal, 9));
        round(s, &[0, 1]);
        round(s, &[0, 1]);
        assert_eq!(coal_in(s, barrel), 0);

        // A link broken between the order and its level's turn.
        s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", 5)));
        assert_eq!(nether_sees(s, &coal), 5);
        s.game_time += 5;
        assert!(!order_from_nether(s, &coal, 5));
        write(s, POS, LINK, AIR, COMMAND);
        round(s, &[0, 1]);
        round(s, &[0, 1]);
        assert_eq!(coal_in(s, barrel), 5);
    });
}

/// The second order counts on what the first left, and takes the rest from the next store.
#[test]
fn two_orders_from_another_level_do_not_count_on_the_same_items() {
    in_world(
        "two_orders_from_another_level_do_not_count_on_the_same_items",
        |s| {
            let first = coal_store(s, POS, 20);
            let next = coal_store(s, [POS[0] + 4, POS[1], POS[2]], 20);
            let coal = Key::of(&s.stack("minecraft:coal", 1));
            nether(s);
            ticked(&[0, 1]);
            assert_eq!(nether_sees(s, &coal), 40);
            assert!(order_from_nether(s, &coal, 15));
            assert!(order_from_nether(s, &coal, 15));
            round(s, &[0, 1]);
            assert_eq!(coal_in(s, first) + coal_in(s, next), 10);
        },
    );
}

#[test]
fn a_network_all_in_one_level_never_waits() {
    in_world("a_network_all_in_one_level_never_waits", |s| {
        coal_store(s, POS, 20);
        ticked(&[0, 1]);
        let wait = || panic!("waits");
        assert!(levels::ready(&s.level(), &[NET], false, wait));
    });
}

#[test]
fn a_link_in_a_level_nobody_is_in_counts_as_unloaded() {
    in_world("a_link_in_a_level_nobody_is_in_counts_as_unloaded", |s| {
        let barrel = coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1]);
        assert_eq!(nether_sees(s, &coal), 20);
        s.game_time += 5;
        assert!(!order_from_nether(s, &coal, 4));
        // The overworld stops before it looked: the order waits for nobody and sends nothing.
        ticked(&[1]);
        round(s, &[1]);
        round(s, &[1]);
        assert_eq!(unloaded_links(1, NET), 1);
        s.parked = true;
        assert_eq!(network_stock(&mut nether(s), NET, true).total(), 0);
        ticked(&[0]);
        assert_eq!(unloaded_links(1, NET), 0);
        with(1, |n| n.unloaded.insert(NET, vec![[0, 70, 0]]));
        assert_eq!(unloaded_links(0, NET), 1);
        assert_eq!(coal_in(s, barrel), 20);
    });
}

#[test]
fn a_promise_made_in_one_level_is_kept_by_what_arrives_in_another() {
    in_world(
        "a_promise_made_in_one_level_is_kept_by_what_arrives_in_another",
        |s| {
            let barrel = coal_store(s, POS, 1);
            let coal = Key::of(&s.stack("minecraft:coal", 1));
            let packager = [POS[0], POS[1] - 1, POS[2]];
            packager_stock(&mut s.level(), 0, packager);
            // As a gauge of the Nether makes it.
            SHARED.with_borrow_mut(|s| {
                s.promises.entry(NET).or_default().add(coal.clone(), 6, 0);
            });
            s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", 5)));
            packager_stock(&mut s.level(), 0, packager);
            let left = SHARED.with_borrow(|s| s.promises[&NET].list.clone());
            assert_eq!(left, [(coal, 2, 0)]);
        },
    );
}

/// Everybody is in the Nether as the server starts.
#[test]
fn the_networks_are_read_while_the_overworld_stands_still() {
    in_world(
        "the_networks_are_read_while_the_overworld_stands_still",
        |s| {
            link_on(NET, s, POS);
            owned(NET, s);
            level_save(&mut s.level());
            Stock.world_closed();
            assert!(!stands(NET));
            Stock.idle_tick(&mut s.level());
            assert!(stands(NET));
        },
    );
}

/// An order of the overworld's between the Nether's and its packing: who ordered first has it.
#[test]
fn an_order_goes_before_a_later_one_of_the_store_s_own_level() {
    in_world(
        "an_order_goes_before_a_later_one_of_the_store_s_own_level",
        |s| {
            let barrel = coal_store(s, POS, 20);
            let coal = Key::of(&s.stack("minecraft:coal", 1));
            nether(s);
            ticked(&[0, 1]);
            assert_eq!(nether_sees(s, &coal), 20);
            assert!(order_from_nether(s, &coal, 12));
            let order = Order::simple(vec![(coal.clone(), 1)]);
            broadcast(
                &mut s.level(),
                NET,
                RequestType::Player,
                &order,
                None,
                "Here",
            );
            assert_eq!(coal_in(s, barrel), 7);
            round(s, &[0, 1]);
            assert_eq!(coal_in(s, barrel), 7);
        },
    );
}

/// What the overworld packs after it looked isn't there for the Nether any more.
#[test]
fn what_a_level_packed_since_it_looked_is_gone_for_the_others() {
    in_world(
        "what_a_level_packed_since_it_looked_is_gone_for_the_others",
        |s| {
            coal_store(s, POS, 20);
            let coal = Key::of(&s.stack("minecraft:coal", 1));
            nether(s);
            ticked(&[0, 1]);
            assert_eq!(nether_sees(s, &coal), 20);
            let order = Order::simple(vec![(coal.clone(), 15)]);
            broadcast(
                &mut s.level(),
                NET,
                RequestType::Player,
                &order,
                None,
                "Here",
            );
            s.parked = true;
            assert!(levels::known(&nether(s), NET, 1));
            ACCURATE.take();
            assert_eq!(network_stock(&mut nether(s), NET, true).count_of(&coal), 5);
        },
    );
}

/// `isTooBusyFor(RESTOCK)`: ten boxes waiting, not one.
#[test]
fn gauges_of_another_level_ask_one_packager_in_one_tick() {
    in_world(
        "gauges_of_another_level_ask_one_packager_in_one_tick",
        |s| {
            let barrel = coal_store(s, POS, 20);
            let coal = Key::of(&s.stack("minecraft:coal", 1));
            nether(s);
            ticked(&[0, 1]);
            assert_eq!(nether_sees(s, &coal), 20);
            s.parked = true;
            let order = Order::simple(vec![(coal.clone(), 1)]);
            let sent = (0..12)
                .filter(|_| {
                    let lv = &mut nether(s);
                    broadcast(lv, NET, RequestType::Restock, &order, None, "Home")
                })
                .count();
            s.parked = false;
            assert_eq!(sent, 11);
            round(s, &[0, 1]);
            assert_eq!(coal_in(s, barrel), 9);
        },
    );
}

/// What was paid or promised for an order is saved, so the order is too. It waits for its
/// packager's chunks.
#[test]
fn an_order_to_another_level_outlives_a_restart() {
    in_world("an_order_to_another_level_outlives_a_restart", |s| {
        let barrel = coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1]);
        assert_eq!(nether_sees(s, &coal), 20);
        DIRTY.set(false);
        assert!(order_from_nether(s, &coal, 12));
        assert!(DIRTY.get());
        let restart = |s: &mut TestServer| {
            level_save(&mut s.level());
            Stock.world_closed();
            assert!(level_load(&mut s.level()));
            LOADED.set(true);
        };
        restart(s);
        s.unloaded.insert([0, 0]);
        round(s, &[0, 1]);
        assert_eq!(coal_in(s, barrel), 20);
        s.unloaded.clear();
        round(s, &[0, 1]);
        assert_eq!(coal_in(s, barrel), 8);
        assert!(DIRTY.get(), "saved as packed");
        restart(s);
        round(s, &[0, 1]);
        assert_eq!(coal_in(s, barrel), 8);
    });
}

#[test]
fn an_order_s_data_reads_back_as_saved() {
    in_world("an_order_s_data_reads_back_as_saved", |s| {
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        let context = Order {
            stacks: vec![(coal.clone(), 7)],
            crafts: vec![(vec![Some(coal.clone()), None], 3)],
        };
        let request = create_engine::stock::Request {
            item: coal,
            count: 300,
            address: "Home".into(),
            link_index: 2,
            final_link: std::rc::Rc::new(Cell::new(true)),
            counter: Default::default(),
            order_id: -9,
            context: Some(context),
        };
        let site = (1, [-3, 70, 8]);
        nether(s);
        levels::send(site, [request].into());
        let sent = levels::tasks_of(site);
        let saved = levels::save(&*s).unwrap();
        levels::world_closed();
        assert_eq!(levels::save(&*s), None);
        levels::load(&*s, &Compound::from([("Orders".into(), saved)]));
        assert_eq!(levels::tasks_of(site), sent);
    });
}

/// Another world's orders, looks and errands are not this one's.
#[test]
fn what_waits_ends_with_its_world() {
    in_world("what_waits_ends_with_its_world", |s| {
        let barrel = coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1]);
        assert_eq!(nether_sees(s, &coal), 20);
        assert!(order_from_nether(s, &coal, 12));
        s.game_time += 5;
        assert!(!order_from_nether(s, &coal, 3));
        Stock.world_closed();
        LOADED.set(true);
        link_on(NET, s, POS);
        for _ in 0..3 {
            round(s, &[0, 1]);
        }
        assert_eq!(coal_in(s, barrel), 20);
        assert!(levels::seen(0, NET).is_empty());
    });
}

/// A gauge at `slot` of the Nether's `POS`.
fn nether_gauge(slot: u8, item: &Key, count: u32) -> PanelPos {
    let pp = (POS, slot);
    with(1, |n| {
        gauge::add_panel(n, pp, NET);
        let g = n.gauges.get_mut(&pp).unwrap();
        g.filter = Some(item.clone());
        g.count = count;
        g.up_to = true;
    });
    pp
}

fn nether_looks(s: &mut TestServer, pp: PanelPos) {
    s.parked = true;
    let now = s.game_time as u64;
    gauge::look(&mut nether(s), 1, pp, now);
    s.parked = false;
}

/// It keeps what it showed until the other level has looked, and then looks in its own level only.
#[test]
fn a_gauge_waits_for_the_other_level_s_look() {
    in_world("a_gauge_waits_for_the_other_level_s_look", |s| {
        coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1]);
        let pp = nether_gauge(0, &coal, 10);
        let shown = || with(1, |n| (n.gauges[&pp].last_level, n.gauges[&pp].satisfied));
        with(1, |n| n.gauges.get_mut(&pp).unwrap().last_level = 7);
        nether_looks(s, pp);
        assert_eq!(shown(), (7, false));
        s.game_time += 1;
        ticked(&[0, 1]);
        level_tick(&mut s.level());
        assert_eq!(shown(), (7, false));
        s.parked = true;
        level_tick(&mut nether(s));
        s.parked = false;
        assert_eq!(shown(), (20, true));
    });
}

/// What it shows may be a second old; what it asks for is there.
#[test]
fn a_gauge_asks_by_a_fresh_look() {
    in_world("a_gauge_asks_by_a_fresh_look", |s| {
        let barrel = coal_store(s, POS, 20);
        let [coal, gem] = ["minecraft:coal", "minecraft:diamond"].map(|i| Key::of(&s.stack(i, 1)));
        nether(s);
        ticked(&[0, 1]);
        let from = nether_gauge(1, &coal, 0);
        let pp = nether_gauge(0, &gem, 5);
        for left in [20, 0] {
            s.put_slot(barrel, 0, Some(s.stack("minecraft:coal", 20)));
            assert_eq!(nether_sees(s, &coal), 20);
            RECENT.take();
            s.parked = true;
            network_stock(&mut nether(s), NET, false);
            s.parked = false;
            SHARED.with_borrow_mut(|s| s.promises.clear());
            with(1, |n| {
                let g = n.gauges.get_mut(&pp).unwrap();
                g.inputs = vec![create_engine::stock::Input::new(from, 4)];
                g.recipe_address = "Home".into();
                g.set_timer(0);
            });
            let coal = (left > 0).then(|| s.stack("minecraft:coal", left));
            s.put_slot(barrel, 0, coal);
            s.game_time += 5;
            nether_looks(s, pp);
            let promised = || {
                SHARED.with_borrow_mut(|s| {
                    let p = s.promises.get_mut(&NET);
                    p.map_or(0, |p| p.total(&gem, None, 0))
                })
            };
            assert_eq!(promised(), 0);
            round(s, &[0, 1]);
            round(s, &[0, 1]);
            assert_eq!(promised(), u32::from(left > 0));
            assert_eq!(coal_in(s, barrel), left.saturating_sub(4));
        }
    });
}

/// `/tick freeze`: no level has a turn to look again in.
#[test]
fn a_frozen_server_waits_for_no_level() {
    in_world("a_frozen_server_waits_for_no_level", |s| {
        coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1]);
        assert_eq!(nether_sees(s, &coal), 20);
        s.game_time += 5;
        s.parked = true;
        assert!(!levels::known(&nether(s), NET, 1));
        crate::glue::world::set_running(false);
        let wait = || panic!("waits");
        assert!(levels::ready(&nether(s), &[NET], false, wait));
        assert_eq!(network_stock(&mut nether(s), NET, true).count_of(&coal), 20);
        crate::glue::world::set_running(true);
    });
}

#[test]
fn stores_at_one_position_of_two_levels_are_two() {
    in_world("stores_at_one_position_of_two_levels_are_two", |s| {
        coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        nether(s);
        ticked(&[0, 1, 2]);
        assert_eq!(nether_sees(s, &coal), 20);
        // The End has the same at the same place.
        ticked(&[0, 1, 2]);
        let link = with(0, |n| n.links[&POS].clone());
        with(2, |n| n.links.insert(POS, link));
        let mut look = levels::seen(0, NET);
        look[0].1.as_mut().unwrap().0.0 = 2;
        levels::looked(2, NET, s.game_time as u64, look);
        ACCURATE.take();
        s.parked = true;
        let stock = network_stock(&mut nether(s), NET, true);
        s.parked = false;
        assert_eq!((stock.count_of(&coal), stock.contributing_links), (40, 2));
    });
}

/// Packed while the server is frozen, the box is saved as what it holds left the store.
#[test]
fn a_box_packed_on_a_frozen_server_is_saved() {
    in_world("a_box_packed_on_a_frozen_server_is_saved", |s| {
        let barrel = coal_store(s, POS, 20);
        let coal = Key::of(&s.stack("minecraft:coal", 1));
        persist::clear();
        let order = Order::simple(vec![(coal, 2)]);
        broadcast(
            &mut s.level(),
            NET,
            RequestType::Player,
            &order,
            None,
            "Home",
        );
        assert_eq!(coal_in(s, barrel), 18);
        assert!(persist::marked(0, POS));
    });
}

/// What a shopper paid while the server was frozen is saved.
#[test]
fn a_payment_to_a_frozen_server_is_saved() {
    in_world("a_payment_to_a_frozen_server_is_saved", |s| {
        s.place(POS, TICKER);
        let paid = s.stack("minecraft:diamond", 3);
        with(0, |n| {
            n.tickers.insert(POS, Ticker::default());
        });
        tick(s);
        persist::clear();
        shop::pay_into(&mut s.level(), POS, vec![paid]);
        for system in crate::glue::SUBSYSTEMS {
            system.write_entities(&mut s.level());
        }
        assert!(persist::marked(0, POS));
    });
}
