//! Clicks on the filter slots of Create's blocks (`ValueSettingsInputHandler.onBlockActivated` on
//! a `FilteringBehaviour`): a click on a slot is the slot's whatever the hands hold, so nothing
//! else happens with the item or the other hand. The block's own click sets the filter; a wrench
//! or a mechanical arm (`canShortInteract`) changes nothing.

use crate::platform::{
    BlockClick, BlockState, ClientHost, Compound, CrosshairTarget, ServerHost, Tag,
};
use create_engine::Block;
use create_engine::board::{FilterClick, filter_click, reaches};
use create_engine::filter_box::{self, Pose};
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;

use super::addon_filters;
use super::values::may_use_value_box;
use crate::glue::decor::HATCH_FILTER;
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

/// The value box under the crosshair, as `ValueBox` draws it and its hover tip tells.
pub(super) struct Looked {
    pub(super) pos: [i32; 3],
    pub(super) pose: Pose,
    pub(super) filled: bool,
    pub(super) tip: Vec<String>,
}

/// `FilteringRenderer.tick`: the filter slot the player looks at, unless they sneak.
pub(super) fn looked_at(host: &dyn ClientHost) -> Option<Looked> {
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    if items::sneaking(host, host.local_player()?) {
        return None;
    }
    let pos = [pos.x, pos.y, pos.z];
    let side = Dir::from_offset(hit.face)?;
    let local = [0, 1, 2].map(|i| hit.point[i] - f64::from(pos[i]));
    let say = |(key, en): (&str, &str)| {
        host.translate(&format!("create.{key}"))
            .unwrap_or_else(|| en.to_owned())
    };
    let (pose, label, filled, amount) = if shop::client_price_hit(host, pos, local) {
        let (pose, filled) = shop::client_price_tag(host, pos)?;
        let label = say(("table_cloth.price_per_order", "Price per Order"));
        (pose, label, filled, filled)
    } else if addon_filters::client_hit(host, pos, hit.face, hit.point) == Some(true) {
        let (pose, label, filled) = addon_filters::client_slot(host, pos, side)?;
        (
            pose,
            label,
            filled,
            logistics::amount::client_shown(host, pos).is_some(),
        )
    } else {
        let level = host.level(host.dimension())?;
        let state = level.block_state(host, pos)?;
        let (block, info) = crate::glue::client_state(host, state)?;
        let flipped = flipped(host, state);
        if !reached(block, &info, flipped, side, Some(local)) {
            return None;
        }
        let pose = filter_box::on_side(block, &info, side)
            .or_else(|| processing::filtering::pose_on(block, &info, flipped, side))?;
        let data = host.block_entity(level, pos).and_then(|e| e.data(host));
        let filled = data.is_some_and(|d| filled(block, &d, side));
        let amount = logistics::amount::client_shown(host, pos).is_some();
        (pose, say(filter_box::label(block)), filled, amount)
    };
    let mut tip = vec![
        label,
        say(if filled {
            CLICK_TO_REPLACE
        } else {
            CLICK_TO_SET
        }),
    ];
    if amount {
        tip.push(say((
            "logistics.filter.hold_to_set_amount",
            "Click and hold for amount",
        )));
    }
    Some(Looked {
        pos,
        pose,
        filled,
        tip,
    })
}

/// `getTip` of a filter or frequency slot.
pub(crate) const CLICK_TO_SET: (&str, &str) =
    ("logistics.filter.click_to_set", "Click with item to set");
pub(crate) const CLICK_TO_REPLACE: (&str, &str) = (
    "logistics.filter.click_to_replace",
    "Click with item to replace",
);

/// Whether the slot on `side` of `block` shows a filter, by its block entity's `data`.
fn filled(block: Block, data: &Compound, side: Dir) -> bool {
    let named =
        |t: Option<&Tag>| matches!(t, Some(Tag::String(s)) if !s.to_string_lossy().is_empty());
    match block {
        Block::BrassTunnel => match data.get(&logistics::tunnel::SIDE_FILTERS.into()) {
            Some(Tag::List(ids)) => named(ids.get(side as usize)),
            _ => false,
        },
        Block::SmartFluidPipe => named(data.get(&fluids::plumbing::FILTER.into())),
        Block::ItemHatch => {
            matches!(data.get(&HATCH_FILTER.into()), Some(Tag::Compound(c)) if !c.is_empty())
        }
        _ => named(data.get(&logistics::FILTER_SHOWN.into())),
    }
}

fn flipped(host: &dyn ClientHost, state: BlockState) -> bool {
    host.block_state_string(state)
        .is_some_and(|s| s.contains("flipped=true"))
}

/// Whether the client takes `click` as a filter slot's.
pub(super) fn client_hit(host: &dyn ClientHost, click: &BlockClick<'_>) -> bool {
    let shown = || {
        let player = host.player(click.player)?;
        let state = host
            .level(host.dimension())?
            .block_state(host, click.pos)
            .filter(|_| may_use_value_box(host, player))?;
        let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(click.pos[i]));
        if shop::client_price_hit(host, click.pos, local) {
            return Some(true);
        }
        let (block, info) = crate::glue::client_state(host, state)?;
        let side = Dir::from_offset(click.hit.face)?;
        let flipped = flipped(host, state);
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
    use super::looked_at;
    use crate::glue::deployer_clicks::{PLAYER, POS, place, run};
    use crate::glue::interaction::TestClient;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::prelude::PlayersHost as _;
    use crate::platform::{
        BlockHit, BlockPos, CrosshairTarget, Hand, HostSide, InteractionResult, TriState,
    };
    use create_engine::kinetics::Dir;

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

    /// Runs `look` as the test `test` on a client with `state` at [`POS`].
    fn looking(test: &str, state: &'static str, look: impl FnOnce(&mut TestClient)) {
        isolated_assembly(test, || {
            let (mut s, world) = TestServer::with_create(&[(state, 0)], &[]);
            crate::glue::world::with_test_world(world, || {
                s.join(PLAYER);
                place(&mut s, POS, state);
                let player = s.player(PLAYER).unwrap();
                look(&mut TestClient {
                    server: s,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                });
            });
        });
    }

    fn aim(c: &mut TestClient, state: &str, side: Dir, at: [f64; 3]) {
        let point = [0, 1, 2].map(|i| f64::from(POS[i]) + at[i]);
        c.target = Some(CrosshairTarget::Block {
            pos: BlockPos::new(POS[0], POS[1], POS[2]),
            state: c.server.state(state),
            hit: BlockHit::new(point, side.offset(), false),
        });
    }

    /// `FilteringRenderer.tick`: the slot looked at, what the tip says of it, and nothing while
    /// the player sneaks.
    #[test]
    fn a_filter_slot_looked_at_says_what_it_is() {
        const PIPE: &str = "create:smart_fluid_pipe[face=wall,facing=south,waterlogged=false]";
        looking(
            "glue::interaction::filter_slots::tests::a_filter_slot_looked_at_says_what_it_is",
            PIPE,
            |c| {
                let (slot, ..) = create_engine::fluids::smart_pipe_filter_slot(
                    create_engine::steam::Face::Wall,
                    Dir::South,
                );
                aim(c, PIPE, Dir::South, slot);
                let seen = looked_at(c).unwrap();
                assert_eq!(seen.tip, ["Fluid Filter", "Click with item to set"]);
                assert!(!seen.filled);
                assert_eq!(super::super::board::hovered_box(c).unwrap().1, seen.tip);
                c.server.sneaking = true;
                assert!(looked_at(c).is_none());
                c.server.sneaking = false;
                aim(c, PIPE, Dir::South, [0.5, 0.1, 1.0]);
                assert!(looked_at(c).is_none());
            },
        );
    }

    /// `LinkRenderer.tick`: which frequency is looked at, sneaking too, though the tip then hides.
    #[test]
    fn a_links_slot_looked_at_says_which_it_is() {
        const LINK: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";
        looking(
            "glue::interaction::filter_slots::tests::a_links_slot_looked_at_says_which_it_is",
            LINK,
            |c| {
                use crate::glue::redstone::client::looked_at;
                let key = ("minecraft:coal".to_owned(), String::new());
                let told = create_engine::link::encode(&[(POS, Dir::Up, key)]);
                let channel = create_engine::link::CHANNEL;
                crate::glue::redstone::client::hear(channel, &told);
                for (first, filled, tip) in [
                    (true, true, ["Frequency #1", "Click with item to replace"]),
                    (false, false, ["Frequency #2", "Click with item to set"]),
                ] {
                    aim(
                        c,
                        LINK,
                        Dir::Up,
                        create_engine::link::slot_offset(Dir::Up, first),
                    );
                    assert_eq!(looked_at(c).unwrap().filled, filled);
                    assert_eq!(super::super::board::hovered_box(c).unwrap().1, tip);
                }
                c.server.sneaking = true;
                assert!(looked_at(c).is_some());
                assert!(super::super::board::hovered_box(c).is_none());
            },
        );
    }
}
