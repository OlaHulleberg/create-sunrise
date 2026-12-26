//! Create's crafting recipes without a pattern (`ItemCopyingRecipe`, `ToolboxDyeingRecipe`), for
//! every grid the game crafts in: the player's, a crafting table's, a crafter's, and through
//! `recipe_for` the mechanical crafter's.

use crate::platform::{
    CraftingGrid, CraftingRecipeKind, ItemKey, ItemStack, LoopContext, Registrar, Tag, TagKey,
    serde_json,
};
use create_engine::dye::{DyeColor, TOOLBOXES};
use create_engine::special_crafting::{COPIED, CopyCell, DyeCell, NOT_COPIED, copied, dyed};

pub(super) fn register(r: &mut dyn Registrar) {
    let copying = Copying {
        items: COPIED.map(|(item, _)| r.item_key(item)),
    };
    r.register_crafting_recipe_serializer("create:item_copying", copying);
    let dyeing = Dyeing {
        toolboxes: TOOLBOXES.map(|b| r.item_key(&format!("create:{}", b.name()))),
        dyes: r.tag_key("c:dyes").typed(),
        colours: DyeColor::ALL.map(|c| {
            (
                r.item_key(&format!("minecraft:{}_dye", c.name())),
                r.tag_key(&format!("c:dyes/{}", c.name())).typed(),
            )
        }),
    };
    r.register_crafting_recipe_serializer("create:toolbox_dyeing", dyeing);
}

/// A recipe file's `category`, all there is to these two.
fn category(json: &str) -> Result<String, String> {
    let json: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(json["category"].as_str().unwrap_or("misc").to_owned())
}

fn written(category: &str) -> String {
    serde_json::json!({ "category": category }).to_string()
}

struct Copying {
    items: [ItemKey; COPIED.len()],
}

impl Copying {
    /// The cell copied and how many come out.
    fn check(&self, grid: &CraftingGrid) -> Option<(usize, u32)> {
        let cell = |stack: &ItemStack| {
            let Some(item) = self.items.iter().position(|k| *k == stack.item()) else {
                return CopyCell::Other;
            };
            let written = matches!(
                stack.components().and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into())),
                Some(Tag::Compound(c)) if c.contains_key(&COPIED[item].1.into())
            );
            CopyCell::Copied { item, written }
        };
        let cells: Vec<_> = grid.cells.iter().map(|s| s.as_ref().map(cell)).collect();
        copied(&cells)
    }
}

impl CraftingRecipeKind for Copying {
    type Value = String;

    fn decode(&self, json: &str) -> Result<String, String> {
        category(json)
    }

    fn write(&self, value: &String) -> Result<String, String> {
        Ok(written(value))
    }

    fn matches(&self, _: &dyn LoopContext, _: &String, grid: CraftingGrid) -> bool {
        self.check(&grid).is_some()
    }

    fn assemble(&self, _: &dyn LoopContext, _: &String, grid: CraftingGrid) -> Option<ItemStack> {
        let (source, count) = self.check(&grid)?;
        copies(grid.cells[source].as_ref()?, count)
    }
}

/// `SupportsItemCopying.createCopy`.
fn copies(source: &ItemStack, count: u32) -> Option<ItemStack> {
    let mut patch = source.components()?.as_nbt().clone();
    for key in NOT_COPIED {
        patch.remove(&key.into());
    }
    let mut copies = ItemStack::new(source.item(), count)?;
    copies.set_components(patch).ok()?;
    Some(copies)
}

struct Dyeing {
    /// `AllBlocks.TOOLBOXES`, by colour.
    toolboxes: [ItemKey; 16],
    dyes: TagKey<ItemKey>,
    /// Each colour's dye and its tag.
    colours: [(ItemKey, TagKey<ItemKey>); 16],
}

impl Dyeing {
    /// The toolbox's cell and the colour it gets.
    fn check(&self, context: &dyn LoopContext, grid: &CraftingGrid) -> Option<(usize, DyeColor)> {
        let is = |item, tag| context.is_in_tag(item, tag) == Some(true);
        let cell = |stack: &ItemStack| {
            let item = stack.item();
            if self.toolboxes.contains(&item) {
                return DyeCell::Toolbox;
            }
            // `DyeColor.getColor`: a dye's own colour, else its tag's.
            let own = self.colours.iter().position(|(dye, _)| *dye == item);
            let colour = own.or_else(|| self.colours.iter().position(|(_, tag)| is(item, *tag)));
            if colour.is_some() || is(item, self.dyes) {
                DyeCell::Dye(colour.map(|i| DyeColor::ALL[i]))
            } else {
                DyeCell::Other
            }
        };
        let cells: Vec<_> = grid.cells.iter().map(|s| s.as_ref().map(cell)).collect();
        dyed(&cells)
    }
}

impl CraftingRecipeKind for Dyeing {
    type Value = String;

    fn decode(&self, json: &str) -> Result<String, String> {
        category(json)
    }

    fn write(&self, value: &String) -> Result<String, String> {
        Ok(written(value))
    }

    fn matches(&self, context: &dyn LoopContext, _: &String, grid: CraftingGrid) -> bool {
        self.check(context, &grid).is_some()
    }

    fn assemble(
        &self,
        context: &dyn LoopContext,
        _: &String,
        grid: CraftingGrid,
    ) -> Option<ItemStack> {
        let (toolbox, colour) = self.check(context, &grid)?;
        dyed_as(
            self.toolboxes[colour as usize],
            grid.cells[toolbox].as_ref()?,
        )
    }
}

/// One `item` with all that `toolbox` holds and is called.
fn dyed_as(item: ItemKey, toolbox: &ItemStack) -> Option<ItemStack> {
    let mut dyed = ItemStack::of(item);
    if let Some(patch) = toolbox.components() {
        dyed.set_components(patch.as_nbt().clone()).ok()?;
    }
    Some(dyed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Compound;

    #[test]
    fn a_copy_and_a_dyed_toolbox_keep_what_they_hold() {
        crate::glue::deployer_clicks::run(
            "glue::processing::special_crafting::tests::a_copy_and_a_dyed_toolbox_keep_what_they_hold",
            &[],
            &["create:brown_toolbox", "create:red_toolbox"],
            |s| {
                let written = |id: &str, more: &[&str]| {
                    let mut stack = s.stack(id, 1);
                    let data = Compound::from([("kept".into(), Tag::Int(7))]);
                    let mut patch =
                        Compound::from([("minecraft:custom_data".into(), Tag::Compound(data))]);
                    for key in more {
                        patch.insert((*key).into(), Tag::Compound(Compound::new()));
                    }
                    stack.set_components(patch).unwrap();
                    stack
                };
                let plain = written("create:filter", &[]);
                let copy = copies(&written("create:filter", &NOT_COPIED), 5).unwrap();
                assert_eq!((copy.item(), copy.count()), (plain.item(), 5));
                assert_eq!(copy.components(), plain.components());

                let brown = written("create:brown_toolbox", &["minecraft:enchantments"]);
                let red = s.stack("create:red_toolbox", 1).item();
                let dyed = dyed_as(red, &brown).unwrap();
                assert_eq!((dyed.item(), dyed.count()), (red, 1));
                assert_eq!(dyed.components(), brown.components());
            },
        );
    }
}
