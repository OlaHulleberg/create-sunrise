//! Clicks on the filter slots of Create's blocks (`ValueSettingsInputHandler.onBlockActivated` on
//! a `FilteringBehaviour`): a click on a slot is the slot's whatever the hands hold, so nothing
//! else happens with the item or the other hand. The block's own click sets the filter; a wrench
//! or a mechanical arm (`canShortInteract`) changes nothing.

use crate::platform::{BlockClick, ClientHost, ServerHost};
use create_engine::Block;
use create_engine::board::{FilterClick, filter_click, reaches};
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;

use super::values::may_use_value_box;
use crate::glue::names::Named as _;
use crate::glue::stock::shop;
use crate::glue::{contraptions, fluids, items, logistics, processing};

/// Whether a click on `side` of `block`, at `local` in it (None: a fake player's, which needs no
/// aim), is on its filter slot (`isSideActive`, `testHit`).
fn reached(
    block: Block,
    info: &StateInfo,
    flipped: bool,
    side: Dir,
    local: Option<[f64; 3]>,
) -> bool {
    match block {
        Block::Basin | Block::MechanicalSaw | Block::Deployer => reaches(
            processing::filtering::slot_on(block, info, flipped, side),
            local,
        ),
        Block::BrassFunnel | Block::BrassBeltFunnel | Block::SmartChute | Block::BrassTunnel => {
            reaches(logistics::client::filter_slot(block, info, side), local)
        }
        Block::ContentObserver | Block::StockpileSwitch => {
            let slot = info.target.zip(info.facing).and_then(|(target, facing)| {
                let switch = block == Block::StockpileSwitch;
                create_engine::observe::filter_side(target, facing, side, switch)
                    .then(|| create_engine::observe::filter_slot(side))
            });
            reaches(slot, local)
        }
        Block::CreativeCrate => reaches(Some(create_engine::decor::CRATE_SLOT), local),
        Block::TrackObserver => reaches(Some([0.5, 15.5 / 16.0, 0.5]), local),
        Block::SmartFluidPipe => {
            local.is_none_or(|at| fluids::clicks::on_filter_slot(info, [0; 3], at))
        }
        Block::ItemHatch => info.facing.is_some_and(|facing| {
            local.is_none_or(|at| create_engine::decor::hatch_filter_hit(facing, at))
        }),
        Block::ContraptionControls | Block::MechanicalRoller => info.facing.is_some_and(|facing| {
            local.is_none_or(|at| {
                let roller = block == Block::MechanicalRoller;
                contraptions::actors::on_mounted_slot(roller, facing, [0; 3], at)
            })
        }),
        _ => false,
    }
}

/// Whether the client takes `click` as a filter slot's.
pub(super) fn client_hit(host: &dyn ClientHost, click: &BlockClick<'_>) -> bool {
    let shown = || {
        let player = host.player(click.player)?;
        let state = host
            .level(host.dimension())?
            .block_state(host, click.pos)
            .filter(|_| may_use_value_box(host, player))?;
        let flipped = host
            .block_state_string(state)
            .is_some_and(|s| s.contains("flipped=true"));
        let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(click.pos[i]));
        if shop::client_price_hit(host, click.pos, local) {
            return Some(true);
        }
        let (block, info) = crate::glue::client_state(host, state)?;
        let side = Dir::from_offset(click.hit.face)?;
        Some(reached(block, &info, flipped, side, Some(local)))
    };
    shown() == Some(true)
}

/// Whether the server takes `click` before the block sees it: one on a shop's price tag, and one on
/// a filter slot with what `canShortInteract` refuses in the hand.
pub(super) fn taken(host: &mut dyn ServerHost, click: &BlockClick<'_>) -> bool {
    let Some(player) = crate::glue::clicker(&*host, click) else {
        return false;
    };
    let local = crate::glue::aim(&*host, player, click);
    let dimension = click.dimension.key().id().to_owned();
    let Some(mut lv) = crate::glue::server::ServerLevel::new(host, &dimension) else {
        return false;
    };
    if !may_use_value_box(&*lv.host, player) {
        return false;
    }
    if shop::click_price(&mut lv, player, click.pos, local) {
        return true;
    }
    let held = click.stack.map(|s| s.item().name(&*lv.host));
    let engine_held = items::wrench::engine_held(held.as_deref());
    if filter_click(Some([0.0; 3]), None, engine_held) != FilterClick::Keep {
        return false;
    }
    let Some((block, info)) = lv.info(click.pos) else {
        return false;
    };
    let flipped = lv.property(click.pos, "flipped").as_deref() == Some("true");
    Dir::from_offset(click.hit.face).is_some_and(|side| reached(block, &info, flipped, side, local))
}

#[cfg(test)]
mod tests {
    use crate::glue::deployer_clicks::{PLAYER, POS, place, run};
    use crate::glue::trains::test_server::TestServer;
    use crate::platform::{BlockHit, Hand, HostSide, InteractionResult, TriState};

    /// What the client answers a click with `held` in `hand`, at `at` on the south side of
    /// [`POS`]; None: it goes on to the block and the item.
    fn shown(
        s: &mut TestServer,
        held: &str,
        hand: Hand,
        at: [f64; 3],
    ) -> Option<InteractionResult> {
        let stack = s.stack(held, 1);
        s.act(PLAYER, (hand == Hand::Main).then_some(&stack));
        let point = [0, 1, 2].map(|i| f64::from(POS[i]) + at[i]);
        let click = crate::platform::__private::parts_installation::block_click(
            crate::platform::LogicalSide::Client,
            crate::platform::LevelDimension::Overworld,
            POS,
            BlockHit::new(point, [0, 0, 1], false),
            hand,
            Some(&stack),
            (PLAYER, 0),
        );
        let (mut block, mut item) = (TriState::Default, TriState::Default);
        let (mut result, mut cancelled) = (InteractionResult::Pass, false);
        crate::platform::dispatch_right_click_block(
            HostSide::Client(s),
            &click,
            &mut block,
            &mut item,
            &mut result,
            &mut cancelled,
        );
        cancelled.then_some(result)
    }

    /// The client takes every click on a slot, so it neither places nor throws what it holds; one
    /// with an amount board starts the hold whose release sets the filter.
    #[test]
    fn the_client_takes_a_click_on_a_slot() {
        const FUNNEL: &str =
            "create:brass_funnel[extracting=true,facing=south,powered=false,waterlogged=false]";
        const BASIN: &str = "create:basin[facing=down]";
        run(
            "glue::interaction::filter_slots::tests::the_client_takes_a_click_on_a_slot",
            &[(FUNNEL, 0), (BASIN, 0)],
            &["minecraft:coal", "minecraft:egg", "create:wrench"],
            |s| {
                s.me = Some(PLAYER);
                let took = Some(InteractionResult::Success);
                for (block, slot, off, held) in [
                    (
                        FUNNEL,
                        [0.5, 12.2 / 16.0, 8.55 / 16.0],
                        [0.1, 0.1, 0.5],
                        true,
                    ),
                    (BASIN, [0.5, 12.0 / 16.0, 1.0], [0.1, 0.2, 1.0], false),
                ] {
                    place(s, POS, block);
                    for id in ["create:wrench", "create:mechanical_arm"] {
                        assert_eq!(shown(s, id, Hand::Main, slot), took, "{block} {id}");
                        assert!(!super::super::board::holds(), "{block} {id}");
                    }
                    assert_eq!(shown(s, "minecraft:egg", Hand::Off, slot), took, "{block}");
                    super::super::board::reset();
                    assert_eq!(
                        shown(s, "minecraft:coal", Hand::Main, slot),
                        took,
                        "{block}"
                    );
                    assert_eq!(super::super::board::holds(), held, "{block}");
                    super::super::board::reset();
                    assert_eq!(shown(s, "minecraft:coal", Hand::Main, off), None, "{block}");
                }
            },
        );
    }
}
