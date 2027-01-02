//! Clicks on Create's decorative blocks (`useItemOn` / `useWithoutItem`): placards, clipboards,
//! the desk bell, the creative crate's supply slot, the item hatch, a shaft on a girder and a
//! table cloth on a table cloth; and the left clicks that take a placard's item back or collect a
//! clipboard. Also the desk bell's signal.

use super::super::items::{held, set_held};
use super::super::persist;
use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::{
    Timer, add, block_of, dir, flag, girders, player_dimension, sneaking, stack_of, use_one, with,
    with_props,
};
use crate::glue::config;
use crate::glue::interaction::helpers::{kept, place_in_world};
use crate::glue::items::filters;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{
    BlockClick, BlockSignalEvent, Flow, Hand, HostBlockStates, HostTransaction, ITEMS,
    InteractionResult, IsSignalSourceEvent, ItemResource, ItemStack, LeftClickBlockEvent,
    LevelHost, NeighbourUpdate, PlayerRef, Registrar, ServerHost, Text, UseItemOnEvent,
    UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::decor;
use create_engine::kinetics::Dir;

pub(super) fn register(r: &mut dyn Registrar) {
    for block in [
        Block::Placard,
        Block::Clipboard,
        Block::DeskBell,
        Block::CreativeCrate,
        Block::ItemHatch,
        Block::MetalGirder,
    ] {
        states::block_part(r, block, DecorBlock);
    }
    for &block in Block::ALL.iter() {
        if block.name().ends_with("_table_cloth") {
            states::block_part(r, block, TableCloth);
        }
        if is_sail(block) {
            states::block_part(r, block, Sail);
        }
    }
}

/// `SailBlock`: the sail frame and the sails of every colour.
fn is_sail(block: Block) -> bool {
    block == Block::SailFrame || block.name().ends_with("_sail")
}

/// A click's player ([`crate::glue::clicker`]) and level.
fn clicked<'a>(
    host: &'a mut dyn ServerHost,
    click: &BlockClick<'_>,
    dimension: &'a mut String,
) -> Option<(PlayerRef, ServerLevel<'a>)> {
    let player = crate::glue::clicker(&*host, click)?;
    *dimension = click.dimension.key().id().to_owned();
    Some((player, ServerLevel::new(host, dimension)?))
}

/// The hit's place in the block at `pos`.
fn local(click: &BlockClick<'_>) -> [f64; 3] {
    let (p, at) = (click.hit.point, click.pos);
    [0, 1, 2].map(|i| p[i] - f64::from(at[i]))
}

/// The placard, clipboard, desk bell, creative crate, item hatch and girder.
struct DecorBlock;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for DecorBlock {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                return predict_item_on(host, event.state, event.click);
            }
        };
        use_item(host, event.state, event.click)
    }

    /// `DeskBellBlock.useWithoutItem`: its ding, `powered` for 20 ticks.
    fn use_without_item(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => return predict_without_item(host, event),
        };
        use_empty(host, event.state, event.click)
    }

    /// `DeskBellBlock.getDirectSignal` / `getSignal`: 15 while pressed, strong only into the block
    /// it stands on.
    fn block_signal(&self, _level: &dyn LevelHost, event: &mut BlockSignalEvent) {
        let Some(id) = states::id(event.state) else {
            return;
        };
        let Some((Block::DeskBell, info)) = block_of(id) else {
            return;
        };
        // The hook names the face touching the reader; vanilla's direction points from the reader
        // to the block.
        let side = dir(event.face).opposite();
        event.signal = decor::desk_bell_signal(
            info.powered,
            info.facing.unwrap_or(Dir::Up),
            side,
            event.direct,
        );
    }

    /// `DeskBellBlock.isSignalSource`.
    fn is_signal_source(&self, _level: &dyn LevelHost, event: &mut IsSignalSourceEvent) {
        if states::id(event.state).and_then(block_of).map(|(b, _)| b) == Some(Block::DeskBell) {
            event.source = true;
        }
    }
}

/// `DecorBlock`'s `useWithoutItem` on the server.
pub(in crate::glue) fn use_empty(
    host: &mut dyn crate::platform::ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let (block, _) = block_of(states::id(state)?)?;
    let mut dimension = String::new();
    let (_, mut lv) = clicked(host, click, &mut dimension)?;
    match block {
        Block::DeskBell => {
            ring_desk_bell(&mut lv, click.pos);
            Some(InteractionResult::Success)
        }
        // A sneaking click the placard or clipboard passed: the lever template must not flip.
        Block::Placard | Block::Clipboard => Some(InteractionResult::Pass),
        _ => None,
    }
}

/// `DecorBlock`'s `useItemOn` on the server.
pub(crate) fn use_item(
    host: &mut dyn crate::platform::ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let mut dimension = String::new();
    let (player, mut lv) = clicked(host, click, &mut dimension)?;
    let (block, info) = block_of(states::id(state)?)?;
    let back = sneaking(&*lv.host, player);
    match block {
        // `PlacardBlock.useItemOn`: sneaking passes; else the item goes on, or matches.
        Block::Placard => {
            if back {
                return Some(InteractionResult::TryWithEmptyHand);
            }
            Some(use_placard(&mut lv, player, click, info.powered))
        }
        // `ClipboardBlock.useItemOn`: `breakAndCollect` when sneaking; the pages' screen
        // otherwise (the clipboard port's). A fake player's click does neither
        // (`breakAndCollect`, `DeployerFakePlayer`).
        Block::Clipboard => {
            if back {
                collect_clipboard(&mut lv, player, click.pos);
            } else if click.hand == Hand::Main && !crate::glue::is_fake(&*lv.host, player) {
                // `useWithoutItem`: its pages' screen (the clipboard port's).
                let stack = with(lv.dim, |d| d.clipboards.get(&click.pos).cloned())
                    .or_else(|| stack_of(&*lv.host, "create:clipboard", 1));
                if let Some(stack) = stack {
                    crate::glue::display::clipboard::open(lv.host, player, Some(click.pos), &stack);
                }
            }
            Some(InteractionResult::Success)
        }
        Block::CreativeCrate => use_crate(&mut lv, player, click),
        Block::ItemHatch => use_hatch(&mut lv, player, click, info.facing?, back),
        // `GirderBlock.useItemOn` with a shaft: an encased shaft of the girder's family.
        Block::MetalGirder => {
            let stack = click.stack?;
            // The placement helper (`GirderPlacementHelper`): the girder's own family's item.
            if girders::helps(&stack.item().name(&*lv.host), state) {
                return girders::helper(&mut lv, player, click);
            }
            if stack.item().name(&*lv.host) != "create:shaft" {
                return None;
            }
            let clicked = Dir::from_offset(click.hit.face).unwrap_or(Dir::Up);
            let Some(next) = girders::encased_state(&lv, state, clicked) else {
                // A girder of a family that is off handles the shaft as a no-op, taking none.
                return Some(InteractionResult::Success);
            };
            if !use_one(&mut *lv.host, player, click.hand) {
                return None;
            }
            girders::encase(&mut lv, click.pos, next);
            Some(InteractionResult::Success)
        }
        _ => None,
    }
}

/// The client's answer to a click on one of `DecorBlock`'s blocks, where Create's `useItemOn`
/// does not wait for the server: a placard's (`PlacardBlock.useItemOn`: not sneaking), an item
/// hatch's (`ItemHatchBlock.useItemOn`) and a girder's shaft (`GirderBlock.useItemOn`)
/// are `SUCCESS`, as is a click on a creative crate's filter slot; a clipboard has none
/// (`ClipboardBlock.useWithoutItem` follows). The girder's wrench and placement helper
/// (`GirderWrenchBehavior`, Catnip's `PlacementOffset.placeInWorld`) are left to the template.
pub(crate) fn predict_item_on(
    host: &mut dyn crate::platform::ClientHost,
    state: crate::platform::BlockState,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let block = super::create_block(&*host, state).or_else(|| states::aliased(state));
    match block? {
        Block::Placard => {
            let player = host.player(click.player)?;
            Some(if sneaking(&*host, player) {
                InteractionResult::TryWithEmptyHand
            } else {
                InteractionResult::Success
            })
        }
        Block::Clipboard => Some(InteractionResult::TryWithEmptyHand),
        Block::ItemHatch => Some(InteractionResult::Success),
        Block::CreativeCrate => {
            let player = host.player(click.player)?;
            let held = click.stack.map(|s| s.item().name(&*host));
            (may_use_value_box(&*host, player, click)
                && !held
                    .as_deref()
                    .is_some_and(crate::glue::items::is_wrench_id)
                && create_engine::board::reaches(Some(decor::CRATE_SLOT), Some(local(click))))
            .then_some(InteractionResult::Success)
        }
        Block::MetalGirder => (click.stack?.item().name(&*host) == "create:shaft")
            .then_some(InteractionResult::Success),
        _ => None,
    }
}

/// The client's answer to `useWithoutItem` on the same blocks: the desk bell's ding
/// (`DeskBellBlock.useWithoutItem`), the clipboard's screen or its collecting
/// (`ClipboardBlock.useWithoutItem`: `SUCCESS` while sneaking, else with its block entity), and a
/// placard's pass (it has none).
fn predict_without_item(
    host: &mut dyn crate::platform::ClientHost,
    event: &UseWithoutItemEvent<'_>,
) -> Option<InteractionResult> {
    let click = event.click;
    match super::create_block(&*host, event.state)? {
        Block::DeskBell => Some(InteractionResult::Success),
        Block::Placard => Some(InteractionResult::Pass),
        Block::Clipboard => {
            let player = host.player(click.player)?;
            let level = host.level(host.dimension())?;
            let shown = sneaking(&*host, player) || host.block_entity(level, click.pos).is_some();
            Some(if shown {
                InteractionResult::Success
            } else {
                InteractionResult::Pass
            })
        }
        _ => None,
    }
}

/// `PlacardBlock.useItemOn`, not sneaking: the held item (one of it) goes on an empty placard; on
/// a full one, the same item pulses it powered with the confirm sound, another denies.
fn use_placard(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    powered: bool,
) -> InteractionResult {
    let pos = click.pos;
    let dim = lv.dim;
    let held = click.stack;
    let shown = with(dim, |d| d.placards.get(&pos).cloned());
    // `PlacardBlock.useItemOn`: a filter item tests anything the filter lets through, else the
    // item and its components must be the same.
    let same = match (&held, &shown) {
        (Some(a), Some(b)) => {
            if create_engine::filter::FilterItem::of(&b.item().name(&*lv.host)).is_some() {
                let f = filters::filter_of(&*lv.host, b);
                filters::passes_on(lv.host, Some(&f), a)
            } else {
                a.is_stackable_with(b)
            }
        }
        _ => false,
    };
    let may_build = player.may_build(&*lv.host) == Some(true);
    match decor::use_placard(
        false,
        may_build,
        held.is_none(),
        shown.is_none(),
        powered,
        same,
    ) {
        decor::PlacardUse::Put => {
            let Some(held) = held else {
                return InteractionResult::Fail;
            };
            let mut one = held.clone();
            let _ = one.set_count(1);
            if !use_one(&mut *lv.host, player, click.hand) {
                return InteractionResult::Fail;
            }
            lv.block_sound("minecraft:entity.item_frame.add_item", pos, 1.0, 1.0);
            with(dim, |d| {
                d.placards.insert(pos, one);
                d.shown.push(pos);
            });
            persist::mark_pos_unsaved(dim, pos);
            InteractionResult::Success
        }
        decor::PlacardUse::Pulse => {
            let source = crate::platform::SoundSource::Players;
            crate::glue::processing::play_entry(
                &mut *lv.host,
                lv.level,
                super::center(pos),
                source,
                &create_engine::sound::CONFIRM,
                1.0,
                1.0,
            );
            power(lv, pos, true);
            let due = lv.game_time() + i64::from(decor::PLACARD_PULSE);
            with(dim, |d| d.timers.push((pos, due, Timer::Placard)));
            if let (Some(wall), Some(dust)) = (support(lv, pos), super::effects::placard()) {
                lv.throw(&dust, |r| {
                    create_engine::machine_fx::placard(pos, wall.opposite(), r)
                });
            }
            InteractionResult::Success
        }
        decor::PlacardUse::Deny => {
            let source = crate::platform::SoundSource::Players;
            crate::glue::processing::play_entry(
                &mut *lv.host,
                lv.level,
                super::center(pos),
                source,
                &create_engine::sound::DENY,
                1.0,
                1.0,
            );
            InteractionResult::Success
        }
        decor::PlacardUse::Fail => InteractionResult::Fail,
        decor::PlacardUse::Pass => InteractionResult::TryWithEmptyHand,
    }
}

/// The face a placard or desk bell hangs on: the block it powers strongly (`getConnectedDirection`
/// for a placard, the bell's facing).
fn support(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Dir> {
    let (block, info) = block_of(lv.block(pos))?;
    let facing = info.facing?;
    match block {
        Block::Placard => {
            let state = lv.block_state(pos)?;
            let face = super::prop(&*lv.host, state, "face").unwrap_or_default();
            Some(decor::connected_direction(&face, facing).opposite())
        }
        _ => Some(facing.opposite()),
    }
}

/// `powered` set (`UPDATE_ALL`), then the neighbours of the block it hangs on told
/// (`updateNeighbours`).
pub(super) fn power(lv: &mut ServerLevel<'_>, pos: [i32; 3], on: bool) {
    lv.set_property(pos, "powered", flag(on), update_all());
    let (Some(state), Some(side)) = (lv.block_state(pos), support(lv, pos)) else {
        return;
    };
    let _ = lv.level.update_neighbors(
        &mut *lv.host,
        add(pos, side),
        state,
        NeighbourUpdate::Neighbours,
    );
}

/// `DeskBellBlock.useWithoutItem`: its ding (`AllSoundEvents.DESK_BELL_USE`), `powered` for 20
/// ticks.
fn ring_desk_bell(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    lv.block_sound("create:desk_bell", pos, 1.0, 1.0);
    power(lv, pos, true);
    super::bell::rang(lv, pos);
    let due = lv.game_time() + i64::from(decor::DESK_BELL_TICKS);
    with(lv.dim, |d| {
        d.timers.retain(|t| !(t.0 == pos && t.2 == Timer::Bell));
        d.timers.push((pos, due, Timer::Bell));
    });
}

/// `ValueSettingsInputHandler` may use a value box: a player who may build, not sneaking, not
/// holding a clipboard.
fn may_use_value_box(
    host: &dyn crate::platform::Host,
    player: PlayerRef,
    click: &BlockClick<'_>,
) -> bool {
    player.may_build(host) == Some(true)
        && !sneaking(host, player)
        && click
            .stack
            .is_none_or(|s| s.item().name(host) != "create:clipboard")
}

/// `FilteringBehaviour.canShortInteract` refusing what is held: the click is the slot's all the
/// same.
fn keeps_filter(held: Option<&str>) -> bool {
    held.is_some_and(|id| id == "create:mechanical_arm" || crate::glue::items::is_wrench_id(id))
}

/// `FilteringBehaviour.onShortInteract` on the creative crate's top: an item sets its supply, an
/// empty hand clears it; a filter item leaves the hand and the one held before comes back.
fn use_crate(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let at = crate::glue::aim(&*lv.host, player, click);
    if !may_use_value_box(&*lv.host, player, click)
        || !create_engine::board::reaches(Some(decor::CRATE_SLOT), at)
    {
        return None;
    }
    let held = click.stack.map(|s| s.item().name(&*lv.host));
    if keeps_filter(held.as_deref()) {
        return Some(InteractionResult::Success);
    }
    let pos = click.pos;
    let set = filters::swap_filter(lv, player, click.hand, pos, |lv, filter| {
        super::set_crate_supply(lv.dim, pos, filter)
    });
    Some(if set {
        InteractionResult::Success
    } else {
        InteractionResult::Fail
    })
}

/// `ItemHatchBlock.useItemOn`: its filter slot takes the held item (`FilteringBehaviour`); else
/// the held stack (sneaking: everything outside the hotbar) goes into the inventory it faces,
/// as much as fits and the filter passes. A fake player's click is always the slot's
/// (`HatchFilterSlot` is not sided).
fn use_hatch(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &BlockClick<'_>,
    facing: Dir,
    back: bool,
) -> Option<InteractionResult> {
    let held = click.stack.map(|s| s.item().name(&*lv.host));
    if back
        && held
            .as_deref()
            .is_some_and(crate::glue::items::is_wrench_id)
    {
        return None;
    }
    let pos = click.pos;
    let dim = lv.dim;
    let at = crate::glue::aim(&*lv.host, player, click);
    if may_use_value_box(&*lv.host, player, click)
        && at.is_none_or(|at| decor::hatch_filter_hit(facing, at))
    {
        if keeps_filter(held.as_deref()) {
            return Some(InteractionResult::Success);
        }
        let set = filters::swap_filter(lv, player, click.hand, pos, |_, filter| {
            let old = with(dim, |d| {
                d.shown.push(pos);
                match filter {
                    Some(f) => d.hatch_filters.insert(pos, f),
                    None => d.hatch_filters.remove(&pos),
                }
            });
            persist::mark_pos_unsaved(dim, pos);
            old
        });
        return Some(if set {
            InteractionResult::Success
        } else {
            InteractionResult::Fail
        });
    }
    let target = add(pos, facing);
    let filter = with(dim, |d| d.hatch_filters.get(&pos).cloned());
    let selected = player.selected_slot(&*lv.host).unwrap_or(0);
    let slots: Vec<(u32, ItemStack)> = player.inventory_slots(&*lv.host).unwrap_or_default();
    let level = lv.level;
    let host = &mut *lv.host;
    // `getCapability(ItemHandler.BLOCK, pos, null)`: the inventory as a whole, from no side.
    let Some(inventory) = level.capability(host, &ITEMS, target, None) else {
        // No inventory there (`targetInv == null`).
        return Some(InteractionResult::Success);
    };
    let mut any = false;
    for slot in decor::hatch_slots(back, selected) {
        let Some((_, stack)) = slots.iter().find(|(i, _)| *i as usize == slot) else {
            continue;
        };
        let id = stack.item().name(&*host);
        if !(create_engine::toolbox::fits_inside_container_items(&id, &config::rules())
            || create_engine::package::is_package(&id))
            || !crate::glue::items::filters::passes_on(host, filter.as_ref(), stack)
        {
            continue;
        }
        let count = stack.count();
        let moved: u32 = host
            .transaction(|host, tx| {
                let n = inventory
                    .insert(host, tx, &ItemResource::of(stack), count)
                    .unwrap_or(0);
                if n == 0 {
                    return Err(());
                }
                let rest = stack.clone().shrink(n);
                player
                    .set_inventory_slot(host, slot as u32, rest)
                    .map_err(|_| ())?;
                Ok(n)
            })
            .unwrap_or(0);
        any |= moved > 0;
    }
    if !any {
        return Some(InteractionResult::Success);
    }
    let source = crate::platform::SoundSource::Blocks;
    crate::glue::processing::play_entry(
        &mut *lv.host,
        lv.level,
        super::center(pos),
        source,
        &create_engine::sound::ITEM_HATCH,
        1.0,
        1.0,
    );
    lv.set_property(pos, "open", "true", update_all());
    let due = lv.game_time() + decor::HATCH_OPEN_TICKS;
    with(dim, |d| d.timers.push((pos, due, Timer::Hatch)));
    let key = if back {
        "create.item_hatch.deposit_inventory"
    } else {
        "create.item_hatch.deposit_item"
    };
    let _ = player.action_bar(&mut *lv.host, Text::translate(key, Vec::new()));
    Some(InteractionResult::Success)
}

/// `ClipboardBlock.getCloneItemStack`: the clipboard at `pos` with its pages.
pub(crate) fn picked_clipboard(
    host: &dyn crate::platform::Host,
    dim: usize,
    pos: [i32; 3],
) -> Option<ItemStack> {
    with(dim, |d| d.clipboards.get(&pos).cloned()).or_else(|| stack_of(host, "create:clipboard", 1))
}

/// `ClipboardBlock.breakAndCollect`: the clipboard leaves the world without drops and goes to
/// the player's hand (or inventory) with its pages. A fake player takes none.
fn collect_clipboard(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) {
    let dim = lv.dim;
    if crate::glue::is_fake(&*lv.host, player)
        || block_of(lv.block(pos)).map(|(b, _)| b) != Some(Block::Clipboard)
    {
        return;
    }
    let Some(stack) = picked_clipboard(&*lv.host, dim, pos) else {
        return;
    };
    if !lv.destroy_block(pos, false) {
        return;
    }
    let empty_hand = held(&*lv.host, player, Hand::Main).is_none();
    if empty_hand && set_held(&mut *lv.host, player, Hand::Main, Some(stack.clone())) {
        return;
    }
    if let Some(rest) = crate::glue::items::place_back(&mut *lv.host, player, stack) {
        lv.drop_at(pos, rest);
    }
}

/// A left click: a placard gives its item back (`PlacardBlock.attack`, the click digging on), a
/// clipboard is collected.
pub(super) fn left_click(host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
    let Some(id) = states::id(event.state) else {
        return Flow::Continue;
    };
    let Some((block, _)) = block_of(id) else {
        return Flow::Continue;
    };
    if !matches!(block, Block::Placard | Block::Clipboard) {
        return Flow::Continue;
    }
    let Some(player) = host.players().acting_player() else {
        return Flow::Continue;
    };
    if !crate::glue::items::attacks(&*host, player) {
        return Flow::Continue;
    }
    let Some(dimension) = player_dimension(&*host, player) else {
        return Flow::Continue;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return Flow::Continue;
    };
    let pos = event.pos;
    if block == Block::Clipboard {
        collect_clipboard(&mut lv, player, pos);
        return Flow::Cancel;
    }
    empty_placard(&mut lv, player, pos);
    Flow::Continue
}

/// `PlacardBlock.attack`: the item on the placard at `pos`, if any, goes to `player`.
pub(crate) fn empty_placard(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(stack) = with(dim, |d| d.placards.get(&pos).cloned()) else {
        return;
    };
    // `player.getInventory().placeItemBackInInventory(heldItem)`: the placard lets go only of
    // what the player has.
    let count = stack.count();
    let rest = crate::glue::items::place_back(&mut *lv.host, player, stack);
    if rest.as_ref().is_some_and(|r| r.count() == count) {
        return;
    }
    with(dim, |d| {
        match rest {
            Some(rest) => d.placards.insert(pos, rest),
            None => d.placards.remove(&pos),
        };
        d.shown.push(pos);
    });
    persist::mark_pos_unsaved(dim, pos);
    lv.block_sound("minecraft:entity.item_frame.remove_item", pos, 1.0, 1.0);
}

/// Table cloths: `TableClothBlock.useItemOn`.
struct TableCloth;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for TableCloth {
    /// `TableClothBlock.canSurvive`: anywhere (its carpet template needs a block below).
    fn can_survive(
        &self,
        _level: crate::platform::LevelSide<'_>,
        _event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        Some(true)
    }

    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return predict_cloth(event.click);
        };
        if event.click.stack.is_none() {
            return Some(InteractionResult::TryWithEmptyHand);
        }
        use_cloth(host, event.click, event.state)
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return Some(InteractionResult::Pass);
        };
        use_cloth(host, event.click, event.state)
    }
}

/// `TableClothBlock.useItemOn` on the client (`block_use::table_cloth`).
fn predict_cloth(click: &BlockClick<'_>) -> Option<InteractionResult> {
    let answer = create_engine::block_use::table_cloth(click.hit.face == [0, -1, 0]);
    Some(answer.map_or(
        InteractionResult::TryWithEmptyHand,
        crate::glue::click_result,
    ))
}

/// Not from below, by a player who may build: a cloth item (not sneaking) goes on the nearest
/// free side of the clicked one (`PlacementHelper`); anything else is the cloth's own use
/// (`stock::shop`: its items and its shop).
fn use_cloth(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
    state: crate::platform::BlockState,
) -> Option<InteractionResult> {
    // `TableClothBlockEntity.use` reads the main hand: the off hand's click (a client that
    // didn't take the main hand's asks for both) leaves the cloth alone.
    if click.hit.face == [0, -1, 0] || click.hand != Hand::Main {
        return None;
    }
    let mut dimension = String::new();
    let (player, mut lv) = clicked(host, click, &mut dimension)?;
    if player.may_build(&*lv.host) != Some(true) {
        return None;
    }
    let has_entity = super::prop(&*lv.host, state, "entity").as_deref() == Some("true");
    let Some(stack) = click.stack.filter(|s| {
        let id = s.item().name(&*lv.host);
        id.starts_with("create:") && id.ends_with("_table_cloth")
    }) else {
        return crate::glue::stock::shop::use_cloth(&mut lv, player, click, has_entity);
    };
    if sneaking(&*lv.host, player) {
        return None;
    }
    let item = stack.item();
    let Some(at) = cloth_target(&lv, click.pos, click.hit.point) else {
        return Some(InteractionResult::Success);
    };
    let Some(state) = lv
        .host
        .item_block(item)
        .and_then(|b| lv.host.block_state_default(b))
    else {
        return Some(InteractionResult::Success);
    };
    Some(kept(place_in_world(&mut lv, player, click, at, state)))
}

/// `TableClothBlock.PlacementHelper.getOffset`: the free side of the cloth at `pos` nearest the
/// hit `point`.
fn cloth_target(lv: &ServerLevel<'_>, pos: [i32; 3], point: [f64; 3]) -> Option<[i32; 3]> {
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    let facts = lv.host.block_states();
    decor::table_cloth_directions(hit)
        .into_iter()
        .map(|d| add(pos, d))
        .find(|p| {
            lv.block_state(*p)
                .is_some_and(|s| facts.replaceable(s) == Some(true))
        })
}

/// `SailBlock.PlacementHelper.getOffset`: the free side nearest the hit `point` of the sail at
/// `pos` facing `facing`, in its plane.
fn sail_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    point: [f64; 3],
    facing: Dir,
) -> Option<[i32; 3]> {
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    let facts = lv.host.block_states();
    create_engine::place::ordered_by_distance(hit, |d| d.axis() != facing.axis())
        .into_iter()
        .map(|d| add(pos, d))
        .find(|p| {
            lv.block_state(*p)
                .is_some_and(|s| facts.replaceable(s) == Some(true))
        })
}

/// The cloth, sail and girder helpers' targets for the indicator (`PlacementClient`).
pub(crate) fn helper_target(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    point: [f64; 3],
    item: &str,
) -> Option<crate::glue::interaction::HelperTarget> {
    let (block, info) = lv
        .block_state(pos)
        .and_then(states::id)
        .and_then(block_of)?;
    if item.starts_with("create:")
        && item.ends_with("_table_cloth")
        && super::cloth::is_cloth(block)
    {
        // `s -> s`: the cloth's own state.
        return cloth_target(lv, pos, point).map(|at| (at, Vec::new()));
    }
    if is_sail(block) && create_engine::block_use::sail_item(item) {
        let facing = info.facing?;
        return sail_target(lv, pos, point, facing).map(|at| {
            (
                at,
                vec![(
                    "facing",
                    create_engine::copycat::dir_name(facing).to_owned(),
                )],
            )
        });
    }
    girders::helper_target(lv, player, pos, point, item)
}

/// Sails and sail frames: `SailBlock.useItemOn`.
struct Sail;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Sail {
    /// Not sneaking, a sail or sail frame goes on the nearest free side of the clicked one in
    /// its plane, facing its way (`SailBlock.PlacementHelper`); shears make sails frames and a
    /// dye gives cloth sails its colour (`applyDye`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        match host {
            crate::platform::HostSide::Server(host) => use_sail(host, event.state, click),
            crate::platform::HostSide::Client(host) => {
                let stack = click.stack?;
                let player = host.player(click.player)?;
                create_engine::block_use::sail(
                    player.may_build(&*host) == Some(true),
                    sneaking(&*host, player),
                    &stack.item().name(&*host),
                    super::create_block(&*host, event.state)? == Block::SailFrame,
                )
                .map(crate::glue::click_result)
            }
        }
    }
}

/// [`Sail`]'s click on the server.
pub(in crate::glue) fn use_sail(
    host: &mut dyn ServerHost,
    _: crate::platform::BlockState,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let stack = click.stack?;
    let item = stack.item();
    let id = item.name(&*host);
    let mut dimension = String::new();
    let (player, mut lv) = clicked(host, click, &mut dimension)?;
    let pos = click.pos;
    let (block, info) = lv
        .block_state(pos)
        .and_then(states::id)
        .and_then(block_of)?;
    let facing = info.facing?;
    let hit = local(click).map(|v| v - 0.5);
    let helped = create_engine::block_use::sail_item(&id);
    if helped && !sneaking(&*lv.host, player) && player.may_build(&*lv.host) == Some(true) {
        let free = sail_target(&lv, pos, click.hit.point, facing);
        let facing_name = super::super::kinetics::dir_name(facing);
        let state = lv
            .host
            .item_block(item)
            .and_then(|b| lv.host.block_state_default(b))
            .and_then(|s| with_props(&*lv.host, s, &[("facing", facing_name)]));
        if let (Some(at), Some(state)) = (free, state) {
            return Some(kept(place_in_world(&mut lv, player, click, at, state)));
        }
        return Some(InteractionResult::Success);
    }
    let color = match id.as_str() {
        "minecraft:shears" => None,
        _ if block == Block::SailFrame => return None,
        other => Some(
            other
                .strip_prefix("minecraft:")?
                .strip_suffix("_dye")?
                .to_owned(),
        ),
    };
    let pitch = match color {
        None => 1.0,
        Some(_) => {
            let r = lv
                .level
                .with_random(&mut *lv.host, |r| r.next_float())
                .unwrap_or(0.5);
            1.1 - r * 0.2
        }
    };
    let sound = match color {
        None => "minecraft:entity.sheep.shear",
        Some(_) => "minecraft:item.dye.use",
    };
    lv.block_sound(sound, pos, 1.0, pitch);
    let name = match &color {
        None => "create:sail_frame".to_owned(),
        Some(c) => format!("create:{c}_sail"),
    };
    let facing_name = super::super::kinetics::dir_name(facing);
    let Some(new_state) = lv
        .host
        .block_state_id(&format!("{name}[facing={facing_name}]"))
    else {
        return Some(InteractionResult::Success);
    };
    let state = lv.block_state(pos)?;
    let targets = {
        let lv = &lv;
        create_engine::decor::sail_dye_targets(
            pos,
            facing.axis(),
            hit,
            state != new_state,
            color.is_some(),
            |p| {
                let s = lv.block_state(p)?;
                let (b, i) = states::id(s).and_then(block_of)?;
                is_sail(b).then_some(create_engine::decor::SailSide {
                    frame: b == Block::SailFrame,
                    same_facing: i.facing == Some(facing),
                    same_state: s == state,
                })
            },
        )
    };
    for at in targets {
        lv.put(at, new_state);
    }
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod deployer_tests {
    use super::*;
    use crate::glue::deployer_clicks::{FAKE, PLAYER, POS, clear, coal, middle, place, run};
    use crate::glue::trains::test_server::BlockUse;

    const USES: &[BlockUse] = &[use_item, use_empty];
    const COAL: &str = "minecraft:coal";

    #[test]
    fn a_ladder_goes_below_another() {
        const ANDESITE: &str = "create:andesite_ladder[facing=north,waterlogged=false]";
        const COPPER: &str = "create:copper_ladder[facing=north,waterlogged=false]";
        run(
            "glue::decor::clicks::deployer_tests::a_ladder_goes_below_another",
            &[(ANDESITE, 0), (COPPER, 0)],
            &["create:copper_ladder"],
            |s| {
                let uses: &[BlockUse] = &[crate::glue::decor::ladders::use_ladder];
                let held = s.stack("create:copper_ladder", 2);
                let block = s.state(COPPER).block();
                s.block_items.push((block, held.item()));
                let below = [POS[0], POS[1] - 1, POS[2]];
                place(s, POS, ANDESITE);
                for uuid in [PLAYER, FAKE] {
                    clear(s, below);
                    assert!(
                        s.click(uuid, Some(&held), middle(Dir::North), uses)
                            .consumes_action()
                    );
                    assert_eq!(s.level().block_state(below), Some(s.state(COPPER)));
                    assert_eq!(s.carried(uuid), [("create:copper_ladder".to_owned(), 1)]);
                }
            },
        );
    }

    #[test]
    fn a_shaft_takes_a_bracket() {
        const SHAFT: &str = "create:shaft[axis=x,waterlogged=false]";
        run(
            "glue::decor::clicks::deployer_tests::a_shaft_takes_a_bracket",
            &[(SHAFT, 0)],
            &[],
            |s| {
                place(s, POS, SHAFT);
                let held = s.stack("create:metal_bracket", 2);
                for uuid in [PLAYER, FAKE] {
                    with(0, |d| d.brackets.clear());
                    s.act(uuid, Some(&held));
                    super::super::brackets::use_bracket(
                        s,
                        (uuid, crate::platform::Hand::Main),
                        (POS, Dir::North.offset()),
                        decor::BracketBlock::Metal,
                    );
                    assert!(with(0, |d| d.brackets.contains_key(&POS)));
                    assert_eq!(s.carried(uuid), [("create:metal_bracket".to_owned(), 1)]);
                }
            },
        );
    }

    #[test]
    fn a_placard_takes_one_item() {
        const PLACARD: &str = "create:placard[face=wall,facing=north,powered=false]";
        const PULSED: &str = "create:placard[face=wall,facing=north,powered=true]";
        run(
            "glue::decor::clicks::deployer_tests::a_placard_takes_one_item",
            &[(PLACARD, 0), (PULSED, 1)],
            &[],
            |s| {
                let held = s.stack(COAL, 3);
                for uuid in [PLAYER, FAKE] {
                    place(s, POS, PLACARD);
                    with(0, |d| d.placards.clear());
                    let click = |s: &mut crate::glue::trains::test_server::TestServer| {
                        s.click(uuid, Some(&held), middle(Dir::North), USES)
                            .consumes_action()
                    };
                    assert!(click(s));
                    let shown = with(0, |d| d.placards.get(&POS).map(|s| s.count()));
                    assert_eq!((shown, s.carried(uuid)), (Some(1), coal(2)));
                    // The same item again pulses it and stays in hand.
                    assert!(click(s));
                    assert_eq!(s.level().block_state(POS), Some(s.state(PULSED)));
                    assert_eq!(s.carried(uuid), coal(3));
                }
            },
        );
    }

    #[test]
    fn a_desk_bell_rings() {
        const BELL: &str = "create:desk_bell[facing=up,powered=false]";
        const RUNG: &str = "create:desk_bell[facing=up,powered=true]";
        run(
            "glue::decor::clicks::deployer_tests::a_desk_bell_rings",
            &[(BELL, 0), (RUNG, 1)],
            &[],
            |s| {
                let held = s.stack(COAL, 2);
                for uuid in [PLAYER, FAKE] {
                    place(s, POS, BELL);
                    s.click(uuid, Some(&held), middle(Dir::Up), USES);
                    assert_eq!(s.level().block_state(POS), Some(s.state(RUNG)));
                    assert_eq!(s.carried(uuid), coal(2));
                }
            },
        );
    }

    #[test]
    fn a_girder_takes_a_shaft() {
        const GIRDER: &str =
            "create:metal_girder[axis=y,bottom=false,top=false,waterlogged=false,x=false,z=false]";
        const ENCASED: &str =
            "create:metal_girder_encased_shaft[axis=z,bottom=false,top=false,waterlogged=false]";
        run(
            "glue::decor::clicks::deployer_tests::a_girder_takes_a_shaft",
            &[(GIRDER, 0), (ENCASED, 0)],
            &[],
            |s| {
                let shafts = s.stack("create:shaft", 2);
                for uuid in [PLAYER, FAKE] {
                    place(s, POS, GIRDER);
                    s.click(uuid, Some(&shafts), middle(Dir::North), USES);
                    assert_eq!(s.level().block_state(POS), Some(s.state(ENCASED)));
                    assert_eq!(s.carried(uuid), [("create:shaft".to_owned(), 1)]);
                }
            },
        );
    }

    /// `ClipboardBlock.useItemOn`: `breakAndCollect` returns for a fake player, and only a real
    /// one gets the screen; the click is taken all the same.
    #[test]
    fn a_clipboard_stays_on_its_wall() {
        const BOARD: &str = "create:clipboard[face=wall,facing=north,written=true]";
        run(
            "glue::decor::clicks::deployer_tests::a_clipboard_stays_on_its_wall",
            &[(BOARD, 0)],
            &[],
            |s| {
                s.tells_all = true;
                let board = s.stack("create:clipboard", 1);
                place(s, POS, BOARD);
                for sneaking in [false, true] {
                    s.sneaking = sneaking;
                    with(0, |d| d.clipboards.insert(POS, board.clone()));
                    assert!(
                        s.click(FAKE, None, middle(Dir::North), USES)
                            .consumes_action()
                    );
                    assert!(with(0, |d| d.clipboards.contains_key(&POS)));
                    assert_eq!(s.carried(FAKE), []);
                }
                s.click(PLAYER, None, middle(Dir::North), USES);
                assert!(with(0, |d| !d.clipboards.contains_key(&POS)));
                assert_eq!(s.carried(PLAYER), [("create:clipboard".to_owned(), 1)]);
            },
        );
    }

    /// `ClipboardBlock.breakAndCollect`: one clipboard with its name, whatever the hand holds and
    /// however full the inventory; none when the block stays.
    #[test]
    fn a_clipboard_taken_down_is_given_once() {
        use crate::glue::subsystem::Subsystem as _;
        use crate::platform::{GameMode, prelude::ServicesServerHost as _};
        const BOARD: &str = "create:clipboard[face=wall,facing=north,written=true]";
        run(
            "glue::decor::clicks::deployer_tests::a_clipboard_taken_down_is_given_once",
            &[(BOARD, 0)],
            &[],
            |s| {
                let mut board = s.stack("create:clipboard", 1);
                let name = crate::platform::Tag::String("Plans".into());
                board
                    .apply_components(&crate::platform::Compound::from([(
                        "minecraft:custom_name".into(),
                        name,
                    )]))
                    .unwrap();
                let coal = s.stack(COAL, 64);
                s.sneaking = true;
                s.tells_all = true;
                let modes = [GameMode::Survival, GameMode::Creative];
                let cases = modes.into_iter().flat_map(|mode| {
                    [(true, 0), (true, 1), (true, 36), (false, 0)].map(|(l, n)| (mode, l, n))
                });
                for (mode, left, full) in cases {
                    for refused in [true, false] {
                        let case = format!("{mode:?}, left {left}, {full} full, refused {refused}");
                        s.refuse.clear();
                        with(0, |d| d.clipboards.clear());
                        clear(s, POS);
                        place(s, POS, BOARD);
                        with(0, |d| d.clipboards.insert(POS, board.clone()));
                        s.empty(PLAYER);
                        s.set_game_mode(PLAYER, mode);
                        s.act(PLAYER, None);
                        let player = s.players().acting_player().unwrap();
                        for slot in 0..full {
                            player
                                .set_inventory_slot(s, slot, Some(coal.clone()))
                                .unwrap();
                        }
                        s.dropped.clear();
                        if refused {
                            s.refuse.insert(POS);
                        }
                        let hand = (full > 0).then_some(&coal);
                        // A creative player's click breaks a block without `attack`.
                        let breaks = left && mode == GameMode::Creative;
                        if left {
                            let cancelled = s.left_click(PLAYER, hand, (POS, Dir::North));
                            assert_eq!(cancelled, !breaks, "{case}");
                        } else {
                            s.click(PLAYER, hand, middle(Dir::North), USES);
                        }
                        crate::glue::decor::Decor.level_tick(&mut s.level());
                        let carried = player.inventory_slots(&*s).unwrap();
                        let given = carried.iter().filter(|(_, c)| *c == board).count();
                        let dropped: u32 = s.dropped.iter().map(|d| d.1).sum();
                        let stays = refused || breaks;
                        let want = match (stays, full) {
                            (true, _) => (0, 0),
                            (false, 36) => (0, 1),
                            (false, _) => (1, 0),
                        };
                        assert_eq!((given, dropped), want, "{case}");
                        let kept = with(0, |d| d.clipboards.get(&POS).cloned());
                        assert_eq!(kept, stays.then(|| board.clone()), "{case}");
                    }
                }
            },
        );
    }

    /// `PlacardBlock.attack`: with no room its item lies at the player. A creative player's click
    /// does not run it.
    #[test]
    fn a_placard_s_item_is_never_lost() {
        use crate::platform::{GameMode, prelude::ServicesServerHost as _};
        const PLACARD: &str = "create:placard[face=wall,facing=north,powered=false]";
        run(
            "glue::decor::clicks::deployer_tests::a_placard_s_item_is_never_lost",
            &[(PLACARD, 0)],
            &["create:shaft"],
            |s| {
                let (coal, shown) = (s.stack(COAL, 64), s.stack("create:shaft", 1));
                place(s, POS, PLACARD);
                for mode in [GameMode::Survival, GameMode::Creative] {
                    with(0, |d| d.placards.insert(POS, shown.clone()));
                    s.act(PLAYER, None);
                    s.set_game_mode(PLAYER, mode);
                    let player = s.players().acting_player().unwrap();
                    for slot in 0..36 {
                        player
                            .set_inventory_slot(s, slot, Some(coal.clone()))
                            .unwrap();
                    }
                    s.dropped.clear();
                    assert!(!s.left_click(PLAYER, Some(&coal), (POS, Dir::North)));
                    let dropped: Vec<u32> = s.dropped.iter().map(|d| d.1).collect();
                    let taken = mode == GameMode::Survival;
                    assert_eq!(dropped, vec![1; usize::from(taken)], "{mode:?}");
                    assert_eq!(with(0, |d| d.placards.is_empty()), taken, "{mode:?}");
                }
                // A mod cancels the toss: the item stays on the placard.
                with(0, |d| d.placards.insert(POS, shown.clone()));
                s.set_game_mode(PLAYER, GameMode::Survival);
                s.tosses_cancelled = true;
                assert!(!s.left_click(PLAYER, Some(&coal), (POS, Dir::North)));
                assert_eq!(with(0, |d| d.placards.get(&POS).cloned()), Some(shown));
            },
        );
    }

    /// #1376: a burner made from an empty one, with no room for it and its toss cancelled by a mod,
    /// in creative too.
    #[test]
    fn a_burner_nobody_can_throw_falls_where_the_player_stands() {
        use crate::platform::{GameMode, prelude::ServicesServerHost as _};
        run(
            "glue::decor::clicks::deployer_tests::a_burner_nobody_can_throw_falls_where_the_player_stands",
            &[],
            &["create:blaze_burner"],
            |s| {
                let coal = s.stack(COAL, 64);
                for mode in [GameMode::Survival, GameMode::Creative] {
                    s.act(PLAYER, None);
                    s.set_game_mode(PLAYER, mode);
                    let player = s.players().acting_player().unwrap();
                    for slot in 0..36 {
                        player
                            .set_inventory_slot(s, slot, Some(coal.clone()))
                            .unwrap();
                    }
                    s.tosses_cancelled = true;
                    s.dropped.clear();
                    crate::glue::decor::give(s, player, "create:blaze_burner");
                    let dropped: Vec<u32> = s.dropped.iter().map(|d| d.1).collect();
                    assert_eq!(dropped, [1], "{mode:?}");
                }
            },
        );
    }

    #[test]
    fn a_crate_s_supply_and_a_hatch_s_filter() {
        const CRATE: &str = "create:creative_crate";
        const HATCH: &str = "create:item_hatch[facing=north,open=false,waterlogged=false]";
        run(
            "glue::decor::clicks::deployer_tests::a_crate_s_supply_and_a_hatch_s_filter",
            &[(CRATE, 0), (HATCH, 0)],
            &[],
            |s| {
                let held = s.stack(COAL, 2);
                let wrench = s.stack("create:wrench", 1);
                let supply = || with(0, |d| d.supplies.contains_key(&POS));
                place(s, POS, CRATE);
                s.click(PLAYER, Some(&held), middle(Dir::North), USES);
                assert!(!supply());
                // Neither slot is sided: a deployer reaches it from any face.
                for face in [Dir::North, Dir::Up] {
                    assert!(
                        s.click(FAKE, Some(&held), middle(face), USES)
                            .consumes_action()
                    );
                    assert!(supply());
                    assert!(
                        s.click(FAKE, Some(&wrench), middle(face), USES)
                            .consumes_action()
                    );
                    assert!(supply());
                    s.click(FAKE, None, middle(face), USES);
                    assert!(!supply());
                }
                let filter = || with(0, |d| d.hatch_filters.contains_key(&POS));
                place(s, POS, HATCH);
                assert!(
                    s.click(FAKE, Some(&held), middle(Dir::South), USES)
                        .consumes_action()
                );
                assert!(filter());
                assert_eq!(s.carried(FAKE), coal(2));
            },
        );
    }
    /// `IWrenchableWithBracket.onWrenched`.
    #[test]
    fn a_wrench_takes_a_bracket_off() {
        const SHAFT: &str = "create:shaft[axis=x,waterlogged=false]";
        run(
            "glue::decor::clicks::deployer_tests::a_wrench_takes_a_bracket_off",
            &[(SHAFT, 0)],
            &[],
            |s| {
                place(s, POS, SHAFT);
                let wrench = s.stack("create:wrench", 1);
                let uses: &[BlockUse] = &[|h, _, c| super::super::brackets::unbracket(h, c)];
                for uuid in [PLAYER, FAKE] {
                    let b = decor::Bracket {
                        block: decor::BracketBlock::Wooden,
                        facing: Dir::Up,
                        along_first: true,
                        kind: decor::BracketKind::Shaft,
                    };
                    with(0, |d| d.brackets.insert(POS, b));
                    s.click(uuid, Some(&wrench), middle(Dir::Up), uses);
                    assert!(with(0, |d| d.brackets.is_empty()));
                    assert_eq!(
                        s.carried(uuid),
                        [
                            ("create:wrench".to_owned(), 1),
                            ("create:wooden_bracket".to_owned(), 1)
                        ]
                    );
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::PlayersHost as _;
    use crate::platform::{BlockHit, LevelDimension, LogicalSide};

    const PLAYER: u128 = 0xA11CE;
    const AT: [i32; 3] = [0, 64, 0];
    const PLACARD: &str = "create:placard[face=wall,facing=north,powered=false,waterlogged=false]";
    const PLACARD_ON: &str =
        "create:placard[face=wall,facing=north,powered=true,waterlogged=false]";
    const PACKAGE_FILTER: &str = "create:package_filter";
    const PACKAGE: &str = "create:cardboard_package_12x12";
    const COAL: &str = "minecraft:coal";

    fn addressed(s: &TestServer, id: &str, address: &str) -> ItemStack {
        let mut stack = s.stack_of(id, 1);
        crate::glue::items::set_custom(
            &mut stack,
            &[(
                create_engine::package::ADDRESS_KEY,
                Some(crate::platform::Tag::String(address.into())),
            )],
        );
        stack
    }

    fn click_at(stack: &ItemStack) -> BlockClick<'_> {
        crate::platform::__private::parts_installation::block_click(
            LogicalSide::Server,
            LevelDimension::Overworld,
            AT,
            BlockHit::new([0.5, 64.5, 0.5], [0, 0, -1], false),
            Hand::Main,
            Some(stack),
            (PLAYER, 0),
        )
    }

    /// `PlacardBlock.useItemOn`: the item on a placard is tested, a filter item through what it
    /// lets through and anything else by its item and components.
    #[test]
    fn a_placard_takes_what_the_filter_it_holds_lets_through() {
        isolated_assembly(
            "glue::decor::clicks::tests::a_placard_takes_what_the_filter_it_holds_lets_through",
            || {
                let extra = [(PLACARD, 0), (PLACARD_ON, 1)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    s.join(PLAYER);
                    s.standing = vec![(PLAYER, [0.5, 64.0, 0.5])];
                    s.place(AT, PLACARD);
                    let player = s.player(PLAYER).unwrap();
                    let on = s.state(PLACARD_ON);

                    // A package filter for A1 takes a package addressed A1 ...
                    let filter = addressed(&s, PACKAGE_FILTER, "A1");
                    let wanted = addressed(&s, PACKAGE, "A1");
                    with(0, |d| {
                        d.placards.insert(AT, filter.clone());
                    });
                    let click = click_at(&wanted);
                    assert_eq!(
                        use_placard(&mut s.level(), player, &click, false),
                        InteractionResult::Success
                    );
                    assert_eq!(s.level().block_state(AT), Some(on));

                    // ... and denies one addressed elsewhere.
                    s.place(AT, PLACARD);
                    let other = addressed(&s, PACKAGE, "B2");
                    let click = click_at(&other);
                    assert_eq!(
                        use_placard(&mut s.level(), player, &click, false),
                        InteractionResult::Success
                    );
                    assert_eq!(s.level().block_state(AT), Some(s.state(PLACARD)));

                    // Anything else is the same item and components, as before.
                    with(0, |d| {
                        d.placards.insert(AT, s.stack_of(COAL, 1));
                    });
                    let coal = s.stack_of(COAL, 1);
                    let click = click_at(&coal);
                    assert_eq!(
                        use_placard(&mut s.level(), player, &click, false),
                        InteractionResult::Success
                    );
                    assert_eq!(s.level().block_state(AT), Some(on));
                });
            },
        );
    }
}
