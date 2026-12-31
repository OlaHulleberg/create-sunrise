//! What decor keeps for a block that rides a moving structure (`Subsystem::carry_out`,
//! Create's block entity NBT): a shaft's, cog's or pipe's bracket (`BracketedBlockEntityBehaviour`,
//! its facing turned with the structure as `BracketedKineticBlockEntity.transform` turns it), a
//! placard's item, a placed clipboard (its pages), a creative crate's supply and an item hatch's
//! filter. Taken before the block leaves, so its removal drops none of them. Another mod's
//! bracket rides with its block id beside it, and lands as itself.

use super::with;
use crate::glue::items::filters::{filter_from_nbt, filter_stack, filter_to_nbt};
use crate::glue::server::ServerLevel;
use crate::platform::{Compound, Host, ItemStack, Tag};
use create_engine::Block;
use create_engine::contraption::Transform;
use create_engine::decor::Bracket;
use create_engine::filter::Filter;

const BRACKET: &str = "Bracket";
const BRACKET_BLOCK: &str = "BracketBlock";
const PLACARD: &str = "PlacardItem";
const CLIPBOARD: &str = "ClipboardItem";
const SUPPLY: &str = "CrateSupply";
const HATCH: &str = "HatchFilter";

pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    let host = &*lv.host;
    let (bracket, placard, clipboard, supply, hatch) = with(lv.dim, |d| {
        (
            d.brackets.remove(&pos),
            d.placards.remove(&pos),
            d.clipboards.remove(&pos),
            (block == Block::CreativeCrate)
                .then(|| d.supplies.remove(&pos))
                .flatten(),
            (block == Block::ItemHatch)
                .then(|| d.hatch_filters.remove(&pos))
                .flatten(),
        )
    });
    if let Some(b) = bracket {
        put_bracket(b, out);
    }
    let stack = |s: Option<ItemStack>| s.and_then(|s| s.to_nbt(host)).map(Tag::Compound);
    if let Some(t) = stack(placard) {
        out.insert(PLACARD.into(), t);
    }
    let clipboard = clipboard.or_else(|| {
        (block == Block::Clipboard)
            .then(super::plain_clipboard)
            .flatten()
    });
    if let Some(t) = stack(clipboard) {
        out.insert(CLIPBOARD.into(), t);
    }
    for (key, filter) in [(SUPPLY, supply), (HATCH, hatch)] {
        if let Some(t) = filter.and_then(|f| filter_to_nbt(host, &f)) {
            out.insert(key.into(), t);
        }
    }
}

fn put_bracket(b: Bracket, out: &mut Compound) {
    let kind = super::saved::bracket_kind(b.kind);
    if let create_engine::decor::BracketBlock::Other(_) = b.block
        && let Some(id) = super::brackets::bracket_id(b.block)
    {
        out.insert(BRACKET_BLOCK.into(), Tag::String(id.as_str().into()));
    }
    out.insert(
        BRACKET.into(),
        Tag::IntArray(vec![
            i32::from(b.block == create_engine::decor::BracketBlock::Wooden),
            b.facing.index(),
            i32::from(b.along_first),
            kind,
        ]),
    );
}

/// [`carry_out`] of a block with the saved fields `own`.
pub(super) fn carry_saved(host: &dyn Host, block: Block, own: &Compound, out: &mut Compound) {
    use super::saved;
    let mut keep = |from: &str, to: &str| {
        if let Some(tag @ Tag::Compound(_)) = own.get(&from.into()) {
            out.insert(to.into(), tag.clone());
        }
    };
    match block {
        Block::Placard => keep(saved::PLACARD, PLACARD),
        Block::Clipboard => {
            keep(saved::CLIPBOARD, CLIPBOARD);
            if !out.contains_key(&CLIPBOARD.into())
                && let Some(plain) = super::plain_clipboard().and_then(|s| s.to_nbt(host))
            {
                out.insert(CLIPBOARD.into(), Tag::Compound(plain));
            }
        }
        Block::CreativeCrate => keep(saved::SUPPLY, SUPPLY),
        Block::ItemHatch => keep(saved::HATCH, HATCH),
        _ => {
            if let Some(Tag::Compound(c)) = own.get(&saved::BRACKET.into())
                && let Some(bracket) = saved::bracket_in(c)
            {
                put_bracket(bracket, out);
            }
        }
    }
}

/// What the creative crate [`carry_out`] wrote supplies (`CreativeCrateMountedStorage`): a full
/// stack of it.
pub(crate) fn supply(host: &dyn crate::platform::Host, data: &Compound) -> Option<ItemStack> {
    let one = filter_stack(host, &filter_from_nbt(host, data.get(&SUPPLY.into())?)?)?;
    let full = crate::glue::logistics::items::max_stack(host, &one);
    crate::glue::logistics::items::with_count(&one, full)
}

fn carried_bracket(data: &Compound) -> Option<Bracket> {
    let Some(Tag::IntArray(v)) = data.get(&BRACKET.into()) else {
        return None;
    };
    let &[wooden, facing, along_first, kind] = v.as_slice() else {
        return None;
    };
    let block = super::saved::saved_block(wooden != 0, data.get(&BRACKET_BLOCK.into()))?;
    Some(super::saved::bracket_of(
        block,
        facing,
        along_first != 0,
        kind,
    ))
}

/// The bracket, the item of a placard and the filter item of a crate or a hatch that could not
/// go back.
pub(super) fn carry_drops(lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
    let host = &*lv.host;
    let placard = match data.get(&PLACARD.into()) {
        Some(Tag::Compound(c)) => ItemStack::from_nbt(host, c),
        _ => None,
    };
    let filters = [SUPPLY, HATCH]
        .into_iter()
        .filter_map(|k| filter_from_nbt(host, data.get(&k.into())?))
        .filter(Filter::is_filter_item)
        .filter_map(|f| filter_stack(host, &f));
    let bracket = carried_bracket(data)
        .and_then(|b| super::brackets::bracket_id(b.block))
        .and_then(|id| crate::glue::processing::stacks::stack(host, &id, 1));
    placard.into_iter().chain(filters).chain(bracket).collect()
}

/// The clipboard on its way to the free cell `pos` is there already, so one that comes off as it
/// lands drops with its pages.
pub(in crate::glue) fn stage_clipboard(lv: &ServerLevel<'_>, pos: [i32; 3], data: &Compound) {
    if let Some(Tag::Compound(c)) = data.get(&CLIPBOARD.into())
        && let Some(stack) = ItemStack::from_nbt(&*lv.host, c)
    {
        with(lv.dim, |d| d.clipboards.insert(pos, stack));
    }
}

/// The clipboard that could not land at `pos`, with its pages; Create loses it, as it has no block
/// entity then. None for a `staged` one that came off, which dropped already.
pub(in crate::glue) fn unlanded_clipboard(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    data: &Compound,
    staged: bool,
) -> Option<ItemStack> {
    if staged {
        return with(lv.dim, |d| d.clipboards.remove(&pos));
    }
    match data.get(&CLIPBOARD.into()) {
        Some(Tag::Compound(c)) => ItemStack::from_nbt(&*lv.host, c),
        _ => super::plain_clipboard(),
    }
}

pub(super) fn carry_in(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    data: &Compound,
    turn: Transform,
) {
    let host = &*lv.host;
    let bracket = carried_bracket(data).map(|b| Bracket {
        facing: turn.dir(b.facing),
        ..b
    });
    let stack = |k: &str| match data.get(&k.into()) {
        Some(Tag::Compound(c)) => ItemStack::from_nbt(host, c),
        _ => None,
    };
    // An older version carried a crate's supply by its name.
    let filter = |k: &str| filter_from_nbt(host, data.get(&k.into())?);
    let (placard, clipboard) = (stack(PLACARD), stack(CLIPBOARD));
    let (supply, hatch) = (filter(SUPPLY), filter(HATCH));
    with(lv.dim, |d| {
        if let Some(b) = bracket {
            d.brackets.insert(pos, b);
            d.shown.push(pos);
        }
        if let Some(s) = placard.filter(|_| block == Block::Placard) {
            d.placards.insert(pos, s);
            d.shown.push(pos);
        }
        if let Some(s) = clipboard.filter(|_| block == Block::Clipboard) {
            d.clipboards.insert(pos, s);
        }
        if let Some(s) = supply.filter(|_| block == Block::CreativeCrate) {
            d.supplies.insert(pos, s);
        }
        if let Some(s) = hatch.filter(|_| block == Block::ItemHatch) {
            d.hatch_filters.insert(pos, s);
            d.shown.push(pos);
        }
    });
}
