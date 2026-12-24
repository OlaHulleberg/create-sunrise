//! Create's item stores in the host's transactions (`SnapshotJournal`): a handler writes to the
//! store at once, as Create's do; an aborted transaction puts back what it found, and clients
//! and saves hear of a change only when the outermost transaction commits. Until then a save
//! writes the store as it was last committed.

use crate::Block;
use crate::world::CreateWorld;

/// A store a host transaction writes through its handler, by the block it belongs to (a belt's
/// controller).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Store {
    /// `ItemHandlerBeltSegment`: the belt's inventory.
    Belt,
    /// `SawBlockEntity`'s `ProcessingInventory` (None: it holds nothing).
    Saw,
    /// `CrushingWheelControllerBlockEntity`'s `ProcessingInventory`.
    Crusher,
    /// `DeployerItemHandler`'s hand.
    Deployer,
    /// `DepotBehaviour`'s held stack's motion and `incoming` (its slots are the host's).
    Depot,
    /// A fluid tank's `SmartFluidTank`, by its controller, with its boiler's `gatheredSupply`.
    Tank,
    /// A basin's `inputTank` and `outputTank`.
    Basin,
    /// A spout's `SmartFluidTankBehaviour`.
    Spout,
    /// An item drain's `internalTank` and `heldItem`.
    Drain,
    /// A hose pulley's `internalTank`, drainer and filler.
    Hose,
    /// A brass tunnel's `stackToDistribute` and how far handing it out is (its slot is the host's).
    Tunnel,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Image {
    Belt {
        items: crate::belt::Inventory,
        segment: crate::belt::Segment,
        length: i32,
    },
    Saw(Option<crate::saw::Saw>),
    Crusher(crate::crusher::Crusher),
    Deployer(crate::deployer::Deployer),
    Depot(Option<crate::depot::Held>, Vec<crate::depot::Incoming>),
    Tank(crate::tank::Tank, Option<u32>),
    Basin(crate::basin::Tanks),
    Spout(Option<(crate::tank::Fluid, u32)>),
    Drain(
        Option<(crate::tank::Fluid, u32)>,
        Option<crate::drain::Held>,
    ),
    Hose(HoseImage),
    Tunnel(crate::tunnel::Brass),
}

/// A hose pulley as a transaction found it; two are the same when what is saved and drawn of
/// them is (its tank and how far down it is).
#[derive(Clone, Debug)]
pub(crate) struct HoseImage(Box<crate::hose::Hose>);

impl PartialEq for HoseImage {
    fn eq(&self, other: &HoseImage) -> bool {
        self.0.tank == other.0.tank && self.0.offset == other.0.offset
    }
}

/// A store as a host transaction found it before writing to it.
#[derive(Debug, Default)]
pub struct Snapshot {
    image: Option<Image>,
    committed: bool,
}

impl CreateWorld {
    fn tx_image(&self, dim: usize, store: Store, pos: [i32; 3]) -> Option<Image> {
        let d = &self.dims[dim];
        match store {
            Store::Belt => d.belts.get(&pos).map(|b| Image::Belt {
                items: b.items.clone(),
                segment: b.segment,
                length: b.chain.len() as i32,
            }),
            Store::Saw => (self.block_at(dim, pos) == Some(Block::MechanicalSaw))
                .then(|| Image::Saw(d.saws.get(&pos).cloned())),
            Store::Crusher => d.crushers.get(&pos).map(|c| Image::Crusher(c.0.clone())),
            Store::Deployer => d.deployers.get(&pos).cloned().map(Image::Deployer),
            Store::Depot => d
                .depots
                .get(&pos)
                .map(|h| Image::Depot(*h, d.depot_incoming.get(&pos).cloned().unwrap_or_default())),
            Store::Tank => {
                d.tanks.multis.get(&pos).map(|m| {
                    Image::Tank(m.tank, d.boilers.get(&pos).map(|b| b.data.gathered_supply))
                })
            }
            Store::Basin => (self.block_at(dim, pos) == Some(Block::Basin))
                .then(|| Image::Basin(d.basin_fluids.get(&pos).copied().unwrap_or_default())),
            Store::Spout => d.spouts.get(&pos).map(|s| Image::Spout(s.fluid)),
            Store::Drain => d
                .drains
                .get(&pos)
                .map(|s| Image::Drain(s.fluid, s.held.clone())),
            Store::Hose => d
                .plumbing
                .hoses
                .get(&pos)
                .map(|h| Image::Hose(HoseImage(Box::new(h.clone())))),
            Store::Tunnel => d.brass.get(&pos).cloned().map(Image::Tunnel),
        }
    }

    /// Before a host transaction's handler writes to `store` at `pos`: what to put back should
    /// this transaction abort. The first write since the outermost transaction opened also keeps
    /// the committed image, which saves write meanwhile.
    pub fn tx_snapshot(&mut self, dim: usize, store: Store, pos: [i32; 3]) -> Snapshot {
        let Some(image) = self.tx_image(dim, store, pos) else {
            return Snapshot::default();
        };
        let committed = match self.dims[dim].tx_committed.entry((store, pos)) {
            std::collections::hash_map::Entry::Occupied(_) => false,
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(image.clone());
                true
            }
        };
        Snapshot {
            image: Some(image),
            committed,
        }
    }

    /// The transaction `snapshot` was taken in aborted: the store is put back, and nothing is
    /// told to clients or saves, as nothing committed. A store removed meanwhile is not brought
    /// back; what its removal spills is what it held before the transaction.
    pub fn tx_revert(&mut self, dim: usize, store: Store, pos: [i32; 3], snapshot: Snapshot) {
        let d = &mut self.dims[dim];
        if snapshot.committed {
            d.tx_committed.remove(&(store, pos));
        }
        let Some(image) = snapshot.image else {
            return;
        };
        let saw_here = store == Store::Saw && self.block_at(dim, pos) == Some(Block::MechanicalSaw);
        let basin_here = self.block_at(dim, pos) == Some(Block::Basin);
        let d = &mut self.dims[dim];
        match image {
            Image::Belt {
                items,
                segment,
                length,
            } => match d.belts.get_mut(&pos) {
                Some(b) => b.items = items,
                None => {
                    let rpm = d
                        .belt_drops
                        .iter()
                        .find(|e| e.0 == pos)
                        .map_or(0.0, |e| e.4);
                    d.belt_drops.retain(|e| e.0 != pos);
                    d.belt_drops.extend(
                        items
                            .items
                            .into_iter()
                            .map(|item| (pos, segment, length, item, rpm)),
                    );
                }
            },
            Image::Saw(saw) if saw_here => match saw {
                Some(s) => {
                    d.saws.insert(pos, s);
                }
                None => {
                    d.saws.remove(&pos);
                }
            },
            Image::Saw(saw) => respill(
                &mut d.removed_inventories,
                pos,
                saw.map(|s| crate::processing::inventory_slots(s.slots, s.applied)),
            ),
            Image::Crusher(c) => match d.crushers.get_mut(&pos) {
                Some(live) => live.0 = c,
                None => respill(
                    &mut d.removed_inventories,
                    pos,
                    Some(crate::processing::inventory_slots(c.slots, c.applied)),
                ),
            },
            Image::Deployer(dp) => match d.deployers.get_mut(&pos) {
                Some(live) => *live = dp,
                None => {
                    if let Some(removed) = d.removed_deployers.get_mut(&pos) {
                        *removed = dp;
                    }
                }
            },
            Image::Tank(tank, supply) => {
                if let Some(m) = d.tanks.multis.get_mut(&pos) {
                    m.tank = tank;
                }
                if let (Some(b), Some(supply)) = (d.boilers.get_mut(&pos), supply) {
                    b.data.gathered_supply = supply;
                }
            }
            Image::Basin(t) => {
                if basin_here {
                    if t == crate::basin::Tanks::default() {
                        d.basin_fluids.remove(&pos);
                    } else {
                        d.basin_fluids.insert(pos, t);
                    }
                }
            }
            Image::Spout(t) => {
                if let Some(s) = d.spouts.get_mut(&pos) {
                    s.fluid = t;
                }
            }
            Image::Drain(t, held) => {
                if let Some(s) = d.drains.get_mut(&pos) {
                    s.fluid = t;
                    s.held = held;
                } else if d.drain_drops.iter().any(|(p, ..)| *p == pos) {
                    d.drain_drops.retain(|(p, ..)| *p != pos);
                    d.drain_drops.extend(held.map(|h| (pos, h.item, h.count)));
                }
            }
            Image::Hose(h) => {
                if let Some(live) = d.plumbing.hoses.get_mut(&pos) {
                    *live = *h.0;
                }
            }
            Image::Tunnel(b) => {
                if let Some(live) = d.brass.get_mut(&pos) {
                    *live = b;
                }
            }
            Image::Depot(held, incoming) => {
                if let Some(h) = d.depots.get_mut(&pos) {
                    *h = held;
                    if held.is_some_and(|h| h.sliding()) && !d.sliding.contains(&pos) {
                        d.sliding.push(pos);
                    }
                    if incoming.is_empty() {
                        d.depot_incoming.remove(&pos);
                    } else {
                        d.depot_incoming.insert(pos, incoming);
                    }
                } else if d.depot_drops.iter().any(|(p, ..)| *p == pos) {
                    d.depot_drops.retain(|(p, ..)| *p != pos);
                    d.depot_drops
                        .extend(incoming.into_iter().map(|i| (pos, i.item, i.count)));
                }
            }
        }
    }

    /// The outermost transaction committed its writes to `store` at `pos`, which held
    /// `original` before them: clients and saves are told of a change, as `setChanged` and
    /// `sendData` do. Whether it changed.
    pub fn tx_commit(
        &mut self,
        dim: usize,
        store: Store,
        pos: [i32; 3],
        original: Snapshot,
    ) -> bool {
        self.dims[dim].tx_committed.remove(&(store, pos));
        let Some(now) = self.tx_image(dim, store, pos) else {
            return false;
        };
        if original.image.as_ref() == Some(&now) {
            return false;
        }
        match store {
            Store::Belt => self.belt_mutated(dim, pos),
            Store::Saw | Store::Crusher | Store::Tunnel => self.mark_unsaved(dim, pos),
            Store::Deployer => {
                let d = &mut self.dims[dim];
                d.deployer_changes.push(pos);
                self.mark_unsaved(dim, pos);
            }
            Store::Depot => self.dims[dim].depot_changes.push(pos),
            Store::Tank => {
                if let (Some(Image::Tank(was, _)), Image::Tank(tank, _)) = (&original.image, &now)
                    && was != tank
                {
                    self.store_told(dim, Store::Tank, pos);
                }
            }
            Store::Basin | Store::Spout | Store::Drain | Store::Hose => {
                self.store_told(dim, store, pos)
            }
        }
        true
    }

    pub(crate) fn tx_committed(&self, dim: usize, store: Store, pos: [i32; 3]) -> Option<&Image> {
        self.dims[dim].tx_committed.get(&(store, pos))
    }

    /// The basin tanks at `pos` as a save writes them: as last committed.
    pub fn committed_basin(&self, dim: usize, pos: [i32; 3]) -> Option<crate::basin::Tanks> {
        match self.tx_committed(dim, Store::Basin, pos) {
            Some(Image::Basin(t)) => Some(*t),
            _ => self.dims[dim].basin_fluids.get(&pos).copied(),
        }
        .filter(|t| *t != crate::basin::Tanks::default())
    }

    /// The fluid in the spout (`Store::Spout`), item drain (`Store::Drain`) or hose pulley
    /// (`Store::Hose`) at `pos` as a save writes it: as last committed; `live` when no
    /// transaction holds it.
    pub fn committed_fluid(
        &self,
        dim: usize,
        store: Store,
        pos: [i32; 3],
        live: Option<(crate::tank::Fluid, u32)>,
    ) -> Option<(crate::tank::Fluid, u32)> {
        match self.tx_committed(dim, store, pos) {
            Some(Image::Spout(t) | Image::Drain(t, _)) => *t,
            Some(Image::Hose(h)) => h.0.tank.fluid.map(|f| (f, h.0.tank.amount)),
            _ => live,
        }
    }

    /// The stack in the item drain at `pos` as a save writes it: as last committed; `live` when no
    /// transaction holds it.
    pub fn committed_drained<'a>(
        &'a self,
        dim: usize,
        pos: [i32; 3],
        live: Option<&'a crate::drain::Held>,
    ) -> Option<&'a crate::drain::Held> {
        match self.tx_committed(dim, Store::Drain, pos) {
            Some(Image::Drain(_, held)) => held.as_ref(),
            _ => live,
        }
    }

    /// The saw at `pos` as a save writes it: as last committed.
    pub fn committed_saw(&self, dim: usize, pos: [i32; 3]) -> Option<&crate::saw::Saw> {
        match self.tx_committed(dim, Store::Saw, pos) {
            Some(Image::Saw(s)) => s.as_ref(),
            _ => self.dims[dim].saws.get(&pos),
        }
    }

    /// A handler's write to the saw at `pos` in a host transaction: told to no one until the
    /// commit.
    pub fn tx_set_saw(&mut self, dim: usize, pos: [i32; 3], saw: crate::saw::Saw) {
        self.dims[dim].saws.insert(pos, saw);
    }

    /// A handler's write to the crushing wheel controller at `pos` in a host transaction.
    pub fn tx_crusher_mut(
        &mut self,
        dim: usize,
        pos: [i32; 3],
    ) -> Option<&mut crate::crusher::Crusher> {
        self.dims[dim].crushers.get_mut(&pos).map(|c| &mut c.0)
    }

    /// A handler's write to the deployer's hand at `pos` in a host transaction.
    pub fn tx_set_deployer(&mut self, dim: usize, pos: [i32; 3], d: crate::deployer::Deployer) {
        if let Some(live) = self.dims[dim].deployers.get_mut(&pos) {
            *live = d;
        }
    }

    /// `depot_put` in a host transaction: the held stack's motion, sliding from now on.
    pub fn tx_depot_put(&mut self, dim: usize, pos: [i32; 3], held: Option<crate::depot::Held>) {
        let d = &mut self.dims[dim];
        if let Some(h) = d.depots.get_mut(&pos) {
            *h = held;
            if held.is_some_and(|h| h.sliding()) && !d.sliding.contains(&pos) {
                d.sliding.push(pos);
            }
        }
    }

    /// `incoming.add` in a host transaction.
    pub fn tx_depot_add_incoming(&mut self, dim: usize, pos: [i32; 3], i: crate::depot::Incoming) {
        let d = &mut self.dims[dim];
        if d.depots.contains_key(&pos) {
            d.depot_incoming.entry(pos).or_default().push(i);
        }
    }
}

/// The pending spill of a store removed at `pos`, if not spilled yet, set to `slots`.
fn respill(
    removed: &mut std::collections::HashMap<[i32; 3], Vec<Option<crate::processing::Stack>>>,
    pos: [i32; 3],
    slots: Option<Vec<Option<crate::processing::Stack>>>,
) {
    if !removed.contains_key(&pos) {
        return;
    }
    match slots {
        Some(s) => {
            removed.insert(pos, s);
        }
        None => {
            removed.remove(&pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deployer::Stack;
    use crate::depot::{Held, Incoming};
    use crate::world::StateTable;

    const SAW: [i32; 3] = [0, 8, 0];
    const CRUSHER: [i32; 3] = [2, 8, 0];
    const DEPLOYER: [i32; 3] = [4, 8, 0];
    const DEPOT: [i32; 3] = [6, 8, 0];
    const STORES: [(Store, [i32; 3]); 4] = [
        (Store::Saw, SAW),
        (Store::Crusher, CRUSHER),
        (Store::Deployer, DEPLOYER),
        (Store::Depot, DEPOT),
    ];

    fn snapshots(w: &mut CreateWorld) -> Vec<Snapshot> {
        STORES.map(|(s, p)| w.tx_snapshot(0, s, p)).into()
    }

    /// A saw facing up, a crushing wheel controller, a deployer and a depot, each holding
    /// nothing, with nothing told yet.
    fn world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:mechanical_saw",
                vec![
                    ("axis_along_first", "false"),
                    ("facing", "up"),
                    ("flipped", "false"),
                ],
            ),
            (
                "create:crushing_wheel_controller",
                vec![("facing", "down"), ("valid", "true")],
            ),
            (
                "create:deployer",
                vec![("axis_along_first", "false"), ("facing", "down")],
            ),
            ("create:depot", vec![]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        for (state, (_, pos)) in (10..).zip(STORES) {
            w.block_changed(0, pos, 0, state);
        }
        told(&mut w);
        w
    }

    /// What clients and saves were told since last asked: (deployers, depots, columns).
    fn told(w: &mut CreateWorld) -> (usize, usize, usize) {
        let d = &mut w.dims[0];
        (
            std::mem::take(&mut d.deployer_changes).len(),
            std::mem::take(&mut d.depot_changes).len(),
            w.take_unsaved(0).len(),
        )
    }

    fn iron(count: u8) -> Stack {
        Stack {
            item: "minecraft:iron_ingot".into(),
            count,
            ..Stack::default()
        }
    }

    fn put_saw(w: &mut CreateWorld, item: &str) {
        let mut s = w.dims[0].saws.get(&SAW).cloned().unwrap_or_default();
        assert_eq!(
            s.insert(0, crate::processing::Stack::new(item, 1), &[], true),
            1
        );
        w.tx_set_saw(0, SAW, s);
    }

    fn put_crusher(w: &mut CreateWorld, count: u8) -> u8 {
        let c = w.tx_crusher_mut(0, CRUSHER).unwrap();
        crate::crusher::insert(c, 0, "minecraft:cobblestone", count, 64, Some(250))
    }

    fn hand(w: &CreateWorld) -> Option<(String, u8)> {
        w.dims[0].deployers[&DEPLOYER].held.clone()
    }

    fn put_hand(w: &mut CreateWorld, count: u8) -> u8 {
        let mut d = w.dims[0].deployers[&DEPLOYER].clone();
        let n = d.insert_held(&iron(count), 64, true, false);
        w.tx_set_deployer(0, DEPLOYER, d);
        n
    }

    fn take_hand(w: &mut CreateWorld, count: u8) -> u8 {
        let mut d = w.dims[0].deployers[&DEPLOYER].clone();
        let n = d.extract_held(count, false, false).map_or(0, |s| s.count);
        w.tx_set_deployer(0, DEPLOYER, d);
        n
    }

    fn arriving() -> Held {
        Held {
            position: 0.0,
            ..Held::new(37, false)
        }
    }

    fn incoming(count: u8) -> Incoming {
        Incoming {
            item: "minecraft:iron_ingot".into(),
            count,
            motion: arriving(),
        }
    }

    fn depot(w: &CreateWorld) -> (Option<Held>, Vec<Incoming>) {
        (
            w.dims[0].depots[&DEPOT],
            w.depot_incoming(0, DEPOT).to_vec(),
        )
    }

    #[test]
    fn an_aborted_write_to_each_store_is_put_back_and_told_to_no_one() {
        let mut w = world();
        w.set_deployer(0, DEPLOYER, {
            let mut d = w.dims[0].deployers[&DEPLOYER].clone();
            d.insert_held(&iron(5), 64, true, false);
            d
        });
        w.depot_put(0, DEPOT, Some(Held::new(180, false)));
        told(&mut w);
        let crusher = w.dims[0].crushers[&CRUSHER].0.clone();
        let depot_before = depot(&w);

        let snaps = snapshots(&mut w);
        put_saw(&mut w, "minecraft:oak_log");
        assert_eq!(put_crusher(&mut w, 8), 8);
        assert_eq!(take_hand(&mut w, 5), 5);
        w.tx_depot_add_incoming(0, DEPOT, incoming(4));
        w.tx_depot_put(0, DEPOT, Some(arriving()));
        assert_eq!(told(&mut w), (0, 0, 0));

        for ((store, pos), snap) in STORES.into_iter().zip(snaps) {
            w.tx_revert(0, store, pos, snap);
        }
        assert!(!w.dims[0].saws.contains_key(&SAW));
        assert_eq!(w.dims[0].crushers[&CRUSHER].0, crusher);
        assert_eq!(hand(&w), Some(("minecraft:iron_ingot".into(), 5)));
        assert_eq!(depot(&w), depot_before);
        assert_eq!(told(&mut w), (0, 0, 0));
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn a_committed_write_is_told_once_and_an_unchanged_one_not_at_all() {
        let mut w = world();
        let saw = w.tx_snapshot(0, Store::Saw, SAW);
        put_saw(&mut w, "minecraft:oak_log");
        assert!(w.tx_commit(0, Store::Saw, SAW, saw));
        assert_eq!(told(&mut w), (0, 0, 1));

        let hand_tx = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        assert_eq!(put_hand(&mut w, 3), 3);
        assert!(w.tx_commit(0, Store::Deployer, DEPLOYER, hand_tx));
        assert_eq!(told(&mut w), (1, 0, 1));

        let depot_tx = w.tx_snapshot(0, Store::Depot, DEPOT);
        w.tx_depot_put(0, DEPOT, Some(arriving()));
        assert!(w.tx_commit(0, Store::Depot, DEPOT, depot_tx));
        assert_eq!(told(&mut w), (0, 1, 0));
        assert!(w.dims[0].sliding.contains(&DEPOT));

        let crusher_tx = w.tx_snapshot(0, Store::Crusher, CRUSHER);
        assert!(!w.tx_commit(0, Store::Crusher, CRUSHER, crusher_tx));
        assert_eq!(told(&mut w), (0, 0, 0));
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn an_aborted_nested_write_keeps_the_outer_one_and_the_committed_image() {
        let mut w = world();
        let outer = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        put_hand(&mut w, 4);
        let inner = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        put_hand(&mut w, 6);
        assert_eq!(hand(&w), Some(("minecraft:iron_ingot".into(), 10)));
        w.tx_revert(0, Store::Deployer, DEPLOYER, inner);
        assert_eq!(hand(&w), Some(("minecraft:iron_ingot".into(), 4)));
        assert_eq!(w.column_deployers(0, 0, 0)[0].1.held, None);
        assert!(w.tx_commit(0, Store::Deployer, DEPLOYER, outer));
        assert_eq!(
            w.column_deployers(0, 0, 0)[0].1.held,
            Some(("minecraft:iron_ingot".into(), 4))
        );

        let outer = w.tx_snapshot(0, Store::Depot, DEPOT);
        w.tx_depot_put(0, DEPOT, Some(Held::new(90, false)));
        let inner = w.tx_snapshot(0, Store::Depot, DEPOT);
        w.tx_depot_add_incoming(0, DEPOT, incoming(2));
        w.tx_revert(0, Store::Depot, DEPOT, inner);
        assert_eq!(depot(&w), (Some(Held::new(90, false)), Vec::new()));
        w.tx_revert(0, Store::Depot, DEPOT, outer);
        assert_eq!(depot(&w), (None, Vec::new()));
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn extract_then_insert_in_one_root_moves_the_count_and_tells_nothing() {
        let mut w = world();
        let setup = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        put_hand(&mut w, 7);
        w.tx_commit(0, Store::Deployer, DEPLOYER, setup);
        told(&mut w);
        let before = w.dims[0].deployers[&DEPLOYER].clone();

        let root = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        assert_eq!(take_hand(&mut w, 7), 7);
        assert_eq!(hand(&w), None);
        assert_eq!(put_hand(&mut w, 7), 7);
        assert!(!w.tx_commit(0, Store::Deployer, DEPLOYER, root));
        assert_eq!(w.dims[0].deployers[&DEPLOYER], before);
        assert_eq!(told(&mut w), (0, 0, 0));
    }

    #[test]
    fn a_save_inside_a_transaction_writes_what_was_committed() {
        let mut w = world();
        let txs = snapshots(&mut w);
        put_saw(&mut w, "minecraft:oak_log");
        put_crusher(&mut w, 8);
        put_hand(&mut w, 3);
        w.tx_depot_put(0, DEPOT, Some(arriving()));
        w.tx_depot_add_incoming(0, DEPOT, incoming(2));

        assert!(w.committed_saw(0, SAW).is_none());
        assert!(w.column_crushers(0, 0, 0).is_empty());
        assert_eq!(w.column_deployers(0, 0, 0)[0].1.held, None);
        let saved = w.saved_depot(0, DEPOT).unwrap();
        assert_eq!((saved.held, saved.incoming), (None, Vec::new()));

        for ((store, pos), tx) in STORES.into_iter().zip(txs) {
            assert!(w.tx_commit(0, store, pos, tx));
        }
        assert_eq!(
            w.committed_saw(0, SAW).unwrap().slots[0].item,
            "minecraft:oak_log"
        );
        assert_eq!(w.column_crushers(0, 0, 0)[0].1.slots[0].1, 8);
        assert_eq!(w.column_deployers(0, 0, 0)[0].1.held.as_ref().unwrap().1, 3);
        let saved = w.saved_depot(0, DEPOT).unwrap();
        assert_eq!(
            (saved.held, saved.incoming),
            (Some(arriving()), vec![incoming(2)])
        );
    }

    #[test]
    fn a_store_removed_inside_an_aborted_transaction_spills_only_what_it_held_before() {
        let mut w = world();
        let setup = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        put_hand(&mut w, 2);
        w.tx_commit(0, Store::Deployer, DEPLOYER, setup);
        w.depot_put(0, DEPOT, Some(Held::new(180, false)));
        w.depot_add_incoming(0, DEPOT, incoming(1));

        let txs = snapshots(&mut w);
        put_saw(&mut w, "minecraft:oak_log");
        put_crusher(&mut w, 8);
        put_hand(&mut w, 5);
        w.tx_depot_add_incoming(0, DEPOT, incoming(6));
        for (state, (_, pos)) in (10..).zip(STORES) {
            w.block_changed(0, pos, state, 0);
        }
        assert_eq!(
            w.dims[0].removed_deployers[&DEPLOYER]
                .held
                .as_ref()
                .unwrap()
                .1,
            7
        );

        for ((store, pos), tx) in STORES.into_iter().zip(txs) {
            w.tx_revert(0, store, pos, tx);
        }
        let d = &w.dims[0];
        assert!(!d.saws.contains_key(&SAW) && !d.crushers.contains_key(&CRUSHER));
        assert!(!d.deployers.contains_key(&DEPLOYER) && !d.depots.contains_key(&DEPOT));
        assert!(
            !d.removed_inventories.contains_key(&SAW),
            "the saw held nothing before"
        );
        assert!(d.removed_inventories[&CRUSHER].iter().all(Option::is_none));
        assert_eq!(d.removed_deployers[&DEPLOYER].held.as_ref().unwrap().1, 2);
        assert_eq!(
            d.depot_drops,
            [(DEPOT, "minecraft:iron_ingot".to_owned(), 1)]
        );
        assert!(d.tx_committed.is_empty());
    }

    #[test]
    fn a_store_removed_before_its_commit_is_told_nothing() {
        let mut w = world();
        let tx = w.tx_snapshot(0, Store::Deployer, DEPLOYER);
        put_hand(&mut w, 5);
        w.block_changed(0, DEPLOYER, 12, 0);
        told(&mut w);
        assert!(!w.tx_commit(0, Store::Deployer, DEPLOYER, tx));
        assert_eq!(told(&mut w), (0, 0, 0));
        assert!(w.dims[0].tx_committed.is_empty());
    }

    /// One fluid tank block at `TANK` holding 3000 of water, nothing told.
    fn tank_world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:fluid_tank", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.block_changed(0, TANK, 0, 10);
        w.fill_tank(0, TANK, crate::tank::Fluid::Water, 3000);
        w.dims[0].tank_changes.clear();
        w.take_unsaved(0);
        w
    }

    const TANK: [i32; 3] = [0, 20, 0];

    fn tank_of(w: &CreateWorld) -> crate::tank::Tank {
        w.dims[0].tanks.get(TANK).unwrap().1.tank
    }

    fn saved_tank(w: &CreateWorld) -> crate::tank::Tank {
        let saved = w.column_tanks(0, 0, 0);
        saved[0].1.multi.unwrap().tank
    }

    #[test]
    fn an_aborted_tank_fill_and_drain_put_the_tank_back_and_tell_no_one() {
        let mut w = tank_world();
        let before = tank_of(&w);
        let outer = w.tx_snapshot(0, Store::Tank, TANK);
        assert_eq!(
            w.drain_fluids(0, TANK, None, 1000, true),
            Some(Some((crate::tank::Fluid::Water, 1000)))
        );
        // A nested write commits into the outer frame, which keeps its older snapshot.
        let inner = w.tx_snapshot(0, Store::Tank, TANK);
        assert_eq!(
            w.fill_fluids(0, TANK, crate::tank::Fluid::Lava, 500, true)
                .unwrap_or(0),
            0
        );
        assert_eq!(
            w.drain_fluids(0, TANK, None, 5000, true),
            Some(Some((crate::tank::Fluid::Water, 2000)))
        );
        drop(inner);
        assert_eq!(tank_of(&w).amount, 0);
        // A save meanwhile writes the tank as last committed.
        assert_eq!(saved_tank(&w), before);
        w.tx_revert(0, Store::Tank, TANK, outer);
        assert_eq!(tank_of(&w), before);
        assert!(w.dims[0].tank_changes.is_empty());
        assert!(w.take_unsaved(0).is_empty());
        assert!(w.dims[0].tx_committed.is_empty());
    }

    #[test]
    fn a_committed_tank_fill_is_told_once_at_the_commit() {
        let mut w = tank_world();
        let snapshot = w.tx_snapshot(0, Store::Tank, TANK);
        assert_eq!(
            w.fill_fluids(0, TANK, crate::tank::Fluid::Water, 500, true)
                .unwrap_or(0),
            500
        );
        assert_eq!(
            w.fill_fluids(0, TANK, crate::tank::Fluid::Water, 500, true)
                .unwrap_or(0),
            500
        );
        assert!(w.dims[0].tank_changes.is_empty());
        assert!(w.tx_commit(0, Store::Tank, TANK, snapshot));
        assert_eq!(tank_of(&w).amount, 4000);
        assert_eq!(saved_tank(&w).amount, 4000);
        assert_eq!(w.dims[0].tank_changes, [TANK]);
        assert_eq!(w.take_unsaved(0).len(), 1);

        // A write that changed nothing in the end tells nothing.
        w.dims[0].tank_changes.clear();
        let snapshot = w.tx_snapshot(0, Store::Tank, TANK);
        w.drain_fluids(0, TANK, None, 1000, true);
        w.fill_fluids(0, TANK, crate::tank::Fluid::Water, 1000, true);
        assert!(!w.tx_commit(0, Store::Tank, TANK, snapshot));
        assert!(w.dims[0].tank_changes.is_empty());
    }

    #[test]
    fn an_aborted_boiler_fill_takes_back_its_supply_and_a_boiler_gives_nothing() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "create:fluid_tank",
                vec![("bottom", "true"), ("top", "true")],
            ),
            (
                "create:steam_engine",
                vec![
                    ("face", "wall"),
                    ("facing", "south"),
                    ("waterlogged", "false"),
                ],
            ),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let (tank, engine) = ([0, 0, 0], [0, 0, 1]);
        w.block_changed(0, tank, 0, 10);
        w.block_changed(0, engine, 0, 11);
        w.evaluate_boilers(0);
        assert!(w.is_boiler(0, tank));
        let supply = |w: &CreateWorld| w.dims[0].boilers[&tank].data.gathered_supply;
        let before = supply(&w);
        let snapshot = w.tx_snapshot(0, Store::Tank, tank);
        assert_eq!(
            w.fill_fluids(0, tank, crate::tank::Fluid::Water, 300, true)
                .unwrap_or(0),
            300
        );
        assert_eq!(w.drain_fluids(0, tank, None, 300, true), Some(None));
        assert_ne!(supply(&w), before);
        w.tx_revert(0, Store::Tank, tank, snapshot);
        assert_eq!(supply(&w), before);
    }

    #[test]
    fn a_hose_pulley_s_tank_goes_back_on_an_abort_and_a_save_meanwhile_writes_it_as_committed() {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:fluid_tank", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        let hose = [5, 70, 5];
        let water = crate::tank::Fluid::Water;
        let mut h = crate::hose::Hose::default();
        h.tank.fill_amount(water, 500, crate::hose::CAPACITY);
        w.dims[0].plumbing.hoses.insert(hose, h);
        let live = |w: &CreateWorld| w.dims[0].plumbing.hoses[&hose].tank.amount;
        let snapshot = w.tx_snapshot(0, Store::Hose, hose);
        w.dims[0]
            .plumbing
            .hoses
            .get_mut(&hose)
            .unwrap()
            .tank
            .drain_amount(200);
        assert_eq!(live(&w), 300);
        assert_eq!(
            w.committed_fluid(0, Store::Hose, hose, Some((water, 300))),
            Some((water, 500))
        );
        w.tx_revert(0, Store::Hose, hose, snapshot);
        assert_eq!(live(&w), 500);
        assert!(w.take_unsaved(0).is_empty());

        let snapshot = w.tx_snapshot(0, Store::Hose, hose);
        w.dims[0]
            .plumbing
            .hoses
            .get_mut(&hose)
            .unwrap()
            .tank
            .drain_amount(200);
        assert!(w.tx_commit(0, Store::Hose, hose, snapshot));
        assert_eq!(live(&w), 300);
        assert_eq!(w.take_unsaved(0).len(), 1);
    }
}
