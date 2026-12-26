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

    /// `SupportsItemCopying.createCopy`.
    fn assemble(&self, _: &dyn LoopContext, _: &String, grid: CraftingGrid) -> Option<ItemStack> {
        let (source, count) = self.check(&grid)?;
        let source = grid.cells[source].as_ref()?;
        let mut patch = source.components()?.as_nbt().clone();
        for key in NOT_COPIED {
            patch.remove(&key.into());
        }
        let mut copies = ItemStack::new(source.item(), count)?;
        copies.set_components(patch).ok()?;
        Some(copies)
    }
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
        let mut dyed = ItemStack::of(self.toolboxes[colour as usize]);
        if let Some(patch) = grid.cells[toolbox].as_ref()?.components() {
            dyed.set_components(patch.as_nbt().clone()).ok()?;
        }
        Some(dyed)
    }
}
