use super::*;
use crate::glue::entity_data::{Entities, join, split};
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::with_test_world;

const LINK: &str = "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]";
const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
const NET: Network = 5;

fn in_world(test: &str, run: impl FnOnce(&mut TestServer)) {
    isolated_assembly(&format!("glue::stock::saved_link_tests::{test}"), || {
        let extra = [(LINK, 0), (REQUESTER, 0)];
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
        with_test_world(world, || run(&mut s));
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
        let mut data = Compound::new();
        column_data(&s.level(), [0, 0], &mut data);
        let Some(Tag::Compound(own)) = data.get(&KEY.into()) else {
            panic!("nothing written");
        };
        let mut entities = Entities::new();
        split(own, "Pos", &SAVED, &mut entities);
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
            let is = Some(Block::StockLink);
            block_moved(&mut s.level(), 0, link, is, None);
            block_moved(&mut s.level(), 0, link, None, is);
            assert!(saved().is_empty());
        },
    );
}
