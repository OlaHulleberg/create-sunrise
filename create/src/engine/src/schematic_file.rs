//! A schematic's unpacked `.nbt` file read straight into a [`Structure`]: its blocks without a tag
//! tree, and no data but what the caller keeps. What a file may cost is checked as its bytes are
//! walked, before anything is built from them.

use crate::config::Server;
use crate::schematic::{BlockInfo, Nbt, PaletteState, Structure, size_allowed};
use std::collections::BTreeMap;

/// What reading a file may cost. `SchematicItem.loadSchematic` has one limit, 512 MiB of NBT.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes once unpacked.
    pub unpacked: usize,
    /// Tags walked, the elements of number lists aside.
    pub walked: usize,
    pub blocks: usize,
    pub palette: usize,
    pub entities: usize,
    /// Blocks whose data is kept as a tree: a load works out what each holds and costs.
    pub with_data: usize,
    /// Tags and bytes of the palette, the entities and the data kept, which are built as trees.
    pub tags: usize,
    pub bytes: usize,
    /// Bytes of one block's data or one entity; one over it is left out.
    pub data: usize,
}

impl Limits {
    /// A file a player may have uploaded. 256 KB hold at most 96,000 blocks as Create writes them
    /// (a solid 32³ cube, the best of twelve shapes measured), 3.5 MB unpacked; the rest of the
    /// unpacked size is for filled containers, whose data is walked but not kept. 128 KiB is over
    /// a book of 100 pages of 1024 letters; more could keep a client from loading its chunk.
    pub const UPLOAD: Limits = Limits {
        unpacked: 32 << 20,
        walked: 4 << 20,
        blocks: 1 << 17,
        palette: 4096,
        entities: 4096,
        with_data: 1 << 14,
        tags: 1 << 18,
        bytes: 4 << 20,
        data: 128 << 10,
    };

    /// `NbtAccounter.create(0x20000000L)`.
    pub const FILE: Limits = Limits {
        unpacked: 0x2000_0000,
        walked: usize::MAX,
        blocks: usize::MAX,
        palette: usize::MAX,
        entities: usize::MAX,
        with_data: usize::MAX,
        tags: usize::MAX,
        bytes: usize::MAX,
        data: usize::MAX,
    };

    /// No upload is over Create's upload limit, so the operator put a larger file there.
    pub fn of_packed(bytes: u64, rules: &Server) -> &'static Limits {
        if size_allowed(bytes, rules.max_total_schematic_size) {
            &Self::UPLOAD
        } else {
            &Self::FILE
        }
    }
}

const COMPOUND: u8 = 10;
const LIST: u8 = 9;
const INT: u8 = 3;
/// `Tag.MAX_DEPTH`.
const MAX_DEPTH: u32 = 512;

#[derive(Clone, Copy)]
struct Raw<'a> {
    kind: u8,
    payload: &'a [u8],
    /// The tags a tree of it holds, itself and the elements of number lists included.
    tags: usize,
}

struct Walk<'a> {
    rest: &'a [u8],
    /// Tags left to walk.
    left: usize,
    tags: usize,
}

impl<'a> Walk<'a> {
    fn new(rest: &'a [u8]) -> Self {
        Self {
            rest,
            left: usize::MAX,
            tags: 0,
        }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.rest.split_at_checked(n)?;
        self.rest = rest;
        Some(head)
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let len = u16::from_be_bytes(self.take(2)?.try_into().ok()?);
        self.take(usize::from(len))
    }

    /// The next field of a compound: its type and name; a type of 0 ends it.
    fn field(&mut self) -> Option<(u8, &'a [u8])> {
        match self.take(1)?[0] {
            0 => Some((0, &[])),
            kind => Some((kind, self.string()?)),
        }
    }

    /// A list's element type and length.
    fn list(&mut self) -> Option<(u8, usize)> {
        let kind = self.take(1)?[0];
        let len = usize::try_from(self.int()?).unwrap_or(0);
        (kind != 0 || len == 0).then_some((kind, len))
    }

    fn skip(&mut self, kind: u8, depth: u32) -> Option<()> {
        self.left = self.left.checked_sub(1)?;
        self.tags += 1;
        let wide = |kind| match kind {
            1 => Some(1),
            2 => Some(2),
            3 | 5 => Some(4),
            4 | 6 => Some(8),
            _ => None,
        };
        if let Some(n) = wide(kind) {
            self.take(n)?;
            return Some(());
        }
        match kind {
            7 | 11 | 12 => {
                let n = usize::try_from(self.int()?).ok()?;
                let width = [1, 4, 8][usize::from(kind.saturating_sub(10))];
                self.take(n.checked_mul(width)?)?;
            }
            8 => {
                self.string()?;
            }
            LIST | COMPOUND if depth == MAX_DEPTH => return None,
            LIST => {
                let (kind, len) = self.list()?;
                if let Some(n) = wide(kind) {
                    self.take(len.checked_mul(n)?)?;
                    self.tags += len;
                } else {
                    for _ in 0..len {
                        self.skip(kind, depth + 1)?;
                    }
                }
            }
            COMPOUND => loop {
                let (kind, _) = self.field()?;
                if kind == 0 {
                    break;
                }
                self.skip(kind, depth + 1)?;
            },
            _ => return None,
        }
        Some(())
    }

    fn raw(&mut self, kind: u8, depth: u32) -> Option<Raw<'a>> {
        let (start, tags) = (self.rest, self.tags);
        self.skip(kind, depth)?;
        Some(Raw {
            kind,
            payload: &start[..start.len() - self.rest.len()],
            tags: self.tags - tags,
        })
    }
}

/// Builds trees of what is kept, within the limits.
struct Build<'l, D> {
    limits: &'l Limits,
    tags: usize,
    bytes: usize,
    decode: D,
}

impl<D: FnMut(u8, &[u8]) -> Option<Nbt>> Build<'_, D> {
    fn tree(&mut self, raw: Raw<'_>) -> Option<Nbt> {
        self.tags = self.tags.checked_sub(raw.tags)?;
        self.bytes = self.bytes.checked_sub(raw.payload.len())?;
        (self.decode)(raw.kind, raw.payload)
    }

    /// The elements of the list `raw`, none over `max` of them; nothing when it is no list.
    /// `data` leaves out an element over the limit for one.
    fn list(&mut self, raw: Raw<'_>, max: usize, data: bool) -> Option<Nbt> {
        if raw.kind != LIST {
            return Some(Nbt::List(Vec::new()));
        }
        let mut w = Walk::new(raw.payload);
        let (kind, len) = w.list()?;
        if len > max {
            return None;
        }
        let mut out = Vec::new();
        for _ in 0..len {
            let element = w.raw(kind, 0)?;
            if !data || element.payload.len() <= self.limits.data {
                out.push(self.tree(element)?);
            }
        }
        Some(Nbt::List(out))
    }
}

/// `NbtIo.read` and `StructureTemplate.load` of an unpacked file: none when it is malformed or
/// over `limits`. `keep` says which states' block entity data is wanted, and `decode` builds a
/// tag from its type and payload.
pub fn read(
    raw: &[u8],
    limits: &Limits,
    keep: impl Fn(&PaletteState) -> bool,
    decode: impl FnMut(u8, &[u8]) -> Option<Nbt>,
) -> Option<Structure> {
    read_with(raw, limits, keep, |_, _, _| {}, decode)
}

/// [`read`], which hands `other` each block's data that isn't kept, as the file has it: its
/// position, its state and the payload of its compound. No count limits these: all of them are
/// part of the file's unpacked bytes and walked tags, and only their reader builds trees.
pub fn read_with(
    raw: &[u8],
    limits: &Limits,
    keep: impl Fn(&PaletteState) -> bool,
    mut other: impl FnMut([i32; 3], &PaletteState, &[u8]),
    decode: impl FnMut(u8, &[u8]) -> Option<Nbt>,
) -> Option<Structure> {
    if raw.len() > limits.unpacked {
        return None;
    }
    let mut w = Walk::new(raw);
    w.left = limits.walked;
    let (COMPOUND, _) = w.field()? else {
        return None;
    };
    let mut fields = BTreeMap::new();
    loop {
        let (kind, name) = w.field()?;
        if kind == 0 {
            break;
        }
        let value = w.raw(kind, 1)?;
        fields.insert(name, value);
    }
    let mut build = Build {
        limits,
        tags: limits.tags,
        bytes: limits.bytes,
        decode,
    };
    let mut head = BTreeMap::new();
    for key in ["DataVersion", "size"] {
        if let Some(raw) = fields.get(key.as_bytes()) {
            head.insert(key.to_owned(), build.tree(*raw)?);
        }
    }
    // A single-palette placement uses the first of `palettes`.
    let palette = match fields.get(&b"palettes"[..]).filter(|p| p.kind == LIST) {
        Some(lists) => {
            let mut w = Walk::new(lists.payload);
            let (kind, len) = w.list()?;
            if len == 0 {
                None
            } else {
                Some(w.raw(kind, 0)?)
            }
        }
        None => fields.get(&b"palette"[..]).copied(),
    };
    for (key, raw, max, data) in [
        ("palette", palette, limits.palette, false),
        (
            "entities",
            fields.get(&b"entities"[..]).copied(),
            limits.entities,
            true,
        ),
    ] {
        if let Some(raw) = raw {
            head.insert(key.to_owned(), build.list(raw, max, data)?);
        }
    }
    let mut structure = Structure::without_blocks(&Nbt::Compound(head))?;
    let Some(blocks) = fields.get(&b"blocks"[..]) else {
        return Some(structure);
    };
    let mut w = Walk::new(blocks.payload);
    let (kind, len) = if blocks.kind == LIST {
        w.list()?
    } else {
        return None;
    };
    if len > limits.blocks || (len > 0 && kind != COMPOUND) {
        return None;
    }
    let kept: Vec<bool> = structure.palette.iter().map(keep).collect();
    // Each has at least its end byte, so `len` is at most the file's size.
    structure.blocks.reserve_exact(len);
    let mut data_left = limits.with_data;
    for _ in 0..len {
        let (mut pos, mut state, mut nbt) = (None, None, None);
        loop {
            let (kind, name) = w.field()?;
            if kind == 0 {
                break;
            }
            let value = w.raw(kind, 0)?;
            match name {
                b"pos" => pos = Some(value),
                b"state" => state = Some(value),
                b"nbt" => nbt = Some(value),
                _ => {}
            }
        }
        let pos = match int_list(pos?) {
            Some(pos) => pos,
            None => build.tree(pos?)?.coords3()?,
        };
        let state = match state? {
            Raw {
                kind: INT, payload, ..
            } => i32::from_be_bytes(payload.try_into().ok()?),
            other => build.tree(other)?.int()?,
        };
        let state = structure.state_at(pos, state)?;
        let nbt = match nbt {
            Some(raw) if raw.kind == COMPOUND && raw.payload.len() <= limits.data => {
                if kept[state] {
                    data_left = data_left.checked_sub(1)?;
                    Some(build.tree(raw)?)
                } else {
                    other(pos, &structure.palette[state], raw.payload);
                    None
                }
            }
            _ => None,
        };
        structure.blocks.push(BlockInfo { pos, state, nbt });
    }
    Some(structure)
}

/// A list of three ints, as `StructureTemplate.save` writes a position.
fn int_list(raw: Raw<'_>) -> Option<[i32; 3]> {
    let mut w = Walk::new(raw.payload);
    (raw.kind == LIST && w.list()? == (INT, 3)).then_some(())?;
    Some([w.int()?, w.int()?, w.int()?])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::schematic::AIR;

    fn kind(t: &Nbt) -> u8 {
        match t {
            Nbt::Byte(_) => 1,
            Nbt::Short(_) => 2,
            Nbt::Int(_) => 3,
            Nbt::Long(_) => 4,
            Nbt::Float(_) => 5,
            Nbt::Double(_) => 6,
            Nbt::ByteArray(_) => 7,
            Nbt::String(_) => 8,
            Nbt::List(_) => 9,
            Nbt::Compound(_) => 10,
            Nbt::IntArray(_) => 11,
            Nbt::LongArray(_) => 12,
        }
    }

    fn write(t: &Nbt, out: &mut Vec<u8>) {
        let len = |n: usize| (n as i32).to_be_bytes();
        match t {
            Nbt::Byte(v) => out.extend(v.to_be_bytes()),
            Nbt::Short(v) => out.extend(v.to_be_bytes()),
            Nbt::Int(v) => out.extend(v.to_be_bytes()),
            Nbt::Long(v) => out.extend(v.to_be_bytes()),
            Nbt::Float(v) => out.extend(v.to_be_bytes()),
            Nbt::Double(v) => out.extend(v.to_be_bytes()),
            Nbt::ByteArray(v) => {
                out.extend(len(v.len()));
                out.extend(v);
            }
            Nbt::IntArray(v) => {
                out.extend(len(v.len()));
                out.extend(v.iter().flat_map(|v| v.to_be_bytes()));
            }
            Nbt::LongArray(v) => {
                out.extend(len(v.len()));
                out.extend(v.iter().flat_map(|v| v.to_be_bytes()));
            }
            Nbt::String(s) => {
                out.extend((s.len() as u16).to_be_bytes());
                out.extend(s.as_bytes());
            }
            Nbt::List(l) => {
                let first = l.first().map_or(0, kind);
                let mixed = l.iter().any(|t| kind(t) != first);
                out.push(if mixed { COMPOUND } else { first });
                out.extend(len(l.len()));
                for t in l {
                    if mixed && kind(t) != COMPOUND {
                        write(&Nbt::compound([("", t.clone())]), out);
                    } else {
                        write(t, out);
                    }
                }
            }
            Nbt::Compound(c) => {
                for (k, v) in c {
                    out.push(kind(v));
                    write(&Nbt::String(k.clone()), out);
                    write(v, out);
                }
                out.push(0);
            }
        }
    }

    pub(crate) fn file(root: &Nbt) -> Vec<u8> {
        let mut out = vec![COMPOUND, 0, 0];
        write(root, &mut out);
        out
    }

    pub(crate) fn decode(kind: u8, payload: &[u8]) -> Option<Nbt> {
        fn tree(w: &mut Walk<'_>, kind: u8) -> Option<Nbt> {
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            Some(match kind {
                1 => Nbt::Byte(w.take(1)?[0] as i8),
                2 => Nbt::Short(i16::from_be_bytes(w.take(2)?.try_into().ok()?)),
                3 => Nbt::Int(w.int()?),
                4 => Nbt::Long(i64::from_be_bytes(w.take(8)?.try_into().ok()?)),
                5 => Nbt::Float(w.int()? as u32),
                6 => Nbt::Double(u64::from_be_bytes(w.take(8)?.try_into().ok()?)),
                7 => {
                    let n = w.int()? as usize;
                    Nbt::ByteArray(w.take(n)?.to_vec())
                }
                8 => Nbt::String(text(w.string()?)),
                9 => {
                    let (kind, len) = w.list()?;
                    Nbt::List((0..len).map(|_| tree(w, kind)).collect::<Option<_>>()?)
                }
                10 => {
                    let mut c = BTreeMap::new();
                    loop {
                        let (kind, name) = w.field()?;
                        if kind == 0 {
                            break Nbt::Compound(c);
                        }
                        c.insert(text(name), tree(w, kind)?);
                    }
                }
                11 => {
                    let n = w.int()?;
                    Nbt::IntArray((0..n).map(|_| w.int()).collect::<Option<_>>()?)
                }
                _ => return None,
            })
        }
        tree(&mut Walk::new(payload), kind)
    }

    /// `tag` written to a file and read back, with all its data.
    pub(crate) fn from_nbt(tag: &Nbt) -> Option<Structure> {
        read(&file(tag), &Limits::FILE, |_| true, decode)
    }

    fn upload(tag: &Nbt) -> Option<Structure> {
        read(&file(tag), &Limits::UPLOAD, |p| p.name() != AIR, decode)
    }

    fn ints(v: [i32; 3]) -> Nbt {
        Nbt::List(v.map(Nbt::Int).to_vec())
    }

    /// One stone and one air in a row of `x`, each field then set by `change`.
    fn template(change: &[(&str, Nbt)]) -> Nbt {
        let named = |n: &str| Nbt::compound([("Name", Nbt::String(n.into()))]);
        let Nbt::Compound(mut c) = Nbt::compound([
            ("size", ints([1 << 18, 1, 1])),
            (
                "palette",
                Nbt::List(vec![named("minecraft:stone"), named(AIR)]),
            ),
            (
                "blocks",
                Nbt::List(vec![block(0, 0, None), block(1, 1, None)]),
            ),
        ]) else {
            unreachable!()
        };
        c.extend(change.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
        Nbt::Compound(c)
    }

    fn block(x: i32, state: i32, nbt: Option<Nbt>) -> Nbt {
        let fields = [("pos", ints([x, 0, 0])), ("state", Nbt::Int(state))];
        Nbt::compound(fields.into_iter().chain(nbt.map(|n| ("nbt", n))))
    }

    fn text(bytes: usize) -> Nbt {
        Nbt::compound([("t", Nbt::ByteArray(vec![7; bytes]))])
    }

    #[test]
    fn each_count_passes_at_its_limit_and_is_refused_over_it() {
        let l = Limits::UPLOAD;
        let entity = Nbt::compound([("nbt", Nbt::compound([]))]);
        for (key, one, max) in [
            ("blocks", block(0, 0, None), l.blocks),
            ("blocks", block(0, 0, Some(text(1))), l.with_data),
            ("palette", Nbt::compound([]), l.palette),
            ("entities", entity, l.entities),
        ] {
            let of = |n| template(&[(key, Nbt::List(vec![one.clone(); n]))]);
            assert!(upload(&of(max)).is_some(), "{key}");
            assert!(upload(&of(max + 1)).is_none(), "{key}");
            assert!(from_nbt(&of(max + 1)).is_some(), "{key}");
        }
    }

    #[test]
    fn data_handed_on_is_limited_by_the_file_s_size_alone() {
        let l = Limits::UPLOAD;
        let data = Nbt::compound([("Tier", Nbt::Int(3)), ("l", Nbt::List(vec![text(1); 5]))]);
        let all = vec![block(0, 0, Some(data.clone())); l.blocks];
        let mut tag = template(&[("blocks", Nbt::List(all))]);
        let mut handed = 0;
        let mut read = |tag: &Nbt| {
            let other = |pos, state: &PaletteState, payload: &[u8]| {
                assert_eq!((pos, state.name()), ([0; 3], "minecraft:stone"));
                assert_eq!(decode(COMPOUND, payload).as_ref(), Some(&data));
                handed += 1;
            };
            read_with(&file(tag), &l, |_| false, other, decode)
        };
        let s = read(&tag).unwrap();
        assert!(s.blocks.iter().all(|b| b.nbt.is_none()));
        // One over the limit for a single one isn't handed on.
        let over = Nbt::compound([("nbt", text(l.data))]);
        tag = template(&[(
            "blocks",
            Nbt::List(vec![block(0, 0, over.get("nbt").cloned())]),
        )]);
        assert!(read(&tag).is_some());
        assert_eq!(handed, l.blocks);
    }

    #[test]
    fn the_tags_and_bytes_kept_are_limited_and_others_are_only_walked() {
        let l = Limits::UPLOAD;
        let blocks = |state, data: &Nbt, n: i32| {
            let all = (0..n).map(|x| block(x, state, Some(data.clone())));
            upload(&template(&[("blocks", Nbt::List(all.collect()))]))
        };
        // 4096 tags: the compound, the list and its numbers.
        let tags = Nbt::compound([("l", Nbt::List(vec![Nbt::Byte(0); 4094]))]);
        let most = (l.tags / 4096) as i32;
        assert!(blocks(0, &tags, most - 1).is_some());
        assert!(blocks(0, &tags, most).is_none(), "with the palette's own");
        assert!(blocks(1, &tags, most * 4).is_some(), "air keeps no data");
        let bytes = text(l.data - 100);
        let most = (l.bytes / l.data) as i32;
        assert!(blocks(0, &bytes, most).is_some());
        assert!(blocks(0, &bytes, most + 1).is_none());
        assert!(blocks(1, &bytes, most + 1).is_some());
    }

    #[test]
    fn one_blocks_data_or_one_entity_over_the_limit_is_left_out() {
        let l = Limits::UPLOAD;
        // Its type, name, length and the end of the compound.
        let over = 1 + 3 + 4 + 1;
        for (extra, kept) in [(0, true), (1, false)] {
            let data = text(l.data - over + extra);
            let s = upload(&template(&[(
                "blocks",
                Nbt::List(vec![block(0, 0, Some(data))]),
            )]));
            assert_eq!(s.unwrap().blocks[0].nbt.is_some(), kept);
            let entity = Nbt::compound([("nbt", text(l.data - over - 7 + extra))]);
            let s = upload(&template(&[("entities", Nbt::List(vec![entity]))]));
            assert_eq!(s.unwrap().entities.len(), usize::from(kept));
        }
    }

    #[test]
    fn unpacked_bytes_walked_tags_and_depth_are_limited() {
        let l = Limits::UPLOAD;
        let empty = file(&template(&[("x", Nbt::ByteArray(Vec::new()))])).len();
        let of = |n: usize| template(&[("x", Nbt::ByteArray(vec![0; n]))]);
        assert!(upload(&of(l.unpacked - empty)).is_some());
        assert!(upload(&of(l.unpacked - empty + 1)).is_none());

        let mut walked = vec![COMPOUND, 0, 0, LIST, 0, 1, b'x', COMPOUND];
        let list = |n: usize| {
            let mut f = walked.clone();
            f.extend((n as i32).to_be_bytes());
            f.resize(f.len() + n + 1, 0);
            read(&f, &l, |_| true, |_, _| panic!("nothing is built"))
        };
        assert!(list(l.walked - 1).is_some());
        assert!(list(l.walked).is_none());
        walked.extend(i32::MAX.to_be_bytes());
        assert!(read(&walked, &l, |_| true, decode).is_none());

        let deep = |n| (0..n).fold(Nbt::Byte(0), |t, _| Nbt::List(vec![t]));
        assert!(upload(&template(&[("x", deep(511))])).is_some());
        assert!(from_nbt(&template(&[("x", deep(512))])).is_none());
    }

    #[test]
    fn a_cut_off_file_is_refused_at_every_byte() {
        let whole = file(&template(&[("entities", Nbt::List(vec![text(3)]))]));
        for n in 0..whole.len() {
            assert!(read(&whole[..n], &Limits::FILE, |_| true, decode).is_none());
        }
        assert!(read(&whole, &Limits::UPLOAD, |_| true, decode).is_some());
    }

    #[test]
    fn only_files_no_player_could_upload_have_creates_one_limit() {
        assert_eq!(
            Limits::of_packed(256_000, &crate::config::Server::default()).blocks,
            Limits::UPLOAD.blocks
        );
        assert_eq!(
            Limits::of_packed(256_001, &crate::config::Server::default()).blocks,
            usize::MAX
        );
    }
}
