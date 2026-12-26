//! Create's redstone link (`RedstoneLinkBlock`, `RedstoneLinkBlockEntity`, `LinkBehaviour`,
//! `RedstoneLinkNetworkHandler`, `RedstoneLinkFrequencySlot`): links whose two frequency items
//! match form a network; a receiver gives the strongest signal its network's transmitters within
//! 256 blocks take in. Networks are looked at only when a link joins, leaves, retunes or its input
//! changes.

use crate::config::Server;
use crate::kinetics::Dir;
use crate::pos::closer_than;
use std::collections::HashMap;

/// A network's key (`Couple<Frequency>`): the first and last slot's frequency, "" for none. A
/// frequency is the item's id, followed by its colour when it is dyed (the glue's
/// `frequency_key`), as Create's `Frequency.equals` compares the item and `DYED_COLOR`.
pub type Key = (String, String);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub key: Key,
    pub receiver: bool,
    /// `transmittedSignal` (a transmitter's input), `receivedSignal` (a receiver's network).
    pub transmit: i32,
    pub received: i32,
}

/// Every loaded link of a level, and its networks.
#[derive(Clone, Debug)]
pub struct Links {
    /// `linkRange`
    pub range: i32,
    pub links: HashMap<[i32; 3], Link>,
    nets: HashMap<Key, Vec<[i32; 3]>>,
    /// Transmitters with no block (`IRedstoneLinkable`s: a held linked controller's
    /// `ManualFrequencyEntry`), by id: where, their network and strength.
    virtuals: HashMap<u64, ([i32; 3], Key, i32)>,
}

impl Default for Links {
    fn default() -> Links {
        Links {
            range: Server::default().link_range,
            links: HashMap::new(),
            nets: HashMap::new(),
            virtuals: HashMap::new(),
        }
    }
}

impl Links {
    /// `addToNetwork` (`LinkBehaviour.initialize`): the receivers whose signal changed.
    pub fn add(&mut self, pos: [i32; 3], link: Link) -> Vec<[i32; 3]> {
        let key = link.key.clone();
        if let Some(old) = self.links.insert(pos, link) {
            self.leave(pos, &old.key);
        }
        let net = self.nets.entry(key.clone()).or_default();
        if !net.contains(&pos) {
            net.push(pos);
        }
        self.update(pos, &key)
    }

    /// `removeFromNetwork` (`LinkBehaviour.unload`, the block gone): the receivers whose signal
    /// changed.
    pub fn remove(&mut self, pos: [i32; 3]) -> Vec<[i32; 3]> {
        let Some(old) = self.links.remove(&pos) else {
            return Vec::new();
        };
        if self.leave(pos, &old.key) {
            return Vec::new();
        }
        self.update(pos, &old.key)
    }

    /// Takes `pos` out of its network's list; true when the network is gone.
    fn leave(&mut self, pos: [i32; 3], key: &Key) -> bool {
        let Some(net) = self.nets.get_mut(key) else {
            return true;
        };
        net.retain(|p| *p != pos);
        if net.is_empty() {
            self.nets.remove(key);
            return true;
        }
        false
    }

    /// `RedstoneLinkBlockEntity.transmit` and `notifySignalChange`.
    pub fn transmit(&mut self, pos: [i32; 3], strength: i32) -> Vec<[i32; 3]> {
        let Some(l) = self.links.get_mut(&pos) else {
            return Vec::new();
        };
        l.transmit = strength;
        let key = l.key.clone();
        self.update(pos, &key)
    }

    /// `LinkBehaviour.setFrequency`: `item` ("" for an empty hand) in the first or last slot; the
    /// link leaves its network and joins the new one when it changed.
    pub fn set_frequency(&mut self, pos: [i32; 3], first: bool, item: &str) -> Vec<[i32; 3]> {
        let Some(l) = self.links.get(&pos).cloned() else {
            return Vec::new();
        };
        let mut key = l.key.clone();
        let slot = if first { &mut key.0 } else { &mut key.1 };
        if slot == item {
            return Vec::new();
        }
        *slot = item.to_owned();
        let mut changed = self.remove(pos);
        changed.extend(self.add(pos, Link { key, ..l }));
        changed.sort();
        changed.dedup();
        changed
    }

    /// The block's `receiver` changed (`RedstoneLinkBlockEntity.tick`): the old behaviour leaves
    /// the network, the new one, with the same frequencies, joins it.
    pub fn set_receiver(&mut self, pos: [i32; 3], receiver: bool) -> Vec<[i32; 3]> {
        let Some(l) = self.links.get(&pos).cloned() else {
            return Vec::new();
        };
        if l.receiver == receiver {
            return Vec::new();
        }
        let mut changed = self.remove(pos);
        changed.extend(self.add(
            pos,
            Link {
                receiver,
                transmit: if receiver { 0 } else { l.transmit },
                received: if receiver { l.received } else { 0 },
                ..l
            },
        ));
        changed.sort();
        changed.dedup();
        changed
    }

    /// `addToNetwork` of a transmitter with no block at `pos`, sending 15: the receivers whose
    /// signal changed.
    pub fn add_virtual(&mut self, id: u64, pos: [i32; 3], key: Key) -> Vec<[i32; 3]> {
        self.add_virtual_with_strength(id, pos, key, 15)
    }

    /// `addToNetwork` of a transmitter with no block at `pos` and explicit `strength` (`0..=15`):
    /// the receivers whose signal changed.
    pub fn add_virtual_with_strength(
        &mut self,
        id: u64,
        pos: [i32; 3],
        key: Key,
        strength: i32,
    ) -> Vec<[i32; 3]> {
        self.virtuals
            .insert(id, (pos, key.clone(), strength.clamp(0, 15)));
        self.update(pos, &key)
    }

    /// Whether virtual transmitter `id` is currently registered.
    pub fn has_virtual(&self, id: u64) -> bool {
        self.virtuals.contains_key(&id)
    }

    /// Whether a receiver is in the network of `key` (`getNetworkOf` with a `LinkBehaviour`
    /// that `isListening`).
    pub fn listened(&self, key: &Key) -> bool {
        self.nets.get(key).is_some_and(|n| {
            n.iter()
                .any(|p| self.links.get(p).is_some_and(|l| l.receiver))
        })
    }

    /// Moves a transmitter with no block (`updatePosition`: its network is not looked at).
    pub fn move_virtual(&mut self, id: u64, pos: [i32; 3]) {
        if let Some(v) = self.virtuals.get_mut(&id) {
            v.0 = pos;
        }
    }

    /// What a transmitter with no block sends (`getTransmittedStrength`), read at the network's
    /// next look.
    pub fn set_virtual_strength(&mut self, id: u64, strength: i32) {
        if let Some(v) = self.virtuals.get_mut(&id) {
            v.2 = strength;
        }
    }

    /// Updates a virtual transmitter's `pos` and `strength` (`0..=15`) and updates receivers in
    /// range of either position (`None` if `id` is unknown).
    pub fn update_virtual(
        &mut self,
        id: u64,
        pos: [i32; 3],
        strength: i32,
    ) -> Option<Vec<[i32; 3]>> {
        let (old_pos, key, old_strength) = self.virtuals.get_mut(&id)?;
        let prev_pos = *old_pos;
        let prev_strength = *old_strength;
        let key = key.clone();
        let strength = strength.clamp(0, 15);
        *old_pos = pos;
        *old_strength = strength;
        if prev_pos == pos && prev_strength == strength {
            return Some(Vec::new());
        }
        let mut changed = if prev_pos != pos {
            self.update(prev_pos, &key)
        } else {
            Vec::new()
        };
        changed.extend(self.update(pos, &key));
        changed.sort();
        changed.dedup();
        Some(changed)
    }

    /// `removeFromNetwork` of a transmitter with no block: the receivers whose signal changed.
    pub fn remove_virtual(&mut self, id: u64) -> Vec<[i32; 3]> {
        match self.virtuals.remove(&id) {
            Some((pos, key, _)) => self.update(pos, &key),
            None => Vec::new(),
        }
    }

    /// `updateNetworkOf(actor)`: the strongest transmitter within range of the actor, given to
    /// the actor (if it listens) and every receiver within its range. The receivers whose signal
    /// changed.
    fn update(&mut self, actor: [i32; 3], key: &Key) -> Vec<[i32; 3]> {
        let Some(net) = self.nets.get(key) else {
            return Vec::new();
        };
        let mut power = 0;
        for p in net {
            if !closer_than(actor, *p, self.range) {
                continue;
            }
            if power < 15
                && let Some(l) = self.links.get(p)
                && !l.receiver
            {
                power = power.max(l.transmit);
            }
        }
        for (p, k, strength) in self.virtuals.values() {
            if power < 15 && k == key && closer_than(actor, *p, self.range) {
                power = power.max(*strength);
            }
        }
        let mut changed = Vec::new();
        for p in net {
            if !closer_than(actor, *p, self.range) {
                continue;
            }
            if let Some(l) = self.links.get_mut(p)
                && l.receiver
                && l.received != power
            {
                l.received = power;
                changed.push(*p);
            }
        }
        changed
    }

    /// `hasAnyLoadedPower`: some transmitter of the network transmits, wherever it is.
    pub fn any_power(&self, key: &Key) -> bool {
        let placed = self.nets.get(key).is_some_and(|net| {
            net.iter().any(|p| {
                self.links
                    .get(p)
                    .is_some_and(|l| !l.receiver && l.transmit > 0)
            })
        });
        placed
            || self
                .virtuals
                .values()
                .any(|(_, k, strength)| k == key && *strength > 0)
    }

    /// A receiver's signal (`getReceivedSignal`), 0 for anything else.
    pub fn received(&self, pos: [i32; 3]) -> i32 {
        self.links
            .get(&pos)
            .filter(|l| l.receiver)
            .map_or(0, |l| l.received)
    }
}

/// `RedstoneLinkBlock.getSignal` / `getDirectSignal` of a receiver facing `facing` holding
/// `received`; `side` is vanilla's direction (from the reader toward the link).
pub fn signal(receiver: bool, facing: Dir, received: i32, side: Dir, direct: bool) -> i32 {
    if !receiver || direct && side != facing {
        return 0;
    }
    received
}

/// `RedstoneLinkFrequencySlot.getLocalOffset`: where a slot sits in the block, in block units.
pub fn slot_offset(facing: Dir, first: bool) -> [f64; 3] {
    let v = |x: f64, y: f64, z: f64| [x / 16.0, y / 16.0, z / 16.0];
    if !matches!(facing, Dir::Up | Dir::Down) {
        let mut l = v(8.0, 5.5, 3.01);
        if first {
            l[1] += 5.0 / 16.0;
        }
        // `rotateHorizontally`: about the block's centre by `horizontalAngle(facing)` (`toYRot`,
        // negated on the x axis: south 0, west -90, north 180, east -270), `VecHelper.rotate`
        // about Y.
        let angle: f64 = match facing {
            Dir::South => 0.0,
            Dir::West => -90.0,
            Dir::North => 180.0,
            _ => -270.0,
        };
        let (s, c) = angle.to_radians().sin_cos();
        let (x, z) = (l[0] - 0.5, l[2] - 0.5);
        return [x * c + z * s + 0.5, l[1], z * c - x * s + 0.5];
    }
    let mut l = v(8.0, 3.01, 5.5);
    if first {
        l[2] += 5.0 / 16.0;
    }
    if facing == Dir::Down {
        // About X by 180 through the centre.
        l = [l[0], 1.0 - l[1], 1.0 - l[2]];
    }
    l
}

/// `ValueBoxTransform.Dual.testHit`: within `scale / 3.5` of each slot (`second` tested first).
pub fn hit_slot_at(
    first: Option<([f64; 3], f32)>,
    second: Option<([f64; 3], f32)>,
    local: [f64; 3],
) -> Option<bool> {
    // LinkHandler tests the second slot first.
    [(false, second), (true, first)]
        .into_iter()
        .find_map(|(is_first, slot)| {
            let (o, scale) = slot?;
            let d = (0..3)
                .map(|i| (local[i] - o[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            (d < f64::from(scale) / 3.5).then_some(is_first)
        })
}

/// `ValueBoxTransform.Dual.testHit`: within `scale / 3.5` (scale .4975) of the slot.
pub fn hit_slot(facing: Dir, local: [f64; 3]) -> Option<bool> {
    hit_slot_at(
        Some((slot_offset(facing, true), 0.4975)),
        Some((slot_offset(facing, false), 0.4975)),
        local,
    )
}

/// `LinkHandler.onBlockActivated`'s slots for a fake player whose look ends at `local` in the
/// block, on `face` of what it met: one it hits, and `fakePlayerChoice`, the first slot when the
/// second is nearer (as Create has it), else the second.
pub fn fake_slots_at(
    first: Option<([f64; 3], f32)>,
    second: Option<([f64; 3], f32)>,
    local: [f64; 3],
    face: Dir,
) -> Vec<bool> {
    let n = face.offset();
    let at: [f64; 3] = std::array::from_fn(|i| local[i] + f64::from(n[i]) * 0.25);
    let dist_sq = |o: [f64; 3]| -> f64 { (0..3).map(|i| (at[i] - o[i]).powi(2)).sum() };
    let choice = match (first, second) {
        (Some((a, _)), Some((b, _))) => Some(dist_sq(a) > dist_sq(b)),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
    };
    let hit = hit_slot_at(first, second, local);
    [false, true]
        .into_iter()
        .filter(|&is_first| {
            let exists = if is_first { first } else { second }.is_some();
            exists && (hit == Some(is_first) || choice == Some(is_first))
        })
        .collect()
}

/// `LinkHandler.onBlockActivated`'s slots for a fake player on Create's Redstone Link.
pub fn fake_slots(facing: Dir, local: [f64; 3], face: Dir) -> Vec<bool> {
    fake_slots_at(
        Some((slot_offset(facing, true), 0.4975)),
        Some((slot_offset(facing, false), 0.4975)),
        local,
        face,
    )
}

/// The mod message channel for links' frequencies, server to client.
pub const CHANNEL: &str = "create:link";

/// A link's frequencies as clients get them: none, both "", hides its items.
pub type Shown = ([i32; 3], Dir, Key);

/// `[x, y, z, facing]` then each frequency as a two-byte length and its text, per link.
pub fn encode(links: &[Shown]) -> Vec<u8> {
    let mut out = Vec::new();
    for (pos, facing, key) in links {
        for v in pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(*facing as u8);
        for item in [&key.0, &key.1] {
            // A dyed item's frequency carries its colour: lengths take two bytes.
            let b = &item.as_bytes()[..item.len().min(usize::from(u16::MAX))];
            out.extend_from_slice(&(b.len() as u16).to_le_bytes());
            out.extend_from_slice(b);
        }
    }
    out
}

pub fn decode(mut data: &[u8]) -> Vec<Shown> {
    let mut out = Vec::new();
    let take = |n: usize, data: &mut &[u8]| -> Option<Vec<u8>> {
        let (a, b) = (data.get(..n)?.to_vec(), data.get(n..)?);
        *data = b;
        Some(a)
    };
    while !data.is_empty() {
        let Some(head) = take(13, &mut data) else {
            break;
        };
        let int = |i: usize| i32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let Some(facing) = Dir::from_index(i32::from(head[12])) else {
            break;
        };
        let mut items = [String::new(), String::new()];
        for item in &mut items {
            let Some(n) = take(2, &mut data) else {
                return out;
            };
            let Some(b) = take(usize::from(u16::from_le_bytes([n[0], n[1]])), &mut data) else {
                return out;
            };
            *item = String::from_utf8_lossy(&b).into_owned();
        }
        let [a, b] = items;
        out.push(([int(0), int(4), int(8)], facing, (a, b)));
    }
    out
}

/// `RedstoneLinkFrequencySlot.rotate`'s yaw angle in degrees for `facing`.
pub fn slot_y_rot(facing: Dir) -> f32 {
    match facing {
        Dir::Up | Dir::Down => 0.0,
        Dir::South => 180.0,
        Dir::West => 90.0,
        Dir::North => 360.0,
        Dir::East => -90.0,
    }
}

/// `RedstoneLinkFrequencySlot.rotate`'s pitch angle in degrees for `facing`.
pub fn slot_x_rot(facing: Dir) -> f32 {
    match facing {
        Dir::Up => 90.0,
        Dir::Down => 270.0,
        _ => 0.0,
    }
}

/// `LinkRenderer.renderOnBlockEntity` for an arbitrary slot at `offset` with `y_rot`/`x_rot`
/// (in degrees) and box `scale`.
pub fn slot_pose_at(
    offset: [f64; 3],
    y_rot: f32,
    x_rot: f32,
    scale: f32,
    block_item: bool,
) -> crate::math::Mat4 {
    use crate::math::{Mat4, Vec3};
    let item_scale = if block_item { 1.0 } else { 0.5 } + 1.0 / 64.0;
    let z = if block_item { 0.0 } else { -0.15 };
    Mat4::from_translation(Vec3::new(
        offset[0] as f32,
        offset[1] as f32,
        offset[2] as f32,
    )) * Mat4::from_rotation_y(y_rot.to_radians())
        * Mat4::from_rotation_x(x_rot.to_radians())
        * Mat4::from_scale(Vec3::splat(scale * item_scale))
        * Mat4::from_translation(Vec3::new(0.0, 0.0, z))
}

/// `LinkRenderer.renderOnBlockEntity` for one slot: `ValueBoxTransform.transform` (the slot's
/// offset, `RedstoneLinkFrequencySlot.rotate`, its .4975 scale), then
/// `ValueBoxRenderer.renderItemIntoValueBox` (a flat item at half size pushed .15 back, a block
/// item whole, each 1/64 larger). The pose the item's `FIXED` model is drawn with, in the block.
pub fn slot_pose(facing: Dir, first: bool, block_item: bool) -> crate::math::Mat4 {
    slot_pose_at(
        slot_offset(facing, first),
        slot_y_rot(facing),
        slot_x_rot(facing),
        0.4975,
        block_item,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(first: &str, receiver: bool) -> Link {
        Link {
            key: (first.into(), String::new()),
            receiver,
            ..Link::default()
        }
    }

    #[test]
    fn a_fake_player_sets_the_slot_farther_from_where_it_looks() {
        // The middle of the face is as far from both: the second.
        let middle = [0.5, 0.5, 0.1875];
        assert_eq!(hit_slot(Dir::South, middle), None);
        assert_eq!(fake_slots(Dir::South, middle, Dir::South), [false]);
        // Below the middle, the second slot is nearer, so the first is set.
        assert_eq!(
            fake_slots(Dir::South, [0.5, 0.4999, 0.1875], Dir::South),
            [true]
        );
        // A look that hits a slot sets it as well.
        let second = slot_offset(Dir::South, false);
        assert_eq!(fake_slots(Dir::South, second, Dir::South), [false, true]);
        // Along a link on the floor, past it: by the way it looks.
        assert_eq!(fake_slots(Dir::Up, [0.5, 0.5, 9.0], Dir::North), [false]);
        assert_eq!(fake_slots(Dir::Up, [0.5, 0.5, -9.0], Dir::South), [true]);
    }

    #[test]
    fn a_transmitter_powers_receivers_on_its_frequency_within_range() {
        let mut l = Links::default();
        assert!(l.add([0, 0, 0], link("minecraft:dirt", false)).is_empty());
        l.add([10, 0, 0], link("minecraft:dirt", true));
        l.add([0, 0, 300], link("minecraft:dirt", true));
        l.add([5, 0, 0], link("minecraft:stone", true));
        assert_eq!(l.transmit([0, 0, 0], 9), vec![[10, 0, 0]]);
        assert_eq!(l.received([10, 0, 0]), 9);
        assert_eq!(l.received([0, 0, 300]), 0, "out of range");
        assert_eq!(l.received([5, 0, 0]), 0, "another frequency");
        // Retuned to dirt, it hears the transmitter.
        assert_eq!(
            l.set_frequency([5, 0, 0], true, "minecraft:dirt"),
            vec![[5, 0, 0]]
        );
        assert_eq!(l.received([5, 0, 0]), 9);
        // The transmitter gone, its receivers go dark.
        let mut gone = l.remove([0, 0, 0]);
        gone.sort();
        assert_eq!(gone, vec![[5, 0, 0], [10, 0, 0]]);
        assert_eq!(l.received([10, 0, 0]), 0);
    }

    #[test]
    fn links_at_opposite_ends_of_the_world_are_out_of_range_without_overflowing() {
        let (min, max) = (i32::MIN, i32::MAX);
        let mut l = Links::default();
        l.add([min, 0, 0], link("a", false));
        l.add([max, max, max], link("a", true));
        l.add([min + 255, 0, 0], link("a", true));
        l.add([min + 256, 0, 0], link("a", true));
        assert_eq!(l.transmit([min, 0, 0], 7), vec![[min + 255, 0, 0]]);
        assert_eq!(l.received([max, max, max]), 0);
        assert_eq!(l.received([min + 256, 0, 0]), 0, "256 blocks is not closer");
        // The far receiver's own update never sees the transmitter either.
        assert!(l.transmit([min, 0, 0], 9).contains(&[min + 255, 0, 0]));
        assert_eq!(l.received([max, max, max]), 0);
    }

    #[test]
    fn the_strongest_transmitter_wins_and_a_toggled_link_changes_sides() {
        let mut l = Links::default();
        l.add([0, 0, 0], link("a", false));
        l.add([1, 0, 0], link("a", false));
        l.add([2, 0, 0], link("a", true));
        l.transmit([0, 0, 0], 4);
        l.transmit([1, 0, 0], 12);
        assert_eq!(l.received([2, 0, 0]), 12);
        l.transmit([1, 0, 0], 0);
        assert_eq!(l.received([2, 0, 0]), 4);
        // The 4 transmitter becomes a receiver: nothing transmits.
        let changed = l.set_receiver([0, 0, 0], true);
        assert_eq!(changed, vec![[2, 0, 0]]);
        assert_eq!((l.received([0, 0, 0]), l.received([2, 0, 0])), (0, 0));
    }

    #[test]
    fn signals_and_slots_sit_where_create_puts_them() {
        // A receiver facing north (on the block south of it) gives its signal to every side, and
        // its direct signal only into that block.
        assert_eq!(signal(true, Dir::North, 7, Dir::East, false), 7);
        assert_eq!(signal(true, Dir::North, 7, Dir::North, true), 7);
        assert_eq!(signal(true, Dir::North, 7, Dir::South, true), 0);
        assert_eq!(signal(false, Dir::North, 7, Dir::North, false), 0);
        // Facing south: slots at z 3.01/16, the first 5 px above the second.
        let a = slot_offset(Dir::South, true);
        let b = slot_offset(Dir::South, false);
        assert!((a[1] - 10.5 / 16.0).abs() < 1e-9 && (b[1] - 5.5 / 16.0).abs() < 1e-9);
        assert!((a[2] - 3.01 / 16.0).abs() < 1e-9 && (a[0] - 0.5).abs() < 1e-9);
        // Facing north they are on the other side; facing up the first is further south.
        assert!((slot_offset(Dir::North, true)[2] - (1.0 - 3.01 / 16.0)).abs() < 1e-9);
        // On the block west of it (facing east) the tablet is at low x, and the slots with it.
        assert!((slot_offset(Dir::East, true)[0] - 3.01 / 16.0).abs() < 1e-9);
        assert!((slot_offset(Dir::West, true)[0] - (1.0 - 3.01 / 16.0)).abs() < 1e-9);
        let up = slot_offset(Dir::Up, true);
        assert!((up[1] - 3.01 / 16.0).abs() < 1e-9 && (up[2] - 10.5 / 16.0).abs() < 1e-9);
        assert_eq!(hit_slot(Dir::South, a), Some(true));
        assert_eq!(hit_slot(Dir::South, b), Some(false));
        assert_eq!(hit_slot(Dir::South, [0.5, 0.5, 0.9]), None);
    }

    #[test]
    fn frequencies_round_trip_and_items_face_out_of_the_tablet() {
        let shown = vec![
            (
                [1, -2, 3],
                Dir::East,
                ("minecraft:dirt".into(), String::new()),
            ),
            ([4, 5, 6], Dir::Up, (String::new(), "create:wrench".into())),
        ];
        assert_eq!(decode(&encode(&shown)), shown);
        // An item's flat side (z in its model) lies along the tablet's facing.
        let front = |f: Dir| {
            slot_pose(f, true, false)
                .transform_vector3(crate::math::Vec3::Z)
                .normalize()
        };
        let s = front(Dir::South);
        let u = front(Dir::Up);
        assert!(s.z.abs() > 0.99 && u.y.abs() > 0.99, "{s} {u}");
    }

    #[test]
    fn custom_slots_and_moving_virtual_transmitters_update_both_ranges() {
        let first = Some(([0.25, 0.75, 0.1], 0.5));
        let second = Some(([0.75, 0.25, 0.1], 0.5));
        assert_eq!(hit_slot_at(first, second, [0.25, 0.75, 0.1]), Some(true));
        assert_eq!(hit_slot_at(first, second, [0.75, 0.25, 0.1]), Some(false));
        assert_eq!(hit_slot_at(first, second, [0.5, 0.5, 0.5]), None);
        assert_eq!(hit_slot_at(None, None, [0.25, 0.75, 0.1]), None);
        assert_eq!(
            fake_slots_at(first, None, [0.5, 0.5, 0.5], Dir::South),
            [true]
        );
        assert!(fake_slots_at(None, None, [0.5, 0.5, 0.5], Dir::South).is_empty());

        let mut l = Links::default();
        let near = [0, 0, 0];
        let far = [400, 0, 0];
        l.add(near, link("a", true));
        l.add(far, link("a", true));
        let id = 1 << 63;
        assert_eq!(
            l.add_virtual_with_strength(id, [10, 0, 0], ("a".into(), String::new()), 11),
            vec![near]
        );
        assert_eq!((l.received(near), l.received(far)), (11, 0));
        // Move across the world: the old receiver goes dark, the new one wakes up.
        let mut changed = l.update_virtual(id, [390, 0, 0], 6).unwrap();
        changed.sort();
        assert_eq!(changed, vec![near, far]);
        assert_eq!((l.received(near), l.received(far)), (0, 6));
        assert_eq!(l.remove_virtual(id), vec![far]);
        assert_eq!(l.received(far), 0);
    }
}
