//! Create 6's stock logistics: logistics networks of stock links (`PackagerLinkBlockEntity`,
//! `LogisticallyLinkedBehaviour`), their stock (`InventorySummary`), orders
//! (`PackageOrder`, `PackageOrderWithCrafts`) split across the network's packagers
//! (`LogisticsManager.findPackagersForRequest`) and packed with their fragment data
//! (`PackagerBlockEntity.attemptToSend(requests)`, `PackageItem.setOrder`), re-packagers
//! putting fragmented orders back together (`PackageRepackageHelper`), redstone requesters
//! (`RedstoneRequesterBlockEntity`) and factory gauges (`FactoryPanelBehaviour`) with their
//! promises (`RequestPromiseQueue`).
//!
//! Plain rules over a stack key `K` (an item and its components, compared as
//! `ItemStack.isSameItemSameComponents` compares them); the glue reads inventories and makes the
//! boxes. Nothing here ticks: summaries are worked out when something asks, gauges are looked at
//! on their interval.

use crate::kinetics::Dir;
use crate::package::{Packed, SLOTS, Slot};
use crate::steam::Face;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;

/// `BigItemStack.INF`: a creative crate's count.
pub const INF: i32 = 1_000_000_000;
/// `TickBasedCache` lifetimes of `LogisticsManager.SUMMARIES` and `ACCURATE_SUMMARIES`.
pub const SUMMARY_TICKS: u64 = 20;
pub const ACCURATE_TICKS: u64 = 1;
/// `FactoryPanelBehaviour.addConnection`: at most nine panels feed one.
pub const MAX_INPUTS: usize = 9;
/// `LogisticsManager.performPackageRequests`: a packager packs at most 100 boxes per order.
pub const MAX_PACKAGES: usize = 100;

/// A logistics network's id (`freqId`, a UUID).
pub type Network = u128;

/// A network id from text: a UUID as Java writes it, else a fixed id made from the text (the
/// debug command names networks).
pub fn network_id(text: &str) -> Network {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if text.len() == 36
        && hex.len() == 32
        && let Ok(v) = u128::from_str_radix(&hex, 16)
    {
        return v;
    }
    // FNV-1a, 128 bits.
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for b in text.bytes() {
        h ^= u128::from(b);
        h = h.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    h
}

/// `UUID.toString`.
pub fn network_text(id: Network) -> String {
    let h = format!("{id:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// `UUID` as NBT's int array (`UUIDUtil`).
pub fn network_ints(id: Network) -> [i32; 4] {
    [
        (id >> 96) as u32 as i32,
        (id >> 64) as u32 as i32,
        (id >> 32) as u32 as i32,
        id as u32 as i32,
    ]
}

pub fn network_from_ints(v: &[i32]) -> Option<Network> {
    let v: [i32; 4] = v.try_into().ok()?;
    Some(v.iter().fold(0u128, |a, x| a << 32 | u128::from(*x as u32)))
}

/// `InventorySummary`: counts by stack, in the order first seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary<K> {
    entries: Vec<(K, i32)>,
    total: i32,
    /// `contributingLinks`.
    pub contributing_links: u32,
}

impl<K> Default for Summary<K> {
    fn default() -> Self {
        Summary {
            entries: Vec::new(),
            total: 0,
            contributing_links: 0,
        }
    }
}

impl<K: Clone + PartialEq> Summary<K> {
    /// `add(stack, count)` (a negative count takes away).
    pub fn add(&mut self, key: &K, count: i32) {
        if count == 0 {
            return;
        }
        if self.total < INF {
            self.total = self.total.saturating_add(count);
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.0 == *key) {
            if e.1 < INF {
                e.1 = e.1.saturating_add(count);
            }
            return;
        }
        self.entries.push((key.clone(), count));
    }

    /// `add(InventorySummary)`.
    pub fn add_all(&mut self, other: &Summary<K>) {
        for (k, n) in &other.entries {
            self.add(k, *n);
        }
        self.contributing_links += other.contributing_links;
    }

    /// `getCountOf`.
    pub fn count_of(&self, key: &K) -> i32 {
        self.entries.iter().find(|e| e.0 == *key).map_or(0, |e| e.1)
    }

    /// `erase`.
    pub fn erase(&mut self, key: &K) -> bool {
        let Some(i) = self.entries.iter().position(|e| e.0 == *key) else {
            return false;
        };
        self.total -= self.entries.remove(i).1;
        true
    }

    /// `getTotalOfMatching`.
    pub fn total_of_matching(&self, mut f: impl FnMut(&K) -> bool) -> i32 {
        self.entries.iter().filter(|e| f(&e.0)).map(|e| e.1).sum()
    }

    /// `getStacks`.
    pub fn stacks(&self) -> &[(K, i32)] {
        &self.entries
    }

    /// `getStacksByCount`: most first (a stable sort, as `List.sort`).
    pub fn by_count(&self) -> Vec<(K, i32)> {
        let mut v = self.entries.clone();
        v.sort_by_key(|e| std::cmp::Reverse(e.1));
        v
    }

    /// `getTotalCount`.
    pub fn total(&self) -> i32 {
        self.total
    }

    /// `isEmpty`: no stack was ever added (a count taken back to 0 stays).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// `PackageOrderWithCrafts`: the ordered stacks, and crafts (a grid, slot by slot with its empty
/// ones, and how many).
#[derive(Clone, Debug, PartialEq)]
pub struct Order<K> {
    pub stacks: Vec<(K, u32)>,
    pub crafts: Vec<(Vec<Option<K>>, u32)>,
}

impl<K> Default for Order<K> {
    fn default() -> Self {
        Order {
            stacks: Vec::new(),
            crafts: Vec::new(),
        }
    }
}

impl<K> Order<K> {
    /// `PackageOrderWithCrafts.simple`.
    pub fn simple(stacks: Vec<(K, u32)>) -> Self {
        Order {
            stacks,
            crafts: Vec::new(),
        }
    }

    /// `singleRecipe`.
    pub fn single_recipe(pattern: Vec<Option<K>>) -> Self {
        Order {
            stacks: Vec::new(),
            crafts: vec![(pattern, 1)],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.stacks.is_empty()
    }
}

impl<K: Clone + PartialEq> Order<K> {
    /// These stacks in place of its own, the crafts kept while they use just those
    /// (`orderedStacksMatchOrderedRecipes`).
    pub fn with_stacks(&self, stacks: Vec<(K, u32)>) -> Self {
        fn sum<K: Clone + PartialEq>(stacks: impl Iterator<Item = (K, u32)>) -> Vec<(K, u32)> {
            let mut out: Vec<(K, u32)> = Vec::new();
            for (k, n) in stacks {
                match out.iter_mut().find(|e| e.0 == k) {
                    Some(e) => e.1 = e.1.saturating_add(n),
                    None => out.push((k, n)),
                }
            }
            out
        }
        let used = self.crafts.iter().flat_map(|(grid, times)| {
            let filled = grid.iter().flatten();
            filled.map(move |k| (k.clone(), *times))
        });
        let (used, ordered) = (sum(used), sum(stacks.iter().cloned()));
        let same = used.len() == ordered.len() && ordered.iter().all(|e| used.contains(e));
        let crafts = if same {
            self.crafts.clone()
        } else {
            Vec::new()
        };
        Order { stacks, crafts }
    }
}

/// `PackageItem.PackageOrderData`: which order a box belongs to and where in it.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderData<K> {
    pub order_id: i32,
    pub link_index: i32,
    pub final_link: bool,
    pub fragment_index: i32,
    pub is_final: bool,
    pub context: Option<Order<K>>,
}

/// `LogisticallyLinkedBehaviour.RequestType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestType {
    Restock,
    Redstone,
    Player,
}

impl RequestType {
    /// `PackagerBlockEntity.isTooBusyFor`: queued boxes at which a packager refuses.
    pub fn busy_at(self) -> usize {
        match self {
            RequestType::Player => 50,
            RequestType::Redstone => 20,
            RequestType::Restock => 10,
        }
    }
}

/// `PackagingRequest`: `final_link` is shared by the requests of one link (`MutableBoolean`).
#[derive(Clone, Debug)]
pub struct Request<K> {
    pub item: K,
    pub count: u32,
    pub address: String,
    pub link_index: i32,
    pub final_link: Rc<Cell<bool>>,
    pub counter: Rc<Cell<i32>>,
    pub order_id: i32,
    pub context: Option<Order<K>>,
}

/// `InventoryIdentifier`: which inventory a packager reaches. Two packagers whose identifiers
/// are equal reach the same one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum InventoryId {
    /// `Single` and `Bounds`: the block (a vault's first block).
    Block([i32; 3]),
    /// `Pair` and `MultiFace`: the backing slots (position and slot of the block entity that
    /// owns each) that the face reaches, so faces of one block that reach the same slots
    /// (`WorldlyContainer.getSlotsForFace`) are one inventory and faces that reach other slots
    /// are another, and both halves of a double chest are one.
    Slots(Vec<([i32; 3], usize)>),
}

impl InventoryId {
    /// The inventory of the block at `at` whose face reaches `slots`, each as the backing slot it
    /// is (None where it has none). A face with no slots, or one with a slot that has no
    /// backing, is told apart by its block only (`Single`).
    ///
    /// The slots are sorted, so a double chest's halves, which list them in a different order,
    /// still match; the order within one face is not what tells faces apart.
    pub fn of_face(
        at: [i32; 3],
        slots: impl IntoIterator<Item = Option<([i32; 3], usize)>>,
    ) -> Self {
        match slots.into_iter().collect::<Option<Vec<_>>>() {
            Some(mut slots) if !slots.is_empty() => {
                slots.sort_unstable();
                Self::Slots(slots)
            }
            _ => Self::Block(at),
        }
    }
}

/// A block in any level: its level's index and its position (`GlobalPos`).
pub type Site = (usize, [i32; 3]);

/// A link of the network as an order sees it (`LogisticallyLinkedBehaviour`, by priority): its
/// packager (None: none attached, it's a re-packager, or the link is at full power), the
/// inventory that packager reaches (`InventoryIdentifier`, with its level: Create takes two at one
/// position in two levels for one) and its stock (`getAvailableItems`).
#[derive(Clone, Debug)]
pub struct Source<K> {
    pub packager: Option<Site>,
    pub inventory: Option<(usize, InventoryId)>,
    pub stock: Summary<K>,
}

/// `LogisticsManager.findPackagersForRequest`: each ordered stack is taken from the links in
/// turn (those reaching one inventory share one, picked by `pick(n)` in `0..n`), each link's
/// requests numbered by the order it was first used in, the last link's last request marked
/// final; only the first box carries the order. Requests by packager in the order made.
pub fn find_packagers<K: Clone + PartialEq>(
    sources: &[Source<K>],
    order: &Order<K>,
    address: &str,
    order_id: i32,
    mut pick: impl FnMut(usize) -> usize,
) -> Vec<(Site, Request<K>)> {
    let stacks: Vec<&(K, u32)> = order.stacks.iter().filter(|s| s.1 > 0).collect();
    // Links without an inventory first, then one of each inventory's.
    let mut available: Vec<usize> = Vec::new();
    let mut groups: Vec<(&(usize, InventoryId), Vec<usize>)> = Vec::new();
    for (i, s) in sources.iter().enumerate() {
        match &s.inventory {
            Some(id) => match groups.iter_mut().find(|g| g.0 == id) {
                Some(g) => g.1.push(i),
                None => groups.push((id, vec![i])),
            },
            None => available.push(i),
        }
    }
    for (_, g) in &groups {
        available.push(g[pick(g.len()).min(g.len() - 1)]);
    }
    let mut out: Vec<(Site, Request<K>)> = Vec::new();
    let mut used: Vec<usize> = Vec::new();
    let mut final_tracker = Rc::new(Cell::new(false));
    let mut context = Some(order.clone());
    for (i, (item, count)) in stacks.iter().enumerate() {
        let mut remaining = *count;
        let final_entry = i == stacks.len() - 1;
        for &link in &available {
            let used_index = used.iter().position(|u| *u == link);
            let link_index = used_index.unwrap_or(used.len());
            let is_final_link = if used.len().checked_sub(1) == Some(link_index) {
                final_tracker.clone()
            } else {
                Rc::new(Cell::new(false))
            };
            let s = &sources[link];
            let Some(packager) = s.packager else { continue };
            let available_count = s.stock.count_of(item);
            if available_count <= 0 {
                continue;
            }
            let take = remaining.min(available_count as u32);
            out.push((
                packager,
                Request {
                    item: item.clone(),
                    count: take,
                    address: address.to_owned(),
                    link_index: link_index as i32,
                    final_link: is_final_link.clone(),
                    counter: Rc::new(Cell::new(0)),
                    order_id,
                    context: context.clone(),
                },
            ));
            if take > 0 && used_index.is_none() {
                context = None;
                used.push(link);
                final_tracker = is_final_link;
            }
            remaining -= take;
            if remaining > 0 {
                continue;
            }
            if final_entry {
                final_tracker.set(true);
            }
            break;
        }
    }
    out
}

/// The requests grouped by packager (`Multimap.asMap`), packagers in the order first named.
pub fn by_packager<K>(requests: Vec<(Site, Request<K>)>) -> Vec<(Site, VecDeque<Request<K>>)> {
    let mut out: Vec<(Site, VecDeque<Request<K>>)> = Vec::new();
    for (p, r) in requests {
        match out.iter_mut().find(|g| g.0 == p) {
            Some(g) => g.1.push_back(r),
            None => out.push((p, VecDeque::from([r]))),
        }
    }
    out
}

/// One box packed for requests: what it takes and holds (as `package::pack`), its address and
/// its place in the order.
#[derive(Clone, Debug, PartialEq)]
pub struct Requested<K> {
    pub packed: Packed,
    pub address: String,
    pub order: OrderData<K>,
}

/// `PackagerBlockEntity.attemptToSend(queuedRequests)`: one box of the requests at the head of
/// `queue`, taken from `slots` (their counts go down by what it takes). A request done moves on
/// to the next while it goes to the same address in the same order. None when nothing of the
/// request was there (the request is dropped).
pub fn pack_requests<K: Clone + PartialEq>(
    slots: &mut [Option<Slot<K>>],
    queue: &mut VecDeque<Request<K>>,
) -> Option<Requested<K>> {
    let first = queue.front()?;
    let address = first.address.clone();
    let order_id = first.order_id;
    let link_index = first.link_index;
    let final_link = first.final_link.get();
    let fragment_index = first.counter.get();
    first.counter.set(fragment_index + 1);
    let mut context = first.context.clone();
    let mut final_package = false;
    let mut out = Packed::default();
    let mut any = false;
    'outer: for _ in 0..SLOTS {
        let mut continue_packing = true;
        while continue_packing {
            continue_packing = false;
            for i in 0..slots.len() {
                let Some(next) = queue.front_mut() else {
                    break 'outer;
                };
                let Some(s) = &slots[i] else { continue };
                let extracted = s.count.min(64).min(next.count);
                if extracted == 0 || s.key != next.item {
                    continue;
                }
                let (bulky, is_package) = (s.bulky, s.package);
                if bulky && any {
                    continue;
                }
                any = true;
                let view: Vec<Option<(bool, u32)>> = out
                    .contents
                    .iter()
                    .map(|c| {
                        c.map(|(from, n)| (slots[from].as_ref().is_some_and(|f| f.key == s.key), n))
                    })
                    .collect();
                let plan = crate::vault::insert_stacked(&view, extracted, s.max.clamp(1, 64));
                let mut transferred = 0;
                for (slot, n) in plan {
                    transferred += n;
                    match &mut out.contents[slot] {
                        Some((_, c)) => *c += n,
                        c => *c = Some((i, n)),
                    }
                }
                if let Some(s) = &mut slots[i] {
                    s.count -= transferred;
                }
                if transferred > 0 {
                    match out.taken.iter_mut().find(|t| t.0 == i) {
                        Some(t) => t.1 += transferred,
                        None => out.taken.push((i, transferred)),
                    }
                }
                if is_package {
                    out.package = Some(i);
                }
                next.count -= transferred;
                if next.count > 0 {
                    if bulky {
                        break 'outer;
                    }
                    continue;
                }
                final_package = true;
                let done = queue.pop_front().unwrap();
                let Some(next) = queue.front() else {
                    break 'outer;
                };
                if next.address != address || next.order_id != order_id {
                    break 'outer;
                }
                next.counter.set(done.counter.get());
                final_package = false;
                continue_packing = true;
                if next.context.is_some() {
                    context = next.context.clone();
                }
                if bulky {
                    break 'outer;
                }
                break;
            }
        }
    }
    if !any {
        queue.pop_front();
        return None;
    }
    Some(Requested {
        packed: out,
        address,
        order: OrderData {
            order_id,
            link_index,
            final_link,
            fragment_index,
            is_final: final_package,
            context,
        },
    })
}

/// A fragment a re-packager holds: its order data, address and contents.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment<K> {
    pub order: OrderData<K>,
    pub address: String,
    pub contents: Vec<(K, u32)>,
}

/// `PackageRepackageHelper.isOrderComplete`: every link's fragments up to its final one, links
/// up to the final link.
pub fn is_order_complete<K>(fragments: &[&OrderData<K>]) -> bool {
    let mut final_link_reached = false;
    'links: for link in 0..1000 {
        if final_link_reached {
            break;
        }
        'packages: for package in 0..1000 {
            for d in fragments {
                if d.link_index != link || d.fragment_index != package {
                    continue;
                }
                final_link_reached = d.final_link;
                if d.is_final {
                    continue 'links;
                }
                continue 'packages;
            }
            return false;
        }
    }
    true
}

/// A box on its way out of `repack`: its stacks, its order data if it has its own, how many.
type Exported<K> = (Vec<(K, u32)>, Option<OrderData<K>>, u32);

/// A gauge's inputs by network: each item (None: an input without one) and the total asked.
pub type Groups<K> = Vec<(Network, Vec<(Option<K>, u32)>)>;

/// A box a re-packager sends: its nine slots' stacks, its address and order, and how many of
/// it (`BigItemStack.count`).
#[derive(Clone, Debug, PartialEq)]
pub struct Repacked<K> {
    pub contents: Vec<(K, u32)>,
    pub address: String,
    pub order: OrderData<K>,
    pub count: u32,
}

/// `PackageRepackageHelper.repack`: an order's fragments made whole again, the ordered stacks
/// first in the order's order (crafts in boxes of their pattern), nine stacks a box of at most
/// `max(item)` each; boxes without order data are marked order `order_id`, the last one
/// carrying the order. `random` stands in for `r.nextInt()`.
pub fn repack<K: Clone + PartialEq>(
    fragments: &[Fragment<K>],
    order_id: i32,
    max: impl Fn(&K) -> u32,
    mut random: impl FnMut() -> i32,
) -> Vec<Repacked<K>> {
    let mut exporting: Vec<Exported<K>> = Vec::new();
    let mut address = String::new();
    let mut context: Option<Order<K>> = None;
    let mut summary = Summary::default();
    for f in fragments {
        address = f.address.clone();
        if let Some(c) = &f.order.context
            && !c.is_empty()
        {
            context = Some(c.clone());
        }
        for (k, n) in &f.contents {
            summary.add(k, *n as i32);
        }
    }
    let mut ordered: VecDeque<(K, i32)> = VecDeque::new();
    if let Some(ctx) = &context {
        // `repackBasedOnRecipes`.
        for (pattern, count) in &ctx.crafts {
            let mut boxes = 0;
            'crafts: for _ in 0..*count {
                for k in pattern.iter().flatten() {
                    if summary.count_of(k) <= 0 {
                        break 'crafts;
                    }
                    summary.add(k, -1);
                }
                boxes += 1;
            }
            let contents: Vec<(K, u32)> = pattern
                .iter()
                .take(SLOTS)
                .flatten()
                .map(|k| (k.clone(), 1))
                .collect();
            let order = OrderData {
                order_id: random(),
                link_index: 0,
                final_link: true,
                fragment_index: 0,
                is_final: true,
                context: Some(Order::single_recipe(pattern.clone())),
            };
            exporting.push((contents, Some(order), boxes));
        }
        if exporting.is_empty() {
            ordered.extend(ctx.stacks.iter().map(|(k, n)| (k.clone(), *n as i32)));
        }
    }
    let mut all: Vec<(K, i32)> = summary.stacks().to_vec();
    let mut outputs: Vec<(K, u32)> = Vec::new();
    'repack: loop {
        all.retain(|e| e.1 != 0);
        if all.is_empty() {
            break;
        }
        let mut target = ordered.pop_front();
        'search: for entry in all.iter_mut() {
            let mut amount = entry.1;
            if amount == 0 {
                continue;
            }
            if let Some(t) = &target {
                amount = t.1;
                if t.0 != entry.0 {
                    continue;
                }
            }
            while amount > 0 {
                let removed = amount.min(max(&entry.0) as i32).min(entry.1);
                if removed <= 0 {
                    continue 'search;
                }
                outputs.push((entry.0.clone(), removed as u32));
                amount -= removed;
                if let Some(t) = &mut target {
                    t.1 = amount;
                }
                entry.1 -= removed;
            }
            continue 'repack;
        }
    }
    for chunk in outputs.chunks(SLOTS) {
        exporting.push((chunk.to_vec(), None, 1));
    }
    let n = exporting.len();
    exporting
        .into_iter()
        .enumerate()
        .map(|(i, (contents, order, count))| Repacked {
            contents,
            address: address.clone(),
            order: order.unwrap_or_else(|| OrderData {
                order_id,
                link_index: 0,
                final_link: true,
                fragment_index: 0,
                is_final: true,
                context: if i == n - 1 { context.clone() } else { None },
            }),
            count,
        })
        .collect()
}

/// `RequestPromiseQueue`: stacks on their way, with the tick each was promised (its age is the
/// time since: nothing ticks them).
#[derive(Clone, Debug, PartialEq)]
pub struct Promises<K> {
    pub list: Vec<(K, u32, u64)>,
}

impl<K> Default for Promises<K> {
    fn default() -> Self {
        Promises { list: Vec::new() }
    }
}

impl<K: PartialEq> Promises<K> {
    pub fn add(&mut self, key: K, count: u32, now: u64) {
        self.list.push((key, count, now));
    }

    /// `getTotalPromisedAndRemoveExpired` (`expiry` in ticks; None never expires).
    pub fn total(&mut self, key: &K, expiry: Option<u64>, now: u64) -> u32 {
        if let Some(e) = expiry {
            self.list
                .retain(|p| p.0 != *key || now.saturating_sub(p.2) < e);
        }
        self.list.iter().filter(|p| p.0 == *key).map(|p| p.1).sum()
    }

    /// `forceClear`.
    pub fn clear(&mut self, key: &K) {
        self.list.retain(|p| p.0 != *key);
    }

    /// `itemEnteredSystem`: arrivals pay off the oldest promises first.
    pub fn arrived(&mut self, key: &K, mut amount: u32) {
        let mut i = 0;
        while i < self.list.len() && amount > 0 {
            if self.list[i].0 != *key {
                i += 1;
                continue;
            }
            let take = amount.min(self.list[i].1);
            amount -= take;
            self.list[i].1 -= take;
            if self.list[i].1 == 0 {
                self.list.remove(i);
            } else {
                i += 1;
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// `PackagerBlockEntity.submitNewArrivals`: what grew between two summaries of one inventory.
pub fn arrivals<K: Clone + PartialEq>(before: &Summary<K>, after: &Summary<K>) -> Vec<(K, u32)> {
    if after.is_empty() {
        return Vec::new();
    }
    let mut diff = before.clone();
    for (k, n) in after.stacks() {
        diff.add(k, -n);
    }
    diff.stacks()
        .iter()
        .filter(|e| e.1 < 0)
        .map(|e| (e.0.clone(), (-e.1) as u32))
        .collect()
}

/// What a redstone requester does on a rising signal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Nothing encoded: nothing happens.
    Nothing,
    /// Not all in stock and partial requests not allowed (`RedstoneRequesterEffectPacket`
    /// false).
    Denied,
    /// The order goes out; whether any of its stacks was fully in stock.
    Send { any_in_stock: bool },
}

/// `RedstoneRequesterBlockEntity`.
#[derive(Clone, Debug, PartialEq)]
pub struct Requester<K> {
    pub order: Order<K>,
    pub address: String,
    pub allow_partial: bool,
    pub powered: bool,
    pub last_succeeded: bool,
}

impl<K> Default for Requester<K> {
    fn default() -> Self {
        Requester {
            order: Order::default(),
            address: String::new(),
            allow_partial: false,
            powered: false,
            last_succeeded: false,
        }
    }
}

impl<K: Clone + PartialEq> Requester<K> {
    /// `onRedstonePowerChanged`: true when the signal rose and the order should be looked at.
    pub fn power(&mut self, signal: bool) -> bool {
        if self.powered == signal {
            return false;
        }
        self.last_succeeded = false;
        self.powered = signal;
        signal
    }

    /// `triggerRequest` against the network's accurate stock.
    pub fn trigger(&mut self, stock: &Summary<K>) -> Trigger {
        if self.order.is_empty() {
            return Trigger::Nothing;
        }
        let mut ordered = Summary::default();
        for (k, n) in &self.order.stacks {
            ordered.add(k, *n as i32);
        }
        let mut any = false;
        for (k, n) in ordered.stacks() {
            if stock.count_of(k) >= *n {
                any = true;
                continue;
            }
            if !self.allow_partial {
                return Trigger::Denied;
            }
        }
        self.last_succeeded = true;
        Trigger::Send { any_in_stock: any }
    }
}

/// What a factory gauge asks of its network when it is looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum GaugeStep<K> {
    Idle,
    /// A restocker (on a packager): order `amount` of its item from its network to its address,
    /// leaving out its own packager's inventory.
    Restock {
        item: K,
        demand: u32,
    },
    /// Request what the panels feeding it hold, by their networks, to its address; then it
    /// promises `recipe_output` of its item.
    Request,
}

/// `FactoryPanelPosition`: a gauge's block and one of its four panels (`PanelSlot`'s ordinal,
/// `factory::SLOTS`).
pub type PanelPos = ([i32; 3], u8);

/// `FactoryPanelConnection`: the panel feeding one, the amount it asks of it, and its arrow's
/// bend (`arrowBendMode`, -1 for the first that fits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub from: PanelPos,
    pub amount: u32,
    pub bend: i32,
    /// Whether its item was there at the last request (`FactoryPanelConnection.success`).
    pub success: bool,
}

impl Input {
    pub fn new(from: PanelPos, amount: u32) -> Self {
        Input {
            from,
            amount,
            bend: -1,
            success: true,
        }
    }
}

/// `FactoryPanelBehaviour` (one of a gauge's four panels): an item kept at `count` (items, or
/// stacks unless `up_to`) in its network.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel<K> {
    pub filter: Option<K>,
    pub count: u32,
    pub up_to: bool,
    pub network: Network,
    pub recipe_address: String,
    pub recipe_output: u32,
    /// `targetedBy`: panels feeding this one and the amount each asks for.
    pub inputs: Vec<Input>,
    /// `targeting`.
    pub outputs: Vec<PanelPos>,
    /// `targetedByLinks`: the display links joined to it (each the link's position and the
    /// slot its arrow points from, `amount` unused), one a link.
    pub links: Vec<Input>,
    /// `redstonePowered`: a redstone link into it is powered (paused).
    pub redstone_powered: bool,
    /// `activeCraftingArrangement`.
    pub craft: Vec<Option<K>>,
    /// `promiseClearingInterval` (-1: never, 0: 30 s, else minutes).
    pub promise_clearing: i32,
    /// `restocker`: attached to a packager.
    pub restocker: bool,
    pub restocker_promises: Promises<K>,
    /// `timer`: the ticks left until it may ask for something.
    pub timer: u32,
    /// The next tick the timer counts, while it does: it stands still while the panel wants nothing.
    pub counts_from: Option<u64>,
    pub satisfied: bool,
    pub promised_satisfied: bool,
    pub waiting: bool,
    pub last_level: i32,
    pub last_promised: u32,
    pub last_unloaded: u32,
}

impl<K> Panel<K> {
    pub fn new(network: Network) -> Self {
        Panel {
            filter: None,
            count: 0,
            up_to: false,
            network,
            recipe_address: String::new(),
            recipe_output: 1,
            inputs: Vec::new(),
            outputs: Vec::new(),
            links: Vec::new(),
            redstone_powered: false,
            craft: Vec::new(),
            promise_clearing: -1,
            restocker: false,
            restocker_promises: Promises::default(),
            timer: 0,
            counts_from: None,
            satisfied: false,
            promised_satisfied: false,
            waiting: false,
            last_level: 0,
            last_promised: 0,
            last_unloaded: 0,
        }
    }

    /// `getPromiseExpiryTimeInTicks`.
    pub fn promise_expiry(&self) -> Option<u64> {
        match self.promise_clearing {
            -1 => None,
            0 => Some(20 * 30),
            m => Some(m.max(0) as u64 * 20 * 60),
        }
    }

    /// `getAmount() * (upTo ? 1 : maxStackSize)`.
    pub fn demand(&self, max_stack: u32) -> u32 {
        self.count * if self.up_to { 1 } else { max_stack }
    }
}

impl<K: Clone + PartialEq> Panel<K> {
    /// The timer set to `ticks`.
    pub fn set_timer(&mut self, ticks: u32) {
        self.timer = ticks;
        self.counts_from = None;
    }

    /// What is left of the timer at `now`, for a save.
    pub fn timer_at(&self, now: u64) -> u32 {
        let counted = self.counts_from.map_or(0, |from| now.saturating_sub(from));
        self.timer
            .saturating_sub(counted.min(u64::from(u32::MAX)) as u32)
    }

    /// `tickRequests`' timer in the ticks up to `now`, which the panel wanted something in since it
    /// was last looked at: whether it ran out, to start again at `interval`.
    fn run_out(&mut self, now: u64, interval: u32) -> bool {
        self.timer = self.timer.min(interval);
        let due = self.counts_from.unwrap_or(now) + u64::from(self.timer);
        let out = now >= due;
        self.timer = if out {
            interval
        } else {
            (due - now - 1) as u32
        };
        self.counts_from = Some(now + 1);
        out
    }

    /// `tickStorageMonitor` then `tickRequests` at `now`: `in_storage` its item in
    /// the network (the packager's inventory for a restocker), `promised` what is on its way,
    /// `unloaded` the network's links not loaded. Whether it became satisfied (the bulb's
    /// confirm) is `satisfied` after.
    pub fn look(
        &mut self,
        max_stack: u32,
        in_storage: i32,
        promised: u32,
        unloaded: u32,
        (now, interval): (u64, u32),
    ) -> GaugeStep<K> {
        let demand = self.demand(max_stack);
        let empty = self.filter.is_none();
        self.satisfied = empty || in_storage >= demand as i32;
        self.promised_satisfied = empty || in_storage + promised as i32 >= demand as i32;
        self.waiting = unloaded > 0;
        self.last_level = in_storage;
        self.last_promised = promised;
        self.last_unloaded = unloaded;
        if (self.inputs.is_empty() && !self.restocker)
            || self.satisfied
            || self.promised_satisfied
            || self.waiting
            || self.redstone_powered
        {
            self.counts_from = None;
            return GaugeStep::Idle;
        }
        if !self.run_out(now, interval) || crate::package::is_blank(&self.recipe_address) {
            return GaugeStep::Idle;
        }
        if self.restocker {
            return match &self.filter {
                Some(item) => GaugeStep::Restock {
                    item: item.clone(),
                    demand,
                },
                None => GaugeStep::Idle,
            };
        }
        GaugeStep::Request
    }
}

/// `tryRestock`'s amount: what is missing (at most nine stacks), at most what the network has.
pub fn restock_amount(
    demand: u32,
    promised: u32,
    in_storage: i32,
    max_stack: u32,
    available: i32,
) -> u32 {
    let missing = (i64::from(demand) - i64::from(promised) - i64::from(in_storage))
        .clamp(0, i64::from(max_stack) * 9) as u32;
    missing.min(available.max(0) as u32)
}

/// `tickRequests`' consolidation: the inputs' items by network (in the order first seen) and the
/// total each is asked for; None when any input is not loaded or not active (the gauge waits).
pub fn consolidate<K: Clone + PartialEq>(
    inputs: &[Input],
    source: impl Fn(PanelPos) -> Option<(Network, Option<K>)>,
) -> Option<Groups<K>> {
    let mut out: Groups<K> = Vec::new();
    for Input { from, amount, .. } in inputs {
        let (net, item) = source(*from)?;
        let group = match out.iter_mut().position(|g| g.0 == net) {
            Some(i) => &mut out[i].1,
            None => {
                out.push((net, Vec::new()));
                &mut out.last_mut().unwrap().1
            }
        };
        match group.iter_mut().find(|e| e.0 == item) {
            Some(e) => e.1 += amount,
            None => group.push((item, *amount)),
        }
    }
    Some(out)
}

/// `LogisticsNetwork.owner` and `locked` (`GlobalLogisticsManager.linkAdded`: the first player
/// to link a block owns the network).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ownership {
    pub owner: Option<u128>,
    pub locked: bool,
}

/// A stock link a moving structure took: it left its level without `linkRemoved`, so its network
/// still counts it (`LogisticsNetwork.totalLinks`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ride {
    pub from: [i32; 3],
    /// The ride's own number, as another link may be taken from the same place; 0 for one of a
    /// version without. None once its link found no room to land: Create counts the place on.
    pub id: Option<i64>,
}

/// The links of a level riding moving structures, by network.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Riding(HashMap<Network, Vec<Ride>>);

impl Riding {
    pub fn add(&mut self, net: Network, ride: Ride) {
        self.0.entry(net).or_default().push(ride);
    }

    /// `ride` ended, its link standing again.
    pub fn landed(&mut self, net: Network, ride: Ride) -> bool {
        let mut one = true;
        self.settle(net, |r| *r == ride && std::mem::take(&mut one))
    }

    /// `ride` ended without room for its link (`Contraption.addBlocksToWorld`, which destroys no
    /// block entity): only the place it was taken from is counted on.
    pub fn lost(&mut self, net: Network, ride: Ride) -> bool {
        let lost = self.landed(net, ride);
        if lost {
            self.add(net, Ride { id: None, ..ride });
        }
        lost
    }

    /// A link of `net` stands at `pos`: it takes the place of those lost from there, as
    /// `totalLinks` has a place once.
    pub fn stands(&mut self, net: Network, pos: [i32; 3]) -> bool {
        self.settle(net, |r| r.from == pos && r.id.is_none())
    }

    fn settle(&mut self, net: Network, mut ended: impl FnMut(&Ride) -> bool) -> bool {
        let Some(rides) = self.0.get_mut(&net) else {
            return false;
        };
        let before = rides.len();
        rides.retain(|r| !ended(r));
        let any = rides.len() != before;
        if rides.is_empty() {
            self.0.remove(&net);
        }
        any
    }

    pub fn count(&self, net: Network) -> usize {
        self.0.get(&net).map_or(0, Vec::len)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Ride, Network)> + '_ {
        let nets = self.0.iter();
        nets.flat_map(|(net, rides)| rides.iter().map(|r| (*r, *net)))
    }
}

/// A logistics network as `LogisticsNetworkSavedData` keeps it across restarts
/// (`LogisticsNetwork.write`): its links (`totalLinks`, loaded or not), its gauges' promises
/// (`panelPromises`: item, count and `ticksExisted`) and its owner.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedNetwork<K> {
    pub id: Network,
    /// Dimension index and position.
    pub links: Vec<(usize, [i32; 3])>,
    /// Its links riding moving structures, by the level they were taken from.
    pub riding: Vec<(usize, Ride)>,
    pub promises: Vec<(K, u32, u64)>,
    pub ownership: Ownership,
}

/// What a level knows of the networks: its stock links' networks (loaded and unloaded).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LevelNetworks {
    pub links: Vec<([i32; 3], Network)>,
    pub riding: Vec<(Ride, Network)>,
}

/// What the networks keep for every level: `LogisticsNetwork.panelPromises` (each promise holding
/// the tick it was made), and `owner` and `locked`.
#[derive(Clone, Debug, PartialEq)]
pub struct Shared<K> {
    pub promises: HashMap<Network, Promises<K>>,
    pub owners: HashMap<Network, Ownership>,
}

impl<K> Default for Shared<K> {
    fn default() -> Self {
        Shared {
            promises: HashMap::new(),
            owners: HashMap::new(),
        }
    }
}

/// The networks to save at tick `now`: every network with a link in any level or riding and every
/// one with an owner or lock (Create drops a network only as its last link is destroyed,
/// `linkRemoved`, which is for the caller), by id, its links by level and position, its promises
/// with their age.
pub fn save_networks<K: Clone>(
    levels: &[LevelNetworks],
    shared: &Shared<K>,
    now: u64,
) -> Vec<SavedNetwork<K>> {
    let mut by_id: HashMap<Network, SavedNetwork<K>> = HashMap::new();
    let empty = |net: Network| SavedNetwork {
        id: net,
        links: Vec::new(),
        riding: Vec::new(),
        promises: Vec::new(),
        ownership: shared.owners.get(&net).copied().unwrap_or_default(),
    };
    for (dim, level) in levels.iter().enumerate() {
        for (pos, net) in &level.links {
            let n = by_id.entry(*net).or_insert_with(|| empty(*net));
            if !n.links.contains(&(dim, *pos)) {
                n.links.push((dim, *pos));
            }
        }
        for (ride, net) in &level.riding {
            let n = by_id.entry(*net).or_insert_with(|| empty(*net));
            n.riding.push((dim, *ride));
        }
    }
    for (net, ownership) in &shared.owners {
        if *ownership != Ownership::default() {
            by_id.entry(*net).or_insert_with(|| empty(*net));
        }
    }
    for (net, p) in &shared.promises {
        if let Some(n) = by_id.get_mut(net) {
            let aged = |(k, c, at): &(K, u32, u64)| (k.clone(), *c, now.saturating_sub(*at));
            n.promises = p.list.iter().map(aged).collect();
        }
    }
    let mut out: Vec<SavedNetwork<K>> = by_id.into_values().collect();
    out.sort_by_key(|n| n.id);
    for n in &mut out {
        n.links.sort_unstable();
        n.riding.sort_unstable();
    }
    out
}

/// The saved networks read back at tick `now` (`LogisticsNetworkSavedData.load`): each level's
/// links (all unloaded until their columns load), and the promises and owners.
pub fn load_networks<K: Clone>(
    saved: &[SavedNetwork<K>],
    levels: usize,
    now: u64,
) -> (Vec<LevelNetworks>, Shared<K>) {
    let mut out = vec![LevelNetworks::default(); levels];
    let mut shared = Shared::default();
    for n in saved {
        for (dim, pos) in &n.links {
            if let Some(level) = out.get_mut(*dim) {
                level.links.push((*pos, n.id));
            }
        }
        for (dim, ride) in &n.riding {
            if let Some(level) = out.get_mut(*dim) {
                level.riding.push((*ride, n.id));
            }
        }
        if n.ownership != Ownership::default() {
            shared.owners.insert(n.id, n.ownership);
        }
        if n.promises.is_empty() {
            continue;
        }
        let list = n
            .promises
            .iter()
            .map(|(k, c, age)| (k.clone(), *c, now.saturating_sub(*age)))
            .collect();
        shared.promises.insert(n.id, Promises { list });
    }
    (out, shared)
}

/// Settles the links a level's networks count as unloaded at positions whose columns are loaded.
/// Versions up to 0.2.0 saved no `Freq` for a stock link, so its network is the only record of
/// where it belongs: a link without a network (`link_at`: `Some(None)`) rejoins the one network
/// that names its position, and is returned with it. If several name it (a lost link was replaced
/// on a new network, and that one lost too), the link joins none and each keeps it, or a network
/// left without links would lose its owner, lock and promises. Any other such entry is dropped, as
/// the link it stood for went without `linkRemoved`; the flag says whether one was.
pub fn rejoin(
    unloaded: &mut HashMap<Network, Vec<[i32; 3]>>,
    loaded: impl Fn([i32; 3]) -> bool,
    link_at: impl Fn([i32; 3]) -> Option<Option<Network>>,
) -> (Vec<([i32; 3], Network)>, bool) {
    let mut found: BTreeMap<[i32; 3], Vec<Network>> = BTreeMap::new();
    for (net, links) in unloaded.iter_mut() {
        links.retain(|pos| {
            let here = loaded(*pos);
            if here {
                found.entry(*pos).or_default().push(*net);
            }
            !here
        });
    }
    unloaded.retain(|_, links| !links.is_empty());
    let mut back = Vec::new();
    let mut dropped = false;
    for (pos, nets) in found {
        match (link_at(pos), nets.as_slice()) {
            (Some(None), [net]) => back.push((pos, *net)),
            (Some(None), nets) => {
                for net in nets {
                    unloaded.entry(*net).or_default().push(pos);
                }
            }
            _ => dropped = true,
        }
    }
    (back, dropped)
}

/// `PackagerLinkBlockEntity.playEffect`: where a stock link's waves start, out of its bulb, and
/// whether they go down. `face` is the block's `face`, `facing` its horizontal `facing`.
pub fn link_waves(pos: [i32; 3], face: Face, facing: Dir) -> ([f64; 3], bool) {
    let out = if face == Face::Floor { 0.125 } else { -0.125 };
    let up = if face == Face::Wall { 0.25 } else { 0.0 };
    let side = facing.offset();
    let at: [f64; 3] = std::array::from_fn(|i| f64::from(pos[i]) + 0.5 + f64::from(side[i]) * out);
    ([at[0], at[1] + up, at[2]], face == Face::Ceiling)
}

/// `PackagerLinkBlockEntity.getBulbFacing` and `getBulbOffset`: the side a stock link's bulb
/// points to, and where its tube is before it is turned that way.
pub fn link_bulb(face: Face, facing: Dir) -> (Dir, [f32; 3]) {
    let at = match face {
        Face::Wall => return (facing, [11.0, 6.0, 5.0].map(|v| v / 16.0)),
        Face::Floor => crate::decor::horizontal_angle(facing),
        Face::Ceiling => -crate::decor::horizontal_angle(facing),
    };
    // `VecHelper.rotateCentered` about y.
    let (sin, cos) = at.to_radians().sin_cos();
    let (x, z) = (-3.0 / 16.0, 3.0 / 16.0);
    let to = if face == Face::Floor {
        Dir::Up
    } else {
        Dir::Down
    };
    (
        to,
        [0.5 + x * cos + z * sin, 6.0 / 16.0, 0.5 + z * cos - x * sin],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(items: &[(&'static str, i32)]) -> Summary<&'static str> {
        let mut s = Summary::default();
        for (k, n) in items {
            s.add(k, *n);
        }
        s
    }

    #[test]
    fn a_stock_link_s_waves_and_bulb_follow_how_it_hangs() {
        let pos = [4, 70, -2];
        let waves = |face, facing| link_waves(pos, face, facing);
        assert_eq!(waves(Face::Floor, Dir::East), ([4.625, 70.5, -1.5], false));
        assert_eq!(waves(Face::Wall, Dir::North), ([4.5, 70.75, -1.375], false));
        assert_eq!(waves(Face::Ceiling, Dir::West), ([4.625, 70.5, -1.5], true));

        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i] / 16.0).abs() < 1e-5);
        for (face, facing, to, at) in [
            (Face::Floor, Dir::South, Dir::Up, [5.0, 6.0, 11.0]),
            (Face::Floor, Dir::North, Dir::Up, [11.0, 6.0, 5.0]),
            (Face::Floor, Dir::East, Dir::Up, [11.0, 6.0, 11.0]),
            (Face::Ceiling, Dir::East, Dir::Down, [5.0, 6.0, 5.0]),
            (Face::Wall, Dir::East, Dir::East, [11.0, 6.0, 5.0]),
        ] {
            let (dir, offset) = link_bulb(face, facing);
            assert_eq!(dir, to);
            assert!(near(offset, at), "{face:?} {facing:?} {offset:?}");
        }
    }

    #[test]
    fn summaries_add_count_and_sort_as_create() {
        let mut s = summary(&[("iron", 10), ("gold", 3), ("iron", 54)]);
        assert_eq!(s.count_of(&"iron"), 64);
        assert_eq!(s.count_of(&"dirt"), 0);
        assert_eq!(s.total(), 67);
        assert_eq!(s.stacks(), &[("iron", 64), ("gold", 3)]);
        s.add(&"dirt", 100);
        assert_eq!(s.by_count(), vec![("dirt", 100), ("iron", 64), ("gold", 3)]);
        // A creative crate counts as INF, and stays there.
        s.add(&"cobble", INF);
        s.add(&"cobble", 5);
        assert_eq!(s.count_of(&"cobble"), INF);
        assert!(s.erase(&"gold"));
        assert_eq!(s.count_of(&"gold"), 0);
        assert!(!s.is_empty());
        let mut net = Summary::default();
        let mut a = summary(&[("iron", 1)]);
        a.contributing_links = 1;
        net.add_all(&a);
        net.add_all(&a);
        assert_eq!((net.count_of(&"iron"), net.contributing_links), (2, 2));
        assert_eq!(net.total_of_matching(|k| k.starts_with('i')), 2);
    }

    fn source(p: i32, inv: Option<i32>, stock: &[(&'static str, i32)]) -> Source<&'static str> {
        Source {
            packager: Some((0, [p, 0, 0])),
            inventory: inv.map(|i| (0, InventoryId::Block([i, 0, 0]))),
            stock: summary(stock),
        }
    }

    /// A furnace's faces as `getSlotsForFace` reaches them: the sides slot 1, the top slot 0,
    /// the bottom slots 2 then 1.
    fn furnace(face: &str) -> InventoryId {
        let at = [4, 64, 4];
        let slots: &[usize] = match face {
            "top" => &[0],
            "bottom" => &[2, 1],
            _ => &[1],
        };
        InventoryId::of_face(at, slots.iter().map(|s| Some((at, *s))))
    }

    #[test]
    fn faces_reaching_the_same_slots_are_one_inventory() {
        assert_eq!(furnace("north"), furnace("east"));
    }

    #[test]
    fn faces_reaching_other_slots_are_other_inventories() {
        assert_ne!(furnace("north"), furnace("top"));
        assert_ne!(furnace("north"), furnace("bottom"));
        assert_ne!(furnace("top"), furnace("bottom"));
    }

    #[test]
    fn faces_sharing_only_some_slots_are_other_inventories() {
        // A brewing stand's bottom reaches the three bottles; its sides those and the fuel.
        let at = [0, 64, 0];
        let bottom = InventoryId::of_face(at, (0..3).map(|s| Some((at, s))));
        let side = InventoryId::of_face(at, [0, 1, 2, 4].map(|s| Some((at, s))));
        assert_ne!(bottom, side);
    }

    #[test]
    fn the_halves_of_a_double_chest_are_one_inventory() {
        let (a, b) = ([0, 64, 0], [1, 64, 0]);
        let from_a = InventoryId::of_face(
            a,
            (0..2)
                .map(|s| Some((a, s)))
                .chain((0..2).map(|s| Some((b, s)))),
        );
        let from_b = InventoryId::of_face(
            b,
            (0..2)
                .map(|s| Some((b, s)))
                .chain((0..2).map(|s| Some((a, s)))),
        );
        assert_eq!(from_a, from_b);
        // Another chest's slots are another inventory.
        let other = InventoryId::of_face([9, 64, 0], (0..2).map(|s| Some(([9, 64, 0], s))));
        assert_ne!(from_a, other);
    }

    #[test]
    fn a_face_without_backing_slots_is_told_apart_by_its_block() {
        let at = [2, 64, 2];
        // A composter's slots have no backing; a face reaching none is no slots either.
        assert_eq!(InventoryId::of_face(at, [None]), InventoryId::Block(at));
        assert_eq!(InventoryId::of_face(at, []), InventoryId::Block(at));
        assert_eq!(
            InventoryId::of_face(at, [Some((at, 0)), None]),
            InventoryId::Block(at)
        );
        assert_ne!(InventoryId::Block(at), InventoryId::Block([3, 64, 2]));
    }

    #[test]
    fn links_on_faces_of_one_furnace_pick_one_packager_only_when_they_share_slots() {
        let on = |p: i32, face: &str| Source {
            packager: Some((0, [p, 0, 0])),
            inventory: Some((0, furnace(face))),
            stock: summary(&[("iron", 10)]),
        };
        let order = Order::simple(vec![("iron", 20)]);
        // The two sides reach slot 1: one of them is used.
        let r = find_packagers(&[on(1, "north"), on(2, "south")], &order, "x", 1, |_| 0);
        assert_eq!(r.len(), 1);
        // A side and the top reach other slots: both are used.
        let r = find_packagers(&[on(1, "north"), on(2, "top")], &order, "x", 1, |_| 0);
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn an_order_keeps_its_crafts_while_its_stacks_are_theirs() {
        let order = Order {
            stacks: vec![("iron", 6), ("stick", 2)],
            crafts: vec![(vec![Some("iron"), Some("iron"), None, Some("stick")], 2)],
        };
        let split = vec![("stick", 2), ("iron", 2), ("iron", 2)];
        assert_eq!(order.with_stacks(split).crafts, order.crafts);
        for other in [vec![("iron", 4)], vec![("iron", 4), ("stick", 3)]] {
            assert!(order.with_stacks(other.clone()).crafts.is_empty());
        }
        assert!(
            Order::simple(vec![("iron", 1)])
                .with_stacks(vec![])
                .crafts
                .is_empty()
        );
    }

    #[test]
    fn one_position_in_two_levels_is_two_inventories_and_two_packagers() {
        let on = |dim: usize| Source {
            packager: Some((dim, [1, 0, 0])),
            inventory: Some((dim, InventoryId::Block([2, 0, 0]))),
            stock: summary(&[("iron", 10)]),
        };
        let order = Order::simple(vec![("iron", 15)]);
        let r = by_packager(find_packagers(&[on(0), on(1)], &order, "x", 1, |_| 0));
        let taken: Vec<_> = r.iter().map(|(p, q)| (p.0, q[0].count)).collect();
        assert_eq!(taken, [(0, 10), (1, 5)]);
    }

    #[test]
    fn orders_split_across_packagers_in_link_order() {
        // 100 iron from three links: 40, 30, then 30 of the third's 50; 5 gold from the second.
        let sources = [
            source(1, Some(1), &[("iron", 40)]),
            source(2, Some(2), &[("iron", 30), ("gold", 9)]),
            source(3, Some(3), &[("iron", 50)]),
        ];
        let order = Order::simple(vec![("iron", 100), ("gold", 5)]);
        let r = find_packagers(&sources, &order, "Base", 7, |_| 0);
        let view: Vec<_> = r
            .iter()
            .map(|(p, q)| (p.1[0], q.item, q.count, q.link_index, q.context.is_some()))
            .collect();
        assert_eq!(
            view,
            vec![
                (1, "iron", 40, 0, true),
                (2, "iron", 30, 1, false),
                (3, "iron", 30, 2, false),
                (2, "gold", 5, 1, false),
            ]
        );
        assert!(
            r.iter()
                .all(|(_, q)| q.address == "Base" && q.order_id == 7)
        );
        // The order ends at link 1, not the last link first used: the final flag goes to that
        // link's (link 2's) requests, as Create's tracker does; link 1's gold keeps its own.
        assert!(r[2].1.final_link.get());
        assert!(!r[3].1.final_link.get());
        assert!(!r[0].1.final_link.get());
        // Grouped by packager in first-named order.
        let g = by_packager(r);
        assert_eq!(
            g.iter().map(|(p, q)| (p.1[0], q.len())).collect::<Vec<_>>(),
            vec![(1, 1), (2, 2), (3, 1)]
        );
    }

    #[test]
    fn the_last_link_used_carries_the_final_flag() {
        let sources = [
            source(1, None, &[("iron", 10)]),
            source(2, None, &[("iron", 10), ("gold", 10)]),
        ];
        let order = Order::simple(vec![("iron", 15), ("gold", 4)]);
        let r = find_packagers(&sources, &order, "x", 1, |_| 0);
        // iron: 10 + 5 (link 1 is now the last used); gold from link 1 too: shares its flag.
        assert_eq!(r.len(), 3);
        assert!(Rc::ptr_eq(&r[1].1.final_link, &r[2].1.final_link));
        assert!(r[2].1.final_link.get());
        assert!(!r[0].1.final_link.get());
        // Links reaching one inventory: one of them is picked.
        let sources = [
            source(1, Some(9), &[("iron", 10)]),
            source(2, Some(9), &[("iron", 10)]),
        ];
        let r = find_packagers(&sources, &Order::simple(vec![("iron", 15)]), "x", 1, |n| {
            n - 1
        });
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].0.1[0], r[0].1.count), (2, 10));
        // A link without a packager, or without the item, is passed by.
        let mut none = source(1, None, &[("iron", 10)]);
        none.packager = None;
        let r = find_packagers(
            &[none, source(2, None, &[("gold", 1)])],
            &Order::simple(vec![("iron", 1)]),
            "x",
            1,
            |_| 0,
        );
        assert!(r.is_empty());
    }

    fn slot(key: &'static str, count: u32) -> Option<Slot<&'static str>> {
        Some(Slot {
            key,
            count,
            max: 64,
            bulky: false,
            package: false,
        })
    }

    fn request(
        item: &'static str,
        count: u32,
        address: &str,
        order: i32,
        link: i32,
    ) -> Request<&'static str> {
        Request {
            item,
            count,
            address: address.into(),
            link_index: link,
            final_link: Rc::new(Cell::new(false)),
            counter: Rc::new(Cell::new(0)),
            order_id: order,
            context: None,
        }
    }

    #[test]
    fn requests_are_packed_into_numbered_fragments() {
        // 700 cobble requested from 12 stacks: two boxes of 576 and 124.
        let mut slots: Vec<_> = (0..12).map(|_| slot("cobble", 64)).collect();
        let mut q = VecDeque::from([request("cobble", 700, "Base", 3, 0)]);
        q[0].context = Some(Order::simple(vec![("cobble", 700)]));
        let a = pack_requests(&mut slots, &mut q).unwrap();
        let taken: u32 = a.packed.taken.iter().map(|t| t.1).sum();
        assert_eq!(taken, 576);
        assert_eq!(
            (a.order.fragment_index, a.order.is_final, a.address.as_str()),
            (0, false, "Base")
        );
        assert!(a.order.context.is_some());
        let b = pack_requests(&mut slots, &mut q).unwrap();
        let taken: u32 = b.packed.taken.iter().map(|t| t.1).sum();
        assert_eq!(taken, 124);
        assert_eq!((b.order.fragment_index, b.order.is_final), (1, true));
        assert!(q.is_empty());
        // Two requests to one address and order share a box; another address starts a new one.
        let mut slots = vec![slot("iron", 10), slot("gold", 10)];
        let mut q = VecDeque::from([
            request("iron", 4, "A", 1, 0),
            request("gold", 3, "A", 1, 0),
            request("gold", 2, "B", 2, 0),
        ]);
        let a = pack_requests(&mut slots, &mut q).unwrap();
        assert_eq!(a.packed.contents[0], Some((0, 4)));
        assert_eq!(a.packed.contents[1], Some((1, 3)));
        assert!(a.order.is_final);
        let b = pack_requests(&mut slots, &mut q).unwrap();
        assert_eq!(
            (b.address.as_str(), b.packed.contents[0]),
            ("B", Some((1, 2)))
        );
        // Nothing there: the request is dropped.
        let mut q = VecDeque::from([request("dirt", 1, "A", 1, 0)]);
        assert_eq!(pack_requests(&mut slots, &mut q), None);
        assert!(q.is_empty());
    }

    fn data(link: i32, fragment: i32, final_link: bool, is_final: bool) -> OrderData<&'static str> {
        OrderData {
            order_id: 5,
            link_index: link,
            final_link,
            fragment_index: fragment,
            is_final,
            context: None,
        }
    }

    #[test]
    fn orders_are_complete_when_every_fragment_is_there() {
        let a = data(0, 0, false, false);
        let b = data(0, 1, false, true);
        let c = data(1, 0, true, true);
        assert!(is_order_complete(&[&a, &b, &c]));
        assert!(is_order_complete(&[&c, &b, &a]), "in any order");
        assert!(
            !is_order_complete(&[&a, &c]),
            "link 0's last fragment missing"
        );
        assert!(!is_order_complete(&[&a, &b]), "link 1 missing");
        assert!(is_order_complete(&[&data(0, 0, true, true)]));
    }

    #[test]
    fn fragments_repack_complete_in_the_orders_order() {
        let mut first = data(0, 0, false, true);
        first.context = Some(Order::simple(vec![("gold", 3), ("iron", 70)]));
        let frags = [
            Fragment {
                order: first,
                address: "Base".into(),
                contents: vec![("iron", 64), ("dirt", 2)],
            },
            Fragment {
                order: data(1, 0, true, true),
                address: "Base".into(),
                contents: vec![("iron", 6), ("gold", 3)],
            },
        ];
        let out = repack(&frags, 5, |_| 64, || 0);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].contents,
            vec![("gold", 3), ("iron", 64), ("iron", 6), ("dirt", 2)]
        );
        assert_eq!(out[0].address, "Base");
        assert_eq!(
            (out[0].order.order_id, out[0].order.is_final, out[0].count),
            (5, true, 1)
        );
        assert!(
            out[0].order.context.is_some(),
            "the last box carries the order"
        );
        // Crafts: one box per pattern, as many as the stock makes.
        let mut d = data(0, 0, true, true);
        d.context = Some(Order {
            stacks: vec![("plank", 4)],
            crafts: vec![(vec![Some("plank"), None, None, Some("plank")], 2)],
        });
        let frags = [Fragment {
            order: d,
            address: "Saw".into(),
            contents: vec![("plank", 5)],
        }];
        let out = repack(&frags, 9, |_| 64, || 42);
        assert_eq!(out[0].contents, vec![("plank", 1), ("plank", 1)]);
        assert_eq!((out[0].count, out[0].order.order_id), (2, 42));
        // The box carries the grid with its gaps.
        let grid = vec![Some("plank"), None, None, Some("plank")];
        assert_eq!(out[0].order.context, Some(Order::single_recipe(grid)));
        // The plank left over goes in a box of its own.
        assert_eq!(out[1].contents, vec![("plank", 1)]);
        assert_eq!(out[1].order.order_id, 9);
    }

    #[test]
    fn redstone_requesters_send_on_a_rising_signal_when_stocked() {
        let mut r = Requester {
            order: Order::simple(vec![("iron", 10), ("gold", 5)]),
            address: "Base".into(),
            ..Default::default()
        };
        assert!(r.power(true));
        assert!(!r.power(true), "only a change");
        let stock = summary(&[("iron", 20), ("gold", 2)]);
        assert_eq!(r.trigger(&stock), Trigger::Denied);
        assert!(!r.last_succeeded);
        r.allow_partial = true;
        assert_eq!(r.trigger(&stock), Trigger::Send { any_in_stock: true });
        assert!(r.last_succeeded);
        assert!(!r.power(false));
        assert!(!r.last_succeeded);
        assert_eq!(
            Requester::<&str>::default().trigger(&stock),
            Trigger::Nothing
        );
    }

    #[test]
    fn a_gauge_s_timer_stands_still_while_it_wants_nothing() {
        let mut p = Panel::new(1);
        p.filter = Some("iron");
        p.count = 10;
        p.up_to = true;
        p.restocker = true;
        p.recipe_address = "Here".into();
        let asks = |p: &mut Panel<&str>, stock, promised, now| {
            p.look(64, stock, promised, 0, (now, 100)) != GaugeStep::Idle
        };
        assert!(asks(&mut p, 9, 0, 1000), "the first time at once");
        assert!(!asks(&mut p, 9, 1, 1020), "promised");
        assert!(!asks(&mut p, 10, 0, 1040), "arrived");
        // Satisfied for a long while, then short again: the whole interval from there.
        assert!(!asks(&mut p, 10, 0, 5000));
        assert!(!asks(&mut p, 7, 0, 5020));
        assert_eq!(p.timer_at(5021), 99);
        assert!(!asks(&mut p, 5, 0, 5100));
        assert_eq!(p.timer_at(5119), 1);
        assert!(!asks(&mut p, 5, 0, 5119));
        assert!(asks(&mut p, 5, 0, 5120));
        // Without an address the timer goes round too.
        p.recipe_address.clear();
        assert!(!asks(&mut p, 5, 0, 5221));
        assert_eq!(p.timer_at(5222), 100);
        // Changed on its board: half of it. A lower setting counts at once.
        p.recipe_address = "Here".into();
        p.set_timer(50);
        assert!(!asks(&mut p, 5, 0, 5300));
        assert!(asks(&mut p, 5, 0, 5350));
        assert!(!p.run_out(5360, 20));
        assert!(p.run_out(5380, 20));
    }

    #[test]
    fn gauges_request_below_their_target_only() {
        let mut p = Panel::new(1);
        p.filter = Some("iron");
        p.count = 2;
        p.restocker = true;
        // Two stacks wanted: 128.
        assert_eq!(p.look(64, 100, 0, 0, (1, 0)), GaugeStep::Idle, "no address");
        p.recipe_address = "Here".into();
        assert_eq!(
            p.look(64, 100, 0, 0, (2, 0)),
            GaugeStep::Restock {
                item: "iron",
                demand: 128
            }
        );
        assert_eq!(restock_amount(128, 0, 100, 64, 1000), 28);
        assert_eq!(restock_amount(128, 0, 100, 64, 5), 5);
        assert_eq!(
            restock_amount(1000, 0, 0, 16, 1000),
            144,
            "nine stacks at most"
        );
        assert_eq!(p.look(64, 100, 28, 0, (3, 0)), GaugeStep::Idle, "promised");
        assert!(p.promised_satisfied && !p.satisfied);
        assert_eq!(p.look(64, 128, 0, 0, (4, 0)), GaugeStep::Idle);
        assert!(p.satisfied);
        assert_eq!(
            p.look(64, 0, 0, 1, (5, 0)),
            GaugeStep::Idle,
            "waiting for links"
        );
        p.up_to = true;
        assert_eq!(p.demand(64), 2);
        // A panel fed by others requests.
        let mut q = Panel::new(1);
        q.filter = Some("plate");
        q.count = 1;
        q.up_to = true;
        q.recipe_address = "Press".into();
        assert_eq!(
            q.look(64, 0, 0, 0, (6, 0)),
            GaugeStep::Idle,
            "nothing feeds it"
        );
        q.inputs.push(Input::new(([1, 0, 0], 0), 2));
        q.inputs.push(Input::new(([2, 0, 0], 0), 3));
        assert_eq!(q.look(64, 0, 0, 0, (7, 0)), GaugeStep::Request);
        let c = consolidate(&q.inputs, |_| Some((7, Some("iron")))).unwrap();
        assert_eq!(c, vec![(7, vec![(Some("iron"), 5)])]);
        let c = consolidate(&q.inputs, |p| Some((p.0[0] as u128, Some("iron")))).unwrap();
        assert_eq!(c.len(), 2, "by network");
        assert_eq!(consolidate::<&str>(&q.inputs, |_| None), None);
    }

    #[test]
    fn promises_expire_and_are_paid_off_by_arrivals() {
        let mut p = Promises::default();
        p.add("iron", 10, 0);
        p.add("iron", 5, 50);
        p.add("gold", 1, 0);
        assert_eq!(p.total(&"iron", None, 1000), 15);
        p.arrived(&"iron", 12);
        assert_eq!(p.list, vec![("iron", 3, 50), ("gold", 1, 0)]);
        assert_eq!(p.total(&"iron", Some(600), 700), 0, "expired");
        assert_eq!(p.total(&"gold", Some(600), 700), 0);
        let before = summary(&[("iron", 5)]);
        let after = summary(&[("iron", 9), ("gold", 2)]);
        assert_eq!(arrivals(&before, &after), vec![("iron", 4), ("gold", 2)]);
    }

    #[test]
    fn network_ids_round_trip() {
        let id = network_id("123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(network_text(id), "123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(network_from_ints(&network_ints(id)), Some(id));
        assert_eq!(network_id("Mine"), network_id("Mine"));
        assert_ne!(network_id("Mine"), network_id("Farm"));
    }

    #[test]
    fn networks_save_and_load_round_trip() {
        let (a, b) = (network_id("Base"), network_id("Mine"));
        let mut promises = Promises::default();
        promises.add("iron", 10, 900);
        promises.add("gold", 3, 990);
        let levels = vec![
            LevelNetworks {
                links: vec![([1, 2, 3], a), ([0, 0, 0], a), ([1, 2, 3], a)],
                riding: vec![],
            },
            LevelNetworks {
                links: vec![([5, 5, 5], b)],
                riding: vec![],
            },
            LevelNetworks::default(),
        ];
        let ownership = Ownership {
            owner: Some(7),
            locked: true,
        };
        let shared = Shared {
            promises: HashMap::from([(a, promises), (network_id("Gone"), Promises::default())]),
            owners: HashMap::from([(a, ownership)]),
        };
        let saved = save_networks(&levels, &shared, 1000);
        assert_eq!(saved.len(), 2, "networks of nothing are not kept");
        let base = saved.iter().find(|n| n.id == a).unwrap();
        assert_eq!(base.links, vec![(0, [0, 0, 0]), (0, [1, 2, 3])]);
        assert_eq!(base.promises, vec![("iron", 10, 100), ("gold", 3, 10)]);
        assert_eq!(base.ownership.owner, Some(7));
        // Read back after a restart at tick 1000 (the game time is saved too): the same
        // links, promises of the same age, the same owner; saved again, the same networks.
        let (back, shared_back) = load_networks(&saved, 3, 1000);
        assert_eq!(shared_back.owners, shared.owners);
        assert_eq!(back[1].links, vec![([5, 5, 5], b)]);
        assert_eq!(
            shared_back.promises[&a].list,
            vec![("iron", 10, 900), ("gold", 3, 990)]
        );
        assert_eq!(save_networks(&back, &shared_back, 1000), saved);
        // Ages count on from the save.
        let (_, later) = load_networks(&saved, 3, 5000);
        assert_eq!(later.promises[&a].list[0].2, 4900);
    }

    #[test]
    fn an_owner_outlives_links_lost_without_being_destroyed() {
        let mut promises = Promises::default();
        promises.add("iron", 10, 900);
        let levels = vec![LevelNetworks::default()];
        let ownership = Ownership {
            owner: Some(7),
            locked: true,
        };
        let shared = Shared {
            promises: HashMap::from([(5, promises)]),
            owners: HashMap::from([(5, ownership), (6, Ownership::default())]),
        };
        let saved = save_networks(&levels, &shared, 1000);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].promises, vec![("iron", 10, 100)]);
        let (back, shared) = load_networks(&saved, 1, 1000);
        assert_eq!(shared.owners, HashMap::from([(5, ownership)]));
        assert_eq!(save_networks(&back, &shared, 1000), saved);
    }

    #[test]
    fn a_network_whose_last_link_rides_is_kept() {
        let mut promises = Promises::default();
        promises.add("iron", 10, 900);
        let mut levels = vec![LevelNetworks::default(), LevelNetworks::default()];
        let ride = Ride {
            from: [1, 2, 3],
            id: Some(4),
        };
        levels[1].riding = vec![(ride, 5)];
        let ownership = Ownership {
            owner: Some(7),
            locked: true,
        };
        let shared = Shared {
            promises: HashMap::from([(5, promises)]),
            owners: HashMap::from([(5, ownership)]),
        };
        let saved = save_networks(&levels, &shared, 1000);
        assert_eq!(saved.len(), 1);
        assert_eq!(
            (&saved[0].links, &saved[0].riding),
            (&vec![], &vec![(1, ride)])
        );
        assert_eq!(saved[0].ownership, ownership);
        let (back, shared) = load_networks(&saved, 2, 1000);
        assert_eq!(back[1].riding, levels[1].riding);
        assert!(back[1].links.is_empty());
        assert_eq!(shared.promises[&5].list, [("iron", 10, 900)]);
        assert_eq!(shared.owners[&5], ownership);
    }

    #[test]
    fn each_riding_link_ends_its_own_ride_only() {
        let from = [1, 2, 3];
        let ride = |id| Ride { from, id: Some(id) };
        let mut r = Riding::default();
        for id in [4, 5, 0, 0] {
            r.add(1, ride(id));
        }
        r.add(2, ride(4));
        // One set where they were taken from is another link.
        assert!(!r.stands(1, from));
        assert!(r.landed(1, ride(5)));
        assert!(!r.landed(1, ride(5)));
        assert!(r.landed(1, ride(0)));
        assert_eq!((r.count(1), r.count(2)), (2, 1));
        assert!(r.lost(1, ride(4)));
        assert!(!r.lost(1, ride(4)));
        assert_eq!(r.count(1), 2);
        assert!(!r.stands(1, [0; 3]) && !r.stands(2, from));
        assert!(r.stands(1, from));
        assert_eq!(r.iter().filter(|(_, net)| *net == 1).count(), 1);
        assert!(r.landed(1, ride(0)) && r.landed(2, ride(4)));
        assert_eq!(r, Riding::default());
    }

    #[test]
    fn links_saved_without_a_network_rejoin_the_one_that_names_them() {
        let (a, b) = (1, 2);
        let [lost, gone, kept, both, far] = [0, 1, 2, 3, 100].map(|x| [x, 64, 0]);
        let mut unloaded = HashMap::from([(a, vec![lost, gone, kept, both, far]), (b, vec![both])]);
        let at = |pos| match pos {
            p if p == lost || p == both || p == far => Some(None),
            p if p == kept => Some(Some(b)),
            _ => None,
        };
        let (back, dropped) = rejoin(&mut unloaded, |p| p[0] < 100, at);
        assert_eq!(back, [(lost, a)]);
        assert!(dropped);
        let kept_by_both = HashMap::from([(a, vec![far, both]), (b, vec![both])]);
        assert_eq!(unloaded, kept_by_both);
        assert_eq!(rejoin(&mut unloaded, |_| true, at), (vec![(far, a)], false));
        let kept_by_both = HashMap::from([(a, vec![both]), (b, vec![both])]);
        assert_eq!(unloaded, kept_by_both);
        // Once it has a network, no other names it.
        let tuned = |_| Some(Some(b));
        assert_eq!(rejoin(&mut unloaded, |_| true, tuned), (vec![], true));
        assert!(unloaded.is_empty());
    }
}
