//! Create's schematic files and items (`content/schematics`): vanilla structure templates
//! (`StructureTemplate.save`/`load`, the `.nbt` files Create writes with `SchematicExport` and
//! reads with `SchematicItem.loadSchematic`), their placement transforms (`StructureTemplate
//! .transform`, `BlockState.mirror`/`rotate`), the schematic item's data and the block facts the
//! printer reads of each palette entry, resolved once per loaded schematic.
//!
//! `crate::gzip` handles schematic file framing and compression. The glue converts this NBT
//! tree to and from the Sunrise mod API's `Tag` for binary serialization.

use crate::copycat::{dir_name, dir_named};
use crate::glue::Glue;
use crate::kinetics::{Axis, Dir};
use crate::schematic_capture::Capture;
use crate::schematic_file::Limits;
use crate::track::TrackShape;
use std::collections::BTreeMap;

/// An NBT tag (`net.minecraft.nbt.Tag`); floats keep their bit patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(u32),
    Double(u64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<Nbt>),
    Compound(BTreeMap<String, Nbt>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

/// A tag as bytes: a tree takes up to a hundred times the memory its tag took in the file, too
/// much for what a cannon keeps while it prints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packed(Box<[u8]>);

impl Packed {
    pub fn new(tag: &Nbt) -> Packed {
        let mut out = Vec::new();
        pack(tag, &mut out);
        Packed(out.into())
    }

    pub fn unpack(&self) -> Nbt {
        unpack(&mut &*self.0)
    }

    /// The bytes it takes.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

fn pack(tag: &Nbt, out: &mut Vec<u8>) {
    fn put(kind: u8, len: usize, out: &mut Vec<u8>) {
        out.push(kind);
        out.extend((len as u32).to_le_bytes());
    }
    let mut number = |kind, bytes: &[u8]| {
        out.push(kind);
        out.extend(bytes);
    };
    match tag {
        Nbt::Byte(v) => number(0, &v.to_le_bytes()),
        Nbt::Short(v) => number(1, &v.to_le_bytes()),
        Nbt::Int(v) => number(2, &v.to_le_bytes()),
        Nbt::Long(v) => number(3, &v.to_le_bytes()),
        Nbt::Float(v) => number(4, &v.to_le_bytes()),
        Nbt::Double(v) => number(5, &v.to_le_bytes()),
        Nbt::ByteArray(v) => {
            put(6, v.len(), out);
            out.extend(v);
        }
        Nbt::String(v) => {
            put(7, v.len(), out);
            out.extend(v.as_bytes());
        }
        Nbt::List(v) => {
            put(8, v.len(), out);
            v.iter().for_each(|t| pack(t, out));
        }
        Nbt::Compound(v) => {
            put(9, v.len(), out);
            for (key, t) in v {
                out.extend((key.len() as u32).to_le_bytes());
                out.extend(key.as_bytes());
                pack(t, out);
            }
        }
        Nbt::IntArray(v) => {
            put(10, v.len(), out);
            out.extend(v.iter().flat_map(|v| v.to_le_bytes()));
        }
        Nbt::LongArray(v) => {
            put(11, v.len(), out);
            out.extend(v.iter().flat_map(|v| v.to_le_bytes()));
        }
    }
}

/// Reads what [`pack`] wrote.
fn unpack(from: &mut &[u8]) -> Nbt {
    fn take<const N: usize>(from: &mut &[u8]) -> [u8; N] {
        let (head, rest) = from.split_first_chunk().expect("packed whole");
        *from = rest;
        *head
    }
    fn len(from: &mut &[u8]) -> usize {
        u32::from_le_bytes(take(from)) as usize
    }
    fn bytes(from: &mut &[u8]) -> Vec<u8> {
        let len = len(from);
        let (head, rest) = from.split_at(len);
        *from = rest;
        head.to_vec()
    }
    let text = |from: &mut &[u8]| String::from_utf8(bytes(from)).expect("packed from a string");
    let [kind] = take(from);
    match kind {
        0 => Nbt::Byte(i8::from_le_bytes(take(from))),
        1 => Nbt::Short(i16::from_le_bytes(take(from))),
        2 => Nbt::Int(i32::from_le_bytes(take(from))),
        3 => Nbt::Long(i64::from_le_bytes(take(from))),
        4 => Nbt::Float(u32::from_le_bytes(take(from))),
        5 => Nbt::Double(u64::from_le_bytes(take(from))),
        6 => Nbt::ByteArray(bytes(from)),
        7 => Nbt::String(text(from)),
        8 => Nbt::List((0..len(from)).map(|_| unpack(from)).collect()),
        9 => Nbt::Compound((0..len(from)).map(|_| (text(from), unpack(from))).collect()),
        10 => Nbt::IntArray(
            (0..len(from))
                .map(|_| i32::from_le_bytes(take(from)))
                .collect(),
        ),
        _ => Nbt::LongArray(
            (0..len(from))
                .map(|_| i64::from_le_bytes(take(from)))
                .collect(),
        ),
    }
}

impl Nbt {
    pub fn compound<'a>(entries: impl IntoIterator<Item = (&'a str, Nbt)>) -> Nbt {
        Nbt::Compound(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )
    }
    pub fn get(&self, key: &str) -> Option<&Nbt> {
        match self {
            Nbt::Compound(c) => c.get(key),
            _ => None,
        }
    }
    pub(crate) fn int(&self) -> Option<i32> {
        match self {
            Nbt::Int(v) => Some(*v),
            Nbt::Byte(v) => Some(i32::from(*v)),
            Nbt::Short(v) => Some(i32::from(*v)),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Nbt::String(s) => Some(s),
            _ => None,
        }
    }
    /// `VecHelper.readNBT`: a list of doubles as a vector, each missing or non-double axis 0.
    pub fn doubles3(&self) -> [f64; 3] {
        let mut out = [0.0; 3];
        if let Nbt::List(l) = self {
            for (o, v) in out.iter_mut().zip(l) {
                if let Nbt::Double(bits) = v {
                    *o = f64::from_bits(*bits);
                }
            }
        }
        out
    }
    /// An exact coordinate triple in the file, without defaulting missing or invalid axes.
    pub(crate) fn coords3(&self) -> Option<[i32; 3]> {
        match self {
            Nbt::List(l) => {
                let [x, y, z] = l.as_slice() else { return None };
                Some([x.int()?, y.int()?, z.int()?])
            }
            Nbt::IntArray(a) => a.as_slice().try_into().ok(),
            _ => None,
        }
    }

    /// `ListTag.getInt(i)` over a list of ints, or an int array, as three coordinates.
    fn ints3(&self) -> [i32; 3] {
        let mut out = [0; 3];
        match self {
            Nbt::List(l) => {
                for (o, v) in out.iter_mut().zip(l) {
                    *o = v.int().unwrap_or(0);
                }
            }
            Nbt::IntArray(a) => {
                for (o, v) in out.iter_mut().zip(a) {
                    *o = *v;
                }
            }
            _ => {}
        }
        out
    }
}

fn int_list(v: [i32; 3]) -> Nbt {
    Nbt::List(v.iter().map(|i| Nbt::Int(*i)).collect())
}

/// `SharedConstants.getCurrentVersion().getDataVersion()` of Create 6.0.11's game (1.21.1), which
/// `NbtUtils.addCurrentDataVersion` writes into each schematic.
pub const DATA_VERSION: i32 = 3955;

/// A palette entry (`NbtUtils.writeBlockState`): the block and its properties.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaletteState {
    name: String,
    properties: BTreeMap<String, String>,
    rotation: Option<u8>,
    item_count: u8,
}

impl PaletteState {
    pub(crate) fn renamed(&self, name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..self.clone()
        }
    }

    /// Parse the numeric properties Create uses before the game resolves the rest of the state.
    pub fn new(name: String, properties: BTreeMap<String, String>) -> Option<Self> {
        let parse = |value: &str, range: std::ops::RangeInclusive<u8>| {
            value.parse::<u8>().ok().filter(|n| range.contains(n))
        };
        // Identifier.bySeparator defaults unqualified names to minecraft.
        let minecraft = name
            .strip_prefix("minecraft:")
            .or_else(|| name.strip_prefix(':'))
            .or_else(|| (!name.contains(':')).then_some(name.as_str()));
        let rotation = match properties.get("rotation") {
            // BlockStateProperties.ROTATION_16 uses RotationSegment's 0..=15.
            Some(value) if minecraft.is_some() => Some(parse(value, 0..=15)?),
            // Keep the existing port transform for numeric foreign properties, without
            // restricting what their registries may store. Non-numeric values stay opaque.
            Some(value) => legacy_rotation(value),
            None => None,
        };
        // BlockStateProperties.EGGS, PICKLES and LAYERS, with their blocks' default of one.
        let count_property = match minecraft {
            Some("turtle_egg") => Some(("eggs", 4)),
            Some("sea_pickle") => Some(("pickles", 4)),
            Some("snow") => Some(("layers", 8)),
            _ => None,
        };
        let item_count =
            match count_property.and_then(|(key, max)| Some((properties.get(key)?, max))) {
                Some((value, max)) => parse(value, 1..=max)?,
                None => 1,
            };
        Some(Self {
            name,
            properties,
            rotation,
            item_count,
        })
    }

    /// `NbtUtils.readBlockState`.
    fn from_nbt(t: &Nbt) -> Option<Self> {
        let name = t
            .get("Name")
            .or_else(|| t.get("id"))
            .and_then(Nbt::text)
            .unwrap_or(AIR)
            .to_owned();
        let properties = match t.get("Properties").or_else(|| t.get("properties")) {
            Some(Nbt::Compound(p)) => p
                .iter()
                .map(|(k, v)| Some((k.clone(), v.text()?.to_owned())))
                .collect::<Option<_>>()?,
            None => BTreeMap::new(),
            Some(_) => return None,
        };
        Self::new(name, properties)
    }

    /// A copycat's material in a schematic: the compound Java writes, or the port's state text.
    pub fn saved(material: &Nbt) -> Option<Self> {
        match material {
            Nbt::Compound(_) => Self::from_nbt(material),
            Nbt::String(text) if !text.is_empty() => {
                let (name, rest) = text.split_once('[').unwrap_or((text, ""));
                let properties = rest
                    .trim_end_matches(']')
                    .split(',')
                    .filter_map(|p| p.split_once('='))
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect();
                Self::new(name.to_owned(), properties)
            }
            _ => None,
        }
    }

    pub fn air() -> Self {
        Self {
            name: AIR.into(),
            properties: BTreeMap::new(),
            rotation: None,
            item_count: 1,
        }
    }

    pub fn properties(&self) -> &BTreeMap<String, String> {
        &self.properties
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn property(&self, key: &str) -> Option<&str> {
        self.properties.get(key).map(String::as_str)
    }

    /// `name[key=value,...]`.
    pub fn text(&self) -> String {
        let all: Vec<_> = (self.properties.iter())
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        match all.is_empty() {
            true => self.name.clone(),
            false => format!("{}[{}]", self.name, all.join(",")),
        }
    }

    pub fn into_parts(self) -> (String, BTreeMap<String, String>) {
        (self.name, self.properties)
    }

    /// `info.state.mirror(mirror).rotate(rotation)`, as `StructureTemplate.placeInWorld` turns
    /// each block. The sixteen-step angle was parsed when the palette was read.
    pub fn transformed(&self, mirror: Mirror, rotation: Rotation) -> Self {
        let mut state = self.clone();
        mirror_properties(
            &state.name,
            &mut state.properties,
            mirror,
            &mut state.rotation,
        );
        rotate_properties(
            &state.name,
            &mut state.properties,
            rotation,
            &mut state.rotation,
        );
        state
    }
}

/// `StructureBlockInfo`: a block's position in the template, its palette index and its block
/// entity's data.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockInfo {
    pub pos: [i32; 3],
    pub state: usize,
    pub nbt: Option<Nbt>,
}

/// `StructureEntityInfo`, kept as read: where in the template, its block, its saved data.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityInfo {
    pub pos: [f64; 3],
    pub block_pos: [i32; 3],
    pub nbt: Nbt,
}

/// A structure template as `StructureTemplate` holds it: its size, its (first) palette, its
/// blocks in file order and its entities.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Structure {
    pub data_version: Option<i32>,
    pub size: [i32; 3],
    pub palette: Vec<PaletteState>,
    pub blocks: Vec<BlockInfo>,
    pub entities: Vec<EntityInfo>,
}

pub const AIR: &str = "minecraft:air";
pub const STRUCTURE_VOID: &str = "minecraft:structure_void";
pub const SUPER_GLUE: &str = "create:super_glue";

/// How `StructureTemplate.fillFromWorld`'s `buildInfoList` orders a captured block: full blocks
/// first, then the others, then those with a block entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Full,
    Special,
    WithEntity,
}

impl Structure {
    /// `StructureTemplate.load`: `size`, the `palette` (or the first of `palettes`, which a
    /// single-palette placement uses), `blocks` and `entities` (those with `nbt`). A palette entry
    /// is read as `NbtUtils.readBlockState` reads it, `Name` and `Properties` (26.3's `id` and
    /// `properties` too); a missing block name reads as air. Refuses malformed dimensions,
    /// sixteen-step rotations and block records before they reach preview or printing.
    ///
    /// The blocks are [`schematic_file::read`](crate::schematic_file::read)'s.
    pub(crate) fn without_blocks(tag: &Nbt) -> Option<Structure> {
        let size = match tag.get("size") {
            Some(size) => size.coords3()?,
            None => [0; 3],
        };
        // `StructureTemplate` starts at Vec3i.ZERO; a placeable template needs all axes positive.
        if size != [0; 3] && size.into_iter().any(|axis| axis <= 0) {
            return None;
        }
        let palette_list = match tag.get("palette") {
            Some(Nbt::List(p)) => p.as_slice(),
            _ => &[],
        };
        let palette = palette_list
            .iter()
            .map(PaletteState::from_nbt)
            .collect::<Option<Vec<_>>>()?;
        let entities: Vec<_> = match tag.get("entities") {
            Some(Nbt::List(l)) => l
                .iter()
                .filter_map(|e| {
                    let nbt = e.get("nbt").filter(|n| matches!(n, Nbt::Compound(_)))?;
                    let mut pos = [0.0; 3];
                    if let Some(Nbt::List(p)) = e.get("pos") {
                        for (o, v) in pos.iter_mut().zip(p) {
                            if let Nbt::Double(bits) = v {
                                *o = f64::from_bits(*bits);
                            }
                        }
                    }
                    Some(EntityInfo {
                        pos,
                        block_pos: e.get("blockPos").map_or([0; 3], Nbt::ints3),
                        nbt: nbt.clone(),
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        if size == [0; 3] && !entities.is_empty() {
            return None;
        }
        Some(Structure {
            data_version: tag.get("DataVersion").and_then(Nbt::int),
            size,
            palette,
            blocks: Vec::new(),
            entities,
        })
    }

    /// A block record's palette index, when it and `pos` are inside the template.
    pub(crate) fn state_at(&self, pos: [i32; 3], state: i32) -> Option<usize> {
        let state = usize::try_from(state).ok()?;
        (state < self.palette.len()
            && pos
                .into_iter()
                .zip(self.size)
                .all(|(p, n)| (0..n).contains(&p)))
        .then_some(state)
    }

    /// `StructureTemplate.save`: `DataVersion`, `size`, `palette`, `blocks` (with `nbt` where a
    /// block has data) and `entities`.
    pub fn to_nbt(&self) -> Nbt {
        let palette = self
            .palette
            .iter()
            .map(|p| {
                let mut c = BTreeMap::new();
                c.insert("Name".to_owned(), Nbt::String(p.name.clone()));
                if !p.properties.is_empty() {
                    c.insert(
                        "Properties".to_owned(),
                        Nbt::Compound(
                            p.properties
                                .iter()
                                .map(|(k, v)| (k.clone(), Nbt::String(v.clone())))
                                .collect(),
                        ),
                    );
                }
                Nbt::Compound(c)
            })
            .collect();
        let blocks = self
            .blocks
            .iter()
            .map(|b| {
                let mut c = BTreeMap::new();
                c.insert("pos".to_owned(), int_list(b.pos));
                c.insert("state".to_owned(), Nbt::Int(b.state as i32));
                if let Some(n) = &b.nbt {
                    c.insert("nbt".to_owned(), n.clone());
                }
                Nbt::Compound(c)
            })
            .collect();
        let entities = self
            .entities
            .iter()
            .map(|e| {
                Nbt::compound([
                    (
                        "pos",
                        Nbt::List(e.pos.iter().map(|v| Nbt::Double(v.to_bits())).collect()),
                    ),
                    ("blockPos", int_list(e.block_pos)),
                    ("nbt", e.nbt.clone()),
                ])
            })
            .collect();
        Nbt::compound([
            (
                "DataVersion",
                Nbt::Int(self.data_version.unwrap_or(DATA_VERSION)),
            ),
            ("size", int_list(self.size)),
            ("palette", Nbt::List(palette)),
            ("blocks", Nbt::List(blocks)),
            ("entities", Nbt::List(entities)),
        ])
    }

    /// `SchematicAndQuillItem.clampGlueBoxes` for the area `min..=max` this structure was captured
    /// from: its glue entities replaced by each of `glue` cropped to the area. A glue entity is
    /// saved at its world position (the box's centre in x and z, its floor in y) with its box
    /// (`From`, `To`) relative to that.
    pub fn clamp_glue_boxes(&mut self, min: [i32; 3], max: [i32; 3], glue: &[Glue]) {
        let doubles = |v: [f64; 3]| Nbt::List(v.iter().map(|d| Nbt::Double(d.to_bits())).collect());
        self.entities
            .retain(|e| e.nbt.get("id").and_then(Nbt::text) != Some(SUPER_GLUE));
        for area in glue.iter().filter_map(|g| g.cropped(min, max)) {
            let lo = area.min.map(f64::from);
            let hi = area.max.map(|v| f64::from(v) + 1.0);
            let at = [(lo[0] + hi[0]) / 2.0, lo[1], (lo[2] + hi[2]) / 2.0];
            let pos = [0, 1, 2].map(|i| at[i] - f64::from(min[i]));
            self.entities.push(EntityInfo {
                pos,
                block_pos: pos.map(|v| v.floor() as i32),
                nbt: Nbt::compound([
                    ("id", Nbt::String(SUPER_GLUE.into())),
                    ("Pos", doubles(at)),
                    ("From", doubles([0, 1, 2].map(|i| lo[i] - at[i]))),
                    ("To", doubles([0, 1, 2].map(|i| hi[i] - at[i]))),
                ]),
            });
        }
    }

    /// `SchematicExport.saveSchematic`'s template: `fillFromWorld(level, origin, bounds, true,
    /// Blocks.AIR)` over the captured cells (position from the origin, block, class), air left
    /// out; `buildInfoList`'s order (each class by y, then x, then z) and palette (in that order
    /// of first use); then `replaceStructureVoidWithAir` renames structure voids in the palette.
    pub fn capture(
        size: [i32; 3],
        cells: impl IntoIterator<Item = ([i32; 3], PaletteState, Class)>,
    ) -> Structure {
        let mut capture = Capture::new(&Limits::FILE);
        for (pos, state, class) in cells {
            let known = capture.add(pos, state.clone(), || Some((state, class)));
            debug_assert!(known.is_ok(), "`Limits::FILE` has no such limit");
        }
        capture.finish(size)
    }
}

/// `net.minecraft.world.level.block.Rotation`, in its ordinal order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Rotation {
    #[default]
    None,
    Clockwise90,
    Clockwise180,
    Counterclockwise90,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [
        Rotation::None,
        Rotation::Clockwise90,
        Rotation::Clockwise180,
        Rotation::Counterclockwise90,
    ];
    /// `Rotation.name()`.
    pub fn name(self) -> &'static str {
        [
            "NONE",
            "CLOCKWISE_90",
            "CLOCKWISE_180",
            "COUNTERCLOCKWISE_90",
        ][self as usize]
    }
    /// `Rotation.valueOf`, ignoring case; also the serialized names (`clockwise_90`, `180`).
    pub fn parse(s: &str) -> Option<Rotation> {
        let s = s.to_ascii_uppercase();
        Rotation::ALL
            .into_iter()
            .find(|r| r.name() == s)
            .or(match s.as_str() {
                "180" => Some(Rotation::Clockwise180),
                _ => None,
            })
    }
    /// Quarter turns clockwise (seen from above).
    pub(crate) fn quarters(self) -> usize {
        [0, 1, 2, 3][self as usize]
    }
}

/// `net.minecraft.world.level.block.Mirror`, in its ordinal order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mirror {
    #[default]
    None,
    LeftRight,
    FrontBack,
}

impl Mirror {
    pub const ALL: [Mirror; 3] = [Mirror::None, Mirror::LeftRight, Mirror::FrontBack];
    pub fn name(self) -> &'static str {
        ["NONE", "LEFT_RIGHT", "FRONT_BACK"][self as usize]
    }
    pub fn parse(s: &str) -> Option<Mirror> {
        let s = s.to_ascii_uppercase();
        Mirror::ALL.into_iter().find(|m| m.name() == s)
    }
}

/// `StructureTemplate.transform(pos, mirror, rotation, pivot)`.
pub fn transform(pos: [i32; 3], mirror: Mirror, rotation: Rotation, pivot: [i32; 3]) -> [i32; 3] {
    let [mut x, y, mut z] = pos;
    // Blocks are already bounded by the template; other callers, such as entity positions,
    // can pass any BlockPos. Use the same 32-bit arithmetic as StructureTemplate.transform.
    match mirror {
        Mirror::LeftRight => z = z.wrapping_neg(),
        Mirror::FrontBack => x = x.wrapping_neg(),
        Mirror::None => {}
    }
    let (l, i1) = (pivot[0], pivot[2]);
    match rotation {
        Rotation::Counterclockwise90 => [
            l.wrapping_sub(i1).wrapping_add(z),
            y,
            l.wrapping_add(i1).wrapping_sub(x),
        ],
        Rotation::Clockwise90 => [
            l.wrapping_add(i1).wrapping_sub(z),
            y,
            i1.wrapping_sub(l).wrapping_add(x),
        ],
        Rotation::Clockwise180 => [
            l.wrapping_mul(2).wrapping_sub(x),
            y,
            i1.wrapping_mul(2).wrapping_sub(z),
        ],
        Rotation::None => [x, y, z],
    }
}

/// `StructureTemplate.transform(Vec3, ..)`: an entity's position in the template turned and
/// mirrored about `pivot` (a block's corner, so the far side is one further).
pub fn transform_vec(
    pos: [f64; 3],
    mirror: Mirror,
    rotation: Rotation,
    pivot: [i32; 3],
) -> [f64; 3] {
    let [mut x, y, mut z] = pos;
    let mirrored = match mirror {
        Mirror::LeftRight => {
            z = 1.0 - z;
            true
        }
        Mirror::FrontBack => {
            x = 1.0 - x;
            true
        }
        Mirror::None => false,
    };
    let (i, j) = (f64::from(pivot[0]), f64::from(pivot[2]));
    match rotation {
        Rotation::Counterclockwise90 => [i - j + z, y, i + j + 1.0 - x],
        Rotation::Clockwise90 => [i + j + 1.0 - z, y, j - i + x],
        Rotation::Clockwise180 => [i + i + 1.0 - x, y, j + j + 1.0 - z],
        Rotation::None if mirrored => [x, y, z],
        Rotation::None => pos,
    }
}

/// `Entity.rotate(rotation) + Entity.mirror(mirror) - yRot`: an entity's yaw after its
/// template is placed turned and mirrored.
pub fn transform_yaw(yaw: f32, mirror: Mirror, rotation: Rotation) -> f32 {
    let wrap = |v: f32| {
        let mut v = v % 360.0;
        if v >= 180.0 {
            v -= 360.0;
        }
        if v < -180.0 {
            v += 360.0;
        }
        v
    };
    let f = wrap(yaw);
    let rotated = match rotation {
        Rotation::Clockwise180 => f + 180.0,
        Rotation::Counterclockwise90 => f + 270.0,
        Rotation::Clockwise90 => f + 90.0,
        Rotation::None => f,
    };
    let mirrored = match mirror {
        Mirror::FrontBack => -f,
        Mirror::LeftRight => 180.0 - f,
        Mirror::None => f,
    };
    rotated + mirrored - yaw
}

/// A horizontal direction's turn and mirror (`Rotation.rotate`, `Mirror.mirror`), by name.
pub fn transform_dir(d: &str, mirror: Mirror, rotation: Rotation) -> String {
    let m = mirror_rotation(mirror, d);
    rotate_dir(&rotate_dir(d, m), rotation)
}

const HORIZONTAL: [&str; 4] = ["north", "east", "south", "west"];

/// `Rotation.rotate(Direction)`: up and down stay.
fn rotate_dir(d: &str, r: Rotation) -> String {
    match HORIZONTAL.iter().position(|h| *h == d) {
        Some(i) => HORIZONTAL[(i + r.quarters()) % 4].to_owned(),
        None => d.to_owned(),
    }
}

/// `Mirror.getRotation(Direction)`: a half turn for a facing along the mirrored axis.
fn mirror_rotation(m: Mirror, facing: &str) -> Rotation {
    match (m, facing) {
        (Mirror::LeftRight, "north" | "south") | (Mirror::FrontBack, "east" | "west") => {
            Rotation::Clockwise180
        }
        _ => Rotation::None,
    }
}

/// `Rotation.rotate(int, 16)` and `Mirror.mirror(int, 16)` of a 16-step `rotation`.
fn rotate16(r: u8, rot: Rotation) -> u8 {
    (r + rot.quarters() as u8 * 4) % 16
}
fn mirror16(r: u8, m: Mirror) -> u8 {
    match m {
        Mirror::LeftRight => (16 - r) % 16,
        Mirror::FrontBack => (24 - r) % 16,
        Mirror::None => r,
    }
}

// Serialized foreign states and the symmetry wand's live states used a 16-step transform for
// integer rotation strings. Compute the residue before arithmetic, including for large angles.
fn legacy_rotation(value: &str) -> Option<u8> {
    value.parse::<i32>().ok().map(|r| r.rem_euclid(16) as u8)
}

const RAIL_SHAPES: [&str; 10] = [
    "north_south",
    "east_west",
    "ascending_east",
    "ascending_west",
    "ascending_north",
    "ascending_south",
    "south_east",
    "south_west",
    "north_west",
    "north_east",
];

/// `RailBlock.rotate` (and the straight rails'): a rail shape turned.
fn rotate_rail(shape: &str, r: Rotation) -> String {
    // Each shape's directions turned clockwise once.
    let cw = |s: &str| -> &'static str {
        match s {
            "north_south" => "east_west",
            "east_west" => "north_south",
            "ascending_east" => "ascending_south",
            "ascending_west" => "ascending_north",
            "ascending_north" => "ascending_east",
            "ascending_south" => "ascending_west",
            "south_east" => "south_west",
            "south_west" => "north_west",
            "north_west" => "north_east",
            "north_east" => "south_east",
            _ => "",
        }
    };
    let mut s = shape.to_owned();
    for _ in 0..r.quarters() {
        let next = cw(&s);
        if next.is_empty() {
            return shape.to_owned();
        }
        s = next.to_owned();
    }
    s
}

/// `RailBlock.mirror`.
fn mirror_rail(shape: &str, m: Mirror) -> String {
    let swap = |a: &str, b: &str| -> Option<String> {
        if shape == a {
            Some(b.into())
        } else if shape == b {
            Some(a.into())
        } else {
            None
        }
    };
    let out = match m {
        Mirror::LeftRight => swap("ascending_north", "ascending_south")
            .or_else(|| swap("south_east", "north_east"))
            .or_else(|| swap("south_west", "north_west")),
        Mirror::FrontBack => swap("ascending_east", "ascending_west")
            .or_else(|| swap("south_east", "south_west"))
            .or_else(|| swap("north_west", "north_east")),
        Mirror::None => None,
    };
    out.unwrap_or_else(|| shape.to_owned())
}

/// A rail, or a cart assembler, which is one with a `rail_type`.
fn is_rail(name: &str, props: &BTreeMap<String, String>) -> bool {
    (name.ends_with("rail") || props.contains_key("rail_type"))
        && props
            .get("shape")
            .is_some_and(|s| RAIL_SHAPES.contains(&s.as_str()))
}

/// `ControllerRailBlock.getPointingTowards`: whether a rail of `shape` runs along z.
fn rail_along_z(shape: &str) -> bool {
    !matches!(shape, "east_west" | "ascending_east" | "ascending_west")
}

/// A controller rail's or cart assembler's `backwards` turned round.
fn toggle(props: &mut BTreeMap<String, String>, key: &str) {
    if let Some(v) = props.get_mut(key) {
        *v = if v == "true" { "false" } else { "true" }.into();
    }
}

fn track_shape(props: &BTreeMap<String, String>) -> Option<TrackShape> {
    props.get("turn")?;
    TrackShape::read(props.get("shape")?)
}

/// `FluidTankBlock.rotateOnce`: the corner a window is in, clockwise.
const TANK_WINDOWS: [&str; 4] = ["window_ne", "window_se", "window_sw", "window_nw"];

fn tank_window(props: &BTreeMap<String, String>) -> Option<usize> {
    let shape = props.get("shape")?;
    TANK_WINDOWS.iter().position(|w| w == shape)
}

/// Whether a turn or a mirror takes the positive end of `axis` to a negative one.
type Reverses<'a> = &'a dyn Fn(&str) -> bool;

fn swap(props: &mut BTreeMap<String, String>, a: &str, b: &str) {
    if let (Some(x), Some(y)) = (props.get(a).cloned(), props.get(b).cloned()) {
        props.insert(a.into(), y);
        props.insert(b.into(), x);
    }
}

fn swap_part(props: &mut BTreeMap<String, String>) {
    if let Some(p) = props.get_mut("part") {
        match p.as_str() {
            "start" => *p = "end".into(),
            "end" => *p = "start".into(),
            _ => {}
        }
    }
}

/// What a block says of the two ends of an axis, before that axis is turned: an encased cogwheel's
/// shafts (`EncasedCogwheelBlock.swapShafts`), a linear chassis' glue (`AbstractChassisBlock`), a
/// chain drive's part (`ChainDriveBlock.reversePart`, along its chain) and the way a saw lying flat
/// cuts (`SawBlock`, along its shaft).
fn turn_ends(props: &mut BTreeMap<String, String>, reverses: Reverses<'_>) {
    let along_first = props.get("axis_along_first").map(|v| v == "true");
    let Some(axis) = props.get("axis").cloned() else {
        let flat = matches!(props.get("facing").map(String::as_str), Some("up" | "down"));
        if let Some(first) = along_first
            && flat
            && reverses(if first { "x" } else { "z" })
        {
            toggle(props, "flipped");
        }
        return;
    };
    if reverses(&axis) {
        swap(props, "top_shaft", "bottom_shaft");
        swap(props, "sticky_top", "sticky_bottom");
    }
    let chain = match (along_first, axis.as_str()) {
        (None, _) => return,
        (Some(true), "x") | (Some(false), "z") => "y",
        (Some(true), _) => "x",
        (Some(false), _) => "z",
    };
    if reverses(chain) {
        swap_part(props);
    }
}

/// `AbstractChassisBlock.rotate` and `mirror`: a radial chassis' glued sides, named by its axis
/// (`before`, now `after`), each where `turn` takes it.
fn turn_glue(
    props: &mut BTreeMap<String, String>,
    before: &str,
    after: &str,
    turn: impl Fn(&str) -> String,
) {
    let axis = |a: &str| match a {
        "x" => Axis::X,
        "y" => Axis::Y,
        _ => Axis::Z,
    };
    let side = |a: &str, d: &str| crate::contraption::radial_side(axis(a), dir_named(d)?);
    let old = props.clone();
    for d in Dir::ALL.map(dir_name) {
        if let Some(from) = side(before, d)
            && let Some(to) = side(after, &turn(d))
            && let Some(glued) = old.get(from)
        {
            props.insert(to.into(), glued.clone());
        }
    }
}

fn is_radial(props: &BTreeMap<String, String>) -> bool {
    props.contains_key("sticky_north") && props.contains_key("axis")
}

/// Whether it is an item vault: Create's has no `facing`, it is the template's, which points nowhere.
fn is_vault(props: &BTreeMap<String, String>) -> bool {
    props.contains_key("large") && props.contains_key("axis")
}

fn is_stairs(props: &BTreeMap<String, String>) -> bool {
    props.contains_key("facing")
        && props.contains_key("half")
        && props.get("shape").is_some_and(|s| {
            matches!(
                s.as_str(),
                "straight" | "inner_left" | "inner_right" | "outer_left" | "outer_right"
            )
        })
}

/// The properties of Create's blocks that [`rotate_state`] and [`mirror_state`] read or change.
pub const TURNED: [&str; 27] = [
    "axis",
    "axis_along_first",
    "backwards",
    "bottom_shaft",
    "east",
    "facing",
    "flipped",
    "half",
    "hinge",
    "large",
    "north",
    "part",
    "rail_type",
    "shape",
    "slope",
    "south",
    "sticky_bottom",
    "sticky_east",
    "sticky_north",
    "sticky_south",
    "sticky_top",
    "sticky_west",
    "top_shaft",
    "turn",
    "west",
    "x",
    "z",
];

/// `BlockState.rotate(rotation)`, by the properties vanilla's and Create's blocks turn: a
/// sixteen-step `rotation`, a rail's `shape`, `facing`, `axis` (x and z swap on a quarter turn),
/// the four sides of fences, walls, panes, wire and vines, and Create's `axis_along_first`
/// (`DirectionalAxisKineticBlock`: it flips on a quarter turn); and what Create's own `rotate`s
/// turn: a track's `shape`, a controller rail's and cart assembler's `backwards`, a tank's corner
/// window, a girder's `x` and `z`, a vertical belt's ends, a radial chassis' glue and
/// [`turn_ends`].
pub fn rotate_state(name: &str, props: &mut BTreeMap<String, String>, r: Rotation) {
    let mut segment = props.get("rotation").and_then(|v| legacy_rotation(v));
    rotate_properties(name, props, r, &mut segment);
}

fn rotate_properties(
    name: &str,
    props: &mut BTreeMap<String, String>,
    r: Rotation,
    segment: &mut Option<u8>,
) {
    if r == Rotation::None {
        return;
    }
    if let Some(n) = segment {
        *n = rotate16(*n, r);
        props.insert("rotation".into(), n.to_string());
    }
    turn_ends(props, &|axis| {
        matches!(
            (r, axis),
            (Rotation::Clockwise180, "x" | "z")
                | (Rotation::Clockwise90, "z")
                | (Rotation::Counterclockwise90, "x")
        )
    });
    if is_rail(name, props) {
        let shape = rotate_rail(&props["shape"], r);
        if r == Rotation::Clockwise180
            || rail_along_z(&shape) == (r == Rotation::Counterclockwise90)
        {
            toggle(props, "backwards");
        }
        props.insert("shape".into(), shape);
    }
    if let Some(shape) = track_shape(props) {
        props.insert("shape".into(), shape.rotate(r).name().into());
    }
    if let Some(i) = tank_window(props) {
        let turned = TANK_WINDOWS[(i + r.quarters()) % 4];
        props.insert("shape".into(), turned.into());
    }
    let vault = is_vault(props);
    if let Some(f) = props.get_mut("facing").filter(|_| !vault) {
        let positive = |d: &str| matches!(d, "south" | "east" | "up");
        let turned = rotate_dir(f, r);
        let reversed = positive(f) != positive(&turned);
        *f = turned;
        // `BeltBlock.rotate`.
        if reversed && props.get("slope").is_some_and(|s| s == "vertical") {
            swap_part(props);
        }
    }
    if is_radial(props) {
        let before = props["axis"].clone();
        let after = match before.as_str() {
            "x" if r != Rotation::Clockwise180 => "z",
            "z" if r != Rotation::Clockwise180 => "x",
            same => same,
        };
        turn_glue(props, &before, after, |d| rotate_dir(d, r));
    }
    if r != Rotation::Clockwise180 {
        // `GirderBlock.rotate` loses the arms along x (it sets both from `Z`), which its
        // neighbours give back only where there are any.
        swap(props, "x", "z");
        if let Some(a) = props.get_mut("axis") {
            match a.as_str() {
                "x" => *a = "z".into(),
                "z" => *a = "x".into(),
                _ => {}
            }
        }
        toggle(props, "axis_along_first");
    }
    if HORIZONTAL.iter().all(|h| props.contains_key(*h)) {
        let old: Vec<String> = HORIZONTAL.iter().map(|h| props[*h].clone()).collect();
        for (i, h) in HORIZONTAL.iter().enumerate() {
            // The side that turns to `h`.
            let from = (i + 4 - r.quarters()) % 4;
            props.insert((*h).into(), old[from].clone());
        }
    }
}

/// `BlockState.mirror(mirror)`: a sixteen-step `rotation` mirrored; stairs (`StairBlock.mirror`:
/// along their facing's axis they turn round and their corners change hands, otherwise they stay);
/// doors (`DoorBlock.mirror`: turned and `hinge` swapped) and chests (`ChestBlock.mirror`: turned
/// and `type` swapped); a rail's `shape`; any other `facing` turned round when it lies along the
/// mirrored axis (`state.rotate(mirror.getRotation(facing))`); the four sides swapped across it;
/// and what Create's own `mirror`s turn, as for [`rotate_state`].
pub fn mirror_state(name: &str, props: &mut BTreeMap<String, String>, m: Mirror) {
    let mut segment = props.get("rotation").and_then(|v| legacy_rotation(v));
    mirror_properties(name, props, m, &mut segment);
}

fn mirror_properties(
    name: &str,
    props: &mut BTreeMap<String, String>,
    m: Mirror,
    segment: &mut Option<u8>,
) {
    if m == Mirror::None {
        return;
    }
    if let Some(n) = segment {
        *n = mirror16(*n, m);
        props.insert("rotation".into(), n.to_string());
        return;
    }
    if is_stairs(props) {
        let facing = props["facing"].clone();
        if mirror_rotation(m, &facing) == Rotation::Clockwise180 {
            let shape = match props["shape"].as_str() {
                "inner_left" => "inner_right",
                "inner_right" => "inner_left",
                "outer_left" => "outer_right",
                "outer_right" => "outer_left",
                s => s,
            }
            .to_owned();
            rotate_properties(name, props, Rotation::Clockwise180, segment);
            props.insert("shape".into(), shape);
        }
        return;
    }
    turn_ends(props, &|axis| {
        matches!(
            (m, axis),
            (Mirror::FrontBack, "x") | (Mirror::LeftRight, "z")
        )
    });
    if is_rail(name, props) {
        let shape = mirror_rail(&props["shape"], m);
        if rail_along_z(&shape) == (m == Mirror::LeftRight) {
            toggle(props, "backwards");
        }
        props.insert("shape".into(), shape);
        return;
    }
    if let Some(shape) = track_shape(props) {
        props.insert("shape".into(), shape.mirror(m).name().into());
        return;
    }
    if let Some(i) = tank_window(props) {
        // The corners across x, or z, from each other.
        let across = if m == Mirror::FrontBack { 3 } else { 1 };
        props.insert("shape".into(), TANK_WINDOWS[i ^ across].into());
        return;
    }
    if is_radial(props) {
        let axis = props["axis"].clone();
        turn_glue(props, &axis, &axis, |d| {
            rotate_dir(d, mirror_rotation(m, d))
        });
        return;
    }
    if let Some(facing) = props.get("facing").filter(|_| !is_vault(props)).cloned() {
        let turn = mirror_rotation(m, &facing);
        rotate_properties(name, props, turn, segment);
        if let Some(h) = props.get_mut("hinge") {
            *h = if h == "left" { "right" } else { "left" }.into();
        }
        if let Some(t) = props.get_mut("type") {
            match t.as_str() {
                "left" => *t = "right".into(),
                "right" => *t = "left".into(),
                _ => {}
            }
        }
        return;
    }
    if HORIZONTAL.iter().all(|h| props.contains_key(*h)) {
        let (a, b) = match m {
            Mirror::LeftRight => ("north", "south"),
            _ => ("east", "west"),
        };
        let (va, vb) = (props[a].clone(), props[b].clone());
        props.insert(a.into(), vb);
        props.insert(b.into(), va);
    }
}

/// The schematic item's data (`AllDataComponents.SCHEMATIC_*`): its file, owner, whether it is
/// deployed, where and how; `bounds` is the template's size (`writeSize`). Kept in the stack's
/// `minecraft:custom_data` under Create's former NBT keys (Horizon adds no component types).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchematicData {
    pub file: Option<String>,
    pub owner: Option<String>,
    pub deployed: Option<bool>,
    pub anchor: Option<[i32; 3]>,
    pub rotation: Rotation,
    pub mirror: Mirror,
    pub bounds: Option<[i32; 3]>,
}

impl SchematicData {
    /// `SchematicItem.create(level, schematic, owner)`: not deployed, anchored at zero, unturned,
    /// with the template's size.
    pub fn written(file: &str, owner: &str, bounds: [i32; 3]) -> Self {
        Self {
            file: Some(file.to_owned()),
            owner: Some(owner.to_owned()),
            deployed: Some(false),
            anchor: Some([0; 3]),
            rotation: Rotation::None,
            mirror: Mirror::None,
            bounds: Some(bounds),
        }
    }

    /// The keys this data takes in `minecraft:custom_data`.
    pub fn to_entries(&self) -> Vec<(&'static str, Nbt)> {
        let mut out = Vec::new();
        if let Some(f) = &self.file {
            out.push(("File", Nbt::String(f.clone())));
        }
        if let Some(o) = &self.owner {
            out.push(("Owner", Nbt::String(o.clone())));
        }
        if let Some(d) = self.deployed {
            out.push(("Deployed", Nbt::Byte(i8::from(d))));
        }
        if let Some(a) = self.anchor {
            out.push(("Anchor", Nbt::IntArray(a.to_vec())));
        }
        if self.anchor.is_some() {
            out.push(("Rotation", Nbt::String(self.rotation.name().into())));
            out.push(("Mirror", Nbt::String(self.mirror.name().into())));
        }
        if let Some(b) = self.bounds {
            out.push(("Bounds", Nbt::IntArray(b.to_vec())));
        }
        out
    }

    /// Read back from `minecraft:custom_data` (`get` gives a key's tag).
    pub fn from_entries<'a>(get: impl Fn(&str) -> Option<&'a Nbt>) -> Self {
        let text = |k: &str| get(k).and_then(Nbt::text).map(str::to_owned);
        let ints = |k: &str| match get(k) {
            Some(Nbt::IntArray(a)) if a.len() == 3 => Some([a[0], a[1], a[2]]),
            _ => None,
        };
        Self {
            file: text("File"),
            owner: text("Owner"),
            deployed: get("Deployed").and_then(Nbt::int).map(|v| v != 0),
            anchor: ints("Anchor"),
            rotation: text("Rotation")
                .and_then(|r| Rotation::parse(&r))
                .unwrap_or_default(),
            mirror: text("Mirror")
                .and_then(|m| Mirror::parse(&m))
                .unwrap_or_default(),
            bounds: ints("Bounds"),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// `FilesHelper.slug`: lower case, each run of non-word characters one `_`.
pub fn slug(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut run = false;
    for c in lower.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            run = false;
        } else if !run {
            out.push('_');
            run = true;
        }
    }
    out
}

/// `SchematicExport.saveSchematic`'s file name: Create's fallback name when empty; without
/// overwriting, `findFirstValidFilename` (the slug, then `_1`, `_2`... while `exists`); `.nbt`
/// added.
pub fn export_name(name: &str, overwrite: bool, exists: impl Fn(&str) -> bool) -> String {
    let mut name = if name.is_empty() {
        "My Schematic".to_owned()
    } else {
        name.to_owned()
    };
    if !overwrite {
        let mut index = 0;
        loop {
            let candidate = if index == 0 {
                format!("{}.nbt", slug(&name))
            } else {
                format!("{}_{index}.nbt", slug(&name))
            };
            index += 1;
            if !exists(&candidate) {
                name = candidate;
                break;
            }
        }
    }
    if !name.ends_with(".nbt") {
        name.push_str(".nbt");
    }
    name
}

/// A file name a player may name on the server (`ServerSchematicLoader`'s path checks: no way
/// out of the player's folder) with Create's `.nbt` format.
pub fn valid_file(name: &str) -> bool {
    !name.is_empty()
        && name.ends_with(".nbt")
        && !name.contains(['/', '\\'])
        && name != ".."
        && !name.starts_with("..")
}

/// Whether a same-name file counts toward the limit before an upload.
#[derive(Clone, Copy)]
pub enum SchematicUpload {
    /// `handleNewUpload` removes a same-name file before counting.
    Table,
    /// `handleInstantSchematic` counts before replacing a same-name file.
    Instant,
}

/// `ServerSchematicLoader`: a player's upload evicts the oldest eligible schematic at the cap.
/// Holds just one candidate across all pages of the player's upload directory.
#[derive(Default)]
pub struct UploadRetention {
    count: usize,
    oldest: Option<(u64, String)>,
}

impl UploadRetention {
    pub fn record(
        &mut self,
        upload: SchematicUpload,
        incoming: &str,
        name: String,
        modified_millis: u64,
    ) {
        if (matches!(upload, SchematicUpload::Table) && name == incoming) || !valid_file(&name) {
            return;
        }
        self.count += 1;
        // For equal modification times, keep the result independent of listing order.
        let candidate = (modified_millis, name);
        if self
            .oldest
            .as_ref()
            .is_none_or(|oldest| candidate < *oldest)
        {
            self.oldest = Some(candidate);
        }
    }

    /// `most` is `maxSchematics`: what a player keeps before the oldest is replaced.
    pub fn evict(self, most: i32) -> Option<String> {
        self.oldest
            .filter(|_| self.count >= most as usize)
            .map(|(_, name)| name)
    }
}

/// `ServerSchematicLoader.validateSchematicSizeOnServer`: `most` is `maxTotalSchematicSize`, in
/// thousands of bytes.
pub fn size_allowed(bytes: u64, most: i32) -> bool {
    bytes <= most as u64 * 1000
}

/// Who may have a schematic read or checked: one a tick on the whole server, the owners waiting
/// for it in turn, and each owner's take at most a tenth of the time, however often a player
/// asks. Create has no such limit.
#[derive(Default)]
pub struct Turns {
    taken: Option<u64>,
    /// The tick an owner's next turn may come.
    rests: BTreeMap<String, u64>,
    /// The next first; an owner's place is their first one's.
    waiting: Vec<Waiting>,
}

/// What an owner waits for: the cannon of a level at a position, or a table's upload
/// or a quill's conversion.
pub type Work = Option<(usize, [i32; 3])>;

struct Waiting {
    owner: String,
    work: Work,
    /// The last tick it asked: who stops asking loses the place.
    asked: u64,
}

impl Turns {
    /// Ticks an owner waits after a file that can't be read, which is logged each time.
    pub const REFUSED: u64 = 20;

    /// Whether `owner` has the turn of tick `now` for `work`; if not, it asks again each tick.
    pub fn take(&mut self, owner: &str, work: Work, now: u64) -> bool {
        let mine = |w: &Waiting| w.work == work && w.owner == owner;
        match self.waiting.iter_mut().find(|w| mine(w)) {
            Some(w) => w.asked = now,
            None => self.waiting.push(Waiting {
                owner: owner.to_owned(),
                work,
                asked: now,
            }),
        }
        self.rests.retain(|_, next| *next > now);
        if self.taken == Some(now) || self.rests.contains_key(owner) {
            return false;
        }
        self.waiting.retain(|w| w.asked + 1 >= now);
        let next = (self.waiting.iter()).position(|w| !self.rests.contains_key(&w.owner));
        let Some(next) = next.filter(|i| mine(&self.waiting[*i])) else {
            return false;
        };
        self.taken = Some(now);
        self.waiting.remove(next);
        // The owner's other work waits behind everyone else's.
        self.waiting.sort_by_key(|w| w.owner == owner);
        true
    }

    /// The turn `owner` had at `now` took `spent`.
    pub fn done(&mut self, owner: &str, now: u64, spent: std::time::Duration, refused: bool) {
        let ticks = (spent.as_millis() / 5) as u64 + 1;
        let ticks = if refused {
            ticks.max(Self::REFUSED)
        } else {
            ticks
        };
        self.rests.insert(owner.to_owned(), now + ticks);
    }
}

/// What a block in a schematic costs (`ItemRequirement.defaultOf`): nothing for air, else its
/// item (`item` names another one) and how many.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    Nothing,
    Item {
        count: u32,
        item: Option<&'static str>,
    },
}

impl PaletteState {
    pub fn need(&self) -> Need {
        let item = |count, item| Need::Item { count, item };
        match self.name.as_str() {
            AIR => Need::Nothing,
            name if name.ends_with("_slab")
                && self.properties.get("type").is_some_and(|t| t == "double") =>
            {
                item(2, None)
            }
            "minecraft:farmland" | "minecraft:dirt_path" => item(1, Some("minecraft:dirt")),
            "minecraft:tall_grass" => item(2, Some("minecraft:short_grass")),
            "minecraft:large_fern" => item(2, Some("minecraft:fern")),
            _ => item(u32::from(self.item_count), None),
        }
    }
}

const CAULDRONS: [&str; 4] = [
    "minecraft:cauldron",
    "minecraft:water_cauldron",
    "minecraft:lava_cauldron",
    "minecraft:powder_snow_cauldron",
];

/// The state the printer reads of a block (`SchematicLevel.processBlockStateForPrinting`: a lit
/// furnace unlit) and aims for (`BlockHelper.setZeroAge`: the first of its age, honey level,
/// hatch, stage, cauldron, composter level and piston extension reset).
pub fn printed_state(name: &mut String, props: &mut BTreeMap<String, String>) {
    if matches!(
        name.as_str(),
        "minecraft:furnace" | "minecraft:blast_furnace" | "minecraft:smoker"
    ) && let Some(lit) = props.get_mut("lit")
    {
        *lit = "false".into();
    }
    for key in ["age", "honey_level", "hatch", "stage"] {
        if let Some(v) = props.get_mut(key) {
            *v = "0".into();
            return;
        }
    }
    if CAULDRONS.contains(&name.as_str()) {
        *name = "minecraft:cauldron".into();
        props.clear();
        return;
    }
    if name == "minecraft:composter"
        && let Some(v) = props.get_mut("level")
    {
        *v = "0".into();
        return;
    }
    if let Some(v) = props.get_mut("extended") {
        *v = "false".into();
    }
}

/// What `BlockHelper.placeSchematicBlock` puts in the world for a printed state: pistons
/// retracted, nothing waterlogged, a composter and any cauldron empty.
pub fn placed_state(name: &mut String, props: &mut BTreeMap<String, String>) {
    if let Some(v) = props.get_mut("extended") {
        *v = "false".into();
    }
    if let Some(v) = props.get_mut("waterlogged") {
        *v = "false".into();
    }
    if name == "minecraft:composter" {
        props.clear();
    } else if CAULDRONS.contains(&name.as_str()) {
        *name = "minecraft:cauldron".into();
        props.clear();
    }
}

/// `SchematicannonBlockEntity.shouldIgnoreBlockState` past its requirement checks: structure
/// voids; the upper half of a double block, a bed's head and a piston head (placed with the
/// rest); a belt's middle segments.
pub fn ignored(name: &str, props: &BTreeMap<String, String>, need: Option<&Need>) -> bool {
    if name == STRUCTURE_VOID {
        return true;
    }
    match need {
        Some(Need::Nothing) | None => return false,
        Some(Need::Item { .. }) => {}
    }
    let p = |k: &str| props.get(k).map(String::as_str);
    if p("half") == Some("upper") {
        return true;
    }
    if p("part") == Some("head") && props.contains_key("occupied") {
        return true;
    }
    if name == "minecraft:piston_head" {
        return true;
    }
    if name == "create:belt" {
        return p("part") == Some("middle");
    }
    false
}

/// The other block a two-block state replaces (`SchematicPrinter.shouldPlaceBlock`'s
/// `toReplaceOther`): toward a bed foot's facing, or above a lower half.
pub fn other_half(props: &BTreeMap<String, String>) -> Option<[i32; 3]> {
    let p = |k: &str| props.get(k).map(String::as_str);
    if p("part") == Some("foot") && props.contains_key("occupied") {
        return match p("facing")? {
            "north" => Some([0, 0, -1]),
            "south" => Some([0, 0, 1]),
            "west" => Some([-1, 0, 0]),
            "east" => Some([1, 0, 0]),
            _ => None,
        };
    }
    (p("half") == Some("lower")).then_some([0, 1, 0])
}

/// `SchematicPrinter.shouldDeferBlock`: gantry carriages, mechanical arms and brittle blocks are
/// printed after the rest (`BlockMovementChecks.isBrittle`; `tagged` is `create:brittle`).
pub fn deferred(
    name: &str,
    props: &BTreeMap<String, String>,
    tagged: impl FnOnce() -> bool,
) -> bool {
    matches!(name, "create:gantry_carriage" | "create:mechanical_arm")
        || crate::movement_checks::brittle(name, props, tagged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_and_instant_uploads_count_same_name_replacements_differently() {
        use SchematicUpload::{Instant, Table};
        let eviction = |upload, incoming: &str, count| {
            let mut retention = UploadRetention::default();
            for i in 0..count {
                // File listing order is not age order.
                retention.record(upload, incoming, format!("{i}.nbt"), 100 - i as u64);
            }
            retention.record(upload, incoming, "notes.txt".into(), 0);
            retention.evict(10)
        };
        let oldest = format!("{}.nbt", 10 - 1);
        assert_eq!(eviction(Table, "new.nbt", 10 - 1), None);
        assert_eq!(eviction(Table, "0.nbt", 10), None);
        assert_eq!(
            eviction(Table, "new.nbt", 10).as_deref(),
            Some(oldest.as_str())
        );
        assert_eq!(
            eviction(Instant, "0.nbt", 10).as_deref(),
            Some(oldest.as_str())
        );
        assert_eq!(
            eviction(Instant, &oldest, 10).as_deref(),
            Some(oldest.as_str())
        );
    }

    #[test]
    fn packed_data_unpacks_to_the_same_tag() {
        let all = Nbt::List(vec![
            Nbt::Byte(-1),
            Nbt::Short(-2),
            Nbt::Int(i32::MIN),
            Nbt::Long(i64::MAX),
            Nbt::Float(f32::NAN.to_bits()),
            Nbt::Double(1.5f64.to_bits()),
            Nbt::ByteArray(vec![1, 255]),
            Nbt::String("\u{e6}\0".into()),
            Nbt::List(Vec::new()),
            Nbt::IntArray(vec![-3, 4]),
            Nbt::LongArray(vec![i64::MIN]),
        ]);
        let tag = Nbt::compound([("", all), ("b", Nbt::compound([]))]);
        assert_eq!(Packed::new(&tag).unpack(), tag);
    }

    const MS: fn(u64) -> std::time::Duration = std::time::Duration::from_millis;

    #[test]
    fn one_turn_a_tick_and_owners_rest_ten_times_what_theirs_took() {
        let mut turns = Turns::default();
        assert!(turns.take("a", None, 5));
        assert!(!turns.take("b", None, 5), "one a tick");
        turns.done("a", 5, MS(50), false);
        assert!(turns.take("b", None, 6), "another owner doesn't wait");
        turns.done("b", 6, MS(0), true);
        assert!(!turns.take("a", None, 15));
        assert!(turns.take("a", None, 16));
        turns.done("a", 16, MS(0), false);
        assert!(turns.take("a", None, 17));
        assert!(!turns.take("b", None, 5 + Turns::REFUSED));
        assert!(turns.take("b", None, 6 + Turns::REFUSED));
        assert!(turns.rests.is_empty() && turns.waiting.is_empty());
    }

    #[test]
    fn quick_work_asked_for_first_every_tick_keeps_nobody_waiting() {
        let cannon = |x| Some((0, [x, 0, 0]));
        // An upload and many cannons of one owner, always asking before the others.
        let mut asking: Vec<_> = (0..50).map(|x| ("a", cannon(x))).collect();
        asking.insert(0, ("a", None));
        asking.extend([("b", cannon(50)), ("c", None)]);
        let mut turns = Turns::default();
        let mut had = Vec::new();
        for now in 0..300 {
            for &(owner, work) in &asking {
                if turns.take(owner, work, now) {
                    turns.done(owner, now, MS(0), false);
                    had.push((owner, work));
                }
            }
        }
        assert_eq!(had.len(), 300);
        // One of each other owner's at most comes before one that joins the queue.
        for owner in ["a", "b", "c"] {
            assert!(had.windows(4).all(|w| w.iter().any(|t| t.0 == owner)));
        }
        assert!(
            asking.iter().all(|one| had.contains(one)),
            "nor the owner's own"
        );
    }

    #[test]
    fn work_no_longer_asked_for_loses_its_place() {
        let mut turns = Turns::default();
        assert!(turns.take("a", None, 1));
        assert!(!turns.take("gone", None, 1) && !turns.take("b", None, 1));
        assert!(!turns.take("b", None, 2), "behind one that may still ask");
        assert!(turns.take("b", None, 3));
        assert!(turns.waiting.is_empty());
    }

    fn props(p: &[(&str, &str)]) -> BTreeMap<String, String> {
        p.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn state(name: &str, p: &[(&str, &str)]) -> PaletteState {
        PaletteState::new(name.into(), props(p)).unwrap()
    }

    fn palette_template(name: &str, key: &str, value: &str) -> Nbt {
        Nbt::compound([
            ("size", int_list([1; 3])),
            (
                "palette",
                Nbt::List(vec![Nbt::compound([
                    ("Name", Nbt::String(name.into())),
                    (
                        "Properties",
                        Nbt::compound([(key, Nbt::String(value.into()))]),
                    ),
                ])]),
            ),
        ])
    }

    /// Create's own `rotate` and `mirror`, block by block: `before`, then what a quarter turn
    /// clockwise, a half turn, a quarter back and the mirrors across z and x make of it.
    #[test]
    fn create_s_blocks_turn_as_their_own_rotate_and_mirror_say() {
        let cases: &[(&str, [&str; 6])] = &[
            (
                "track",
                [
                    "shape=ae,turn=true",
                    "shape=as,turn=true",
                    "shape=aw,turn=true",
                    "shape=an,turn=true",
                    "shape=ae,turn=true",
                    "shape=aw,turn=true",
                ],
            ),
            (
                "cut_andesite_stairs",
                [
                    "facing=east,half=bottom,shape=inner_left",
                    "facing=south,half=bottom,shape=inner_left",
                    "facing=west,half=bottom,shape=inner_left",
                    "facing=north,half=bottom,shape=inner_left",
                    "facing=east,half=bottom,shape=inner_left",
                    "facing=west,half=bottom,shape=inner_right",
                ],
            ),
            (
                "andesite_door",
                [
                    "facing=north,half=lower,hinge=left",
                    "facing=east,half=lower,hinge=left",
                    "facing=south,half=lower,hinge=left",
                    "facing=west,half=lower,hinge=left",
                    "facing=south,half=lower,hinge=right",
                    "facing=north,half=lower,hinge=right",
                ],
            ),
            (
                "fluid_pipe",
                [
                    "east=false,north=true,south=false,west=false",
                    "east=true,north=false,south=false,west=false",
                    "east=false,north=false,south=true,west=false",
                    "east=false,north=false,south=false,west=true",
                    "east=false,north=false,south=true,west=false",
                    "east=false,north=true,south=false,west=false",
                ],
            ),
            // `ControllerRailBlock`.
            (
                "controller_rail",
                [
                    "backwards=false,shape=north_south",
                    "backwards=true,shape=east_west",
                    "backwards=true,shape=north_south",
                    "backwards=false,shape=east_west",
                    "backwards=true,shape=north_south",
                    "backwards=false,shape=north_south",
                ],
            ),
            (
                "controller_rail",
                [
                    "backwards=false,shape=ascending_east",
                    "backwards=false,shape=ascending_south",
                    "backwards=true,shape=ascending_west",
                    "backwards=true,shape=ascending_north",
                    "backwards=false,shape=ascending_east",
                    "backwards=true,shape=ascending_west",
                ],
            ),
            // `CartAssemblerBlock`.
            (
                "cart_assembler",
                [
                    "backwards=false,rail_type=regular,shape=east_west",
                    "backwards=false,rail_type=regular,shape=north_south",
                    "backwards=true,rail_type=regular,shape=east_west",
                    "backwards=true,rail_type=regular,shape=north_south",
                    "backwards=false,rail_type=regular,shape=east_west",
                    "backwards=true,rail_type=regular,shape=east_west",
                ],
            ),
            // `FluidTankBlock`.
            (
                "fluid_tank",
                [
                    "bottom=true,shape=window_ne,top=true",
                    "bottom=true,shape=window_se,top=true",
                    "bottom=true,shape=window_sw,top=true",
                    "bottom=true,shape=window_nw,top=true",
                    "bottom=true,shape=window_se,top=true",
                    "bottom=true,shape=window_nw,top=true",
                ],
            ),
            // `EncasedCogwheelBlock`.
            (
                "andesite_encased_cogwheel",
                [
                    "axis=x,bottom_shaft=false,top_shaft=true",
                    "axis=z,bottom_shaft=false,top_shaft=true",
                    "axis=x,bottom_shaft=true,top_shaft=false",
                    "axis=z,bottom_shaft=true,top_shaft=false",
                    "axis=x,bottom_shaft=false,top_shaft=true",
                    "axis=x,bottom_shaft=true,top_shaft=false",
                ],
            ),
            (
                "andesite_encased_cogwheel",
                ["axis=y,bottom_shaft=false,top_shaft=true"; 6],
            ),
            // `LinearChassisBlock.getGlueableSide`.
            (
                "linear_chassis",
                [
                    "axis=z,sticky_bottom=false,sticky_top=true",
                    "axis=x,sticky_bottom=true,sticky_top=false",
                    "axis=z,sticky_bottom=true,sticky_top=false",
                    "axis=x,sticky_bottom=false,sticky_top=true",
                    "axis=z,sticky_bottom=true,sticky_top=false",
                    "axis=z,sticky_bottom=false,sticky_top=true",
                ],
            ),
            // `RadialChassisBlock.getGlueableSide`: up and north, east, then east again.
            (
                "radial_chassis",
                [
                    "axis=x,sticky_east=false,sticky_north=true,sticky_south=false,sticky_west=true",
                    "axis=z,sticky_east=true,sticky_north=true,sticky_south=false,sticky_west=false",
                    "axis=x,sticky_east=true,sticky_north=true,sticky_south=false,sticky_west=false",
                    "axis=z,sticky_east=false,sticky_north=true,sticky_south=false,sticky_west=true",
                    "axis=x,sticky_east=true,sticky_north=true,sticky_south=false,sticky_west=false",
                    "axis=x,sticky_east=false,sticky_north=true,sticky_south=false,sticky_west=true",
                ],
            ),
            (
                "radial_chassis",
                [
                    "axis=y,sticky_east=true,sticky_north=false,sticky_south=false,sticky_west=false",
                    "axis=y,sticky_east=false,sticky_north=false,sticky_south=true,sticky_west=false",
                    "axis=y,sticky_east=false,sticky_north=false,sticky_south=false,sticky_west=true",
                    "axis=y,sticky_east=false,sticky_north=true,sticky_south=false,sticky_west=false",
                    "axis=y,sticky_east=true,sticky_north=false,sticky_south=false,sticky_west=false",
                    "axis=y,sticky_east=false,sticky_north=false,sticky_south=false,sticky_west=true",
                ],
            ),
            // `ChainDriveBlock`: a chain along x, then one going up.
            (
                "encased_chain_drive",
                [
                    "axis=y,axis_along_first=true,part=start",
                    "axis=y,axis_along_first=false,part=start",
                    "axis=y,axis_along_first=true,part=end",
                    "axis=y,axis_along_first=false,part=end",
                    "axis=y,axis_along_first=true,part=start",
                    "axis=y,axis_along_first=true,part=end",
                ],
            ),
            (
                "encased_chain_drive",
                [
                    "axis=x,axis_along_first=true,part=start",
                    "axis=z,axis_along_first=false,part=start",
                    "axis=x,axis_along_first=true,part=start",
                    "axis=z,axis_along_first=false,part=start",
                    "axis=x,axis_along_first=true,part=start",
                    "axis=x,axis_along_first=true,part=start",
                ],
            ),
            // `ItemVaultBlock`, whose `facing` is the template's.
            (
                "item_vault",
                [
                    "axis=x,facing=north,large=true,open=false",
                    "axis=z,facing=north,large=true,open=false",
                    "axis=x,facing=north,large=true,open=false",
                    "axis=z,facing=north,large=true,open=false",
                    "axis=x,facing=north,large=true,open=false",
                    "axis=x,facing=north,large=true,open=false",
                ],
            ),
            // `SawBlock`.
            (
                "mechanical_saw",
                [
                    "axis_along_first=true,facing=up,flipped=false",
                    "axis_along_first=false,facing=up,flipped=false",
                    "axis_along_first=true,facing=up,flipped=true",
                    "axis_along_first=false,facing=up,flipped=true",
                    "axis_along_first=true,facing=up,flipped=false",
                    "axis_along_first=true,facing=up,flipped=true",
                ],
            ),
            (
                "mechanical_saw",
                [
                    "axis_along_first=true,facing=east,flipped=false",
                    "axis_along_first=false,facing=south,flipped=false",
                    "axis_along_first=true,facing=west,flipped=false",
                    "axis_along_first=false,facing=north,flipped=false",
                    "axis_along_first=true,facing=east,flipped=false",
                    "axis_along_first=true,facing=west,flipped=false",
                ],
            ),
            // `BeltBlock`: a vertical one, and one going up along its facing.
            (
                "belt",
                [
                    "casing=false,facing=east,part=start,slope=vertical",
                    "casing=false,facing=south,part=start,slope=vertical",
                    "casing=false,facing=west,part=end,slope=vertical",
                    "casing=false,facing=north,part=end,slope=vertical",
                    "casing=false,facing=east,part=start,slope=vertical",
                    "casing=false,facing=west,part=end,slope=vertical",
                ],
            ),
            (
                "belt",
                [
                    "casing=false,facing=east,part=start,slope=upward",
                    "casing=false,facing=south,part=start,slope=upward",
                    "casing=false,facing=west,part=start,slope=upward",
                    "casing=false,facing=north,part=start,slope=upward",
                    "casing=false,facing=east,part=start,slope=upward",
                    "casing=false,facing=west,part=start,slope=upward",
                ],
            ),
            // `GirderBlock`, but for the arms its `rotate` loses.
            (
                "metal_girder",
                [
                    "axis=y,bottom=false,top=false,x=true,z=false",
                    "axis=y,bottom=false,top=false,x=false,z=true",
                    "axis=y,bottom=false,top=false,x=true,z=false",
                    "axis=y,bottom=false,top=false,x=false,z=true",
                    "axis=y,bottom=false,top=false,x=true,z=false",
                    "axis=y,bottom=false,top=false,x=true,z=false",
                ],
            ),
        ];
        let read = |text: &str| -> BTreeMap<String, String> {
            let pairs = text.split(',').filter_map(|p| p.split_once('='));
            pairs.map(|(k, v)| (k.into(), v.into())).collect()
        };
        for (name, [before, cw, half, ccw, left_right, front_back]) in cases {
            let name = format!("create:{name}");
            // With [`TURNED`] alone at hand the answer is the same.
            let by_turned = |turn: &dyn Fn(&mut BTreeMap<String, String>)| {
                let mut some = read(before);
                some.retain(|key, _| TURNED.contains(&key.as_str()));
                turn(&mut some);
                let mut all = read(before);
                all.extend(some);
                all
            };
            for (r, want) in Rotation::ALL.into_iter().zip([before, cw, half, ccw]) {
                let mut p = read(before);
                rotate_state(&name, &mut p, r);
                assert_eq!(p, read(want), "{name} {before} {r:?}");
                assert_eq!(
                    by_turned(&|p| rotate_state(&name, p, r)),
                    p,
                    "{name} {before}"
                );
            }
            for (m, want) in Mirror::ALL
                .into_iter()
                .zip([before, left_right, front_back])
            {
                let mut p = read(before);
                mirror_state(&name, &mut p, m);
                assert_eq!(p, read(want), "{name} {before} {m:?}");
                assert_eq!(
                    by_turned(&|p| mirror_state(&name, p, m)),
                    p,
                    "{name} {before}"
                );
            }
        }
    }

    /// Every track shape, turned and mirrored, runs where the turn takes its axes, and says what
    /// `TrackShape` does; so do the curves of the same print ([`Saved::transformed`]).
    ///
    /// [`Saved::transformed`]: crate::track_curves::Saved::transformed
    #[test]
    fn every_track_shape_turns_with_its_template() {
        let flat = |v: [f64; 3], m: Mirror, r: Rotation| {
            let mut c = [v[0], v[2]];
            match m {
                Mirror::LeftRight => c[1] = -c[1],
                Mirror::FrontBack => c[0] = -c[0],
                Mirror::None => {}
            }
            for _ in 0..r.quarters() {
                c = [-c[1], c[0]];
            }
            [c[0], v[1], c[1]]
        };
        for shape in TrackShape::ALL {
            for m in Mirror::ALL {
                for r in Rotation::ALL {
                    let old = state("create:track", &[("shape", shape.name()), ("turn", "true")]);
                    let (_, new) = old.transformed(m, r).into_parts();
                    assert_eq!(new["turn"], "true");
                    let turned = TrackShape::read(&new["shape"]).unwrap();
                    assert_eq!(turned, shape.mirror(m).rotate(r));
                    // Create leaves a portal's track as it is.
                    if shape.is_portal() {
                        assert_eq!(turned, shape);
                        continue;
                    }
                    assert_eq!(turned.axes().len(), shape.axes().len());
                    for axis in shape.axes() {
                        let to = flat(*axis, m, r);
                        assert!(turned.runs_along(to), "{shape:?} {m:?} {r:?}: {to:?}");
                    }
                    // Only a slope has one: it climbs the way it is turned.
                    let up = flat(shape.normal(), m, r);
                    let near = (0..3).all(|i| (turned.normal()[i] - up[i]).abs() < 1e-9);
                    assert!(near, "{shape:?} {m:?} {r:?}");
                }
            }
        }
    }

    #[test]
    fn a_structure_round_trips_through_its_nbt() {
        let s = Structure {
            data_version: Some(DATA_VERSION),
            size: [3, 2, 1],
            palette: vec![
                state("minecraft:stone", &[]),
                state(
                    "minecraft:oak_stairs",
                    &[("facing", "east"), ("half", "bottom")],
                ),
            ],
            blocks: vec![
                BlockInfo {
                    pos: [0, 0, 0],
                    state: 0,
                    nbt: None,
                },
                BlockInfo {
                    pos: [2, 1, 0],
                    state: 1,
                    nbt: Some(Nbt::compound([("id", Nbt::String("x".into()))])),
                },
            ],
            entities: vec![EntityInfo {
                pos: [0.5, 1.0, 0.25],
                block_pos: [0, 1, 0],
                nbt: Nbt::compound([("id", Nbt::String("minecraft:armor_stand".into()))]),
            }],
        };
        let tag = s.to_nbt();
        assert_eq!(tag.get("DataVersion"), Some(&Nbt::Int(3955)));
        assert_eq!(
            tag.get("palette")
                .and_then(|p| match p {
                    Nbt::List(l) => l[1].get("Properties")?.get("facing").cloned(),
                    _ => None,
                })
                .as_ref(),
            Some(&Nbt::String("east".into()))
        );
        assert_eq!(crate::schematic_file::tests::from_nbt(&tag), Some(s));
    }

    #[test]
    fn reading_takes_the_first_palette_and_26_3_names() {
        let tag = Nbt::compound([
            (
                "size",
                Nbt::List(vec![Nbt::Int(1), Nbt::Int(1), Nbt::Int(1)]),
            ),
            (
                "palettes",
                Nbt::List(vec![
                    Nbt::List(vec![Nbt::compound([(
                        "id",
                        Nbt::String("minecraft:dirt".into()),
                    )])]),
                    Nbt::List(vec![Nbt::compound([(
                        "Name",
                        Nbt::String("minecraft:stone".into()),
                    )])]),
                ]),
            ),
            (
                "blocks",
                Nbt::List(vec![Nbt::compound([
                    (
                        "pos",
                        Nbt::List(vec![Nbt::Int(0), Nbt::Int(0), Nbt::Int(0)]),
                    ),
                    ("state", Nbt::Int(0)),
                ])]),
            ),
        ]);
        let s = crate::schematic_file::tests::from_nbt(&tag).unwrap();
        assert_eq!(s.palette, vec![state("minecraft:dirt", &[])]);
        assert_eq!(s.blocks.len(), 1);
        assert_eq!(s.data_version, None);
    }

    #[test]
    fn reads_sparse_templates_without_a_volume_limit() {
        let sparse = Structure {
            data_version: Some(DATA_VERSION),
            size: [i32::MAX; 3],
            palette: vec![state("minecraft:stone", &[])],
            blocks: vec![BlockInfo {
                pos: [i32::MAX - 1; 3],
                state: 0,
                nbt: None,
            }],
            ..Structure::default()
        };
        assert_eq!(
            crate::schematic_file::tests::from_nbt(&sparse.to_nbt()),
            Some(sparse)
        );
    }

    #[test]
    fn refuses_invalid_axes_but_keeps_the_empty_template() {
        assert_eq!(
            crate::schematic_file::tests::from_nbt(&Nbt::compound([])),
            Some(Structure::default())
        );
        for size in [[-1, 1, 1], [1, 0, 1]] {
            assert!(
                crate::schematic_file::tests::from_nbt(&Nbt::compound([("size", int_list(size))]))
                    .is_none()
            );
        }
        let too_wide = Nbt::List(vec![
            Nbt::Long(i64::from(i32::MAX) + 1),
            Nbt::Int(1),
            Nbt::Int(1),
        ]);
        assert!(
            crate::schematic_file::tests::from_nbt(&Nbt::compound([("size", too_wide)])).is_none()
        );
    }

    #[test]
    fn refuses_each_invalid_block_record_without_losing_its_valid_neighbor() {
        let valid = Nbt::compound([("pos", int_list([0; 3])), ("state", Nbt::Int(0))]);
        let template = |size, blocks| {
            Nbt::compound([
                ("size", int_list(size)),
                (
                    "palette",
                    Nbt::List(vec![Nbt::compound([("Name", Nbt::String(AIR.into()))])]),
                ),
                ("blocks", Nbt::List(blocks)),
            ])
        };
        assert!(
            crate::schematic_file::tests::from_nbt(&template([1; 3], vec![valid.clone()]))
                .is_some()
        );
        assert!(
            crate::schematic_file::tests::from_nbt(&template([0; 3], vec![valid.clone()]))
                .is_none()
        );
        for invalid in [
            Nbt::compound([("pos", int_list([0; 3])), ("state", Nbt::Int(1))]),
            Nbt::compound([("pos", int_list([0; 3])), ("state", Nbt::Int(-1))]),
            Nbt::compound([("pos", int_list([1, 0, 0])), ("state", Nbt::Int(0))]),
            Nbt::compound([("pos", int_list([0, 0, -1])), ("state", Nbt::Int(0))]),
            Nbt::compound([("pos", Nbt::IntArray(vec![0, 0])), ("state", Nbt::Int(0))]),
            Nbt::compound([("pos", int_list([0; 3]))]),
            Nbt::Int(0),
        ] {
            assert!(
                crate::schematic_file::tests::from_nbt(&template(
                    [1; 3],
                    vec![valid.clone(), invalid]
                ))
                .is_none()
            );
        }
    }

    #[test]
    fn reads_sixteen_step_rotations_and_refuses_invalid_values() {
        let template = |r| palette_template("minecraft:oak_sign", "rotation", r);
        for r in ["-1", "16", "not an integer", "2147483647", "-2147483648"] {
            assert!(crate::schematic_file::tests::from_nbt(&template(r)).is_none());
        }
        let s = crate::schematic_file::tests::from_nbt(&template("15")).unwrap();
        let p = s.palette[0].transformed(Mirror::None, Rotation::Clockwise90);
        assert_eq!(p.properties["rotation"], "3");
        assert_eq!(
            p.transformed(Mirror::LeftRight, Rotation::None).properties["rotation"],
            "13"
        );
    }

    #[test]
    fn leaves_foreign_rotation_domains_to_the_registry() {
        for (raw, turned) in [("32", "4"), ("standby", "standby")] {
            let s = crate::schematic_file::tests::from_nbt(&palette_template(
                "example:drive",
                "rotation",
                raw,
            ))
            .unwrap();
            let p = &s.palette[0];
            assert_eq!(p.properties["rotation"], raw);
            assert_eq!(
                p.transformed(Mirror::None, Rotation::Clockwise90)
                    .properties["rotation"],
                turned
            );
        }
    }

    #[test]
    fn refuses_counts_outside_each_blocks_property_domain() {
        for (name, property, invalid, max) in [
            ("minecraft:turtle_egg", "eggs", "5", "4"),
            ("minecraft:sea_pickle", "pickles", "5", "4"),
            ("minecraft:snow", "layers", "9", "8"),
        ] {
            for value in ["0", invalid, "4294967295"] {
                assert!(
                    crate::schematic_file::tests::from_nbt(&palette_template(
                        name, property, value
                    ))
                    .is_none()
                );
            }
            let s = crate::schematic_file::tests::from_nbt(&palette_template(name, property, max))
                .unwrap();
            assert_eq!(
                s.palette[0].need(),
                Need::Item {
                    count: max.parse().unwrap(),
                    item: None
                }
            );
            assert_eq!(
                state(name, &[]).need(),
                Need::Item {
                    count: 1,
                    item: None
                }
            );
        }
    }

    #[test]
    fn capture_orders_blocks_as_build_info_list_and_skips_air() {
        let stone = state("minecraft:stone", &[]);
        let torch = state("minecraft:torch", &[]);
        let s = Structure::capture(
            [2, 2, 1],
            [
                ([1, 1, 0], stone.clone(), Class::Full),
                ([0, 1, 0], torch.clone(), Class::Special),
                ([1, 0, 0], stone.clone(), Class::Full),
                ([0, 0, 0], PaletteState::air(), Class::Full),
                ([0, 0, 0], state(STRUCTURE_VOID, &[]), Class::Special),
            ],
        );
        let order: Vec<[i32; 3]> = s.blocks.iter().map(|b| b.pos).collect();
        assert_eq!(order, vec![[1, 0, 0], [1, 1, 0], [0, 0, 0], [0, 1, 0]]);
        // Structure voids become air in the palette (`replaceStructureVoidWithAir`).
        assert_eq!(s.palette, vec![stone, PaletteState::air(), torch]);
        assert_eq!(s.blocks[2].state, 1);
    }

    #[test]
    fn clamping_glue_boxes_saves_each_box_cropped_to_the_area() {
        let mut s = Structure {
            size: [4, 2, 2],
            entities: vec![
                EntityInfo {
                    pos: [0.0; 3],
                    block_pos: [0; 3],
                    nbt: Nbt::compound([("id", Nbt::String(SUPER_GLUE.into()))]),
                },
                EntityInfo {
                    pos: [1.0; 3],
                    block_pos: [1; 3],
                    nbt: Nbt::compound([("id", Nbt::String("minecraft:armor_stand".into()))]),
                },
            ],
            ..Structure::default()
        };
        s.clamp_glue_boxes(
            [10, 64, 20],
            [13, 65, 21],
            &[
                Glue::span([8, 64, 20], [11, 64, 20]),
                Glue::span([13, 65, 21], [20, 65, 21]),
                Glue::span([0, 0, 0], [3, 3, 3]),
            ],
        );
        assert_eq!(s.entities.len(), 2);
        assert_eq!(
            s.entities[0].nbt.get("id").and_then(Nbt::text),
            Some("minecraft:armor_stand")
        );
        let glue = &s.entities[1];
        // Blocks 10..=11 at y 64, z 20: its centre x is 11, so 1 from the corner.
        assert_eq!(glue.pos, [1.0, 0.0, 0.5]);
        assert_eq!(glue.block_pos, [1, 0, 0]);
        let doubles = |key: &str| match glue.nbt.get(key) {
            Some(Nbt::List(l)) => l
                .iter()
                .map(|d| match d {
                    Nbt::Double(bits) => f64::from_bits(*bits),
                    _ => panic!("not a double"),
                })
                .collect::<Vec<_>>(),
            _ => panic!("no {key}"),
        };
        assert_eq!(doubles("Pos"), [11.0, 64.0, 20.5]);
        assert_eq!(doubles("From"), [-1.0, 0.0, -0.5]);
        assert_eq!(doubles("To"), [1.0, 1.0, 0.5]);
    }

    #[test]
    fn positions_transform_as_structure_template() {
        let p = [2, 5, 1];
        let z = [0; 3];
        assert_eq!(transform(p, Mirror::None, Rotation::None, z), [2, 5, 1]);
        assert_eq!(
            transform(p, Mirror::None, Rotation::Clockwise90, z),
            [-1, 5, 2]
        );
        assert_eq!(
            transform(p, Mirror::None, Rotation::Clockwise180, z),
            [-2, 5, -1]
        );
        assert_eq!(
            transform(p, Mirror::None, Rotation::Counterclockwise90, z),
            [1, 5, -2]
        );
        assert_eq!(
            transform(p, Mirror::LeftRight, Rotation::None, z),
            [2, 5, -1]
        );
        assert_eq!(
            transform(p, Mirror::FrontBack, Rotation::None, z),
            [-2, 5, 1]
        );
        // Mirror first, then rotate.
        assert_eq!(
            transform(p, Mirror::FrontBack, Rotation::Clockwise90, z),
            [-1, 5, -2]
        );
        // About a pivot (vanilla's formulas).
        assert_eq!(
            transform(p, Mirror::None, Rotation::Clockwise90, [1, 0, 1]),
            [1, 5, 2]
        );
    }

    #[test]
    fn states_turn_as_vanilla_blocks_do() {
        let turned = |name: &str, p: &[(&str, &str)], m: Mirror, r: Rotation| {
            state(name, p).transformed(m, r).properties
        };
        // A furnace facing north, turned a quarter clockwise, faces east.
        assert_eq!(
            turned(
                "minecraft:furnace",
                &[("facing", "north")],
                Mirror::None,
                Rotation::Clockwise90
            ),
            props(&[("facing", "east")])
        );
        // Logs swap x and z on a quarter turn only.
        assert_eq!(
            turned(
                "minecraft:oak_log",
                &[("axis", "x")],
                Mirror::None,
                Rotation::Counterclockwise90
            ),
            props(&[("axis", "z")])
        );
        assert_eq!(
            turned(
                "minecraft:oak_log",
                &[("axis", "x")],
                Mirror::None,
                Rotation::Clockwise180
            ),
            props(&[("axis", "x")])
        );
        // A sign's sixteen steps.
        assert_eq!(
            turned(
                "minecraft:oak_sign",
                &[("rotation", "3")],
                Mirror::None,
                Rotation::Clockwise90
            ),
            props(&[("rotation", "7")])
        );
        assert_eq!(
            turned(
                "minecraft:oak_sign",
                &[("rotation", "3")],
                Mirror::LeftRight,
                Rotation::None
            ),
            props(&[("rotation", "13")])
        );
        assert_eq!(
            turned(
                "minecraft:oak_sign",
                &[("rotation", "3")],
                Mirror::FrontBack,
                Rotation::None
            ),
            props(&[("rotation", "5")])
        );
        // A fence's sides turn round.
        let fence = [
            ("east", "false"),
            ("north", "true"),
            ("south", "false"),
            ("west", "false"),
        ];
        assert_eq!(
            turned(
                "minecraft:oak_fence",
                &fence,
                Mirror::None,
                Rotation::Clockwise90
            ),
            props(&[
                ("east", "true"),
                ("north", "false"),
                ("south", "false"),
                ("west", "false")
            ])
        );
        assert_eq!(
            turned(
                "minecraft:oak_fence",
                &fence,
                Mirror::LeftRight,
                Rotation::None
            ),
            props(&[
                ("east", "false"),
                ("north", "false"),
                ("south", "true"),
                ("west", "false")
            ])
        );
        // Stairs along the mirrored axis turn round and their corners change hands; across it
        // they stay (StairBlock.mirror).
        fn stairs(f: &'static str, shape: &'static str) -> [(&'static str, &'static str); 3] {
            [("facing", f), ("half", "bottom"), ("shape", shape)]
        }
        assert_eq!(
            turned(
                "minecraft:oak_stairs",
                &stairs("north", "inner_left"),
                Mirror::LeftRight,
                Rotation::None
            ),
            props(&stairs("south", "inner_right"))
        );
        assert_eq!(
            turned(
                "minecraft:oak_stairs",
                &stairs("east", "inner_left"),
                Mirror::LeftRight,
                Rotation::None
            ),
            props(&stairs("east", "inner_left"))
        );
        // A door mirrored swaps its hinge; a chest its half.
        assert_eq!(
            turned(
                "minecraft:oak_door",
                &[("facing", "east"), ("half", "lower"), ("hinge", "left")],
                Mirror::FrontBack,
                Rotation::None
            ),
            props(&[("facing", "west"), ("half", "lower"), ("hinge", "right")])
        );
        assert_eq!(
            turned(
                "minecraft:chest",
                &[("facing", "north"), ("type", "left")],
                Mirror::FrontBack,
                Rotation::None
            ),
            props(&[("facing", "north"), ("type", "right")])
        );
        // Rails.
        assert_eq!(
            turned(
                "minecraft:rail",
                &[("shape", "south_east")],
                Mirror::None,
                Rotation::Clockwise90
            ),
            props(&[("shape", "south_west")])
        );
        assert_eq!(
            turned(
                "minecraft:rail",
                &[("shape", "ascending_north")],
                Mirror::LeftRight,
                Rotation::None
            ),
            props(&[("shape", "ascending_south")])
        );
        assert_eq!(
            turned(
                "minecraft:rail",
                &[("shape", "north_south")],
                Mirror::None,
                Rotation::Counterclockwise90
            ),
            props(&[("shape", "east_west")])
        );
        // Create's pistons flip `axis_along_first` on a quarter turn.
        assert_eq!(
            turned(
                "create:mechanical_piston",
                &[("axis_along_first", "false"), ("facing", "up")],
                Mirror::None,
                Rotation::Clockwise90
            ),
            props(&[("axis_along_first", "true"), ("facing", "up")])
        );
    }

    #[test]
    fn item_data_round_trips_and_names_follow_create() {
        let d = SchematicData::written("house.nbt", "Alex", [3, 4, 5]);
        let entries = d.to_entries();
        let map: BTreeMap<&str, Nbt> = entries.into_iter().collect();
        assert_eq!(SchematicData::from_entries(|k| map.get(k)), d);
        assert_eq!(slug("My Schematic"), "my_schematic");
        assert_eq!(slug("a--b c!"), "a_b_c_");
        assert_eq!(export_name("", false, |_| false), "my_schematic.nbt");
        assert_eq!(
            export_name("House", false, |f| f == "house.nbt" || f == "house_1.nbt"),
            "house_2.nbt"
        );
        assert_eq!(export_name("House", true, |_| true), "House.nbt");
        assert!(valid_file("house.nbt"));
        assert!(
            !valid_file("../house.nbt") && !valid_file("a/b.nbt") && !valid_file("house.schem")
        );
        assert!(size_allowed(256_000, 256) && !size_allowed(256_001, 256));
    }

    #[test]
    fn requirements_and_printed_states_follow_create() {
        assert_eq!(PaletteState::air().need(), Need::Nothing);
        assert_eq!(
            state("minecraft:stone_slab", &[("type", "double")]).need(),
            Need::Item {
                count: 2,
                item: None
            }
        );
        assert_eq!(
            state("minecraft:sea_pickle", &[("pickles", "3")]).need(),
            Need::Item {
                count: 3,
                item: None
            }
        );
        assert_eq!(
            state("minecraft:farmland", &[("moisture", "7")]).need(),
            Need::Item {
                count: 1,
                item: Some("minecraft:dirt")
            }
        );
        assert_eq!(
            state("minecraft:large_fern", &[("half", "lower")]).need(),
            Need::Item {
                count: 2,
                item: Some("minecraft:fern")
            }
        );
        let mut name = "minecraft:wheat".to_owned();
        let mut p = props(&[("age", "7")]);
        printed_state(&mut name, &mut p);
        assert_eq!(p, props(&[("age", "0")]));
        let mut name = "minecraft:water_cauldron".to_owned();
        let mut p = props(&[("level", "3")]);
        printed_state(&mut name, &mut p);
        assert_eq!((name.as_str(), p.len()), ("minecraft:cauldron", 0));
        let mut name = "minecraft:oak_stairs".to_owned();
        let mut p = props(&[("waterlogged", "true")]);
        placed_state(&mut name, &mut p);
        assert_eq!(p, props(&[("waterlogged", "false")]));
        let bed = props(&[("facing", "east"), ("occupied", "false"), ("part", "head")]);
        let item = Need::Item {
            count: 1,
            item: None,
        };
        assert!(ignored("minecraft:red_bed", &bed, Some(&item)));
        assert!(ignored(
            "minecraft:oak_door",
            &props(&[("half", "upper")]),
            Some(&item)
        ));
        assert!(!ignored(
            "minecraft:oak_stairs",
            &props(&[("half", "top")]),
            Some(&item)
        ));
        assert!(ignored(STRUCTURE_VOID, &props(&[]), None));
        let foot = props(&[("facing", "east"), ("occupied", "false"), ("part", "foot")]);
        assert_eq!(other_half(&foot), Some([1, 0, 0]));
        assert_eq!(other_half(&props(&[("half", "lower")])), Some([0, 1, 0]));
        assert!(deferred(
            "minecraft:wall_torch",
            &props(&[("facing", "north")]),
            || false
        ));
        assert!(deferred(
            "minecraft:lantern",
            &props(&[("hanging", "false")]),
            || false
        ));
        assert!(deferred("create:mechanical_arm", &props(&[]), || false));
        assert!(deferred("minecraft:white_carpet", &props(&[]), || false));
        assert!(!deferred("minecraft:stone", &props(&[]), || false));
        assert!(!deferred("minecraft:torchflower", &props(&[]), || false));
        assert!(!deferred(
            "minecraft:brain_coral_block",
            &props(&[]),
            || false
        ));
        // `create:brittle` holds `#create:corals`.
        assert!(!deferred("minecraft:brain_coral_fan", &props(&[]), || {
            false
        }));
        assert!(deferred("minecraft:brain_coral_fan", &props(&[]), || true));
    }
}
