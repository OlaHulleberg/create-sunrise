//! What Create's blocks drop besides their loot table (their `getDrops`), whatever breaks them, and
//! what of a block's contents `/setblock` empties before the block goes (`Clearable`).

use crate::Block;
use crate::cart::RailType;
use crate::world::StateTable;

/// What a block's `getDrops` adds to its loot table's drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    /// `BeltBlock.getDrops`: the shaft of a segment with a pulley.
    Shaft,
    /// `CartAssemblerBlock.getDrops`: the rail under the assembler.
    Rail(RailType),
    /// `ClipboardBlock.getDrops`: the clipboard with its pages, of which the loot table has none.
    Clipboard,
    /// `TableClothBlock.getDrops`: a shop's cloth among the drops is programmed.
    Program,
}

impl Added {
    /// Whether an explosion whose drops decay may destroy it: the shaft and the rail are rolled
    /// from their own loot tables, the others are put in as they are.
    pub fn decays(self) -> bool {
        matches!(self, Added::Shaft | Added::Rail(_))
    }
}

/// What breaking the block `state` adds to its loot. `entity`: its block entity is known to what
/// breaks it (`LootContextParams.BLOCK_ENTITY`).
pub fn added(table: &StateTable, state: u32, entity: bool) -> Option<Added> {
    let (block, info) = table.get(state)?;
    match block {
        Block::Belt if entity => table
            .belt_segment(state)?
            .has_pulley()
            .then_some(Added::Shaft),
        Block::CartAssembler => Some(Added::Rail(info.rail_type.unwrap_or(RailType::PoweredRail))),
        Block::Clipboard if entity => Some(Added::Clipboard),
        b if entity && b.name().ends_with("_table_cloth") => Some(Added::Program),
        _ => None,
    }
}

/// `ExplosionCondition.test`: whether a drop survives an explosion of `radius`, by a `nextFloat`.
pub fn survives_explosion(radius: f32, roll: f32) -> bool {
    roll <= 1.0 / radius
}

/// Whether the block entity of `b` keeps what it holds through `Clearable.tryClear`, as it is no
/// `Clearable` (the crafter, the ejector, the gauge, the roller, the station) or clears less than it holds (a
/// deployer its filter only, a brass tunnel not its sides' filters): that drops as the block goes.
pub fn outlives_clearing(b: Block) -> bool {
    matches!(
        b,
        Block::MechanicalCrafter
            | Block::WeightedEjector
            | Block::FactoryGauge
            | Block::MechanicalRoller
            | Block::TrackStation
            | Block::Deployer
            | Block::BrassTunnel
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decaying_explosion_keeps_one_in_its_radius() {
        assert!(survives_explosion(4.0, 0.25));
        assert!(!survives_explosion(4.0, 0.2501));
        assert!(survives_explosion(1.0, 0.999));
        assert!(Added::Shaft.decays() && !Added::Clipboard.decays());
    }

    #[test]
    fn only_pulleys_assemblers_clipboards_and_cloths_add_to_their_loot() {
        let belt = |part| {
            vec![
                ("casing", "false"),
                ("facing", "east"),
                ("part", part),
                ("slope", "horizontal"),
            ]
        };
        let names = [
            ("create:belt", belt("start")),
            ("create:belt", belt("middle")),
            (
                "create:cart_assembler",
                vec![("rail_type", "regular"), ("rail_shape", "east_west")],
            ),
            (
                "create:clipboard",
                vec![("face", "wall"), ("facing", "north")],
            ),
            ("create:red_table_cloth", vec![("entity", "true")]),
            ("create:depot", vec![]),
        ];
        let table = StateTable::new(10, names.iter().map(|(n, p)| (*n, p.iter().copied())));
        let of = |entity| [10, 11, 12, 13, 14, 15].map(|s| added(&table, s, entity));
        let rail = Some(Added::Rail(RailType::Regular));
        assert_eq!(
            of(true),
            [
                Some(Added::Shaft),
                None,
                rail,
                Some(Added::Clipboard),
                Some(Added::Program),
                None
            ]
        );
        assert_eq!(of(false), [None, None, rail, None, None, None]);
    }
}
