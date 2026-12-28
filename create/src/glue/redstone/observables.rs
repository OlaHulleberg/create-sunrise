//! Other mods' blocks a threshold switch reads a value of
//! (`create::api::threshold::register_observable`, Create's `ThresholdSwitchObservable`).

use crate::api::threshold::{FormatFn, ObservableQuery, ReadFn};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::platform::Text;
use std::sync::RwLock;

static OBSERVABLES: RwLock<Vec<(String, ReadFn, FormatFn)>> = RwLock::new(Vec::new());

pub(crate) fn register(block: &str, read: ReadFn, format: FormatFn) {
    let mut list = OBSERVABLES.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(b, ..)| b != block);
    list.push((block.to_owned(), read, format));
    Role::Observable.registered(block);
}

fn of(block: &str) -> Option<(ReadFn, FormatFn)> {
    let list = OBSERVABLES.read().unwrap_or_else(|e| e.into_inner());
    let found = list.iter().find(|(b, ..)| b == block);
    found.map(|(_, read, format)| (*read, *format))
}

/// Whether the block at `pos` is one registered here, with a value now or not.
pub(super) fn is_registered(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    if OBSERVABLES.read().is_ok_and(|list| list.is_empty()) {
        return false;
    }
    lv.block_state(pos)
        .is_some_and(|state| of(&state.block().name(&*lv.host)).is_some())
}

/// The (min, current, max) of the block at `pos`, None for one with no value of its own.
pub(super) fn reading(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(i32, i32, i32)> {
    if OBSERVABLES.read().is_ok_and(|list| list.is_empty()) {
        return None;
    }
    let host = &*lv.host;
    let state = lv.block_state(pos)?;
    let block = state.block().name(host);
    let (read, _) = of(&block)?;
    let data = host.block_entity(lv.level, pos)?.data(host)?;
    let query = ObservableQuery::new(host, lv.level, pos, state, &data);
    let read = Role::Observable.call(&*block, "read", || read(&query));
    let read = read.flatten()?;
    Some((read.min, read.current, read.max))
}

/// `ThresholdSwitchObservable.format` of the block `block`, None for one that isn't registered:
/// the bare value where it panicked.
pub(super) fn format(block: &str, value: i32) -> Option<Text> {
    let (_, format) = of(block)?;
    let text = Role::Observable.call(block, "format", || format(value));
    Some(text.unwrap_or_else(|| Text::literal(value.to_string())))
}
