//! Which players' clients have which train's carriages (`ServerEntity.seenBy` of a carriage's
//! stand-in): only they hear how the train moves, as only those who track a `CarriageContraptionEntity`
//! get its `CarriageSyncData`.

use super::super::contraptions::colliders::{self, Owner};
use super::super::server::ServerLevel;
use super::super::world::level_id;
use super::railway::{send_motion, send_unseen};
use crate::platform::{PlayerRef, ServerHost};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The players who track each stand-in of a train in a level.
#[derive(Default)]
struct Tracked {
    trains: HashMap<(usize, u32), HashMap<u32, HashSet<u128>>>,
    /// Who was told of a train's motion since the trains last moved, as they came to track it.
    told: HashSet<(u128, u32)>,
}

thread_local! {
    static TRACKED: RefCell<Tracked> = RefCell::default();
}

impl Tracked {
    fn tracks(&self, train: (usize, u32), player: u128) -> bool {
        self.trains
            .get(&train)
            .is_some_and(|stands| stands.values().any(|p| p.contains(&player)))
    }

    /// `player` tracks `stand` from now on. Whether they must be told of the train's motion.
    fn start(&mut self, train: (usize, u32), stand: u32, player: u128) -> bool {
        let stands = self.trains.entry(train).or_default();
        stands.entry(stand).or_default().insert(player);
        self.told.insert((player, train.1))
    }

    /// `player` no longer tracks `stand`. The train they now track nothing of.
    fn stop(&mut self, stand: u32, player: u128) -> Option<(usize, u32)> {
        let (&train, stands) = self
            .trains
            .iter_mut()
            .find(|(_, stands)| stands.contains_key(&stand))?;
        let players = stands.get_mut(&stand)?;
        if !players.remove(&player) {
            return None;
        }
        if players.is_empty() {
            stands.remove(&stand);
        }
        if stands.is_empty() {
            self.trains.remove(&train);
        }
        if self.tracks(train, player) {
            return None;
        }
        self.told.remove(&(player, train.1));
        Some(train)
    }
}

pub fn forget() {
    TRACKED.take();
}

/// The trains move on.
pub fn trains_move() {
    TRACKED.with_borrow_mut(|t| t.told.clear());
}

/// `players` by whether they track a carriage of train `train` in level `dim`.
pub fn split(dim: usize, train: u32, players: &[PlayerRef]) -> (Vec<PlayerRef>, Vec<PlayerRef>) {
    TRACKED.with_borrow(|t| {
        players
            .iter()
            .partition(|p| t.tracks((dim, train), p.uuid()))
    })
}

pub fn started(host: &mut dyn ServerHost, player: u128, stand: u32) {
    if let Some((dim, Owner::Carriage(train, _))) = colliders::owner_of(stand) {
        came(host, player, (dim, train), stand);
    }
}

pub(super) fn came(
    host: &mut dyn ServerHost,
    player: u128,
    (dim, train): (usize, u32),
    stand: u32,
) {
    if TRACKED.with_borrow_mut(|t| t.start((dim, train), stand, player)) {
        with_player(host, dim, player, |lv, p| send_motion(lv, p, train));
    }
}

pub fn stopped(host: &mut dyn ServerHost, player: u128, stand: u32) {
    if let Some((dim, train)) = TRACKED.with_borrow_mut(|t| t.stop(stand, player)) {
        with_player(host, dim, player, |lv, p| send_unseen(lv, p, train));
    }
}

/// Runs `f` for `player` if they are in level `dim`.
fn with_player(
    host: &mut dyn ServerHost,
    dim: usize,
    player: u128,
    f: impl FnOnce(&mut ServerLevel<'_>, PlayerRef),
) {
    let Some(id) = level_id(dim) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &id) else {
        return;
    };
    if let Some(p) = lv.players().into_iter().find(|p| p.uuid() == player) {
        f(&mut lv, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_is_told_of_a_train_once_as_they_come_to_it_and_once_as_they_leave() {
        let mut t = Tracked::default();
        let train = (0, 7);
        assert!(t.start(train, 10, 1));
        assert!(
            !t.start(train, 11, 1),
            "the same pass brings every carriage"
        );
        assert!(t.start(train, 10, 2));
        assert!(t.tracks(train, 1) && t.tracks(train, 2) && !t.tracks((1, 7), 1));
        assert_eq!(t.stop(10, 1), None, "another carriage is still there");
        assert_eq!(t.stop(11, 1), Some(train));
        assert_eq!(t.stop(11, 1), None);
        assert!(!t.tracks(train, 1) && t.tracks(train, 2));
        assert!(t.start(train, 11, 1));
        assert_eq!(t.stop(10, 2), Some(train));
        assert_eq!(t.stop(11, 1), Some(train));
        assert!(t.trains.is_empty());
    }
}
