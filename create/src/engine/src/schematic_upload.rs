//! A schematic sent from a client's folder to the server by the schematic table
//! (`SchematicUploadPacket`, `ClientSchematicLoader`, `ServerSchematicLoader`). The server trusts
//! nothing of it: unlike in Create, a player has one upload and a table takes one, all of it is
//! in memory until the file is whole, and what is sent too fast is refused.

use crate::schematic::{Turns, size_allowed, valid_file};
use std::collections::HashMap;
use std::time::Duration;

/// `CSchematics.maxSchematicPacketSize`.
pub const PACKET: usize = 1024;
/// `ClientSchematicLoader.PACKET_DELAY`: the ticks skipped between two packets.
pub const PACKET_DELAY: u64 = 10;
/// `CSchematics.schematicIdleTimeout`, in ticks.
pub const IDLE_TIMEOUT: u64 = 600;
/// The most uploads at once on a server: 16 MB of memory.
pub const MAX_UPLOADS: usize = 64;
/// The packets that may come ahead of the client's pace: over the 30 seconds a connection may
/// stall before the game drops it.
pub const BURST: u64 = 64;
/// A file system's longest name.
const MAX_NAME: usize = 255;

/// `SchematicUploadPacket`; `id` is the client's number for the upload.
#[derive(Debug, PartialEq, Eq)]
pub enum Message<'a> {
    Begin { id: u32, size: u64, file: &'a str },
    Write { id: u32, data: &'a [u8] },
    Finish { id: u32 },
}

impl<'a> Message<'a> {
    pub fn encode(&self) -> Vec<u8> {
        let (code, id, rest) = match self {
            Self::Begin { id, size, file } => {
                (0, id, [&size.to_le_bytes(), file.as_bytes()].concat())
            }
            Self::Write { id, data } => (1, id, data.to_vec()),
            Self::Finish { id } => (2, id, Vec::new()),
        };
        [&[code][..], &id.to_le_bytes(), &rest].concat()
    }

    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let (&code, rest) = bytes.split_first()?;
        let (id, rest) = rest.split_first_chunk()?;
        let id = u32::from_le_bytes(*id);
        match code {
            0 => {
                let (size, file) = rest.split_first_chunk()?;
                let size = u64::from_le_bytes(*size);
                let file = std::str::from_utf8(file).ok()?;
                Some(Self::Begin { id, size, file })
            }
            1 => Some(Self::Write { id, data: rest }),
            2 if rest.is_empty() => Some(Self::Finish { id }),
            _ => None,
        }
    }
}

/// The server's game time and its clock. A client keeps to its own ticks, which follow the clock
/// when the server lags and the game time under `/tick rate`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Now {
    pub tick: u64,
    pub clock: Duration,
}

/// Why an upload doesn't begin.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The player's last file waits for its turn, or was refused just now; the table has an
    /// upload; or the server has [`MAX_UPLOADS`].
    Busy,
    Name,
    Empty,
    TooLarge,
}

/// Why an upload ends early.
#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    Oversized,
    TooMuch,
    TooFast,
    Incomplete,
}

impl Fault {
    /// `ServerSchematicLoader`'s words, where it has some.
    pub fn text(&self) -> &'static str {
        match self {
            Self::Oversized => "Oversized Upload Packet received",
            Self::TooMuch => "Received more data than Expected",
            Self::TooFast => "Received data too fast",
            Self::Incomplete => "Received less data than Expected",
        }
    }
}

/// The level and position of a table.
pub type Table = (usize, [i32; 3]);

/// `SchematicUploadEntry`; `menu` is what the caller knows the player's open table by.
#[derive(Clone, Debug)]
pub struct Upload<M> {
    pub player: u128,
    pub owner: String,
    pub file: String,
    pub table: Table,
    pub menu: M,
    id: u32,
    size: u64,
    bytes: Vec<u8>,
    packets: u64,
    began: Now,
    last: u64,
    finished: bool,
}

impl<M> Upload<M> {
    /// `uploadingProgress`, in thousandths.
    pub fn progress(&self) -> u16 {
        (self.bytes.len() as u64 * 1000 / self.size) as u16
    }

    /// The whole file, once the client finished it.
    pub fn whole(&self) -> Option<&[u8]> {
        self.finished.then_some(&self.bytes)
    }

    fn timed_out(&self, tick: u64) -> bool {
        !self.finished && tick.saturating_sub(self.last) > IDLE_TIMEOUT
    }
}

/// `ServerSchematicLoader.activeUploads`.
pub struct Uploads<M> {
    active: Vec<Upload<M>>,
    /// The tick a refused player may begin again: each refusal is logged or told.
    rests: HashMap<u128, u64>,
}

impl<M> Default for Uploads<M> {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            rests: HashMap::new(),
        }
    }
}

impl<M> Uploads<M> {
    pub fn active(&self) -> &[Upload<M>] {
        &self.active
    }

    /// `handleNewUpload`. `portable` is the caller's own check of the file's name. The client
    /// dropped what it was still sending, so that upload ends.
    pub fn begin(
        &mut self,
        (player, owner): (u128, &str),
        (id, size, file): (u32, u64, &str),
        portable: impl FnOnce(&str) -> bool,
        table: Table,
        menu: M,
        now: Now,
    ) -> Result<(), Refusal> {
        self.active.retain(|u| u.player != player || u.finished);
        self.rests.retain(|_, until| *until > now.tick);
        if self.rests.contains_key(&player)
            || self.active.len() >= MAX_UPLOADS
            || (self.active.iter()).any(|u| u.player == player || u.table == table)
        {
            return Err(Refusal::Busy);
        }
        let refusal = if file.len() > MAX_NAME || !valid_file(file) || !portable(file) {
            Some(Refusal::Name)
        } else if size == 0 {
            Some(Refusal::Empty)
        } else if !size_allowed(size) {
            Some(Refusal::TooLarge)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.rest(player, now.tick);
            return Err(refusal);
        }
        self.active.push(Upload {
            player,
            owner: owner.to_owned(),
            file: file.to_owned(),
            table,
            menu,
            id,
            size,
            bytes: Vec::new(),
            packets: 0,
            began: now,
            last: now.tick,
            finished: false,
        });
        Ok(())
    }

    /// `handleWriteRequest`. A fault ends the upload and comes with its `playerSchematicId`.
    pub fn write(
        &mut self,
        player: u128,
        id: u32,
        data: &[u8],
        now: Now,
    ) -> Result<(), (String, Fault)> {
        let Some(u) = self.find(player, id) else {
            return Ok(());
        };
        u.packets += 1;
        let ticks = now.tick.saturating_sub(u.began.tick);
        let clock = now.clock.saturating_sub(u.began.clock).as_millis() as u64 / 50;
        let fault = if data.is_empty() || data.len() > PACKET {
            Fault::Oversized
        } else if u.finished || (u.bytes.len() + data.len()) as u64 > u.size {
            Fault::TooMuch
        } else if u.packets > BURST + ticks.max(clock) / PACKET_DELAY {
            Fault::TooFast
        } else {
            u.bytes.extend_from_slice(data);
            u.last = now.tick;
            return Ok(());
        };
        self.fail(player, now.tick, fault)
    }

    /// The client sent all of the file: [`Upload::whole`] from now on.
    pub fn finish(&mut self, player: u128, id: u32, now: Now) -> Result<(), (String, Fault)> {
        match self.find(player, id) {
            Some(u) if u.bytes.len() as u64 != u.size => {
                self.fail(player, now.tick, Fault::Incomplete)
            }
            Some(u) => {
                u.finished = true;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// `ServerSchematicLoader.tick`: the uploads whose client went quiet, ended.
    pub fn time_out(&mut self, tick: u64) -> Vec<Upload<M>> {
        let out: Vec<_> = self.active.extract_if(.., |u| u.timed_out(tick)).collect();
        for u in &out {
            self.rest(u.player, tick);
        }
        out
    }

    /// Ends `player`'s upload.
    pub fn end(&mut self, player: u128) -> Option<Upload<M>> {
        let i = self.active.iter().position(|u| u.player == player)?;
        Some(self.active.remove(i))
    }

    fn find(&mut self, player: u128, id: u32) -> Option<&mut Upload<M>> {
        (self.active.iter_mut()).find(|u| u.player == player && u.id == id)
    }

    fn rest(&mut self, player: u128, tick: u64) {
        self.rests.insert(player, tick + Turns::REFUSED);
    }

    fn fail(&mut self, player: u128, tick: u64, fault: Fault) -> Result<(), (String, Fault)> {
        self.rest(player, tick);
        self.end(player)
            .map_or(Ok(()), |u| Err((format!("{}/{}", u.owner, u.file), fault)))
    }
}

/// A file on its way from this client (`ClientSchematicLoader.activeUploads`).
pub struct Sender {
    pub file: String,
    id: u32,
    size: u64,
    bytes: Vec<u8>,
    sent: usize,
    wait: u64,
    begun: bool,
    written: bool,
}

impl Sender {
    /// `size` is the file's; one the server will refuse for it needs no `bytes`.
    pub fn new(id: u32, file: String, size: u64, bytes: Vec<u8>) -> Self {
        Self {
            file,
            id,
            size,
            bytes,
            sent: 0,
            wait: 0,
            begun: false,
            written: false,
        }
    }

    /// `ClientSchematicLoader.tick`: what is due now, through `send`; what that doesn't take is
    /// tried again next tick. True once all is sent.
    pub fn tick(&mut self, mut send: impl FnMut(Vec<u8>) -> bool) -> bool {
        let id = self.id;
        if !self.begun {
            let (size, file) = (self.size, self.file.as_str());
            self.begun = send(Message::Begin { id, size, file }.encode());
            return false;
        }
        if !self.written {
            if self.wait > 0 {
                self.wait -= 1;
                return false;
            }
            let rest = &self.bytes[self.sent..];
            let data = &rest[..rest.len().min(PACKET)];
            if !data.is_empty() && !send(Message::Write { id, data }.encode()) {
                return false;
            }
            self.sent += data.len();
            self.wait = PACKET_DELAY;
            self.written = data.len() < PACKET;
        }
        self.written && send(Message::Finish { id }.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: Table = (0, [1, 64, 1]);

    fn at(tick: u64) -> Now {
        Now {
            tick,
            clock: Duration::from_millis(tick * 50),
        }
    }

    fn begin(u: &mut Uploads<()>, player: u128, size: u64, tick: u64) -> Result<(), Refusal> {
        named(u, player, size, "a.nbt", tick)
    }

    fn named(
        u: &mut Uploads<()>,
        player: u128,
        size: u64,
        file: &str,
        tick: u64,
    ) -> Result<(), Refusal> {
        let table = (0, [player as i32, 64, 0]);
        u.begin(
            (player, "Alex"),
            (7, size, file),
            |_| true,
            table,
            (),
            at(tick),
        )
    }

    fn fault(result: Result<(), (String, Fault)>) -> Option<Fault> {
        result.err().map(|(_, fault)| fault)
    }

    /// Everything `sender` sends, with its tick, given to `uploads` as player 1.
    fn run(sender: &mut Sender, uploads: &mut Uploads<()>) -> Vec<(u64, usize)> {
        let mut sent = Vec::new();
        for tick in 0.. {
            let done = sender.tick(|m| {
                sent.push((tick, m.len()));
                match Message::decode(&m).unwrap() {
                    Message::Begin { id, size, file } => uploads
                        .begin((1, "Alex"), (id, size, file), |_| true, TABLE, (), at(tick))
                        .unwrap(),
                    Message::Write { id, data } => {
                        assert_eq!(fault(uploads.write(1, id, data, at(tick))), None);
                    }
                    Message::Finish { id } => {
                        assert_eq!(fault(uploads.finish(1, id, at(tick))), None);
                    }
                }
                true
            });
            if done {
                break;
            }
        }
        sent
    }

    #[test]
    fn a_file_arrives_whole_at_create_s_pace() {
        for (len, packets) in [(1, 1), (1024, 1), (2500, 3), (256_000, 250)] {
            let file: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let mut uploads = Uploads::default();
            let mut sender = Sender::new(3, "b.nbt".into(), len as u64, file.clone());
            let sent = run(&mut sender, &mut uploads);
            let writes = &sent[1..sent.len() - 1];
            assert_eq!(writes.len(), packets);
            assert!(writes.windows(2).all(|w| w[1].0 - w[0].0 == 11));
            // A last packet that is full is only known to be the last one a cycle later.
            let gap = if len % PACKET == 0 { 11 } else { 0 };
            assert_eq!(sent.last().unwrap().0 - writes.last().unwrap().0, gap);
            assert_eq!(uploads.active()[0].whole(), Some(&file[..]));
            assert_eq!(uploads.active()[0].progress(), 1000);
        }
    }

    #[test]
    fn what_the_connection_does_not_take_is_sent_again() {
        let mut sender = Sender::new(3, "b.nbt".into(), 1500, vec![5; 1500]);
        let mut got = Vec::new();
        let mut tries = 0;
        while !sender.tick(|m| {
            tries += 1;
            let taken = tries % 3 == 0;
            if taken && let Some(Message::Write { data, .. }) = Message::decode(&m) {
                got.extend_from_slice(data);
            }
            taken
        }) {}
        assert_eq!(got, [5; 1500]);
    }

    #[test]
    fn messages_survive_the_wire_and_others_are_refused() {
        for m in [
            Message::Begin {
                id: 9,
                size: u64::MAX,
                file: "日.nbt",
            },
            Message::Write {
                id: u32::MAX,
                data: &[1, 2],
            },
            Message::Finish { id: 0 },
        ] {
            assert_eq!(Message::decode(&m.encode()), Some(m));
        }
        for bad in [
            &[][..],
            &[0, 1, 1, 1],
            &[0, 1, 1, 1, 1, 5],
            &[0, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xff],
            &[2, 1, 1, 1, 1, 0],
            &[3, 1, 1, 1, 1],
        ] {
            assert_eq!(Message::decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn messages_out_of_order_do_nothing_or_end_the_upload() {
        let mut u = Uploads::default();
        assert_eq!(fault(u.write(1, 7, &[1], at(0))), None);
        assert_eq!(fault(u.finish(1, 7, at(0))), None);
        assert!(u.active().is_empty());

        begin(&mut u, 1, 2, 0).unwrap();
        // Another upload's number, and another player's.
        assert_eq!(fault(u.write(1, 8, &[1], at(0))), None);
        assert_eq!(fault(u.write(2, 7, &[1], at(0))), None);
        assert_eq!(fault(u.finish(2, 7, at(0))), None);
        assert_eq!(u.active()[0].progress(), 0);
        assert_eq!(fault(u.finish(1, 7, at(0))), Some(Fault::Incomplete));
        assert!(u.active().is_empty());

        begin(&mut u, 1, 2, 20).unwrap();
        assert_eq!(fault(u.write(1, 7, &[1, 2], at(20))), None);
        assert_eq!(u.active()[0].whole(), None);
        assert_eq!(fault(u.finish(1, 7, at(20))), None);
        assert_eq!(fault(u.write(1, 7, &[3], at(20))), Some(Fault::TooMuch));
    }

    #[test]
    fn sizes_are_held_to_the_limit_and_to_what_was_declared() {
        let mut u = Uploads::default();
        assert_eq!(begin(&mut u, 1, 0, 0), Err(Refusal::Empty));
        assert_eq!(begin(&mut u, 2, 256_001, 0), Err(Refusal::TooLarge));
        assert_eq!(begin(&mut u, 3, u64::MAX, 0), Err(Refusal::TooLarge));
        assert_eq!(begin(&mut u, 4, 256_000, 0), Ok(()));
        let full = [0; PACKET + 1];
        assert_eq!(fault(u.write(4, 7, &full[1..], at(0))), None);
        assert_eq!(fault(u.write(4, 7, &full, at(0))), Some(Fault::Oversized));
        begin(&mut u, 4, 1, 20).unwrap();
        assert_eq!(fault(u.write(4, 7, &[], at(20))), Some(Fault::Oversized));
        begin(&mut u, 4, 3, 40).unwrap();
        assert_eq!(fault(u.write(4, 7, &[0; 2], at(40))), None);
        assert_eq!(fault(u.write(4, 7, &[0; 2], at(40))), Some(Fault::TooMuch));
        assert!(u.active().is_empty());
    }

    #[test]
    fn packets_ahead_of_the_pace_end_the_upload_past_the_burst() {
        let mut u = Uploads::default();
        let mut send = |from: Now, to: Now, n: u64| {
            u.rests.clear();
            u.end(1);
            u.begin(
                (1, "Alex"),
                (7, 256_000, "a.nbt"),
                |_| true,
                TABLE,
                (),
                from,
            )
            .unwrap();
            (0..n).find_map(|_| fault(u.write(1, 7, &[1], to)))
        };
        assert_eq!(send(at(0), at(0), BURST), None);
        assert_eq!(send(at(0), at(0), BURST + 1), Some(Fault::TooFast));
        assert_eq!(send(at(0), at(100), BURST + 10), None);
        assert_eq!(send(at(0), at(100), BURST + 11), Some(Fault::TooFast));
        // A server at a tenth of its speed, and one sped up with `/tick rate`.
        for (tick, ms) in [(10, 5000), (100, 500)] {
            let to = Now {
                tick,
                clock: Duration::from_millis(ms),
            };
            assert_eq!(send(at(0), to, BURST + 10), None);
            assert_eq!(send(at(0), to, BURST + 11), Some(Fault::TooFast));
        }
    }

    #[test]
    fn a_quiet_client_times_out_but_a_whole_file_waits() {
        let mut u = Uploads::default();
        begin(&mut u, 1, 2, 0).unwrap();
        begin(&mut u, 2, 1, 0).unwrap();
        assert_eq!(fault(u.write(2, 7, &[1], at(0))), None);
        assert_eq!(fault(u.finish(2, 7, at(0))), None);
        assert_eq!(fault(u.write(1, 7, &[1], at(5))), None);
        assert!(u.time_out(5 + IDLE_TIMEOUT).is_empty());
        let out = u.time_out(6 + IDLE_TIMEOUT);
        assert_eq!(out.iter().map(|u| u.player).collect::<Vec<_>>(), [1]);
        assert!(u.time_out(1_000_000).is_empty());
        assert!(u.active()[0].whole().is_some());
    }

    #[test]
    fn a_player_s_next_upload_replaces_the_one_still_coming() {
        let mut u = Uploads::default();
        begin(&mut u, 1, 5, 0).unwrap();
        u.write(1, 7, &[1, 2], at(0)).unwrap();
        let again = |u: &mut Uploads<()>, id, size| {
            u.begin((1, "Alex"), (id, size, "b.nbt"), |_| true, TABLE, (), at(0))
        };
        assert_eq!(again(&mut u, 8, 1), Ok(()));
        assert_eq!(fault(u.write(1, 7, &[3], at(0))), None);
        assert_eq!((u.active().len(), u.active()[0].progress()), (1, 0));
        u.write(1, 8, &[1], at(0)).unwrap();
        u.finish(1, 8, at(0)).unwrap();
        assert_eq!(again(&mut u, 9, 1), Err(Refusal::Busy));
        assert_eq!(u.active()[0].whole(), Some(&[1][..]));

        u.end(1);
        assert_eq!(again(&mut u, 10, 5), Ok(()));
        assert_eq!(again(&mut u, 11, 0), Err(Refusal::Empty));
        assert!(u.active().is_empty());
    }

    #[test]
    fn a_table_has_one_upload_and_the_server_a_bounded_number() {
        let mut u = Uploads::default();
        begin(&mut u, 1, 5, 0).unwrap();
        let mut other = |table| u.begin((2, "B"), (8, 5, "b.nbt"), |_| true, table, (), at(0));
        assert_eq!(other((0, [1, 64, 0])), Err(Refusal::Busy));
        assert_eq!(other((1, [1, 64, 0])), Ok(()));
        for player in 3..=MAX_UPLOADS as u128 {
            begin(&mut u, player, 5, 0).unwrap();
        }
        assert_eq!(begin(&mut u, 1000, 5, 0), Err(Refusal::Busy));
        assert!(u.end(1).is_some() && u.end(1).is_none());
        assert_eq!(begin(&mut u, 1000, 5, 0), Ok(()));
    }

    #[test]
    fn only_plain_nbt_names_are_taken() {
        let mut u = Uploads::default();
        let long = format!("{}.nbt", "a".repeat(252));
        for (i, bad) in [
            "", "a.txt", "../a.nbt", "a/b.nbt", "a\\b.nbt", "..nbt", &long,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(named(&mut u, i as u128, 5, bad, 0), Err(Refusal::Name));
        }
        let refused = u.begin((50, "A"), (1, 5, "a.nbt"), |_| false, TABLE, (), at(0));
        assert_eq!(refused, Err(Refusal::Name));
        assert_eq!(named(&mut u, 60, 5, &long[1..], 0), Ok(()));
    }

    #[test]
    fn a_refused_player_waits_before_the_next_try() {
        let mut u = Uploads::default();
        assert_eq!(begin(&mut u, 1, 0, 100), Err(Refusal::Empty));
        assert_eq!(begin(&mut u, 1, 0, 119), Err(Refusal::Busy));
        assert_eq!(begin(&mut u, 2, 5, 119), Ok(()));
        assert_eq!(begin(&mut u, 1, 5, 120), Ok(()));
        assert_eq!(fault(u.finish(1, 7, at(121))), Some(Fault::Incomplete));
        assert_eq!(begin(&mut u, 1, 5, 140), Err(Refusal::Busy));
        assert_eq!(begin(&mut u, 1, 5, 141), Ok(()));
    }
}
