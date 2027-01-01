//! What of Create for Java's railway file (`RailwaySavedData`, `create_tracks.dat`) only the file
//! has: the stations of its `RailGraphs`, and where in it each train is ([`crate::java_train`]).
//! Tracks, signals, observers and every point's track are in their blocks too, and the port works out
//! graphs and signal groups itself.
//!
//! The file is walked as bytes and its graphs and trains are passed over: a tree of them would take
//! up to a hundred times the memory.

use crate::schematic::Nbt;
use crate::track::is_material_id;
use std::collections::BTreeMap;
use std::ops::Range;

/// A station's point (`GlobalStation.write`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Station {
    /// What trains know it by (`TrackEdgePoint.id`).
    pub id: Option<u128>,
    /// Its level's place in [`Railway::levels`].
    pub level: i32,
    pub pos: [i32; 3],
    pub name: String,
    /// It is in assembly mode.
    pub assembling: bool,
    pub ports: Vec<Port>,
}

/// A postbox joined to a station (`GlobalPackagePort`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub pos: [i32; 3],
    pub address: String,
    /// The buffer has news the postbox hasn't seen.
    pub primed: bool,
    /// Its `ItemStackHandler`, in NBT's network form.
    pub buffer: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Railway {
    /// `DimensionPalette`.
    pub levels: Vec<String>,
    levels_named: usize,
    pub stations: Vec<Station>,
    /// Postboxes whose buffer was too large to read.
    pub too_large: usize,
    /// The bytes of each train, a compound's payload.
    pub trains: Vec<Range<usize>>,
    /// How many more trains there are than are read.
    pub more_trains: usize,
    /// The game that wrote it.
    pub version: Option<i32>,
}

impl Railway {
    /// The level of a station (`DimensionPalette.decode`), none for one that can't be.
    pub fn level(&self, station: &Station) -> Option<&str> {
        self.level_at(station.level)
    }

    /// The level numbered `level`.
    pub fn level_at(&self, level: i32) -> Option<&str> {
        let i = usize::try_from(level).unwrap_or(usize::MAX);
        if (LEVELS..self.levels_named).contains(&i) {
            return None;
        }
        let id = self.levels.get(i);
        let id = id.map_or("minecraft:overworld", String::as_str);
        is_material_id(id).then_some(id)
    }
}

/// The most stations that are read, postboxes of a station, and trains.
const MOST: usize = 1 << 16;
/// The most levels.
const LEVELS: usize = 1 << 10;
/// The most characters of a name.
const LONGEST: usize = 256;
/// The most bytes of the postboxes' buffers together.
const LARGEST: usize = 1 << 22;
/// How deep tags may be in one another (`NbtAccounter`).
const DEEPEST: usize = 512;

const END: u8 = 0;
const BYTE: u8 = 1;
const INT: u8 = 3;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;
const INTS: u8 = 11;

type Read<T> = Result<T, &'static str>;

/// Reads the file, unpacked.
pub fn read(raw: &[u8]) -> Read<Railway> {
    let mut all = Railway::default();
    let mut found = false;
    let mut room = LARGEST;
    let mut b = Bytes { raw, at: 0 };
    if b.byte()? != COMPOUND {
        return Err("not a compound");
    }
    b.text()?;
    b.each(|b, key, kind| {
        match (key, kind) {
            (b"data", COMPOUND) => {}
            (b"DataVersion", INT) => {
                all.version = Some(b.int()?);
                return Ok(());
            }
            _ => return b.skip(kind),
        }
        found = true;
        b.each(|b, key, kind| match (key, kind) {
            (b"RailGraphs", LIST) => b.compounds(|b, _| graph(b, &mut all, &mut room)),
            (b"Trains", LIST) => b.compounds(|b, n| {
                let from = b.at;
                b.skip(COMPOUND)?;
                if n < MOST {
                    all.trains.push(from..b.at);
                } else {
                    all.more_trains += 1;
                }
                Ok(())
            }),
            (b"DimensionPalette", LIST) => b.compounds(|b, n| {
                let mut id = String::new();
                b.each(|b, key, kind| match (key, kind) {
                    (b"Id", STRING) if n < LEVELS => {
                        id = string(b.text()?);
                        Ok(())
                    }
                    _ => b.skip(kind),
                })?;
                if n < LEVELS {
                    all.levels.push(id);
                }
                all.levels_named = n + 1;
                Ok(())
            }),
            _ => b.skip(kind),
        })
    })?;
    if found { Ok(all) } else { Err("no data") }
}

/// `TrackGraph.read`, its stations (`EdgePointStorage.read`).
fn graph(b: &mut Bytes<'_>, all: &mut Railway, room: &mut usize) -> Read<()> {
    b.each(|b, key, kind| {
        if (key, kind) != (b"Points", COMPOUND) {
            return b.skip(kind);
        }
        b.each(|b, key, kind| match (key, kind) {
            (b"create:station", LIST) => b.compounds(|b, _| {
                if all.stations.len() >= MOST {
                    return b.skip(COMPOUND);
                }
                all.stations.extend(station(b, &mut all.too_large, room)?);
                Ok(())
            }),
            _ => b.skip(kind),
        })
    })
}

/// `GlobalStation.read`; none for one whose block isn't named.
fn station(b: &mut Bytes<'_>, too_large: &mut usize, room: &mut usize) -> Read<Option<Station>> {
    let mut pos = None;
    let mut s = Station {
        id: None,
        level: -1,
        pos: [0; 3],
        name: String::new(),
        assembling: false,
        ports: Vec::new(),
    };
    b.each(|b, key, kind| {
        match (key, kind) {
            (b"Id", INTS) => s.id = b.uuid()?,
            (b"BlockEntityPos", INTS | COMPOUND) => pos = b.place(kind)?,
            (b"BlockEntityDimension", INT) => s.level = b.int()?,
            (b"Name", STRING) => s.name = string(b.text()?),
            (b"Assembling", BYTE) => s.assembling = b.byte()? != 0,
            (b"Ports", LIST) => b.compounds(|b, n| {
                if n >= MOST {
                    return b.skip(COMPOUND);
                }
                s.ports.extend(port(b, too_large, room)?);
                Ok(())
            })?,
            _ => b.skip(kind)?,
        }
        Ok(())
    })?;
    Ok(pos.map(|pos| Station { pos, ..s }))
}

fn port(b: &mut Bytes<'_>, too_large: &mut usize, room: &mut usize) -> Read<Option<Port>> {
    let mut pos = None;
    let mut p = Port {
        pos: [0; 3],
        address: String::new(),
        primed: false,
        buffer: vec![COMPOUND, END],
    };
    b.each(|b, key, kind| {
        match (key, kind) {
            (b"Pos", INTS | COMPOUND) => pos = b.place(kind)?,
            (b"Address", STRING) => p.address = string(b.text()?),
            (b"Primed", BYTE) => p.primed = b.byte()? != 0,
            (b"OfflineBuffer", COMPOUND) => {
                let from = b.at;
                b.skip(COMPOUND)?;
                if let Some(left) = room.checked_sub(b.at - from) {
                    *room = left;
                    p.buffer.truncate(1);
                    p.buffer.extend(&b.raw[from..b.at]);
                } else {
                    *too_large += 1;
                }
            }
            _ => b.skip(kind)?,
        }
        Ok(())
    })?;
    Ok(pos.map(|pos| Port { pos, ..p }))
}

/// `DataInput.readUTF`, at most [`LONGEST`] characters of it.
fn string(utf: &[u8]) -> String {
    text(utf, LONGEST)
}

fn text(utf: &[u8], longest: usize) -> String {
    let mut units = Vec::new();
    let mut rest = utf.iter().map(|b| u16::from(*b));
    while let Some(a) = rest.next().filter(|_| units.len() < longest) {
        let mut more = || rest.next().unwrap_or(0) & 0x3f;
        units.push(match a >> 4 {
            0xc | 0xd => (a & 0x1f) << 6 | more(),
            0xe => (a & 0xf) << 12 | more() << 6 | more(),
            _ => a,
        });
    }
    String::from_utf16_lossy(&units)
}

/// The compound whose payload `raw` is, as a tree without the keys in `but`, wherever they are in
/// it. An error for one that takes more than `room` bytes of memory.
pub fn tree(raw: &[u8], but: &[&str], mut room: usize) -> Read<Nbt> {
    Bytes { raw, at: 0 }.tree(COMPOUND, but, &mut room, 0)
}

struct Bytes<'a> {
    raw: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Read<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|end| *end <= self.raw.len());
        let taken = &self.raw[self.at..end.ok_or("cut short")?];
        self.at += n;
        Ok(taken)
    }

    fn byte(&mut self) -> Read<u8> {
        Ok(self.take(1)?[0])
    }

    fn int(&mut self) -> Read<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn len(&mut self) -> Read<usize> {
        usize::try_from(self.int()?).map_err(|_| "a negative length")
    }

    fn text(&mut self) -> Read<&'a [u8]> {
        let n = self.take(2)?;
        self.take(usize::from(u16::from_be_bytes([n[0], n[1]])))
    }

    /// Each entry of a compound; `f` reads or skips its value.
    fn each(&mut self, mut f: impl FnMut(&mut Self, &[u8], u8) -> Read<()>) -> Read<()> {
        loop {
            let kind = self.byte()?;
            if kind == END {
                return Ok(());
            }
            let key = self.text()?;
            f(self, key, kind)?;
        }
    }

    /// Each compound of a list, with its place; any other list is skipped.
    fn compounds(&mut self, mut f: impl FnMut(&mut Self, usize) -> Read<()>) -> Read<()> {
        if self.raw.get(self.at) != Some(&COMPOUND) {
            return self.skip(LIST);
        }
        self.byte()?;
        for n in 0..self.len()? {
            f(self, n)?;
        }
        Ok(())
    }

    /// `NBTHelper.readBlockPos`: three ints, or `X`, `Y` and `Z` of older versions.
    fn place(&mut self, kind: u8) -> Read<Option<[i32; 3]>> {
        let mut pos = [0; 3];
        if kind == INTS {
            let n = self.len()?;
            let ints = self.take(n.checked_mul(4).ok_or("cut short")?)?;
            let (ints, _) = ints.as_chunks::<4>();
            for (to, from) in pos.iter_mut().zip(ints) {
                *to = i32::from_be_bytes(*from);
            }
            return Ok((n == 3).then_some(pos));
        }
        let mut read = 0;
        self.each(|b, key, kind| {
            let axis = [b"X", b"Y", b"Z"].iter().position(|a| *a == key);
            match (axis, kind) {
                (Some(i), INT) => {
                    pos[i] = b.int()?;
                    read |= 1 << i;
                }
                _ => b.skip(kind)?,
            }
            Ok(())
        })?;
        Ok((read == 0b111).then_some(pos))
    }

    fn uuid(&mut self) -> Read<Option<u128>> {
        let n = self.len()?;
        let ints = self.take(n.checked_mul(4).ok_or("cut short")?)?;
        Ok(ints.try_into().ok().map(u128::from_be_bytes))
    }

    fn tree(&mut self, kind: u8, but: &[&str], room: &mut usize, deep: usize) -> Read<Nbt> {
        /// About what an entry of a tree's maps takes, its key aside.
        const ENTRY: usize = 2 * size_of::<Nbt>();
        fn claim(room: &mut usize, n: usize, size: usize) -> Read<()> {
            let left = n.checked_mul(size).and_then(|n| room.checked_sub(n));
            *room = left.ok_or("too large")?;
            Ok(())
        }
        if deep > DEEPEST {
            return Err("too deep");
        }
        let long = |b: &[u8]| i64::from_be_bytes(b.try_into().unwrap_or_default());
        Ok(match kind {
            BYTE => Nbt::Byte(self.byte()? as i8),
            2 => {
                let b = self.take(2)?;
                Nbt::Short(i16::from_be_bytes([b[0], b[1]]))
            }
            INT => Nbt::Int(self.int()?),
            4 => Nbt::Long(long(self.take(8)?)),
            5 => Nbt::Float(self.int()? as u32),
            6 => Nbt::Double(long(self.take(8)?) as u64),
            7 => {
                let n = self.len()?;
                let bytes = self.take(n)?;
                claim(room, n, 1)?;
                Nbt::ByteArray(bytes.to_vec())
            }
            STRING => {
                let utf = self.text()?;
                claim(room, utf.len(), 1)?;
                Nbt::String(text(utf, usize::MAX))
            }
            LIST => {
                let kind = self.byte()?;
                let n = self.len()?;
                if n > 0 && kind == END {
                    return Err("a list of nothing");
                }
                claim(room, n, size_of::<Nbt>())?;
                let mut list = Vec::new();
                for _ in 0..n {
                    list.push(self.tree(kind, but, room, deep + 1)?);
                }
                Nbt::List(list)
            }
            COMPOUND => {
                let mut map = BTreeMap::new();
                self.each(|b, key, kind| {
                    let key = text(key, usize::MAX);
                    if but.contains(&key.as_str()) {
                        return b.skip(kind);
                    }
                    claim(room, 1, ENTRY + key.len())?;
                    let value = b.tree(kind, but, room, deep + 1)?;
                    map.insert(key, value);
                    Ok(())
                })?;
                Nbt::Compound(map)
            }
            INTS => {
                let n = self.len()?;
                let ints = self.take(n.checked_mul(4).ok_or("cut short")?)?;
                claim(room, n, 4)?;
                let ints = ints.as_chunks::<4>().0.iter();
                Nbt::IntArray(ints.map(|b| i32::from_be_bytes(*b)).collect())
            }
            12 => {
                let n = self.len()?;
                let longs = self.take(n.checked_mul(8).ok_or("cut short")?)?;
                claim(room, n, 8)?;
                let longs = longs.as_chunks::<8>().0.iter();
                Nbt::LongArray(longs.map(|b| i64::from_be_bytes(*b)).collect())
            }
            _ => return Err("an unknown kind of tag"),
        })
    }

    /// Passes over a tag's payload. What is open is kept in a list, not on the stack.
    fn skip(&mut self, kind: u8) -> Read<()> {
        /// A list's kind and how many are left, or a compound.
        type Open = Option<(u8, usize)>;
        let mut open: Vec<Open> = Vec::new();
        let mut next = Some(kind);
        loop {
            if let Some(kind) = next.take() {
                match kind {
                    1 => self.pass(1, 1)?,
                    2 => self.pass(1, 2)?,
                    3 | 5 => self.pass(1, 4)?,
                    4 | 6 => self.pass(1, 8)?,
                    7 => self.array(1)?,
                    STRING => {
                        self.text()?;
                    }
                    LIST => {
                        let kind = self.byte()?;
                        let n = self.len()?;
                        match kind {
                            _ if n == 0 => (),
                            1 => self.pass(n, 1)?,
                            2 => self.pass(n, 2)?,
                            3 | 5 => self.pass(n, 4)?,
                            4 | 6 => self.pass(n, 8)?,
                            _ => open.push(Some((kind, n))),
                        }
                    }
                    COMPOUND => open.push(None),
                    INTS => self.array(4)?,
                    12 => self.array(8)?,
                    _ => return Err("an unknown kind of tag"),
                }
                if open.len() > DEEPEST {
                    return Err("too deep");
                }
            }
            next = match open.last_mut() {
                None => return Ok(()),
                Some(Some((_, 0))) => {
                    open.pop();
                    None
                }
                Some(Some((kind, left))) => {
                    *left -= 1;
                    Some(*kind)
                }
                Some(None) => match self.byte()? {
                    END => {
                        open.pop();
                        None
                    }
                    kind => {
                        self.text()?;
                        Some(kind)
                    }
                },
            };
        }
    }

    fn array(&mut self, size: usize) -> Read<()> {
        let n = self.len()?;
        self.pass(n, size)
    }

    fn pass(&mut self, n: usize, size: usize) -> Read<()> {
        self.take(n.checked_mul(size).ok_or("cut short")?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<u8> {
        let mut out = (s.len() as u16).to_be_bytes().to_vec();
        out.extend(s.as_bytes());
        out
    }

    fn named(kind: u8, key: &str, payload: &[u8]) -> Vec<u8> {
        [&[kind][..], &text(key), payload].concat()
    }

    fn compound(entries: &[Vec<u8>]) -> Vec<u8> {
        [entries.concat(), vec![END]].concat()
    }

    fn list(kind: u8, all: &[Vec<u8>]) -> Vec<u8> {
        [
            &[kind][..],
            &(all.len() as i32).to_be_bytes(),
            &all.concat(),
        ]
        .concat()
    }

    fn ints(v: &[i32]) -> Vec<u8> {
        let all = std::iter::once(v.len() as i32).chain(v.iter().copied());
        all.flat_map(i32::to_be_bytes).collect()
    }

    fn file(data: &[Vec<u8>]) -> Vec<u8> {
        named(
            COMPOUND,
            "",
            &compound(&[named(COMPOUND, "data", &compound(data))]),
        )
    }

    fn a_station(name: &str, level: i32, pos: Vec<u8>, more: &[Vec<u8>]) -> Vec<u8> {
        let mut all = vec![
            named(INTS, "Id", &ints(&[1, 2, 3, 4])),
            named(6, "Position", &[0; 8]),
            pos,
            named(INT, "BlockEntityDimension", &level.to_be_bytes()),
            named(STRING, "Name", &text(name)),
        ];
        all.extend_from_slice(more);
        compound(&all)
    }

    fn graphs(stations: &[Vec<u8>]) -> Vec<u8> {
        let node = compound(&[
            named(
                COMPOUND,
                "Location",
                &compound(&[named(INTS, "Pos", &ints(&[2, 4, 6]))]),
            ),
            named(
                LIST,
                "Normal",
                &list(6, &[vec![0; 8], vec![1; 8], vec![0; 8]]),
            ),
        ]);
        let points = compound(&[
            named(LIST, "create:signal", &list(COMPOUND, &[compound(&[])])),
            named(LIST, "create:station", &list(COMPOUND, stations)),
        ]);
        let graph = compound(&[
            named(LIST, "Nodes", &list(COMPOUND, &[node.clone(), node])),
            named(COMPOUND, "Points", &points),
        ]);
        named(LIST, "RailGraphs", &list(COMPOUND, &[graph]))
    }

    fn whole() -> Vec<u8> {
        let buffer = compound(&[named(INT, "Size", &18i32.to_be_bytes())]);
        let port = compound(&[
            named(STRING, "Address", &text("Far*")),
            named(COMPOUND, "OfflineBuffer", &buffer),
            named(BYTE, "Primed", &[1]),
            named(INTS, "Pos", &ints(&[7, 8, 9])),
        ]);
        let old = |k: &str, v: i32| named(INT, k, &v.to_be_bytes());
        let old = compound(&[old("X", -4), old("Y", 5), old("Z", 6)]);
        let stations = [
            a_station(
                "Alpha",
                1,
                named(INTS, "BlockEntityPos", &ints(&[1, 2, -3])),
                &[
                    named(BYTE, "Assembling", &[1]),
                    named(LIST, "Ports", &list(COMPOUND, &[port])),
                ],
            ),
            a_station("Old", 9, named(COMPOUND, "BlockEntityPos", &old), &[]),
            a_station("Nowhere", 0, named(BYTE, "Assembling", &[1]), &[]),
        ];
        let level = |id: &str| compound(&[named(STRING, "Id", &text(id))]);
        let levels = [level("minecraft:overworld"), level("minecraft:the_nether")];
        let train = compound(&[named(LIST, "Carriages", &list(END, &[]))]);
        file(&[
            graphs(&stations),
            named(LIST, "SignalBlocks", &list(END, &[])),
            named(LIST, "Trains", &list(COMPOUND, &[train.clone(), train])),
            named(LIST, "DimensionPalette", &list(COMPOUND, &levels)),
        ])
    }

    #[test]
    fn a_railway_s_stations_are_read_and_its_trains_counted() {
        let all = read(&whole()).unwrap();
        let file = whole();
        let trains: Vec<_> = all.trains.iter().map(|t| &file[t.clone()]).collect();
        let empty = compound(&[named(LIST, "Carriages", &list(END, &[]))]);
        assert_eq!(trains, [&empty[..], &empty[..]]);
        assert_eq!(all.stations[0].id, Some(0x1_0000_0002_0000_0003_0000_0004));
        let [a, old] = all.stations.as_slice() else {
            panic!("{:?}", all.stations)
        };
        assert_eq!(
            (a.name.as_str(), a.pos, a.assembling),
            ("Alpha", [1, 2, -3], true)
        );
        assert_eq!(all.level(a), Some("minecraft:the_nether"));
        let [port] = a.ports.as_slice() else {
            panic!("{:?}", a.ports)
        };
        assert_eq!(
            (port.address.as_str(), port.pos, port.primed),
            ("Far*", [7, 8, 9], true)
        );
        let size = named(INT, "Size", &18i32.to_be_bytes());
        assert_eq!(port.buffer, [&[COMPOUND][..], &size, &[END]].concat());
        assert_eq!((old.name.as_str(), old.pos), ("Old", [-4, 5, 6]));
        assert_eq!(all.level(old), Some("minecraft:overworld"));
    }

    #[test]
    fn a_station_without_a_level_is_in_the_overworld() {
        let at = named(INTS, "BlockEntityPos", &ints(&[1, 2, 3]));
        let name = named(STRING, "Id", &text("minecraft:the_nether"));
        let all = read(&file(&[
            graphs(&[compound(&[at])]),
            named(
                LIST,
                "DimensionPalette",
                &list(COMPOUND, &[compound(&[name])]),
            ),
        ]));
        let all = all.unwrap();
        assert_eq!(all.level(&all.stations[0]), Some("minecraft:overworld"));
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused() {
        let all = whole();
        for n in 0..all.len() {
            assert!(read(&all[..n]).is_err(), "{n}");
        }
    }

    #[test]
    fn a_damaged_file_ends() {
        let all = whole();
        for n in 0..all.len() {
            for v in [0, 1, 9, 10, 0x7f, 0xff] {
                let mut bad = all.clone();
                bad[n] = v;
                let _ = read(&bad);
            }
        }
    }

    #[test]
    fn a_hostile_file_is_refused_without_its_size_in_memory() {
        let lists = [&[LIST][..], &1i32.to_be_bytes()].concat().repeat(1 << 16);
        assert_eq!(read(&file(&[named(LIST, "Deep", &lists)])), Err("too deep"));
        let compounds = [COMPOUND, 0, 0].repeat(1 << 16);
        let compounds = file(&[named(COMPOUND, "Deep", &compounds)]);
        assert_eq!(read(&compounds), Err("too deep"));
        for kind in [END, BYTE, 6, STRING, LIST, COMPOUND, INTS, 13] {
            for n in [i32::MAX, -1] {
                let huge = [&[kind][..], &n.to_be_bytes()].concat();
                for key in ["Else", "RailGraphs", "Trains", "DimensionPalette"] {
                    assert!(
                        read(&file(&[named(LIST, key, &huge)])).is_err(),
                        "{kind} {n}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_huge_file_is_read_up_to_its_limits() {
        let pos = || named(INTS, "BlockEntityPos", &ints(&[1, 2, 3]));
        let bytes = named(
            7,
            "Much",
            &[&(1i32 << 21).to_be_bytes()[..], &vec![7; 1 << 21]].concat(),
        );
        let port = compound(&[
            named(INTS, "Pos", &ints(&[7, 8, 9])),
            named(COMPOUND, "OfflineBuffer", &compound(&[bytes])),
        ]);
        let ports = [named(
            LIST,
            "Ports",
            &list(COMPOUND, &[port.clone(), port.clone(), port]),
        )];
        let level = |id: String| compound(&[named(STRING, "Id", &text(&id))]);
        let levels: Vec<_> = (0..LEVELS + 5).map(|i| level(format!("a:l{i}"))).collect();
        let odd = [level("a:l".into()), level("Not One".into())];
        let palette = |all: &[Vec<u8>]| named(LIST, "DimensionPalette", &list(COMPOUND, all));
        let last = LEVELS as i32;
        let all = file(&[
            graphs(&[
                a_station("A", last - 1, pos(), &ports),
                a_station("B", last, pos(), &[]),
                a_station("C", last + 5, pos(), &[]),
            ]),
            palette(&levels),
        ]);
        let all = read(&all).unwrap();
        assert_eq!(all.too_large, 2);
        assert_eq!(all.stations[0].ports.len(), 3);
        let name = format!("a:l{}", LEVELS - 1);
        let read_as: Vec<_> = all.stations.iter().map(|s| all.level(s)).collect();
        assert_eq!(read_as, [Some(&*name), None, Some("minecraft:overworld")]);
        let all = file(&[graphs(&[a_station("A", 1, pos(), &[])]), palette(&odd)]);
        let all = read(&all).unwrap();
        assert_eq!(all.level(&all.stations[0]), None);
        let many = vec![a_station("A", 0, pos(), &[]); MOST + 1];
        assert_eq!(read(&file(&[graphs(&many)])).unwrap().stations.len(), MOST);
    }

    #[test]
    fn a_train_is_read_as_a_tree_without_what_is_left_out_and_only_within_its_room() {
        let train = compound(&[
            named(
                LIST,
                "Carriages",
                &list(
                    COMPOUND,
                    &[compound(&[
                        named(
                            COMPOUND,
                            "Entity",
                            &compound(&[named(INT, "a", &[0, 0, 0, 1])]),
                        ),
                        named(6, "Speed", &1.5f64.to_be_bytes()),
                        named(INTS, "b", &ints(&[3, -4])),
                    ])],
                ),
            ),
            named(STRING, "Name", &text("\u{fc}")),
        ]);
        let of = |but: &[&str]| tree(&train, but, 1 << 20).unwrap();
        let car = |tree: &Nbt| match tree.get("Carriages") {
            Some(Nbt::List(l)) => l[0].clone(),
            other => panic!("{other:?}"),
        };
        let whole = of(&[]);
        assert_eq!(whole.get("Name").and_then(Nbt::text), Some("\u{fc}"));
        assert_eq!(
            car(&whole).get("Entity").unwrap().get("a"),
            Some(&Nbt::Int(1))
        );
        assert_eq!(
            car(&whole).get("Speed"),
            Some(&Nbt::Double(1.5f64.to_bits()))
        );
        assert_eq!(car(&whole).get("b"), Some(&Nbt::IntArray(vec![3, -4])));
        assert_eq!(car(&of(&["Entity"])).get("Entity"), None);
        assert_eq!(tree(&train, &[], 300), Err("too large"));
        for n in 0..train.len() {
            assert!(tree(&train[..n], &[], 1 << 20).is_err(), "{n}");
        }
        let many = named(
            LIST,
            "x",
            &[&[BYTE][..], &(1i32 << 20).to_be_bytes(), &[7; 1 << 20]].concat(),
        );
        assert_eq!(tree(&compound(&[many]), &[], 1 << 20), Err("too large"));
        let deep = [COMPOUND, 0, 0].repeat(1 << 16);
        assert_eq!(tree(&deep, &[], 1 << 30), Err("too deep"));
    }

    #[test]
    fn a_name_is_java_s_utf_and_no_longer_than_a_name_may_be() {
        assert_eq!(string("Bahnhof Süd €".as_bytes()), "Bahnhof Süd €");
        assert_eq!(string(&[0xed, 0xa0, 0xbd, 0xed, 0xba, 0x82]), "\u{1f682}");
        assert_eq!(string(&[0xc0, 0x80, b'a', 0xe2]), "\0a\u{2000}");
        assert_eq!(string(&[b'x'; 60000]).len(), LONGEST);
    }
}
