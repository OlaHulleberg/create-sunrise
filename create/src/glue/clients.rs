//! What the server keeps per player's client, good for as long as that client keeps its side. A
//! client starts over when its player joins and when it drops its level for another
//! (`client_reset`), so what it was told or chose before no longer counts. Each player's values
//! live with their client here: gone when it starts over, when the player leaves and when the
//! world closes.

use crate::platform::{Hand, ItemKey, PlayerRef, ServerHost};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::marker::PhantomData;

/// A player's client since it last started over: its level and the values kept for it.
#[derive(Default)]
struct Client {
    level: Option<String>,
    values: HashMap<usize, Box<dyn Any>>,
}

thread_local! {
    static KEYS: Cell<usize> = const { Cell::new(0) };
    static CLIENTS: RefCell<HashMap<u128, Client>> = RefCell::new(HashMap::new());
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
            .is_some_and(|c| now.is_some() && c.level == now)
    });
    if !stayed {
        start_over(player, now);
    }
}

fn start_over(player: u128, level: Option<String>) {
    let client = Client {
        level,
        ..Client::default()
    };
    CLIENTS.with_borrow_mut(|c| c.insert(player, client));
}

/// `player` left.
pub(crate) fn left(player: u128) {
    CLIENTS.with_borrow_mut(|c| c.remove(&player));
}

/// The world closed.
pub(crate) fn clear() {
    CLIENTS.with_borrow_mut(HashMap::clear);
}

/// A value for each player's client, gone once that client starts over or leaves.
pub(crate) struct PerClient<T> {
    key: usize,
    of: PhantomData<T>,
}

impl<T> Default for PerClient<T> {
    fn default() -> Self {
        let key = KEYS.get();
        KEYS.set(key + 1);
        Self {
            key,
            of: PhantomData,
        }
    }
}

impl<T: 'static> PerClient<T> {
    /// `f` on `player`'s value, if any.
    pub(crate) fn with<R>(&self, player: u128, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        CLIENTS.with_borrow_mut(|c| {
            let value = c.get_mut(&player)?.values.get_mut(&self.key)?;
            value.downcast_mut().map(f)
        })
    }

    pub(crate) fn get(&self, player: PlayerRef) -> Option<T>
    where
        T: Clone,
    {
        self.with(player.uuid(), |v| v.clone())
    }

    pub(crate) fn set(&self, player: PlayerRef, value: T) {
        CLIENTS.with_borrow_mut(|c| {
            let client = c.entry(player.uuid()).or_default();
            client.values.insert(self.key, Box::new(value));
        });
    }

    pub(crate) fn remove(&self, player: u128) -> Option<T> {
        CLIENTS.with_borrow_mut(|c| {
            let value = c.get_mut(&player)?.values.remove(&self.key)?;
            value.downcast().ok().map(|v| *v)
        })
    }

    pub(crate) fn clear(&self) {
        CLIENTS.with_borrow_mut(|c| {
            for client in c.values_mut() {
                client.values.remove(&self.key);
            }
        });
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

/// The item a choice was made with, in the main hand: the choice ends once it is put away
/// (Create's handlers compare the held stack with the one they chose with).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChosenWith {
    slot: Option<usize>,
    item: ItemKey,
}

impl ChosenWith {
    /// What `player` holds now.
    pub(crate) fn held(host: &dyn ServerHost, player: PlayerRef) -> Option<Self> {
        Some(Self {
            slot: player.selected_slot(host),
            item: super::items::held(host, player, Hand::Main)?.item(),
        })
    }

    /// Whether `player` still holds it, alive.
    pub(crate) fn still_held(self, host: &dyn ServerHost, player: PlayerRef) -> bool {
        player.entity().is_alive(host) != Some(false) && Self::held(host, player) == Some(self)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::trains::test_server::TestServer;
    use super::*;
    use crate::platform::prelude::*;
    use crate::platform::{DimensionKey, LevelRef};

    /// How many values are kept for `player`'s client; none for a player without one.
    pub(in crate::glue) fn kept(player: u128) -> Option<usize> {
        CLIENTS.with_borrow(|c| Some(c.get(&player)?.values.len()))
    }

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
