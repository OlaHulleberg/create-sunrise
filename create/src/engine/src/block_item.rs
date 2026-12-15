//! The five blocks Create registers without an item (`AllBlocks` chains without `.item()`), and
//! the item each stands for: what `Block.getCloneItemStack` picks, what `Block.getDrops`' loot
//! table drops, and what a schematicannon needs for one (`AbstractBogeyBlock.getRequiredItems`).

/// The item a block Create gives no item is picked as and drops; none for any other block.
pub fn picked_or_dropped(block: &str) -> Option<&'static str> {
    Some(match block {
        "create:large_bogey" | "create:small_bogey" => "create:railway_casing",
        "create:lectern_controller" => "minecraft:lectern",
        "create:lit_blaze_burner" => "create:empty_blaze_burner",
        "create:mechanical_piston_head" => "create:piston_extension_pole",
        _ => return None,
    })
}

/// The item a schematicannon needs to print the block (`ItemRequirement`): a bogey's
/// `getRequiredItems` asks for one. The others give none here; Create's lectern controller asks
/// for a lectern and a linked controller.
pub fn schematic_requirement(block: &str) -> Option<&'static str> {
    match block {
        "create:large_bogey" | "create:small_bogey" => picked_or_dropped(block),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_create_gives_no_item_keep_their_pick_and_loot() {
        for (block, item) in [
            ("create:large_bogey", "create:railway_casing"),
            ("create:small_bogey", "create:railway_casing"),
            ("create:lectern_controller", "minecraft:lectern"),
            ("create:lit_blaze_burner", "create:empty_blaze_burner"),
            (
                "create:mechanical_piston_head",
                "create:piston_extension_pole",
            ),
        ] {
            assert_eq!(picked_or_dropped(block), Some(item), "{block}");
        }
        assert_eq!(picked_or_dropped("create:blaze_burner"), None);
        assert_eq!(picked_or_dropped("minecraft:stone"), None);
    }

    #[test]
    fn only_a_bogey_costs_an_item_to_a_schematicannon() {
        assert_eq!(
            schematic_requirement("create:large_bogey"),
            Some("create:railway_casing")
        );
        assert_eq!(
            schematic_requirement("create:small_bogey"),
            Some("create:railway_casing")
        );
        assert_eq!(schematic_requirement("create:lit_blaze_burner"), None);
        assert_eq!(schematic_requirement("create:mechanical_piston_head"), None);
    }
}
