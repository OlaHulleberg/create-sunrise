//! Shafts and cogs in a player's hands: casings put on them (`EncasableBlock.tryEncase`) and
//! taken off with the wrench (`onSneakWrenched`), an encased cog's shaft ends toggled with the
//! wrench (`EncasedCogwheelBlock.onWrenched`), a metal girder around a shaft
//! (`ShaftBlock.useItemOn`), and the placement helpers that put a shaft or cog clicked on a
//! shaft or cog next to it: the shaft line extended (`ShaftBlock.PlacementHelper`) and cogs
//! meshing beside or diagonally (`CogwheelBlockItem`'s `SmallCogHelper`, `LargeCogHelper`,
//! `DiagonalCogHelper`). The helpers' ghost preview is client drawing Create does every frame;
//! it is left out. Also the wrench on chain drives (`ChainDriveBlock`'s turn, about the chain
//! in one, and `updateAfterWrenched`) and on sequenced gearshifts (`onWrenched`), and a
//! horizontal gearbox picked as the
//! vertical gearbox (`getCloneItemStack`).
//!
//! A casing taken off shows its break particles and sound as `levelEvent(2001)` does (rebuilt
//! from particles and the sound, `ServerLevel::destroy_effect`). Encased blocks' casings join
//! only the same block in the same state, not the other blocks of their casing
//! (`CasingConnectivity`), see `API_GAPS.md`.

use super::items::sneaking;
use super::server::{ServerLevel, update_all};
use super::states;
use super::world::with_world;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockClick, BlockState, HostBlockStates, HostSide, InteractionResult, ItemKey,
    OnItemUseFirstEvent, PlayerRef, Registrar, SoundSource, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::place;

/// Attaches the clicks to shafts and cogs, and `CogwheelBlockItem.onItemUseFirst` to both cog
/// items.
pub fn register(r: &mut dyn Registrar) {
    for block in [
        Block::Shaft,
        Block::PoweredShaft,
        Block::Cogwheel,
        Block::LargeCogwheel,
    ] {
        states::block_part(r, block, Clicked);
    }
    super::chain_drives::register(r);
    let cog = r.item_key("create:cogwheel");
    r.item_part(cog, CogItem(false));
    let large = r.item_key("create:large_cogwheel");
    r.item_part(large, CogItem(true));
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

fn add(p: [i32; 3], d: Dir) -> [i32; 3] {
    let o = d.offset();
    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
}

/// `ShaftBlock.pickCorrectShaftType` for `shaft`, a shaft along `axis` going to `pos`: whether
/// it goes as Create's powered shaft, an engine two blocks off pointing at it
/// (`PoweredShaftBlock.stillValid`). `SteamEngineBlock.isShaftValid` takes Create's own shaft
/// only, so another mod's shaft acting as it (`create::api::blocks::acts_as`) goes as itself.
pub(crate) fn goes_powered(
    shaft: BlockState,
    pos: [i32; 3],
    axis: Axis,
    engine_at: impl Fn([i32; 3]) -> Option<Dir>,
) -> bool {
    states::aliased(shaft).is_none()
        && create_engine::steam::shaft_for_placement(pos, axis, engine_at) == Block::PoweredShaft
}

/// The default state of `block` with `props` set.
fn state_of(
    host: &dyn crate::platform::Host,
    block: Block,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    let facts = host.block_states();
    props.iter().try_fold(
        host.block_state_default(states::key(block))?,
        |s, (k, v)| s.with(&facts, k, v).ok(),
    )
}

impl ServerLevel<'_> {
    /// `SoundType.getPlaceSound()` of the state at `pos`, at `(volume + 1) / 2` and `pitch * 0.8`
    /// (`EncasableBlock.playEncaseSound`, `PlacementOffset.placeInWorld`).
    pub(crate) fn place_sound(&mut self, pos: [i32; 3]) {
        let Some(state) = self.block_state(pos) else {
            return;
        };
        let Some(sound) = self.host.block_states().sound(state) else {
            return;
        };
        let at = [0, 1, 2].map(|i| f64::from(pos[i]) + 0.5);
        let _ = self.level.play_sound(
            &mut *self.host,
            sound.place.as_str(),
            at,
            SoundSource::Blocks,
            (sound.volume + 1.0) / 2.0,
            sound.pitch * 0.8,
            None,
        );
    }

    /// Whether `pos` can be replaced (`BlockState.canBeReplaced`).
    pub(crate) fn free(&self, pos: [i32; 3]) -> bool {
        let facts = self.host.block_states();
        self.block_state(pos)
            .is_some_and(|s| facts.replaceable(s) == Some(true))
    }
}

/// `CogwheelBlockItem.onItemUseFirst`: a cog item clicked on any cog block places beside or
/// diagonally before the block's own `useItemOn` runs.
struct CogItem(bool);

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for CogItem {
    fn on_item_use_first(
        &self,
        host: HostSide<'_>,
        event: &mut OnItemUseFirstEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let click = event.click;
        let player = host.players().acting_player()?;
        // `if (player.isShiftKeyDown() || !player.mayBuild()) return PASS`.
        if sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
            return None;
        }
        let dimension = click.dimension.key().id().to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        cog_helper(&mut lv, player, click, self.0, click.pos)
    }
}

struct Clicked;

/// The client's answer to `ShaftBlock.useItemOn` and `CogWheelBlock.useItemOn`: a sneaking player
/// or one who may not build passes; a casing is `SUCCESS` before the server encases
/// (`EncasableBlock.tryEncase`); a girder on a shaft not turning up is too. A cog passes
/// otherwise; a shaft's other items may go to its placement helper (Catnip's
/// `PlacementOffset.placeInWorld`), which a client can't tell, so they are left to the template.
fn predict(
    host: &mut dyn crate::platform::ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let (block, info) = crate::glue::client_state(&*host, event.state)?;
    if !matches!(block, Block::Shaft | Block::Cogwheel | Block::LargeCogwheel) {
        return None;
    }
    let player = host.player(event.click.player)?;
    if sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
        return Some(InteractionResult::TryWithEmptyHand);
    }
    let item = event.click.stack.map(|s| s.item().name(&*host));
    let item = item.as_deref();
    if matches!(item, Some("create:andesite_casing" | "create:brass_casing"))
        && states::aliased(event.state).is_none()
    {
        return Some(InteractionResult::Success);
    }
    match block {
        Block::Shaft if item == Some("create:metal_girder") && info.axis != Some(Axis::Y) => {
            Some(InteractionResult::Success)
        }
        Block::Shaft if item.is_some() => None,
        _ => Some(InteractionResult::TryWithEmptyHand),
    }
}

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Clicked {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict(host, event),
        };
        let click = event.click;
        let stack = click.stack?;
        let item = stack.item().name(&*host);
        let player = super::clicker(host, click)?;
        // `if (player.isShiftKeyDown() || !player.mayBuild()) return PASS`.
        if sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
            return None;
        }
        let dimension = click.dimension.key().id().to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        let (block, info) =
            with_world(|w| w.table.get(states::id(event.state)?).map(|(b, i)| (b, *i)))
                .flatten()?;
        let pos = click.pos;
        // `EncasingRegistry` has encased forms of Create's own shaft and cogs only: another
        // mod's block acting as one (`create::api::blocks::acts_as`) takes no casing.
        let encasable = states::aliased(event.state).is_none();
        match block {
            // ShaftBlock.useItemOn: casing, girder, then the shaft line extended.
            Block::Shaft => {
                if encasable && let Some(r) = encase(&mut lv, block, info.axis?, pos, &item) {
                    return Some(r);
                }
                let axis = info.axis?;
                if item == "create:metal_girder" && axis != Axis::Y {
                    let water = if info.waterlogged { "true" } else { "false" };
                    let next = state_of(
                        &*lv.host,
                        Block::MetalGirderEncasedShaft,
                        &[("axis", axis_name(axis)), ("waterlogged", water)],
                    )?;
                    if !super::items::wrench::switch_state(&mut lv, pos, next)
                        || !super::items::use_one(&mut *lv.host, player, click.hand)
                    {
                        return Some(InteractionResult::Pass);
                    }
                    return Some(InteractionResult::Success);
                }
                pole(&mut lv, player, click, stack.item(), axis)
            }
            Block::PoweredShaft => pole(&mut lv, player, click, stack.item(), info.axis?),
            // CogWheelBlock.useItemOn: casing.
            Block::Cogwheel | Block::LargeCogwheel if encasable => {
                encase(&mut lv, block, info.axis?, pos, &item)
            }
            _ => None,
        }
    }
}

/// The cog helpers: where a cog item clicked on the cog at `pos` goes, placed there.
fn cog_helper(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    large: bool,
    pos: [i32; 3],
) -> Option<InteractionResult> {
    // `PlacementOffset.fail()`: the click goes on as usual.
    let (at, new_axis) = cog_target(lv, large, pos, click.hit.point)?;
    let block = if large {
        Block::LargeCogwheel
    } else {
        Block::Cogwheel
    };
    let placed = lv.host.block_state_default(states::key(block))?;
    Some(place_helped(
        lv,
        player,
        click,
        (placed, block),
        at,
        new_axis,
    ))
}

/// Where a cog item (`large` or small) clicked at `point` on the cog at `pos` goes, and its axis.
fn cog_target(
    lv: &ServerLevel<'_>,
    large: bool,
    pos: [i32; 3],
    point: [f64; 3],
) -> Option<([i32; 3], Axis)> {
    let dim = lv.dim;
    let (cog_large, axis) = with_world(|w| w.cog_at(dim, pos)).flatten()?;
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    with_world(|w| {
        place::cog_helper(
            large,
            pos,
            place::ClickedCog {
                large: cog_large,
                axis,
            },
            local,
            |p, l, a| w.valid_cog_position(dim, p, l, a),
            |p| lv.free(p),
        )
    })
    .flatten()
}

/// Where a shaft or cog item clicked at `point` on the shaft along `axis` at `pos` goes.
fn pole_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    point: [f64; 3],
    axis: Axis,
) -> Option<[i32; 3]> {
    let dim = lv.dim;
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    with_world(|w| {
        place::pole_helper(
            pos,
            axis,
            hit,
            // `PoleHelper.attachedPoles` through the helper's own predicate: any
            // `AbstractSimpleShaftBlock` (shafts and cogs, another mod's acting as one too) or
            // powered shaft along the axis.
            |p| {
                w.state_at(dim, p)
                    .and_then(|s| w.table.get(s))
                    .is_some_and(|(b, i)| {
                        matches!(
                            b,
                            Block::Shaft
                                | Block::PoweredShaft
                                | Block::Cogwheel
                                | Block::LargeCogwheel
                        ) && i.axis == Some(axis)
                    })
            },
            |p| lv.free(p),
        )
    })
    .flatten()
}

/// The shaft and cog helpers' target (`PlacementClient`'s indicator): where `item` clicked at
/// `point` on the block at `pos` would go, as `use_item_on` places it, and the axis it takes
/// (the offset's transform, for its ghost).
pub(crate) fn helper_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    point: [f64; 3],
    item: ItemKey,
) -> Option<crate::glue::interaction::HelperTarget> {
    let state = lv.block_state(pos)?;
    let (block, info) =
        with_world(|w| w.table.get(states::id(state)?).map(|(b, i)| (b, *i))).flatten()?;
    let large = match item.name(&*lv.host).as_str() {
        "create:cogwheel" => Some(false),
        "create:large_cogwheel" => Some(true),
        _ => {
            simple_shaft_item(&*lv.host, item)?;
            None
        }
    };
    let axis = |a: Axis| vec![("axis", axis_name(a).to_owned())];
    if let Some(large) = large
        && let Some((at, new_axis)) = cog_target(lv, large, pos, point)
    {
        return Some((at, axis(new_axis)));
    }
    match block {
        // `getStatePredicate`: the ghost shows on Create's own shafts only, though a click on a
        // shaft acting as Create's places as one does (`ShaftBlock.useItemOn` is inherited).
        Block::Shaft | Block::PoweredShaft if states::aliased(state).is_none() => {
            let along = info.axis?;
            pole_target(lv, pos, point, along).map(|at| (at, axis(along)))
        }
        _ => None,
    }
}

/// `ShaftBlock.PlacementHelper`: a shaft or cog item on a shaft along `axis` goes at the free end
/// of its line.
fn pole(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    item: ItemKey,
    axis: Axis,
) -> Option<InteractionResult> {
    let placed = simple_shaft_item(&*lv.host, item)?;
    let at = pole_target(lv, click.pos, click.hit.point, axis)?;
    Some(place_helped(lv, player, click, placed, at, axis))
}

/// `ShaftBlock.PlacementHelper.getItemPredicate`: `item` places an `AbstractSimpleShaftBlock`, a
/// shaft, cog or large cog, Create's or another mod's acting as one
/// (`create::api::blocks::acts_as`). Its block's default state and the Create block it is.
pub(crate) fn simple_shaft_item(
    host: &dyn crate::platform::Host,
    item: ItemKey,
) -> Option<(BlockState, Block)> {
    let placed = host.block_state_default(host.item_block(item)?)?;
    let block = with_world(|w| w.table.get(states::id(placed)?).map(|(b, _)| b)).flatten()?;
    matches!(block, Block::Shaft | Block::Cogwheel | Block::LargeCogwheel)
        .then_some((placed, block))
}

/// `PlacementOffset.placeInWorld`: the held block, `placed` (its default state and the Create
/// block it is), at `at` on `axis` (waterlogged in water), its place sound, one used up outside
/// creative.
fn place_helped(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    (placed, block): (BlockState, Block),
    at: [i32; 3],
    axis: Axis,
) -> InteractionResult {
    // The pole helper transforms the shaft before writing the placement state.
    let dim = lv.dim;
    let powered = block == Block::Shaft
        && with_world(|w| goes_powered(placed, at, axis, |p| w.engine_at(dim, p))).unwrap_or(false);
    let water = lv
        .block_state(at)
        .and_then(|s| lv.host.block_state_string(s))
        .is_some_and(|t| t.starts_with("minecraft:water"));
    let props = [
        ("axis", axis_name(axis)),
        ("waterlogged", if water { "true" } else { "false" }),
    ];
    let facts = lv.host.block_states();
    let state = if powered {
        state_of(&*lv.host, Block::PoweredShaft, &props)
    } else {
        props
            .iter()
            .try_fold(placed, |s, (k, v)| s.with(&facts, k, v).ok())
    };
    let Some(state) = state else {
        return InteractionResult::Pass;
    };
    if !lv.set_state(at, state, update_all()) {
        return InteractionResult::Pass;
    }
    if !super::items::use_one(&mut *lv.host, player, click.hand) {
        return InteractionResult::Pass;
    }
    lv.place_sound(at);
    InteractionResult::Success
}

/// `EncasableBlock.tryEncase`: a casing on a shaft or cog makes it the encased one of that
/// casing (an encased cog keeps the shaft ends that meet a shaft); the casing is not used up.
fn encase(
    lv: &mut ServerLevel<'_>,
    block: Block,
    axis: Axis,
    pos: [i32; 3],
    item: &str,
) -> Option<InteractionResult> {
    let brass = match item {
        "create:andesite_casing" => false,
        "create:brass_casing" => true,
        _ => return None,
    };
    let encased = match (block, brass) {
        (Block::Shaft, false) => Block::AndesiteEncasedShaft,
        (Block::Shaft, true) => Block::BrassEncasedShaft,
        (Block::Cogwheel, false) => Block::AndesiteEncasedCogwheel,
        (Block::Cogwheel, true) => Block::BrassEncasedCogwheel,
        (Block::LargeCogwheel, false) => Block::AndesiteEncasedLargeCogwheel,
        (Block::LargeCogwheel, true) => Block::BrassEncasedLargeCogwheel,
        _ => return None,
    };
    let dim = lv.dim;
    let mut props = vec![("axis", axis_name(axis))];
    if block != Block::Shaft {
        // EncasedCogwheelBlock.handleEncasing: a shaft end toward each neighbour with a shaft
        // facing back.
        for (positive, key) in [(true, "top_shaft"), (false, "bottom_shaft")] {
            let d = Dir::from_axis(axis, positive);
            let shaft = with_world(|w| w.has_shaft_towards(dim, add(pos, d), d.opposite()));
            props.push((key, if shaft == Some(true) { "true" } else { "false" }));
        }
    }
    let next = state_of(&*lv.host, encased, &props)?;
    if !super::items::wrench::switch_state(lv, pos, next) {
        return None;
    }
    lv.place_sound(pos);
    Some(InteractionResult::Success)
}

/// The wrench on the blocks this module knows: true when it took the use.
pub fn wrench_used(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    clicked: Dir,
    sneaking: bool,
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    let Some((_, info)) =
        with_world(|w| w.table.get(states::id(state)?).map(|(b, i)| (b, *i))).flatten()
    else {
        return false;
    };
    let Some(axis) = info.axis else {
        return false;
    };
    // IWrenchable.onWrenched on a chain drive. ChainDriveBlock.getRotatedBlockState: a drive in
    // a chain turns about the chain's axis, one alone about the clicked face's, as any axis
    // block. ChainDriveBlock.updateAfterWrenched: it starts over from its default state on the
    // new axis, shaped by the drives beside it (a gearshift's `powered` read again); the
    // drives beside it are told when it is set.
    if matches!(
        block,
        Block::EncasedChainDrive | Block::AdjustableChainGearshift
    ) && !sneaking
    {
        let about = match info.chain.unwrap_or_default() {
            create_engine::chain::Part::None => clicked.axis(),
            _ => create_engine::chain::connection_axis(axis, info.along_first),
        };
        let turned = create_engine::wrench::clockwise(Dir::from_axis(axis, true), about).axis();
        let Some(shaped) = with_world(|w| w.chain_after_wrenched(lv.dim, pos, turned)) else {
            return true;
        };
        let flag = |b: bool| if b { "true" } else { "false" };
        let facts = lv.host.block_states();
        let mut next = state
            .with(&facts, "axis", axis_name(turned))
            .and_then(|s| s.with(&facts, "part", shaped.part.name()))
            .and_then(|s| s.with(&facts, "axis_along_first", flag(shaped.along_first)));
        if block == Block::AdjustableChainGearshift {
            let powered = lv.has_neighbor_signal(pos);
            next = next.and_then(|s| s.with(&facts, "powered", flag(powered)));
        }
        if let Ok(next) = next
            && next != state
            && super::items::wrench::switch_state(lv, pos, next)
        {
            super::items::wrench::rotate_sound(lv, pos);
        }
        return true;
    }
    let encased_cog = matches!(
        block,
        Block::AndesiteEncasedCogwheel
            | Block::BrassEncasedCogwheel
            | Block::AndesiteEncasedLargeCogwheel
            | Block::BrassEncasedLargeCogwheel
    );
    let bare = match block {
        Block::AndesiteEncasedShaft | Block::BrassEncasedShaft => Block::Shaft,
        Block::AndesiteEncasedCogwheel | Block::BrassEncasedCogwheel => Block::Cogwheel,
        Block::AndesiteEncasedLargeCogwheel | Block::BrassEncasedLargeCogwheel => {
            Block::LargeCogwheel
        }
        // SequencedGearshiftBlock.onWrenched: clicked on a side across its axis, it stands up or
        // lies down; its horizontal axis turns only when clicked on top or bottom. Sneaking, it
        // is picked up as any block (`onSneakWrenched` is not its own).
        Block::SequencedGearshift if clicked.axis() != Axis::Y && !sneaking => {
            if axis == clicked.axis() {
                return true;
            }
            let v = if info.vertical { "false" } else { "true" };
            let facts = lv.host.block_states();
            if let Ok(next) = state.with(&facts, "vertical", v)
                && super::items::wrench::switch_state(lv, pos, next)
            {
                super::items::wrench::rotate_sound(lv, pos);
            }
            return true;
        }
        _ => return false,
    };
    if sneaking {
        // EncasedShaftBlock / EncasedCogwheelBlock.onSneakWrenched: the casing comes off with
        // the encased block's break particles, nothing drops.
        lv.destroy_effect(pos, state);
        let next = states::replacement_state(&*lv.host, state, &[("axis", axis_name(axis))])
            .or_else(|| {
                let water = if info.waterlogged { "true" } else { "false" };
                state_of(
                    &*lv.host,
                    bare,
                    &[("axis", axis_name(axis)), ("waterlogged", water)],
                )
            });
        if let Some(next) = next {
            let _ = super::items::wrench::switch_state(lv, pos, next);
        }
        return true;
    }
    if !encased_cog {
        return false;
    }
    let facts = lv.host.block_states();
    if clicked.axis() == axis {
        // EncasedCogwheelBlock.onWrenched on an end: that end's shaft comes or goes.
        let (key, on) = if clicked == Dir::from_axis(axis, true) {
            ("top_shaft", info.top_shaft)
        } else {
            ("bottom_shaft", info.bottom_shaft)
        };
        if let Ok(next) = state.with(&facts, key, if on { "false" } else { "true" })
            && super::items::wrench::switch_state(lv, pos, next)
        {
            super::items::wrench::rotate_sound(lv, pos);
        }
        return true;
    }
    // getRotatedBlockState: the axis turns, and the shaft ends swap when the turn flips which
    // end is positive (`swapShaftsForRotation`, a clockwise quarter turn).
    let about = clicked.axis();
    let turned = create_engine::wrench::clockwise(Dir::from_axis(axis, true), about);
    let swap = matches!(
        (about, axis),
        (Axis::X, Axis::Y) | (Axis::Y, Axis::Z) | (Axis::Z, Axis::X)
    );
    let (top, bottom) = if swap {
        (info.bottom_shaft, info.top_shaft)
    } else {
        (info.top_shaft, info.bottom_shaft)
    };
    let flag = |b: bool| if b { "true" } else { "false" };
    let next = state
        .with(&facts, "axis", axis_name(turned.axis()))
        .and_then(|s| s.with(&facts, "top_shaft", flag(top)))
        .and_then(|s| s.with(&facts, "bottom_shaft", flag(bottom)));
    if let Ok(next) = next
        && next != state
        && super::items::wrench::switch_state(lv, pos, next)
    {
        super::items::wrench::rotate_sound(lv, pos);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{goes_powered, simple_shaft_item};
    use crate::glue::states::add_alias;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::Block;

    fn register_copper_shaft(r: &mut dyn crate::platform::Registrar) {
        assert_eq!(add_alias(r, "mymod:copper_shaft", Block::Shaft), Ok(()));
    }

    /// `ShaftBlock.PlacementHelper` takes any `AbstractSimpleShaftBlock` item, another mod's
    /// shaft acting as Create's included, and places that block. `pickCorrectShaftType` makes
    /// Create's shaft in front of an engine a powered one, but not another mod's.
    #[test]
    fn shaft_items_take_blocks_acting_as_creates_and_engines_power_only_creates() {
        use crate::glue::trains::test_server::SHAFT_X;
        use crate::platform::Identifier;
        use crate::platform::prelude::ItemsHost as _;
        use create_engine::kinetics::{Axis, Dir};
        isolated_assembly(
            "glue::transmission::tests::shaft_items_take_blocks_acting_as_creates_and_engines_power_only_creates",
            || {
                const COPPER: &str = "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]";
                let extra = [(COPPER, 0)];
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, register_copper_shaft);
                let item =
                    |s: &TestServer, id: &str| s.item_key(&Identifier::parse(id).unwrap()).unwrap();
                let (create, copper) = (s.state(SHAFT_X), s.state(COPPER));
                // The diamond stands in for the other mod's shaft item.
                let (shaft_item, copper_item) =
                    (item(&s, "create:shaft"), item(&s, "minecraft:diamond"));
                s.block_items.push((create.block(), shaft_item));
                s.block_items.push((copper.block(), copper_item));
                with_test_world(world, || {
                    assert_eq!(
                        simple_shaft_item(&s, shaft_item),
                        Some((create, Block::Shaft))
                    );
                    assert_eq!(
                        simple_shaft_item(&s, copper_item),
                        Some((copper, Block::Shaft))
                    );
                    let connector = item(&s, "create:belt_connector");
                    assert_eq!(simple_shaft_item(&s, connector), None);

                    // An engine two blocks north of the shaft, pointing south at it.
                    let engine_at = |q: [i32; 3]| (q == [0, 64, 1]).then_some(Dir::South);
                    assert!(goes_powered(create, [0, 64, 3], Axis::X, engine_at));
                    assert!(!goes_powered(copper, [0, 64, 3], Axis::X, engine_at));
                    assert!(!goes_powered(create, [5, 64, 3], Axis::X, engine_at));
                });
            },
        );
    }

    #[test]
    fn sneak_wrenching_encased_alias_uses_per_alias_replacement_and_keeps_shared_props() {
        use crate::api::blocks::{AliasOptions, acts_as_with};
        use crate::glue::states::tests::every_state;
        use create_engine::kinetics::Dir;
        const BOOL: &[&str] = &["false", "true"];

        isolated_assembly(
            "glue::transmission::tests::sneak_wrenching_encased_alias_uses_per_alias_replacement_and_keeps_shared_props",
            || {
                let mut extra = every_state(
                    "create:shaft",
                    &[("axis", &["x", "y", "z"]), ("waterlogged", BOOL)],
                    &[],
                );
                extra.extend(every_state(
                    "create:andesite_encased_shaft",
                    &[("axis", &["x", "y", "z"])],
                    &[],
                ));
                extra.extend(every_state(
                    "create:brass_encased_cogwheel",
                    &[
                        ("axis", &["x", "y", "z"]),
                        ("top_shaft", BOOL),
                        ("bottom_shaft", BOOL),
                    ],
                    &[],
                ));
                extra.extend(every_state(
                    "mymod:wooden_shaft",
                    &[("axis", &["x", "y", "z"]), ("waterlogged", BOOL)],
                    &[("wood", "oak")],
                ));
                extra.extend(every_state(
                    "mymod:andesite_encased_wooden_shaft",
                    &[("axis", &["x", "y", "z"])],
                    &[("wood", "oak")],
                ));
                extra.extend(every_state(
                    "mymod:default_encased_shaft",
                    &[("axis", &["x", "y", "z"])],
                    &[],
                ));
                extra.extend(every_state(
                    "mymod:wooden_cogwheel",
                    &[("axis", &["x", "y", "z"]), ("waterlogged", BOOL)],
                    &[("wood", "oak")],
                ));
                extra.extend(every_state(
                    "mymod:brass_encased_wooden_cogwheel",
                    &[
                        ("axis", &["x", "y", "z"]),
                        ("top_shaft", BOOL),
                        ("bottom_shaft", BOOL),
                    ],
                    &[("wood", "oak")],
                ));

                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let _ = r.block_key("mymod:wooden_shaft");
                    let _ = r.block_key("mymod:wooden_cogwheel");
                    let kind = r
                        .block_entity_type("mymod:encased")
                        .blocks(&[
                            "mymod:andesite_encased_wooden_shaft",
                            "mymod:default_encased_shaft",
                            "mymod:brass_encased_wooden_cogwheel",
                        ])
                        .build();
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:andesite_encased_wooden_shaft",
                            &kind,
                            "create:andesite_encased_shaft",
                            AliasOptions::new().with_replacement("mymod:wooden_shaft"),
                        ),
                        Ok(())
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:default_encased_shaft",
                            &kind,
                            "create:andesite_encased_shaft",
                            AliasOptions::new(),
                        ),
                        Ok(())
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:brass_encased_wooden_cogwheel",
                            &kind,
                            "create:brass_encased_cogwheel",
                            AliasOptions::new().with_replacement("mymod:wooden_cogwheel"),
                        ),
                        Ok(())
                    );
                });

                with_test_world(world, || {
                    let flags = crate::glue::server::update_all();
                    let at_shaft = [0, 64, 0];
                    let at_default = [2, 64, 0];
                    let at_cog = [4, 64, 0];

                    let shaft_state =
                        s.state("mymod:andesite_encased_wooden_shaft[axis=z,wood=oak2]");
                    let default_state = s.state("mymod:default_encased_shaft[axis=y]");
                    let cog_state = s.state(
                        "mymod:brass_encased_wooden_cogwheel[axis=x,top_shaft=true,bottom_shaft=false,wood=oak2]",
                    );
                    assert!(s.level().set_state(at_shaft, shaft_state, flags));
                    assert!(s.level().set_state(at_default, default_state, flags));
                    assert!(s.level().set_state(at_cog, cog_state, flags));

                    let mut lv = s.level();
                    assert!(super::wrench_used(
                        &mut lv,
                        at_shaft,
                        Block::AndesiteEncasedShaft,
                        Dir::North,
                        true,
                    ));
                    assert!(super::wrench_used(
                        &mut lv,
                        at_default,
                        Block::AndesiteEncasedShaft,
                        Dir::North,
                        true,
                    ));
                    assert!(super::wrench_used(
                        &mut lv,
                        at_cog,
                        Block::BrassEncasedCogwheel,
                        Dir::North,
                        true,
                    ));

                    assert_eq!(
                        s.blocks[&at_shaft],
                        s.state("mymod:wooden_shaft[axis=z,waterlogged=false,wood=oak2]")
                    );
                    assert_eq!(
                        s.blocks[&at_default],
                        s.state("create:shaft[axis=y,waterlogged=false]")
                    );
                    assert_eq!(
                        s.blocks[&at_cog],
                        s.state("mymod:wooden_cogwheel[axis=x,waterlogged=false,wood=oak2]")
                    );
                });
            },
        );
    }
}
