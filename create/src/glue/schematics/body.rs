//! What schematics read and write of the game beyond the hooks: the `schematics/` files (gzip
//! NBT, as `NbtIo` reads and writes them, through the engine's `gzip` and the API's NBT
//! encoding), a schematic's data on its stack (`minecraft:custom_data`) and each block's
//! item (`Block.asItem`).
//!
//! The files live in the mod's game data folder (`sunrise-mod-data/create/schematics/`): the
//! API reaches a mod's own folders only, not the game folder's `schematics/` where Create keeps
//! them.

use crate::glue::config;
use crate::glue::data_dir::{DataDir, Leaf};
use crate::glue::names::Named as _;
use crate::glue::packages::body::{CustomData, set_custom};
use crate::platform::{ClientHost, Host, ItemStack, Tag};
use create_engine::gzip;
use create_engine::schematic::{
    self as sch, Nbt, PaletteState, SchematicData, SchematicUpload, Structure, UploadRetention,
};
use create_engine::schematic_file::{self, Limits};
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::Path;

fn folder(instance: &Path, create: bool) -> io::Result<DataDir> {
    DataDir::open(instance, create)?.subdir(Leaf::new("schematics")?, create)
}

/// The folder this client's table lists ([`table_files`]), made if it isn't there, for its file manager.
pub(super) fn table_folder(instance: &Path) -> io::Result<std::path::PathBuf> {
    folder(instance, true).map(|dir| dir.path().to_owned())
}

fn file_leaf(file: &str) -> io::Result<Leaf<'_>> {
    existing_leaf(file).and_then(|_| Leaf::new(file))
}

fn existing_leaf(file: &str) -> io::Result<Leaf<'_>> {
    if !sch::valid_file(file) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an .nbt schematic name",
        ));
    }
    Leaf::existing(file)
}

#[derive(Clone, Copy)]
pub(super) struct Uploaded<'a> {
    owner: Leaf<'a>,
    file: Leaf<'a>,
}

impl<'a> Uploaded<'a> {
    pub(super) fn new(owner: &'a str, file: &'a str) -> io::Result<Self> {
        Ok(Self {
            owner: owner_leaf(owner)?,
            file: file_leaf(file)?,
        })
    }

    /// One to read.
    pub(super) fn existing(owner: &'a str, file: &'a str) -> io::Result<Self> {
        Ok(Self {
            owner: owner_leaf(owner)?,
            file: existing_leaf(file)?,
        })
    }

    fn folder(self, instance: &Path, create: bool) -> io::Result<DataDir> {
        owner_folder(&folder(instance, create)?, self.owner, create)
    }
}

fn owner_leaf(owner: &str) -> io::Result<Leaf<'_>> {
    if owner.starts_with('.') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a schematic owner",
        ));
    }
    Leaf::existing(owner)
}

fn owner_folder(root: &DataDir, owner: Leaf<'_>, create: bool) -> io::Result<DataDir> {
    root.subdir(Leaf::new("uploaded")?, create)?
        .subdir(owner, create)
}

pub(crate) fn to_engine(t: &Tag) -> Nbt {
    match t {
        Tag::End => Nbt::Compound(Default::default()),
        Tag::Byte(v) => Nbt::Byte(*v),
        Tag::Short(v) => Nbt::Short(*v),
        Tag::Int(v) => Nbt::Int(*v),
        Tag::Long(v) => Nbt::Long(*v),
        Tag::Float(v) => Nbt::Float(*v),
        Tag::Double(v) => Nbt::Double(*v),
        Tag::ByteArray(v) => Nbt::ByteArray(v.clone()),
        Tag::String(s) => Nbt::String(s.to_string_lossy()),
        Tag::List(l) => Nbt::List(l.iter().map(to_engine).collect()),
        Tag::Compound(c) => Nbt::Compound(
            c.iter()
                .map(|(k, v)| (k.to_string_lossy(), to_engine(v)))
                .collect(),
        ),
        Tag::IntArray(v) => Nbt::IntArray(v.clone()),
        Tag::LongArray(v) => Nbt::LongArray(v.clone()),
    }
}

pub(crate) fn to_game(t: &Nbt) -> Tag {
    match t {
        Nbt::Byte(v) => Tag::Byte(*v),
        Nbt::Short(v) => Tag::Short(*v),
        Nbt::Int(v) => Tag::Int(*v),
        Nbt::Long(v) => Tag::Long(*v),
        Nbt::Float(v) => Tag::Float(*v),
        Nbt::Double(v) => Tag::Double(*v),
        Nbt::ByteArray(v) => Tag::ByteArray(v.clone()),
        Nbt::String(s) => Tag::String(s.as_str().into()),
        Nbt::List(l) => Tag::List(l.iter().map(to_game).collect()),
        Nbt::Compound(c) => Tag::Compound(
            c.iter()
                .map(|(k, v)| (k.as_str().into(), to_game(v)))
                .collect(),
        ),
        Nbt::IntArray(v) => Tag::IntArray(v.clone()),
        Nbt::LongArray(v) => Tag::LongArray(v.clone()),
    }
}

/// One tag of a file from its type and payload, which is how the API reads a nameless root.
fn game_tag(kind: u8, payload: &[u8]) -> Option<Tag> {
    let nameless = [&[kind], payload].concat();
    let (tag, _) = Tag::from_network_bytes(&nameless, Some(Limits::FILE.unpacked as u64)).ok()?;
    Some(tag)
}

fn decode_tag(kind: u8, payload: &[u8]) -> Option<Nbt> {
    game_tag(kind, payload).map(|tag| to_engine(&tag))
}

/// A block's data as a file has it ([`decode_structure_with`]).
pub(super) fn block_data(payload: &[u8]) -> Option<crate::platform::Compound> {
    match game_tag(10, payload)? {
        Tag::Compound(data) => Some(data),
        _ => None,
    }
}

/// `tag` as a file's root, named "" (`NbtIo.write`).
fn write_named(tag: &Tag) -> Option<Vec<u8>> {
    let nameless = tag.to_network_bytes().ok()?;
    let (&kind, payload) = nameless.split_first()?;
    let mut named = Vec::with_capacity(nameless.len() + 2);
    named.extend_from_slice(&[kind, 0, 0]);
    named.extend_from_slice(payload);
    Some(named)
}

/// A file's template with the block entity data of the states `keep` picks; the size of `bytes`
/// says what the file may cost ([`Limits::of_packed`]).
pub(super) fn decode_structure(
    file: &str,
    bytes: &[u8],
    keep: impl Fn(&PaletteState) -> bool,
) -> Option<Structure> {
    decode_structure_with(file, bytes, keep, |_, _, _| {})
}

/// [`decode_structure`], which hands `other` the block entity data of the other states
/// ([`schematic_file::read_with`], [`block_data`]).
pub(super) fn decode_structure_with(
    file: &str,
    bytes: &[u8],
    keep: impl Fn(&PaletteState) -> bool,
    other: impl FnMut([i32; 3], &PaletteState, &[u8]),
) -> Option<Structure> {
    let limits = Limits::of_packed(bytes.len() as u64, &config::rules());
    let raw = match gzip::decode(bytes, limits.unpacked) {
        Ok(raw) => raw,
        Err(e) => {
            crate::create_log!("[create] Failed to read schematic {file}: {e:?}");
            return None;
        }
    };
    let structure = schematic_file::read_with(&raw, limits, keep, other, decode_tag);
    if structure.is_none() {
        crate::create_log!(
            "[create] Failed to read schematic {file}: invalid structure NBT or over the limits"
        );
    }
    structure
}

/// A structure of the resource packs, which are the player's own.
pub(crate) fn read_resource(bytes: &[u8]) -> Option<Structure> {
    let raw = gzip::decode(bytes, Limits::FILE.unpacked).ok()?;
    schematic_file::read_with(&raw, &Limits::FILE, |_| true, |_, _, _| {}, decode_tag)
}

/// Like `SchematicItem.loadSchematic`, which takes 512 MiB unpacked and has no limit packed: a file
/// larger than that is not read either.
fn read_structure(
    dir: &DataDir,
    file: Leaf<'_>,
    keep: impl Fn(&PaletteState) -> bool,
    other: impl FnMut([i32; 3], &PaletteState, &[u8]),
) -> Option<Structure> {
    let (handle, _) = dir.read_file(file).ok()?;
    let bytes = read_at_most(handle, Limits::FILE.unpacked as u64).ok()?;
    if bytes.is_none() {
        crate::create_log!(
            "[create] Failed to read schematic {}: too large",
            file.name()
        );
    }
    let bytes = bytes?;
    decode_structure_with(file.name(), &bytes, keep, other)
}

pub(super) fn read_uploaded(
    instance: &Path,
    target: Uploaded<'_>,
    keep: impl Fn(&PaletteState) -> bool,
    other: impl FnMut([i32; 3], &PaletteState, &[u8]),
) -> Option<Structure> {
    read_structure(
        &target.folder(instance, false).ok()?,
        target.file,
        keep,
        other,
    )
}

pub(super) fn encode_structure(structure: &Structure) -> Option<Vec<u8>> {
    let raw = write_named(&to_game(&structure.to_nbt()))?;
    gzip::encode(&raw).ok()
}

/// `SchematicExport`: choose a free filename and reserve it without opening an existing inode.
pub(super) fn write_export(instance: &Path, name: &str, bytes: &[u8]) -> io::Result<String> {
    let dir = folder(instance, true)?;
    loop {
        let file = free_name(&dir, name)?;
        match dir.write_new(file_leaf(&file)?, bytes) {
            Ok(()) => return Ok(file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
}

fn free_name(dir: &DataDir, name: &str) -> io::Result<String> {
    let error = std::cell::OnceCell::new();
    let file = sch::export_name(name, false, |candidate| {
        match file_leaf(candidate).and_then(|leaf| dir.occupied(leaf)) {
            Ok(exists) => exists,
            Err(e) => {
                let _ = error.set(e);
                false
            }
        }
    });
    error.into_inner().map_or(Ok(file), Err)
}

fn integrated_owner(host: &dyn ClientHost) -> Option<String> {
    host.client_session()
        .client_server()?
        .integrated_local
        .then_some(())?;
    host.local_player()?.entity().name(host)
}

/// `ClientSchematicLoader.refresh`: the files in this client's `schematics/` a server takes.
pub(super) fn table_files(instance: &Path) -> Vec<String> {
    let mut out: Vec<_> = folder(instance, false)
        .and_then(|root| root.regular_files(|file| file_leaf(file).is_ok()))
        .unwrap_or_default()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    out.sort();
    out
}

/// Client-side lookup from an actual schematic item's identity. A transfer never grants the
/// holder access to the other owner's files on this client; root previews remain independent.
pub(super) fn preview_structure(
    host: &dyn ClientHost,
    owner: Option<&str>,
    file: &str,
) -> Option<Structure> {
    let instance = host.instance_dir();
    let keep = |p: &PaletteState| super::shows_data(host, p);
    if let Some(owner) = owner
        && integrated_owner(host).as_deref() == Some(owner)
        && let Ok(target) = Uploaded::existing(owner, file)
        && let Ok(dir) = target.folder(&instance, false)
        && let Some(structure) = read_shown(&dir, target.file, keep)
    {
        return Some(structure);
    }
    read_shown(
        &folder(&instance, false).ok()?,
        existing_leaf(file).ok()?,
        keep,
    )
}

/// A file for its ghost, without its data when the data `keep` picks is over the limits: the
/// server, which keeps less, may still print it.
fn read_shown(
    dir: &DataDir,
    file: Leaf<'_>,
    keep: impl Fn(&PaletteState) -> bool,
) -> Option<Structure> {
    read_structure(dir, file, keep, |_, _, _| {})
        .or_else(|| read_structure(dir, file, |_| false, |_, _, _| {}))
}

#[derive(Debug)]
pub(super) enum UploadError {
    Io(io::Error),
    TooLarge(u64),
}

impl From<io::Error> for UploadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn read_bounded(dir: &DataDir, file: Leaf<'_>, most: i32) -> Result<Vec<u8>, UploadError> {
    let (handle, meta) = dir.read_file(file)?;
    if !sch::size_allowed(meta.len(), most) {
        return Err(UploadError::TooLarge(meta.len()));
    }
    // The file could grow after the fstat; its actual bytes are what count.
    let most = most as u64 * 1000;
    read_at_most(handle, most)?.ok_or(UploadError::TooLarge(most + 1))
}

/// All of `from`, none when it is over `max` bytes: no more than that is read.
fn read_at_most(from: impl Read, max: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    from.take(max + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= max).then_some(bytes))
}

/// A file of `schematics/` to upload.
pub(super) fn read_for_table(
    instance: &Path,
    file: &str,
    most: i32,
) -> Result<Vec<u8>, UploadError> {
    read_bounded(&folder(instance, false)?, file_leaf(file)?, most)
}

/// Publish already-validated upload bytes. Table replacement doesn't count the old destination;
/// instant replacement does, and replacing that same oldest file already retires it.
pub(super) fn store_upload(
    host: &dyn Host,
    target: Uploaded<'_>,
    upload: SchematicUpload,
    bytes: &[u8],
) -> io::Result<()> {
    store(
        &target.folder(&host.instance_dir(), true)?,
        target.file,
        upload,
        bytes,
    )
}

fn store(dir: &DataDir, file: Leaf<'_>, upload: SchematicUpload, bytes: &[u8]) -> io::Result<()> {
    if !sch::size_allowed(bytes.len() as u64, config::rules().max_total_schematic_size) {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "schematic exceeds upload limit",
        ));
    }
    UploadPlan::new(dir, file, upload)?.commit(bytes)
}

struct UploadPlan<'a> {
    dir: &'a DataDir,
    file: Leaf<'a>,
    replaces: bool,
    evict: Option<String>,
}

impl<'a> UploadPlan<'a> {
    fn new(dir: &'a DataDir, file: Leaf<'a>, upload: SchematicUpload) -> io::Result<Self> {
        let replaces = dir.existing_name(file)?;
        let mut retention = UploadRetention::default();
        for (name, meta) in dir.regular_files(sch::valid_file)? {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            retention.record(
                upload,
                replaces.as_deref().unwrap_or(file.name()),
                name,
                modified,
            );
        }
        let evict = retention
            .evict(config::rules().max_schematics)
            .filter(|name| Some(name) != replaces.as_ref());
        Ok(Self {
            dir,
            file,
            replaces: replaces.is_some(),
            evict,
        })
    }

    fn commit(self, bytes: &[u8]) -> io::Result<()> {
        if self.replaces {
            self.dir.replace(self.file, bytes)?;
        } else {
            self.dir.write_new(self.file, bytes)?;
        }
        if let Some(oldest) = self.evict
            && let Err(e) = self.dir.remove(existing_leaf(&oldest)?)
        {
            if !self.replaces {
                // A failed eviction must not increase the owner's count.
                self.dir.remove(self.file)?;
                return Err(e);
            }
            crate::create_log!("[create] Could not retire old schematic {oldest}: {e}");
        }
        Ok(())
    }
}

pub(super) struct QuillReceipt {
    pub slot: u32,
    pub file: String,
    pub size: [i32; 3],
}

/// `ServerSchematicLoader.handleInstantSchematic`: the file the client named, replaced in the
/// owner's upload folder. Nothing is captured before slot and destination admission; nothing is
/// written or retired before the actual gzip byte check.
pub(super) fn capture_to_upload(
    instance: &Path,
    owner: &str,
    name: &str,
    selected_quill: Option<u32>,
    keep: impl Fn(&PaletteState) -> bool,
    capture: impl FnOnce() -> Option<Structure>,
) -> Result<Option<QuillReceipt>, UploadError> {
    let Some(slot) = selected_quill else {
        return Ok(None);
    };
    let owner = owner_leaf(owner)?;
    let dir = owner_folder(&folder(instance, true)?, owner, true)?;
    let file = sch::export_name(name, true, |_| false);
    let plan = UploadPlan::new(&dir, file_leaf(&file)?, SchematicUpload::Instant)?;
    let (size, bytes) = capture()
        .and_then(|structure| Some((structure.size, encode_structure(&structure)?)))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "over the limits or cannot be encoded",
            )
        })?;
    let compressed_size = bytes.len() as u64;
    if !sch::size_allowed(compressed_size, config::rules().max_total_schematic_size) {
        return Err(UploadError::TooLarge(compressed_size));
    }
    // A file the cannon would refuse must not become an item.
    if decode_structure(&file, &bytes, keep).is_none() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "schematic can't be read back").into(),
        );
    }
    plan.commit(&bytes)?;
    Ok(Some(QuillReceipt { slot, file, size }))
}

const KEYS: [&str; 7] = [
    "File", "Owner", "Deployed", "Anchor", "Rotation", "Mirror", "Bounds",
];

/// A stack's schematic data (empty for a stack without).
pub fn schematic_data(stack: &ItemStack) -> SchematicData {
    let Some(c) = stack.get(&CustomData) else {
        return SchematicData::default();
    };
    let found: HashMap<&str, Nbt> = KEYS
        .iter()
        .filter_map(|k| Some((*k, to_engine(c.get(&(*k).into())?))))
        .collect();
    SchematicData::from_entries(|k| found.get(k))
}

/// Writes `data` over the stack's schematic keys, keeping the rest of its custom data.
pub fn set_schematic_data(stack: &mut ItemStack, data: &SchematicData) {
    for k in KEYS {
        set_custom(stack, k, None);
    }
    for (k, v) in data.to_entries() {
        set_custom(stack, k, Some(to_game(&v)));
    }
}

/// `Block.asItem` (`Item.BY_BLOCK`): the item placing the block; a wall variant's
/// (`wall_torch`, `oak_wall_sign`) is its standing block's item. None where Create has none.
pub fn item_for_block(host: &dyn Host, block: &str) -> Option<String> {
    if create_engine::block_item::item_is_ours(block) {
        return None;
    }
    let item = |name: &str| {
        let key = host.block_key(name)?;
        let item = host.block_item(key)?;
        let id = item.name(host);
        (id != "minecraft:air").then_some(id)
    };
    item(block).or_else(|| {
        let standing = block.replacen("_wall_", "_", 1).replacen(":wall_", ":", 1);
        item(&standing)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::temp_dir::TempDir;
    use std::collections::BTreeMap;

    fn incompressible_padding() -> Vec<u8> {
        // Deterministic xorshift bytes with margin above the compressed upload cap.
        let mut state = 0x8e9d_5aa5u32;
        (0..256_000 + 16 * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect()
    }

    #[test]
    fn an_old_file_with_a_control_character_loads_but_no_new_one_is_made() {
        let instance = crate::glue::temp_dir::TempDir::new("create-schematic-control");
        let file = "old\u{7f}.nbt";
        assert!(Uploaded::new("Alex", file).is_err());
        let target = Uploaded::existing("Alex", file).unwrap();
        let dir = target.folder(instance.path(), true).unwrap();
        dir.write_new(target.file, b"old").unwrap();
        assert!(matches!(read_bounded(&dir, target.file, 256), Ok(bytes) if bytes == b"old"));
        assert_eq!(dir.regular_files(sch::valid_file).unwrap().len(), 1);
    }

    #[test]
    fn the_folder_the_table_opens_is_the_one_it_lists() {
        let instance = TempDir::new("create-schematic-folder");
        assert!(table_files(instance.path()).is_empty());
        let opened = table_folder(instance.path()).unwrap();
        std::fs::write(opened.join("house.nbt"), b"house").unwrap();
        assert_eq!(table_files(instance.path()), ["house.nbt"]);
    }

    #[test]
    fn upload_reads_and_replaces_a_regular_file() {
        let instance = TempDir::new("create-schematics");
        let target = Uploaded::new("Alex", "build.nbt").unwrap();
        let dir = target.folder(instance.path(), true).unwrap();
        dir.write_new(target.file, b"original").unwrap();
        assert_eq!(read_bounded(&dir, target.file, 256).unwrap(), b"original");
        store(&dir, target.file, SchematicUpload::Table, b"updated").unwrap();
        assert_eq!(read_bounded(&dir, target.file, 256).unwrap(), b"updated");
    }

    #[test]
    fn oversized_upload_does_not_replace_or_evict() {
        let instance = TempDir::new("create-schematic-cap");
        let target = Uploaded::new("Alex", "first.nbt").unwrap();
        let dir = target.folder(instance.path(), true).unwrap();
        for i in 0..config::rules().max_schematics as usize {
            dir.write_new(file_leaf(&format!("{i}.nbt")).unwrap(), b"keep")
                .unwrap();
        }
        let bytes = vec![0; 256_000 + 1];
        assert!(store(&dir, target.file, SchematicUpload::Instant, &bytes).is_err());
        assert!(!dir.occupied(target.file).unwrap());
        assert_eq!(
            dir.regular_files(sch::valid_file).unwrap().len(),
            config::rules().max_schematics as usize
        );
        let source = folder(instance.path(), false).unwrap();
        source.write_new(target.file, &bytes).unwrap();
        assert!(matches!(
            read_bounded(&source, target.file, 256),
            Err(UploadError::TooLarge(_))
        ));
    }

    #[test]
    fn stored_schematic_over_upload_cap_loads_but_table_refuses_it() {
        let instance = TempDir::new("create-stored-schematic");
        let target = Uploaded::new("Alex", "stone.nbt").unwrap();
        let root = folder(instance.path(), true).unwrap();
        let saved = target.folder(instance.path(), true).unwrap();
        let coords = |pos: [i32; 3]| Tag::List(pos.into_iter().map(Tag::Int).collect());
        let tag = Tag::compound([
            ("size", coords([1; 3])),
            (
                "palette",
                Tag::List(vec![Tag::compound([(
                    "Name",
                    Tag::String("minecraft:stone".into()),
                )])]),
            ),
            (
                "blocks",
                Tag::List(vec![Tag::compound([
                    ("pos", coords([0; 3])),
                    ("state", Tag::Int(0)),
                ])]),
            ),
            ("entities", Tag::List(Vec::new())),
            ("fixture_padding", Tag::ByteArray(incompressible_padding())),
        ]);
        let raw = write_named(&tag).unwrap();
        assert!(raw.len() < Limits::FILE.unpacked);
        let bytes = gzip::encode(&raw).expect("gzip encoding");
        let size = bytes.len() as u64;
        assert!(size > 256_000);
        root.write_new(target.file, &bytes).unwrap();
        saved.write_new(target.file, &bytes).unwrap();

        let loaded = read_uploaded(instance.path(), target, |_| true, |_, _, _| {}).unwrap();
        assert_eq!(loaded.size, [1; 3]);
        assert_eq!(loaded.blocks.len(), 1);
        assert_eq!(
            loaded.palette[loaded.blocks[0].state].name(),
            "minecraft:stone"
        );
        assert_eq!(
            read_structure(&root, target.file, |_| true, |_, _, _| {}),
            Some(loaded)
        );
        assert!(matches!(
            read_for_table(instance.path(), target.file.name(), 256),
            Err(UploadError::TooLarge(n)) if n == size
        ));
    }

    #[test]
    fn quill_refusal_does_not_capture_or_create_directories() {
        let instance = TempDir::new("create-quill-admission");
        assert!(
            capture_to_upload(
                instance.path(),
                "Alex",
                "test",
                None,
                |_| true,
                || { panic!("wrong held item must not capture") }
            )
            .unwrap()
            .is_none()
        );
        assert!(
            capture_to_upload(
                instance.path(),
                "../outside",
                "test",
                Some(1),
                |_| true,
                || { panic!("invalid owner must not capture") }
            )
            .is_err()
        );
        assert!(!instance.path().join("sunrise-mod-data").exists());
    }

    #[test]
    fn quill_checks_actual_gzip_then_retires_at_capacity() {
        let instance = TempDir::new("create-quill-retention");
        let root = folder(instance.path(), true).unwrap();
        let dir = owner_folder(&root, owner_leaf("Alex").unwrap(), true).unwrap();
        root.write_new(file_leaf("build.nbt").unwrap(), b"independent")
            .unwrap();
        for i in 0..config::rules().max_schematics as usize {
            dir.write_new(file_leaf(&format!("old_{i}.nbt")).unwrap(), b"existing")
                .unwrap();
        }
        let oldest = file_leaf("old_0.nbt").unwrap();
        let old_path = instance
            .path()
            .join("sunrise-mod-data/create/schematics/uploaded/Alex/old_0.nbt");
        std::fs::OpenOptions::new()
            .write(true)
            .open(old_path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        let fixture = Structure {
            size: [1, 1, 1],
            entities: vec![sch::EntityInfo {
                pos: [0.5; 3],
                block_pos: [0; 3],
                nbt: Nbt::Compound(BTreeMap::from([
                    ("id".into(), Nbt::String("minecraft:armor_stand".into())),
                    (
                        "size_fixture".into(),
                        Nbt::ByteArray(incompressible_padding()),
                    ),
                ])),
            }],
            ..Structure::default()
        };
        let too_big = capture_to_upload(
            instance.path(),
            "Alex",
            "build",
            Some(3),
            |_| true,
            || Some(fixture),
        );
        assert!(matches!(too_big, Err(UploadError::TooLarge(n)) if n > 256_000));
        assert_eq!(read_bounded(&dir, oldest, 256).unwrap(), b"existing");
        assert!(!dir.occupied(file_leaf("build.nbt").unwrap()).unwrap());
        assert_eq!(
            dir.regular_files(sch::valid_file).unwrap().len(),
            config::rules().max_schematics as usize
        );

        let stone = sch::PaletteState::new("minecraft:stone".into(), BTreeMap::new()).unwrap();
        let coords =
            (0..20).flat_map(|y| (0..20).flat_map(move |x| (0..20).map(move |z| [x, y, z])));
        let cube = Structure::capture(
            [20; 3],
            coords.map(|pos| (pos, stone.clone(), sch::Class::Full)),
        );
        assert_eq!(cube.blocks.len(), 8_000);
        let receipt = capture_to_upload(
            instance.path(),
            "Alex",
            "build",
            Some(3),
            |_| true,
            || Some(cube.clone()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (receipt.slot, receipt.file.as_str(), receipt.size),
            (3, "build.nbt", [20; 3])
        );
        assert!(!dir.occupied(oldest).unwrap());
        assert_eq!(
            dir.regular_files(sch::valid_file).unwrap().len(),
            config::rules().max_schematics as usize
        );
        let saved = read_bounded(&dir, file_leaf(&receipt.file).unwrap(), 256).unwrap();
        assert!((saved.len() as u64) < 256_000);
        let raw = gzip::decode(&saved, Limits::UPLOAD.unpacked).expect("gzip decoding");
        assert!((raw.len() as u64) > 256_000);
        assert_eq!(
            decode_structure(&receipt.file, &saved, |_| true),
            Some(cube)
        );
        assert_eq!(
            read_bounded(&root, file_leaf("build.nbt").unwrap(), 256).unwrap(),
            b"independent"
        );
    }

    #[test]
    fn a_quill_upload_keeps_the_captured_block_entity_data() {
        let instance = TempDir::new("create-quill-data");
        let chest = sch::PaletteState::new("minecraft:chest".into(), BTreeMap::new()).unwrap();
        let mut structure = Structure::capture([1; 3], [([0; 3], chest, sch::Class::WithEntity)]);
        let items = Nbt::List(vec![Nbt::compound([
            ("id", Nbt::String("minecraft:diamond".into())),
            ("count", Nbt::Int(3)),
        ])]);
        structure.blocks[0].nbt = Some(Nbt::compound([
            ("id", Nbt::String("minecraft:chest".into())),
            ("Items", items),
        ]));
        let receipt = capture_to_upload(
            instance.path(),
            "Alex",
            "chest",
            Some(0),
            |_| true,
            || Some(structure.clone()),
        )
        .unwrap()
        .unwrap();
        let dir = owner_folder(
            &folder(instance.path(), false).unwrap(),
            owner_leaf("Alex").unwrap(),
            false,
        )
        .unwrap();
        let saved = read_bounded(&dir, file_leaf(&receipt.file).unwrap(), 256).unwrap();
        assert_eq!(
            decode_structure(&receipt.file, &saved, |_| true),
            Some(structure)
        );
    }

    #[test]
    fn a_ghost_of_more_data_than_the_limit_shows_without_it() {
        let instance = TempDir::new("create-ghost-data");
        let dir = folder(instance.path(), true).unwrap();
        let vault = sch::PaletteState::new("create:item_vault".into(), BTreeMap::new()).unwrap();
        let most = Limits::UPLOAD.with_data as i32;
        for (file, count) in [("full.nbt", most), ("over.nbt", most + 1)] {
            let cells = (0..count).map(|i| {
                let at = [i % 32, i / 1024, i / 32 % 32];
                (at, vault.clone(), sch::Class::WithEntity)
            });
            let mut structure = Structure::capture([32; 3], cells);
            for block in &mut structure.blocks {
                block.nbt = Some(Nbt::compound([("Length", Nbt::Int(1))]));
            }
            let leaf = file_leaf(file).unwrap();
            dir.write_new(leaf, &encode_structure(&structure).unwrap())
                .unwrap();
            let shown = read_shown(&dir, leaf, |_| true).unwrap();
            assert_eq!(shown.blocks.len(), count as usize);
            let with_data = shown.blocks.iter().filter(|b| b.nbt.is_some()).count();
            assert_eq!(with_data, if count > most { 0 } else { count as usize });
        }
    }

    #[test]
    fn an_ordinary_save_keeps_blocks_and_entities_in_the_local_folder_only() {
        let instance = TempDir::new("create-local-save");
        let stone = sch::PaletteState::new("minecraft:stone".into(), BTreeMap::new()).unwrap();
        let mut structure = Structure::capture([1; 3], [([0; 3], stone, sch::Class::Full)]);
        structure.entities = vec![sch::EntityInfo {
            pos: [0.5; 3],
            block_pos: [0; 3],
            nbt: Nbt::Compound(BTreeMap::from([
                ("id".into(), Nbt::String("minecraft:armor_stand".into())),
                ("Invisible".into(), Nbt::Byte(1)),
            ])),
        }];
        let bytes = encode_structure(&structure).unwrap();
        assert_eq!(
            write_export(instance.path(), "build", &bytes).unwrap(),
            "build.nbt"
        );
        assert_eq!(
            write_export(instance.path(), "build", &bytes).unwrap(),
            "build_1.nbt"
        );
        let root = folder(instance.path(), false).unwrap();
        for file in ["build.nbt", "build_1.nbt"] {
            assert_eq!(
                read_structure(&root, file_leaf(file).unwrap(), |_| true, |_, _, _| {}),
                Some(structure.clone())
            );
        }
        assert!(
            !instance
                .path()
                .join("sunrise-mod-data/create/schematics/uploaded")
                .exists()
        );
    }

    #[test]
    fn the_table_lists_only_the_schematics_folder() {
        let instance = TempDir::new("create-table-listing");
        assert!(table_files(instance.path()).is_empty());
        let root = folder(instance.path(), true).unwrap();
        let alex = owner_folder(&root, owner_leaf("Alex").unwrap(), true).unwrap();
        alex.write_new(file_leaf("saved.nbt").unwrap(), b"alex")
            .unwrap();
        for name in ["b.nbt", "a.nbt"] {
            root.write_new(file_leaf(name).unwrap(), b"root").unwrap();
        }
        assert_eq!(table_files(instance.path()), ["a.nbt", "b.nbt"]);
    }

    #[test]
    fn files_keep_their_root_through_gzip() {
        let root = Tag::compound([
            ("DataVersion", Tag::Int(3955)),
            (
                "size",
                Tag::List(vec![Tag::Int(1), Tag::Int(2), Tag::Int(3)]),
            ),
            ("name", Tag::String("schematic".into())),
        ]);
        let raw = write_named(&root).expect("writable");
        // A named root: its type, an empty name, then the payload.
        assert_eq!(&raw[..3], &[10, 0, 0]);
        let gz = gzip::encode(&raw).expect("gzip encoding");
        let back = gzip::decode(&gz, usize::MAX).expect("gzip decoding");
        assert_eq!(back, raw);
        let engine = to_engine(&root);
        assert_eq!(engine.get("DataVersion"), Some(&Nbt::Int(3955)));
        assert_eq!(to_game(&engine), root);
    }

    #[test]
    fn a_named_root_is_read_past_its_name() {
        let structure = Structure {
            data_version: Some(1),
            ..Structure::default()
        };
        let raw = write_named(&to_game(&structure.to_nbt())).unwrap();
        let named = [&[10, 0, 3, b'a', b'b', b'c'], &raw[3..]].concat();
        let gz = gzip::encode(&named).unwrap();
        assert_eq!(decode_structure("x", &gz, |_| true), Some(structure));
    }

    #[test]
    fn a_save_the_server_would_refuse_to_load_is_not_stored() {
        let instance = TempDir::new("create-quill-limits");
        let stand = sch::EntityInfo {
            pos: [0.5; 3],
            block_pos: [0; 3],
            nbt: Nbt::compound([("id", Nbt::String("minecraft:armor_stand".into()))]),
        };
        let save = |n| {
            let structure = Structure {
                size: [1; 3],
                entities: vec![stand.clone(); n],
                ..Structure::default()
            };
            capture_to_upload(
                instance.path(),
                "Alex",
                "stands",
                Some(0),
                |_| true,
                || Some(structure),
            )
        };
        assert!(save(Limits::UPLOAD.entities + 1).is_err());
        let saved = Uploaded::new("Alex", "stands.nbt").unwrap();
        assert!(read_uploaded(instance.path(), saved, |_| true, |_, _, _| {}).is_none());
        assert!(save(Limits::UPLOAD.entities).is_ok());
    }

    #[test]
    fn no_more_than_the_limit_is_read() {
        let read = |n: u64| read_at_most(io::repeat(7).take(n), 10).unwrap();
        assert_eq!(read(10), Some(vec![7; 10]));
        assert_eq!(read(11), None);
        assert_eq!(read_at_most(io::repeat(7), 10).unwrap(), None);
    }
}
