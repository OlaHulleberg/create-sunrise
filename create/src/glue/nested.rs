//! Boxes in boxes: the game reads back 512 lists and compounds in one another and, of what a mod
//! attaches to an entity or a chunk, far fewer (six shulker boxes in a cart's chest are too many),
//! leaving out all of it without a word. What lies deeper than its place allows is kept as bytes,
//! which nest in nothing.

use crate::platform::{Compound, Tag};
use std::borrow::Cow;

/// The key a compound kept as bytes has alone.
const BYTES: &str = "create:nested";
/// How many lists and compounds in one another an attachment is trusted to come back with.
pub(super) const ATTACHED: usize = 16;
/// The same of what an item has, as it goes in chests, boxes and carts.
const IN_ITEM: usize = 64;
/// `NbtAccounter.MAX_STACK_DEPTH`.
pub(super) const READ: usize = 512;
/// What is left of them for a block entity's data in its chunk, which has it in a list.
const IN_CHUNK: usize = READ - 2;
/// The compounds that are this deep are the ones kept as bytes.
const CUT: usize = 12;
/// The lists that are this deep lose what can't be read back.
const LAST: usize = READ - 32;

fn fits(tag: &Tag, most: usize) -> bool {
    match tag {
        Tag::List(l) => most > 0 && l.iter().all(|t| fits(t, most - 1)),
        Tag::Compound(c) => most > 0 && c.values().all(|t| fits(t, most - 1)),
        _ => true,
    }
}

/// `data` of `what` as it is kept where `most` lists and compounds in one another are read back.
pub(super) fn packed(data: Compound, most: usize, what: &str) -> Compound {
    match packed_tag(Tag::Compound(data), most, what) {
        Tag::Compound(data) => data,
        _ => Compound::new(),
    }
}

/// The data of the block entity at `pos` as its chunk is to have it: one nested too deep would take
/// the whole chunk with it.
pub(super) fn pack_block(data: &mut Compound, pos: [i32; 3]) {
    let whole = Tag::Compound(std::mem::take(data));
    let whole = match fits(&whole, IN_CHUNK) {
        true => whole,
        false => packed_tag(whole, IN_CHUNK, &format!("the block at {pos:?}")),
    };
    if let Tag::Compound(whole) = whole {
        *data = whole;
    }
}

/// [`unpacked`], but `data` itself where nothing in it was packed.
pub(super) fn read(data: &Compound) -> Cow<'_, Compound> {
    match data.values().any(holds_bytes) {
        true => Cow::Owned(unpacked(data)),
        false => Cow::Borrowed(data),
    }
}

fn holds_bytes(tag: &Tag) -> bool {
    match tag {
        Tag::List(l) => l.iter().any(holds_bytes),
        Tag::Compound(c) => c.contains_key(&BYTES.into()) || c.values().any(holds_bytes),
        _ => false,
    }
}

/// [`packed`] of any tag.
pub(super) fn packed_tag(mut tag: Tag, most: usize, what: &str) -> Tag {
    if fits(&tag, most) {
        return tag;
    }
    let mut lost = 0;
    cut(&mut tag, 1, &mut lost);
    if !fits(&tag, most) {
        shed(&mut tag, 1, most, &mut lost);
    }
    if lost > 0 {
        log::error!(
            "create: {what} holds boxes in boxes deeper than the game can read: the {lost} innermost are not saved"
        );
    }
    tag
}

/// `f` of the lists and compounds right in `tag`.
fn each(tag: &mut Tag, mut f: impl FnMut(&mut Tag)) {
    match tag {
        Tag::List(l) => l.iter_mut().for_each(f),
        Tag::Compound(c) => c.for_each_mut(|_, t| f(t)),
        _ => (),
    }
}

fn cut(tag: &mut Tag, level: usize, lost: &mut usize) {
    if level >= CUT && matches!(tag, Tag::Compound(_)) {
        if fits(tag, 2) {
            return;
        }
        if !fits(tag, READ) {
            shed(tag, 1, READ, lost);
        }
        if let Ok(raw) = tag.to_network_bytes() {
            *tag = Tag::Compound(Compound::from([(BYTES.into(), Tag::ByteArray(raw))]));
            return;
        }
    }
    each(tag, |t| cut(t, level + 1, lost));
}

/// Takes out of `tag`, which is `level` deep, what is nested deeper than `most`: entries of the
/// innermost lists, as a box without one of its slots is still a box.
fn shed(tag: &mut Tag, level: usize, most: usize, lost: &mut usize) {
    let left = most.saturating_sub(level);
    let mut keep = |t: &Tag| {
        let keep = fits(t, left);
        *lost += usize::from(!keep);
        keep
    };
    match tag {
        Tag::List(l) if level >= LAST.min(most) => l.retain(&mut keep),
        Tag::Compound(c) if level + 1 >= most => c.retain(|_, t| keep(t)),
        _ => (),
    }
    each(tag, |t| {
        if !fits(t, left) {
            shed(t, level + 1, most, lost);
        }
    });
}

/// `data` as an item has it: as bytes when it is so deep that the item couldn't lie in a few more
/// things.
pub(super) fn in_item(data: Compound, what: &str) -> Tag {
    let data = Tag::Compound(data);
    if fits(&data, IN_ITEM) {
        return data;
    }
    let data = packed_tag(data, READ, what);
    match data.to_network_bytes() {
        Ok(raw) => Tag::ByteArray(raw),
        Err(_) => data,
    }
}

/// What [`in_item`] made.
pub(super) fn out_of_item(data: &Tag) -> Option<Compound> {
    match data {
        Tag::Compound(data) => Some(data.clone()),
        Tag::ByteArray(raw) => match Tag::from_network_bytes(raw, Some(u64::MAX)).ok()?.0 {
            Tag::Compound(data) => Some(unpacked(&data)),
            _ => None,
        },
        _ => None,
    }
}

/// The longs kept under `key` in compounds that are bytes, in one another too.
pub(super) fn longs<'a>(raw: &'a [u8], key: &str) -> impl Iterator<Item = i64> + 'a {
    let name = [&[4], &(key.len() as u16).to_be_bytes()[..], key.as_bytes()].concat();
    (0..raw.len()).filter_map(move |at| {
        let value = raw[at..].strip_prefix(&name[..])?.first_chunk()?;
        Some(i64::from_be_bytes(*value))
    })
}

/// What was [`packed`].
pub(super) fn unpacked(data: &Compound) -> Compound {
    let mut tag = Tag::Compound(data.clone());
    unpack(&mut tag);
    match tag {
        Tag::Compound(data) => data,
        _ => data.clone(),
    }
}

/// [`unpacked`], in place.
pub(super) fn unpack(tag: &mut Tag) {
    if let Tag::Compound(c) = tag
        && c.len() == 1
        && let Some(Tag::ByteArray(raw)) = c.get(&BYTES.into())
    {
        match Tag::from_network_bytes(raw, Some(u64::MAX)) {
            Ok((whole @ Tag::Compound(_), _)) => *tag = whole,
            // Not ours: an item can hold anything under the key.
            Ok(_) => (),
            Err(e) => log::error!("create: boxes in boxes can't be read: {e}"),
        }
        return;
    }
    each(tag, unpack);
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Shulker boxes in one another as an item is saved, `n` of them, a diamond in the last.
    pub(in crate::glue) fn boxes(n: usize) -> Compound {
        let item = |id: &str| {
            Compound::from([
                ("id".into(), Tag::String(id.into())),
                ("count".into(), Tag::Int(1)),
            ])
        };
        (0..n).fold(item("minecraft:diamond"), |inner, _| {
            let slot = Compound::from([
                ("slot".into(), Tag::Int(0)),
                ("item".into(), Tag::Compound(inner)),
            ]);
            let held = Tag::List(vec![Tag::Compound(slot)]);
            let mut b = item("minecraft:shulker_box");
            let parts = Compound::from([("minecraft:container".into(), held)]);
            b.insert("components".into(), Tag::Compound(parts));
            b
        })
    }

    /// How many boxes are in one another in `item`, and whether the diamond is there.
    pub(in crate::glue) fn count(item: &Compound) -> (usize, bool) {
        let mut n = 0;
        let mut at = item;
        loop {
            let Some(Tag::Compound(parts)) = at.get(&"components".into()) else {
                let diamond = Tag::String("minecraft:diamond".into());
                return (n, at.get(&"id".into()) == Some(&diamond));
            };
            n += 1;
            let Some(Tag::List(held)) = parts.get(&"minecraft:container".into()) else {
                return (n, false);
            };
            let Some(Tag::Compound(slot)) = held.first() else {
                return (n, false);
            };
            let Some(Tag::Compound(inner)) = slot.get(&"item".into()) else {
                panic!("a slot without its item");
            };
            at = inner;
        }
    }

    /// 26 came back in game, 29 did not.
    pub(in crate::glue) fn is_shallow(data: &Compound) -> bool {
        fits(&Tag::Compound(data.clone()), 26)
    }

    fn holding(n: usize) -> Compound {
        let list = Tag::List(vec![Tag::Compound(boxes(n))]);
        Compound::from([("Items".into(), list), ("other".into(), Tag::Int(3))])
    }

    fn held(data: &Compound) -> (usize, bool) {
        let Some(Tag::List(items)) = data.get(&"Items".into()) else {
            panic!()
        };
        let Some(Tag::Compound(item)) = items.first() else {
            panic!()
        };
        count(item)
    }

    #[test]
    fn boxes_in_boxes_are_kept_where_little_nesting_is() {
        for n in [0, 1, 3, 5, 6, 10, 20, 60, 124, 126] {
            let kept = packed(holding(n), ATTACHED, "a test");
            assert!(is_shallow(&kept), "{n}");
            assert!(unpacked(&kept) == holding(n), "{n}");
        }
        // What isn't deep stays as it was.
        assert!(packed(holding(3), ATTACHED, "a test") == holding(3));
    }

    #[test]
    fn a_block_is_packed_only_where_its_chunk_could_not_be_read() {
        for (n, packs) in [(3, false), (120, false), (126, false), (127, true)] {
            let mut data = holding(n);
            pack_block(&mut data, [0; 3]);
            assert_eq!(data != holding(n), packs, "{n}");
            assert!(fits(&Tag::Compound(data.clone()), IN_CHUNK), "{n}");
            assert!(*read(&data) == holding(n), "{n}");
        }
    }

    /// Only the boxes that can't be read back go, and the one around them is whole.
    #[test]
    fn past_what_the_game_reads_only_the_innermost_are_lost() {
        for n in [131, 140, 300] {
            let kept = packed(holding(n), ATTACHED, "a test");
            assert!(fits(&Tag::Compound(kept.clone()), ATTACHED), "{n}");
            let back = unpacked(&kept);
            let (left, diamond) = held(&back);
            assert!((120..131).contains(&left) && !diamond, "{n}: {left}");
            assert!(back.get(&"other".into()) == Some(&Tag::Int(3)));
        }
    }

    #[test]
    fn an_item_holds_any_of_it_and_little_of_it_as_it_is() {
        for n in [0, 5, 10, 20, 60, 126] {
            let item = in_item(holding(n), "a test");
            assert!(fits(&item, IN_ITEM), "{n}");
            assert_eq!(matches!(item, Tag::Compound(_)), n <= 10, "{n}");
            assert!(out_of_item(&item) == Some(holding(n)), "{n}");
        }
        // The crash log finds which structure it is, wherever the item is.
        let mut data = holding(60);
        data.insert("Change".into(), Tag::Long(77));
        let item = in_item(data, "a test");
        let raw = item.to_network_bytes().unwrap();
        for raw in [raw, Tag::List(vec![item]).to_network_bytes().unwrap()] {
            assert_eq!(longs(&raw, "Change").collect::<Vec<_>>(), [77]);
        }
        // A cart takes an item like that in and gives it out as it was.
        let item = Compound::from([("s".into(), in_item(holding(60), "a test"))]);
        assert!(unpacked(&packed(item.clone(), ATTACHED, "a test")) == item);
    }

    /// A creative player's item can have any bytes under the key.
    #[test]
    fn bytes_that_are_no_compound_stay_as_they_are() {
        let whole = Tag::Compound(holding(6)).to_network_bytes().unwrap();
        let deep = [[9, 0, 0, 0, 1].repeat(100_000), vec![0]].concat();
        let long = vec![10, 9, 0, 1, b'a', 3, 127, 255, 255, 255];
        let list = vec![9, 0, 127, 255, 255, 255];
        let array = vec![10, 7, 0, 1, b'a', 127, 255, 255, 255, 0];
        let hostile = [
            vec![],
            vec![0],
            vec![3, 0, 0, 0, 1],
            deep,
            long,
            list,
            array,
        ];
        for raw in hostile
            .into_iter()
            .chain((0..whole.len()).map(|n| whole[..n].to_vec()))
        {
            let item = Compound::from([(BYTES.into(), Tag::ByteArray(raw.clone()))]);
            let data = Compound::from([("item".into(), Tag::Compound(item))]);
            assert!(unpacked(&data) == data, "{} bytes", raw.len());
            assert!(out_of_item(&Tag::ByteArray(raw)).is_none());
        }
    }

    #[test]
    fn lists_alone_are_cut_where_they_can_be_read() {
        let deep = |n| (0..n).fold(Tag::Int(7), |t, _| Tag::List(vec![t]));
        assert!(packed_tag(deep(512), READ, "a test") == deep(512));
        assert!(fits(&packed_tag(deep(600), READ, "a test"), READ));
    }
}
