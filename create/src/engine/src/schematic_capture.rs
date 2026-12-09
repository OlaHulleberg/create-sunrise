//! A box of the world saved as a schematic (`StructureTemplate.fillFromWorld`), given up as soon
//! as the file couldn't be read again under its [`Limits`].

use crate::schematic::{AIR, BlockInfo, Class, DATA_VERSION, Nbt, PaletteState, STRUCTURE_VOID};
use crate::schematic::{EntityInfo, Structure};
use crate::schematic_file::Limits;
use std::collections::HashMap;
use std::hash::Hash;

/// The limit a capture passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverLimit;

/// The blocks met so far; `S` is the caller's own name for a block state.
pub struct Capture<S> {
    limits: &'static Limits,
    /// Each state's place in `palette`, none for one that isn't saved.
    met: HashMap<S, Option<usize>>,
    palette: Vec<(PaletteState, Class)>,
    cells: Vec<([i32; 3], usize)>,
}

impl<S: Eq + Hash> Capture<S> {
    pub fn new(limits: &'static Limits) -> Self {
        Self {
            limits,
            met: HashMap::new(),
            palette: Vec::new(),
            cells: Vec::new(),
        }
    }

    /// The block at `pos` from the box's corner. `read` is asked once for each state.
    pub fn add(
        &mut self,
        pos: [i32; 3],
        state: S,
        read: impl FnOnce() -> Option<(PaletteState, Class)>,
    ) -> Result<(), OverLimit> {
        let palette = &mut self.palette;
        let index = *self.met.entry(state).or_insert_with(|| {
            let new = read().filter(|(state, _)| state.name() != AIR)?;
            palette.push(new);
            Some(palette.len() - 1)
        });
        let Some(index) = index else { return Ok(()) };
        if self.cells.len() == self.limits.blocks || self.palette.len() > self.limits.palette {
            return Err(OverLimit);
        }
        self.cells.push((pos, index));
        Ok(())
    }

    /// `buildInfoList`'s order (each class by y, then x, then z) and palette (in that order of
    /// first use), structure voids then renamed to air (`replaceStructureVoidWithAir`).
    pub fn finish(mut self, size: [i32; 3]) -> Structure {
        self.cells
            .sort_unstable_by_key(|&([x, y, z], i)| (self.palette[i].1, y, x, z));
        let mut place = vec![None; self.palette.len()];
        let mut order = Vec::new();
        let blocks = self
            .cells
            .iter()
            .map(|&(pos, i)| BlockInfo {
                pos,
                state: *place[i].get_or_insert_with(|| {
                    order.push(i);
                    order.len() - 1
                }),
                nbt: None,
            })
            .collect();
        let palette = order
            .iter()
            .map(|&i| match &self.palette[i].0 {
                state if state.name() == STRUCTURE_VOID => state.renamed(AIR),
                state => state.clone(),
            })
            .collect();
        Structure {
            data_version: Some(DATA_VERSION),
            size,
            palette,
            blocks,
            entities: Vec::new(),
        }
    }
}

/// What the data of a capture's blocks and entities may still take.
pub struct DataLeft {
    limits: &'static Limits,
    file: usize,
    kept: usize,
    with_data: usize,
}

impl DataLeft {
    pub fn new(limits: &'static Limits) -> Self {
        Self {
            limits,
            file: limits.unpacked,
            kept: limits.bytes,
            with_data: limits.with_data,
        }
    }

    /// A block's data; `keep` says whether a load of the file reads it.
    pub fn block(&mut self, nbt: &Nbt, keep: bool) -> Result<(), OverLimit> {
        let read = self.take(file_bytes(nbt), keep)?;
        self.with_data = self
            .with_data
            .checked_sub(usize::from(read))
            .ok_or(OverLimit)?;
        Ok(())
    }

    /// The entity after `before` others.
    pub fn entity(&mut self, entity: &EntityInfo, before: usize) -> Result<(), OverLimit> {
        if before >= self.limits.entities {
            return Err(OverLimit);
        }
        self.take(ENTITY + file_bytes(&entity.nbt), true).map(drop)
    }

    /// Whether a load reads the tag: one over the limit for a single one is left out.
    fn take(&mut self, bytes: usize, keep: bool) -> Result<bool, OverLimit> {
        self.file = self.file.checked_sub(bytes).ok_or(OverLimit)?;
        let read = keep && bytes <= self.limits.data;
        if read {
            self.kept = self.kept.checked_sub(bytes).ok_or(OverLimit)?;
        }
        Ok(read)
    }
}

/// The bytes of an entity's `pos`, `blockPos` and the name of its `nbt`.
const ENTITY: usize = 70;

/// The bytes a tag takes in a file, without its type and name.
fn file_bytes(tag: &Nbt) -> usize {
    // `DataOutput.writeUTF`: two bytes for a nul, six for a character past U+FFFF.
    let text = |s: &str| {
        let longer = |c| match c {
            '\0' => 1,
            '\u{10000}'.. => 2,
            _ => 0,
        };
        2 + s.len() + s.chars().map(longer).sum::<usize>()
    };
    match tag {
        Nbt::Byte(_) => 1,
        Nbt::Short(_) => 2,
        Nbt::Int(_) | Nbt::Float(_) => 4,
        Nbt::Long(_) | Nbt::Double(_) => 8,
        Nbt::ByteArray(v) => 4 + v.len(),
        Nbt::IntArray(v) => 4 + 4 * v.len(),
        Nbt::LongArray(v) => 4 + 8 * v.len(),
        Nbt::String(s) => text(s),
        Nbt::List(l) => {
            // In a list of several types, each that is no compound is put in one, named "".
            let kind = std::mem::discriminant::<Nbt>;
            let mixed = l.iter().any(|t| kind(t) != kind(&l[0]));
            let wrapped = |t: &Nbt| mixed && !matches!(t, Nbt::Compound(_));
            let element = |t| file_bytes(t) + 4 * usize::from(wrapped(t));
            5 + l.iter().map(element).sum::<usize>()
        }
        Nbt::Compound(c) => {
            let field = |(key, value): (&String, &Nbt)| 1 + text(key) + file_bytes(value);
            1 + c.iter().map(field).sum::<usize>()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SMALL: Limits = Limits {
        unpacked: 100,
        blocks: 3,
        palette: 2,
        entities: 2,
        with_data: 2,
        bytes: 40,
        data: 20,
        ..Limits::FILE
    };

    fn state(name: &str) -> Option<(PaletteState, Class)> {
        let state = PaletteState::new(name.to_owned(), Default::default()).unwrap();
        Some((state, Class::Full))
    }

    #[test]
    fn a_capture_stops_at_the_block_over_the_limit_and_air_is_none() {
        let mut c = Capture::new(&SMALL);
        for x in 0..50 {
            assert_eq!(c.add([x, 1, 0], 0, || state(AIR)), Ok(()));
        }
        for x in 0..3 {
            assert_eq!(c.add([x, 0, 0], 1, || state("a:b")), Ok(()));
        }
        assert_eq!(c.add([0, 1, 0], 0, || panic!("read twice")), Ok(()));
        assert_eq!(c.add([3, 0, 0], 1, || state("a:b")), Err(OverLimit));
        assert_eq!(c.finish([50, 2, 1]).blocks.len(), 3);
    }

    #[test]
    fn a_capture_stops_at_the_state_over_the_limit() {
        let mut c = Capture::new(&SMALL);
        assert_eq!(c.add([0; 3], 0, || state("a:a")), Ok(()));
        assert_eq!(c.add([0, 1, 0], 1, || state("a:b")), Ok(()));
        assert_eq!(c.add([0, 2, 0], 2, || state("a:c")), Err(OverLimit));
    }

    #[test]
    fn data_is_counted_as_a_load_of_the_file_counts_it() {
        let data = |n: usize| Nbt::ByteArray(vec![0; n - 4]);
        let left = || DataLeft::new(&SMALL);
        // Blocks with data that is read.
        let mut l = left();
        assert_eq!(l.block(&data(5), true), Ok(()));
        assert_eq!(l.block(&data(5), true), Ok(()));
        assert_eq!(l.block(&data(5), false), Ok(()));
        assert_eq!(l.block(&data(21), true), Ok(()));
        assert_eq!(l.block(&data(5), true), Err(OverLimit));
        // The file's bytes.
        let mut l = left();
        assert_eq!(l.block(&data(100), false), Ok(()));
        assert_eq!(l.block(&data(4), false), Err(OverLimit));
        // Entities, and the bytes read.
        let entity = |n| EntityInfo {
            pos: [0.0; 3],
            block_pos: [0; 3],
            nbt: data(n),
        };
        let mut l = left();
        assert_eq!(l.entity(&entity(5), 2), Err(OverLimit));
        assert_eq!(l.entity(&entity(30), 1), Ok(()));
        assert_eq!(l.entity(&entity(5), 1), Err(OverLimit));
        let mut l = left();
        assert_eq!(l.block(&data(20), true), Ok(()));
        assert_eq!(l.block(&data(20), true), Ok(()));
        assert_eq!(l.block(&data(5), true), Err(OverLimit));
    }

    #[test]
    fn a_tags_bytes_are_those_of_the_file() {
        let tag = Nbt::compound([
            ("a", Nbt::String("x\0\u{1f600}".into())),
            ("b", Nbt::List(vec![Nbt::Int(1), Nbt::Int(2)])),
            ("c", Nbt::LongArray(vec![1])),
            ("d", Nbt::Compound(Default::default())),
        ]);
        // Each field has 4 bytes of type and name.
        assert_eq!(
            file_bytes(&tag),
            4 * 4 + (2 + 9) + (5 + 8) + (4 + 8) + 1 + 1
        );
    }

    /// Whether blocks of `states` kinds, `with` of them holding data, and entities are captured,
    /// and whether their file is read.
    fn both(
        limits: &'static Limits,
        [blocks, states, with, entities]: [usize; 4],
        data: usize,
    ) -> (bool, bool) {
        use crate::schematic_file::{read, tests as files};
        let mixed = || Nbt::List(vec![Nbt::Int(1), Nbt::Byte(1)]);
        let tag = || Nbt::compound([("a", Nbt::ByteArray(vec![0; data])), ("b", mixed())]);
        let capture = |limits: &'static Limits| {
            let mut c = Capture::new(limits);
            for i in 0..blocks {
                let kind = i % states;
                c.add([i as i32, 0, 0], kind, || state(&format!("a:{kind}")))?;
            }
            let mut s = c.finish([blocks as i32, 1, 1]);
            let mut left = DataLeft::new(limits);
            for b in &mut s.blocks[..with] {
                left.block(&tag(), true)?;
                b.nbt = Some(tag());
            }
            for before in 0..entities {
                let e = EntityInfo {
                    pos: [0.0; 3],
                    block_pos: [0; 3],
                    nbt: tag(),
                };
                left.entity(&e, before)?;
                s.entities.push(e);
            }
            Ok::<_, OverLimit>(s)
        };
        let all = files::file(&capture(&Limits::FILE).unwrap().to_nbt());
        // The unpacked size is checked as the file is unpacked.
        let reads =
            all.len() <= limits.unpacked && read(&all, limits, |_| true, files::decode).is_some();
        (capture(limits).is_ok(), reads)
    }

    #[test]
    fn a_capture_is_given_up_only_where_its_file_would_be_refused() {
        static ROOM: Limits = Limits {
            unpacked: 12_000,
            blocks: 40,
            palette: 6,
            entities: 5,
            with_data: 7,
            bytes: 4000,
            data: 600,
            ..Limits::FILE
        };
        for (at, over) in [
            (([40, 1, 0, 0], 1), ([41, 1, 0, 0], 1)),
            (([40, 6, 0, 0], 1), ([40, 7, 0, 0], 1)),
            (([40, 1, 7, 0], 1), ([40, 1, 8, 0], 1)),
            (([40, 1, 0, 5], 1), ([40, 1, 0, 6], 1)),
        ] {
            assert_eq!(both(&ROOM, at.0, at.1), (true, true), "{at:?}");
            assert_eq!(both(&ROOM, over.0, over.1), (false, false), "{over:?}");
        }
        for blocks in 1..9 {
            for entities in 0..6 {
                for data in (0..900).step_by(37).chain(480..600) {
                    let sizes = [blocks, 1, blocks, entities];
                    let (captured, read) = both(&ROOM, sizes, data);
                    assert!(captured || !read, "{sizes:?} {data}");
                }
            }
        }
    }
}
