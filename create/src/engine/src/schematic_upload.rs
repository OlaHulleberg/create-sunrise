//! A schematic sent from a client's folder to the server by the schematic table
//! (`SchematicUploadPacket`, `ClientSchematicLoader`, `ServerSchematicLoader`). The server trusts
//! nothing of it: unlike in Create, a player has one upload and a table takes one, and all of it is
//! in memory until the file is whole.

use crate::config::Server;
use crate::schematic::{size_allowed, valid_file};

/// `ClientSchematicLoader.PACKET_DELAY`: the ticks skipped between two packets.
pub const PACKET_DELAY: u64 = 10;
/// The most of a file in one message, whatever `maxSchematicPacketSize` allows: the game takes 32,767 bytes from a
/// client, with the port's own framing in them.
const MOST_SENT: usize = 32_000;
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

/// Why an upload doesn't begin.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The table has another player's upload.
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
    Incomplete,
}

impl Fault {
    /// `ServerSchematicLoader`'s words, where it has some.
    pub fn text(&self) -> &'static str {
        match self {
            Self::Oversized => "Oversized Upload Packet received",
            Self::TooMuch => "Received more data than Expected",
            Self::Incomplete => "Received less data than Expected",
        }
    }
}

/// The level and position of a table.
pub type Table = (usize, [i32; 3]);

/// `SchematicUploadEntry`.
#[derive(Clone, Debug)]
pub struct Upload {
    pub player: u128,
    pub owner: String,
    pub file: String,
    pub table: Table,
    id: u32,
    size: u64,
    bytes: Vec<u8>,
    /// The first [`Uploads::time_out`] since the client was last heard.
    quiet_since: Option<u64>,
    finished: bool,
}

impl Upload {
    /// `uploadingProgress`, in thousandths.
    pub fn progress(&self) -> u16 {
        (self.bytes.len() as u64 * 1000 / self.size) as u16
    }

    /// The whole file, once the client finished it.
    pub fn whole(&self) -> Option<&[u8]> {
        self.finished.then_some(&self.bytes)
    }

    fn timed_out(&mut self, tick: u64, idle: u64) -> bool {
        let since = *self.quiet_since.get_or_insert(tick);
        !self.finished && tick.saturating_sub(since) > idle
    }
}

/// `ServerSchematicLoader.activeUploads`.
#[derive(Default)]
pub struct Uploads {
    active: Vec<Upload>,
}

impl Uploads {
    pub fn active(&self) -> &[Upload] {
        &self.active
    }

    /// `handleNewUpload`. `portable` is the caller's own check of the file's name. The client
    /// dropped what it was still sending, so that upload ends; a whole file still waiting for its
    /// table is replaced only by an upload that begins.
    pub fn begin(
        &mut self,
        (player, owner): (u128, &str),
        (id, size, file): (u32, u64, &str),
        portable: impl FnOnce(&str) -> bool,
        table: Table,
        rules: &Server,
    ) -> Result<(), Refusal> {
        self.active.retain(|u| u.player != player || u.finished);
        if (self.active.iter()).any(|u| u.player != player && u.table == table) {
            return Err(Refusal::Busy);
        }
        if file.len() > MAX_NAME || !valid_file(file) || !portable(file) {
            return Err(Refusal::Name);
        }
        if size == 0 {
            return Err(Refusal::Empty);
        }
        if !size_allowed(size, rules.max_total_schematic_size) {
            return Err(Refusal::TooLarge);
        }
        self.end(player);
        self.active.push(Upload {
            player,
            owner: owner.to_owned(),
            file: file.to_owned(),
            table,
            id,
            size,
            bytes: Vec::new(),
            quiet_since: None,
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
        rules: &Server,
    ) -> Result<(), (String, Fault)> {
        let Some(u) = self.find(player, id) else {
            return Ok(());
        };
        let fault = if data.is_empty() || data.len() > rules.max_schematic_packet_size as usize {
            Fault::Oversized
        } else if u.finished || (u.bytes.len() + data.len()) as u64 > u.size {
            Fault::TooMuch
        } else {
            u.bytes.extend_from_slice(data);
            u.quiet_since = None;
            return Ok(());
        };
        self.fail(player, fault)
    }

    /// The client sent all of the file: [`Upload::whole`] from now on.
    pub fn finish(&mut self, player: u128, id: u32) -> Result<(), (String, Fault)> {
        match self.find(player, id) {
            Some(u) if u.bytes.len() as u64 != u.size => self.fail(player, Fault::Incomplete),
            Some(u) => {
                u.finished = true;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// `ServerSchematicLoader.tick`: the uploads whose client went quiet, ended.
    pub fn time_out(&mut self, tick: u64, rules: &Server) -> Vec<Upload> {
        self.active
            .extract_if(.., |u| {
                u.timed_out(tick, rules.schematic_idle_timeout as u64)
            })
            .collect()
    }

    /// Ends `player`'s upload.
    pub fn end(&mut self, player: u128) -> Option<Upload> {
        let i = self.active.iter().position(|u| u.player == player)?;
        Some(self.active.remove(i))
    }

    fn find(&mut self, player: u128, id: u32) -> Option<&mut Upload> {
        (self.active.iter_mut()).find(|u| u.player == player && u.id == id)
    }

    fn fail(&mut self, player: u128, fault: Fault) -> Result<(), (String, Fault)> {
        self.end(player)
            .map_or(Ok(()), |u| Err((format!("{}/{}", u.owner, u.file), fault)))
    }
}

/// A file on its way from this client (`ClientSchematicLoader.activeUploads`).
pub struct Sender {
    pub file: String,
    id: u32,
    bytes: Vec<u8>,
    sent: usize,
    wait: u64,
    begun: bool,
    written: bool,
}

impl Sender {
    pub fn new(id: u32, file: String, bytes: Vec<u8>) -> Self {
        Self {
            file,
            id,
            bytes,
            sent: 0,
            wait: 0,
            begun: false,
            written: false,
        }
    }

    /// `ClientSchematicLoader.tick`: what is due now, through `send`; what that doesn't take is
    /// tried again next tick. True once all is sent.
    pub fn tick(&mut self, rules: &Server, mut send: impl FnMut(Vec<u8>) -> bool) -> bool {
        let id = self.id;
        if !self.begun {
            let (size, file) = (self.bytes.len() as u64, self.file.as_str());
            self.begun = send(Message::Begin { id, size, file }.encode());
            return false;
        }
        if !self.written {
            if self.wait > 0 {
                self.wait -= 1;
                return false;
            }
            let rest = &self.bytes[self.sent..];
            let packet = (rules.max_schematic_packet_size as usize).min(MOST_SENT);
            let data = &rest[..rest.len().min(packet)];
            if !data.is_empty() && !send(Message::Write { id, data }.encode()) {
                return false;
            }
            self.sent += data.len();
            self.wait = PACKET_DELAY;
            self.written = data.len() < packet;
        }
        self.written && send(Message::Finish { id }.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: Table = (0, [1, 64, 1]);

    fn begin(u: &mut Uploads, player: u128, size: u64) -> Result<(), Refusal> {
        named(u, player, size, "a.nbt")
    }

    fn named(u: &mut Uploads, player: u128, size: u64, file: &str) -> Result<(), Refusal> {
        let table = (0, [player as i32, 64, 0]);
        u.begin(
            (player, "Alex"),
            (7, size, file),
            |_| true,
            table,
            &crate::config::Server::default(),
        )
    }

    fn fault(result: Result<(), (String, Fault)>) -> Option<Fault> {
        result.err().map(|(_, fault)| fault)
    }

    /// Everything `sender` sends, with its tick, given to `uploads` as player 1.
    fn run(sender: &mut Sender, uploads: &mut Uploads) -> Vec<(u64, usize)> {
        let mut sent = Vec::new();
        for tick in 0.. {
            let done = sender.tick(&Server::default(), |m| {
                sent.push((tick, m.len()));
                match Message::decode(&m).unwrap() {
                    Message::Begin { id, size, file } => uploads
                        .begin(
                            (1, "Alex"),
                            (id, size, file),
                            |_| true,
                            TABLE,
                            &crate::config::Server::default(),
                        )
                        .unwrap(),
                    Message::Write { id, data } => {
                        assert_eq!(
                            fault(uploads.write(1, id, data, &crate::config::Server::default())),
                            None
                        );
                    }
                    Message::Finish { id } => {
                        assert_eq!(fault(uploads.finish(1, id)), None);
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
            let mut sender = Sender::new(3, "b.nbt".into(), file.clone());
            let sent = run(&mut sender, &mut uploads);
            let writes = &sent[1..sent.len() - 1];
            assert_eq!(writes.len(), packets);
            assert!(writes.windows(2).all(|w| w[1].0 - w[0].0 == 11));
            // A last packet that is full is only known to be the last one a cycle later.
            let gap = if len % 1024 == 0 { 11 } else { 0 };
            assert_eq!(sent.last().unwrap().0 - writes.last().unwrap().0, gap);
            assert_eq!(uploads.active()[0].whole(), Some(&file[..]));
            assert_eq!(uploads.active()[0].progress(), 1000);
        }
    }

    #[test]
    fn what_the_connection_does_not_take_is_sent_again() {
        let mut sender = Sender::new(3, "b.nbt".into(), vec![5; 1500]);
        let mut got = Vec::new();
        let mut tries = 0;
        while !sender.tick(&crate::config::Server::default(), |m| {
            tries += 1;
            let taken = tries % 3 == 0;
            if taken && let Some(Message::Write { data, .. }) = Message::decode(&m) {
                got.extend_from_slice(data);
            }
            taken
        }) {}
        assert_eq!(got, [5; 1500]);
    }

    /// The largest `maxSchematicPacketSize` still leaves room for the framing around the file's bytes.
    #[test]
    fn a_packet_of_the_largest_size_can_be_sent() {
        let rules = Server {
            max_schematic_packet_size: 32767,
            ..Server::default()
        };
        let mut sender = Sender::new(3, "b.nbt".into(), vec![5; 70_000]);
        let (mut most, mut got) = (0, 0);
        while !sender.tick(&rules, |m| {
            most = most.max(m.len());
            if let Some(Message::Write { data, .. }) = Message::decode(&m) {
                got += data.len();
            }
            true
        }) {}
        assert_eq!(got, 70_000);
        assert!(most + 64 <= 32_767, "{most}");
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
        assert_eq!(
            fault(u.write(1, 7, &[1], &crate::config::Server::default())),
            None
        );
        assert_eq!(fault(u.finish(1, 7)), None);
        assert!(u.active().is_empty());

        begin(&mut u, 1, 2).unwrap();
        // Another upload's number, and another player's.
        assert_eq!(
            fault(u.write(1, 8, &[1], &crate::config::Server::default())),
            None
        );
        assert_eq!(
            fault(u.write(2, 7, &[1], &crate::config::Server::default())),
            None
        );
        assert_eq!(fault(u.finish(2, 7)), None);
        assert_eq!(u.active()[0].progress(), 0);
        assert_eq!(fault(u.finish(1, 7)), Some(Fault::Incomplete));
        assert!(u.active().is_empty());

        begin(&mut u, 1, 2).unwrap();
        assert_eq!(
            fault(u.write(1, 7, &[1, 2], &crate::config::Server::default())),
            None
        );
        assert_eq!(u.active()[0].whole(), None);
        assert_eq!(fault(u.finish(1, 7)), None);
        assert_eq!(
            fault(u.write(1, 7, &[3], &crate::config::Server::default())),
            Some(Fault::TooMuch)
        );
    }

    #[test]
    fn sizes_are_held_to_the_limit_and_to_what_was_declared() {
        let mut u = Uploads::default();
        assert_eq!(begin(&mut u, 1, 0), Err(Refusal::Empty));
        assert_eq!(begin(&mut u, 2, 256_001), Err(Refusal::TooLarge));
        assert_eq!(begin(&mut u, 3, u64::MAX), Err(Refusal::TooLarge));
        assert_eq!(begin(&mut u, 4, 256_000), Ok(()));
        let full = [0; 1024 + 1];
        assert_eq!(
            fault(u.write(4, 7, &full[1..], &crate::config::Server::default())),
            None
        );
        assert_eq!(
            fault(u.write(4, 7, &full, &crate::config::Server::default())),
            Some(Fault::Oversized)
        );
        begin(&mut u, 4, 1).unwrap();
        assert_eq!(
            fault(u.write(4, 7, &[], &crate::config::Server::default())),
            Some(Fault::Oversized)
        );
        begin(&mut u, 4, 3).unwrap();
        assert_eq!(
            fault(u.write(4, 7, &[0; 2], &crate::config::Server::default())),
            None
        );
        assert_eq!(
            fault(u.write(4, 7, &[0; 2], &crate::config::Server::default())),
            Some(Fault::TooMuch)
        );
        assert!(u.active().is_empty());
    }

    #[test]
    fn a_quiet_client_times_out_but_a_whole_file_waits() {
        let mut u = Uploads::default();
        begin(&mut u, 1, 2).unwrap();
        begin(&mut u, 2, 1).unwrap();
        u.write(2, 7, &[1], &crate::config::Server::default())
            .unwrap();
        u.finish(2, 7).unwrap();
        assert!(
            u.time_out(0, &Server::default()).is_empty()
                && u.time_out(600, &Server::default()).is_empty()
        );
        u.write(1, 7, &[1], &crate::config::Server::default())
            .unwrap();
        assert!(
            u.time_out(700, &Server::default()).is_empty()
                && u.time_out(700 + 600, &Server::default()).is_empty()
        );
        let out = u.time_out(701 + 600, &Server::default());
        assert_eq!(out.iter().map(|u| u.player).collect::<Vec<_>>(), [1]);
        assert!(u.time_out(1_000_000, &Server::default()).is_empty());
        assert!(u.active()[0].whole().is_some());
    }

    #[test]
    fn a_player_s_next_upload_replaces_the_last() {
        let mut u = Uploads::default();
        let again = |u: &mut Uploads, id, size, x| {
            u.begin(
                (1, "A"),
                (id, size, "b.nbt"),
                |_| true,
                (0, [x, 64, 0]),
                &crate::config::Server::default(),
            )
        };
        again(&mut u, 7, 5, 1).unwrap();
        u.write(1, 7, &[1, 2], &crate::config::Server::default())
            .unwrap();
        assert_eq!(again(&mut u, 8, 1, 1), Ok(()));
        assert_eq!(
            fault(u.write(1, 7, &[3], &crate::config::Server::default())),
            None
        );
        assert_eq!((u.active().len(), u.active()[0].progress()), (1, 0));

        // A whole one, only once the next begins.
        u.write(1, 8, &[1], &crate::config::Server::default())
            .unwrap();
        u.finish(1, 8).unwrap();
        begin(&mut u, 2, 5).unwrap();
        assert_eq!(again(&mut u, 9, 0, 1), Err(Refusal::Empty));
        assert_eq!(again(&mut u, 9, 5, 2), Err(Refusal::Busy));
        assert_eq!(u.active()[0].whole(), Some(&[1][..]));
        assert_eq!(again(&mut u, 9, 5, 3), Ok(()));
        assert!(u.active().len() == 2 && u.active()[1].table == (0, [3, 64, 0]));
        assert_eq!(u.active()[1].whole(), None);

        assert_eq!(again(&mut u, 10, 0, 3), Err(Refusal::Empty));
        assert!(u.active().iter().all(|u| u.player == 2));
    }

    #[test]
    fn a_table_has_one_upload() {
        let mut u = Uploads::default();
        begin(&mut u, 1, 5).unwrap();
        let other = |u: &mut Uploads, table| {
            u.begin(
                (2, "B"),
                (8, 5, "b.nbt"),
                |_| true,
                table,
                &crate::config::Server::default(),
            )
        };
        assert_eq!(other(&mut u, (0, [1, 64, 0])), Err(Refusal::Busy));
        assert_eq!(other(&mut u, (1, [1, 64, 0])), Ok(()));
        assert!(u.end(1).is_some() && u.end(1).is_none());
        assert_eq!(other(&mut u, (0, [1, 64, 0])), Ok(()));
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
            assert_eq!(named(&mut u, i as u128, 5, bad), Err(Refusal::Name));
        }
        let refused = u.begin(
            (50, "A"),
            (1, 5, "a.nbt"),
            |_| false,
            TABLE,
            &crate::config::Server::default(),
        );
        assert_eq!(refused, Err(Refusal::Name));
        assert_eq!(named(&mut u, 60, 5, &long[1..]), Ok(()));
    }
}
