//! What the server keeps per player's client, good for as long as that client keeps its side. A
//! client starts over when its player joins and when it drops its level for another
//! (`client_reset`), so what it was told before no longer counts.

use crate::platform::{PlayerRef, ServerHost};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

thread_local! {
    static STARTS: Cell<u64> = const { Cell::new(0) };
    /// When each player's client last started over, and its level since.
    static CLIENTS: RefCell<HashMap<u128, (u64, Option<String>)>> = RefCell::new(HashMap::new());
}

fn level(host: &dyn ServerHost, player: u128) -> Option<String> {
    Some(host.player(player)?.dimension(host)?.to_string())
}

/// `player` joined, with a new client.
pub(crate) fn joined(host: &dyn ServerHost, player: u128) {
    start_over(player, level(host, player));
}

/// `player` came into a level or respawned: a respawn in the level it was in keeps its client's.
pub(crate) fn entered_level(host: &dyn ServerHost, player: u128) {
    let now = level(host, player);
    let stayed = CLIENTS.with_borrow(|c| {
        c.get(&player)
            .is_some_and(|(_, before)| now.is_some() && *before == now)
    });
    if !stayed {
        start_over(player, now);
    }
}

fn start_over(player: u128, level: Option<String>) {
    let start = STARTS.get() + 1;
    STARTS.set(start);
    CLIENTS.with_borrow_mut(|c| c.insert(player, (start, level)));
}

/// The world closed.
pub(crate) fn clear() {
    CLIENTS.with_borrow_mut(HashMap::clear);
}

fn start(player: u128) -> u64 {
    CLIENTS.with_borrow(|c| c.get(&player).map_or(0, |c| c.0))
}

/// A value for each player's client, gone once that client starts over.
pub(crate) struct PerClient<T>(RefCell<HashMap<u128, (u64, T)>>);

impl<T> Default for PerClient<T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<T> PerClient<T> {
    pub(crate) fn get(&self, player: PlayerRef) -> Option<T>
    where
        T: Clone,
    {
        let uuid = player.uuid();
        let now = start(uuid);
        self.0
            .borrow()
            .get(&uuid)
            .filter(|(at, _)| *at == now)
            .map(|(_, v)| v.clone())
    }

    pub(crate) fn set(&self, player: PlayerRef, value: T) {
        let uuid = player.uuid();
        self.0.borrow_mut().insert(uuid, (start(uuid), value));
    }

    pub(crate) fn remove(&self, player: u128) {
        self.0.borrow_mut().remove(&player);
    }

    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// The players with a value, their clients' or from before those started over.
    pub(crate) fn players(&self) -> Vec<u128> {
        self.0.borrow().keys().copied().collect()
    }

    /// Whether `player`'s client has yet to be told `now`; it counts as told from here on.
    pub(crate) fn tell(&self, player: PlayerRef, now: &T) -> bool
    where
        T: Clone + PartialEq,
    {
        if self.get(player).as_ref() == Some(now) {
            return false;
        }
        self.set(player, now.clone());
        true
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::trains::test_server::TestServer;
    use super::*;
    use crate::platform::prelude::*;
    use crate::platform::{DimensionKey, LevelRef};

    /// Players 1 and 2 online while `tell` runs as each tick does for both, on `channel`: told
    /// once, and again only player 1, when they rejoin or change dimension but not when they
    /// respawn where they were.
    pub(in crate::glue) fn told_again(
        channel: &str,
        mut tell: impl FnMut(&mut TestServer, PlayerRef),
    ) {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        let overworld = s.fake.level.level();
        let nether = LevelRef::new(overworld.epoch(), DimensionKey::NETHER);
        let mut told = |s: &mut TestServer| -> Vec<u128> {
            for _ in 0..2 {
                for uuid in [1, 2] {
                    let player = s.player(uuid).unwrap();
                    tell(s, player);
                }
            }
            let sent = std::mem::take(&mut s.sent);
            assert!(sent.iter().all(|m| m.1 == channel), "{sent:?}");
            sent.iter().map(|m| m.0).collect()
        };
        for uuid in [1, 2] {
            s.fake.join(uuid, uuid as u32);
            s.standing.push((uuid, [0.0; 3]));
            crate::joined(&mut s, uuid);
        }
        assert_eq!(told(&mut s), [1, 2], "joined");
        assert_eq!(told(&mut s), [0u128; 0], "nothing changed");
        s.fake.join(1, 3);
        crate::joined(&mut s, 1);
        assert_eq!(told(&mut s), [1], "rejoined within the tick");
        s.fake.players.get_mut(1).unwrap().level = nether;
        crate::entered_level(&mut s, 1);
        assert_eq!(told(&mut s), [1], "changed dimension");
        crate::entered_level(&mut s, 1);
        assert_eq!(told(&mut s), [0u128; 0], "respawned in the same dimension");
        s.fake.players.get_mut(1).unwrap().level = overworld;
        crate::entered_level(&mut s, 1);
        assert_eq!(told(&mut s), [1], "respawned in another dimension");
    }
}
