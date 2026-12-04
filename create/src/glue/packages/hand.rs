//! A package taken off a chain conveyor by hand (`ChainPackageInteractionHandler.onUse` on the
//! client, `ChainPackageInteractionPacket` taking one on the server).

use super::super::items;
use super::super::net;
use super::super::server::ServerLevel;
use super::{FRAME, MAX_CHAIN_LENGTH, SHOWN, block_of, with};
use crate::glue::names::Named as _;
use crate::platform::{
    ClientHost, CrosshairTarget, Flow, Hand, InteractionKey, InteractionKeyMappingTriggeredEvent,
    PlayerRef, ServerHost,
};
use create_engine::Block;
use create_engine::chain_conveyor::{clip_box, pick_box};

/// The client's click on a package: the conveyor, the package's place on it and its chain.
pub(super) const CHANNEL: &str = "create:chain_package";

/// `InputEvents.onClickInput` after the chain point (`riding`) passed: a postbox chooses a
/// station, a wrench, chain or frogport in the hand used does nothing more; otherwise the first
/// package whose box the look within reach + 1 enters is asked for.
pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::Use {
        return Flow::Continue;
    }
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    let name = |hand| items::held(&*host, player, hand).map(|s| s.item().name(&*host));
    if postbox_on_station(host, name(Hand::Main).as_deref()) {
        return Flow::Continue;
    }
    if matches!(
        name(event.hand).as_deref(),
        Some("create:wrench" | "minecraft:iron_chain" | "create:package_frogport")
    ) {
        return Flow::Continue;
    }
    let entity = player.entity();
    let range = host
        .living(entity)
        .and_then(|l| l.attribute_value(&*host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5)
        + 1.0;
    let (Some(from), Some([yaw, pitch])) = (entity.eye_position(&*host), entity.rotation(&*host))
    else {
        return Flow::Continue;
    };
    let look = super::riding::look(yaw, pitch);
    let to = [0, 1, 2].map(|i| from[i] + look[i] * range);
    let now = FRAME.get();
    let hit = SHOWN.with_borrow(|shown| {
        shown.iter().find_map(|(pos, s)| {
            let seconds = s.since.map_or(0.0, |since| ((now - since) / 20.0) as f32);
            s.drawn.iter().find_map(|(d, _)| {
                let (chain_pos, at) = d.now(*pos, seconds);
                let (lo, hi) = pick_box(at);
                clip_box(from, to, lo, hi).then_some((*pos, d.connection, chain_pos))
            })
        })
    });
    let Some((conveyor, connection, chain_pos)) = hit else {
        return Flow::Continue;
    };
    net::send_to_server(host, CHANNEL, &encode(conveyor, connection, chain_pos));
    Flow::Cancel
}

/// `PackagePortTargetSelectionHandler.onUse`: a postbox in the main hand on a station's block.
fn postbox_on_station(host: &dyn ClientHost, main: Option<&str>) -> bool {
    if !main.is_some_and(|i| i.starts_with("create:") && i.ends_with("_postbox")) {
        return false;
    }
    let Some(CrosshairTarget::Block { pos, .. }) = host.crosshair_target() else {
        return false;
    };
    host.level(host.dimension())
        .and_then(|l| l.block_state(host, [pos.x, pos.y, pos.z]))
        .is_some_and(|s| s.block() == super::states::key(Block::TrackStation))
}

fn encode(conveyor: [i32; 3], connection: Option<[i32; 3]>, chain_pos: f32) -> Vec<u8> {
    let mut m = Vec::with_capacity(29);
    for v in conveyor.into_iter().chain(connection.unwrap_or_default()) {
        m.extend(v.to_le_bytes());
    }
    m.extend(chain_pos.to_le_bytes());
    m.push(u8::from(connection.is_some()));
    m
}

fn decode(data: &[u8]) -> Option<([i32; 3], Option<[i32; 3]>, f32)> {
    let (ints, rest) = data.split_first_chunk::<24>()?;
    let (pos, rest) = rest.split_first_chunk::<4>()?;
    let v = |i: usize| {
        i32::from_le_bytes([
            ints[i * 4],
            ints[i * 4 + 1],
            ints[i * 4 + 2],
            ints[i * 4 + 3],
        ])
    };
    let connection = match rest.first()? {
        0 => None,
        _ => Some([v(3), v(4), v(5)]),
    };
    Some(([v(0), v(1), v(2)], connection, f32::from_le_bytes(*pos)))
}

/// `ChainPackageInteractionPacket.applySettings` taking a package, after
/// `BlockEntityConfigurationPacket.handle`'s checks (`maxRange`: the longest chain and 16): the
/// nearest package goes to an empty main hand, or else back into the inventory.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((pos, connection, chain_pos)) = decode(data) else {
        return;
    };
    let Some(dimension) = net::configurable(&*host, player, pos, MAX_CHAIN_LENGTH + 16.0) else {
        return;
    };
    let dim = {
        let Some(lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        if block_of(lv.block(pos)) != Some(Block::ChainConveyor) {
            return;
        }
        lv.dim
    };
    let Some(parcel) = with(dim, |pk| pk.chains.take(pos, connection, chain_pos)) else {
        return;
    };
    let stack = parcel.stack;
    if items::held(&*host, player, Hand::Main).is_none()
        && items::set_held(host, player, Hand::Main, Some(stack.clone()))
    {
        return;
    }
    items::give_back(host, player, stack);
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn a_click_keeps_its_conveyor_chain_and_place() {
        for (k, p) in [(None, 12.5), (Some([-3, 1, 7]), 0.25)] {
            assert_eq!(
                decode(&encode([4, -60, 9], k, p)),
                Some(([4, -60, 9], k, p))
            );
        }
        assert_eq!(decode(&[0; 28]), None);
    }
}
