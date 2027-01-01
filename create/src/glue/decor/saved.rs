//! What decorative blocks keep in their block entities: brackets, placards' items, clipboards,
//! creative crates' supplies and hatches' filters. An older version kept them with the column
//! as `create_decor` (brackets as seven ints each: x, y, z, wooden, facing, axis_along_first,
//! type; the rest as `Pos` and `Item` compounds), read once by [`load`].
//!
//! A bracket of another mod's (`create::api::blocks::register_bracket`) is saved with its block
//! id under `Block`; Create's are told apart by `Wooden`, as before.

use super::super::entity_data::Entities;
use super::super::server::ServerLevel;
use super::{DECOR, KEY, with};
use crate::glue::items::filters::{filter_from_nbt, filter_to_nbt};
use crate::platform::{Compound, ItemStack, Tag};
use create_engine::Block;
use create_engine::decor::{Bracket, BracketBlock, BracketKind};
use create_engine::filter::Filter;
use create_engine::kinetics::Dir;

pub(crate) const BRACKET: &str = "BracketState";
/// Another mod's bracket's block id, in a saved or carried bracket.
pub(super) const BLOCK: &str = "Block";
pub(super) const PLACARD: &str = "PlacardItem";
pub(crate) const CLIPBOARD: &str = "ClipboardItem";
pub(super) const SUPPLY: &str = "Supply";
pub(super) const HATCH: &str = "HatchFilter";

pub(super) fn saved_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::Placard => &[PLACARD],
        Block::Clipboard => &[CLIPBOARD],
        Block::CreativeCrate => &[SUPPLY],
        Block::ItemHatch => &[HATCH],
        _ => &[BRACKET],
    }
}

/// A bracket's kind as saved and carried.
pub(super) fn bracket_kind(kind: BracketKind) -> i32 {
    match kind {
        BracketKind::Pipe => 0,
        BracketKind::Cog => 1,
        BracketKind::Shaft => 2,
    }
}

/// The bracket every path reads (the save loader, the carry path and the older column), from
/// its saved `facing` (a direction's index, 0 to 5) and `kind` (0 to 2), as [`bracket_kind`]
/// wrote it. A carried one is turned with its structure afterwards.
pub(super) fn bracket_of(
    block: BracketBlock,
    facing: i32,
    along_first: bool,
    kind: i32,
) -> Bracket {
    Bracket {
        block,
        facing: Dir::ALL[facing.clamp(0, 5) as usize],
        along_first,
        kind: [BracketKind::Pipe, BracketKind::Cog, BracketKind::Shaft][kind.clamp(0, 2) as usize],
    }
}

/// The block of a saved or carried bracket: another mod's by its id under [`BLOCK`], else
/// Create's wooden or metal one. None for an id too many (past `u16`'s count).
pub(super) fn saved_block(wooden: bool, id: Option<&Tag>) -> Option<BracketBlock> {
    match id {
        Some(Tag::String(id)) => super::brackets::bracket_block(&id.to_string_lossy()),
        _ if wooden => Some(BracketBlock::Wooden),
        _ => Some(BracketBlock::Metal),
    }
}

fn bracket_tag(b: Bracket) -> Compound {
    let wooden = b.block == BracketBlock::Wooden;
    let mut c = Compound::from([
        ("Wooden".into(), Tag::Byte(i8::from(wooden))),
        ("Facing".into(), Tag::Int(b.facing.index())),
        ("AlongFirst".into(), Tag::Byte(i8::from(b.along_first))),
        ("Kind".into(), Tag::Int(bracket_kind(b.kind))),
    ]);
    if let BracketBlock::Other(_) = b.block
        && let Some(id) = super::brackets::bracket_id(b.block)
    {
        c.insert(BLOCK.into(), Tag::String(id.as_str().into()));
    }
    c
}

/// What [`bracket_tag`] wrote.
pub(super) fn bracket_in(c: &Compound) -> Option<Bracket> {
    let int = |k: &str| match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    let flag = |k: &str| matches!(c.get(&k.into()), Some(Tag::Byte(b)) if *b != 0);
    let block = saved_block(flag("Wooden"), c.get(&BLOCK.into()))?;
    let along_first = flag("AlongFirst");
    Some(bracket_of(block, int("Facing"), along_first, int("Kind")))
}

/// `BracketedBlockEntityBehaviour.write`, `PlacardBlockEntity.write`,
/// `ClipboardBlockEntity.write`, `CreativeCrateBlockEntity`'s filter and the hatch's
/// `FilteringBehaviour.write` of column `chunk`.
pub(super) fn save(lv: &ServerLevel<'_>, chunk: [i32; 2], out: &mut Entities) {
    let host = &*lv.host;
    let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    DECOR.with_borrow(|all| {
        let Some(d) = all.get(&lv.dim) else {
            return;
        };
        for (p, b) in d.brackets.iter().filter(|(p, _)| inside(p)) {
            out.entry(*p)
                .or_default()
                .insert(BRACKET.into(), Tag::Compound(bracket_tag(*b)));
        }
        for (key, stacks) in [(PLACARD, &d.placards), (CLIPBOARD, &d.clipboards)] {
            for (p, stack) in stacks.iter().filter(|(p, _)| inside(p)) {
                if let Some(item) = stack.to_nbt(host) {
                    out.entry(*p)
                        .or_default()
                        .insert(key.into(), Tag::Compound(item));
                }
            }
        }
        for (key, filters) in [(SUPPLY, &d.supplies), (HATCH, &d.hatch_filters)] {
            for (p, f) in filters.iter().filter(|(p, _)| inside(p)) {
                if let Some(item) = filter_to_nbt(host, f) {
                    out.entry(*p).or_default().insert(key.into(), item);
                }
            }
        }
    });
}

/// The `read`s of the fields [`save`] writes.
pub(super) fn load_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
    let stack = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Compound(item)) => ItemStack::from_nbt(&*lv.host, item),
        _ => None,
    };
    let (placard, clipboard) = (stack(PLACARD), stack(CLIPBOARD));
    let filter = |k: &str| filter_from_nbt(&*lv.host, tag.get(&k.into())?);
    let (supply, hatch) = (filter(SUPPLY), filter(HATCH));
    with(lv.dim, |d| match block {
        Block::Placard => {
            match placard {
                Some(s) => d.placards.insert(pos, s),
                None => d.placards.remove(&pos),
            };
            d.shown.push(pos);
        }
        Block::Clipboard => {
            match clipboard {
                Some(s) => d.clipboards.insert(pos, s),
                None => d.clipboards.remove(&pos),
            };
        }
        Block::CreativeCrate => {
            match supply {
                Some(f) => d.supplies.insert(pos, f),
                None => d.supplies.remove(&pos),
            };
        }
        Block::ItemHatch => {
            match hatch {
                Some(f) => d.hatch_filters.insert(pos, f),
                None => d.hatch_filters.remove(&pos),
            };
            d.shown.push(pos);
        }
        _ => {
            let Some(Tag::Compound(c)) = tag.get(&BRACKET.into()) else {
                if d.brackets.remove(&pos).is_some() {
                    d.shown.push(pos);
                }
                return;
            };
            let Some(bracket) = bracket_in(c) else {
                return;
            };
            d.brackets.insert(pos, bracket);
            d.shown.push(pos);
        }
    });
}

fn list(data: &Compound, key: &str) -> Vec<Tag> {
    match data.get(&key.into()) {
        Some(Tag::List(l)) => l.to_vec(),
        _ => Vec::new(),
    }
}

fn pos_of(c: &Compound) -> Option<[i32; 3]> {
    match c.get(&"Pos".into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    }
}

/// What a print turned by `turn` keeps of a saved bracket
/// (`BracketedBlockEntityBehaviour.write`, `transformBracket`), and the item it costs. None for a
/// block that is no bracket in this game (`isBracketValid`).
pub(crate) fn printed_bracket(
    saved: &Compound,
    turn: create_engine::printed::Turn,
) -> Option<(Compound, String)> {
    // Asked first: reading a bracket remembers an id nobody registered, and a file may name any.
    if let Some(Tag::String(id)) = saved.get(&BLOCK.into())
        && !super::brackets::is_registered_bracket(&id.to_string_lossy())
    {
        return None;
    }
    let b = turn.bracket(bracket_in(saved)?);
    Some((bracket_tag(b), super::brackets::bracket_id(b.block)?))
}

/// What a client is told of the bracket `saved` ([`BRACKET`]).
pub(crate) fn shown_bracket(saved: &Compound) -> Tag {
    let text = super::brackets::shown_text(bracket_in(saved));
    Tag::String(text.as_str().into())
}

/// The `create_decor` an older version saved with the column, back, each bracket and placard
/// shown again.
pub(super) fn load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let Some(Tag::Compound(data)) = data.get(&KEY.into()) else {
        return;
    };
    let mut placed = Vec::new();
    for t in list(data, "brackets") {
        let Tag::IntArray(v) = t else { continue };
        if v.len() != 7 {
            continue;
        }
        let block = if v[3] != 0 {
            BracketBlock::Wooden
        } else {
            BracketBlock::Metal
        };
        let bracket = bracket_of(block, v[4], v[5] != 0, v[6]);
        placed.push(([v[0], v[1], v[2]], bracket));
    }
    let mut stacks = Vec::new();
    for (key, placard) in [("placards", true), ("clipboards", false)] {
        for t in list(data, key) {
            let Tag::Compound(c) = t else { continue };
            let Some(p) = pos_of(&c) else { continue };
            let Some(Tag::Compound(item)) = c.get(&"Item".into()) else {
                continue;
            };
            if let Some(s) = ItemStack::from_nbt(&*lv.host, item) {
                stacks.push((p, placard, s));
            }
        }
    }
    let hatches: Vec<_> = list(data, "hatches")
        .into_iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let f =
                crate::glue::items::filters::filter_from_nbt(&*lv.host, c.get(&"Item".into())?)?;
            Some((pos_of(&c)?, f))
        })
        .collect();
    with(lv.dim, |d| {
        for (p, b) in placed {
            d.brackets.insert(p, b);
            d.shown.push(p);
        }
        for (p, placard, s) in stacks {
            if placard {
                d.placards.insert(p, s);
                d.shown.push(p);
            } else {
                d.clipboards.insert(p, s);
            }
        }
        for t in list(data, "supplies") {
            let Tag::Compound(c) = t else { continue };
            let item = match c.get(&"Item".into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => continue,
            };
            let Some(p) = pos_of(&c) else { continue };
            d.supplies.insert(p, Filter::item(&item));
        }
        for (p, f) in hatches {
            d.hatch_filters.insert(p, f);
            d.shown.push(p);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracket_facing_and_kind_are_bounded_for_every_path() {
        for kind in [BracketKind::Pipe, BracketKind::Cog, BracketKind::Shaft] {
            for facing in Dir::ALL {
                let b = bracket_of(
                    BracketBlock::Wooden,
                    facing as i32,
                    false,
                    bracket_kind(kind),
                );
                assert_eq!(
                    (b.facing, b.kind, b.block),
                    (facing, kind, BracketBlock::Wooden)
                );
            }
        }
        let low = bracket_of(BracketBlock::Metal, i32::MIN, true, i32::MIN);
        assert_eq!((low.facing, low.kind), (Dir::ALL[0], BracketKind::Pipe));
        let high = bracket_of(BracketBlock::Metal, i32::MAX, true, i32::MAX);
        assert_eq!((high.facing, high.kind), (Dir::ALL[5], BracketKind::Shaft));
    }

    #[test]
    fn a_print_takes_only_brackets_the_game_knows() {
        let saved = |id: Option<&str>| {
            let mut c = bracket_tag(bracket_of(BracketBlock::Wooden, 1, true, 2));
            if let Some(id) = id {
                c.insert(BLOCK.into(), Tag::String(id.into()));
            }
            c
        };
        let print = |id| printed_bracket(&saved(id), Default::default()).map(|(_, item)| item);
        for id in ["madeup:by_a_file", "minecraft:diamond_block", ""] {
            assert_eq!(print(Some(id)), None, "{id}");
            assert!(!super::super::brackets::is_remembered(id), "{id}");
        }
        assert_eq!(print(None).as_deref(), Some("create:wooden_bracket"));
        for id in ["create:wooden_bracket", "create:metal_bracket"] {
            assert_eq!(print(Some(id)).as_deref(), Some(id));
        }
    }
}
