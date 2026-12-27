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
    /// The game's key of each level index, for the hooks that are given a level view but no host
    /// to name its dimension with (`LevelHost::dimension`).
    static KEYS: RefCell<Vec<(crate::platform::DimensionKey, usize)>> = const { RefCell::new(Vec::new()) };
    /// Whether this server tick advances the world (`TickRateManager.runsNormally`): false
    /// under `/tick freeze`, except for a `/tick step`.
    static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static TICKS: RefCell<Ticks> = const { RefCell::new(Ticks::NONE) };
    /// Another mod's callback runs that must not see the world ([`hidden`]).
    static HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The levels that had their turn in this server tick, those of them the game ticked, and those
/// it ticked in the last one.
struct Ticks {
    seen: Vec<usize>,
    ticked: Vec<usize>,
    before: Vec<usize>,
}

impl Ticks {
    const NONE: Self = Self {
        seen: Vec::new(),
        ticked: Vec::new(),
        before: Vec::new(),
    };
}

/// A server tick starts.
pub fn begin_tick() {
    TICKS.with_borrow_mut(|t| {
        t.seen.clear();
        std::mem::swap(&mut t.before, &mut t.ticked);
        t.ticked.clear();
    });
}

/// The game ticks level `dim`.
pub fn note_ticked(dim: usize) {
    TICKS.with_borrow_mut(|t| {
        t.seen.push(dim);
        t.ticked.push(dim);
    });
}

/// Whether level `dim` has not had its turn in this server tick, which it has then.
pub fn take_turn(dim: usize) -> bool {
    TICKS.with_borrow_mut(|t| {
        let due = !t.seen.contains(&dim);
        if due {
            t.seen.push(dim);
        }
        due
    })
}

/// Whether the game ticks level `dim`: it doesn't while nobody is there and no chunk is
/// force-loaded, and keeps the level's chunks as they were.
pub fn ticking(dim: usize) -> bool {
    TICKS.with_borrow(|t| t.ticked.contains(&dim) || t.before.contains(&dim))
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
    let mut world = CreateWorld::new(table);
    world.configure(super::config::rules());
    WORLD.with_borrow_mut(|w| *w = Some(world));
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
    KEYS.with_borrow_mut(Vec::clear);
    true
}

/// The world closed (or failed to open): forget all of it.
pub fn close() {
    RUNNING.set(true);
    TICKS.set(Ticks::NONE);
    super::kinetics::forget_freeze();
    WORLD.with_borrow_mut(|w| *w = None);
    LEVELS.with_borrow_mut(Vec::clear);
    HANDLES.with_borrow_mut(Vec::clear);
    KEYS.with_borrow_mut(Vec::clear);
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

/// The level of index `dim`, once a host has named it.
pub fn level_handle(dim: usize) -> Option<crate::platform::LevelRef> {
    HANDLES.with_borrow(|h| h.iter().find(|(_, d)| *d == dim).map(|(l, _)| *l))
}

/// Whether Create's world is open on this thread.
pub fn is_open() -> bool {
    WORLD.with_borrow(Option::is_some)
}

/// Whether one of Create's own changes holds the world now (an API call from inside one of its
/// callbacks): [`is_open`] and [`with_world`] would panic.
pub fn is_busy() -> bool {
    HIDDEN.get() || WORLD.with(|w| w.try_borrow_mut().is_err())
}

/// Runs `f`, another mod's callback, with the world hidden from it as if one of Create's own
/// changes held it ([`is_busy`]), but free for what the callback asks of Create ([`shown`]).
pub fn hidden<R>(f: impl FnOnce() -> R) -> R {
    hiding(true, f)
}

/// Runs `f` on the world a [`hidden`] callback doesn't see.
pub fn shown<R>(f: impl FnOnce() -> R) -> R {
    hiding(false, f)
}

fn hiding<R>(hide: bool, f: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            HIDDEN.set(self.0);
        }
    }
    let _back = Back(HIDDEN.replace(hide));
    f()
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
    if HIDDEN.get() {
        return None;
    }
    WORLD.with(|w| w.try_borrow().ok()?.as_ref().map(f))
}

/// [`with_world`], answering `None` instead of panicking when called inside it (from one of
/// Create's own callbacks).
pub fn try_with_world_mut<R>(f: impl FnOnce(&mut CreateWorld) -> R) -> Option<R> {
    if HIDDEN.get() {
        return None;
    }
    WORLD.with(|w| w.try_borrow_mut().ok()?.as_mut().map(f))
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

/// How many level indices there are.
pub fn level_count() -> usize {
    LEVELS.with_borrow(Vec::len)
}

/// The id of level index `dim`.
pub fn level_id(dim: usize) -> Option<String> {
    LEVELS.with_borrow(|l| l.get(dim).cloned())
}

/// Remembers the game's key of level index `dim` (`LevelRef::dimension`), so a hook given a level
/// view but no host can find the engine's level again.
pub fn note_level_key(key: crate::platform::DimensionKey, dim: usize) {
    KEYS.with_borrow_mut(|keys| match keys.iter_mut().find(|(_, d)| *d == dim) {
        Some(entry) => entry.0 = key,
        None => keys.push((key, dim)),
    });
}

/// The index of the level whose game key is `key`, once a level has opened it.
pub fn level_index_for_key(key: crate::platform::DimensionKey) -> Option<usize> {
    KEYS.with_borrow(|keys| keys.iter().find(|(k, _)| *k == key).map(|(_, d)| *d))
}

/// The index of the level `dimension` names, opening it as [`level_index`] does only where the
/// world is free to be written: a hook that runs inside one of the glue's own writes only reads,
/// and answers `None` for a level not open yet.
pub fn known_level_index(dimension: &str) -> Option<usize> {
    let open = WORLD
        .try_with(|w| w.try_borrow().ok().is_some_and(|w| w.is_some()))
        .unwrap_or(false);
    if !open {
        return None;
    }
    if let Some(i) = dimension_index(dimension) {
        return Some(i);
    }
    if let Some(i) = LEVELS.with_borrow(|l| l.iter().position(|d| d == dimension)) {
        return Some(i);
    }
    if !WORLD
        .try_with(|w| w.try_borrow_mut().is_ok())
        .unwrap_or(false)
    {
        return None;
    }
    level_index(dimension)
}

#[cfg(test)]
pub(crate) fn with_test_world<R>(world: CreateWorld, f: impl FnOnce() -> R) -> R {
    struct Restore(
        Option<CreateWorld>,
        Vec<String>,
        Vec<(crate::platform::DimensionKey, usize)>,
    );

    impl Drop for Restore {
        fn drop(&mut self) {
            WORLD.replace(self.0.take());
            LEVELS.replace(std::mem::take(&mut self.1));
            KEYS.replace(std::mem::take(&mut self.2));
        }
    }

    let vanilla = [
        "minecraft:overworld",
        "minecraft:the_nether",
        "minecraft:the_end",
    ];
    let levels = LEVELS.replace(vanilla.map(String::from).to_vec());
    let keys = KEYS.replace(Vec::new());
    let _restore = Restore(WORLD.replace(Some(world)), levels, keys);
    f()
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::world::StateTable;

    fn empty_world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            [(
                "create:belt",
                [
                    ("facing", "east"),
                    ("slope", "horizontal"),
                    ("part", "start"),
                ]
                .into_iter(),
            )]
            .into_iter(),
        ))
    }

    #[test]
    fn a_level_key_names_the_index_of_its_level() {
        with_test_world(empty_world(), || {
            assert_eq!(
                level_index_for_key(crate::platform::DimensionKey::NETHER),
                None
            );
            note_level_key(crate::platform::DimensionKey::NETHER, 1);
            note_level_key(crate::platform::DimensionKey::OVERWORLD, 0);
            assert_eq!(
                level_index_for_key(crate::platform::DimensionKey::NETHER),
                Some(1)
            );
            assert_eq!(
                level_index_for_key(crate::platform::DimensionKey::OVERWORLD),
                Some(0)
            );
            assert_eq!(
                level_index_for_key(crate::platform::DimensionKey::END),
                None
            );
        });
    }

    #[test]
    fn a_level_is_found_by_name_without_opening_a_second_copy() {
        with_test_world(empty_world(), || {
            assert_eq!(known_level_index("minecraft:the_nether"), Some(1));
            assert_eq!(level_id(1).as_deref(), Some("minecraft:the_nether"));
            assert_eq!(with_world(|w| w.dims.len()), Some(3));
            // A level Create has not seen yet gets the next index, as `level_index` gives it.
            assert_eq!(known_level_index("create:nowhere"), Some(3));
            assert_eq!(level_id(3).as_deref(), Some("create:nowhere"));
            assert_eq!(with_world(|w| w.dims.len()), Some(4));
        });
    }

    /// A collision query may be made while the glue holds the world for a write: it must only
    /// read then, not open a level through the write.
    #[test]
    fn a_level_named_inside_a_write_is_found_only_once_opened() {
        with_test_world(empty_world(), || {
            let seen = with_world(|_| known_level_index("create:elsewhere"));
            assert_eq!(seen, Some(None));
            assert_eq!(level_id(3), None);
            assert_eq!(known_level_index("create:elsewhere"), Some(3));
        });
    }
}
