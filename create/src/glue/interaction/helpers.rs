//! Catnip's placement helpers in the world: the click and the ghost's target of the helpers in
//! the engine's table (`create_engine::placement_helpers`), and `PlacementOffset.placeInWorld`
//! for these and for the blocks with rules of their own.

use super::HelperTarget;
use crate::glue::config;
use crate::glue::items::{sneaking, use_one};
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::server::{ServerLevel, is_water_source, with_waterlogged};
use crate::glue::states;
use crate::glue::world::with_world;
use crate::platform::{
    BlockClick, BlockFace, BlockPart, BlockState, ClientHost, Hand, Host, HostBlockStates,
    HostSide, InteractionResult, ItemKey, PlayerRef, Registrar, ServerHost, StatType,
    UseItemOnEvent,
};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::placement_helpers::{Clicked, HELPERS, Helper, helper};
use std::cell::Cell;

type Pos = [i32; 3];

pub(super) fn register(r: &mut dyn Registrar) {
    // A deployer's front trades hands on the same click, which comes after its helper
    // (`processing::clicked`).
    for h in HELPERS.iter().filter(|h| h.on != Block::Deployer) {
        states::block_part(r, h.on, HelperClick);
    }
}

struct HelperClick;

#[crate::platform::sunrise_part]
impl BlockPart for HelperClick {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        match host {
            HostSide::Server(host) => clicked(host, event.state, click),
            HostSide::Client(host) => predict(host, event),
        }
    }
}

fn clicked(
    host: &mut dyn ServerHost,
    _: BlockState,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(host, click)?;
    let dimension = click.dimension.key().id().to_owned();
    self::click(&mut ServerLevel::new(host, &dimension)?, player, click)
}

/// The block of the table `item` places, and its default state. Another mod's cog acting as
/// Create's is one too (`ICogWheel.isDedicatedCogItem`); the rest are Create's own.
fn held(host: &dyn Host, item: ItemKey) -> Option<(BlockState, Block)> {
    let state = host.block_state_default(host.item_block(item)?)?;
    let block = with_world(|w| w.table.get(states::id(state)?).map(|(b, _)| b)).flatten()?;
    let own = block == Block::LargeCogwheel || states::aliased(state).is_none();
    own.then_some((state, block))
}

/// Whether `item` has a helper of the table on some block.
pub(super) fn has_helper(item: &str) -> bool {
    item.strip_prefix("create:")
        .is_some_and(|name| HELPERS.iter().any(|h| h.item.name() == name))
}

/// Whether `player` holds an extendo grip (`singleRangeAttributeModifier`).
fn gripping(host: &dyn Host, player: PlayerRef) -> bool {
    host.living(player.entity()).is_some_and(|l| {
        [Hand::Main, Hand::Off].into_iter().any(|h| {
            l.hand_item(host, h)
                .is_some_and(|s| s.item().name(host) == "create:extendo_grip")
        })
    })
}

/// How far `player`'s helpers follow a line (`PoleHelper.getOffset`).
pub(crate) fn assist_range(lv: &ServerLevel<'_>, player: PlayerRef) -> usize {
    range_of(&*lv.host, player)
}

/// [`assist_range`] by the host alone.
pub(crate) fn range_of(host: &dyn ServerHost, player: PlayerRef) -> usize {
    let most = config::rules().placement_assist_range;
    create_engine::place::assist_range(most, gripping(host, player))
}

/// `getOffset` of `h` clicked at `point` on the block at `pos`: where its block goes and the
/// properties it takes there.
fn offset(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    h: &Helper,
    pos: Pos,
    point: [f64; 3],
) -> Option<HelperTarget> {
    let (_, info) = lv.info(pos)?;
    let own = |p: Pos| {
        let state = lv.block_state(p)?;
        let (block, info) = lv.info(p)?;
        (block == h.on && states::aliased(state).is_none()).then_some(info)
    };
    let [yaw, pitch] = player.entity().rotation(&*lv.host).unwrap_or_default();
    let clicked = Clicked {
        pos,
        info: &info,
        hit: std::array::from_fn(|i| point[i] - f64::from(pos[i]) - 0.5),
        range: assist_range(lv, player),
        nearest: create_engine::place::ordered_by_nearest(yaw, pitch),
    };
    let cog_fits =
        |p: Pos, a: Axis| with_world(|w| w.valid_cog_position(lv.dim, p, true, a)) == Some(true);
    let (at, axis) = h.offset(clicked, own, |p| lv.free(p), cog_fits)?;
    let facts = lv.host.block_states();
    let from = states::as_create(lv.block_state(pos)?)?;
    let mut props = Vec::new();
    for key in h.copies {
        if let Ok(Some(value)) = from.property(&facts, key) {
            props.push((*key, value.to_owned()));
        }
    }
    props.extend(axis.map(|a| ("axis", crate::glue::transmission::axis_name(a).to_owned())));
    Some((at, props))
}

/// The table's target for the ghost: `item` on the block at `pos`, one of Create's own
/// (`getStatePredicate`).
pub(super) fn target(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: Pos,
    point: [f64; 3],
    item: ItemKey,
) -> Option<HelperTarget> {
    let (_, block) = held(&*lv.host, item)?;
    let h = helper(lv.info(pos)?.0, block)?;
    if states::aliased(lv.block_state(pos)?).is_some() {
        return None;
    }
    offset(lv, player, h, pos, point)
}

/// `useItemOn` up to the helper's answer: not sneaking, by a player who may build. None: no
/// helper took the click, or it found no place and lets the click go on.
pub(crate) fn click(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let (default, block) = held(&*lv.host, click.stack?.item())?;
    let h = helper(lv.info(click.pos)?.0, block)?;
    if sneaking(&*lv.host, player) || player.may_build(&*lv.host) != Some(true) {
        return None;
    }
    let Some((at, props)) = offset(lv, player, h, click.pos, click.hit.point) else {
        return h.keeps_click.then_some(InteractionResult::Success);
    };
    let base = if h.places == h.item {
        default
    } else {
        lv.host.block_state_default(states::key(h.places))?
    };
    let facts = lv.host.block_states();
    let state = props
        .iter()
        .fold(base, |s, (k, v)| s.with(&facts, k, v).unwrap_or(s));
    let answer = place_in_world(lv, player, click, at, state);
    Some(if h.keeps_click { kept(answer) } else { answer })
}

/// The answer of a block that takes the click whatever `placeInWorld` answers.
pub(crate) fn kept(answer: InteractionResult) -> InteractionResult {
    if answer == InteractionResult::Pass {
        InteractionResult::Success
    } else {
        answer
    }
}

/// The client's answer without a target: a helper that keeps the click keeps it here too.
fn predict(host: &mut dyn ClientHost, event: &UseItemOnEvent<'_>) -> Option<InteractionResult> {
    let (on, _) = crate::glue::client_state(&*host, event.state)?;
    let item = event.click.stack?.item().name(&*host);
    let player = host.player(event.click.player)?;
    let keeps = HELPERS.iter().any(|h| {
        h.keeps_click && h.on == on && item.strip_prefix("create:") == Some(h.item.name())
    });
    (keeps && !sneaking(&*host, player) && player.may_build(&*host) == Some(true))
        .then_some(InteractionResult::Success)
}

thread_local! {
    static PLACING: Cell<bool> = const { Cell::new(false) };
}

/// Whether the block being placed is a helper's (`getPlacedAgainst() == IPlacementHelper.ID`).
pub(crate) fn placing() -> bool {
    PLACING.get()
}

/// `PlacementOffset.placeInWorld`: `state` at `at`, holding the water there, by `player` as any
/// block they place (other mods may refuse it); its place sound, one used up outside creative.
/// `Fail` when it is refused, `Pass` outside the world border (`mayInteract`). The game goes on to
/// the item's own use after either, as in Java, which may put the block on the face clicked.
pub(crate) fn place_in_world(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    at: Pos,
    state: BlockState,
) -> InteractionResult {
    let (Some(there), Some(stack)) = (lv.block_state(at), click.stack) else {
        return InteractionResult::Fail;
    };
    if let Some([west, north, east, south]) = lv.level.world_border(&*lv.host)
        && !((west..east).contains(&f64::from(at[0])) && (north..south).contains(&f64::from(at[2])))
    {
        return InteractionResult::Pass;
    }
    let water = is_water_source(&*lv.host, there);
    let state = with_waterlogged(&*lv.host, state, water);
    let toward = |d: &Dir| {
        let o = d.offset();
        (0..3).all(|i| o[i] == (at[i] - click.pos[i]).signum())
    };
    let face = match Dir::ALL.into_iter().find(toward) {
        Some(Dir::Down) => BlockFace::Down,
        Some(Dir::North) => BlockFace::North,
        Some(Dir::South) => BlockFace::South,
        Some(Dir::West) => BlockFace::West,
        Some(Dir::East) => BlockFace::East,
        _ => BlockFace::Up,
    };
    let (level, item) = (lv.level, stack.item().name(&*lv.host));
    PLACING.set(true);
    let placed = player.place_block(&mut *lv.host, level, at, state, face, true);
    PLACING.set(false);
    if placed.is_err() || !use_one(&mut *lv.host, player, click.hand) {
        return InteractionResult::Fail;
    }
    player.award_stat(&mut *lv.host, StatType::Used, &item, 1);
    lv.place_sound(at);
    // `setPlacedBy` with the stack before: the placement above has no placer to tell the items.
    let block = with_world(|w| w.table.get(states::id(state)?).map(|(b, _)| b)).flatten();
    if block.is_some_and(crate::glue::stock::shop::is_cloth) {
        crate::glue::stock::shop::placed(lv, player, at, stack);
    }
    crate::glue::copycat::placed(lv, player, at, state);
    InteractionResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::superglue;
    use crate::glue::deployer_clicks::{PLAYER, POS, clear, place, run, run_refused};
    use crate::glue::trains::test_server::{DEPLOYER, POLE_EAST, TestServer};
    use crate::platform::prelude::*;
    use crate::platform::{Compound, GameMode, Tag};

    const SAW: &str = "create:mechanical_saw[axis_along_first=true,facing=north,flipped=true]";
    const COG: &str = "create:large_cogwheel[axis=x]";
    const COG_ALONG: &str = "create:large_cogwheel[axis=z]";
    const DRILL: &str = "create:mechanical_drill[facing=north]";
    const ADDON_DEPLOYER: &str = "addon:deployer[axis_along_first=false,facing=down,finish=bare]";
    const ROLLER_SOUTH: &str = "create:mechanical_roller[facing=south]";
    const GANTRY: &str = "create:gantry_shaft[facing=east,part=start,powered=true]";
    const CONTROLLER: &str = "create:rotation_speed_controller[axis=x]";
    const ENGINE: &str = "create:steam_engine[face=wall,facing=east,waterlogged=false]";
    const SHAFT: &str = "create:shaft[axis=z,waterlogged=false]";
    const POWERED: &str = "create:powered_shaft[axis=z,waterlogged=false]";

    const STATES: &[(&str, u16)] = &[
        (
            "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]",
            0,
        ),
        (SAW, 1),
        (
            "create:mechanical_saw[axis_along_first=false,facing=north,flipped=false]",
            2,
        ),
        (
            "create:mechanical_saw[axis_along_first=true,facing=north,flipped=false]",
            3,
        ),
        (COG, 0),
        (COG_ALONG, 1),
        ("create:mechanical_drill[facing=up]", 0),
        (DRILL, 1),
        (ROLLER_SOUTH, 1),
        (GANTRY, 3),
        (CONTROLLER, 0),
        (ENGINE, 0),
        (SHAFT, 1),
        ("create:powered_shaft[axis=x,waterlogged=false]", 0),
        (POWERED, 1),
    ];
    const ITEMS: &[&str] = &[
        "create:piston_extension_pole",
        "create:gantry_shaft",
        "create:mechanical_roller",
        "create:mechanical_drill",
        "create:mechanical_saw",
        "create:deployer",
        "create:super_glue",
    ];
    /// The state clicked, the item held, where the block goes and its state there.
    const CASES: [(&str, &str, Pos, &str); 8] = [
        (
            POLE_EAST,
            "create:piston_extension_pole",
            [1, 64, 0],
            POLE_EAST,
        ),
        (GANTRY, "create:gantry_shaft", [1, 64, 0], GANTRY),
        (
            ROLLER_SOUTH,
            "create:mechanical_roller",
            [1, 64, 0],
            ROLLER_SOUTH,
        ),
        (DRILL, "create:mechanical_drill", [0, 65, 0], DRILL),
        (SAW, "create:mechanical_saw", [0, 65, 0], SAW),
        (DEPLOYER, "create:deployer", [1, 64, 0], DEPLOYER),
        (CONTROLLER, "create:large_cogwheel", [0, 65, 0], COG_ALONG),
        (ENGINE, "create:shaft", [2, 64, 0], POWERED),
    ];

    /// On top of the block at `POS`, near its east edge.
    const POINT: [f64; 3] = [0.9, 65.0, 0.5];

    /// `PLAYER` clicks the top of the block at `POS`, near its east edge, holding two of `item`.
    fn clicks(s: &mut TestServer, item: &str) -> InteractionResult {
        let stack = s.stack(item, 2);
        // A deployer's comes before the block's own answer (`processing::clicked`).
        s.click(PLAYER, Some(&stack), (POS, Dir::Up, POINT), &[clicked])
    }

    /// The items of `CASES` place their blocks.
    fn give_blocks(s: &mut TestServer) {
        for (_, item, _, want) in CASES {
            let block = if item == "create:shaft" { SHAFT } else { want };
            let (block, item) = (s.state(block).block(), s.stack(item, 1).item());
            s.block_items.push((block, item));
        }
    }

    #[test]
    fn each_helper_puts_its_block_where_the_ghost_is() {
        run(
            "glue::interaction::helpers::tests::each_helper_puts_its_block_where_the_ghost_is",
            STATES,
            ITEMS,
            |s| {
                give_blocks(s);
                for (on, item, at, want) in CASES {
                    place(s, POS, on);
                    s.stats.clear();
                    let key = s.stack(item, 1).item();
                    let player = s.player(PLAYER).unwrap();
                    let (ghost, _) = target(&s.level(), player, POS, POINT, key).expect(on);
                    assert_eq!(ghost, at, "{on}");
                    assert_eq!(clicks(s, item), InteractionResult::Success, "{on}");
                    let there = s.blocks[&at];
                    assert_eq!(s.block_state_string(there).as_deref(), Some(want), "{on}");
                    assert_eq!(s.carried(PLAYER), [(item.to_owned(), 1)], "{on}");
                    assert_eq!(s.stats, [(item.to_owned(), 1)], "{on}");
                    clear(s, at);
                }
            },
        );
    }

    #[test]
    fn a_refused_place_is_left_and_costs_nothing() {
        run_refused(
            "glue::interaction::helpers::tests::a_refused_place_is_left_and_costs_nothing",
            STATES,
            ITEMS,
            |s| {
                give_blocks(s);
                for (on, item, at, _) in CASES {
                    place(s, POS, on);
                    let before = s.blocks.get(&at).copied();
                    let answer = clicks(s, item);
                    assert!(!matches!(answer, InteractionResult::Pass), "{on}");
                    assert_eq!(s.blocks.get(&at).copied(), before, "{on}");
                    assert_eq!(s.carried(PLAYER), [(item.to_owned(), 2)], "{on}");
                }
                assert!(s.stats.is_empty());
            },
        );
    }

    #[test]
    fn outside_the_world_border_a_helper_puts_nothing_down() {
        run(
            "glue::interaction::helpers::tests::outside_the_world_border_a_helper_puts_nothing_down",
            STATES,
            ITEMS,
            |s| {
                give_blocks(s);
                // The place just outside each edge, then just inside.
                let around = |at: Pos, d: f64| {
                    let [x, z] = [at[0], at[2]].map(f64::from);
                    [
                        [-90.0, -90.0, x + d, 90.0],
                        [-90.0, -90.0, 90.0, z + d],
                        [x + 0.5 - d, -90.0, 90.0, 90.0],
                        [-90.0, z + 0.5 - d, 90.0, 90.0],
                    ]
                };
                for (on, item, at, want) in CASES {
                    place(s, POS, on);
                    let before = s.blocks.get(&at).copied();
                    let keeps = [ROLLER_SOUTH, DRILL].contains(&on);
                    let answer = if keeps {
                        InteractionResult::Success
                    } else {
                        InteractionResult::Pass
                    };
                    for border in around(at, 0.0) {
                        s.border = Some(border);
                        assert_eq!(clicks(s, item), answer, "{on} {border:?}");
                        assert_eq!(s.blocks.get(&at).copied(), before, "{on} {border:?}");
                        assert_eq!(s.carried(PLAYER), [(item.to_owned(), 2)], "{on}");
                    }
                    for border in around(at, 0.5) {
                        s.border = Some(border);
                        assert_eq!(clicks(s, item), InteractionResult::Success, "{on}");
                        let there = s.blocks[&at];
                        assert_eq!(s.block_state_string(there).as_deref(), Some(want), "{on}");
                        clear(s, at);
                    }
                }
            },
        );
    }

    /// `setPlacedBy`: the cloth is the player's shop, the copycat takes their off hand's block.
    #[test]
    fn what_a_helper_puts_down_knows_its_placer() {
        const CLOTH: &str = "create:red_table_cloth[entity=false]";
        const SHOP: &str = "create:red_table_cloth[entity=true]";
        const PANEL: &str = "create:copycat_panel[facing=up,waterlogged=false]";
        const AT: Pos = [1, 64, 0];
        fn beside(
            host: &mut dyn ServerHost,
            state: BlockState,
            click: &BlockClick<'_>,
        ) -> Option<InteractionResult> {
            let player = crate::glue::clicker(host, click)?;
            let mut lv = ServerLevel::new(host, "minecraft:overworld")?;
            Some(place_in_world(&mut lv, player, click, AT, state))
        }
        run(
            "glue::interaction::helpers::tests::what_a_helper_puts_down_knows_its_placer",
            &[(CLOTH, 0), (SHOP, 1), (PANEL, 0)],
            &["create:red_table_cloth", "create:copycat_panel"],
            |s| {
                place(s, POS, CLOTH);
                let mut cloth = s.stack("create:red_table_cloth", 2);
                let ticker = Tag::IntArray(vec![0, 64, 9]);
                let request = Compound::from([("TargetPos".into(), ticker)]);
                let request = ("AutoRequest", Some(Tag::Compound(request)));
                crate::glue::items::set_custom(&mut cloth, &[request]);
                s.click(PLAYER, Some(&cloth), (POS, Dir::Up, POINT), &[beside]);
                assert_eq!(s.blocks[&AT], s.state(SHOP));
                assert!(crate::glue::stock::shop::may_paste(0, AT, PLAYER));
                assert!(!crate::glue::stock::shop::may_paste(0, AT, 0xB0B));

                clear(s, AT);
                place(s, POS, PANEL);
                let player = s.player(PLAYER).unwrap();
                let stone = s.stack("minecraft:stone", 3);
                let block = s.state("minecraft:stone").block();
                s.block_items.push((block, stone.item()));
                assert!(crate::glue::items::set_held(
                    s,
                    player,
                    Hand::Off,
                    Some(stone)
                ));
                let panel = s.stack("create:copycat_panel", 2);
                s.click(PLAYER, Some(&panel), (POS, Dir::Up, POINT), &[beside]);
                assert_eq!(s.blocks[&AT], s.state(PANEL));
                assert!(crate::glue::copycat::material_at(0, AT).is_some());
            },
        );
    }

    #[test]
    fn who_sneaks_or_may_not_build_gets_no_help() {
        run(
            "glue::interaction::helpers::tests::who_sneaks_or_may_not_build_gets_no_help",
            STATES,
            ITEMS,
            |s| {
                give_blocks(s);
                for (sneaking, mode) in [(true, GameMode::Survival), (false, GameMode::Adventure)] {
                    s.sneaking = sneaking;
                    s.set_game_mode(PLAYER, mode);
                    for (on, item, at, _) in CASES {
                        place(s, POS, on);
                        let before = s.blocks.get(&at).copied();
                        clicks(s, item);
                        assert_eq!(s.blocks.get(&at).copied(), before, "{on}");
                        assert_eq!(s.carried(PLAYER), [(item.to_owned(), 2)], "{on}");
                    }
                }
            },
        );
    }

    #[test]
    fn a_roller_and_a_drill_keep_a_click_that_fits_nowhere() {
        run(
            "glue::interaction::helpers::tests::a_roller_and_a_drill_keep_a_click_that_fits_nowhere",
            STATES,
            ITEMS,
            |s| {
                give_blocks(s);
                for d in Dir::ALL {
                    let o = d.offset();
                    place(s, [0, 1, 2].map(|i| POS[i] + o[i]), "minecraft:stone");
                }
                for (on, item, ..) in &CASES[..6] {
                    place(s, POS, on);
                    let keeps = [ROLLER_SOUTH, DRILL].contains(on);
                    let want = if keeps {
                        InteractionResult::Success
                    } else {
                        InteractionResult::Pass
                    };
                    assert_eq!(clicks(s, item), want, "{on}");
                    assert_eq!(s.carried(PLAYER), [((*item).to_owned(), 2)], "{on}");
                }
            },
        );
    }

    #[test]
    fn what_a_helper_puts_down_is_not_glued() {
        run(
            "glue::interaction::helpers::tests::what_a_helper_puts_down_is_not_glued",
            STATES,
            ITEMS,
            |s| {
                give_blocks(s);
                // Looking at the side the drill goes on.
                s.standing.push((PLAYER, [0.5, 62.9, -3.0]));
                place(s, POS, "create:mechanical_drill[facing=up]");
                let glue = s.stack("create:super_glue", 1);
                let player = s.player(PLAYER).unwrap();
                assert!(crate::glue::items::set_held(
                    s,
                    player,
                    Hand::Off,
                    Some(glue)
                ));
                let stack = s.stack("create:mechanical_drill", 2);
                let at = (POS, Dir::North, [0.5, 64.5, 0.0]);
                let answer = s.click(PLAYER, Some(&stack), at, &[clicked]);
                assert_eq!(answer, InteractionResult::Success);
                superglue::tick(&mut s.level());
                assert_eq!(with_world(|w| w.dims[0].glue.len()), Some(0));
            },
        );
    }

    #[test]
    fn beside_an_addon_deployer_the_item_places_creates_with_the_same_orientation() {
        use crate::glue::trains::test_server::isolated_assembly;

        isolated_assembly(
            "glue::interaction::helpers::tests::beside_an_addon_deployer_the_item_places_creates_with_the_same_orientation",
            || {
                let east = "create:deployer[axis_along_first=true,facing=east]";
                let addon_east = "addon:deployer[axis_along_first=true,facing=east,finish=bare]";
                let extra = [(east, 1), (ADDON_DEPLOYER, 0), (addon_east, 1)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:deployer", Block::Deployer).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    s.place([0, 64, 1], "minecraft:air");
                    let player = s.player(PLAYER).unwrap();
                    let h = helper(Block::Deployer, Block::Deployer).unwrap();
                    for alias in [ADDON_DEPLOYER, addon_east] {
                        s.place(POS, alias);
                        let (at, props) =
                            offset(&TestServer::level(&mut s), player, h, POS, [0.5, 64.5, 1.0])
                                .unwrap();
                        assert_eq!(at, [0, 64, 1]);
                        let axis = (alias == addon_east).to_string();
                        let facing = if alias == addon_east { "east" } else { "down" };
                        let want = [("facing", facing), ("axis_along_first", &*axis)];
                        assert_eq!(props, want.map(|(k, v)| (k, v.to_owned())));
                    }
                });
            },
        );
    }
}
