//! A network's links in other levels than the one being ticked. The game lets a mod read and
//! write an inventory only in the level in place, so a level looks at its own links when another
//! asked ([`LOOKS`]) and packs what another ordered ([`TASKS`]), each in its own tick. What needs
//! the stock waits for those looks ([`Errand`]), one tick at most; a network all in one level
//! never waits.

use super::{
    ACCURATE, Behind, Key, Panel, PanelPos, RECENT, Requests, STOCK, answers, behind, body, gauge,
    keeper, level_id, level_index, links_of, list, mark_dirty, now, order_data_key,
    order_data_stack, pack, pos_of, shop, text, trigger_requester, with,
};
use crate::glue::ServerLevel;
use crate::platform::{Compound, Host, Tag};
use create_engine::stock::{Network, Order, OrderData, Request, RequestType, SUMMARY_TICKS, Site};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// What waits for a network's stock.
pub(super) enum Errand {
    /// The stock to a player's request screen, after the message's head.
    Show(u128, [i32; 3], Vec<u8>),
    /// A player's order, and its address.
    Order(Network, Order<Key>, String),
    /// The pulse of a requester.
    Pulse([i32; 3]),
    /// A player with a shopping list at a ticker.
    Checkout(u128, [i32; 3]),
    /// A player buying at a table cloth.
    Buy(u128, [i32; 3]),
    Gauge(PanelPos),
}

struct Waiting {
    dim: usize,
    nets: Vec<Network>,
    errand: Errand,
}

#[derive(Default)]
struct Across {
    /// What each level's links of a network had behind them, and when.
    looks: HashMap<(usize, Network), (u64, Vec<Behind>)>,
    /// The looks asked for.
    wants: HashSet<(usize, Network)>,
    waiting: Vec<Waiting>,
    /// What packagers are to pack at their level's next tick.
    tasks: Vec<(Site, Requests)>,
}

thread_local! {
    static ACROSS: RefCell<Across> = RefCell::default();
}

pub(super) fn world_closed() {
    ACROSS.take();
}

/// The other levels with links of `net` that answer level `from`.
fn others(from: usize, net: Network) -> Vec<usize> {
    STOCK.with_borrow(|s| {
        let levels = s.iter().flatten();
        let levels = levels.filter(|n| n.dim != from && answers(n.dim, from));
        let on = levels.filter(|n| {
            let mut links = n.links.values();
            links.any(|l| l.network == Some(net) && l.power < 15)
        });
        on.map(|n| n.dim).collect()
    })
}

/// Whether each other level looked at its links of `net` in the last `age` ticks; those whose
/// look isn't of this tick or the last are asked to look again. A frozen server has no more to
/// tell.
pub(super) fn known(lv: &ServerLevel<'_>, net: Network, age: u64) -> bool {
    let levels = others(lv.dim, net);
    if levels.is_empty() || !crate::glue::world::running() {
        return true;
    }
    let now = now(lv);
    ACROSS.with_borrow_mut(|a| {
        let mut all = true;
        for dim in levels {
            let look = a.looks.get(&(dim, net));
            let old = look.map_or(u64::MAX, |l| now.saturating_sub(l.0));
            if old > 1 {
                a.wants.insert((dim, net));
            }
            all &= old <= age;
        }
        all
    })
}

/// Whether `errand` may be run now; else it is once the other levels have looked at their links of
/// `nets`. `recent`: a stock summed a moment ago will do.
pub(super) fn ready(
    lv: &ServerLevel<'_>,
    nets: &[Network],
    recent: bool,
    errand: impl FnOnce() -> Errand,
) -> bool {
    let now = now(lv);
    let fresh = |net: &Network| {
        let cached = || {
            RECENT.with_borrow(|m| {
                let at = m.get(net).map(|(at, _)| now.saturating_sub(*at));
                at.is_some_and(|age| age < SUMMARY_TICKS)
            })
        };
        recent && cached() || known(lv, *net, 1)
    };
    // Each is asked for, also after one that isn't known.
    if nets.iter().filter(|net| !fresh(net)).count() == 0 {
        return true;
    }
    let waiting = Waiting {
        dim: lv.dim,
        nets: nets.to_vec(),
        errand: errand(),
    };
    ACROSS.with_borrow_mut(|a| a.waiting.push(waiting));
    false
}

pub(super) fn looked(dim: usize, net: Network, now: u64, look: Vec<Behind>) {
    ACROSS.with_borrow_mut(|a| {
        a.looks
            .retain(|_, l| now.saturating_sub(l.0) <= SUMMARY_TICKS);
        a.looks.insert((dim, net), (now, look));
    });
}

/// What another level's links of `net` had behind them.
pub(super) fn seen(dim: usize, net: Network) -> Vec<Behind> {
    ACROSS.with_borrow(|a| {
        let look = a.looks.get(&(dim, net));
        look.map(|l| l.1.clone()).unwrap_or_default()
    })
}

/// How many orders of other levels the packager at `site` has yet to pack.
pub(super) fn tasks(site: Site) -> usize {
    ACROSS.with_borrow(|a| a.tasks.iter().filter(|t| t.0 == site).count())
}

/// What those orders ask for, in full.
#[cfg(test)]
pub(super) fn tasks_of(site: Site) -> Vec<String> {
    ACROSS.with_borrow(|a| {
        let here = a.tasks.iter().filter(|t| t.0 == site);
        here.map(|t| format!("{:?}", t.1)).collect()
    })
}

/// `requests` for the packager at `site` in another level.
pub(super) fn send(site: Site, requests: Requests) {
    ACCURATE.take();
    ACROSS.with_borrow_mut(|a| a.tasks.push((site, requests)));
    mark_dirty();
}

/// The orders not yet packed, for the world's save: what was paid or promised for them is saved
/// too.
pub(super) fn save(host: &dyn Host) -> Option<Tag> {
    let order = |((dim, packager), requests): &(Site, Requests)| {
        let requests = requests.iter().map(|r| {
            let data = OrderData {
                order_id: r.order_id,
                link_index: r.link_index,
                final_link: r.final_link.get(),
                fragment_index: 0,
                is_final: false,
                context: r.context.clone(),
            };
            Tag::compound([
                ("item", body::to_nbt(host, &r.item.0)),
                ("count", Tag::Int(r.count as i32)),
                ("address", Tag::String(r.address.as_str().into())),
                (
                    "order",
                    body::order_data_nbt(host, &order_data_stack(&data)),
                ),
            ])
        });
        Some(Tag::compound([
            ("Dim", Tag::String(level_id(*dim)?.as_str().into())),
            ("Pos", Tag::IntArray(packager.to_vec())),
            ("Requests", Tag::List(requests.collect())),
        ]))
    };
    let orders: Vec<Tag> = ACROSS.with_borrow(|a| a.tasks.iter().filter_map(order).collect());
    (!orders.is_empty()).then_some(Tag::List(orders))
}

pub(super) fn load(host: &dyn Host, data: &Compound) {
    let request = |r: Compound| {
        let Some(Tag::Compound(order)) = r.get(&"order".into()) else {
            return None;
        };
        let order = order_data_key(&body::order_data_from_nbt(host, order));
        let Some(Tag::Int(count)) = r.get(&"count".into()) else {
            return None;
        };
        Some(Request {
            item: Key::of(&body::from_nbt(host, r.get(&"item".into())?)?),
            count: (*count).max(0) as u32,
            address: text(r.get(&"address".into())),
            link_index: order.link_index,
            final_link: Rc::new(Cell::new(order.final_link)),
            counter: Rc::new(Cell::new(0)),
            order_id: order.order_id,
            context: order.context,
        })
    };
    let orders = list(data, "Orders").into_iter().filter_map(|o| {
        let site = (level_index(&text(o.get(&"Dim".into())))?, pos_of(&o)?);
        let requests = list(&o, "Requests").into_iter().filter_map(request);
        Some((site, requests.collect()))
    });
    let orders: Vec<_> = orders.collect();
    ACROSS.with_borrow_mut(|a| a.tasks.extend(orders));
}

/// `requests` leave by the packager at `site`: its level's last look goes down by them.
pub(super) fn left(site: Site, requests: &Requests) {
    ACROSS.with_borrow_mut(|a| {
        for ((dim, _), (_, links)) in a.looks.iter_mut() {
            if *dim != site.0 {
                continue;
            }
            let all = || links.iter().filter_map(|(_, b)| b.as_ref());
            let inventory = all().find(|b| b.0 == site).and_then(|b| b.2.clone());
            for (at, stock, id) in links.iter_mut().filter_map(|(_, b)| b.as_mut()) {
                if *at == site || inventory.is_some() && *id == inventory {
                    for r in requests {
                        stock.add(&r.item, -(r.count as i32));
                    }
                }
            }
        }
    });
}

/// What other levels ordered here, before anything ordered later. An order waits for its
/// packager's chunks.
pub(super) fn pack_ordered(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if !ACROSS.with_borrow(|a| a.tasks.iter().any(|t| t.0.0 == dim))
        || !lv.level.in_place(&*lv.host)
    {
        return;
    }
    let loaded = |[x, y, z]: [i32; 3]| {
        let around = [
            [x, y, z],
            [x - 1, y, z],
            [x + 1, y, z],
            [x, y, z - 1],
            [x, y, z + 1],
        ];
        around.into_iter().all(|at| lv.is_loaded(at))
    };
    let here = |t: &mut (Site, Requests)| t.0.0 == dim && loaded(t.0.1);
    let tasks: Vec<_> = ACROSS.with_borrow_mut(|a| a.tasks.extract_if(.., here).collect());
    if !tasks.is_empty() {
        mark_dirty();
    }
    for ((_, packager), mut requests) in tasks {
        pack(lv, packager, &mut requests);
    }
}

/// The level's turn: what others ordered here, the looks they asked for, and what waited here.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    let (dim, now) = (lv.dim, now(lv));
    pack_ordered(lv);
    let wants: Vec<_> = ACROSS.with_borrow_mut(|a| a.wants.extract_if(|w| w.0 == dim).collect());
    for (_, net) in wants {
        let links: Vec<_> = (links_of(dim, net).into_iter())
            .filter(|l| l.0.0 == dim)
            .collect();
        let look = behind(lv, &links);
        looked(dim, net, now, look);
    }
    if ACROSS.with_borrow(|a| a.waiting.is_empty()) {
        return;
    }
    let waiting = ACROSS.with_borrow_mut(|a| std::mem::take(&mut a.waiting));
    for w in waiting {
        let asked = |net: &&Network| !known(lv, **net, 1);
        if w.dim != dim || w.nets.iter().filter(asked).count() > 0 {
            ACROSS.with_borrow_mut(|a| a.waiting.push(w));
            continue;
        }
        run(lv, w.errand, now);
    }
}

fn run(lv: &mut ServerLevel<'_>, errand: Errand, now: u64) {
    let dim = lv.dim;
    let player = |lv: &ServerLevel<'_>, id| lv.players().into_iter().find(|p| p.uuid() == id);
    match errand {
        Errand::Show(id, pos, head) => {
            if let Some(p) = player(lv, id) {
                keeper::send_stock(lv, p, pos, head);
            }
        }
        Errand::Order(net, order, address) => {
            super::broadcast(lv, net, RequestType::Player, &order, None, &address);
        }
        Errand::Pulse(pos) => {
            let lit = super::requester_succeeded(dim, pos);
            trigger_requester(lv, dim, pos);
            if super::requester_succeeded(dim, pos) != lit {
                super::update_comparators(lv, pos);
            }
        }
        Errand::Checkout(id, ticker) => {
            if let Some(p) = player(lv, id) {
                shop::checkout(lv, p, ticker);
            }
        }
        Errand::Buy(id, pos) => {
            if let Some(p) = player(lv, id) {
                shop::buy(lv, p, pos);
            }
        }
        Errand::Gauge(pp) => {
            gauge::look(lv, dim, pp, now);
            with(dim, |n| {
                n.next = n.due.values().copied().min().unwrap_or(u64::MAX)
            });
        }
    }
}

/// The networks a panel's request takes from.
pub(super) fn asked_by(dim: usize, panel: &Panel<Key>) -> Vec<Network> {
    let mut nets = vec![panel.network];
    with(dim, |n| {
        let from = panel.inputs.iter().filter_map(|i| n.gauges.get(&i.from));
        nets.extend(from.map(|g| g.network));
    });
    nets.sort_unstable();
    nets.dedup();
    nets
}
