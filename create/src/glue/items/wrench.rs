//! `WrenchItem.useOn` on an `IWrenchable` Create block: sneaking, `onSneakWrenched` (its drops to
//! the player unless creative, the block gone without drops); else `onWrenched`, turned about the
//! axis of the face clicked, with Create's sounds. Any other block in `create:wrench_pickup`
//! (bars, rails, redstone parts...) is picked up the same way when sneaking
//! (`onItemUseOnOther`); a large wheel's frame cell hands its sneak wrench to the wheel it
//! holds (`WaterWheelStructuralBlock.onSneakWrenched`); the rest are left alone. A block a
//! subsystem wrenches its own way answers first (`Subsystem::wrench_used`: a copycat's
//! material, a pipe's glass, a whistle's size, a belt's casing, a funnel's mode, a cart
//! assembler's rail). What takes the click before the wrench's use is each block's own: a
//! crafter's edge and a deployer's mode (processing's
//! `right_click_block`), a bracket (decor's part), a redstone link (redstone's part).

use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::super::world::with_world;
use super::{give_back, sneaking};
use crate::platform::{
    ClientHost, Flow, HostBlockStates, HostSide, InteractionResult, ItemPart, ItemStack, Registrar,
    RightClickBlockEvent, ServerHost, UseOnEvent,
};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use std::collections::BTreeMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ADDON_WRENCHES: RwLock<Vec<String>> = RwLock::new(Vec::new());
static ATTACHED_WRENCHES: RwLock<Vec<String>> = RwLock::new(Vec::new());
static ANY_ADDON_WRENCH: AtomicBool = AtomicBool::new(false);

pub(super) fn reset_attached() {
    ATTACHED_WRENCHES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

pub(crate) fn register_addon(r: &mut dyn Registrar, item: &str) {
    let mut list = ADDON_WRENCHES.write().unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_owned());
        ANY_ADDON_WRENCH.store(true, Ordering::Relaxed);
    }
    drop(list);
    let mut attached = ATTACHED_WRENCHES.write().unwrap_or_else(|e| e.into_inner());
    if !attached.iter().any(|existing| existing == item) {
        attached.push(item.to_owned());
        drop(attached);
        let key = r.item_key(item);
        r.item_part(key, Wrench);
    }
}

/// Whether `item` is `create:wrench` or a registered addon wrench.
pub(crate) fn is_wrench_id(item: &str) -> bool {
    if item == "create:wrench" {
        return true;
    }
    if !ANY_ADDON_WRENCH.load(Ordering::Relaxed) {
        return false;
    }
    ADDON_WRENCHES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|id| id == item)
}

pub(crate) fn is_wrench_opt(item: Option<&str>) -> bool {
    item.is_some_and(is_wrench_id)
}

/// The item id for engine `block_use` checks, where an addon wrench is Create's wrench.
pub(crate) fn engine_held(item: Option<&str>) -> Option<&str> {
    item.map(|id| {
        if is_wrench_id(id) {
            "create:wrench"
        } else {
            id
        }
    })
}

pub(crate) fn is_wrench_stack(
    host: &dyn crate::platform::Host,
    stack: Option<&crate::platform::ItemStack>,
) -> bool {
    stack.is_some_and(|s| s.item().id(host).is_some_and(is_wrench_id))
}

pub(super) struct Wrench;

#[crate::platform::sunrise_part]
impl ItemPart for Wrench {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => use_on(host, &Use::of(event), true),
            HostSide::Client(host) => predict(host, event.player, event.pos, true),
        }
    }
}

/// A wrench's use on a block.
struct Use<'a> {
    player: u128,
    pos: [i32; 3],
    face: [i32; 3],
    point: [f64; 3],
    stack: &'a ItemStack,
}

impl<'a> Use<'a> {
    fn of(event: &UseOnEvent<'a>) -> Self {
        Use {
            player: event.player,
            pos: event.pos,
            face: event.face,
            point: event.hit.point,
            stack: event.stack,
        }
    }
}

/// Whether `stack` is a wrench where Create asks for the tag alone: `c:tools/wrench`, or one
/// registered as a wrench.
pub(crate) fn is_tagged(host: &dyn crate::platform::Host, stack: &ItemStack) -> bool {
    is_wrench_stack(host, Some(stack))
        || crate::glue::packages::riding::in_item_tag(host, stack, "c:tools/wrench")
}

/// `WrenchEventHandler.useOwnWrenchLogicForCreateBlocks`: another mod's wrench, known by its tag
/// alone, turns and takes Create's blocks before anything else hears the click.
pub(super) fn tagged_click(host: &mut HostSide, event: &mut RightClickBlockEvent<'_>) -> Flow {
    let click = event.click;
    let Some(stack) = click.stack else {
        return Flow::Continue;
    };
    let answer = match host {
        HostSide::Server(host) => {
            if is_wrench_stack(&**host, Some(stack)) || !is_tagged(&**host, stack) {
                return Flow::Continue;
            }
            let wrench = Use {
                player: click.player,
                pos: click.pos,
                face: click.hit.face,
                point: click.hit.point,
                stack,
            };
            use_on(&mut **host, &wrench, false)
        }
        HostSide::Client(host) => {
            if is_wrench_stack(&**host, Some(stack)) || !is_tagged(&**host, stack) {
                return Flow::Continue;
            }
            predict(&mut **host, click.player, click.pos, false)
        }
    };
    let Some(answer) = answer else {
        return Flow::Continue;
    };
    *event.cancellation_result = answer;
    Flow::Cancel
}

/// The client's answer, as the server's will be: `IWrenchable`'s `SUCCESS` on a Create block,
/// for a player who may build. `others`: blocks in `create:wrench_pickup` too.
fn predict(
    host: &mut dyn ClientHost,
    player: u128,
    pos: [i32; 3],
    others: bool,
) -> Option<InteractionResult> {
    let player = host.player(player)?;
    if player.may_build(&*host) != Some(true) {
        return None;
    }
    let state = host.level(host.dimension())?.block_state(&*host, pos)?;
    if is_addon_bogey(&*host, state) {
        return Some(InteractionResult::Success);
    }
    let (block, _) = super::super::client_state(&*host, state)?;
    if !create_engine::wrench::wrenchable(block.name()) {
        return (others && sneaking(&*host, player) && pickup(&*host, state))
            .then_some(InteractionResult::Success);
    }
    let back = sneaking(&*host, player);
    Some(if create_engine::wrench::refuses(block.name()) && !back {
        InteractionResult::Fail
    } else if !back && held_by_head(&*host, block, state) {
        InteractionResult::Pass
    } else {
        InteractionResult::Success
    })
}

/// Whether `state` is another mod's bogey (`AbstractBogeyBlock` is an `IWrenchable`).
fn is_addon_bogey(host: &dyn crate::platform::Host, state: crate::platform::BlockState) -> bool {
    (host.block_state_string(state))
        .is_some_and(|text| crate::glue::trains::bogeys::is_registered_id(states::split(&text).0))
}

/// `MechanicalPistonBlock.onWrenched` answering PASS: the piston's head is out.
pub(super) fn held_by_head(
    host: &dyn crate::platform::Host,
    block: Block,
    state: crate::platform::BlockState,
) -> bool {
    let text = host.block_state_string(state);
    let piston = text.as_deref().and_then(|t| {
        let props = states::split(t).1;
        props.iter().find(|(k, _)| *k == "state").map(|(_, v)| *v)
    });
    create_engine::wrench::held_by_head(block.name(), piston)
}

/// The use itself. `others`: a block in `create:wrench_pickup` is taken too.
fn use_on(host: &mut dyn ServerHost, event: &Use<'_>, others: bool) -> Option<InteractionResult> {
    let player = crate::glue::player_of(&*host, event.player)?;
    // `if (player == null || !player.mayBuild()) return super.useOn(context)`.
    if player.may_build(&*host) != Some(true) {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let pos = event.pos;
    let id = lv.block(pos);
    let block = (id != 0)
        .then(|| with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten())
        .flatten()
        .filter(|b| create_engine::wrench::wrenchable(b.name()));
    let back = sneaking(&*lv.host, player);
    let Some(block) = block else {
        // `onItemUseOnOther`: any block in `create:wrench_pickup`, sneaking.
        let state = lv.block_state(pos)?;
        // `IWrenchable` on a bogey, which turns only Create's own.
        if is_addon_bogey(&*lv.host, state) {
            if back && !refused(&mut lv, player, pos) {
                remove(&mut lv, player, pos, event.stack);
            }
            return Some(InteractionResult::Success);
        }
        if !others || !back || !pickup(&*lv.host, state) {
            return None;
        }
        remove(&mut lv, player, pos, event.stack);
        return Some(InteractionResult::Success);
    };
    let clicked = Dir::from_offset(event.face)?;
    for s in super::super::SUBSYSTEMS {
        if s.wrench_used(&mut lv, player, pos, block, clicked, event.point, back) {
            return Some(InteractionResult::Success);
        }
    }
    if back {
        // `IWrenchable.onSneakWrenched` on the block clicked: a large wheel's frame cell takes
        // the wheel it holds (`WaterWheelStructuralBlock.onSneakWrenched`), the frame going
        // through its own shape updates.
        let target = with_world(|w| w.sneak_wrenched(lv.dim, pos, id)).unwrap_or(pos);
        if !refused(&mut lv, player, target)
            && remove(&mut lv, player, target, event.stack)
            && block == Block::Track
            && !super::creative(&*lv.host, player)
        {
            crate::glue::trains::tracks::give_curves_of(&mut lv, player, target);
        }
        return Some(InteractionResult::Success);
    }
    Some(wrenched(&mut lv, pos, block, clicked))
}

/// `IWrenchable.onWrenched` of `block` at `pos`, clicked on its face `clicked`.
fn wrenched(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    clicked: Dir,
) -> InteractionResult {
    if create_engine::wrench::refuses(block.name()) {
        return InteractionResult::Fail;
    }
    // `LargeWaterWheelBlock.onWrenched` and `WaterWheelStructuralBlock.onWrenched`: PASS.
    if !create_engine::wrench::turns(block.name()) {
        return InteractionResult::Pass;
    }
    if lv
        .block_state(pos)
        .is_some_and(|state| held_by_head(&*lv.host, block, state))
    {
        return InteractionResult::Pass;
    }
    let facing = crate::glue::contraptions::create_info(lv.block(pos)).and_then(|(_, i)| i.facing);
    if let Some(next) = turned(lv, pos, block, clicked) {
        // IWrenchable.updateAfterWrenched fits the rotated state before switching it.
        let Ok(next) = lv
            .level
            .update_from_neighbour_shapes(&mut *lv.host, pos, next)
        else {
            return InteractionResult::Pass;
        };
        if !switch_state(lv, pos, next) {
            return InteractionResult::Pass;
        }
        rotate_sound(lv, pos);
        if matches!(block, Block::RedstoneContact | Block::ElevatorContact) {
            crate::glue::contraptions::contact_wrenched(lv, pos);
        }
        if block == Block::RoseQuartzLamp {
            crate::glue::redstone::lamp_wrenched(lv, pos);
        }
    }
    if let Some(facing) = facing {
        crate::glue::contraptions::bearing_wrenched(lv, pos, block, facing);
        crate::glue::contraptions::log::publish_landed(lv);
    }
    InteractionResult::Success
}

/// `KineticBlockEntity.switchToBlockState`, shared by block interactions and wrench overrides.
/// The engine detaches the block's kinetics before the write, as Java does: the block-changed
/// hook would otherwise see the new state. False when the world refused the write.
#[must_use]
pub(crate) fn switch_state(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    next: crate::platform::BlockState,
) -> bool {
    if lv.block_state(pos) == Some(next) {
        return true;
    }
    if let Some(id) = states::id(next) {
        with_world(|w| w.switching_block_state(lv.dim, pos, id));
    }
    lv.set_state(pos, next, update_all())
}

/// Switch one property through `KineticBlockEntity.switchToBlockState`. False when the block
/// has no such property or value, or the world refused the write.
#[must_use]
pub(crate) fn switch_property(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    key: &str,
    value: &str,
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    let Ok(next) = state.with(&lv.host.block_states(), key, value) else {
        return false;
    };
    switch_state(lv, pos, next)
}

/// `IWrenchable.playRotateSound`: `WRENCH_ROTATE` (the wooden trapdoor's close at .25 and 1.25
/// times) at a pitch of `nextFloat() + .5`.
pub(crate) fn rotate_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let pitch = random(lv) + 0.5;
    sound(lv, &create_engine::sound::WRENCH_ROTATE, pos, pitch);
}

/// Whether `state` is in `create:wrench_pickup` (`WrenchItem.canWrenchPickup`).
fn pickup(host: &dyn crate::platform::Host, state: crate::platform::BlockState) -> bool {
    crate::glue::block_in_tag(host.tags(), state.block(), "create:wrench_pickup") == Some(true)
}

thread_local! {
    static ASKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TURNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether `break_block` is told of a wrench's question ([`refused`]): Create's blocks, which hear
/// a player's own break through it (`playerWillDestroy`, `onDestroyedByPlayer`), don't hear that
/// one.
pub(crate) fn asking() -> bool {
    ASKING.get()
}

/// `IWrenchable.onSneakWrenched`'s `BreakEvent`: whether another mod or the game keeps `player`
/// from taking the block at `pos`.
pub(crate) fn refused(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
) -> bool {
    ASKING.set(true);
    let canceled = player.break_canceled(&mut *lv.host, pos);
    ASKING.set(false);
    canceled == Some(true)
}

/// [`refused`] for a turn: the block stays, so neither a wand of symmetry nor an extendo grip
/// hears a break ([`turning`]).
pub(crate) fn turn_refused(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
) -> bool {
    TURNING.set(true);
    let refused = refused(lv, player, pos);
    TURNING.set(false);
    refused
}

/// Whether `break_block` is told of a turn's question.
pub(crate) fn turning() -> bool {
    TURNING.get()
}

/// `onSneakWrenched` and `onItemUseOnOther`: `Block.getDrops` with the wrench, back into the
/// inventory outside creative once the block went, `destroyBlock(pos, false)`, then
/// `WRENCH_REMOVE` (an item pickup and a netherite block's hit, each at .25 and .75 times) at a
/// pitch of `nextFloat() * .5 + .5`. Whether the block went.
fn remove(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    wrench: &crate::platform::ItemStack,
) -> bool {
    let drops = if super::creative(&*lv.host, player) {
        Vec::new()
    } else {
        crate::glue::drops::of_block(lv, pos, wrench, player)
    };
    if !lv.destroy_block(pos, false) {
        return false;
    }
    for d in drops {
        give_back(lv.host, player, d);
    }
    remove_sound(lv, pos);
    true
}

/// `IWrenchable.playRemoveSound`.
pub(crate) fn remove_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let pitch = random(lv) * 0.5 + 0.5;
    sound(lv, &create_engine::sound::WRENCH_REMOVE, pos, pitch);
}

/// `Create.RANDOM.nextFloat()`, from the level's random.
fn random(lv: &mut ServerLevel<'_>) -> f32 {
    lv.level
        .with_random(&mut *lv.host, |r| r.next_float())
        .unwrap_or(0.5)
}

fn sound(
    lv: &mut ServerLevel<'_>,
    entry: &[create_engine::sound::Played],
    pos: [i32; 3],
    pitch: f32,
) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    let source = crate::platform::SoundSource::Blocks;
    crate::glue::processing::play_entry(&mut *lv.host, lv.level, at, source, entry, 1.0, pitch);
}

/// `IWrenchable.getRotatedBlockState`: the state at `pos`, of `block` (Create's, or the one
/// another mod's block acts as), turned about the clicked face's axis, or None when it doesn't
/// turn.
fn turned(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    clicked: Dir,
) -> Option<crate::platform::BlockState> {
    let state = lv.block_state(pos)?;
    let text = lv.host.block_state_string(state)?;
    let (name, own) = states::split(&text);
    if let Some(next) = name
        .strip_prefix("create:")
        .and_then(create_engine::wrench::next_bogey)
    {
        let next = lv.host.block_state_id(&format!("create:{next}"))?;
        return super::super::trains::with_props(&*lv.host, next, &own);
    }
    let props: BTreeMap<String, String> = own
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let facts = lv.host.block_states();
    if create_engine::wrench::faces_nowhere(block.name()) {
        return None;
    }
    // A `facing` that never points up is a horizontal one (HORIZONTAL_FACING).
    let horizontal = create_engine::wrench::faces_sideways(block.name())
        || props.contains_key("facing") && state.with(&facts, "facing", "up").is_err();
    let turned = match block {
        // `PumpBlock.getRotatedBlockState`: a pump turns around, whichever face is clicked, and
        // so does another mod's pump acting as Create's (a class extending `PumpBlock`).
        Block::MechanicalPump => create_engine::wrench::reversed(&props),
        Block::RoseQuartzLamp => create_engine::wrench::switched(&props),
        Block::ItemVault => create_engine::wrench::turned_vault(&props, clicked),
        Block::MechanicalSaw => create_engine::wrench::turned_saw(&props, clicked),
        Block::ContentObserver | Block::StockpileSwitch if clicked.axis() != Axis::Y => {
            create_engine::wrench::directed(&props, clicked)
        }
        _ => create_engine::wrench::rotated(&props, horizontal, clicked),
    };
    if turned == props {
        return None;
    }
    let mut next = state;
    for (k, v) in &turned {
        next = next.with(&facts, k, v).ok()?;
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn a_wrenched_bogey_changes_size_and_keeps_its_axis() {
        const BOGEYS: [[&str; 2]; 4] = [
            [
                "create:small_bogey[axis=x,waterlogged=false]",
                "create:large_bogey[axis=x,waterlogged=false]",
            ],
            [
                "create:small_bogey[axis=x,waterlogged=true]",
                "create:large_bogey[axis=x,waterlogged=true]",
            ],
            [
                "create:small_bogey[axis=z,waterlogged=false]",
                "create:large_bogey[axis=z,waterlogged=false]",
            ],
            [
                "create:small_bogey[axis=z,waterlogged=true]",
                "create:large_bogey[axis=z,waterlogged=true]",
            ],
        ];
        isolated_assembly(
            "glue::items::wrench::tests::a_wrenched_bogey_changes_size_and_keeps_its_axis",
            || {
                let extra: Vec<_> = (0..4)
                    .flat_map(|i| BOGEYS[i].map(|b| (b, i as u16)))
                    .collect();
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    for (from, to) in BOGEYS.into_iter().flat_map(|[s, l]| [(s, l), (l, s)]) {
                        s.place([0, 64, 0], from);
                        let block = if from.starts_with("create:small_bogey") {
                            Block::SmallBogey
                        } else {
                            Block::LargeBogey
                        };
                        for clicked in Dir::ALL {
                            let lv = s.level();
                            let next = turned(&lv, [0, 64, 0], block, clicked).unwrap();
                            assert_eq!(lv.host.block_state_string(next).as_deref(), Some(to));
                        }
                    }
                });
            },
        );
    }

    const AT: [i32; 3] = [10, 65, 20];
    /// Up first, the ordinal the test server has `BEARING_UP` at.
    const FACINGS: [&str; 6] = ["up", "down", "east", "north", "south", "west"];

    /// A wrench on the side of a running bearing facing up, then on one's own face (which leaves
    /// its state): where the two stones it had turned a quarter stand after each.
    fn stones_after_a_wrench(kind: &'static str, block: Block, stones: [[i32; 3]; 2]) {
        use crate::glue::contraptions::num;
        use crate::glue::trains::test_server::STONE;
        use create_engine::world::{BearingKind, Windmill};

        let states = FACINGS.map(|f| &*format!("create:{kind}[facing={f}]").leak());
        let extra: Vec<_> = states.iter().zip(0..).map(|(s, i)| (*s, i)).collect();
        let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
        with_test_world(world, || {
            for clicked in [Dir::North, Dir::Up] {
                let up = s.state(states[0]);
                let stone_state = s.state(STONE);
                let stone = num(stone_state);
                s.place(AT, states[0]);
                with_world(|w| {
                    w.apply_block_change(0, AT, 0, num(up), false);
                    let blocks = vec![([0, 1, 0], stone), ([1, 1, 0], stone)];
                    if block == Block::ClockworkBearing {
                        w.dims[0].lifts.clocks.insert(
                            AT,
                            create_engine::lifts::RunningClock {
                                clock: create_engine::clock::Clock {
                                    hour: 90.0,
                                    ..Default::default()
                                },
                                facing: Dir::Up,
                                rpm: 16.0,
                                hour: blocks,
                                minute: None,
                            },
                        );
                        return;
                    }
                    let turning = Windmill {
                        extras: Default::default(),
                        blocks,
                        sails: 0,
                        clockwise: true,
                        kind: if block == Block::WindmillBearing {
                            BearingKind::Windmill
                        } else {
                            BearingKind::Mechanical
                        },
                        turn: create_engine::bearing::Turn {
                            angle: 90.0,
                            since: 0,
                            rpm: 16.0,
                            limit: None,
                        },
                        stalled: false,
                        hinge: None,
                    };
                    w.dims[0].windmills.insert(AT, turning);
                });
                let mut lv = s.level();
                let answer = wrenched(&mut lv, AT, block, clicked);
                assert!(matches!(answer, InteractionResult::Success));
                assert_eq!(lv.block_state(AT) == Some(up), clicked == Dir::Up);
                for p in stones {
                    let p = std::array::from_fn(|i| AT[i] + p[i]);
                    assert_eq!(
                        lv.block_state(p),
                        Some(stone_state),
                        "{kind} {clicked:?} {p:?}"
                    );
                    assert!(lv.destroy_block(p, false));
                }
                let running = with_world(|w| {
                    let d = &w.dims[0];
                    d.windmills.contains_key(&AT) || d.lifts.clocks.contains_key(&AT)
                });
                assert_eq!(running, Some(false));
            }
        });
    }

    /// `BearingBlock.onWrenched`: turned about the axis it assembled on, not its new one.
    #[test]
    fn a_wrenched_bearing_puts_its_structure_back() {
        isolated_assembly(
            "glue::items::wrench::tests::a_wrenched_bearing_puts_its_structure_back",
            || {
                stones_after_a_wrench(
                    "mechanical_bearing",
                    Block::MechanicalBearing,
                    [[0, 1, 0], [0, 1, -1]],
                );
            },
        );
    }

    #[test]
    fn a_wrenched_windmill_bearing_puts_its_sails_back() {
        isolated_assembly(
            "glue::items::wrench::tests::a_wrenched_windmill_bearing_puts_its_sails_back",
            || {
                stones_after_a_wrench(
                    "windmill_bearing",
                    Block::WindmillBearing,
                    [[0, 1, 0], [1, 1, 0]],
                );
            },
        );
    }

    #[test]
    fn a_wrenched_clockwork_bearing_puts_its_hands_back() {
        isolated_assembly(
            "glue::items::wrench::tests::a_wrenched_clockwork_bearing_puts_its_hands_back",
            || {
                stones_after_a_wrench(
                    "clockwork_bearing",
                    Block::ClockworkBearing,
                    [[0, 1, 0], [1, 1, 0]],
                );
            },
        );
    }

    #[test]
    fn a_wrench_turns_only_a_retracted_piston() {
        use crate::glue::trains::test_server::{
            PISTON_EAST, PISTON_EAST_EXTENDED, PISTON_EAST_MOVING,
        };
        const SOUTH: &str =
            "create:mechanical_piston[axis_along_first=false,facing=south,state=retracted]";
        // Facing up (so its `facing` is no horizontal one), and between the turn's two properties.
        const OTHERS: [&str; 2] = [
            "create:mechanical_piston[axis_along_first=true,facing=up,state=retracted]",
            "create:mechanical_piston[axis_along_first=false,facing=east,state=retracted]",
        ];
        isolated_assembly(
            "glue::items::wrench::tests::a_wrench_turns_only_a_retracted_piston",
            || {
                let (mut s, world) = {
                    let extra = [(SOUTH, 3), (OTHERS[0], 4), (OTHERS[1], 5)];
                    TestServer::with_extra_states(&[], &extra, |_| {})
                };
                with_test_world(world, || {
                    let piston = Block::MechanicalPiston;
                    for out in [PISTON_EAST_MOVING, PISTON_EAST_EXTENDED] {
                        s.place(AT, out);
                        let state = s.state(out);
                        let mut lv = s.level();
                        let answer = wrenched(&mut lv, AT, piston, Dir::Up);
                        assert!(matches!(answer, InteractionResult::Pass), "{out}");
                        assert_eq!(lv.block_state(AT), Some(state));
                    }
                    s.place(AT, PISTON_EAST);
                    let south = s.state(SOUTH);
                    let mut lv = s.level();
                    let answer = wrenched(&mut lv, AT, piston, Dir::Up);
                    assert!(matches!(answer, InteractionResult::Success));
                    assert_eq!(lv.block_state(AT), Some(south));
                });
            },
        );
    }

    /// A pump's properties.
    const PUMP: crate::glue::states::tests::Props = &[
        ("facing", &["up", "down", "north", "south", "west", "east"]),
        ("waterlogged", &["false", "true"]),
    ];

    fn copper_pump(r: &mut dyn crate::platform::Registrar) {
        assert_eq!(
            states::add_alias(r, "mymod:copper_pump", Block::MechanicalPump),
            Ok(())
        );
    }

    /// `PumpBlock.getRotatedBlockState`: the wrench turns a pump around whichever face is
    /// clicked, and another mod's pump acting as Create's (a subclass) too, keeping its block and
    /// its own properties.
    #[test]
    fn the_wrench_turns_a_pump_around_whichever_face_is_clicked_another_mod_s_too() {
        use crate::glue::states::tests::every_state;
        isolated_assembly(
            "glue::items::wrench::tests::the_wrench_turns_a_pump_around_whichever_face_is_clicked_another_mod_s_too",
            || {
                let mut extra = every_state("create:mechanical_pump", PUMP, &[]);
                extra.extend(every_state(
                    "mymod:copper_pump",
                    PUMP,
                    &[("finish", "bare")],
                ));
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, copper_pump);
                with_test_world(world, || {
                    for (pump, back) in [
                        (
                            "create:mechanical_pump[facing=north,waterlogged=false]",
                            "create:mechanical_pump[facing=south,waterlogged=false]",
                        ),
                        (
                            "mymod:copper_pump[facing=north,waterlogged=false,finish=bare]",
                            "mymod:copper_pump[facing=south,waterlogged=false,finish=bare]",
                        ),
                    ] {
                        let pos = [0, 64, 0];
                        s.place(pos, pump);
                        for clicked in Dir::ALL {
                            let lv = s.level();
                            let turned = turned(&lv, pos, Block::MechanicalPump, clicked);
                            assert_eq!(turned, Some(s.state(back)), "{pump} on {clicked:?}");
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn addon_wrench_registration_validates_attaches_and_rotates_blocks() {
        use crate::api::wrench::{WrenchError, is_wrench, is_wrench_stack, register_wrench};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::items::wrench::tests::addon_wrench_registration_validates_attaches_and_rotates_blocks",
            || {
                let extra = [
                    ("create:mechanical_pump[facing=north,waterlogged=false]", 0),
                    ("create:mechanical_pump[facing=south,waterlogged=false]", 1),
                ];
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &extra,
                    &["mymod:brass_wrench", "minecraft:stick"],
                    |r| {
                        assert_eq!(
                            register_wrench(r, "bad"),
                            Err(WrenchError::InvalidId { id: "bad".into() })
                        );
                        assert_eq!(
                            register_wrench(r, "create:wrench"),
                            Err(WrenchError::ReservedNamespace {
                                item: "create:wrench".into()
                            })
                        );
                        assert_eq!(
                            register_wrench(r, "minecraft:stick"),
                            Err(WrenchError::ReservedNamespace {
                                item: "minecraft:stick".into()
                            })
                        );
                        assert_eq!(register_wrench(r, "mymod:brass_wrench"), Ok(()));
                        // Re-registration in the same pass is a no-op.
                        assert_eq!(register_wrench(r, "mymod:brass_wrench"), Ok(()));
                    },
                );
                assert!(is_wrench("create:wrench"));
                assert!(is_wrench("mymod:brass_wrench"));
                assert!(!is_wrench("mymod:other_tool"));
                let wrench_stack = s.stack("mymod:brass_wrench", 1);
                let stick_stack = s.stack("minecraft:stick", 1);
                assert!(is_wrench_stack(&s, &wrench_stack));
                assert!(!is_wrench_stack(&s, &stick_stack));
                assert_eq!(
                    engine_held(Some("mymod:brass_wrench")),
                    Some("create:wrench")
                );
                assert_eq!(
                    engine_held(Some("minecraft:stick")),
                    Some("minecraft:stick")
                );
                assert_eq!(engine_held(None), None);
                with_test_world(world, || {
                    const PLAYER: u128 = 0x77;
                    const PUMP: &str = "create:mechanical_pump[facing=north,waterlogged=false]";
                    const PUMP_TURNED: &str =
                        "create:mechanical_pump[facing=south,waterlogged=false]";
                    let pos = [0, 64, 0];
                    s.join(PLAYER);
                    s.place(pos, PUMP);
                    let mut result = None;
                    s.act(PLAYER, Some(&wrench_stack));
                    crate::platform::dispatch_use_on(
                        crate::platform::HostSide::Server(&mut s),
                        crate::platform::__private::UseOnCall {
                            stack: &wrench_stack,
                            pos,
                            face: [0, 1, 0],
                            hand: crate::platform::Hand::Main,
                            hit: crate::platform::BlockHit::new([0.5, 65.0, 0.5], [0, 1, 0], false),
                            player: PLAYER,
                            player_entity_id: 0,
                            result: &mut result,
                        },
                    );
                    assert_eq!(result, Some(crate::platform::InteractionResult::Success));
                    assert_eq!(s.level().block_state(pos), Some(s.state(PUMP_TURNED)));

                    // A plain item wrapped by a mod that isn't a wrench doesn't turn it.
                    s.place(pos, PUMP);
                    let mut result = None;
                    s.act(PLAYER, Some(&stick_stack));
                    crate::platform::dispatch_use_on(
                        crate::platform::HostSide::Server(&mut s),
                        crate::platform::__private::UseOnCall {
                            stack: &stick_stack,
                            pos,
                            face: [0, 1, 0],
                            hand: crate::platform::Hand::Main,
                            hit: crate::platform::BlockHit::new([0.5, 65.0, 0.5], [0, 1, 0], false),
                            player: PLAYER,
                            player_entity_id: 0,
                            result: &mut result,
                        },
                    );
                    assert_eq!(result, None);
                    assert_eq!(s.level().block_state(pos), Some(s.state(PUMP)));
                });
            },
        );
    }

    /// `onSneakWrenched` returns before it gives or breaks anything once the `BreakEvent` is
    /// cancelled, and what it took is given once.
    #[test]
    fn a_wrench_gives_a_block_s_drops_once_and_none_of_a_refused_one() {
        use crate::glue::deployer_clicks::{PLAYER, POS, clear, place, run};
        use crate::glue::trains::test_server::BELT_END;
        use crate::platform::GameMode;
        run(
            "glue::items::wrench::tests::a_wrench_gives_a_block_s_drops_once_and_none_of_a_refused_one",
            &[],
            &[],
            |s| {
                let wrench = s.stack("create:wrench", 1);
                for (mode, refused, given) in [
                    (GameMode::Survival, true, 0),
                    (GameMode::Survival, false, 2),
                    (GameMode::Creative, false, 0),
                ] {
                    s.empty(PLAYER);
                    s.act(PLAYER, None);
                    s.set_game_mode(PLAYER, mode);
                    s.refuse.clear();
                    clear(s, POS);
                    place(s, POS, BELT_END);
                    if refused {
                        s.refuse.insert(POS);
                    }
                    let player = crate::platform::prelude::ServicesServerHost::players(s)
                        .acting_player()
                        .unwrap();
                    let mut lv = s.level();
                    assert_eq!(super::refused(&mut lv, player, POS), refused);
                    remove(&mut lv, player, POS, &wrench);
                    let mut got = s.carried(PLAYER);
                    got.sort();
                    let want = [("create:belt_connector", 1), ("create:shaft", 1)]
                        .map(|(id, n)| (id.to_owned(), n));
                    assert_eq!(got, want[..given], "{mode:?}, refused {refused}");
                    assert_eq!(s.blocks[&POS] == s.state(BELT_END), refused);
                }
            },
        );
    }

    /// Another mod cancels the `BreakEvent`: the block stays and nothing is given, in creative too.
    #[test]
    fn a_wrench_takes_no_block_another_mod_keeps() {
        use crate::glue::deployer_clicks::{PLAYER, POS, clear, place, run_refused, sneak_wrench};
        use crate::glue::trains::test_server::BELT_END;
        use crate::platform::GameMode;
        const NAME: &str = "glue::items::wrench::tests::a_wrench_takes_no_block_another_mod_keeps";
        let wrenched = |s: &mut TestServer, mode| {
            s.empty(PLAYER);
            place(s, POS, BELT_END);
            s.act(PLAYER, None);
            s.set_game_mode(PLAYER, mode);
            sneak_wrench(s, PLAYER);
            let given = s
                .carried(PLAYER)
                .iter()
                .filter(|c| c.0 != "create:wrench")
                .count();
            (s.blocks[&POS] == s.state(BELT_END), given)
        };
        run_refused(NAME, &[], &[], |s| {
            assert_eq!(wrenched(s, GameMode::Survival), (true, 0));
            clear(s, POS);
            assert_eq!(wrenched(s, GameMode::Creative), (true, 0));
        });
    }
}
