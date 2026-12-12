//! Other mods' boiler heaters (`create::api::boiler::register_heater`, Create's
//! `BoilerHeater.REGISTRY`): when a boiler reads its heat, a block under it that another mod
//! registered is asked how hot it is, before Create's own burner rule and the
//! `create:passive_boiler_heaters` tag, as `SimpleRegistry.get` takes a block's own registration
//! before any provider.

use super::super::server::ServerLevel;
use crate::api::boiler::{HeaterFn, HeaterQuery};
use crate::glue::names::Named as _;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Each registered block (`mymod:heater`) and its heat.
static HEATERS: RwLock<Vec<(String, HeaterFn)>> = RwLock::new(Vec::new());
/// Whether any block is registered, so a boiler with none asks nothing more of the level.
static ANY: AtomicBool = AtomicBool::new(false);

/// Registers `block`'s heat, replacing any earlier function for it.
pub(crate) fn register(block: &str, heat: HeaterFn) {
    let mut heaters = HEATERS.write().unwrap_or_else(|e| e.into_inner());
    heaters.retain(|(b, _)| b != block);
    heaters.push((block.to_owned(), heat));
    ANY.store(true, Ordering::Release);
}

/// `block`'s registered heat, if any.
pub(crate) fn heater_fn(block: &str) -> Option<HeaterFn> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    HEATERS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(b, _)| b == block)
        .map(|(_, f)| *f)
}

/// `BoilerHeater.getHeat` of the block at `p` by its own registration: what it says, given its
/// state and properties; None when no heater is registered for its block.
pub(super) fn registered_heat(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<f32> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let state = lv.block_state(p)?;
    let heat = heater_fn(&state.block().name(&*lv.host))?;
    let text = lv.host.block_state_string(state).unwrap_or_default();
    let (_, properties) = crate::glue::states::split(&text);
    Some(heat(&HeaterQuery::new(
        &*lv.host,
        lv.level,
        p,
        state,
        &properties,
    )))
}
