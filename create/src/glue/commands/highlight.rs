//! `/create highlight` (`HighlightCommand`, `HighlightPacket`): an outline round a block, or round
//! the one that kept the structure looked at from being assembled.

use super::{Answer, dimension, gone, loaded_pos, player, say, translated};
use crate::glue::contraptions::{bearings, glue_client::box_faces};
use crate::glue::outline::Lines;
use crate::glue::pipelines::{self, Textured};
use crate::glue::server::ServerLevel;
use crate::platform::{
    ClientHost, ClipBlock, ClipFluid, ClipOutcome, CollisionContext, CommandArgumentValue,
    CommandInvocation, PlayerRef, PrepareRenderBuffersEvent, ServerHost, SubmitCustomGeometryEvent,
};
use create_engine::glue::Glue;
use create_engine::outline::Outliner;
use std::cell::RefCell;

pub(super) const CHANNEL: &str = "create:highlight";

const COLOUR: u32 = 0xEE_EEEE;
const SHOWN: i32 = 200;

fn send(host: &mut dyn ServerHost, players: &[PlayerRef], pos: [i32; 3]) {
    let data: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
    crate::glue::net::send_to_players(host, players, CHANNEL, &data);
}

pub(super) fn run(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    if call.argument("pos").is_none() {
        return exception(host, player(call)?);
    }
    let players = match call.argument("players") {
        Some(CommandArgumentValue::Players(players)) => players.clone(),
        _ => vec![player(call)?],
    };
    let dimension = dimension(host, call)?;
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return gone();
    };
    let pos = loaded_pos(&lv, call, "pos")?;
    send(lv.host, &players, pos);
    Ok(players.len() as i32)
}

/// `highlightAssemblyExceptionFor`.
fn exception(host: &mut dyn ServerHost, player: PlayerRef) -> Answer {
    let Some(id) = player.dimension(&*host).map(|d| d.to_string()) else {
        return gone();
    };
    let Some(mut lv) = ServerLevel::new(host, &id) else {
        return gone();
    };
    let Some(position) = looked_at(&lv, player).and_then(|p| bearings::last_exception(&mut lv, p))
    else {
        say(
            lv.host,
            "Try looking at a Block that has failed to assemble a Contraption and try again.",
        );
        return Ok(0);
    };
    let Some(pos) = position else {
        say(
            lv.host,
            "Can't highlight a specific position for this issue",
        );
        return Ok(1);
    };
    if lv.is_loaded(pos) {
        send(lv.host, &[player], pos);
    } else {
        let _ = lv
            .host
            .commands()
            .failure(translated("argument.pos.unloaded"));
    }
    Ok(1)
}

/// The block `player` looks at within their reach.
fn looked_at(lv: &ServerLevel<'_>, player: PlayerRef) -> Option<[i32; 3]> {
    let host = &*lv.host;
    let me = player.entity();
    let reach = host
        .living(me)?
        .attribute_value(host, "minecraft:block_interaction_range")?;
    let (eye, look) = (me.eye_position(host)?, me.view_vector(host)?);
    let end = std::array::from_fn(|i| eye[i] + look[i] * reach);
    let context = CollisionContext::Entity(me);
    let hit = lv
        .level
        .clip(host, eye, end, ClipBlock::Outline, ClipFluid::None, context);
    match hit {
        Ok(ClipOutcome::Hit(hit)) => Some(hit.block),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// The client

#[derive(Default)]
struct Client {
    level: Option<String>,
    outline: Outliner<(), Glue>,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::default();
}

pub(super) fn received(host: &dyn ClientHost, data: &[u8]) {
    let ([x, y, z], []) = data.as_chunks::<4>() else {
        return;
    };
    let pos = [x, y, z].map(|b| i32::from_le_bytes(*b));
    let loaded = host
        .level(host.dimension())
        .is_some_and(|l| l.is_loaded(host, pos));
    if !create_engine::sane::place(pos) || !loaded {
        return;
    }
    CLIENT.with_borrow_mut(|c| {
        c.level = Some(host.dimension().to_owned());
        c.outline.show((), Glue::span(pos, pos), SHOWN);
    });
}

pub(super) fn client_tick(host: &dyn ClientHost) {
    CLIENT.with_borrow_mut(|c| {
        if c.level.as_deref().is_some_and(|l| l != host.dimension()) {
            *c = Client::default();
        }
        c.outline.tick();
    });
}

pub(super) fn client_reset() {
    CLIENT.take();
}

pub(super) fn render(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let camera = host.camera().map(|c| c.position);
    let mut faces = Vec::new();
    CLIENT.with_borrow(|c| {
        for (block, alpha) in c.outline.drawn(event.view.partial_tick) {
            box_faces(&mut faces, block, COLOUR, alpha, camera);
        }
    });
    if !faces.is_empty()
        && let Some(texture) = pipelines::resolve(host, Textured::Selection)
    {
        let _ = event.draw.pipeline_quads(texture, &faces);
    }
}

pub(super) fn prepare_render_buffers(
    host: &dyn ClientHost,
    event: &mut PrepareRenderBuffersEvent<'_>,
) {
    let Some(camera) = host.camera().map(|c| c.position) else {
        return;
    };
    let mut lines = Lines::default();
    CLIENT.with_borrow(|c| {
        for (block, alpha) in c.outline.drawn(event.view.partial_tick) {
            let bb = (
                block.min.map(f64::from),
                block.max.map(|v| f64::from(v) + 1.0),
            );
            lines.boxed(bb, camera, 1.0 / 32.0, COLOUR, alpha);
        }
    });
    lines.prepare(event);
}
