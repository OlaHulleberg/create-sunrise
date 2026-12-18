//! What the blocks drop that Create gives a loot other than their own item (`.loot(..)` in
//! `AllBlocks` and `BuilderTransformers`, `GearboxBlock.getDrops`), and what they
//! are picked as (`Block.getCloneItemStack`) and cost a schematicannon
//! (`SpecialBlockItemRequirement.getRequiredItems`).

/// The items Create's `block` drops, one of each, its state's properties read with `prop`; None
/// for a block that drops its own item, or nothing when it has none.
pub fn loot<'a>(
    block: &str,
    prop: impl Fn(&str) -> Option<&'a str>,
) -> Option<&'static [&'static str]> {
    Some(match block.strip_prefix("create:")? {
        "large_bogey" | "small_bogey" => &["create:railway_casing"],
        "lectern_controller" => &["minecraft:lectern"],
        "lit_blaze_burner" => &["create:empty_blaze_burner"],
        "blaze_burner" if prop("blaze") == Some("none") => &["create:empty_blaze_burner"],
        "mechanical_piston_head" => &["create:piston_extension_pole"],
        "glass_fluid_pipe" | "encased_fluid_pipe" => &["create:fluid_pipe"],
        "metal_girder_encased_shaft" => &["create:metal_girder", "create:shaft"],
        "andesite_belt_funnel" => &["create:andesite_funnel"],
        "brass_belt_funnel" => &["create:brass_funnel"],
        "elevator_contact" => &["create:redstone_contact"],
        "powered_shaft" | "andesite_encased_shaft" | "brass_encased_shaft" => &["create:shaft"],
        "andesite_encased_cogwheel" | "brass_encased_cogwheel" => &["create:cogwheel"],
        "andesite_encased_large_cogwheel" | "brass_encased_large_cogwheel" => {
            &["create:large_cogwheel"]
        }
        "gearbox" if matches!(prop("axis"), Some("x" | "z")) => &["create:vertical_gearbox"],
        dyed if dyed.ends_with("_nixie_tube") => &["create:nixie_tube"],
        dyed if dyed.ends_with("_sail") && dyed != "white_sail" => &["create:white_sail"],
        _ => return None,
    })
}

/// Whether Create's `block` has an item here only so that old worlds keep theirs (`DYED_SAILS`).
pub fn item_is_ours(block: &str) -> bool {
    loot(block, |_| None) == Some(&["create:white_sail"])
}

/// How many of its own item any block drops by its state's properties: one half of a door, a
/// tall plant (the lower) or a bed (the head) drops for both, a double slab drops two, and candles,
/// sea pickles and petals as many as stand there.
pub fn own_count<'a>(prop: impl Fn(&str) -> Option<&'a str>) -> u32 {
    if prop("half") == Some("upper") || (prop("part") == Some("foot") && prop("occupied").is_some())
    {
        0
    } else if prop("type") == Some("double") {
        2
    } else {
        ["candles", "pickles", "flower_amount", "segment_amount"]
            .iter()
            .find_map(|key| prop(key)?.parse().ok())
            .unwrap_or(1)
    }
}

/// What `getCloneItemStack` gives for Create's `block` where it isn't its own item; None where it
/// is, or nothing. `face` is the axis of the face looked at: an encased shaft or cogwheel shows
/// its casing on the others.
pub fn picked<'a>(
    block: &str,
    prop: impl Fn(&str) -> Option<&'a str>,
    face: Option<&str>,
) -> Option<&'static str> {
    let name = block.strip_prefix("create:")?;
    let casing = match name {
        _ if name.starts_with("andesite_encased_") => "create:andesite_casing",
        _ if name.starts_with("brass_encased_") => "create:brass_casing",
        _ => "",
    };
    if let Some(face) = face
        && !casing.is_empty()
        && (Some(face) == prop("axis")) == name.ends_with("cogwheel")
    {
        return Some(casing);
    }
    Some(match name {
        "belt" => "create:belt_connector",
        "rope" | "pulley_magnet" => "create:rope_pulley",
        "steam_whistle_extension" => "create:steam_whistle",
        "water_wheel_structure" => "create:large_water_wheel",
        _ => match loot(block, prop)? {
            [item] => item,
            _ => return None,
        },
    })
}

/// The items a schematicannon needs to print Create's `block`, its state's properties read with
/// `prop`, where `getRequiredItems` doesn't ask for the block's own item; None where it does, or
/// where Create gives the block none.
pub fn schematic_requirement<'a>(
    block: &str,
    prop: impl Fn(&str) -> Option<&'a str>,
) -> Option<&'static [&'static str]> {
    use crate::cart::RailType;
    Some(match block.strip_prefix("create:")? {
        "belt" => match prop("part") {
            Some("middle") => &[],
            Some("start") => &["create:shaft", "create:belt_connector"],
            _ => &["create:shaft"],
        },
        "cart_assembler" => match prop("rail_type").and_then(RailType::read) {
            Some(RailType::Regular) => &["minecraft:rail", "create:cart_assembler"],
            Some(RailType::DetectorRail) => &["minecraft:detector_rail", "create:cart_assembler"],
            Some(RailType::ActivatorRail) => &["minecraft:activator_rail", "create:cart_assembler"],
            Some(RailType::ControllerRail) => &["create:controller_rail", "create:cart_assembler"],
            Some(RailType::PoweredRail) | None => {
                &["minecraft:powered_rail", "create:cart_assembler"]
            }
        },
        "lectern_controller" => &["minecraft:lectern", "create:linked_controller"],
        "metal_girder_encased_shaft" => &["create:shaft", "create:metal_girder"],
        "large_bogey"
        | "small_bogey"
        | "andesite_belt_funnel"
        | "brass_belt_funnel"
        | "glass_fluid_pipe"
        | "encased_fluid_pipe"
        | "elevator_contact"
        | "blaze_burner" => loot(block, prop)?,
        name if name.starts_with("andesite_encased_")
            || name.starts_with("brass_encased_")
            || name.ends_with("_nixie_tube") =>
        {
            loot(block, prop)?
        }
        _ => return None,
    })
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
            assert_eq!(picked(block, |_| None, None), Some(item), "{block}");
            assert_eq!(loot(block, |_| None), Some(&[item][..]), "{block}");
        }
    }

    #[test]
    fn only_dyed_sails_have_an_item_create_lacks() {
        assert!(item_is_ours("create:red_sail") && item_is_ours("create:light_gray_sail"));
        for block in [
            "create:white_sail",
            "create:sail_frame",
            "create:red_seat",
            "other:red_sail",
            "minecraft:stone",
        ] {
            assert!(!item_is_ours(block), "{block}");
        }
    }

    #[test]
    fn a_block_is_picked_as_create_s_get_clone_item_stack_gives() {
        for (block, item) in [
            ("glass_fluid_pipe", Some("create:fluid_pipe")),
            ("encased_fluid_pipe", Some("create:fluid_pipe")),
            ("andesite_belt_funnel", Some("create:andesite_funnel")),
            ("brass_belt_funnel", Some("create:brass_funnel")),
            ("elevator_contact", Some("create:redstone_contact")),
            ("belt", Some("create:belt_connector")),
            ("rope", Some("create:rope_pulley")),
            ("pulley_magnet", Some("create:rope_pulley")),
            ("steam_whistle_extension", Some("create:steam_whistle")),
            ("water_wheel_structure", Some("create:large_water_wheel")),
            ("powered_shaft", Some("create:shaft")),
            ("red_sail", Some("create:white_sail")),
            ("blue_nixie_tube", Some("create:nixie_tube")),
            ("white_sail", None),
            ("sail_frame", None),
            ("nixie_tube", None),
            ("metal_girder_encased_shaft", None),
            ("blaze_burner", None),
            ("gearbox", None),
        ] {
            let block = format!("create:{block}");
            assert_eq!(picked(&block, |_| None, Some("x")), item, "{block}");
        }
        assert_eq!(picked("minecraft:stone", |_| None, None), None);
        let pick = |block, value, face| picked(block, move |_| Some(value), face);
        let burner = "create:blaze_burner";
        let empty = Some("create:empty_blaze_burner");
        assert_eq!(pick(burner, "none", None), empty);
        assert_eq!(pick(burner, "kindled", None), None);
        let vertical = Some("create:vertical_gearbox");
        assert_eq!(pick("create:gearbox", "z", Some("z")), vertical);
        assert_eq!(pick("create:gearbox", "y", Some("z")), None);
    }

    #[test]
    fn an_encased_block_is_picked_by_the_face_looked_at() {
        for metal in ["andesite", "brass"] {
            let casing = format!("create:{metal}_casing");
            for (kind, end, side) in [
                ("shaft", "create:shaft", casing.as_str()),
                ("cogwheel", casing.as_str(), "create:cogwheel"),
                ("large_cogwheel", casing.as_str(), "create:large_cogwheel"),
            ] {
                let block = format!("create:{metal}_encased_{kind}");
                let pick = |face| picked(&block, |_| Some("x"), face);
                assert_eq!(pick(Some("x")), Some(end), "{block}");
                assert_eq!(pick(Some("y")), Some(side), "{block}");
                let inside = format!("create:{kind}");
                assert_eq!(pick(None), Some(inside.as_str()), "{block}");
            }
        }
    }

    #[test]
    fn a_state_changes_what_a_burner_and_a_gearbox_drop() {
        let drops = |block, value| loot(block, move |_| Some(value));
        let empty: &[&str] = &["create:empty_blaze_burner"];
        assert_eq!(drops("create:blaze_burner", "none"), Some(empty));
        assert_eq!(drops("create:blaze_burner", "smouldering"), None);
        let vertical: &[&str] = &["create:vertical_gearbox"];
        assert_eq!(drops("create:gearbox", "x"), Some(vertical));
        assert_eq!(drops("create:gearbox", "z"), Some(vertical));
        assert_eq!(drops("create:gearbox", "y"), None);
    }

    #[test]
    fn a_state_drops_as_many_items_as_it_is_made_of() {
        let count = |props: &'static [(&str, &str)]| {
            own_count(|key| props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v))
        };
        assert_eq!(count(&[]), 1);
        assert_eq!(count(&[("half", "lower"), ("hinge", "left")]), 1);
        assert_eq!(count(&[("half", "upper"), ("hinge", "left")]), 0);
        assert_eq!(count(&[("part", "head"), ("occupied", "false")]), 1);
        assert_eq!(count(&[("part", "foot"), ("occupied", "false")]), 0);
        // A trapdoor's half and a chest's type.
        assert_eq!(count(&[("half", "top")]), 1);
        assert_eq!(count(&[("type", "left")]), 1);
        assert_eq!(count(&[("type", "double")]), 2);
        assert_eq!(count(&[("type", "bottom")]), 1);
        assert_eq!(count(&[("candles", "3"), ("lit", "false")]), 3);
    }

    /// Every loot table in `data/create` that is nothing but items, one roll each.
    #[test]
    fn it_agrees_with_every_plain_loot_table() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/create/loot_table/blocks"
        );
        let mut other = 0;
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            let block = format!("create:{}", path.file_stem().unwrap().to_str().unwrap());
            let table = std::fs::read_to_string(&path).unwrap();
            if [
                "minecraft:alternatives",
                "\"functions\"",
                "block_state_property",
                "match_block",
                "match_tool",
            ]
            .iter()
            .any(|k| table.contains(k))
            {
                continue;
            }
            let items: Vec<&str> = table
                .split("\"name\": \"")
                .skip(1)
                .map(|rest| rest.split('"').next().unwrap())
                .filter(|item| *item != "minecraft:air")
                .collect();
            // Rolled where it drops, for a belt; a block that gives no loot is left alone.
            if block == "create:belt" || items.is_empty() || items == [&block] {
                assert_eq!(loot(&block, |_| None), None, "{block}");
                continue;
            }
            assert_eq!(loot(&block, |_| None), Some(&items[..]), "{block}");
            other += 1;
        }
        assert!(other > 40, "{other}");
    }

    /// Every `getRequiredItems` in Create that asks for other items than the block's own.
    #[test]
    fn a_schematicannon_asks_for_what_create_asks_for() {
        type Case = (
            &'static str,
            &'static [(&'static str, &'static str)],
            Option<&'static [&'static str]>,
        );
        let cases: &[Case] = &[
            ("large_bogey", &[], Some(&["create:railway_casing"])),
            ("small_bogey", &[], Some(&["create:railway_casing"])),
            (
                "andesite_belt_funnel",
                &[("shape", "extended")],
                Some(&["create:andesite_funnel"]),
            ),
            ("brass_belt_funnel", &[], Some(&["create:brass_funnel"])),
            ("andesite_funnel", &[], None),
            ("glass_fluid_pipe", &[], Some(&["create:fluid_pipe"])),
            ("encased_fluid_pipe", &[], Some(&["create:fluid_pipe"])),
            ("elevator_contact", &[], Some(&["create:redstone_contact"])),
            ("andesite_encased_shaft", &[], Some(&["create:shaft"])),
            ("brass_encased_shaft", &[], Some(&["create:shaft"])),
            ("andesite_encased_cogwheel", &[], Some(&["create:cogwheel"])),
            ("brass_encased_cogwheel", &[], Some(&["create:cogwheel"])),
            (
                "andesite_encased_large_cogwheel",
                &[],
                Some(&["create:large_cogwheel"]),
            ),
            (
                "brass_encased_large_cogwheel",
                &[],
                Some(&["create:large_cogwheel"]),
            ),
            (
                "metal_girder_encased_shaft",
                &[],
                Some(&["create:shaft", "create:metal_girder"]),
            ),
            ("light_blue_nixie_tube", &[], Some(&["create:nixie_tube"])),
            ("nixie_tube", &[], None),
            (
                "blaze_burner",
                &[("blaze", "none")],
                Some(&["create:empty_blaze_burner"]),
            ),
            ("blaze_burner", &[("blaze", "smouldering")], None),
            (
                "lectern_controller",
                &[],
                Some(&["minecraft:lectern", "create:linked_controller"]),
            ),
            (
                "belt",
                &[("part", "start")],
                Some(&["create:shaft", "create:belt_connector"]),
            ),
            ("belt", &[("part", "middle")], Some(&[])),
            ("belt", &[("part", "end")], Some(&["create:shaft"])),
            ("belt", &[("part", "pulley")], Some(&["create:shaft"])),
            // No `getRequiredItems` of their own, and no item: Create skips them.
            ("lit_blaze_burner", &[], None),
            ("mechanical_piston_head", &[], None),
            ("powered_shaft", &[], None),
            ("steam_whistle_extension", &[], None),
            ("water_wheel_structure", &[], None),
            ("rope", &[], None),
            // Create asks for a gearbox, which drops a vertical one.
            ("gearbox", &[("axis", "x")], None),
            ("red_sail", &[], None),
        ];
        for (name, props, items) in cases {
            let prop = |k: &str| props.iter().find(|(p, _)| *p == k).map(|(_, v)| *v);
            let block = format!("create:{name}");
            assert_eq!(schematic_requirement(&block, prop), *items, "{block}");
        }
        assert_eq!(schematic_requirement("minecraft:stone", |_| None), None);
        for rail in crate::cart::RailType::ALL {
            assert_eq!(
                schematic_requirement("create:cart_assembler", |k| {
                    (k == "rail_type").then(|| rail.name())
                }),
                Some(&[rail.item(), "create:cart_assembler"][..])
            );
        }
    }

    /// A print that costs less than breaking it gives would make items.
    #[test]
    fn a_print_costs_what_its_block_drops() {
        let mut other = 0;
        for block in crate::Block::ALL {
            let name = format!("create:{}", block.name());
            for blaze in ["none", "kindled"] {
                let prop = |k: &str| (k == "blaze").then_some(blaze);
                // These drop more than their table: a belt by its part, an assembler its rail, a
                // lectern its controller.
                if matches!(
                    block,
                    crate::Block::Belt
                        | crate::Block::CartAssembler
                        | crate::Block::LecternController
                ) {
                    continue;
                }
                let Some(cost) = schematic_requirement(&name, prop) else {
                    continue;
                };
                let sorted = |items: &[&'static str]| {
                    let mut items = items.to_vec();
                    items.sort_unstable();
                    items
                };
                let drops = loot(&name, prop).unwrap();
                assert_eq!(sorted(cost), sorted(drops), "{name}");
                other += 1;
            }
        }
        assert!(other > 40, "{other}");
    }
}
