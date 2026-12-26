//! Create's copper shingles and tiles (`CopperBlockSet`): they weather into Create's next age
//! (`ChangeOverTimeBlock.changeOverTime` with `CopperRegistries.addWeathering`), an axe scrapes
//! them back an age or takes their wax off (`AxeItem`'s scrape and wax-off, through
//! `getToolModifiedState`), and honeycomb waxes them (`HoneycombItem.useOn`). Vanilla's code
//! steps only vanilla's copper; these are Create's chains, from the engine.

use super::super::server::ServerLevel;
use super::super::states;
use super::{create_block, player_dimension, use_one};
use crate::platform::{
    BlockState, Flow, GameEventContext, Host, HostSide, InteractionResult, ItemPart, LevelHost,
    LevelWriteHost, RandomTickEvent, Registrar, ToolAbility, ToolModifiedStateEvent, UseOnEvent,
    WeatheringAge,
};
use create_engine::Block;
use create_engine::decor;

pub(super) fn register(r: &mut dyn Registrar) {
    for &block in Block::ALL.iter() {
        if weathering(block) || decor::copper_unwaxed(block).is_some() {
            states::block_part(r, block, Copper);
        }
    }
    let honeycomb = r.item_key("minecraft:honeycomb");
    r.item_part(honeycomb, Honeycomb);
}

/// One of Create's weathering copper blocks: an age in a chain, not waxed.
fn weathering(b: Block) -> bool {
    decor::copper_unwaxed(b).is_none()
        && (decor::copper_next(b).is_some() || decor::copper_previous(b).is_some())
}

/// `state` as block `to`, its properties kept (`Block.withPropertiesOf`).
fn as_block(host: &dyn Host, state: BlockState, to: Block) -> Option<BlockState> {
    let text = host.block_state_string(state)?;
    let (_, props) = states::split(&text);
    super::state_with(host, to, &props)
}

/// `state` of one of Create's copper blocks waxed (`HoneycombItem.getWaxed`).
pub(crate) fn waxed(host: &dyn Host, state: BlockState) -> Option<BlockState> {
    let block = create_block(host, state)?;
    as_block(host, state, decor::copper_waxed(block)?)
}

/// `state` as block `to` with its properties, read off the level.
fn as_block_on(level: &dyn LevelHost, state: BlockState, to: Block) -> Option<BlockState> {
    let text = level.state_string(state)?;
    let (_, props) = states::split(&text);
    let base = level.block_state_default(states::key(to))?;
    props
        .iter()
        .try_fold(base, |s, (k, v)| level.state_with_property(s, k, v))
}

struct Copper;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Copper {
    /// `ChangeOverTimeBlock.changeOverTime`: vanilla's chance and neighbour rule, into Create's
    /// next age. Vanilla's own random tick (which would look for vanilla's next copper) is
    /// skipped.
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        let Some(id) = level.state_block(event.state).map(str::to_owned) else {
            return Flow::Continue;
        };
        let Some(block) = id.strip_prefix("create:").and_then(Block::from_name) else {
            return Flow::Continue;
        };
        let Some(next) = decor::copper_next(block) else {
            return Flow::Continue;
        };
        let Some(age) = level.block_states().weathering_age(event.state) else {
            return Flow::Continue;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let grown = change_over_time(level, pos, age);
        if grown && let Some(to) = as_block_on(&*level, event.state, next) {
            level.set_block(pos, to, super::super::server::update_all());
        }
        Flow::Cancel
    }

    /// `AxeItem.evaluateNewBlockState`: scraping steps Create's copper back an age, wax-off
    /// takes its wax; the axe's sound, level event, wear and game event are the game's.
    fn tool_modified_state(&self, host: &dyn Host, event: &mut ToolModifiedStateEvent<'_>) -> Flow {
        let Some(block) = create_block(host, event.state) else {
            return Flow::Continue;
        };
        let to = match event.tool.ability {
            ToolAbility::AxeScrape => decor::copper_previous(block),
            ToolAbility::AxeWaxOff => decor::copper_unwaxed(block),
            _ => None,
        };
        if let Some(to) = to.and_then(|b| as_block(host, event.state, b)) {
            *event.final_state = Some(to);
        }
        Flow::Continue
    }
}

/// The chance draws of `changeOverTime` for a block of age `own` at `pos`, from the level's own
/// stream: whether it ages.
fn change_over_time(level: &mut dyn LevelWriteHost, pos: [i32; 3], own: WeatheringAge) -> bool {
    if level
        .with_random(|r| r.next_float())
        .is_none_or(|f| f >= 0.056_888_89)
    {
        return false;
    }
    let Some(chance) = neighbour_chance(&*level, pos, own) else {
        return false;
    };
    let modifier = if own == WeatheringAge::Unaffected {
        0.75
    } else {
        1.0
    };
    level
        .with_random(|r| r.next_float())
        .is_some_and(|f| f < chance * chance * modifier)
}

/// `getNextState`'s look round `pos`: None when a younger block is near, else the share of older
/// ones.
fn neighbour_chance(level: &dyn LevelHost, pos: [i32; 3], own: WeatheringAge) -> Option<f32> {
    let facts = level.block_states();
    let (mut same, mut older) = (0u32, 0u32);
    for x in -4i32..=4 {
        for y in -4i32..=4 {
            for z in -4i32..=4 {
                if x.abs() + y.abs() + z.abs() > 4 || (x, y, z) == (0, 0, 0) {
                    continue;
                }
                let at = [pos[0] + x, pos[1] + y, pos[2] + z];
                let Some(age) = level.block_state(at).and_then(|s| facts.weathering_age(s)) else {
                    continue;
                };
                match age.cmp(&own) {
                    std::cmp::Ordering::Less => return None,
                    std::cmp::Ordering::Greater => older += 1,
                    std::cmp::Ordering::Equal => same += 1,
                }
            }
        }
    }
    Some((older + 1) as f32 / (older + same + 1) as f32)
}

/// Honeycomb on Create's copper: `HoneycombItem.useOn`.
struct Honeycomb;

#[crate::platform::sunrise_part]
impl ItemPart for Honeycomb {
    /// Into Create's waxed twin: the `item_used_on_block` trigger, one honeycomb used (not in
    /// creative), the block changed, the `block_change` game event and the wax-on level event
    /// (3003: its particles and sound).
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                let state = host
                    .level(host.dimension())?
                    .block_state(&*host, event.pos)?;
                let block = create_block(&*host, state)?;
                return decor::copper_waxed(block).map(|_| InteractionResult::Success);
            }
        };
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = player_dimension(&*host, player)?;
        let mut lv = ServerLevel::new(host, &dimension)?;
        let pos = event.pos;
        let state = lv.block_state(pos)?;
        let block = create_block(&*lv.host, state)?;
        let waxed = as_block(&*lv.host, state, decor::copper_waxed(block)?)?;
        if !lv.put(pos, waxed) || !use_one(&mut *lv.host, player, event.hand) {
            return None;
        }
        let _ = player.trigger_item_used_on_block(&mut *lv.host, pos, event.stack);
        let context = GameEventContext {
            source_entity: Some(player.entity()),
            affected_state: Some(waxed),
        };
        lv.level.game_event(
            &mut *lv.host,
            "minecraft:block_change",
            super::center(pos),
            context,
        );
        lv.level.level_event(&mut *lv.host, 3003, pos, 0);
        Some(InteractionResult::Success)
    }
}
