//! A mechanical crafter's grid cells (`create_engine::crafter::Stack`) as game stacks, and as
//! they are saved: the engine keeps a cell's item id and count, and for a stack with components
//! the rest of its item NBT (`ItemStack.save`, less its count) as bytes it never reads. Only
//! this module turns them into `ItemStack`s or tags and back, so a stack leaves the grid as it
//! came in: its name, enchantments, damage and custom data with it.

use crate::glue::logistics::names;
use crate::platform::{Compound, Host, ItemStack, Tag};
use create_engine::crafter::Stack;

const ID: &str = "id";
const COUNT: &str = "count";
const COMPONENTS: &str = "components";
const PROFILE: &str = "minecraft:profile";

/// `stack` as a grid cell keeps it; None when its count doesn't fit a cell or its item NBT
/// can't be written (then a stack with components can't be kept whole, and stays out).
pub fn cell_of(host: &dyn Host, stack: &ItemStack) -> Option<Stack> {
    let count = u8::try_from(stack.count()).ok()?;
    let nbt = stack.to_nbt(host)?;
    cell_from_item(&nbt, count)
}

/// The cell an item's NBT (`id`, `count`, `components`) makes, of `count` items; None when its
/// components can't be written as bytes (a text or nesting past what NBT holds), as a cell
/// without them would be another stack.
fn cell_from_item(nbt: &Compound, count: u8) -> Option<Stack> {
    let id = match nbt.get(&ID.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let data = match nbt.get(&COMPONENTS.into()) {
        Some(Tag::Compound(c)) if !c.is_empty() => {
            let mut rest = nbt.clone();
            rest.remove(&COUNT.into());
            Some(Tag::Compound(rest).to_network_bytes().ok()?)
        }
        _ => None,
    };
    Some(Stack { id, count, data })
}

/// The item NBT of `cell` (`ItemStack.save`): its id, count and components.
pub fn item_of(cell: &Stack) -> Compound {
    let mut nbt = match &cell.data {
        Some(bytes) => names::kept(bytes).unwrap_or_default(),
        None => Compound::new(),
    };
    nbt.insert(ID.into(), Tag::String(cell.id.as_str().into()));
    nbt.insert(COUNT.into(), Tag::Int(i32::from(cell.count)));
    nbt
}

/// `cell` as a game stack; None for an item this game doesn't know (or data it won't read).
pub fn stack_of(host: &dyn Host, cell: &Stack) -> Option<ItemStack> {
    if cell.count == 0 {
        return None;
    }
    if cell.data.is_none() {
        return super::stacks::stack(host, &cell.id, u32::from(cell.count));
    }
    ItemStack::from_nbt(host, &item_of(cell))
}

/// A grid cell as saved (`GroupedItems.write`'s entries): `x`, `y` and its `item`, with `id`
/// too, which versions before stacks were kept read alone.
pub fn cell_tag((x, y): (i32, i32), cell: &Stack) -> Tag {
    Tag::Compound(Compound::from([
        ("x".into(), Tag::Int(x)),
        ("y".into(), Tag::Int(y)),
        (ID.into(), Tag::String(cell.id.as_str().into())),
        ("item".into(), Tag::Compound(item_of(cell))),
    ]))
}

/// A grid cell as [`cell_tag`] saved it, or as versions before it did (`x`, `y` and an `id`:
/// one plain item). None for an entry with neither.
pub fn cell_from_tag(tag: &Tag) -> Option<((i32, i32), Stack)> {
    let Tag::Compound(c) = tag else { return None };
    let (Some(Tag::Int(x)), Some(Tag::Int(y))) = (c.get(&"x".into()), c.get(&"y".into())) else {
        return None;
    };
    let stack = match (c.get(&"item".into()), c.get(&ID.into())) {
        (Some(Tag::Compound(item)), _) => {
            let count = match item.get(&COUNT.into()) {
                Some(Tag::Byte(n)) => i32::from(*n),
                Some(Tag::Short(n)) => i32::from(*n),
                Some(Tag::Int(n)) => *n,
                _ => 1,
            };
            let cell = cell_from_item(item, u8::try_from(count).ok().filter(|n| *n > 0)?)?;
            if cell.id.is_empty() {
                return None;
            }
            cell
        }
        (_, Some(Tag::String(id))) => Stack::plain(id.to_string_lossy(), 1),
        _ => return None,
    };
    Some(((*x, *y), stack))
}

/// A grid's cells as saved, in its order.
pub fn grid_tag(grid: &[((i32, i32), Stack)]) -> Tag {
    Tag::List(grid.iter().map(|(at, s)| cell_tag(*at, s)).collect())
}

/// A grid as [`grid_tag`] (or a version before it) saved it; entries it can't read are left.
pub fn grid_from_tag(tag: Option<&Tag>) -> Vec<((i32, i32), Stack)> {
    match tag {
        Some(Tag::List(l)) => l.iter().filter_map(cell_from_tag).collect(),
        _ => Vec::new(),
    }
}

/// A grid cell as its clients are shown it: `x`, `y` and `id`, and the `item` NBT only for a
/// stack with components, so a plain grid is shown in the same bytes as before stacks were.
fn shown_cell_tag((x, y): (i32, i32), cell: &Stack) -> Tag {
    let mut c = Compound::from([
        ("x".into(), Tag::Int(x)),
        ("y".into(), Tag::Int(y)),
        (ID.into(), Tag::String(cell.id.as_str().into())),
    ]);
    if cell.data.is_some() {
        c.insert("item".into(), Tag::Compound(cut(item_of(cell))));
    }
    Tag::Compound(c)
}

/// A grid as its clients are shown it ([`shown_cell_tag`]), in its order.
pub fn shown_grid_tag(grid: &[((i32, i32), Stack)]) -> Tag {
    Tag::List(grid.iter().map(|(at, s)| shown_cell_tag(*at, s)).collect())
}

/// The item NBT a client is shown of a slot's `stack`: None for a plain one, whose id is enough.
pub fn shown_item(host: &dyn Host, stack: &ItemStack) -> Option<Compound> {
    let nbt = stack.to_nbt(host)?;
    matches!(nbt.get(&COMPONENTS.into()), Some(Tag::Compound(c)) if !c.is_empty()).then(|| cut(nbt))
}

/// `item` without what its picture doesn't need, when it is long (`names::cut`).
fn cut(mut item: Compound) -> Compound {
    names::cut(&mut item, names::SHOWN_BYTES);
    item
}

/// The stack a client draws of a slot or cell shown as `item` NBT ([`shown_item`],
/// [`shown_cell_tag`]), else (or when the game won't read it) of item `id` alone.
pub fn shown_stack(host: &dyn Host, item: Option<&Tag>, id: Option<&Tag>) -> Option<ItemStack> {
    if let Some(Tag::Compound(item)) = item
        && let Some(stack) = ItemStack::from_nbt(host, item)
    {
        return Some(stack);
    }
    let Some(Tag::String(id)) = id else {
        return None;
    };
    super::stacks::stack(host, &id.to_string().ok()?, 1)
}

/// The cells of a grid shown as [`shown_grid_tag`] shows it, as the stacks a client draws.
pub fn shown_grid(host: &dyn Host, tag: Option<&Tag>) -> Vec<((i32, i32), ItemStack)> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(e) = t else { return None };
            let (Some(Tag::Int(x)), Some(Tag::Int(y))) = (e.get(&"x".into()), e.get(&"y".into()))
            else {
                return None;
            };
            let stack = shown_stack(host, e.get(&"item".into()), e.get(&ID.into()))?;
            Some(((*x, *y), stack))
        })
        .collect()
}

/// Whether a crafter's shown tag (`N`, and `G`'s cells) holds a stack with a player profile
/// (`minecraft:profile`), whose skin the game may fetch after it is first drawn.
pub fn shows_profile(shown: &Compound) -> bool {
    let has = |item: Option<&Tag>| {
        matches!(item, Some(Tag::Compound(i)) if matches!(
            i.get(&COMPONENTS.into()),
            Some(Tag::Compound(c)) if c.contains_key(&PROFILE.into())
        ))
    };
    has(shown.get(&"N".into()))
        || matches!(shown.get(&"G".into()), Some(Tag::List(cells)) if cells.iter().any(
            |t| matches!(t, Tag::Compound(e) if has(e.get(&"item".into())))
        ))
}

/// `copy_from`: what `source` itself holds laid over `result` (`result.applyComponents(source
/// .getComponents())` in Jetpack's `CopyComponentsMechanicalCraftingRecipe`): each component
/// value of the source's own replaces the result's of the same key, whole (a compound is not
/// merged into the other), and its damage, if it has its own; what only the result holds
/// stays, and so do its item and count. What the source removed from its item's defaults
/// leaves the result's alone, as an absent component does. The item's own defaults of the
/// source are not laid over: no API lists an item's default components (`API_GAPS.md`).
pub fn overlay(result: &ItemStack, source: &ItemStack) -> Result<ItemStack, ()> {
    let mut out = result.clone();
    if let Some(c) = source.components() {
        let mut patch = c.as_nbt().clone();
        patch.retain(|k, _| !k.to_string_lossy().starts_with('!'));
        if !patch.is_empty() {
            out.apply_components(&patch).map_err(|_| ())?;
        }
    }
    if let Some(d) = source.damage_component() {
        out.set_damage(d);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{Identifier, prelude::ItemsHost as _};

    fn host() -> FakeHost {
        let mut h = FakeHost::new();
        h.registries
            .resolve_items(
                ["minecraft:diamond_sword", "minecraft:stick"]
                    .into_iter()
                    .map(|i| Identifier::parse(i).unwrap()),
            )
            .unwrap();
        h
    }

    fn stack(h: &FakeHost, id: &str, n: u32) -> ItemStack {
        ItemStack::new(h.item_key(&Identifier::parse(id).unwrap()).unwrap(), n).unwrap()
    }

    fn with(mut s: ItemStack, patch: &[(&str, Tag)]) -> ItemStack {
        let c = Compound::from_iter(patch.iter().map(|(k, v)| ((*k).into(), v.clone())));
        s.apply_components(&c).unwrap();
        s
    }

    #[test]
    fn a_plain_stack_is_a_plain_cell_and_back() {
        let h = host();
        let s = stack(&h, "minecraft:stick", 3);
        let cell = cell_of(&h, &s).unwrap();
        assert_eq!(cell, Stack::plain("minecraft:stick", 3));
        assert_eq!(stack_of(&h, &cell), Some(s));
    }

    #[test]
    fn a_named_damaged_enchanted_stack_comes_back_whole() {
        let h = host();
        let mut s = with(
            stack(&h, "minecraft:diamond_sword", 1),
            &[
                ("minecraft:custom_name", Tag::String("Edge".into())),
                (
                    "minecraft:custom_data",
                    Tag::Compound(Compound::from([("air".into(), Tag::Int(7))])),
                ),
            ],
        );
        s.set_damage(12);
        let cell = cell_of(&h, &s).unwrap();
        assert!(cell.data.is_some());
        let back = stack_of(&h, &cell).unwrap();
        assert!(back.same_item(&s) && back.same_components(&s) && back.count() == 1);
        // Saved and read back, without a host.
        let ((x, y), read) = cell_from_tag(&cell_tag((2, -1), &cell)).unwrap();
        assert_eq!(((x, y), &read), ((2, -1), &cell));
        // An undamaged one is another stack.
        let plain = cell_of(&h, &stack(&h, "minecraft:diamond_sword", 1)).unwrap();
        assert!(!plain.same_kind(&cell));
    }

    #[test]
    fn a_shown_grid_draws_each_stack_whole_and_a_plain_one_by_id() {
        let h = host();
        let mut sword = with(
            stack(&h, "minecraft:diamond_sword", 1),
            &[("minecraft:custom_name", Tag::String("Edge".into()))],
        );
        sword.set_damage(3);
        let stick = stack(&h, "minecraft:stick", 4);
        let grid = vec![
            ((0, 0), cell_of(&h, &sword).unwrap()),
            ((1, -1), cell_of(&h, &stick).unwrap()),
        ];
        let tag = shown_grid_tag(&grid);
        let Tag::List(cells) = &tag else { panic!() };
        // The plain cell is shown as before stacks were kept: x, y and id.
        assert_eq!(
            cells[1],
            Tag::Compound(Compound::from([
                ("x".into(), Tag::Int(1)),
                ("y".into(), Tag::Int(-1)),
                ("id".into(), Tag::String("minecraft:stick".into())),
            ]))
        );
        let shown = shown_grid(&h, Some(&tag));
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].0, (0, 0));
        assert!(shown[0].1.same_item(&sword) && shown[0].1.same_components(&sword));
        assert_eq!(shown[0].1.damage(), 3);
        assert_eq!(shown[1], ((1, -1), stack(&h, "minecraft:stick", 1)));
        // A slot: a plain stack is no item NBT; one with components is, and comes back.
        assert_eq!(shown_item(&h, &stick), None);
        let item = shown_item(&h, &sword).map(Tag::Compound);
        let id = Tag::String("minecraft:diamond_sword".into());
        let back = shown_stack(&h, item.as_ref(), Some(&id)).unwrap();
        assert!(back.same_item(&sword) && back.same_components(&sword) && back.damage() == 3);
        // Item NBT the game won't read falls back to the id.
        let bad = Tag::Compound(Compound::from([(
            "id".into(),
            Tag::String("x:none".into()),
        )]));
        assert_eq!(
            shown_stack(&h, Some(&bad), Some(&id)),
            Some(stack(&h, "minecraft:diamond_sword", 1))
        );
    }

    #[test]
    fn a_shown_head_with_a_profile_is_told_apart() {
        let item = |components: Compound| {
            Tag::Compound(Compound::from([
                ("id".into(), Tag::String("minecraft:player_head".into())),
                ("components".into(), Tag::Compound(components)),
            ]))
        };
        let profile = Compound::from([(
            "minecraft:profile".into(),
            Tag::Compound(Compound::from([(
                "name".into(),
                Tag::String("Notch".into()),
            )])),
        )]);
        let named = Compound::from([("minecraft:custom_name".into(), Tag::String("Head".into()))]);
        assert!(shows_profile(&Compound::from([(
            "N".into(),
            item(profile.clone())
        )])));
        assert!(!shows_profile(&Compound::from([("N".into(), item(named))])));
        let cell = Tag::Compound(Compound::from([
            ("x".into(), Tag::Int(0)),
            ("y".into(), Tag::Int(0)),
            ("item".into(), item(profile)),
        ]));
        assert!(shows_profile(&Compound::from([(
            "G".into(),
            Tag::List(vec![cell])
        )])));
        assert!(!shows_profile(&Compound::new()));
    }

    /// A stack whose item NBT can be held but not written as bytes: a name past the 65,535
    /// bytes a string takes, or custom data nested deeper than NBT reads.
    fn unwritable(h: &FakeHost) -> Vec<ItemStack> {
        let long = with(
            stack(h, "minecraft:diamond_sword", 1),
            &[(
                "minecraft:custom_name",
                Tag::String("x".repeat(70_000).as_str().into()),
            )],
        );
        let mut deep = Tag::Compound(Compound::new());
        for _ in 0..600 {
            deep = Tag::Compound(Compound::from([("d".into(), deep)]));
        }
        let nested = with(
            stack(h, "minecraft:diamond_sword", 1),
            &[("minecraft:custom_data", deep)],
        );
        vec![long, nested]
    }

    #[test]
    fn a_stack_whose_components_cant_be_written_is_no_cell() {
        let h = host();
        for s in unwritable(&h) {
            assert!(s.to_nbt(&h).is_some());
            assert_eq!(cell_of(&h, &s), None);
        }
        // Read from a save, such an entry is left rather than read as a plain item.
        let long = Tag::Compound(Compound::from([
            ("x".into(), Tag::Int(0)),
            ("y".into(), Tag::Int(0)),
            (
                "item".into(),
                Tag::Compound(Compound::from([
                    ("id".into(), Tag::String("minecraft:diamond_sword".into())),
                    ("count".into(), Tag::Int(1)),
                    (
                        "components".into(),
                        Tag::Compound(Compound::from([(
                            "minecraft:custom_name".into(),
                            Tag::String("x".repeat(70_000).as_str().into()),
                        )])),
                    ),
                ])),
            ),
        ]));
        assert_eq!(cell_from_tag(&long), None);
    }

    #[test]
    fn an_old_id_only_cell_reads_as_one_plain_item() {
        let old = Tag::Compound(Compound::from([
            ("x".into(), Tag::Int(1)),
            ("y".into(), Tag::Int(0)),
            ("id".into(), Tag::String("minecraft:stick".into())),
        ]));
        assert_eq!(
            cell_from_tag(&old),
            Some(((1, 0), Stack::plain("minecraft:stick", 1)))
        );
        let bad = Tag::Compound(Compound::from([("x".into(), Tag::Int(1))]));
        assert_eq!(cell_from_tag(&bad), None);
        assert_eq!(
            grid_from_tag(Some(&Tag::List(vec![old.clone(), bad, old]))).len(),
            2
        );
    }

    #[test]
    fn an_overlay_replaces_same_keys_whole_and_keeps_the_results_own() {
        let h = host();
        let mut target = with(
            stack(&h, "minecraft:diamond_sword", 1),
            &[
                ("minecraft:rarity", Tag::String("epic".into())),
                (
                    "minecraft:custom_data",
                    Tag::Compound(Compound::from([("kept".into(), Tag::Int(1))])),
                ),
                (
                    "minecraft:enchantments",
                    Tag::Compound(Compound::from([(
                        "levels".into(),
                        Tag::Compound(Compound::from([
                            ("minecraft:unbreaking".into(), Tag::Int(1)),
                            ("create:capacity".into(), Tag::Int(1)),
                        ])),
                    )])),
                ),
                ("minecraft:lore", Tag::String("Keep my lore".into())),
            ],
        );
        target.set_damage(7);
        let mut source = with(
            stack(&h, "minecraft:stick", 1),
            &[
                ("minecraft:custom_name", Tag::String("Tank".into())),
                (
                    "minecraft:custom_data",
                    Tag::Compound(Compound::from([
                        ("air".into(), Tag::Int(900)),
                        ("unrelated".into(), Tag::String("kept from source".into())),
                    ])),
                ),
                (
                    "minecraft:enchantments",
                    Tag::Compound(Compound::from([(
                        "levels".into(),
                        Tag::Compound(Compound::from([("create:capacity".into(), Tag::Int(3))])),
                    )])),
                ),
                ("!minecraft:lore", Tag::Compound(Compound::new())),
            ],
        );
        source.set_damage(5);
        let out = overlay(&target, &source).unwrap();
        assert!(out.same_item(&target));
        assert_eq!(out.count(), 1);
        assert_eq!(out.damage_component(), Some(5));
        let c = out.components().unwrap().as_nbt();
        assert_eq!(
            c.get(&"minecraft:custom_data".into()),
            Some(&Tag::Compound(Compound::from([
                ("air".into(), Tag::Int(900)),
                ("unrelated".into(), Tag::String("kept from source".into())),
            ])))
        );
        assert_eq!(
            c.get(&"minecraft:custom_name".into()),
            Some(&Tag::String("Tank".into()))
        );
        assert_eq!(
            c.get(&"minecraft:rarity".into()),
            Some(&Tag::String("epic".into()))
        );
        // A compound key is replaced whole, not merged; the result's lore stays despite the
        // source's removal marker.
        assert_eq!(
            c.get(&"minecraft:enchantments".into()),
            Some(&Tag::Compound(Compound::from([(
                "levels".into(),
                Tag::Compound(Compound::from([("create:capacity".into(), Tag::Int(3))]))
            )])))
        );
        assert_eq!(
            c.get(&"minecraft:lore".into()),
            Some(&Tag::String("Keep my lore".into()))
        );
        assert!(c.get(&"!minecraft:lore".into()).is_none());
        // A plain, undamaged source changes neither the result's components nor its damage.
        let same = overlay(&target, &stack(&h, "minecraft:stick", 1)).unwrap();
        assert!(same.same_components(&target));
        assert_eq!(same.damage_component(), Some(7));
    }
    #[test]
    fn an_overlay_leaves_source_defaults_and_target_defaults_alone() {
        let mut h = host();
        h.registries.item_component(
            "minecraft:stick",
            "minecraft:rarity",
            Tag::String("common".into()),
        );
        h.registries.item_component(
            "minecraft:diamond_sword",
            "minecraft:rarity",
            Tag::String("rare".into()),
        );
        let target = stack(&h, "minecraft:diamond_sword", 1);
        let source = stack(&h, "minecraft:stick", 1);
        let out = overlay(&target, &source).unwrap();
        // The source's own default (rarity common) is not part of its patch and is not copied.
        assert!(out.components().is_none());
        assert_eq!(
            h.item_default_component(out.item(), "minecraft:rarity"),
            Some(Tag::String("rare".into()))
        );
    }

    #[test]
    fn a_long_stack_is_shown_short_and_saved_whole() {
        use names::testing::{assert_drawn_the_same, chestplate, written};
        let cell = cell_from_item(&names::to_nbt(&chestplate()), 1).unwrap();
        let saved = written(&Compound::from([(
            "g".into(),
            grid_tag(&[((0, 0), cell.clone())]),
        )]));
        assert_eq!(
            grid_from_tag(saved.get(&"g".into())),
            vec![((0, 0), cell.clone())]
        );
        let big = cell_from_item(&names::to_nbt(&names::testing::shulker()), 1).unwrap();
        assert_eq!(names::from_nbt(&item_of(&big)), names::testing::shulker());
        let Tag::List(shown) = shown_grid_tag(&[((0, 0), cell)]) else {
            panic!("a list");
        };
        let Tag::Compound(c) = &shown[0] else {
            panic!("a cell");
        };
        assert_drawn_the_same(
            &names::read(c.get(&"item".into())).unwrap(),
            names::SHOWN_MAX,
        );
    }
}
