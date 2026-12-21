//! Other mods' boiler heaters (`create::api::boiler::register_heater`, Create's
//! `BoilerHeater.REGISTRY`): when a boiler reads its heat, a block under it that another mod
//! registered is asked how hot it is, before Create's own burner rule and the
//! `create:passive_boiler_heaters` tag, as `SimpleRegistry.get` takes a block's own registration
//! before any provider.

use crate::api::boiler::{HeaterFn, HeaterQuery, NO_HEAT};
use crate::glue::addon_calls::Role;
use crate::glue::names::Named as _;
use crate::glue::{block_in_tag, states};
use crate::platform::{LevelRef, ServerHost};
use create_engine::{Block, fan::Heat, steam};
use std::cell::RefCell;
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
    Role::Heater.registered(block);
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

thread_local! {
    static ACTIVE: RefCell<Vec<(LevelRef, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

struct HeaterCall;

impl Drop for HeaterCall {
    fn drop(&mut self) {
        ACTIVE.with_borrow_mut(Vec::pop);
    }
}

pub(crate) fn find_heat(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> f32 {
    if !level.is_loaded(host, pos) {
        return NO_HEAT;
    }
    let Some(state) = level.block_state(host, pos) else {
        return NO_HEAT;
    };
    let block = state.block();
    if ANY.load(Ordering::Acquire)
        && let id = block.name(host)
        && let Some(heat) = heater_fn(&id)
    {
        let key = (level, pos);
        if ACTIVE.with_borrow(|calls| calls.len() >= 32 || calls.contains(&key)) {
            return NO_HEAT;
        }
        ACTIVE.with_borrow_mut(|calls| calls.push(key));
        let _call = HeaterCall;
        let text = host.block_state_string(state).unwrap_or_default();
        let (_, properties) = states::split(&text);
        let query = HeaterQuery::new(host, level, pos, state, &properties);
        if let Some(heat) = Role::Heater.call(&*id, "heat", || heat(&query)) {
            return heat;
        }
    }
    let blaze = || {
        level
            .block_property(host, pos, "blaze")
            .and_then(Heat::from_name)
    };
    if states::key_of(Block::BlazeBurner) == Some(block)
        || states::aliased(state) == Some(Block::BlazeBurner)
    {
        return blaze().map_or(steam::NO_HEAT, steam::blaze_burner_heat) as f32;
    }
    if block_in_tag(host.tags(), block, "create:passive_boiler_heaters") != Some(true) {
        return NO_HEAT;
    }
    let lit = if block_in_tag(host.tags(), block, "minecraft:campfires") == Some(true) {
        level
            .block_property(host, pos, "lit")
            .map(|value| value != "false")
    } else {
        None
    };
    steam::passive_heat(create_engine::basin::not_unheated(lit, blaze())) as f32
}
