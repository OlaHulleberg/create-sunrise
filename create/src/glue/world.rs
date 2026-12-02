//! Create's state for the world a server thread runs.
//!
//! One `Hooks` value serves every game in the process: the window's client game and the server
//! thread's game (single player), or one dedicated server. Server hooks run on the server's
//! thread, client hooks on the window's, so the world lives in a thread-local: each game has
//! its own, and a world that closes drops it.

use crate::platform::Host;
use create_engine::world::{CreateWorld, dimension_index};
use std::cell::RefCell;

thread_local! {
    static WORLD: RefCell<Option<CreateWorld>> = const { RefCell::new(None) };
    /// The levels this world has opened, by index: the vanilla three first, then mod
    /// dimensions in the order they opened.
    static LEVELS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The level handles seen for each index, for the hooks that are given a handle but no host
    /// to name its dimension with.
    static HANDLES: RefCell<Vec<(crate::platform::LevelRef, usize)>> = const { RefCell::new(Vec::new()) };
    /// Whether this server tick advances the world (`TickRateManager.runsNormally`): false
    /// under `/tick freeze`, except for a `/tick step`.
    static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// The server tick starts: whether it advances the world (`ServerTickStart`'s `world_running`).
pub fn set_running(running: bool) {
    RUNNING.set(running);
}

/// Whether this tick advances the world: a frozen server (`/tick freeze`) holds block entities,
/// so Create's machines stand still (`ServerLevel.tick` skips `tickBlockEntities`).
pub fn running() -> bool {
    RUNNING.get()
}

/// Opens Create's world for this server's world. False, and the mod stays idle, when Create's
/// blocks are not in the game.
pub fn open(host: &dyn Host) -> bool {
    let Some(table) = super::states::open(host) else {
        crate::create_log!("[create] no Create block states: the mod stays idle");
        return false;
    };
    crate::create_log!(
        "[create] {} Create block states from id {}",
        table.len(),
        table.first()
    );
    WORLD.with_borrow_mut(|w| *w = Some(CreateWorld::new(table)));
    LEVELS.with_borrow_mut(|l| {
        l.clear();
        l.extend(
            [
                "minecraft:overworld",
                "minecraft:the_nether",
                "minecraft:the_end",
            ]
            .map(String::from),
        );
    });
    true
}

/// The world closed (or failed to open): forget all of it.
pub fn close() {
    RUNNING.set(true);
    super::kinetics::forget_freeze();
    WORLD.with_borrow_mut(|w| *w = None);
    LEVELS.with_borrow_mut(Vec::clear);
    HANDLES.with_borrow_mut(Vec::clear);
}

/// Remembers that `level` is the level of index `dim`.
pub fn note_level(level: crate::platform::LevelRef, dim: usize) {
    HANDLES.with_borrow_mut(|h| {
        if !h.iter().any(|(l, d)| *l == level && *d == dim) {
            h.retain(|(l, _)| *l != level);
            h.push((level, dim));
        }
    });
}

/// The index of the level `level` names, once a host has named it.
pub fn level_of(level: crate::platform::LevelRef) -> Option<usize> {
    HANDLES.with_borrow(|h| h.iter().find(|(l, _)| *l == level).map(|(_, d)| *d))
}

/// Whether Create's world is open on this thread.
pub fn is_open() -> bool {
    WORLD.with_borrow(Option::is_some)
}

/// Runs `f` on the open world; `None` when there is none (no world, or Create's content off).
/// `f` must not call back into `with_world`: hooks that fire inside a write are handled after it.
pub fn with_world<R>(f: impl FnOnce(&mut CreateWorld) -> R) -> Option<R> {
    WORLD.with_borrow_mut(|w| w.as_mut().map(f))
}

/// Reads the open world from a hook that may fire inside one of the glue's own writes (a block's
/// signal, asked while a `with_world` caller changes the level): `None` then, as when no world
/// is open.
pub fn try_with_world<R>(f: impl FnOnce(&CreateWorld) -> R) -> Option<R> {
    WORLD.with(|w| w.try_borrow().ok()?.as_ref().map(f))
}

/// The engine's index of level `dimension` (`minecraft:overworld`), giving a mod dimension the
/// next one the first time it is asked.
pub fn level_index(dimension: &str) -> Option<usize> {
    if !is_open() {
        return None;
    }
    if let Some(i) = dimension_index(dimension) {
        return Some(i);
    }
    let i = LEVELS.with_borrow_mut(|l| match l.iter().position(|d| d == dimension) {
        Some(i) => i,
        None => {
            l.push(dimension.to_owned());
            l.len() - 1
        }
    });
    with_world(|w| w.ensure_dimension(i));
    Some(i)
}

/// The id of level index `dim`.
pub fn level_id(dim: usize) -> Option<String> {
    LEVELS.with_borrow(|l| l.get(dim).cloned())
}

#[cfg(test)]
pub(crate) fn with_test_world<R>(world: CreateWorld, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<CreateWorld>, Vec<String>);

    impl Drop for Restore {
        fn drop(&mut self) {
            WORLD.replace(self.0.take());
            LEVELS.replace(std::mem::take(&mut self.1));
        }
    }

    let vanilla = [
        "minecraft:overworld",
        "minecraft:the_nether",
        "minecraft:the_end",
    ];
    let levels = LEVELS.replace(vanilla.map(String::from).to_vec());
    let _restore = Restore(WORLD.replace(Some(world)), levels);
    f()
}
