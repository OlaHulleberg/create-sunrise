//! Metal scaffolding (`MetalScaffoldingBlock`): unlike its vanilla template it never falls nor
//! breaks (`tick` does nothing, `canSurvive` is true), so it reaches out sideways as far as it
//! is placed; a scaffolding with neither the same scaffolding nor a sturdy top under it is a
//! horizontal one (`bottom`, `updateShape` from below). The template's own placement already
//! gives `bottom` by that rule (`ScaffoldingBlock.isBottom` with a distance of 7 for a block
//! that is not vanilla scaffolding); a neighbour's change is looked at after the level's tick,
//! from the tick vanilla's `updateShape` schedules.

use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::block_of;
use crate::glue::faces::{self, Support};
use crate::platform::{
    CanSurviveEvent, Flow, HostSide, InteractionResult, ItemPart, LevelWriteHost,
    OnBlockPlacedByEvent, Registrar, ServerHost, Text, TickBlockEvent, UseOnEvent, text::TextStyle,
};
use create_engine::Block;
use create_engine::decor;
use create_engine::kinetics::Dir;

pub(super) const BLOCKS: [Block; 3] = [
    Block::AndesiteScaffolding,
    Block::BrassScaffolding,
    Block::CopperScaffolding,
];

pub(super) fn register(r: &mut dyn Registrar) {
    for block in BLOCKS {
        states::block_part(r, block, Scaffolding);
        let item = r.item_key(&format!("create:{}", block.name()));
        r.item_part(item, ScaffoldingItem(block));
    }
}

struct Scaffolding;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Scaffolding {
    /// `MetalScaffoldingBlock.tick`: nothing (the template would fall or break).
    fn tick_block(&self, _level: &mut dyn LevelWriteHost, _event: &mut TickBlockEvent) -> Flow {
        Flow::Cancel
    }

    /// `MetalScaffoldingBlock.canSurvive`: anywhere.
    fn can_survive(
        &self,
        _level: crate::platform::LevelSide<'_>,
        _event: &mut CanSurviveEvent,
    ) -> Option<bool> {
        Some(true)
    }
}

struct ScaffoldingItem(Block);

#[crate::platform::sunrise_part]
impl ItemPart for ScaffoldingItem {
    /// The template's placement takes the game's answer for what is below.
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        if let Some(mut lv) = ServerLevel::new(host, &dimension) {
            check(&mut lv, event.pos);
        }
    }

    /// `MetalScaffoldingBlockItem.updatePlacementContext`: the game places it as the template's,
    /// and says nothing of a column that ends at the build limit.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = super::player_dimension(&*host, player)?;
        let lv = ServerLevel::new(host, &dimension)?;
        let [x, y, z] = event.pos;
        let same = |y| {
            lv.block_state([x, y, z])
                .is_some_and(|s| s.block() == states::key(self.0))
        };
        let (lowest, height) = lv.level.height(&*lv.host)?;
        let top = lowest + height;
        let too_high = same(y)
            && decor::scaffolding_too_high(
                y,
                top,
                Dir::from_offset(event.face)?,
                super::sneaking(&*lv.host, player),
                event.hit.inside,
                same,
            );
        if too_high {
            let mut red = TextStyle::default();
            red.color = Some("red".to_owned());
            let limit = Text::literal((top - 1).to_string());
            let line = Text::translate("build.tooHigh", vec![limit]).with_style(red);
            let _ = player.action_bar(lv.host, line);
        }
        None
    }
}

/// `MetalScaffoldingBlock.updateShape` from below: `bottom` unless the same scaffolding or a
/// sturdy top is under it.
pub(super) fn check(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(block) = lv
        .block_state(pos)
        .and_then(states::id)
        .and_then(block_of)
        .map(|(b, _)| b)
        .filter(|b| BLOCKS.contains(b))
    else {
        return;
    };
    let below = [pos[0], pos[1] - 1, pos[2]];
    let same = lv
        .block_state(below)
        .and_then(states::id)
        .and_then(block_of)
        .is_some_and(|(b, _)| b == block);
    let sturdy = faces::sturdy(lv.level, &*lv.host, below, Dir::Up, Support::Full);
    let bottom = if !same && !sturdy { "true" } else { "false" };
    lv.set_property(pos, "bottom", bottom, update_all());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn scaffolding_has_its_foot_where_nothing_sturdy_is_below() {
        isolated_assembly(
            "glue::decor::scaffolding::tests::scaffolding_has_its_foot_where_nothing_sturdy_is_below",
            || {
                const HIGH: &str =
                    "create:andesite_scaffolding[bottom=false,distance=0,waterlogged=false]";
                const LOW: &str =
                    "create:andesite_scaffolding[bottom=true,distance=0,waterlogged=false]";
                const DEPOT: &str = "create:depot";
                let extra = [(HIGH, 1), (LOW, 0), (DEPOT, 0), ("create:brass_casing", 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| ());
                let depot = s.state(DEPOT);
                s.outlines.insert(depot, [0.0, 0.0, 0.0, 1.0, 0.8125, 1.0]);
                with_test_world(world, || {
                    let (at, below) = ([0, 64, 0], [0, 63, 0]);
                    for (block, bottom) in [
                        (DEPOT, true),
                        ("create:brass_casing", false),
                        (HIGH, false),
                        ("minecraft:air", true),
                    ] {
                        s.place(below, block);
                        s.place(at, HIGH);
                        check(&mut s.level(), at);
                        let after = s.state(if bottom { LOW } else { HIGH });
                        assert_eq!(s.level().block_state(at), Some(after), "{block}");
                    }
                });
            },
        );
    }
}
