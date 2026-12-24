//! An engine stack's name ([`super::items::key_of`]) outside the engine. It holds the stack's whole
//! data as text, and an NBT string at most 65,535 bytes: so a long one is saved as the item's own
//! compound ([`saved`]), and sent to clients cut to what its picture needs ([`shown`]). A stack a
//! client names back to the server goes as the client holds it: cut and marked where the server sent
//! it so ([`sent`]). Only the server marks, as a client's copy may differ from what it was sent.

use super::items::{POTION_CONTENTS, contents_of_tag, contents_tag};
use crate::platform::{Compound, Host, ItemStack, PlayerRef, ServerHost, Tag, Text};
use create_engine::potion::Contents;
use create_engine::tank;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

/// The longest name a client is sent: a longer one loses what no picture shows.
pub const SHOWN_MAX: usize = create_engine::belt::NAME_MAX;

/// The same of an item's data, as network bytes.
pub const SHOWN_BYTES: usize = SHOWN_MAX / 2;

const COMPONENTS: &str = "components";

/// The components an item model, its tints or its special renderer read, kept the longest when a
/// shown item is cut.
const PICTURE: [&str; 25] = [
    "banner_patterns",
    "base_color",
    "block_state",
    "bundle_contents",
    "charged_projectiles",
    "custom_model_data",
    "damage",
    "dyed_color",
    "enchantment_glint_override",
    "enchantments",
    "firework_explosion",
    "fireworks",
    "intangible_projectile",
    "item_model",
    "lodestone_tracker",
    "map_color",
    "map_decorations",
    "map_id",
    "max_damage",
    "pot_decorations",
    "potion_contents",
    "profile",
    "stored_enchantments",
    "trim",
    "unbreakable",
];

fn pictured(component: &str) -> bool {
    let name = component.trim_start_matches('!');
    PICTURE.contains(&name.strip_prefix("minecraft:").unwrap_or(name))
}

/// `bytes` in hex, as a name holds them.
pub(crate) fn push_hex(name: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    name.reserve(2 * bytes.len());
    for b in bytes {
        name.push(char::from(DIGITS[usize::from(b >> 4)]));
        name.push(char::from(DIGITS[usize::from(b & 15)]));
    }
}

/// The item NBT (without its count) a name holds after its `#`.
pub(crate) fn held_nbt(name: &str) -> Option<Compound> {
    fn digit(c: u8) -> Option<u8> {
        char::from(c).to_digit(16).map(|d| d as u8)
    }
    let (_, hex) = name.split_once('#')?;
    let (pairs, []) = hex.as_bytes().as_chunks::<2>() else {
        return None;
    };
    let bytes: Option<Vec<u8>> = pairs
        .iter()
        .map(|&[a, b]| Some(digit(a)? << 4 | digit(b)?))
        .collect();
    kept(&bytes?)
}

/// The compound of a stack's NBT the engine keeps as bytes, however big: a packet's quota (2 MiB as
/// the game counts, which a shulker box of written books passes) is not for what the server holds.
pub(crate) fn kept(bytes: &[u8]) -> Option<Compound> {
    match kept_tag(bytes)? {
        Tag::Compound(nbt) => Some(nbt),
        _ => None,
    }
}

/// [`kept`] of any tag.
pub(crate) fn kept_tag(bytes: &[u8]) -> Option<Tag> {
    Some(Tag::from_network_bytes(bytes, Some(u64::MAX)).ok()?.0)
}

/// The item compound (`id`, `components`, `count` 1) of the stack `name` names; an empty one for no
/// name. Needs no item registry.
pub(crate) fn to_nbt(name: &str) -> Compound {
    if name.is_empty() {
        return Compound::new();
    }
    if let Some(mut nbt) = held_nbt(name) {
        nbt.entry("count".into()).or_insert(Tag::Int(1));
        return nbt;
    }
    // A potion named by its contents is saved as the bottle item holding them, as Java saves one,
    // so the id is always a real item id.
    let potion = tank::split_potion_item(name)
        .and_then(|(bottle, c)| Some((bottle, contents_tag(&Contents::decode(c)?)?)));
    let mut nbt = Compound::from([("count".into(), Tag::Int(1))]);
    let id = match potion {
        Some((bottle, contents)) => {
            let components = Compound::from([(POTION_CONTENTS.into(), contents)]);
            nbt.insert(COMPONENTS.into(), Tag::Compound(components));
            bottle
        }
        None => name,
    };
    nbt.insert("id".into(), Tag::String(id.into()));
    nbt
}

/// The name [`super::items::key_of`] gives the stack whose item compound is `nbt`, whatever its
/// count; empty for none. Needs no item registry.
pub(crate) fn from_nbt(nbt: &Compound) -> String {
    let id = match nbt.get(&"id".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => return String::new(),
    };
    let Some(Tag::Compound(components)) = nbt.get(&COMPONENTS.into()) else {
        return id;
    };
    let contents = components.get(&POTION_CONTENTS.into());
    let potion = tank::Bottle::of_item(&id).map(|_| {
        let contents = contents.map(contents_of_tag).unwrap_or_default();
        tank::potion_item(&id, &contents.encode())
    });
    let only_contents = components.len() == 1 && contents.is_some();
    let mut name = match potion {
        Some(potion) if only_contents => return potion,
        Some(potion) => potion,
        None => id.clone(),
    };
    let mut nbt = nbt.clone();
    nbt.remove(&"count".into());
    let Ok(bytes) = Tag::Compound(nbt).to_network_bytes() else {
        return id;
    };
    name.push('#');
    push_hex(&mut name, &bytes);
    name
}

/// Whether `name` is sure to fit an NBT string, whose bytes are at most twice a name's that isn't
/// ASCII.
fn fits_string(name: &str) -> bool {
    let most = usize::from(u16::MAX);
    name.len() <= if name.is_ascii() { most } else { most / 2 }
}

/// A stack's name as it is saved, read back by [`read`]: as it is when it fits, as a belt's data is
/// made every tick that its items move and the string is the cheaper; else its item's compound.
pub(crate) fn saved(name: &str) -> Tag {
    if fits_string(name) {
        Tag::String(name.into())
    } else {
        Tag::Compound(to_nbt(name))
    }
}

/// A name as [`saved`] wrote it, or as versions before it did (a string of any length); None for
/// neither or an empty one.
pub(crate) fn read(tag: Option<&Tag>) -> Option<String> {
    let name = match tag? {
        Tag::String(s) => s.to_string_lossy(),
        Tag::Compound(nbt) => from_nbt(nbt),
        _ => return None,
    };
    (!name.is_empty()).then_some(name)
}

/// The key of fluid `id` with `components` ([`tank::Other::key`]): their entries go in by name, so
/// that equal ones are one fluid. None for what NBT can't hold.
pub(crate) fn fluid_key(id: &str, components: &Compound) -> Option<String> {
    let bytes = by_name(&Tag::Compound(components.clone()))
        .to_network_bytes()
        .ok()?;
    let mut key = format!("{id}#");
    push_hex(&mut key, &bytes);
    Some(key)
}

/// `tag` with each compound's entries put in by name.
fn by_name(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(c) => {
            let mut entries: Vec<_> = c.iter().collect();
            entries.sort_by_key(|(k, _)| k.to_string_lossy());
            Tag::Compound(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.clone(), by_name(v)))
                    .collect(),
            )
        }
        Tag::List(l) => Tag::List(l.iter().map(by_name).collect()),
        t => t.clone(),
    }
}

/// The compound (`id`, `components`) of the fluid `key` names; a potion's is its bottle's item.
fn fluid_nbt(key: &str) -> Compound {
    match key.split_once('#') {
        Some((id, _)) if !key.contains('|') => Compound::from([
            ("id".into(), Tag::String(id.into())),
            (
                COMPONENTS.into(),
                Tag::Compound(held_nbt(key).unwrap_or_default()),
            ),
        ]),
        _ => to_nbt(key),
    }
}

/// The key of the fluid [`fluid_nbt`] made `nbt` of.
fn fluid_from_nbt(nbt: &Compound) -> Option<String> {
    let Some(Tag::String(id)) = nbt.get(&"id".into()) else {
        return None;
    };
    let id = id.to_string_lossy();
    if tank::Bottle::of_item(&id).is_some() {
        return Some(from_nbt(nbt));
    }
    match nbt.get(&COMPONENTS.into()) {
        Some(Tag::Compound(c)) if !c.is_empty() => fluid_key(&id, c),
        _ => Some(id),
    }
}

/// [`saved`] for a fluid's key ([`tank::Fluid::key`]), read back by [`read_fluid`].
pub(crate) fn saved_fluid(key: &str) -> Tag {
    if fits_string(key) {
        Tag::String(key.into())
    } else {
        Tag::Compound(fluid_nbt(key))
    }
}

/// A fluid's key as [`saved_fluid`] wrote it, or as versions before it did; None for no fluid.
pub(crate) fn read_fluid(tag: Option<&Tag>) -> Option<String> {
    let key = match tag? {
        Tag::String(s) => s.to_string_lossy(),
        Tag::Compound(nbt) => fluid_from_nbt(nbt).or_else(|| {
            // 0.2.5 saved another mod's fluid of that size without its id.
            log::error!("create: a saved fluid doesn't say which it is, so it is lost");
            None
        })?,
        _ => return None,
    };
    (!key.is_empty()).then_some(key)
}

/// Cuts the item compound `nbt` to at most `most` network bytes: the biggest components no picture
/// shows go first, then the biggest of the others.
pub(crate) fn cut(nbt: &mut Compound, most: usize) {
    let size = |t: Tag| t.to_network_bytes().map_or(usize::MAX, |b| b.len());
    let mut left = size(Tag::Compound(nbt.clone()));
    if left <= most {
        return;
    }
    let Some(Tag::Compound(components)) = nbt.get_mut(&COMPONENTS.into()) else {
        return;
    };
    let mut parts: Vec<_> = components
        .iter()
        .map(|(k, v)| {
            let name = k.to_string_lossy();
            let one = Compound::from([(k.clone(), v.clone())]);
            (pictured(&name), size(Tag::Compound(one)), k.clone())
        })
        .collect();
    parts.sort_by_key(|(pictured, size, _)| (*pictured, std::cmp::Reverse(*size)));
    for (_, size, key) in parts {
        if left <= most {
            break;
        }
        components.remove(&key);
        // Its size counts a compound's own bytes too.
        left = left.saturating_sub(size.saturating_sub(16));
    }
    if components.is_empty() {
        nbt.remove(&COMPONENTS.into());
    }
}

/// The bytes of long names kept with what they were cut to.
const CUT_KEPT: usize = 32 << 20;

/// Long names last shown, each with what it was cut to.
#[derive(Default)]
struct Cuts {
    bytes: usize,
    known: HashMap<u64, (String, String)>,
}

thread_local! {
    static CUTS: RefCell<Cuts> = RefCell::default();
}

/// A key of `name` cut to `most`, from parts of it: names run to megabytes, and some are asked for
/// every tick.
fn cut_key(name: &str, most: usize) -> u64 {
    let mut hash = DefaultHasher::new();
    (name.len(), most).hash(&mut hash);
    for part in name.as_bytes().chunks(name.len() / 32 + 1) {
        part[..part.len().min(64)].hash(&mut hash);
    }
    hash.finish()
}

/// `name` as clients are sent it, at most `most` bytes long: itself when it fits, else of the same
/// item without what its picture doesn't need ([`cut`]). For a fluid's key see [`shown_fluid`].
pub(crate) fn shown(name: &str, most: usize) -> Cow<'_, str> {
    if name.len() <= most {
        return Cow::Borrowed(name);
    }
    Cow::Owned(once_cut(name, most, shorten))
}

/// What `shorten` makes of `name`, kept for when it is asked for again.
fn once_cut(name: &str, most: usize, shorten: fn(&str, usize) -> String) -> String {
    let key = cut_key(name, most);
    let known = CUTS.with_borrow(|c| {
        let (whole, short) = c.known.get(&key)?;
        (whole == name).then(|| short.clone())
    });
    known.unwrap_or_else(|| {
        let short = shorten(name, most);
        CUTS.with_borrow_mut(|c| {
            if c.bytes + name.len() > CUT_KEPT {
                *c = Cuts::default();
            }
            c.bytes += name.len();
            let old = c.known.insert(key, (name.to_owned(), short.clone()));
            c.bytes -= old.map_or(0, |(whole, _)| whole.len());
        });
        short
    })
}

/// Names shorter than this are read anew each time.
const READ_KEPT: usize = 16 << 10;

/// Long names last read, each with one of its stack: a machine with nowhere to put an item asks
/// for it every tick.
#[derive(Default)]
struct Reads {
    bytes: usize,
    known: HashMap<u64, (String, ItemStack)>,
}

thread_local! {
    static READS: RefCell<Reads> = RefCell::default();
}

/// One of the stack `name` names, its components held in the name.
pub(crate) fn held_stack(host: &dyn Host, name: &str) -> Option<ItemStack> {
    let read = || ItemStack::from_nbt(host, &held_nbt(name)?);
    if name.len() < READ_KEPT {
        return read();
    }
    let key = cut_key(name, 0);
    let known = READS.with_borrow(|r| {
        let (whole, stack) = r.known.get(&key)?;
        (whole == name).then(|| stack.clone())
    });
    known.or_else(|| {
        let stack = read()?;
        READS.with_borrow_mut(|r| {
            if r.bytes + name.len() > CUT_KEPT {
                *r = Reads::default();
            }
            r.bytes += name.len();
            let old = r.known.insert(key, (name.to_owned(), stack.clone()));
            r.bytes -= old.map_or(0, |(whole, _)| whole.len());
        });
        Some(stack)
    })
}

/// The world closed.
pub(super) fn forget_read() {
    READS.take();
}

/// A fluid's key as clients are sent it: a potion's as its bottle's ([`shown`]). What another
/// mod's fluid needs of its data isn't known here, so that goes whole, or without its biggest
/// components where no string holds it.
pub(crate) fn shown_fluid(key: &str) -> Cow<'_, str> {
    if key.contains('|') {
        shown(key, SHOWN_MAX)
    } else if fits_string(key) {
        Cow::Borrowed(key)
    } else {
        Cow::Owned(once_cut(key, SHOWN_MAX, shorten_fluid))
    }
}

fn shorten_fluid(key: &str, most: usize) -> String {
    let mut nbt = fluid_nbt(key);
    cut(&mut nbt, most / 2);
    fluid_from_nbt(&nbt)
        .filter(|short| short.len() <= most)
        .unwrap_or_else(|| key.split('#').next().unwrap_or_default().to_owned())
}

fn shorten(name: &str, most: usize) -> String {
    let mut nbt = to_nbt(name);
    nbt.remove(&"count".into());
    // A potion's picture is its colour.
    if let Some(Tag::Compound(components)) = nbt.get_mut(&COMPONENTS.into())
        && let Some(tag) = components.get_mut(&POTION_CONTENTS.into())
    {
        let contents = contents_of_tag(tag);
        if contents.encode().len() > most / 4 {
            let colour = Contents {
                custom_color: Some(contents.color() as i32),
                ..Contents::default()
            };
            if let Some(short) = contents_tag(&colour) {
                *tag = short;
            }
        }
    }
    // In hex, and beside it a potion's contents.
    cut(&mut nbt, (most - most / 4) / 2);
    let short = from_nbt(&nbt);
    if short.len() <= most {
        return short;
    }
    create_engine::arm::item_id(&short)
        .split('|')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// A belt's items as its clients are sent them: their names cut as far as one message needs to hold
/// them all ([`create_engine::belt::name_room`]).
pub(crate) fn shown_belt(
    mut items: create_engine::belt::Inventory,
) -> create_engine::belt::Inventory {
    let room = create_engine::belt::name_room(items.items.iter().map(|i| i.item.len()));
    for i in &mut items.items {
        if i.item.len() > room {
            i.item = shown(&i.item, room).into_owned().into();
        }
    }
    items
}

/// What clients are sent of the data `tag` of a block that moves: each item in it, a compound with
/// `id` and `components`, cut to [`SHOWN_BYTES`].
pub(crate) fn cut_items(tag: &mut Tag) {
    each_item(tag, &mut |item| {
        cut(item, SHOWN_BYTES);
        Some(())
    });
}

/// The most characters of fluids' keys clients are sent of the blocks of one moving structure: they
/// come in one block's data, of which the game reads at most 2 MiB, at two bytes or more each.
const FLUIDS_SHOWN: usize = 256 << 10;

/// Cuts the fluids in `blocks`, what clients are sent of the blocks of one moving structure, when
/// they are more than one block's data holds ([`FLUIDS_SHOWN`]).
pub(crate) fn cut_fluids(blocks: &mut HashMap<[i32; 3], Compound>) {
    let (mut fluids, mut length) = (0, 0);
    for data in blocks.values_mut() {
        each_fluid(data, &mut |key| {
            fluids += 1;
            length += key.len();
            None
        });
    }
    if length <= FLUIDS_SHOWN {
        return;
    }
    let most = SHOWN_MAX.min(FLUIDS_SHOWN / fluids);
    for data in blocks.values_mut() {
        each_fluid(data, &mut |key| match key {
            key if key.len() <= most => None,
            key if key.contains('|') => Some(shown(key, most).into_owned()),
            key => Some(once_cut(key, most, shorten_fluid)),
        });
    }
}

/// Runs `f` on the key of each fluid in `data`, and puts what it gives in its place: a saved one's
/// name, and those listed beside what a tank shows (`Tank_fluids`, `SpoutTank_fluids`).
fn each_fluid(data: &mut Compound, f: &mut dyn FnMut(&str) -> Option<String>) {
    let mut one = |tag: &mut Tag| {
        if let Tag::String(key) = tag
            && let Some(short) = f(&key.to_string_lossy())
        {
            *key = short.as_str().into();
        }
    };
    data.for_each_mut(|name, tag| match tag {
        tag @ Tag::String(_) if *name == "FluidName".into() => one(tag),
        Tag::List(keys) if name.to_string_lossy().ends_with("_fluids") => {
            keys.iter_mut().for_each(&mut one);
        }
        _ => {}
    });
    data.for_each_mut(|_, tag| match tag {
        Tag::Compound(c) => each_fluid(c, f),
        Tag::List(l) => {
            for tag in l.iter_mut() {
                if let Tag::Compound(c) = tag {
                    each_fluid(c, f);
                }
            }
        }
        _ => {}
    });
}

/// Runs `f` on each item in `tag`, a compound with `id` and `components`, until it gives None.
fn each_item(tag: &mut Tag, f: &mut impl FnMut(&mut Compound) -> Option<()>) -> Option<()> {
    match tag {
        Tag::Compound(c) => {
            let item = matches!(c.get(&"id".into()), Some(Tag::String(_)))
                && matches!(c.get(&COMPONENTS.into()), Some(Tag::Compound(_)));
            if item {
                return f(c);
            }
            let mut all = Some(());
            c.for_each_mut(|_, tag| {
                if all.is_some() {
                    all = each_item(tag, f);
                }
            });
            all
        }
        Tag::List(list) => list.iter_mut().try_for_each(|tag| each_item(tag, f)),
        _ => Some(()),
    }
}

/// The most bytes of an item a message carries. The whole inventory fits one message.
pub(crate) const SENT_BYTES: usize = 16 << 10;

/// The bytes of whole items kept for [`whole`], and the most one message of a client's may name.
pub(crate) const WHOLE_BYTES: usize = 64 << 20;

/// The custom data a cut item in a message names its whole one by.
const WHOLE: &str = "create:whole";
const CUSTOM_DATA: &str = "minecraft:custom_data";

/// Whole items by their mark, each with when it was last sent.
#[derive(Default)]
struct Wholes {
    bytes: usize,
    sent: u64,
    known: HashMap<i64, (u64, Vec<u8>)>,
}

impl Wholes {
    /// Keeps `item` under `mark`. Those sent the longest ago make room for it.
    fn keep(&mut self, mark: i64, item: &Compound) {
        self.sent += 1;
        if let Some((at, _)) = self.known.get_mut(&mark) {
            *at = self.sent;
            return;
        }
        let Ok(bytes) = Tag::Compound(item.clone()).to_network_bytes() else {
            return;
        };
        if bytes.len() > WHOLE_BYTES {
            return;
        }
        self.bytes += bytes.len();
        while self.bytes > WHOLE_BYTES
            && let Some(mark) = self.known.iter().min_by_key(|(_, k)| k.0).map(|(m, _)| *m)
        {
            self.bytes -= self.known.remove(&mark).map_or(0, |(_, old)| old.len());
        }
        self.known.insert(mark, (self.sent, bytes));
    }
}

thread_local! {
    static WHOLES: RefCell<Wholes> = RefCell::default();
}

/// The item compound `nbt` as a server's message carries it: one over [`SENT_BYTES`] is cut and
/// marked, for the server to know it again when the client names it ([`whole`]).
pub(crate) fn sent(nbt: Compound) -> Compound {
    let fits = |nbt: &Compound| {
        let bytes = Tag::Compound(nbt.clone()).to_network_bytes();
        bytes.is_ok_and(|b| b.len() <= SENT_BYTES)
    };
    if fits(&nbt) {
        return nbt;
    }
    let mut item = nbt;
    let count = item.remove(&"count".into());
    let mark = fingerprint(&Tag::Compound(item.clone())) as i64;
    WHOLES.with_borrow_mut(|w| w.keep(mark, &item));
    let mut tag = Tag::Compound(item);
    unwrite_books(&mut tag);
    let Tag::Compound(mut item) = tag else {
        unreachable!()
    };
    cut(&mut item, SENT_BYTES);
    let mut components = match item.remove(&COMPONENTS.into()) {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    };
    let mut custom = match components.remove(&CUSTOM_DATA.into()) {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    };
    custom.insert(WHOLE.into(), Tag::Long(mark));
    components.insert(CUSTOM_DATA.into(), Tag::Compound(custom));
    item.insert(COMPONENTS.into(), Tag::Compound(components));
    if let Some(count) = count {
        item.insert("count".into(), count);
    }
    item
}

/// Takes the pages out of every book in `tag`: no tooltip shows them.
fn unwrite_books(tag: &mut Tag) {
    match tag {
        Tag::Compound(c) => c.for_each_mut(|key, tag| {
            let book = matches!(
                key.to_string_lossy().as_ref(),
                "minecraft:written_book_content" | "minecraft:writable_book_content"
            );
            match tag {
                Tag::Compound(content) if book => {
                    if let Some(pages) = content.get_mut(&"pages".into()) {
                        *pages = Tag::List(Vec::new());
                    }
                }
                tag => unwrite_books(tag),
            }
        }),
        Tag::List(list) => list.iter_mut().for_each(unwrite_books),
        _ => {}
    }
}

/// A number for `tag`'s data, whatever the order of its compounds' entries: the client's copy of an
/// item may have another than the server's.
fn fingerprint(tag: &Tag) -> u64 {
    let mut hash = DefaultHasher::new();
    match tag {
        Tag::Compound(c) => {
            let entries = c.iter().map(|(key, tag)| {
                let mut hash = DefaultHasher::new();
                (key.to_string_lossy(), fingerprint(tag)).hash(&mut hash);
                hash.finish()
            });
            (0u8, entries.fold(0, u64::wrapping_add)).hash(&mut hash);
        }
        Tag::List(list) => {
            let entries: Vec<u64> = list.iter().map(fingerprint).collect();
            (1u8, entries).hash(&mut hash);
        }
        tag => (2u8, tag.to_network_bytes().ok()).hash(&mut hash),
    }
    hash.finish()
}

/// The item a client named by `nbt`: the whole one for what [`sent`] cut. None for one no longer
/// known, and once the items of a message take more than `left` bytes ([`WHOLE_BYTES`] at first).
pub(crate) fn whole(nbt: Compound, left: &mut usize) -> Option<Compound> {
    let Some(Tag::Compound(components)) = nbt.get(&COMPONENTS.into()) else {
        return Some(nbt);
    };
    let mark = match components.get(&CUSTOM_DATA.into()) {
        Some(Tag::Compound(custom)) => match custom.get(&WHOLE.into()) {
            Some(Tag::Long(mark)) => *mark,
            _ => return Some(nbt),
        },
        _ => return Some(nbt),
    };
    let mut item = WHOLES.with_borrow(|w| {
        let (_, bytes) = w.known.get(&mark)?;
        *left = left.checked_sub(bytes.len())?;
        kept(bytes)
    })?;
    if let Some(count) = nbt.get(&"count".into()) {
        item.insert("count".into(), count.clone());
    }
    Some(item)
}

/// [`sent`] for each item in `tag`.
pub(crate) fn send_items(tag: &mut Tag) {
    each_item(tag, &mut |item| {
        *item = sent(std::mem::take(item));
        Some(())
    });
}

/// `stack` as the server shows it in a menu slot the client reads it back from: [`sent`].
pub(crate) fn sent_stack(host: &dyn Host, stack: &ItemStack) -> ItemStack {
    let cut = stack.to_nbt(host).map(sent);
    cut.and_then(|nbt| ItemStack::from_nbt(host, &nbt))
        .unwrap_or_else(|| stack.clone())
}

/// Says that what `player` asked for wasn't done, for an item [`whole`] doesn't know.
pub(crate) fn tell_unknown(host: &mut dyn ServerHost, player: PlayerRef) {
    let line = Text::translate(crate::glue::lang::UNKNOWN_ITEM, Vec::new());
    let _ = player.tell(host, line);
}

/// [`whole`] for each item in `tag`.
pub(crate) fn whole_items(tag: &mut Tag, left: &mut usize) -> Option<()> {
    each_item(tag, &mut |item| {
        *item = whole(std::mem::take(item), left)?;
        Some(())
    })
}

/// What the tests of the places that save or send a name share.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    fn name_of(id: &str, components: Compound) -> String {
        from_nbt(&Compound::from([
            ("id".into(), Tag::String(id.into())),
            (COMPONENTS.into(), Tag::Compound(components)),
        ]))
    }

    /// 45 pages of 800 letters: the name is longer than any NBT string.
    pub(crate) fn pages() -> Tag {
        let page = |k| {
            Compound::from([(
                "raw".into(),
                Tag::String(format!("{k:0800}").as_str().into()),
            )])
        };
        let pages = (0..45).map(|k| Tag::Compound(page(k))).collect();
        Tag::Compound(Compound::from([("pages".into(), Tag::List(pages))]))
    }

    /// A written book too long for an NBT string.
    pub(crate) fn book() -> String {
        let name = name_of(
            "minecraft:written_book",
            Compound::from([("minecraft:written_book_content".into(), pages())]),
        );
        assert!(name.len() > 65_535);
        name
    }

    /// A shulker box of 27 such books: more than a packet's NBT may hold.
    pub(crate) fn shulker() -> String {
        let slot = |k| {
            Compound::from([
                ("slot".into(), Tag::Int(k)),
                ("item".into(), Tag::Compound(to_nbt(&book()))),
            ])
        };
        let slots = (0..27).map(|k| Tag::Compound(slot(k))).collect();
        let box_of = Compound::from([("minecraft:container".into(), Tag::List(slots))]);
        let name = name_of("minecraft:shulker_box", box_of);
        let bytes = Tag::Compound(to_nbt(&name)).to_network_bytes().unwrap();
        assert!(Tag::from_network_bytes(&bytes, None).is_err());
        name
    }

    /// An enchanted, dyed chestplate holding as much.
    pub(crate) fn chestplate() -> String {
        let levels = Compound::from([("minecraft:protection".into(), Tag::Int(4))]);
        name_of(
            "minecraft:leather_chestplate",
            Compound::from([
                ("minecraft:custom_data".into(), pages()),
                ("minecraft:dyed_color".into(), Tag::Int(0x33_66_99)),
                ("minecraft:enchantments".into(), Tag::Compound(levels)),
            ]),
        )
    }

    /// A potion whose name no NBT string holds.
    pub(crate) fn potion() -> String {
        let contents = Contents {
            potion: Some("minecraft:swiftness".into()),
            custom_name: Some("n".repeat(40_000)),
            ..Contents::default()
        };
        tank::potion_item("minecraft:potion", &contents.encode())
    }

    /// The key of another mod's fluid with `components`.
    pub(crate) fn goo(components: &[(&str, Tag)]) -> String {
        let data = components.iter().map(|(k, v)| ((*k).into(), v.clone()));
        let mut key = "addon:goo#".to_owned();
        push_hex(
            &mut key,
            &Tag::Compound(data.collect()).to_network_bytes().unwrap(),
        );
        key
    }

    /// Such keys: the longest a string holds and the first it doesn't, two of 200,000 bytes that
    /// differ in the last one, and one of text that isn't ASCII.
    pub(crate) fn goos() -> Vec<String> {
        let bytes = |n: usize, last: u8| {
            let mut data = vec![7; n];
            data[n - 1] = last;
            goo(&[("addon:data", Tag::ByteArray(data))])
        };
        let most = (usize::from(u16::MAX) - bytes(1, 0).len()) / 2 + 1;
        let keys = vec![
            bytes(most, 1),
            bytes(most + 1, 1),
            bytes(200_000, 1),
            bytes(200_000, 2),
            goo(&[(
                "addon:text",
                Tag::List(vec![
                    Tag::String(
                        "\u{e9}\u{1f30a}\0".repeat(6_000).as_str().into()
                    );
                    3
                ]),
            )]),
        ];
        assert_eq!([keys[0].len(), keys[1].len()], [65_534, 65_536]);
        keys
    }

    /// The stack `name` names.
    pub(crate) fn stack(host: &dyn Host, name: &str) -> ItemStack {
        ItemStack::from_nbt(host, &to_nbt(name)).unwrap()
    }

    /// What a client has of the items it was shown, which no table of its own can give it back.
    pub(crate) fn on_a_client<T>(run: impl FnOnce() -> T) -> T {
        let server = WHOLES.take();
        let out = run();
        assert!(WHOLES.take().known.is_empty(), "a client marked an item");
        WHOLES.set(server);
        out
    }

    /// How many long names were read into stacks.
    pub(crate) fn read() -> usize {
        READS.with_borrow(|r| r.known.len())
    }

    /// The server's table.
    pub(crate) struct Known(Wholes);

    /// Throws out the server's table.
    pub(crate) fn forget() -> Known {
        Known(WHOLES.take())
    }

    /// Puts it back.
    pub(crate) fn remember(known: Known) {
        WHOLES.set(known.0);
    }

    /// `c` as it comes back from a chunk or a packet; panics when it can't be written.
    pub(crate) fn written(c: &Compound) -> Compound {
        let bytes = Tag::Compound(c.clone())
            .to_network_bytes()
            .expect("it fits");
        kept(&bytes).expect("read back")
    }

    /// `shown` draws as `chestplate` does, within `most` bytes.
    pub(crate) fn assert_drawn_the_same(shown: &str, most: usize) {
        assert!(shown.len() <= most, "{}", shown.len());
        let nbt = to_nbt(shown);
        let Some(Tag::Compound(c)) = nbt.get(&COMPONENTS.into()) else {
            panic!("no components: {shown}");
        };
        assert_eq!(
            c.get(&"minecraft:dyed_color".into()),
            Some(&Tag::Int(0x33_66_99))
        );
        assert!(c.contains_key(&"minecraft:enchantments".into()));
        assert!(!c.contains_key(&"minecraft:custom_data".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{assert_drawn_the_same, book, chestplate, potion, shulker, written};
    use super::*;

    const POTION: &str = "minecraft:potion|minecraft:strong_healing";

    fn round_trip(name: &str) -> Option<String> {
        read(written(&Compound::from([("Item".into(), saved(name))])).get(&"Item".into()))
    }

    #[test]
    fn a_name_is_saved_whole_and_read_back_the_same() {
        for name in [
            book(),
            shulker(),
            chestplate(),
            POTION.into(),
            "minecraft:stone".into(),
        ] {
            assert_eq!(round_trip(&name), Some(name));
        }
        assert_eq!(
            saved("minecraft:stone"),
            Tag::String("minecraft:stone".into())
        );
        assert_eq!(round_trip(""), None);
    }

    /// The longest string is one 0.2.3 reads too; a longer name, or one that may not fit, isn't one.
    #[test]
    fn a_name_is_saved_as_a_string_as_long_as_it_fits() {
        let most = usize::from(u16::MAX);
        for (name, string) in [
            ("a".repeat(most), true),
            ("a".repeat(most + 1), false),
            ("\u{e9}".repeat(most / 4), true),
            ("\u{e9}".repeat(most / 4 + 1), false),
        ] {
            assert_eq!(matches!(saved(&name), Tag::String(_)), string);
            if string {
                written(&Compound::from([("Item".into(), saved(&name))]));
            }
        }
    }

    /// Two names the cache can't tell apart by its key each keep their own picture.
    #[test]
    fn names_of_one_cache_key_are_not_mixed_up() {
        let dyed = |pad: usize, colour| {
            let data = Compound::from([
                ("pages".into(), super::testing::pages()),
                ("pad".into(), Tag::String("a".repeat(pad).as_str().into())),
            ]);
            from_nbt(&Compound::from([
                ("id".into(), Tag::String("minecraft:leather_boots".into())),
                (
                    COMPONENTS.into(),
                    Tag::Compound(Compound::from([
                        ("minecraft:custom_data".into(), Tag::Compound(data)),
                        ("minecraft:dyed_color".into(), Tag::Int(colour)),
                    ])),
                ),
            ]))
        };
        let (red, blue) = (0..2000)
            .step_by(40)
            .map(|pad| (dyed(pad, 0xFF_00_00), dyed(pad, 0x00_00_FF)))
            .find(|(a, b)| cut_key(a, SHOWN_MAX) == cut_key(b, SHOWN_MAX))
            .expect("one key");
        let first = shown(&red, SHOWN_MAX).into_owned();
        assert_ne!(shown(&blue, SHOWN_MAX), first);
        assert_eq!(shown(&red, SHOWN_MAX), first);
        CUTS.with_borrow(|c| assert_eq!(c.bytes, red.len()));
    }

    /// Worlds saved before names were compounds hold them as strings.
    #[test]
    fn a_name_saved_as_a_string_is_read() {
        let long = book();
        for name in [&long, POTION, "minecraft:stone"] {
            assert_eq!(read(Some(&Tag::String(name.into()))).as_deref(), Some(name));
        }
        assert_eq!(read(Some(&Tag::Int(3))), None);
        assert_eq!(read(None), None);
    }

    #[test]
    fn a_list_of_plain_and_named_items_keeps_its_order() {
        let names = [
            "minecraft:stone".to_owned(),
            book(),
            POTION.into(),
            "minecraft:air".into(),
        ];
        let list = Tag::List(names.iter().map(|n| saved(n)).collect());
        let back = written(&Compound::from([("ids".into(), list)]));
        let Some(Tag::List(l)) = back.get(&"ids".into()) else {
            panic!("a list");
        };
        let read: Vec<_> = l.iter().filter_map(|t| read(Some(t))).collect();
        assert_eq!(read, names);
    }

    #[test]
    fn a_name_that_fits_is_shown_unchanged() {
        assert!(matches!(shown(POTION, SHOWN_MAX), Cow::Borrowed(POTION)));
        let named = from_nbt(&to_nbt(&shown(&chestplate(), SHOWN_MAX)));
        assert_eq!(shown(&named, SHOWN_MAX), named);
    }

    #[test]
    fn a_long_name_is_shown_with_what_its_picture_needs() {
        for most in [SHOWN_MAX, create_engine::arm::SHOWN_NAME_MAX] {
            assert_drawn_the_same(&shown(&chestplate(), most), most);
            assert_eq!(shown(&book(), most), "minecraft:written_book");
        }
        assert_eq!(shown(&chestplate(), 40), "minecraft:leather_chestplate");
    }

    #[test]
    fn a_long_potion_keeps_its_colour() {
        let contents = Contents {
            custom_color: Some(0x12_34_56),
            custom_name: Some("n".repeat(40_000)),
            ..Contents::default()
        };
        let name = tank::potion_item("minecraft:potion", &contents.encode());
        assert_eq!(round_trip(&name), Some(name.clone()));
        let short = shown(&name, SHOWN_MAX);
        assert!(short.len() <= SHOWN_MAX);
        let (_, c) = tank::split_potion_item(&short).unwrap();
        assert_eq!(Contents::decode(c).unwrap().color(), contents.color());
    }

    #[test]
    fn a_belt_shows_every_item_it_holds() {
        use create_engine::belt::{Contents, Ending, Inventory, Item, decode, encode};
        let names = [book(), chestplate(), "minecraft:stone".into()];
        let items = (0..40)
            .map(|k| Item::new(&names[k % 3], 1, 0, false))
            .collect();
        let shown = shown_belt(Inventory::from_saved(items, true));
        let sent = encode(&[Contents {
            controller: [0, 8, 0],
            segment: create_engine::belt::Segment {
                facing: create_engine::kinetics::Dir::East,
                slope: create_engine::belt::Slope::Horizontal,
                part: create_engine::belt::Part::Start,
            },
            length: 20,
            ending: Ending::Eject,
            items: shown,
        }]);
        let got = decode(&sent[0]);
        assert_eq!(got[0].items.items.len(), 40);
        assert_eq!(got[0].items.items[0].item, "minecraft:written_book");
        assert_drawn_the_same(&got[0].items.items[1].item, SHOWN_MAX);
    }

    #[test]
    fn items_in_a_moving_blocks_data_are_cut_where_they_are() {
        let mut tag = Tag::Compound(Compound::from([
            (
                "Items".into(),
                Tag::List(vec![saved(&chestplate()), saved(&book())]),
            ),
            ("Name".into(), Tag::String("kept".into())),
        ]));
        cut_items(&mut tag);
        let Tag::Compound(c) = tag else {
            panic!("a compound");
        };
        assert_eq!(c.get(&"Name".into()), Some(&Tag::String("kept".into())));
        let Some(Tag::List(l)) = c.get(&"Items".into()) else {
            panic!("a list");
        };
        assert_drawn_the_same(&read(l.first()).unwrap(), SHOWN_MAX);
        assert_eq!(read(l.get(1)).as_deref(), Some("minecraft:written_book"));
    }

    /// A big item in a message: small enough for it, and the whole one once it is named back.
    #[test]
    fn a_big_item_a_client_names_is_the_whole_one() {
        let mut item = to_nbt(&shulker());
        item.insert("count".into(), Tag::Int(3));
        let cut = sent(item.clone());
        let bytes = Tag::Compound(cut.clone()).to_network_bytes().unwrap();
        assert!(bytes.len() < usize::from(u16::MAX), "{}", bytes.len());
        assert_eq!(cut.get(&"count".into()), Some(&Tag::Int(3)));
        let back = || kept(&bytes).unwrap();
        let mut left = WHOLE_BYTES;
        assert_eq!(whole(back(), &mut left), Some(item.clone()));
        // A message names only so much, and nothing the server never showed.
        assert_eq!(whole(back(), &mut 100), None);
        WHOLES.take();
        assert_eq!(whole(back(), &mut left), None);
        // Once more, in a list, as a schedule holds it.
        let mut tag = Tag::List(vec![Tag::Compound(item), saved(&book()), Tag::Int(1)]);
        let before = tag.clone();
        send_items(&mut tag);
        assert_ne!(tag, before);
        whole_items(&mut tag, &mut left).unwrap();
        assert_eq!(tag, before);
    }

    /// A full table throws out what was sent the longest ago.
    #[test]
    fn the_oldest_whole_items_make_room() {
        let item = |k: i32| {
            let data = Tag::ByteArray(vec![k as u8; 15 << 20]);
            let custom = Compound::from([("data".into(), data)]);
            Compound::from([
                ("id".into(), Tag::String("minecraft:stone".into())),
                (
                    COMPONENTS.into(),
                    Tag::Compound(Compound::from([(
                        CUSTOM_DATA.into(),
                        Tag::Compound(custom),
                    )])),
                ),
            ])
        };
        let shown: Vec<_> = (0..4).map(|k| sent(item(k))).collect();
        let known = |of: &[Compound]| -> Vec<bool> {
            let whole = |nbt: &Compound| whole(nbt.clone(), &mut { WHOLE_BYTES }).is_some();
            of.iter().map(whole).collect()
        };
        assert_eq!(known(&shown), [true; 4]);
        // The first is sent again, so the second is the oldest.
        sent(item(0));
        let fifth = sent(item(4));
        assert_eq!(known(&shown), [true, false, true, true]);
        assert_eq!(known(&[fifth]), [true]);
        WHOLES.with_borrow(|w| {
            assert_eq!(
                w.bytes,
                w.known.values().map(|(_, b)| b.len()).sum::<usize>()
            );
            assert!(w.bytes <= WHOLE_BYTES);
        });
    }

    /// Another mod's fluid keeps its data as far as a string holds it.
    #[test]
    fn another_mods_fluid_is_sent_with_its_data() {
        use create_engine::tank::Fluid;
        let key = |letters: usize| {
            let data = Compound::from([(
                "minecraft:custom_name".into(),
                Tag::String("n".repeat(letters).as_str().into()),
            )]);
            let mut key = "addon:goo#".to_owned();
            push_hex(&mut key, &Tag::Compound(data).to_network_bytes().unwrap());
            key
        };
        for letters in [100, 5_000, 20_000] {
            assert_eq!(shown_fluid(&key(letters)), key(letters));
        }
        assert_eq!(shown_fluid(&key(40_000)), "addon:goo");
        assert_eq!(shown_fluid("addon:goo"), "addon:goo");
        let short = shown_fluid(&potion()).into_owned();
        assert!(short.len() <= SHOWN_MAX);
        assert!(matches!(Fluid::of_key(&short), Some(Fluid::Potion(_))));
    }

    /// Spouts on a moving structure, each with a fluid that fits a string: the game reads 2 MiB of
    /// one block's data, and counts two bytes or more for each character.
    #[test]
    fn the_fluids_of_a_moving_structure_fit_one_blocks_data() {
        use super::testing::goo;
        let colour = ("addon:colour", Tag::Int(7));
        let big = goo(&[
            ("addon:data", Tag::ByteArray(vec![7; 31_000])),
            colour.clone(),
        ]);
        let spouts = |n: i32| -> HashMap<[i32; 3], Compound> {
            let tank = |key: &str| Compound::from([("FluidName".into(), saved_fluid(key))]);
            let spout = |key| Compound::from([("SpoutTank".into(), Tag::Compound(tank(key)))]);
            (0..n)
                .map(|x| ([x, 0, 0], spout(&big)))
                .chain([([-1, 0, 0], spout("minecraft:water"))])
                .collect()
        };
        let keys = |blocks: &mut HashMap<[i32; 3], Compound>| {
            let mut keys = Vec::new();
            for data in blocks.values_mut() {
                each_fluid(data, &mut |key| {
                    keys.push(key.to_owned());
                    None
                });
            }
            keys.sort();
            keys
        };
        let mut few = spouts(3);
        cut_fluids(&mut few);
        assert_eq!(few, spouts(3));
        for n in [16, 8_000] {
            let mut many = spouts(n);
            cut_fluids(&mut many);
            let keys = keys(&mut many);
            assert_eq!(keys.len(), n as usize + 1);
            assert_eq!(keys[n as usize], "minecraft:water");
            assert!(keys.iter().map(String::len).sum::<usize>() <= FLUIDS_SHOWN);
            assert_eq!(keys[0] == goo(std::slice::from_ref(&colour)), n == 16);
        }
        for name in [crate::glue::fluids::TANK_FLUIDS, "SpoutTank_fluids"] {
            let list = Tag::List(vec![Tag::String(big.as_str().into()); 9]);
            let shown = Tag::Compound(Compound::from([(name.into(), list)]));
            let mut blocks = HashMap::from([([0; 3], Compound::from([("Carried".into(), shown)]))]);
            cut_fluids(&mut blocks);
            assert_eq!(
                keys(&mut blocks),
                vec![goo(std::slice::from_ref(&colour)); 9],
                "{name}"
            );
        }
    }

    /// Cut for clients as an item is: what is small, and may be its colour, stays.
    #[test]
    fn another_mods_big_fluid_is_sent_without_its_biggest_data() {
        use super::testing::{goo, goos};
        let colour = ("addon:colour", Tag::Int(7));
        let data = ("addon:data", Tag::ByteArray(vec![7; 200_000]));
        assert_eq!(shown_fluid(&goo(&[data, colour.clone()])), goo(&[colour]));
        for key in &goos()[1..] {
            assert_eq!(shown_fluid(key), "addon:goo");
        }
    }

    /// These two names share a hash, so a compound gives them in the order they came.
    #[test]
    fn a_fluids_key_is_the_same_in_whatever_order_its_data_came() {
        let data = |names: [&str; 2]| -> Compound {
            names.map(|n| (n.into(), Tag::Int(1))).into_iter().collect()
        };
        let (one, other) = (data(["Aa", "BB"]), data(["BB", "Aa"]));
        let first = |c: &Compound| c.iter().next().unwrap().0.to_string_lossy();
        assert_ne!(first(&one), first(&other));
        assert_eq!(fluid_key("addon:goo", &one), fluid_key("addon:goo", &other));
        let nested = |c: &Compound| Compound::from([("in".into(), Tag::Compound(c.clone()))]);
        let listed = |c: &Compound| {
            let list = Tag::List(vec![Tag::Compound(c.clone())]);
            Compound::from([("in".into(), list)])
        };
        for (one, other) in [
            (nested(&one), nested(&other)),
            (listed(&one), listed(&other)),
        ] {
            let bytes = |c: &Compound| Tag::Compound(c.clone()).to_network_bytes().unwrap();
            assert_ne!(bytes(&one), bytes(&other));
            assert_eq!(fluid_key("addon:goo", &one), fluid_key("addon:goo", &other));
        }
    }

    /// As older versions saved it: whole in a string, and without its id.
    #[test]
    fn a_fluid_saved_by_an_older_version_is_read() {
        for key in [
            super::testing::goos().swap_remove(0),
            potion(),
            POTION.into(),
            "minecraft:water".into(),
            "addon:goo".into(),
        ] {
            assert_eq!(read_fluid(Some(&saved(&key))), Some(key.clone()));
            assert_eq!(saved_fluid(&key), saved(&key));
        }
        let key = super::testing::goos().swap_remove(1);
        assert_eq!(read_fluid(Some(&saved(&key))), None);
    }

    /// 0.2.5 takes the new form for an item's, and saves what it made of it: the fluid is whole
    /// again when a newer version reads that.
    #[test]
    fn a_big_fluid_is_whole_again_after_a_version_that_misread_it() {
        for key in &super::testing::goos()[1..] {
            let misread = read(Some(&saved_fluid(key))).unwrap();
            assert_ne!(misread, *key);
            assert_eq!(read_fluid(Some(&saved(&misread))), Some(key.clone()));
        }
    }

    #[test]
    fn an_item_that_fits_is_sent_as_it_is() {
        let item = to_nbt("minecraft:stone");
        assert_eq!(sent(item.clone()), item);
        assert_eq!(whole(item.clone(), &mut 0), Some(item));
    }

    /// A big book keeps its title, and two that differ only in what isn't shown stay two.
    #[test]
    fn a_big_book_is_sent_with_its_title() {
        let mark = |nbt: &Compound| fingerprint(&Tag::Compound(nbt.clone()));
        let book = |last: &str| {
            let page = Tag::String("a line of a long story ".repeat(34).as_str().into());
            let mut pages = vec![page; 60];
            pages.push(Tag::String(last.into()));
            let content = Compound::from([
                ("title".into(), Tag::String("Story".into())),
                ("pages".into(), Tag::List(pages)),
            ]);
            let content = (
                "minecraft:written_book_content".into(),
                Tag::Compound(content),
            );
            Compound::from([
                ("id".into(), Tag::String("minecraft:written_book".into())),
                (COMPONENTS.into(), Tag::Compound(Compound::from([content]))),
            ])
        };
        let (a, b) = (sent(book("a")), sent(book("b")));
        assert_ne!(a, b);
        let Some(Tag::Compound(c)) = a.get(&COMPONENTS.into()) else {
            panic!("{a:?}");
        };
        let Some(Tag::Compound(content)) = c.get(&"minecraft:written_book_content".into()) else {
            panic!("{a:?}");
        };
        assert_eq!(
            content.get(&"title".into()),
            Some(&Tag::String("Story".into()))
        );
        // The same data put together in another order is the same item.
        let turned = Compound::from([
            ("b".into(), Tag::Int(2)),
            ("a".into(), Tag::Compound(book("a"))),
        ]);
        let other = Compound::from([
            ("a".into(), Tag::Compound(book("a"))),
            ("b".into(), Tag::Int(2)),
        ]);
        assert_eq!(mark(&turned), mark(&other));
    }

    /// A fluid's key, a potion's whole contents, is saved as a bottle of it is.
    #[test]
    fn a_long_potion_is_saved_whole() {
        let name = potion();
        assert_eq!(round_trip(&name), Some(name));
    }

    /// Effects of more than a packet's quota are still a potion's.
    #[test]
    fn a_potion_keeps_all_its_effects() {
        let effect = |k| Tag::Compound(Compound::from([("duration".into(), Tag::Int(k))]));
        let effects = Tag::List((0..60_000).map(effect).collect())
            .to_network_bytes()
            .unwrap();
        assert!(Tag::from_network_bytes(&effects, None).is_err());
        let contents = Contents {
            custom_effects: effects,
            ..Contents::default()
        };
        assert_eq!(contents_of_tag(&contents_tag(&contents).unwrap()), contents);
    }
}
