//! Create's network messages: one play payload, `create:net`, both ways. Each message carries
//! the name of the feature's channel (`create:depot`, `create:kinetics`...) and its bytes, so
//! the engine's encoders keep their channels and the glue declares one payload.
//!
//! A send the connection cannot take now (backpressure) waits in an outbox, per player in the
//! order sent, and goes first at the next level tick. Create sends through the connection and has
//! no such queue, so its bounds are the port's own: past [`MAX_WAITING`] bytes for a player, or
//! [`MAX_WAITING_ALL`] for everyone, the biggest backlog's stream can't be kept in order, so that
//! player is disconnected and what waited for them is dropped. A send of a whole state
//! (`send_latest_to_players`) replaces the one of the same state still waiting.

use super::subsystem::Subsystem;
use crate::platform::{
    ClientHost, HandlerThread, Host, IPayloadContext, IPayloadHandler, PayloadBytes,
    PayloadDirection, PayloadHandleError, PayloadId, PayloadSendError, PayloadWork, PlayerRef,
    Registrar, ServerHost, Text,
    wire::{Reader, Writer},
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// The one payload's id.
pub const PAYLOAD: &str = "create:net";

/// Its schema version: bump when a message's layout changes or one side needs an answer an older one does not give.
const VERSION: &str = "10";

/// The largest message body.
const MAX_BODY: usize = 1 << 20;

fn id() -> PayloadId {
    PayloadId(PAYLOAD.to_owned())
}

/// The payload, none for a body over `MAX_BODY`: the receiver refuses it, so it is not sent.
fn encode(channel: &str, data: &[u8]) -> Option<PayloadBytes> {
    if data.len() > MAX_BODY {
        crate::create_log!(
            "[create] a message of {} bytes on {channel} is too large to send",
            data.len()
        );
        return None;
    }
    let mut w = Writer::new();
    w.limit(MAX_BODY + 4096);
    w.put_str(channel);
    w.put_len(data.len());
    w.put_bytes(data);
    w.error().is_none().then(|| PayloadBytes(w.into_bytes()))
}

pub(super) fn decode(bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut r = Reader::new(bytes);
    let channel: String = r.take().ok()?;
    let len = r.take_len(1).ok()?;
    if len > MAX_BODY {
        return None;
    }
    let data = r.take_bytes(len).ok()?.to_vec();
    r.rest().is_empty().then_some((channel, data))
}

/// Either side's receiver. The game runs one main-thread payload handler a frame or server tick.
/// A client keeps every packet behind it waiting, so one that draws fewer frames a second than it
/// is sent messages falls behind until it times out (#1007); on a server the player's other packets
/// overtake the second message of a tick. Work handed over from the network thread runs on the main
/// thread too, at the message's place among the other packets, as much at once as has come.
struct Receiver(&'static [&'static dyn Subsystem]);

/// A message on its way to the main thread.
struct Arrived(&'static [&'static dyn Subsystem], PayloadBytes);

impl IPayloadHandler for Receiver {
    fn handle(
        &self,
        payload: PayloadBytes,
        cx: &mut dyn IPayloadContext,
    ) -> Result<(), PayloadHandleError> {
        cx.enqueue_work(Arc::new(Arrived(self.0, payload)))
            .map(|_| ())
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))
    }
}

/// The most of a player's messages that run in one server tick: the rest wait for the next ticks,
/// in order, so a client that sends many at once can't hold up the server.
const MOST_A_TICK: usize = 8;

/// The most messages that may wait for one player; past it the player is disconnected.
const MOST_WAITING: usize = 512;

/// A player's messages in this tick.
#[derive(Default)]
struct Received {
    ran: usize,
    waiting: VecDeque<(String, Vec<u8>)>,
}

thread_local! {
    static RECEIVED: RefCell<HashMap<u128, Received>> = RefCell::new(HashMap::new());
}

/// Whether `player`'s message runs now; it waits otherwise. An error for one too many waiting.
fn admit(player: u128, message: (String, Vec<u8>)) -> Result<Option<(String, Vec<u8>)>, String> {
    RECEIVED.with_borrow_mut(|r| {
        let p = r.entry(player).or_default();
        if p.waiting.is_empty() && p.ran < MOST_A_TICK {
            p.ran += 1;
            Ok(Some(message))
        } else if p.waiting.len() < MOST_WAITING {
            p.waiting.push_back(message);
            Ok(None)
        } else {
            Err("too many create:net messages".into())
        }
    })
}

/// A new server tick: runs what waits, up to [`MOST_A_TICK`] for each player still there.
fn run_waiting(there: impl Fn(u128) -> bool, mut run: impl FnMut(u128, &str, &[u8])) {
    let players: Vec<u128> = RECEIVED.with_borrow_mut(|r| {
        r.retain(|uuid, p| {
            p.ran = 0;
            !p.waiting.is_empty() && there(*uuid)
        });
        r.keys().copied().collect()
    });
    for uuid in players {
        let next = || {
            RECEIVED.with_borrow_mut(|r| {
                let p = r.get_mut(&uuid).filter(|p| p.ran < MOST_A_TICK)?;
                let message = p.waiting.pop_front()?;
                p.ran += 1;
                Some(message)
            })
        };
        while let Some((channel, data)) = next() {
            run(uuid, &channel, &data);
        }
    }
}

/// The server tick starts.
pub fn begin_tick(host: &mut dyn ServerHost, systems: &[&dyn Subsystem]) {
    if RECEIVED.with_borrow(HashMap::is_empty) {
        return;
    }
    let present: Vec<u128> = RECEIVED.with_borrow(|r| {
        let there = |uuid: &&u128| host.player(**uuid).is_some();
        r.keys().filter(there).copied().collect()
    });
    run_waiting(
        |uuid| present.contains(&uuid),
        |uuid, channel, data| {
            if let Some(player) = host.player(uuid) {
                let _ = systems
                    .iter()
                    .any(|s| s.client_message(host, player, channel, data));
            }
        },
    );
}

/// Hands each message to the subsystem that owns its channel.
impl PayloadWork for Arrived {
    fn run(&self, cx: &mut dyn IPayloadContext) -> Result<(), String> {
        let (channel, data) = decode(&self.1.0).ok_or("malformed create:net message")?;
        if cx.flow() == PayloadDirection::ToServer {
            let player = cx.player().map_err(|e| format!("{e:?}"))?;
            let host = cx.server_host().map_err(|e| format!("{e:?}"))?;
            if super::world::is_open()
                && let Some((channel, data)) = admit(player.uuid(), (channel, data))?
            {
                let _ = (self.0.iter()).any(|s| s.client_message(host, player, &channel, &data));
            }
        } else {
            let host = cx.client_host().map_err(|e| format!("{e:?}"))?;
            if channel == super::nearby::CHANNEL {
                super::nearby::server_message(self.0, &data);
            } else {
                let _ = (self.0.iter()).any(|s| s.server_message(host, &channel, &data));
            }
        }
        Ok(())
    }
}

/// Declares `create:net` with its two receivers.
pub fn register(r: &mut dyn Registrar, systems: &'static [&'static dyn Subsystem]) {
    r.payload_handlers()
        .registrar(VERSION)
        .executes_on(HandlerThread::Network)
        .play_bidirectional(id(), Arc::new(Receiver(systems)), None);
    r.client_payload_handlers().register_on(
        &id(),
        HandlerThread::Network,
        Arc::new(Receiver(systems)),
    );
}

/// The most bytes that may wait for one player: four of the largest message (`MAX_BODY`, the
/// 1 MiB of vanilla's custom payload), so a client a few full messages behind catches up, while
/// one that stopped reading costs the server a bounded amount for as long as it stays.
const MAX_WAITING: usize = 4 * MAX_BODY;

/// The most bytes that may wait for everyone: eight players at the cap. Past it, backlogs are
/// building server-wide and the biggest goes first.
const MAX_WAITING_ALL: usize = 8 * MAX_WAITING;

/// A send waiting for its player's connection: its bytes and the key of the whole state it
/// carries, if any (the channel and the sender's key, joined); both none once a later send of
/// the same state replaced it.
struct Waiting {
    bytes: Option<PayloadBytes>,
    state: Option<Vec<u8>>,
}

impl Waiting {
    /// What it holds, the slot included.
    fn held(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.bytes.as_ref().map_or(0, |b| b.0.len())
            + self.state.as_ref().map_or(0, Vec::len)
    }
}

/// What waits for one player, oldest first, with all it holds and the place of the latest send
/// of each state. Places count every send queued, so the front's is `head`.
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Waiting>,
    head: usize,
    bytes: usize,
    latest: HashMap<Vec<u8>, usize>,
}

impl Queue {
    fn push(&mut self, bytes: PayloadBytes, state: Option<Vec<u8>>) {
        if let Some(key) = &state {
            let place = self.head + self.waiting.len();
            if let Some(old) = self.latest.insert(key.clone(), place) {
                let old = &mut self.waiting[old - self.head];
                let before = old.held();
                old.bytes = None;
                old.state = None;
                self.bytes -= before - old.held();
            }
        }
        let w = Waiting {
            bytes: Some(bytes),
            state,
        };
        self.bytes += w.held();
        self.waiting.push_back(w);
    }

    /// The oldest send still live, the replaced ones before it dropped.
    fn front(&mut self) -> Option<&PayloadBytes> {
        while self.waiting.front().is_some_and(|w| w.bytes.is_none()) {
            self.pop();
        }
        self.waiting.front().and_then(|w| w.bytes.as_ref())
    }

    fn pop(&mut self) {
        let Some(w) = self.waiting.pop_front() else {
            return;
        };
        if let Some(key) = &w.state
            && self.latest.get(key) == Some(&self.head)
        {
            self.latest.remove(key);
        }
        self.head += 1;
        self.bytes -= w.held();
    }
}

thread_local! {
    /// What waits for each player.
    static OUTBOX: RefCell<HashMap<u128, Queue>> = RefCell::new(HashMap::new());
}

/// Whether the connection took `bytes`. A player who left, or a client without Create, just
/// misses it.
fn try_send(host: &mut dyn ServerHost, player: PlayerRef, bytes: &PayloadBytes) -> bool {
    let sent = player.send_payload(host, &id(), PayloadBytes(bytes.0.clone()));
    !matches!(sent, Err(PayloadSendError::Backpressure))
}

fn send(host: &mut dyn ServerHost, player: PlayerRef, bytes: PayloadBytes, state: Option<Vec<u8>>) {
    let key = player.uuid();
    let waiting = OUTBOX.with_borrow(|o| o.get(&key).is_some_and(|q| !q.waiting.is_empty()));
    if !waiting && try_send(host, player, &bytes) {
        return;
    }
    OUTBOX.with_borrow_mut(|o| o.entry(key).or_default().push(bytes, state));
    trim(host);
}

/// Disconnects players, the biggest backlog first, and drops what waited for them, until each
/// backlog is within `MAX_WAITING` and all within `MAX_WAITING_ALL`. A player who can't be
/// disconnected (the single-player owner) keeps theirs, and it leaves the total: their
/// connection is local, so only their own memory is at stake.
fn trim(host: &mut dyn ServerHost) {
    let mut kept: Vec<u128> = Vec::new();
    loop {
        let biggest = OUTBOX.with_borrow(|o| {
            let rest = || o.iter().filter(|(k, _)| !kept.contains(k));
            let total: usize = rest().map(|(_, q)| q.bytes).sum();
            rest()
                .max_by_key(|(_, q)| q.bytes)
                .filter(|(_, q)| q.bytes > MAX_WAITING || total > MAX_WAITING_ALL)
                .map(|(&k, _)| k)
        });
        let Some(uuid) = biggest else {
            return;
        };
        let reason = Text::literal("Create: the connection fell too far behind the server");
        let disconnected = host
            .player(uuid)
            .is_some_and(|p| p.disconnect(host, reason).unwrap_or(false));
        if disconnected {
            let dropped = OUTBOX.with_borrow_mut(|o| o.remove(&uuid).map_or(0, |q| q.bytes));
            crate::create_log!("[create] {dropped} bytes waited for {uuid:032x}: disconnected");
        } else {
            kept.push(uuid);
        }
    }
}

/// Sends `data` on `channel` to `player`'s client, after whatever already waits for them.
pub fn send_to_player(host: &mut dyn ServerHost, player: PlayerRef, channel: &str, data: &[u8]) {
    if let Some(bytes) = encode(channel, data) {
        send(host, player, bytes, None);
    }
}

/// Sends `data` on `channel` to each of `players`.
pub fn send_to_players(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    channel: &str,
    data: &[u8],
) {
    let Some(bytes) = encode(channel, data) else {
        return;
    };
    for &p in players {
        send(host, p, PayloadBytes(bytes.0.clone()), None);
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
    let Some(bytes) = encode(channel, data) else {
        return;
    };
    for &p in players {
        let bytes = PayloadBytes(bytes.0.clone());
        send(host, p, bytes, Some(state.clone()));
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
        while let Some(bytes) = queue.front() {
            if !try_send(host, player, bytes) {
                return true;
            }
            queue.pop();
        }
        false
    });
    OUTBOX.with_borrow_mut(|o| {
        // Sends made while flushing queued behind what was waiting.
        for (k, q) in std::mem::take(o) {
            let queue = outbox.entry(k).or_default();
            for w in q.waiting {
                if let Some(bytes) = w.bytes {
                    queue.push(bytes, w.state);
                }
            }
        }
        *o = outbox;
    });
}

/// `player` joined: what waits for them was for the client they had before.
pub fn joined(player: u128) {
    OUTBOX.with_borrow_mut(|o| o.remove(&player));
    RECEIVED.with_borrow_mut(|r| r.remove(&player));
}

/// Forgets what waits (the world closed).
pub fn clear() {
    OUTBOX.with_borrow_mut(HashMap::clear);
    RECEIVED.with_borrow_mut(HashMap::clear);
}

/// Sends `data` on `channel` to the server, from the client. False when it was not taken.
pub fn send_to_server(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    encode(channel, data).is_some_and(|bytes| host.send_payload_to_server(&id(), bytes).is_ok())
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
    reaches(host, player, pos, max_range)
}

/// The player's level, when the block at `pos` is loaded there and its box within the player's
/// block reach and `max_range` more of its eyes (`canInteractWithBlock`).
pub fn reaches(
    host: &dyn ServerHost,
    player: PlayerRef,
    pos: [i32; 3],
    max_range: f64,
) -> Option<String> {
    let dimension = player.dimension(host)?.to_string();
    if !host.level(&dimension)?.is_loaded(host, pos) {
        return None;
    }
    within_reach(host, player, pos, max_range).then_some(dimension)
}

/// `Player.canInteractWithBlock`: the block's box within the player's block reach and `max_range`
/// more of its eyes.
pub fn within_reach(host: &dyn Host, player: PlayerRef, pos: [i32; 3], max_range: f64) -> bool {
    let entity = player.entity();
    let range = host
        .living(entity)
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5)
        + max_range;
    let Some(eye) = entity.eye_position(host) else {
        return false;
    };
    let d: f64 = (0..3)
        .map(|i| {
            let lo = f64::from(pos[i]);
            let c = eye[i].clamp(lo, lo + 1.0);
            (eye[i] - c).powi(2)
        })
        .sum();
    d < range * range
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_players_messages_beyond_a_ticks_share_wait_in_order() {
        clear();
        let message = |n: u8| (CHANNEL_FOR_TESTS.to_owned(), vec![n]);
        let ran: Vec<u8> = (0..20)
            .filter_map(|n| admit(1, message(n)).unwrap())
            .map(|(_, d)| d[0])
            .collect();
        assert_eq!(ran, (0..8).collect::<Vec<_>>());
        assert_eq!(admit(2, message(0)).unwrap(), Some(message(0)));
        let mut later = Vec::new();
        for _ in 0..2 {
            run_waiting(|_| true, |p, _, d| later.push((p, d[0])));
        }
        let expected: Vec<_> = (8..20).map(|n| (1, n)).collect();
        assert_eq!(later, expected);
        // The last tick ran four of them: four more run at once, then they wait again.
        for n in 20..24 {
            assert_eq!(admit(1, message(n)).unwrap(), Some(message(n)));
        }
        assert_eq!(admit(1, message(24)).unwrap(), None);
        run_waiting(|_| true, |_, _, _| {});
        assert_eq!(admit(1, message(25)).unwrap(), Some(message(25)));
        // Past what may wait, the player is refused; one who left is forgotten.
        for n in 0..MOST_A_TICK + MOST_WAITING {
            let _ = admit(3, message(n as u8)).unwrap();
        }
        assert!(admit(3, message(0)).is_err());
        run_waiting(|p| p != 3, |p, _, _| assert_ne!(p, 3));
        assert!(RECEIVED.with_borrow(|r| !r.contains_key(&3)));
        clear();
    }

    const CHANNEL_FOR_TESTS: &str = "create:test";
    use crate::platform::__private::game::{BackendMutRefOf, BackendRefOf};
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{
        Backend, BackendMut, BackendMutRef, BackendRef, Host, PayloadAccepted, PayloadBundle,
        TextFormError,
    };

    /// The players' connections: together they take `room` more bytes, then push back. `owner`
    /// can't be disconnected, as the single-player owner.
    struct Link {
        players: Vec<PlayerRef>,
        owner: Option<u128>,
        room: usize,
        delivered: Vec<(u128, String, Vec<u8>)>,
        disconnected: Vec<u128>,
    }

    crate::platform::__mod_api_impl_host_areas!(Link, except(players));
    crate::platform::__mod_api_impl_server_host_areas!(Link);
    crate::platform::__mod_api_impl_backend_areas!(Link, except(player_world));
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
            self.players.iter().copied().find(|p| p.uuid() == uuid)
        }
    }
    impl PlayerWorldBackend for Link {
        fn player_dimension(&self, _: PlayerRef) -> Option<crate::platform::Identifier> {
            None
        }
    }
    impl PayloadsBackendMut for Link {
        fn player_send_payload(
            &mut self,
            player: PlayerRef,
            id: &PayloadId,
            bytes: PayloadBytes,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            assert_eq!(id.0, PAYLOAD);
            if bytes.0.len() > self.room {
                return Err(PayloadSendError::Backpressure);
            }
            self.room -= bytes.0.len();
            let (channel, data) = decode(&bytes.0).unwrap();
            self.delivered.push((player.uuid(), channel, data));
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
        fn player_disconnect(&mut self, player: PlayerRef, _: Text) -> Result<bool, TextFormError> {
            if self.owner == Some(player.uuid()) {
                return Ok(false);
            }
            self.disconnected.push(player.uuid());
            Ok(true)
        }
    }

    /// Connections for players 1 to `n` that take nothing yet.
    fn stalled(n: u128) -> Link {
        clear();
        let mut fixture = FakeHost::new();
        for uuid in 1..=n {
            fixture.join(uuid, uuid as u32);
        }
        Link {
            players: (1..=n).map(|uuid| fixture.player(uuid).unwrap()).collect(),
            owner: None,
            room: 0,
            delivered: Vec::new(),
            disconnected: Vec::new(),
        }
    }

    /// 64 KiB: sixty-four of them waiting, with their channel and slots, pass `MAX_WAITING`.
    static CHUNK: [u8; 64 * 1024] = [7; 64 * 1024];

    fn bytes_to(host: &Link, uuid: u128) -> usize {
        host.delivered
            .iter()
            .filter(|(to, _, _)| *to == uuid)
            .map(|(_, _, d)| d.len())
            .sum()
    }

    #[test]
    fn a_client_that_stops_reading_is_disconnected_and_its_backlog_stays_under_the_cap() {
        let mut host = stalled(1);
        let player = host.players[0];
        for _ in 0..96 {
            send_to_player(&mut host, player, "create:depot", &CHUNK);
        }
        assert_eq!(host.disconnected, [1]);
        host.room = usize::MAX;
        flush(&mut host);
        // What came after the disconnect, until the connection closes.
        assert_eq!(bytes_to(&host, 1), 32 * CHUNK.len());
    }

    #[test]
    fn a_new_connection_gets_none_of_the_old_ones_backlog() {
        let mut host = stalled(2);
        let players = host.players.clone();
        for &p in &players {
            send_to_player(&mut host, p, "create:depot", &[1]);
        }
        crate::joined(&mut host, 1);
        host.room = usize::MAX;
        send_to_player(&mut host, players[0], "create:depot", &[2]);
        flush(&mut host);
        assert_eq!(
            host.delivered,
            [
                (1, "create:depot".to_owned(), vec![2]),
                (2, "create:depot".to_owned(), vec![1]),
            ]
        );
    }

    #[test]
    fn the_owner_who_cant_be_disconnected_keeps_their_backlog() {
        let mut host = stalled(1);
        host.owner = Some(1);
        let player = host.players[0];
        for _ in 0..96 {
            send_to_player(&mut host, player, "create:depot", &CHUNK);
        }
        host.room = usize::MAX;
        flush(&mut host);
        assert_eq!(bytes_to(&host, 1), 96 * CHUNK.len());
        assert!(host.disconnected.is_empty());
    }

    #[test]
    fn past_the_total_cap_the_biggest_backlog_is_dropped() {
        let mut host = stalled(10);
        let players = host.players.clone();
        // 62 chunks for player 1, then 56 for each of players 2 to 10: the 512th chunk, the
        // second to player 10, passes `MAX_WAITING_ALL` with every backlog under `MAX_WAITING`.
        for (k, &p) in players.iter().enumerate() {
            let chunks = if k == 0 { 62 } else { 56 };
            for _ in 0..chunks {
                send_to_player(&mut host, p, "create:depot", &CHUNK);
            }
        }
        assert_eq!(host.disconnected, [1]);
        host.room = usize::MAX;
        flush(&mut host);
        assert_eq!(bytes_to(&host, 1), 0);
        for uuid in 2..=10 {
            assert_eq!(bytes_to(&host, uuid), 56 * CHUNK.len());
        }
    }

    #[test]
    fn a_whole_state_replaces_its_send_still_waiting_and_the_rest_keeps_its_order() {
        let mut host = stalled(1);
        let players = [host.players[0]];
        send_to_player(&mut host, players[0], "create:depot", &[1]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[10]);
        send_latest_to_players(&mut host, &players, "create:train", &[6], &[20]);
        send_to_player(&mut host, players[0], "create:depot", &[2]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[11]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[12]);
        host.room = usize::MAX;
        flush(&mut host);
        let sent = |channel: &str, data: u8| (1, channel.to_owned(), vec![data]);
        assert_eq!(
            host.delivered,
            [
                sent("create:depot", 1),
                sent("create:train", 20),
                sent("create:depot", 2),
                sent("create:train", 12),
            ]
        );
        assert!(host.disconnected.is_empty());
    }

    #[test]
    fn messages_keep_their_channel_and_bytes() {
        let bytes = encode("create:depot", &[1, 2, 3]).unwrap();
        assert_eq!(
            decode(&bytes.0),
            Some(("create:depot".to_owned(), vec![1, 2, 3]))
        );
        assert_eq!(decode(&[0xff]), None);
    }

    #[test]
    fn a_body_over_the_limit_is_not_sent() {
        let mut host = stalled(1);
        host.room = usize::MAX;
        let players = host.players.clone();
        let whole = vec![7; MAX_BODY];
        let over = vec![7; MAX_BODY + 1];
        send_to_player(&mut host, players[0], "create:a", &over);
        send_to_players(&mut host, &players, "create:a", &over);
        send_latest_to_players(&mut host, &players, "create:a", &[1], &over);
        send_to_player(&mut host, players[0], "create:b", &whole);
        flush(&mut host);
        assert!(host.delivered == [(1, "create:b".to_owned(), whole)]);
    }

    /// `BlockEntityConfigurationPacket.handle` refuses an adventure player; a question is anyone's.
    #[test]
    fn a_settings_message_counts_by_mode_and_reach() {
        use crate::platform::GameMode;
        crate::glue::deployer_clicks::run(
            "glue::net::tests::a_settings_message_counts_by_mode_and_reach",
            &[],
            &[],
            |s| {
                const PLAYER: u128 = crate::glue::deployer_clicks::PLAYER;
                s.act(PLAYER, None);
                let player = s.player(PLAYER).unwrap();
                for (mode, may) in [
                    (GameMode::Survival, true),
                    (GameMode::Creative, true),
                    (GameMode::Adventure, false),
                    (GameMode::Spectator, false),
                ] {
                    s.set_game_mode(PLAYER, mode);
                    if mode == GameMode::Spectator {
                        s.spectators = vec![player.entity()];
                    }
                    assert_eq!(configurable(s, player, [20, 0, 0], 20.0).is_some(), may);
                    assert!(reaches(s, player, [20, 0, 0], 20.0).is_some(), "{mode:?}");
                    assert!(reaches(s, player, [30, 0, 0], 20.0).is_none(), "{mode:?}");
                }
            },
        );
    }
}
