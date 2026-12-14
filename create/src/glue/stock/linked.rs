//! What clients are told of the blocks on a logistics network, and the outlines a player with an
//! item tuned to one sees round them (`LogisticallyLinkedClientHandler`).

use super::{LINK_NETWORK, Network, TICKER_NETWORK, ints, with};
use crate::glue::outline::Lines;
use crate::glue::server::ServerLevel;
use crate::glue::{client_state, items};
use crate::platform::{
    BlockEntityClientTickEvent, BlockEntityPart, BlockPart, BlockShapeKind, ClientHost, Compound,
    Hand, LevelRef, PrepareRenderBuffersEvent, Tag,
};
use create_engine::outline::{Corners, Outliner};
use create_engine::{Block, linked, stock as st};
use std::cell::RefCell;
use std::collections::HashMap;

type Pos = [i32; 3];

// ---------------------------------------------------------------------------------------------
// The server

thread_local! {
    /// The network the clients of each link and requester were last told, by level.
    static TOLD: RefCell<HashMap<usize, HashMap<Pos, Option<Network>>>> = RefCell::default();
}

pub(super) fn forget() {
    TOLD.take();
}

/// Each link and requester of the level on another network than its clients were told, or no
/// longer listed on it, tells them, where its data does not say so already.
pub(super) fn tell_clients(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut told = TOLD.with_borrow_mut(|t| t.remove(&dim).unwrap_or_default());
    let changed: Vec<(Pos, Option<Network>)> = with(dim, |n| {
        told.retain(|p, _| n.links.contains_key(p) || n.requesters.contains_key(p));
        let links = n.links.iter().map(|(p, l)| (*p, l.network, l.power));
        let requesters = n.requesters.iter().map(|(p, r)| (*p, r.network, 0));
        links
            .chain(requesters)
            .map(|(p, network, power)| (p, linked::listed(network, power)))
            .filter(|(p, network)| told.get(p) != Some(network))
            .collect()
    });
    for (pos, network) in changed {
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let data = entity.data(&*lv.host).unwrap_or_default();
        if network_of(&data, LINK_NETWORK) != network {
            let value = network.map_or_else(crate::glue::kinetics::absent, |id| {
                Tag::IntArray(st::network_ints(id).to_vec())
            });
            let data = Compound::from([(LINK_NETWORK.into(), value)]);
            if entity.merge_data(&mut *lv.host, data).is_err() {
                continue;
            }
        }
        told.insert(pos, network);
    }
    if !told.is_empty() {
        TOLD.with_borrow_mut(|t| t.insert(dim, told));
    }
}

fn network_of(data: &Compound, key: &str) -> Option<Network> {
    st::network_from_ints(&ints(crate::glue::kinetics::synced(data, key)))
}

// ---------------------------------------------------------------------------------------------
// The client

/// An outline's place: a box of a block's shape, or a gauge's panel.
type Key = (Pos, usize);

#[derive(Default)]
struct Client {
    /// `CLIENT_LINKS`: the linked blocks this client has ticked, with their network.
    links: HashMap<Pos, Network>,
    /// The gauges it has ticked.
    gauges: HashMap<Pos, Vec<(u8, Network)>>,
    ticks: u64,
    outliner: Outliner<Key, Corners>,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::default();
}

pub(super) fn reset() {
    CLIENT.take();
}

/// Lists the block entities of the linked blocks as the client ticks them
/// (`LogisticallyLinkedBehaviour.lazyTick`, `keepAlive`; `FactoryPanelBehaviour.tick`).
pub(super) struct Listed;

#[crate::platform::sunrise_part]
impl BlockPart for Listed {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Listed {
    fn block_entity_client_tick(&self, event: &mut BlockEntityClientTickEvent<'_>) {
        let Some(state) = event.subject.with_view(|v| v.state()) else {
            return;
        };
        let Some((block, _)) = client_state(&*event.subject.host(), state) else {
            return;
        };
        if super::linked_block(block) {
            event
                .subject
                .with_view(|v| list(block, v.position(), v.nbt()));
        }
    }
}

fn list(block: Block, pos: Pos, data: &Compound) {
    let key = match block {
        Block::StockTicker => TICKER_NETWORK,
        Block::StockLink | Block::RedstoneRequester => LINK_NETWORK,
        Block::FactoryGauge => {
            CLIENT.with_borrow_mut(|c| {
                let panels = || super::gauge_client::panel_networks(data);
                let known = c.gauges.get(&pos);
                if !known.is_some_and(|k| k.iter().copied().eq(panels())) {
                    c.gauges.insert(pos, panels().collect());
                }
            });
            return;
        }
        _ => return,
    };
    let network = network_of(data, key);
    CLIENT.with_borrow_mut(|c| match network {
        Some(n) => c.links.insert(pos, n),
        None => c.links.remove(&pos),
    });
}

/// `LogisticallyLinkedClientHandler.tick` and `tickPanel`, then the outliner's.
pub(super) fn client_tick(host: &dyn ClientHost) {
    if let Some(network) = held_network(host) {
        highlight(host, network);
    }
    CLIENT.with_borrow_mut(|c| {
        c.ticks += 1;
        c.outliner.tick();
    });
}

/// The network the item in the main hand is tuned to (`LogisticallyLinkedBlockItem.isTuned`).
fn held_network(host: &dyn ClientHost) -> Option<Network> {
    use crate::glue::names::Named as _;
    let stack = items::held(host, host.local_player()?, Hand::Main)?;
    super::linked_item(stack.item().name(host).as_str())
        .then(|| super::tuned(&stack))
        .flatten()
}

fn highlight(host: &dyn ClientHost, network: Network) -> Option<()> {
    let level = host.level(host.dimension())?;
    let player = host.local_player()?.entity();
    let eye = player.eye_position(host)?;
    let feet = player.position(host)?.map(|v| v.floor() as i32);
    let range = host
        .living(player)?
        .attribute_value(host, "minecraft:block_interaction_range")
        .unwrap_or(4.5);
    CLIENT.with_borrow_mut(|c| {
        // `isValidLink`: neither removed nor unloaded.
        c.links.retain(|p, _| {
            matches!(
                block_there(host, level, *p),
                Some(Block::StockLink | Block::StockTicker | Block::RedstoneRequester)
            )
        });
        c.gauges
            .retain(|p, _| block_there(host, level, *p) == Some(Block::FactoryGauge));
        for (&pos, _) in c.links.iter().filter(|(_, n)| **n == network) {
            if !linked::near(eye, range, pos) {
                continue;
            }
            let boxes = level
                .block_state(host, pos)
                .and_then(|s| {
                    crate::glue::block_shape(level, host, s, pos, BlockShapeKind::Outline)
                })
                .unwrap_or_default();
            for (i, b) in boxes.into_iter().enumerate() {
                c.outliner.show((pos, i), linked::block_box(b, pos), 2);
            }
        }
        for (&pos, panels) in &c.gauges {
            if !linked::panel_near(feet, pos) {
                continue;
            }
            for &(slot, _) in panels.iter().filter(|(_, n)| *n == network) {
                if let Some(bb) = super::gauge_client::panel_bounds(host, (pos, slot)) {
                    let key = (pos, usize::from(slot));
                    c.outliner.show(key, linked::panel_box(bb), 1);
                }
            }
        }
    });
    Some(())
}

fn block_there(host: &dyn ClientHost, level: LevelRef, pos: Pos) -> Option<Block> {
    level
        .block_state(host, pos)
        .and_then(|s| client_state(host, s))
        .map(|(block, _)| block)
}

pub(super) fn prepare(event: &mut PrepareRenderBuffersEvent<'_>) {
    let mut lines = Lines::default();
    CLIENT.with_borrow(|c| {
        let color = linked::color(c.ticks);
        for (bb, alpha) in c.outliner.drawn(event.view.partial_tick) {
            lines.boxed(*bb, event.view.camera.position, linked::LINE, color, alpha);
        }
    });
    lines.prepare(event);
}

#[cfg(test)]
mod tests {
    use super::super::{Link, Req};
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const LINK: &str = "create:stock_link[face=floor,facing=north,powered=false,waterlogged=false]";
    const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
    const AT: Pos = [0, 64, 0];
    const REQ: Pos = [1, 64, 0];

    /// What the clients of the link and the requester are told.
    fn told(s: &mut TestServer) -> [Option<Network>; 2] {
        tell_clients(&mut s.level());
        [AT, REQ].map(|p| network_of(&s.entity_data[&p], LINK_NETWORK))
    }

    fn link(network: Network, power: i32) {
        let network = Some(network);
        with(0, |n| n.links.insert(AT, Link { network, power }));
    }

    #[test]
    fn clients_are_told_the_network_of_links_and_requesters() {
        isolated_assembly(
            "glue::stock::linked::tests::clients_are_told_the_network_of_links_and_requesters",
            || {
                let extra = [(LINK, 0), (REQUESTER, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    for (pos, name) in [(AT, LINK), (REQ, REQUESTER)] {
                        s.container(pos, name, 0);
                        s.entity_data.insert(pos, Compound::new());
                    }
                    assert_eq!(told(&mut s), [None, None]);
                    link(5, 0);
                    let network = Some(6);
                    let r = Req {
                        network,
                        ..Req::default()
                    };
                    with(0, |n| n.requesters.insert(REQ, r));
                    assert_eq!(told(&mut s), [Some(5), Some(6)]);
                    // `LogisticallyLinkedBehaviour.getAllPresent` leaves out a link at full power.
                    link(5, 15);
                    assert_eq!(told(&mut s), [None, Some(6)]);
                    link(5, 14);
                    assert_eq!(told(&mut s), [Some(5), Some(6)]);
                    link(6, 0);
                    assert_eq!(told(&mut s), [Some(6), Some(6)]);
                    // A block put back where one was broken starts with no data.
                    with(0, |n| n.links.remove(&AT));
                    tell_clients(&mut s.level());
                    s.entity_data.insert(AT, Compound::new());
                    link(6, 0);
                    assert_eq!(told(&mut s), [Some(6), Some(6)]);
                });
            },
        );
    }

    #[test]
    fn a_client_lists_a_block_under_the_network_it_was_last_told() {
        let data = |key: &str, tag| Compound::from([(key.into(), tag)]);
        let id = |n| Tag::IntArray(st::network_ints(n).to_vec());
        let listed = |pos| CLIENT.with_borrow(|c| c.links.get(&pos).copied());
        reset();
        list(Block::StockLink, AT, &data(LINK_NETWORK, id(5)));
        list(Block::StockTicker, REQ, &data(TICKER_NETWORK, id(5)));
        assert_eq!([listed(AT), listed(REQ)], [Some(5); 2]);
        list(Block::StockLink, AT, &data(LINK_NETWORK, id(6)));
        assert_eq!(listed(AT), Some(6));
        let gone = data(LINK_NETWORK, crate::glue::kinetics::absent());
        list(Block::StockLink, AT, &gone);
        assert_eq!([listed(AT), listed(REQ)], [None, Some(5)]);
        let panel = |slot, n| Tag::compound([("Slot", Tag::Byte(slot)), ("Freq", id(n))]);
        let panels = Tag::List(vec![panel(1, 5), panel(3, 6)]);
        list(
            Block::FactoryGauge,
            AT,
            &data(super::super::gauge::PANELS, panels),
        );
        let gauge = CLIENT.with_borrow(|c| c.gauges[&AT].clone());
        assert_eq!(gauge, [(1, 5), (3, 6)]);
        reset();
        assert_eq!(listed(REQ), None);
    }
}
