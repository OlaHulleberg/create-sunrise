//! What Create keeps as the overworld's `SavedData` (the railway, the logistics networks, the
//! station ports, the cart couplings): one gzip NBT file each in the world's own folder
//! (`<world>/sunrise-mod-data/create/`), written as the server starts a world save, and read at
//! the first one, which opens the world before any level ticks or a column loads. A level's
//! attachments can only be written while the server is in that level, and a save can start in any
//! of them; the overworld doesn't tick while every player is elsewhere. Worlds saved before 6.0.11-0.2.1 hold the data in the overworld's attachment, which
//! is read when there is no file.

use super::nested;
use super::server::ServerLevel;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentKey, Compound, Holder, Registrar, ServerHost,
    Tag,
};
use create_engine::gzip;
use create_engine::java_railway::{self, Railway};
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

/// How long a file that can't be read is left alone before it is read again.
const RETRY: Duration = Duration::from_secs(60);

/// What the files hold, as the log names it.
const KEPT: &str = "a structure or a package under way";

pub(super) struct WorldData {
    /// The attachment older versions kept it in.
    id: &'static str,
    file: &'static str,
    key: RwLock<Option<AttachmentKey<Compound>>>,
    /// The file that couldn't be read, and when.
    unread: Mutex<Option<(PathBuf, Instant)>>,
}

impl WorldData {
    pub(super) const fn new(id: &'static str, file: &'static str) -> Self {
        Self {
            id,
            file,
            key: RwLock::new(None),
            unread: Mutex::new(None),
        }
    }

    pub(super) fn register(&self, r: &mut dyn Registrar) {
        let descriptor =
            AttachmentDescriptor::new(self.id, Compound::new).serialize(AttachmentCodec {
                encode: |data, _| Ok(Some(data.clone())),
                decode: |data, _| Ok(data.clone()),
            });
        match r.register_attachment_type(descriptor) {
            Ok(key) => {
                if let Ok(mut slot) = self.key.write() {
                    *slot = Some(key);
                }
            }
            Err(e) => crate::create_log!("[create] the attachment {} was refused: {e:?}", self.id),
        }
    }

    /// What the world holds. `None` while it can't be read: nothing may be saved over it then, and
    /// the caller asks again.
    pub(super) fn load(&self, lv: &mut ServerLevel<'_>) -> Option<Option<Compound>> {
        let dir = folder(&*lv.host)?;
        let path = dir.join(self.file);
        let mut unread = self.unread.lock().ok()?;
        if unread
            .as_ref()
            .is_some_and(|(p, at)| *p == path && at.elapsed() < RETRY)
        {
            return None;
        }
        match read(&dir, self.file) {
            Ok(Some(data)) => return Some(Some(data)),
            Ok(None) => (),
            Err(e) => {
                log::error!(
                    "create: {} can't be read, so what it holds is missing and not saved: {e}",
                    path.display()
                );
                *unread = Some((path, Instant::now()));
                return None;
            }
        }
        // `Holder::Level` is the level the server is in.
        if !lv.level.in_place(&*lv.host) {
            return None;
        }
        let key = self.key.read().ok()?.clone()?;
        match key.get_existing(&mut *lv.host, Holder::Level, |data| data.cloned()) {
            Ok(data) => Some(data),
            Err(e) => {
                log::error!("create: the saved {} can't be read: {e:?}", self.id);
                *unread = Some((path, Instant::now()));
                None
            }
        }
    }

    /// Writes it from whichever level the server is in. False when it was not written: what the
    /// file held stays, and the caller saves again.
    pub(super) fn save(&self, host: &dyn ServerHost, data: Compound) -> bool {
        self.save_encoded(host, encoded(&Tag::Compound(data)))
    }

    /// [`Self::save`] of a compound that was [`encoded`].
    pub(super) fn save_encoded(&self, host: &dyn ServerHost, raw: io::Result<Vec<u8>>) -> bool {
        folder(host).is_some_and(|dir| put_encoded(&dir, self.file, raw))
    }
}

/// What `file` of the world's folder holds. None when no world is open.
pub(super) fn read_file(host: &dyn ServerHost, file: &str) -> Option<io::Result<Option<Compound>>> {
    Some(read(&folder(host)?, file))
}

/// The most a file of Create for Java's may hold.
const MOST_OF_JAVAS: usize = 1 << 27;

/// What Create for Java saved for the world as `name` (`SavedData`): in the world's `data`, or in
/// the overworld's folder of a world this game made.
pub(super) fn read_javas(host: &dyn ServerHost, name: &str) -> Option<Compound> {
    let file = javas(host, name)?;
    match read_named(&file) {
        Ok(data) => Some(data),
        Err(e) => {
            log::warn!("create: {} can't be read: {e}", file.display());
            None
        }
    }
}

fn javas(host: &dyn ServerHost, name: &str) -> Option<PathBuf> {
    let world = host.world_dir()?;
    let overworld = world.join("dimensions/minecraft/overworld");
    [world, overworld]
        .map(|dir| dir.join("data").join(format!("{name}.dat")))
        .into_iter()
        .find(|file| file.is_file())
}

const RAILWAY: &str = "create_tracks";
pub(super) const LOGISTICS: &str = "create_logistics";

/// Whether the world has a railway file of Create for Java.
pub(super) fn has_javas_railway(host: &dyn ServerHost) -> bool {
    javas(host, RAILWAY).is_some()
}

/// Whether another game than this one and the plain one had the world, or it has a file of Create
/// for Java: the game keeps in `level.dat` the brand of each that opened it. None when no world is
/// open.
pub(super) fn may_be_javas(host: &dyn ServerHost) -> Option<bool> {
    let level = host.world_dir()?.join("level.dat");
    let has = |name: &&str| javas(host, name).is_some();
    Some([RAILWAY, LOGISTICS].iter().any(has) || had_by_others(&level))
}

fn had_by_others(level: &Path) -> bool {
    let Ok(Some(Tag::Compound(data))) =
        named_root(level).map(|mut root| root.remove(&"Data".into()))
    else {
        return false;
    };
    let other = |brand: &Tag| matches!(brand, Tag::String(b) if !["vanilla", "sunrise"].contains(&&*b.to_string_lossy()));
    matches!(data.get(&"ServerBrands".into()), Some(Tag::List(all)) if all.iter().any(other))
}

/// What a file of Java's holds, unpacked, and the railway in it.
type Read = (Vec<u8>, Railway);

/// The railway of Create for Java the world has a file of, and that file.
pub(super) fn javas_railway(host: &dyn ServerHost) -> Option<(PathBuf, io::Result<Read>)> {
    let file = javas(host, RAILWAY)?;
    let railway = unpacked(&file).and_then(|raw| {
        let railway = java_railway::read(&raw).map_err(invalid)?;
        Ok((raw, railway))
    });
    Some((file, railway))
}

/// What a file of Create for Java's holds, its compression taken off.
fn unpacked(file: &Path) -> io::Result<Vec<u8>> {
    let mut packed = Vec::new();
    let most = MOST_OF_JAVAS as u64;
    fs::File::open(file)?
        .take(most + 1)
        .read_to_end(&mut packed)?;
    if packed.len() > MOST_OF_JAVAS {
        return Err(invalid("too large"));
    }
    gzip::decode(&packed, MOST_OF_JAVAS).map_err(invalid)
}

fn read_named(file: &Path) -> io::Result<Compound> {
    match named_root(file)?.remove(&"data".into()) {
        Some(Tag::Compound(data)) => Ok(data),
        _ => Err(invalid("no data")),
    }
}

fn named_root(file: &Path) -> io::Result<Compound> {
    let mut raw = unpacked(file)?;
    // The root's name, which the network form leaves out.
    let named = raw.get(1..3).map(|n| u16::from_be_bytes([n[0], n[1]]));
    let name = 1..3 + usize::from(named.ok_or_else(|| invalid("cut short"))?);
    if name.end > raw.len() {
        return Err(invalid("cut short"));
    }
    raw.drain(name);
    match Tag::from_network_bytes(&raw, Some(u64::MAX)).map_err(invalid)? {
        (Tag::Compound(root), _) => Ok(root),
        _ => Err(invalid("not a compound")),
    }
}

/// Writes `file` of the world's folder; whether it was written.
pub(super) fn write_file(host: &dyn ServerHost, file: &str, data: Compound) -> bool {
    folder(host).is_some_and(|dir| put(&dir, file, data))
}

/// Writes `file` of the world's folder `dir`; whether it was written.
pub(super) fn put(dir: &Path, file: &str, data: Compound) -> bool {
    put_encoded(dir, file, encoded(&Tag::Compound(data)))
}

fn put_encoded(dir: &Path, file: &str, raw: io::Result<Vec<u8>>) -> bool {
    raw.and_then(|raw| write(dir, file, &raw))
        .inspect_err(|e| log::error!("create: {} can't be saved: {e}", dir.join(file).display()))
        .is_ok()
}

/// Removes `file` of the world's folder `dir`; whether it is gone.
pub(super) fn remove(dir: &Path, file: &str) -> bool {
    fs::remove_file(dir.join(file))
        .inspect_err(|e| log::error!("create: {} can't be removed: {e}", dir.join(file).display()))
        .is_ok()
}

/// `file` of the world's folder `dir`, which can't be read, gets another name.
pub(super) fn put_aside(dir: &Path, file: &str) {
    let aside = dir.join(format!("{file}.damaged"));
    match fs::rename(dir.join(file), &aside) {
        Ok(()) => log::error!("create: it is kept as {}", aside.display()),
        Err(e) => log::error!("create: {file} can't be put aside: {e}"),
    }
}

/// [`put_aside`] of `file` in the world's folder.
pub(super) fn set_aside(host: &dyn ServerHost, file: &str) {
    if let Some(dir) = folder(host) {
        put_aside(&dir, file);
    }
}

pub(super) fn folder(host: &dyn ServerHost) -> Option<PathBuf> {
    Some(host.world_dir()?.join("sunrise-mod-data").join("create"))
}

fn invalid(e: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{e:?}"))
}

pub(super) fn read(dir: &Path, file: &str) -> io::Result<Option<Compound>> {
    let bytes = match fs::read(dir.join(file)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let raw = gzip::decode(&bytes, usize::MAX).map_err(invalid)?;
    match Tag::from_network_bytes(&raw, Some(u64::MAX)).map_err(invalid)? {
        (Tag::Compound(data), _) => Ok(Some(nested::unpacked(&data))),
        _ => Err(invalid("not a compound")),
    }
}

/// `tag` as a file has it, before it is compressed.
pub(super) fn encoded(tag: &Tag) -> io::Result<Vec<u8>> {
    match tag.to_network_bytes() {
        Ok(raw) => Ok(raw),
        Err(_) => nested::packed_tag(tag.clone(), nested::READ, KEPT)
            .to_network_bytes()
            .map_err(invalid),
    }
}

/// `tag` [`encoded`] for a file that has it `inside` as many lists and compounds, one at least.
pub(super) fn encoded_inside(tag: Tag, inside: usize) -> io::Result<Vec<u8>> {
    let nested = (0..inside).fold(tag, |t, _| Tag::List(vec![t]));
    // After a list's own type come its elements' type and how many there are, one here.
    let raw = encoded(&nested)?;
    let mut own = raw[5 * inside..].to_vec();
    own[0] = raw[5 * inside - 4];
    Ok(own)
}

/// The new file takes the old one's place only once all of it is on the disk.
fn write(dir: &Path, file: &str, raw: &[u8]) -> io::Result<()> {
    let bytes = gzip::encode(raw)?;
    fs::create_dir_all(dir)?;
    let staged = dir.join(format!("{file}.new"));
    let mut out = fs::File::create(&staged)?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    drop(out);
    fs::rename(staged, dir.join(file))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::glue::temp_dir::TempDir;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    fn data(n: i32) -> Compound {
        Compound::from([("n".into(), Tag::Int(n))])
    }

    #[test]
    fn a_file_is_read_back_and_replaced() {
        let world = TempDir::new("create-world");
        let dir = world.path().join("sunrise-mod-data").join("create");
        assert!(read(&dir, "a.nbt").unwrap().is_none());
        assert!(put(&dir, "a.nbt", data(1)));
        // A backup made of hard links keeps what it had.
        fs::hard_link(dir.join("a.nbt"), dir.join("backup.nbt")).unwrap();
        assert!(put(&dir, "a.nbt", data(2)));
        assert!(read(&dir, "a.nbt").unwrap() == Some(data(2)));
        assert!(read(&dir, "backup.nbt").unwrap() == Some(data(1)));
    }

    #[test]
    fn more_than_the_network_quota_is_read_back() {
        let world = TempDir::new("create-world");
        let many = Compound::from([(
            "l".into(),
            Tag::List((0..200_000).map(|n| Tag::Compound(data(n))).collect()),
        )]);
        assert!(put(world.path(), "a.nbt", many.clone()));
        assert!(read(world.path(), "a.nbt").unwrap() == Some(many));
    }

    #[test]
    fn what_is_nested_past_the_format_is_read_back() {
        let world = TempDir::new("create-world");
        let boxes = Tag::Compound(crate::glue::nested::tests::boxes(126));
        let inside = (0..20).fold(boxes, |t, _| Tag::List(vec![t]));
        let data = Compound::from([("a".into(), inside)]);
        assert!(Tag::Compound(data.clone()).to_network_bytes().is_err());
        assert!(put(world.path(), "a.nbt", data.clone()));
        assert!(read(world.path(), "a.nbt").unwrap() == Some(data));
    }

    #[test]
    fn a_part_of_a_file_is_encoded_as_on_its_own() {
        let deep = |n| (0..n).fold(Tag::Int(7), |t, _| Tag::List(vec![t]));
        for tag in [Tag::Compound(data(3)), deep(1), deep(507)] {
            let own = encoded(&tag).unwrap();
            assert!(encoded_inside(tag, 5).unwrap() == own);
        }
        assert!(encoded_inside(deep(508), 5).is_ok());
    }

    /// `root` as `NbtIo.writeCompressed` writes a file, its root named `name`.
    pub(in crate::glue) fn javas(name: &str, root: Compound) -> Vec<u8> {
        let mut raw = encoded(&Tag::Compound(root)).unwrap();
        let named = [&(name.len() as u16).to_be_bytes()[..], name.as_bytes()].concat();
        raw.splice(1..1, named);
        gzip::encode(&raw).unwrap()
    }

    #[test]
    fn a_file_of_java_s_is_read_and_a_damaged_one_is_not() {
        let world = TempDir::new("create-world");
        let file = world.path().join("a.dat");
        let root = |data| {
            Compound::from([
                ("data".into(), data),
                ("DataVersion".into(), Tag::Int(3955)),
            ])
        };
        for name in ["", "root"] {
            fs::write(&file, javas(name, root(Tag::Compound(data(4))))).unwrap();
            assert!(read_named(&file).unwrap() == data(4));
        }
        let whole = fs::read(&file).unwrap();
        let bad = [
            whole[..whole.len() / 2].to_vec(),
            Vec::new(),
            b"no gzip".to_vec(),
            gzip::encode(&[]).unwrap(),
            gzip::encode(&[10, 0xff, 0xff, 1]).unwrap(),
            gzip::encode(&vec![0; MOST_OF_JAVAS + 1]).unwrap(),
            javas("", root(Tag::Int(1))),
            javas("", Compound::new()),
        ];
        for bytes in bad {
            fs::write(&file, bytes).unwrap();
            assert!(read_named(&file).is_err());
        }
    }

    /// The game keeps the brands of those that opened a world before it.
    #[test]
    fn a_world_another_game_had_is_told_by_its_brands() {
        let world = TempDir::new("create-world");
        let file = world.path().join("level.dat");
        let brands = |all: &[&str]| {
            let all = all.iter().map(|b| Tag::String((*b).into())).collect();
            let data = Compound::from([("ServerBrands".into(), Tag::List(all))]);
            javas("", Compound::from([("Data".into(), Tag::Compound(data))]))
        };
        assert!(!had_by_others(&file));
        for (all, others) in [
            (&["sunrise"][..], false),
            (&["vanilla", "sunrise"], false),
            (&["neoforge", "sunrise"], true),
        ] {
            fs::write(&file, brands(all)).unwrap();
            assert_eq!(had_by_others(&file), others, "{all:?}");
        }
        fs::write(&file, b"damaged").unwrap();
        assert!(!had_by_others(&file));
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_world() {
        let world = TempDir::new("create-world");
        assert!(put(world.path(), "a.nbt", data(1)));
        let whole = fs::read(world.path().join("a.nbt")).unwrap();
        for bytes in [&whole[..whole.len() / 2], &[][..]] {
            fs::write(world.path().join("a.nbt"), bytes).unwrap();
            assert!(read(world.path(), "a.nbt").is_err());
        }
    }

    #[test]
    fn an_older_world_s_attachment_is_read_until_a_file_is_written() {
        isolated_assembly(
            "glue::world_data::tests::an_older_world_s_attachment_is_read_until_a_file_is_written",
            || {
                static DATA: WorldData = WorldData::new("create:test_data", "test.nbt");
                let (mut s, _) = TestServer::with_carts(&[], |r| DATA.register(r));
                assert!(DATA.load(&mut s.level()) == Some(None));
                let key = DATA.key.read().unwrap().clone().unwrap();
                key.set(&mut s, Holder::Level, data(1)).unwrap();
                assert!(DATA.load(&mut s.level()) == Some(Some(data(1))));
                // The server is in another level, whose attachments these are not.
                s.parked = true;
                assert!(DATA.load(&mut s.level()).is_none());
                assert!(DATA.save(&s, data(2)));
                assert!(DATA.load(&mut s.level()) == Some(Some(data(2))));
                s.parked = false;
                // A damaged file is not passed over for the attachment, which is older.
                let file = folder(&s).unwrap().join("test.nbt");
                fs::write(file, b"damaged").unwrap();
                assert!(DATA.load(&mut s.level()).is_none());
            },
        );
    }
}
