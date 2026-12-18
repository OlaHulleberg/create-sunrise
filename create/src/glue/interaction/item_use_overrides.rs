//! Create's `ItemUseOverrides` (`foundation/block/ItemUseOverrides.java`): the blocks whose own
//! use takes a click over the held item, sneaking included. `onRegister(ItemUseOverrides::
//! addBlock)` registers the hand crank, every valve handle and the analog lever; on
//! `PlayerInteractEvent.RightClickBlock` — asked before the game gives a sneaking player's click
//! to the item — the class invokes the block's own use (`BlockHelper.invokeUse`) and cancels
//! with its result when that consumes the click, unless the hand holds the wrench, whose own
//! use wins. `ValveHandleBlock.onBlockActivated`, a `RightClickBlock` handler of its own, then
//! turns or recolours a valve handle. `right_click_block` is the port's moment for both events,
//! on both sides; the blocks' `use_item_on` hooks answer what the game gives them (the wrench's
//! click, a spectator's).

use super::super::blocks;
use super::super::items;
use super::super::redstone::detectors;
use super::super::server::ServerLevel;
use super::crank;
use crate::glue::names::Named as _;
use crate::platform::{
    ClientHost, Flow, Hand, Host, InteractionResult, PlayerRef, RightClickBlockEvent, ServerHost,
};
use create_engine::Block;
use create_engine::dye;
use create_engine::item_use_overrides::{self, ItemOn, invoke_use};

/// Whether the block's own use answers `player`'s click, the same on both sides: a hand crank's
/// for anyone but a spectator (`HandCrankBlock.useItemOn`) and a valve handle's for a player who
/// may build and without a sneaking wrench (`ValveHandleBlock.onBlockActivated`). False when the
/// block lets the click through.
pub(super) fn answers(host: &dyn Host, player: PlayerRef, block: Block) -> bool {
    if block == Block::HandCrank {
        // `if (player.isSpectator()) return PASS_TO_DEFAULT_BLOCK_INTERACTION`.
        return player.is_spectator(host) != Some(true);
    }
    if dye::is_valve_handle(block) {
        // `onBlockActivated`: not for a player who may not build, nor a sneaking wrench; else
        // it recolours or turns.
        if player.may_build(host) != Some(true) {
            return false;
        }
        let held = items::held(host, player, Hand::Main);
        return !(items::sneaking(host, player) && items::is_wrench_stack(host, held.as_ref()));
    }
    false
}

/// `ItemUseOverrides.onBlockActivated`, on the server: a click on the crank or the lever held
/// with anything but the wrench is the block's own use (`BlockHelper.invokeUse`), and the click
/// is cancelled with its result when that consumes it. Then `ValveHandleBlock.onBlockActivated`
/// for a valve handle, whatever the hand holds.
pub(super) fn right_click(host: &mut dyn ServerHost, event: &mut RightClickBlockEvent<'_>) -> Flow {
    let click = event.click;
    let Some(player) = crate::glue::clicker(host, click) else {
        return Flow::Continue;
    };
    let held = click.stack.map(|s| s.item().name(&*host));
    let dimension = click.dimension.key().id().to_owned();
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return Flow::Continue;
    };
    let Some((block, _, state)) = blocks::block_at(&lv, click.pos) else {
        return Flow::Continue;
    };
    let overridden = item_use_overrides::invokes_use(
        block,
        crate::glue::items::wrench::engine_held(held.as_deref()),
    );
    // `BlockHelper.invokeUse`: `useItemOn` first, then `useWithoutItem` for the main hand. None
    // of these uses reads the hit, which Java rebuilds at the block's centre anyway
    // (`VecHelper.getCenterOf(pos)`).
    let back = items::sneaking(&*lv.host, player);
    let main_hand = click.hand == Hand::Main;
    let result = match block {
        // `HandCrankBlock.useItemOn`: the crank turns, tiring the player. A spectator's pass
        // (`answers`) falls through to the plain block's `useWithoutItem`, which answers
        // nothing.
        Block::HandCrank if overridden => invoke_use(
            crank::use_crank(&mut lv, player, click.pos, held.as_deref())
                .map_or(ItemOn::PassToDefault, ItemOn::Consumed),
            main_hand,
            || None,
        ),
        // The lever has no `useItemOn`; `AnalogLeverBlock.useWithoutItem`: one up, or down
        // while sneaking.
        Block::AnalogLever if overridden => invoke_use(ItemOn::PassToDefault, main_hand, || {
            detectors::use_lever(&mut lv, click.pos, back)
                .then_some(InteractionResult::SuccessServer)
        }),
        // `ValveHandleBlock.clicked`, its own `RightClickBlock` handler at `LOW` priority: a
        // dye recolours it, else it turns.
        b if dye::is_valve_handle(b) => {
            blocks::use_valve_handle(&mut lv, player, click.pos, b, state, held.as_deref(), back)
        }
        _ => None,
    };
    let Some(result) = result else {
        return Flow::Continue;
    };
    *event.cancellation_result = result;
    Flow::Cancel
}

/// The same two events on a client: the crank's and the lever's own use answered as Create's
/// answers on a client (`HandCrankBlock.useItemOn`, `AnalogLeverBlock.useWithoutItem`), and the
/// valve handle's `onBlockActivated`, whose turn the server decides.
pub(super) fn right_click_client(
    host: &mut dyn ClientHost,
    event: &mut RightClickBlockEvent<'_>,
) -> Flow {
    let click = event.click;
    let Some(player) = host.player(click.player) else {
        return Flow::Continue;
    };
    let Some(state) = host
        .level(host.dimension())
        .and_then(|l| l.block_state(&*host, click.pos))
    else {
        return Flow::Continue;
    };
    let Some((block, info)) = crate::glue::client_state(&*host, state) else {
        return Flow::Continue;
    };
    let held = click.stack.map(|s| s.item().name(&*host));
    let overridden = item_use_overrides::invokes_use(
        block,
        crate::glue::items::wrench::engine_held(held.as_deref()),
    );
    let result = match block {
        Block::HandCrank if overridden => crank::use_client(host, player, click.pos),
        Block::AnalogLever if overridden && click.hand == Hand::Main => {
            crate::glue::redstone::client::lever_clicked(host, click.pos, &info)
        }
        b if dye::is_valve_handle(b) => {
            answers(&*host, player, b).then_some(InteractionResult::Success)
        }
        _ => None,
    };
    let Some(result) = result else {
        return Flow::Continue;
    };
    *event.cancellation_result = result;
    Flow::Cancel
}
