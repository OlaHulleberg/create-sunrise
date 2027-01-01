//! Joining two chain conveyors with chains (`ChainConveyorConnectionHandler`). The client keeps
//! the first one clicked, shows each tick what a click on the second would do, with why not or
//! what it costs, and asks the server for the join, which looks again.

use super::{CHAINS, net};
use crate::glue::config;
use crate::glue::items::{self, creative, sneaking};
use crate::glue::names::Named as _;
use crate::glue::outline::{Shown, Thick, thick_lines};
use crate::glue::overlay;
use crate::platform::{
    ClientHost, CrosshairTarget, DrawContext, Flow, Hand, Host, InteractionKey,
    InteractionKeyMappingTriggeredEvent, ItemStack, PlayerRef, SoundPlay, SoundSource,
    SubmitCustomGeometryEvent, Tag, Text, text::TextStyle,
};
use create_engine::Block;
use create_engine::chain_preview::{Joining, chains, joining, rings};
use create_engine::track_preview::{INVALID, VALID};
use std::cell::RefCell;

type Pos = [i32; 3];

/// Client to server: a conveyor and the offset from it to the one to join it to
/// (`ChainConveyorConnectionPacket` with `connect`), or to itself: it was chosen as the first,
/// the player's arm swings.
pub(super) const CONNECT: &str = "create:chain_connect";

const CHAIN: &str = "minecraft:iron_chain";
const WHITE: u32 = 0xFF_FFFF;

#[derive(Default)]
struct Preview {
    /// `firstPos`, and whether its level is still the client's (`firstDim`).
    first: Option<(Pos, bool)>,
    /// `chain_connect`, `chain_connect_to` and `chain_connect_line`.
    from: Thick,
    to: Thick,
    between: Thick,
    cost: Vec<(ItemStack, bool)>,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::default();
}

/// The client's level is another.
pub(super) fn client_reset() {
    PREVIEW.with_borrow_mut(|p| {
        *p = Preview {
            first: p.first.map(|(pos, _)| (pos, false)),
            ..Preview::default()
        };
    });
}

fn is_chain(host: &dyn Host, stack: &ItemStack) -> bool {
    stack.item().name(host) == CHAIN
}

fn say(host: &mut dyn ClientHost, key: &str, color: Option<&str>) {
    let mut style = TextStyle::default();
    style.color = color.map(str::to_owned);
    let line = Text::translate(key, Vec::new()).with_style(style);
    let _ = host.set_overlay_message(line, false);
}

/// The chains `player` has, None in creative (`getChainsFromInventory` counting).
pub(super) fn chains_of(host: &dyn Host, player: PlayerRef) -> Option<u32> {
    let held = || items::payable(host, player, |s| is_chain(host, s));
    (!creative(host, player)).then(|| held().iter().map(|(_, s)| s.count()).sum())
}

fn is_conveyor(host: &dyn ClientHost, pos: Pos) -> bool {
    host.level(host.dimension())
        .and_then(|l| l.block_state(host, pos))
        .and_then(|s| crate::glue::client_state(host, s))
        .is_some_and(|(b, _)| b == Block::ChainConveyor)
}

/// The connections of the conveyor at `pos`, none when there is no such block.
fn connections(host: &dyn ClientHost, pos: Pos) -> Option<Vec<Pos>> {
    if !is_conveyor(host, pos) {
        return None;
    }
    let level = host.level(host.dimension())?;
    let data = host.block_entity(level, pos).and_then(|e| e.data(host));
    Some(match data.as_ref().and_then(|d| d.get(&CHAINS.into())) {
        Some(Tag::IntArray(v)) => v.as_chunks::<3>().0.to_vec(),
        _ => Vec::new(),
    })
}

/// `validateAndConnect` between the first conveyor and the one at `pos`.
fn join(host: &dyn ClientHost, player: PlayerRef, first: Pos, pos: Pos) -> Joining {
    joining(
        [0, 1, 2].map(|i| pos[i].wrapping_sub(first[i])),
        connections(host, pos).as_deref(),
        is_conveyor(host, first),
        chains_of(host, player),
        &config::told(),
    )
}

fn send(host: &mut dyn ClientHost, pos: Pos, to: Pos) {
    let mut m = Vec::with_capacity(24);
    for v in pos.into_iter().chain([0, 1, 2].map(|i| to[i] - pos[i])) {
        m.extend(v.to_le_bytes());
    }
    net::send_to_server(host, CONNECT, &m);
}

/// `onItemUsedOnBlock` on the client: a conveyor clicked with chains by a player who may build.
pub(super) fn clicked(host: &mut dyn ClientHost, player: PlayerRef, pos: Pos) {
    let full = connections(host, pos)
        .is_some_and(|c| c.len() >= config::told().max_chain_conveyor_connections as usize);
    if full {
        let key = "create.chain_conveyor.cannot_add_more_connections";
        say(host, key, Some("red"));
        return;
    }
    let first = PREVIEW.with_borrow_mut(|p| p.first.take_if(|(_, here)| *here));
    let Some((first, _)) = first else {
        PREVIEW.with_borrow_mut(|p| p.first = Some((pos, true)));
        send(host, pos, pos);
        return;
    };
    let joined = if sneaking(host, player) {
        say(host, "create.chain_conveyor.selection_cleared", None);
        false
    } else if pos == first {
        false
    } else {
        let refused = join(host, player, first, pos).refused;
        if let Some(why) = refused {
            say(host, why, Some("red"));
        }
        refused.is_none()
    };
    let at = pos.map(|v| f64::from(v) + 0.5);
    if joined {
        send(host, first, pos);
        let _ = host.set_overlay_message(Text::literal(""), false);
        let sound = SoundPlay::at("minecraft:block.chain.place", SoundSource::Blocks, at);
        let _ = host.play_local_sound(&sound.with_pitch(0.8), 0);
    } else {
        for (id, volume, pitch) in create_engine::sound::DENY {
            let sound = SoundPlay::at(id, SoundSource::Players, at);
            let _ = host.play_local_sound(&sound.with_volume(volume).with_pitch(pitch), 0);
        }
    }
}

/// `onRightClick`: chains used while sneaking or on another block give up the first conveyor.
pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::Use || PREVIEW.with_borrow(|p| p.first.is_none()) {
        return Flow::Continue;
    }
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    let missed = match host.crosshair_target() {
        Some(CrosshairTarget::Block { pos, .. }) => !is_conveyor(host, [pos.x, pos.y, pos.z]),
        _ => false,
    };
    if !items::held(host, player, Hand::Main).is_some_and(|s| is_chain(host, &s))
        || !(missed || sneaking(host, player))
    {
        return Flow::Continue;
    }
    PREVIEW.with_borrow_mut(|p| p.first = None);
    say(host, "create.chain_conveyor.selection_cleared", None);
    Flow::Cancel
}

/// `ChainConveyorConnectionHandler.clientTick`.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let first = PREVIEW.with_borrow_mut(|p| {
        for lines in [&mut p.from, &mut p.to, &mut p.between] {
            Shown::tick(lines);
        }
        p.cost.clear();
        p.first
    });
    let (Some((first, here)), Some(player)) = (first, host.local_player()) else {
        return;
    };
    if !here || !is_conveyor(host, first) {
        PREVIEW.with_borrow_mut(|p| p.first = None);
        say(host, "create.chain_conveyor.selection_cleared", None);
        return;
    }
    let Some(stack) = [Hand::Main, Hand::Off]
        .into_iter()
        .filter_map(|h| items::held(host, player, h))
        .find(|s| is_chain(host, s))
    else {
        return;
    };
    let second = match host.crosshair_target() {
        Some(CrosshairTarget::Block { pos, .. }) => Some([pos.x, pos.y, pos.z]),
        _ => None,
    }
    .filter(|p| is_conveyor(host, *p));
    let Some(second) = second.filter(|p| *p != first) else {
        if second.is_some() {
            say(host, "create.chain_conveyor.select_second", None);
        }
        PREVIEW.with_borrow_mut(|p| p.from = Shown::new((rings(first), WHITE)));
        return;
    };
    let join = join(host, player, first, second);
    let color = match join.refused {
        None => {
            let key = "create.chain_conveyor.valid_connection";
            say(host, key, Some("green"));
            VALID
        }
        Some(why) => {
            say(host, why, Some("red"));
            INVALID
        }
    };
    PREVIEW.with_borrow_mut(|p| {
        if let Some(cost) = join.cost {
            p.cost = overlay::required(&stack, cost.cast_signed(), join.refused.is_none());
        }
        p.from = Shown::new((rings(first), color));
        p.to = Shown::new((rings(second), color));
        p.between = Shown::new((chains(first, second), color));
    });
}

pub(super) fn submit_custom_geometry(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
) {
    PREVIEW.with_borrow(|p| thick_lines(host, event, [&p.from, &p.to, &p.between]));
}

/// `BlueprintOverlayRenderer.displayChainRequirements`.
pub(super) fn render_gui_post(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    if !overlay::covered(host) {
        PREVIEW.with_borrow(|p| overlay::requirements(draw, &p.cost));
    }
}
