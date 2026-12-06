//! Create's network messages: one play payload, `create:net`, both ways. Each message carries
//! the name of the feature's channel (`create:depot`, `create:kinetics`...) and its bytes, so
//! the engine's encoders keep their channels and the glue declares one payload.
//!
//! A send the connection cannot take now (backpressure) waits in an outbox, per player in the
//! order sent, and goes first at the next level tick. Create sends through the connection and has
//! no such queue, so its bound is the port's own: past [`MAX_WAITING`] bytes the player's stream
//! is broken, so their client is disconnected and what waited is dropped; joining again, it
//! learns the world as any new client does. A send of a whole state (`send_latest_to_players`)
//! replaces the one of the same state still waiting.

use super::subsystem::Subsystem;
use crate::platform::{
    ClientHost, IPayloadContext, IPayloadHandler, PayloadBytes, PayloadHandleError, PayloadId,
    PayloadSendError, PlayerRef, Registrar, ServerHost, Text,
    wire::{Reader, Writer},
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// The one payload's id.
pub const PAYLOAD: &str = "create:net";

/// Its schema version: bump when a message's layout changes.
const VERSION: &str = "1";

/// The largest message body.
const MAX_BODY: usize = 1 << 20;

fn id() -> PayloadId {
    PayloadId(PAYLOAD.to_owned())
}

fn encode(channel: &str, data: &[u8]) -> PayloadBytes {
    let mut w = Writer::new();
    w.limit(MAX_BODY + 4096);
    w.put_str(channel);
    if data.len() <= MAX_BODY {
        w.put_len(data.len());
        w.put_bytes(data);
    }
    // Within the limit by construction: a channel name and at most `MAX_BODY` bytes.
    PayloadBytes(if w.error().is_none() {
        w.into_bytes()
    } else {
        Vec::new()
    })
}

fn decode(bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut r = Reader::new(bytes);
    let channel: String = r.take().ok()?;
    let len = r.take_len(1).ok()?;
    if len > MAX_BODY {
        return None;
    }
    let data = r.take_bytes(len).ok()?.to_vec();
    r.rest().is_empty().then_some((channel, data))
}

/// The server's receiver: hands each message to the subsystem that owns its channel.
struct FromClient(&'static [&'static dyn Subsystem]);

impl IPayloadHandler for FromClient {
    fn handle(
        &self,
        payload: PayloadBytes,
        cx: &mut dyn IPayloadContext,
    ) -> Result<(), PayloadHandleError> {
        let Some((channel, data)) = decode(&payload.0) else {
            return Err(PayloadHandleError::Failed(
                "malformed create:net message".into(),
            ));
        };
        let player = cx
            .player()
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))?;
        let host = cx
            .server_host()
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))?;
        if super::world::is_open() {
            for s in self.0 {
                if s.client_message(host, player, &channel, &data) {
                    break;
                }
            }
        }
        Ok(())
    }
}

/// The client's receiver.
struct FromServer(&'static [&'static dyn Subsystem]);

impl IPayloadHandler for FromServer {
    fn handle(
        &self,
        payload: PayloadBytes,
        cx: &mut dyn IPayloadContext,
    ) -> Result<(), PayloadHandleError> {
        let Some((channel, data)) = decode(&payload.0) else {
            return Err(PayloadHandleError::Failed(
                "malformed create:net message".into(),
            ));
        };
        let host = cx
            .client_host()
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))?;
        for s in self.0 {
            if s.server_message(host, &channel, &data) {
                break;
            }
        }
        Ok(())
    }
}

/// Declares `create:net` with its two receivers.
pub fn register(r: &mut dyn Registrar, systems: &'static [&'static dyn Subsystem]) {
    r.payload_handlers().registrar(VERSION).play_bidirectional(
        id(),
        Arc::new(FromClient(systems)),
        Some(Arc::new(FromServer(systems))),
    );
}

/// The most bytes that may wait for one player: four of the largest message (`MAX_BODY`, the
/// 1 MiB of vanilla's custom payload), so a client a few full messages behind catches up, while
/// one that stopped reading costs the server a bounded amount for as long as it stays.
const MAX_WAITING: usize = 4 * MAX_BODY;

/// A send waiting for its player's connection, with the state it carries whole, if any: the
/// channel and the sender's key, joined.
struct Waiting {
    bytes: PayloadBytes,
    state: Option<Vec<u8>>,
}

/// What waits for one player, oldest first, and its size.
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Waiting>,
    bytes: usize,
}

impl Queue {
    fn push(&mut self, w: Waiting) {
        if let Some(state) = &w.state {
            let bytes = &mut self.bytes;
            self.waiting.retain(|old| {
                let stale = old.state.as_ref() == Some(state);
                if stale {
                    *bytes -= old.bytes.0.len();
                }
                !stale
            });
        }
        self.bytes += w.bytes.0.len();
        self.waiting.push_back(w);
    }
}

thread_local! {
    /// What waits for each player.
    static OUTBOX: RefCell<HashMap<u128, Queue>> = RefCell::new(HashMap::new());
}

fn try_send(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    bytes: PayloadBytes,
) -> Result<(), PayloadBytes> {
    let kept = PayloadBytes(bytes.0.clone());
    match player.send_payload(host, &id(), bytes) {
        Err(PayloadSendError::Backpressure) => Err(kept),
        // A player who left, or a client without Create, just misses it.
        _ => Ok(()),
    }
}

fn send(host: &mut dyn ServerHost, player: PlayerRef, w: Waiting) {
    let key = player.uuid();
    let waiting = OUTBOX.with_borrow(|o| o.get(&key).is_some_and(|q| !q.waiting.is_empty()));
    let w = if waiting {
        w
    } else {
        match try_send(host, player, w.bytes) {
            Ok(()) => return,
            Err(bytes) => Waiting { bytes, ..w },
        }
    };
    let over = OUTBOX.with_borrow_mut(|o| {
        let q = o.entry(key).or_default();
        q.push(w);
        (q.bytes > MAX_WAITING).then(|| o.remove(&key).map_or(0, |q| q.bytes))
    });
    if let Some(dropped) = over {
        // The single-player owner can't be disconnected: their client goes on without it.
        let reason = Text::literal("Create: the connection fell too far behind the server");
        let disconnected = player.disconnect(host, reason).unwrap_or(false);
        crate::create_log!(
            "[create] {dropped} bytes waited for {key:032x}: dropped (disconnected: {disconnected})"
        );
    }
}

/// Sends `data` on `channel` to `player`'s client, after whatever already waits for them.
pub fn send_to_player(host: &mut dyn ServerHost, player: PlayerRef, channel: &str, data: &[u8]) {
    let bytes = encode(channel, data);
    send(host, player, Waiting { bytes, state: None });
}

/// Sends `data` on `channel` to each of `players`.
pub fn send_to_players(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    channel: &str,
    data: &[u8],
) {
    for &p in players {
        send_to_player(host, p, channel, data);
    }
}

/// Sends `data`, the whole of the state `key` names on `channel`, to each of `players`: an
/// earlier send of that state still waiting for one of them is dropped, as this one replaces it.
pub fn send_latest_to_players(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    channel: &str,
    key: &[u8],
    data: &[u8],
) {
    let state = [channel.as_bytes(), &[0], key].concat();
    for &p in players {
        let bytes = encode(channel, data);
        let state = Some(state.clone());
        send(host, p, Waiting { bytes, state });
    }
}

/// Sends what waits, in order, as far as each connection takes it.
pub fn flush(host: &mut dyn ServerHost) {
    if OUTBOX.with_borrow(HashMap::is_empty) {
        return;
    }
    let mut outbox = OUTBOX.with_borrow_mut(std::mem::take);
    outbox.retain(|&uuid, queue| {
        let Some(player) = host.player(uuid) else {
            return false;
        };
        while let Some(Waiting { bytes, state }) = queue.waiting.pop_front() {
            let len = bytes.0.len();
            if let Err(bytes) = try_send(host, player, bytes) {
                queue.waiting.push_front(Waiting { bytes, state });
                return true;
            }
            queue.bytes -= len;
        }
        false
    });
    OUTBOX.with_borrow_mut(|o| {
        // Sends made while flushing queued behind what was waiting.
        for (k, q) in std::mem::take(o) {
            let queue = outbox.entry(k).or_default();
            for w in q.waiting {
                queue.push(w);
            }
        }
        *o = outbox;
    });
}

/// Forgets what waits (the world closed).
pub fn clear() {
    OUTBOX.with_borrow_mut(HashMap::clear);
}

/// Sends `data` on `channel` to the server, from the client. False when it was not taken.
pub fn send_to_server(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    host.send_payload_to_server(&id(), encode(channel, data))
        .is_ok()
}

/// `BlockEntityConfigurationPacket.handle`'s checks on a client's message naming the block at
/// `pos`: not a spectator or an adventure player, the block loaded, and its box within the
/// player's block reach and `max_range` more of its eyes (`canInteractWithBlock`). The player's
/// level.
pub fn configurable(
    host: &dyn ServerHost,
    player: PlayerRef,
    pos: [i32; 3],
    max_range: f64,
) -> Option<String> {
    if player.is_spectator(host) != Some(false) || player.may_build(host) != Some(true) {
        return None;
    }
    let dimension = player.dimension(host)?.to_string();
    if !host.level(&dimension)?.is_loaded(host, pos) {
        return None;
    }
    let entity = player.entity();
    let range = host
        .living(entity)
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5)
        + max_range;
    let eye = entity.eye_position(host)?;
    let d: f64 = (0..3)
        .map(|i| {
            let lo = f64::from(pos[i]);
            let c = eye[i].clamp(lo, lo + 1.0);
            (eye[i] - c).powi(2)
        })
        .sum();
    (d < range * range).then_some(dimension)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::__private::game::{BackendMutRefOf, BackendRefOf};
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{
        Backend, BackendMut, BackendMutRef, BackendRef, Host, PayloadAccepted, PayloadBundle,
        TextFormError,
    };

    /// One player's connection: it takes `room` more bytes, then pushes back.
    struct Link {
        player: PlayerRef,
        room: usize,
        delivered: Vec<(String, Vec<u8>)>,
        disconnects: u32,
    }

    crate::platform::__mod_api_impl_host_areas!(Link, except(players));
    crate::platform::__mod_api_impl_server_host_areas!(Link);
    crate::platform::__mod_api_impl_backend_areas!(Link);
    crate::platform::__mod_api_impl_backend_mut_areas!(Link, except(payloads, player_session));
    impl Host for Link {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl ServerHost for Link {
        fn backend_mut(&mut self) -> Option<BackendMutRef<'_>> {
            Some(BackendMutRef::of(self))
        }
    }
    impl Backend for Link {}
    impl BackendMut for Link {}
    impl PlayersHost for Link {
        fn player(&self, uuid: u128) -> Option<PlayerRef> {
            (uuid == self.player.uuid()).then_some(self.player)
        }
    }
    impl PayloadsBackendMut for Link {
        fn player_send_payload(
            &mut self,
            _: PlayerRef,
            id: &PayloadId,
            bytes: PayloadBytes,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            assert_eq!(id.0, PAYLOAD);
            if bytes.0.len() > self.room {
                return Err(PayloadSendError::Backpressure);
            }
            self.room -= bytes.0.len();
            self.delivered.push(decode(&bytes.0).unwrap());
            Ok(PayloadAccepted::Queued)
        }
        fn player_send_bundled_payloads(
            &mut self,
            _: PlayerRef,
            _: &PayloadBundle,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            Err(PayloadSendError::Disconnected)
        }
    }
    impl PlayerSessionBackendMut for Link {
        fn player_disconnect(&mut self, _: PlayerRef, _: Text) -> Result<bool, TextFormError> {
            self.disconnects += 1;
            Ok(true)
        }
    }

    /// A connection that takes nothing yet.
    fn stalled() -> Link {
        clear();
        let mut fixture = FakeHost::new();
        fixture.join(1, 1);
        Link {
            player: fixture.player(1).unwrap(),
            room: 0,
            delivered: Vec::new(),
            disconnects: 0,
        }
    }

    #[test]
    fn a_client_that_stops_reading_is_disconnected_and_its_backlog_stays_under_the_cap() {
        let mut host = stalled();
        let player = host.player;
        let chunk = vec![7; 64 * 1024];
        for _ in 0..3 * MAX_WAITING / 2 / chunk.len() {
            send_to_player(&mut host, player, "create:depot", &chunk);
        }
        assert_eq!(host.disconnects, 1);
        host.room = usize::MAX;
        flush(&mut host);
        let delivered: usize = host.delivered.iter().map(|(_, d)| d.len()).sum();
        assert!(
            delivered > 0 && delivered <= MAX_WAITING,
            "{delivered} bytes waited"
        );
    }

    #[test]
    fn a_whole_state_replaces_its_send_still_waiting_and_the_rest_keeps_its_order() {
        let mut host = stalled();
        let players = [host.player];
        send_to_player(&mut host, players[0], "create:depot", &[1]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[10]);
        send_latest_to_players(&mut host, &players, "create:train", &[6], &[20]);
        send_to_player(&mut host, players[0], "create:depot", &[2]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[11]);
        host.room = usize::MAX;
        flush(&mut host);
        let sent = |channel: &str, data: u8| (channel.to_owned(), vec![data]);
        assert_eq!(
            host.delivered,
            [
                sent("create:depot", 1),
                sent("create:train", 20),
                sent("create:depot", 2),
                sent("create:train", 11),
            ]
        );
        assert_eq!(host.disconnects, 0);
    }

    #[test]
    fn messages_keep_their_channel_and_bytes() {
        let bytes = encode("create:depot", &[1, 2, 3]);
        assert_eq!(
            decode(&bytes.0),
            Some(("create:depot".to_owned(), vec![1, 2, 3]))
        );
        assert_eq!(decode(&[0xff]), None);
    }
}
