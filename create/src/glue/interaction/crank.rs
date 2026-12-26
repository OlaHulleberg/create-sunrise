//! Hand cranks turned by hand: their block's own use (`HandCrankBlock.useItemOn`), on the server,
//! invoked both by the game's use of the block and by `ItemUseOverrides` for a click the game
//! would give to the held item (`item_use_overrides`), on the server and on the client alike.

use super::super::items;
use super::super::server::ServerLevel;
use super::super::states;
use super::super::world::with_world;
use super::item_use_overrides;
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockPart, ClientHost, HostSide, InteractionResult, PlayerRef, Registrar, UseItemOnEvent,
};
use create_engine::Block;

pub(super) fn register(r: &mut dyn Registrar) {
    states::block_part(r, Block::HandCrank, Crank);
}

/// The part a hand crank carries.
struct Crank;

#[crate::platform::sunrise_part]
impl BlockPart for Crank {
    /// `HandCrankBlock.useItemOn`, the game's own use of the block.
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let player = host.player(click.player)?;
                return use_client(host, player, click.pos);
            }
        };
        let player = crate::glue::clicker(host, click)?;
        let held = click.stack.map(|s| s.item().name(&*host));
        let mut lv = ServerLevel::new(host, click.dimension.key().id())?;
        use_crank(&mut lv, player, click.pos, held.as_deref())
    }
}

/// `HandCrankBlock.useItemOn` on a client: `SUCCESS` for anyone but a spectator; the turn shows
/// at once (`HandCrankBlockEntity.turn`).
pub(super) fn use_client(
    host: &mut dyn ClientHost,
    player: PlayerRef,
    pos: [i32; 3],
) -> Option<InteractionResult> {
    if !item_use_overrides::answers(&*host, player, Block::HandCrank) {
        return None;
    }
    crate::glue::sources::handles::cranked(pos);
    Some(InteractionResult::Success)
}

/// `HandCrankBlock.useItemOn`: the crank turns for 10 ticks, backwards while sneaking, and
/// tires the player (`crankHungerMultiplier` 0.01 per RPM, and never for an extendo grip).
/// `InteractionResult::Success`, or None when the crank's use does not answer (a spectator's
/// pass, whose `useWithoutItem` is the plain block's).
pub(super) fn use_crank(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    held: Option<&str>,
) -> Option<InteractionResult> {
    if !item_use_overrides::answers(&*lv.host, player, Block::HandCrank) {
        return None;
    }
    let back = items::sneaking(&*lv.host, player);
    let dim = lv.dim;
    crate::glue::kinetics::refresh_sequencer_signals(lv);
    if with_world(|w| w.turn_crank(dim, pos, back)) != Some(true) {
        return None;
    }
    // `if (!stack.is(AllItems.EXTENDO_GRIP.get())) player.causeFoodExhaustion(...)`.
    if held != Some("create:extendo_grip") && !items::creative(&*lv.host, player) {
        let hunger = config::rules().crank_hunger_multiplier;
        player.add_exhaustion(lv.host, create_engine::parts::CRANK_RPM * hunger);
    }
    // `HandCrankBlock.useItemOn`: turned on an empty stomach.
    if player.food(&*lv.host).is_some_and(|f| f.level == 0) {
        crate::glue::advancements::award(lv.host, player, "hand_crank_000");
    }
    crate::glue::persist::publish(lv);
    Some(InteractionResult::Success)
}
