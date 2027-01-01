//! Create's processing machines: millstone, press, blaze burner, basin and mixer, drill, saw,
//! crushing wheels, encased fan and nozzle, deployer and mechanical crafter. Their rules are the
//! engine's (`create_engine::{processing, press, basin, ..}`); this module reads the world for
//! them, runs them in the level tick, and writes back: item slots of the block entities
//! (`containers`), item entities, the blocks they break and place.
//!
//! The machines live in the `create:kinetic` block entity type; their slots are declared on it
//! (`containers`). Recipes are read once per data load (`recipes`, on `tags_updated`).
//!
//! The clicks on the machines are the shared `right_click_block`, the
//! wrench's on a deployer and a crafter's edge among them; items landing on a basin or a saw
//! are those blocks' `item_after_vertical_collision`. Some functions here are what other
//! subsystems call: the sequenced assembly steps the spout
//! runs on a belt or depot (`sequenced_*`), basins' tanks, a stack's sequenced
//! progress. The machines over a belt answer `Subsystem::belt_process`; a crafter's group takes
//! items through its `ITEMS` handler (`crafter::provide_items`), whoever puts them in.
//! The saw, the crushing wheels and the crafter hand their results to whatever takes items from
//! that side (`DirectBeltInputBehaviour`: a belt, depot, funnel, chute, drain or machine) through
//! logistics' `insert_into_from`, which in turn hands belts' items to upward saws, basins,
//! millstones and crushing wheels (`belt_input`). A basin turns its spout toward such a taker
//! diagonally below it (`spoutput`). The basin's, the upward saw's and the deployer's filter
//! slots are `filtering`'s.
//!
//! A blaze burner carried by a moving structure is drawn by the structure's anchor
//! (`burner_draw::draw_moving`): its blaze looks along a train's way or at the player.

pub(crate) mod addon;
pub(crate) mod addon_recipes;
pub(super) mod air;
mod application;
pub(crate) mod assembly_steps;
pub(crate) mod automation;
pub(crate) mod basin;
pub(crate) mod burner_draw;
pub(super) mod carried;
pub(crate) mod client;
mod containers;
pub(super) use containers::deployer_overflow;
pub(crate) mod crafter;
pub(crate) mod crusher;
pub(crate) mod crusher_client;
#[cfg(test)]
mod data_tests;
pub(super) mod deployer;
mod fan;
mod grid_stacks;
#[cfg(test)]
mod journal_tests;
pub(crate) use fan::flow_limit_from;
pub(crate) mod filtering;
mod fist;
pub(crate) mod fx;
pub(super) mod millstone;
mod operator;
pub(crate) mod persist;
pub(in crate::glue) mod press;
pub(crate) mod recipe_forms;
pub mod recipes;
pub(crate) mod saw;
pub(crate) mod sequenced_api;
mod special_crafting;
mod spoutput;
pub(crate) mod stacks;
pub(crate) mod toolbelt;
mod toolbox_lid;

pub use containers::TOOLBOX_TYPE;
// A deployer riding a contraption (`DeployerMovementBehaviour`) acts and is carried as one in
// the world does.
pub(crate) use crafter::crafter_handler_insert;
pub(crate) use crafter::edge_looked_at;
pub(crate) use deployer::acting_for;
pub(crate) use deployer::activate as activate_deployer;
#[cfg(test)]
pub(crate) use deployer::as_deployer;
#[cfg(test)]
pub(crate) use deployer::attack_block as deployer_attacks;
pub(crate) use deployer::held_stack as deployer_held_stack;
pub(crate) use deployer::item_stack as deployer_item_stack;
pub(crate) use deployer::may_place as deployer_may_place;
pub(crate) use deployer::set_held_stack as set_deployer_held;
pub(crate) use deployer::{hand_insert, handler_extract, handler_slots};
pub(crate) use persist::{
    deployer_of as saved_deployer, deployers_from_nbt, deployers_to_nbt, load_entity,
};
pub use press::transitional_of;
// The press's depot callbacks and its own turn, and the mixer's, in logistics' transport walk.
pub(crate) use basin::mixer_turn;
pub(crate) use crafter::crafter_turn;
pub(crate) use crusher::{
    HEARD_KEY as CRUSH_HEARD_KEY, crusher_turn, fix_pending as fix_crushers, hopper_takes, moving,
    touched as crusher_touched,
};
pub(crate) use deployer::{deployer_on_depot, deployer_turn};
pub(crate) use fan::fan_turn;
pub(crate) use fan::{
    addon_source_facing, air_source_placed, air_source_removed, ask_registered_air_source,
    refresh_air_source,
};
pub(crate) use millstone::HEARD_KEY as MILL_HEARD_KEY;
pub(crate) use millstone::millstone_turn;
pub(crate) use press::{depot_turn as press_depot_turn, press_turn};
pub(crate) use saw::{drill_turn, saw_turn};
pub(crate) use spoutput::turn as basin_turn;
pub(crate) use spoutput::{route as put_spout, take_spout, waiting_at_spout};
// What the other subsystems call: fluids (the spout on a belt
// or depot runs a sequenced assembly's filling step, pumps reach basins' tanks), logistics (a
// stack's sequenced progress onto and off a belt).
pub use press::{sequenced_on_belt, sequenced_step_on_depot};
pub use stacks::name_of;

use super::logistics::belt_stack;
use super::server::ServerLevel;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::platform::{
    BlockEntityRef, BlockPart, ClientHost, Compound, EnchantedEntityLootEvent, HostBlockStates,
    HostSide, ItemAfterVerticalCollisionEvent, ItemStack, LivingDropsEvent, PlayerRef, Registrar,
    RegistrationContext, RightClickBlockEvent, ServerHost,
};
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;
use create_engine::{Block, burner};

/// Plays the sounds the engine asked for at the centre of `pos` (Create's `playOnServer`).
pub(crate) fn play_sounds(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    source: crate::platform::SoundSource,
    sounds: Vec<create_engine::sound::Played>,
) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    for (id, volume, pitch) in sounds {
        let _ = lv
            .level
            .play_sound(&mut *lv.host, id, at, source, volume, pitch, None);
    }
}

/// `SoundEntry.play` of `entry` at `at`, for the players near it.
pub(crate) fn play_entry(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    at: [f64; 3],
    source: crate::platform::SoundSource,
    entry: &[create_engine::sound::Played],
    volume: f32,
    pitch: f32,
) {
    for (id, volume, pitch) in create_engine::sound::entry(entry, volume, pitch) {
        let _ = level.play_sound(&mut *host, id, at, source, volume, pitch, None);
    }
}

/// Plays `sounds` at `at` on this client, later when they are far (`playAt` with its distance
/// delay).
pub(crate) fn play_locally(
    host: &dyn ClientHost,
    at: [f64; 3],
    source: crate::platform::SoundSource,
    sounds: &[create_engine::sound::Played],
) {
    if sounds.is_empty() {
        return;
    }
    let delay = host
        .camera()
        .map_or(0, |c| create_engine::sound::distance_delay(c.position, at));
    for (id, volume, pitch) in sounds {
        let play = crate::platform::SoundPlay::at(id, source, at)
            .with_volume(*volume)
            .with_pitch(*pitch);
        let _ = host.play_local_sound(&play, delay);
    }
}

/// [`play_sounds`] once the transaction `tx` is kept: never for one that is given up.
pub(crate) fn play_when_kept(
    host: &mut dyn ServerHost,
    tx: &crate::platform::TransactionContext,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
    sounds: Vec<create_engine::sound::Played>,
) -> Result<(), crate::platform::InvalidTransactionContext> {
    use crate::platform::SnapshotJournal as _;
    let at = pos.map(|v| f64::from(v) + 0.5);
    crate::platform::RootCommitJournal::new(move |host: &mut dyn ServerHost| {
        for (id, volume, pitch) in &sounds {
            let source = crate::platform::SoundSource::Blocks;
            let _ = level.play_sound(&mut *host, id, at, source, *volume, *pitch, None);
        }
    })
    .update_snapshots(host, tx)
}

/// `Container.canPlaceItem` of a kinetic block entity's slots: the millstone's handler and the
/// basin's inventory (`BasinInventory.insertItem`).
pub(crate) fn can_place_item(event: &crate::platform::CanPlaceItemEvent<'_>) -> Option<bool> {
    let block = event.state.block();
    if block == super::states::key(Block::Millstone) {
        Some(millstone::admits(event.slot, event.stack))
    } else if block == super::states::key(Block::Basin) {
        Some(basin::admits(&event.entity.items, event.slot, event.stack))
    } else {
        None
    }
}

/// The deployer the engine kept at `pos` of level `dim` when it was removed
/// (`DeployerBlockEntity.discardPlayer`).
fn removed_deployer(
    dim: Option<usize>,
    pos: [i32; 3],
) -> Option<create_engine::deployer::Deployer> {
    let dim = dim?;
    with_world(|w| w.dims.get_mut(dim)?.removed_deployers.remove(&pos))?
}

/// The slots the engine kept at `pos` of level `dim` for a crushing controller or a saw that went
/// (`onRemove`, `SawBlockEntity.destroy`).
fn removed_inventory(
    dim: Option<usize>,
    pos: [i32; 3],
) -> Option<Vec<Option<create_engine::processing::Stack>>> {
    let dim = dim?;
    with_world(|w| w.dims.get_mut(dim)?.removed_inventories.remove(&pos))?
}

thread_local! {
    /// Where the deployers broken this tick threw their stacks (`spill_removed`), by the bits of
    /// the position: `entity_join_level` gives each the pickup delay `Player.drop` does.
    static THROWN: std::cell::RefCell<Vec<[u64; 3]>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `Player.drop`'s pickup delay (`ItemEntity.setPickUpDelay(40)`), which the removal effects'
/// spawn does not take.
const THROWN_PICKUP_DELAY: i32 = 40;

/// A thrown stack that joined the level at a recorded position gets `Player.drop`'s delay.
fn thrown_joined(host: &mut dyn ServerHost, event: &crate::platform::EntityJoinLevelEvent<'_>) {
    if event.kind != "minecraft:item" {
        return;
    }
    let bits = event.pos.map(f64::to_bits);
    let known = THROWN.with_borrow_mut(|t| {
        t.iter()
            .position(|p| *p == bits)
            .map(|i| t.swap_remove(i))
            .is_some()
    });
    if known && let Some(item) = host.item_entity(event.subject) {
        let _ = item.set_pickup_delay(host, THROWN_PICKUP_DELAY);
    }
}

enum Spill {
    Throw {
        eyes: [f64; 3],
        stacks: Vec<create_engine::deployer::Stack>,
    },
    Slots(Vec<Option<create_engine::processing::Stack>>),
    Basin,
}

fn machine_spill(
    state: crate::platform::BlockState,
    dim: Option<usize>,
    pos: [i32; 3],
) -> Option<Spill> {
    let block = super::states::as_create(state).unwrap_or(state).block();
    if block == super::states::key(Block::Basin) {
        return Some(Spill::Basin);
    }
    if block == super::states::key(Block::Deployer) {
        let dp = removed_deployer(dim, pos).unwrap_or_default();
        let facing = super::states::id(state)
            .and_then(|id| with_world(|w| w.table.get(id).and_then(|(_, i)| i.facing)).flatten())
            .unwrap_or(Dir::Down);
        return Some(Spill::Throw {
            eyes: create_engine::deployer::fake_position(pos, facing, dp.activated),
            stacks: create_engine::deployer::discarded(&dp, Vec::new()),
        });
    }
    if block == super::states::key(Block::CrushingWheelController)
        || block == super::states::key(Block::MechanicalSaw)
    {
        let slots = removed_inventory(dim, pos)
            .unwrap_or_else(|| vec![None; create_engine::processing::INVENTORY_SLOTS]);
        return Some(Spill::Slots(slots));
    }
    None
}

/// `CrushingWheelControllerBlock.onRemove`, `SawBlockEntity.destroy`
/// (`ItemHelper.dropContents`), `BasinBlockEntity.destroy` (`spoutputBuffer`, `Block.popResource`)
/// and `DeployerBlockEntity.discardPlayer`: the removed block's inventory, waiting spout items or
/// held stack, with its components and wear.
///
/// `BlockRemovalEffects::spawn_item` takes no pickup delay, so a deployer's throws are recorded
/// (`THROWN`) for `entity_join_level` to give `Player.drop`'s.
pub(crate) fn spill_removed(
    level: &mut dyn crate::platform::LevelRandomHost,
    event: &mut crate::platform::PreRemoveSideEffectsEvent<'_>,
) {
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    // One position exists in every level, so the engine's record of the removal is the one the
    // block was removed in (`LevelRandomHost::dimension`).
    let dim = level
        .dimension()
        .and_then(super::super::world::level_index_for_key);
    match machine_spill(event.state, dim, pos) {
        Some(Spill::Throw { eyes, stacks }) => {
            // The overflow's slots drop here, from the fake player, not where the block stood; but
            // an item the game doesn't know only the game can drop, so it then drops them all.
            let (entity, slots) = (event.entity, 0..event.entity.item_slots() as u32);
            let mut overflow: Vec<_> = slots.clone().map(|i| entity.copy_item_slot(i)).collect();
            let known = |i| overflow[i as usize].is_some() || entity.item_slot(i).is_none();
            if slots.clone().all(known) {
                event.effects.set_keep_contents(true);
            } else {
                overflow.clear();
            }
            let mut throw = |stack| {
                let Some([power, angle]) = level.with_random(|r| [r.next_float(), r.next_float()])
                else {
                    // No random to throw it with: it still lands, where a throw starts.
                    let (at, _) = create_engine::deployer::thrown_drop(eyes, 0.0, 0.0);
                    let _ = event.effects.spawn_item(stack, at, None);
                    return;
                };
                let (at, motion) = create_engine::deployer::thrown_drop(eyes, power, angle);
                if event.effects.spawn_item(stack, at, Some(motion)).is_ok() {
                    THROWN.with_borrow_mut(|t| t.push(at.map(f64::to_bits)));
                }
            };
            for st in stacks {
                if let Some(stack) = deployer::item_stack(&st, stacks::known_stack) {
                    throw(stack);
                }
            }
            for stack in overflow.into_iter().flatten() {
                throw(stack);
            }
        }
        Some(Spill::Basin) => {
            for (item, count) in spoutput::overflow_items(event.entity.nbt()) {
                if let Some(stack) = stacks::known_stack(&item, u32::from(count)) {
                    // Without a random the stack still pops, at the basin's middle.
                    let at = match level.with_random(|r| std::array::from_fn(|_| r.next_double())) {
                        Some(draws) => create_engine::basin::pop_resource_position(pos, draws),
                        None => pos.map(|v| f64::from(v) + 0.5),
                    };
                    let _ = event.effects.spawn_item(stack, at, None);
                }
            }
        }
        Some(Spill::Slots(slots)) => {
            for slot in slots {
                let stack = slot.and_then(|s| stacks::whole(&s, stacks::known_stack));
                let _ = event.effects.drop_slot(stack);
            }
        }
        None => {}
    }
}

/// What the deployers held that a removal without side effects
/// (`UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`) took.
pub(crate) fn drop_left(lv: &mut ServerLevel<'_>) -> bool {
    let left = with_world(|w| {
        let d = &mut w.dims[lv.dim];
        let removed = &mut d.removed_deployers;
        std::mem::take(&mut d.deployers_left)
            .into_iter()
            .filter_map(|(pos, facing)| Some((pos, facing, removed.remove(&pos)?)))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let any = !left.is_empty();
    for (pos, facing, gone) in left {
        throw_out(lv, pos, facing, &gone);
    }
    any
}

/// `DeployerBlockEntity.discardPlayer` of a deployer that a command replaced: its removal effects
/// didn't run, and its overflow went with the block entity (`API_GAPS.md`).
fn throw_out(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    facing: Dir,
    gone: &create_engine::deployer::Deployer,
) {
    let eyes = create_engine::deployer::fake_position(pos, facing, gone.activated);
    for st in create_engine::deployer::discarded(gone, Vec::new()) {
        let Some(stack) = deployer::item_stack(&st, stacks::known_stack) else {
            continue;
        };
        let [power, angle] = lv
            .level
            .with_random(&mut *lv.host, |r| [r.next_float(), r.next_float()])
            .unwrap_or_default();
        let (at, motion) = create_engine::deployer::thrown_drop(eyes, power, angle);
        lv.drop_stack(at, motion, stack, THROWN_PICKUP_DELAY as u32);
    }
}

pub struct Processing;

impl Subsystem for Processing {
    /// `KineticBlockEntity.sendData` sends a machine whole as its speed changes.
    fn speed_changed(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _speed: f32) {
        with_world(|w| {
            let d = &mut w.dims[lv.dim];
            if d.presses.contains_key(&pos) {
                d.press_changes.push(pos);
            }
            if d.deployers.contains_key(&pos) {
                d.deployer_changes.push(pos);
            }
        });
    }

    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: create_engine::Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        client::draw_carried(host, block, event);
        if create_engine::dye::is_toolbox(block) {
            containers::ToolboxDraw.submit(host, event);
        }
        false
    }

    fn passing_keys(&self) -> &'static [&'static str] {
        &[basin::MIXER_KEY, toolbox_lid::OPEN]
    }

    fn carry_out(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        out: &mut Compound,
    ) {
        carried::carry_out(lv, pos, block, out);
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        carried::carry_saved(state, block, own, out);
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        data: &Compound,
        turn: create_engine::contraption::Transform,
    ) {
        carried::carry_in(lv, pos, block, data, turn);
    }

    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        carried::carry_drops(lv, data)
    }

    fn animated(
        &self,
        block: create_engine::Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        client::animated(block, pos, entity)
    }

    /// `AnimatedContainerBehaviour.openCount` of a toolbox.
    fn mod_container_viewers(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ModContainerViewersEvent<'_>,
    ) {
        if event.viewers != event.previous
            && let Some(mut lv) = ServerLevel::new(host, event.dimension)
        {
            toolbox_lid::viewed(&mut lv, event.pos, event.viewers);
        }
    }

    /// A basin's stacks (`entity.items` is empty on a client) and tanks, a mixer's cycle and a
    /// crafter's phase, cover and item, which their clients draw.
    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            basin::ITEMS_KEY,
            basin::FLUIDS_KEY,
            basin::FLUIDS_KEYS_KEY,
            basin::MIXER_KEY,
            basin::GOGGLES_KEY,
            basin::CREATIVE_KEY,
            crafter::CRAFTER_KEY,
            saw::SAW_KEY,
            spoutput::VISUALIZED_KEY,
            crusher::HEARD_KEY,
            millstone::HEARD_KEY,
            millstone::MILL_KEY,
            deployer::HELD_KEY,
        ]
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let _ = deployer::ITEM_PARTICLE.set(r.particle_key("minecraft:item"));
        containers::register(r);
        recipes::register(r);
        crusher::register(r);
        // The crafter's group inventory, ahead of the game's plain slot (it is the kinetic type's,
        // declared by `Kinetics`).
        super::kinetics::on_kind(r, |r, kind| {
            r.block_entity_capability_before_game(&crate::platform::ITEMS, kind, provide_items);
        });
        client::register(r);
        fx::register(r);
        air::register(r);
        fan::register(r);
        for block in [Block::Basin, Block::MechanicalSaw, Block::Millstone] {
            super::states::block_part(r, block, Landing);
        }
        for block in [Block::MechanicalSaw, Block::MechanicalDrill] {
            super::states::block_part(r, block, saw::Blades);
        }
        super::states::block_part(r, Block::BlazeBurner, BurnerPlacement);
        for block in [Block::MechanicalPress, Block::MechanicalMixer] {
            super::states::block_part(r, block, OverBasin);
        }
        super::states::block_part(r, Block::Basin, UnderWorker);
        super::states::block_part(r, Block::MechanicalCrafter, CrafterUse);
        toolbelt::register(r);
        operator::register(r);
        for b in Block::ALL
            .iter()
            .copied()
            .filter(|b| toolbelt::toolbox_block(*b))
        {
            super::states::block_part(r, b, ToolboxPart);
        }
    }

    fn world_opened(&self, host: &mut dyn ServerHost) {
        crusher::world_opened(&*host);
    }

    /// A bottle that breaks near a burner ([`basin::splash`]), and
    /// `BlazeBurnerHandler.thrownEggsGetEatenByBurner`: an egg thrown at a lit blaze burner is
    /// eaten, feeding it 80 ticks of normal fuel (unless it burns special fuel or is creative),
    /// its block's heat updated and the burner munching.
    fn projectile_impact(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ProjectileImpactEvent<'_>,
    ) -> crate::platform::Flow {
        if event.cancelled || event.entity.is_some() {
            return crate::platform::Flow::Continue;
        }
        if matches!(
            event.kind,
            "minecraft:splash_potion" | "minecraft:lingering_potion"
        ) {
            if let Some(mut lv) = ServerLevel::new(host, event.dimension) {
                basin::splash(&mut lv, event.projectile, event.block, event.face);
            }
            return crate::platform::Flow::Continue;
        }
        if event.kind != "minecraft:egg" {
            return crate::platform::Flow::Continue;
        }
        let pos = event.block;
        let Some(dim) = super::world::level_index(event.dimension) else {
            return crate::platform::Flow::Continue;
        };
        let Some(mut lv) = ServerLevel::new(host, event.dimension) else {
            return crate::platform::Flow::Continue;
        };
        if !lv.info(pos).is_some_and(|(b, _)| b == Block::BlazeBurner) {
            return crate::platform::Flow::Continue;
        }
        let Some(Some(heat)) = with_world(|w| w.feed_burner_egg(dim, pos)) else {
            return crate::platform::Flow::Continue;
        };
        // `updateBlockState`: the block shows the burner's heat.
        if lv.property(pos, "blaze").as_deref() != Some(burner::heat_name(heat)) {
            lv.set_property(
                pos,
                "blaze",
                burner::heat_name(heat),
                super::server::update_all(),
            );
        }
        // `projectile.discard()`.
        if let Some(egg) = lv.host.entity(event.projectile) {
            let _ = egg.discard(&mut *lv.host);
        }
        play_sounds(
            &mut lv,
            pos,
            crate::platform::SoundSource::Blocks,
            vec![burner::MUNCH],
        );
        event.cancelled = true;
        crate::platform::Flow::Cancel
    }

    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityJoinLevelEvent<'_>,
    ) -> crate::platform::Flow {
        crusher::item_joined(host, event);
        thrown_joined(host, event);
        crate::platform::Flow::Continue
    }

    fn entity_leave_level(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityLeaveLevelEvent<'_>,
    ) {
        crusher::entity_left(event.entity);
    }

    /// `CrushingWheelBlockEntity.handleCrushedMobDrops`: a mob crushed to death drops still, at
    /// its feet. A player's inventory drops from where the game throws it, as in Create.
    fn living_drops(
        &self,
        host: &mut dyn ServerHost,
        event: &mut LivingDropsEvent<'_>,
    ) -> crate::platform::Flow {
        if create_engine::crusher::crushed(event.source.damage_type) {
            let feet = host
                .entity(event.entity)
                .filter(|_| event.player.is_none())
                .and_then(|e| e.position(&*host));
            for drop in event.drops.iter_mut() {
                (drop.position, drop.velocity) =
                    create_engine::crusher::crushed_drop(feet.unwrap_or(drop.position));
            }
        }
        crate::platform::Flow::Continue
    }

    /// `EnchantedCountIncreaseFunctionMixin`: a crushed mob's count increase reads looting two
    /// levels higher.
    fn enchanted_entity_loot(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut EnchantedEntityLootEvent<'_>,
    ) {
        if create_engine::crusher::crushed(event.source.damage_type) {
            event.level = create_engine::crusher::crushed_looting(event.level);
        }
    }

    fn interaction_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> crate::platform::Flow {
        if crusher_client::swallows(&*host, event.key) {
            return crate::platform::Flow::Cancel;
        }
        crate::platform::Flow::Continue
    }

    fn world_closed(&self) {
        fan::forget_air_source_checks();
        recipes::clear();
        automation::forget_told();
        stacks::clear_items();
        crusher::clear();
        crusher::clear_heard();
        millstone::clear_heard();
        saw::clear();
        press::clear();
        basin::clear();
        spoutput::clear();
        crafter::clear();
        persist::forget_crafter_cuts();
        deployer::clear();
    }

    /// `DeployerBlock.setPlacedBy` with a player placer (`instanceof ServerPlayer`, a deployer's
    /// fake one too).
    fn entity_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut super::subsystem::Placed,
    ) -> crate::platform::Flow {
        if event.cancelled || !super::states::acts_as(event.state, Block::Deployer) {
            return crate::platform::Flow::Continue;
        }
        let Some(placer) = event.placer else {
            return crate::platform::Flow::Continue;
        };
        use crate::glue::names::Named as _;
        let player = placer
            .kind(&*host)
            .is_some_and(|k| k.name(&*host) == "minecraft:player");
        let (Some(uuid), Some(dim)) = (
            placer.uuid(host).filter(|_| player),
            placer.level(&*host).and_then(super::world::level_of),
        ) else {
            return crate::platform::Flow::Continue;
        };
        deployer::placed_by(dim, [event.pos.x, event.pos.y, event.pos.z], uuid);
        crate::platform::Flow::Continue
    }

    /// The stacks of the machine broken there drop now ([`spill_removed`]): the host runs no side
    /// effects of a removal when the same block stands there again.
    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) -> bool {
        let state = super::states::state(old);
        match state.and_then(|s| machine_spill(s, Some(lv.dim), pos)) {
            Some(Spill::Throw { eyes, stacks }) => {
                for st in stacks {
                    let draws = [lv.random_float(), lv.random_float()];
                    let (at, motion) =
                        create_engine::deployer::thrown_drop(eyes, draws[0], draws[1]);
                    if let Some(stack) =
                        deployer::item_stack(&st, |id, n| stacks::stack(&*lv.host, id, n))
                    {
                        lv.drop_stack(at, motion, stack, THROWN_PICKUP_DELAY as u32);
                    }
                }
            }
            Some(Spill::Slots(slots)) => {
                for slot in slots.iter().flatten() {
                    let stack = stacks::whole(slot, |id, n| stacks::stack(&*lv.host, id, n));
                    if let Some(stack) = stack {
                        lv.drop_stack(pos.map(|v| f64::from(v) + 0.5), [0.0; 3], stack, 10);
                    }
                }
            }
            Some(Spill::Basin) | None => {}
        }
        false
    }

    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        _old: u32,
        _new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        deployer::placed(dim, pos);
    }

    fn entity_gone(&self, dim: usize, pos: [i32; 3]) {
        basin::mixer_gone(dim, pos);
        crusher::heard_gone(dim, pos);
        millstone::heard_gone(dim, pos);
    }

    fn tags_updated(&self, cx: &dyn crate::platform::ReloadContext) {
        stacks::publish_items(cx);
        recipes::publish(cx);
        automation::forget_told();
        basin::recipes_changed();
    }

    /// Its machines' saved data, and other mods' air sources with a block entity there, asked
    /// for their current again.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        persist::load_crafter_cuts(&*lv.host, lv.dim);
        persist::load(lv.dim, data);
        fan::air_sources_loaded(lv, chunk);
    }

    /// Crafter chains cut whose other part was not loaded.
    fn world_save_start(&self, overworld: &mut ServerLevel<'_>) {
        persist::save_crafter_cuts(&*overworld.host);
    }

    /// A column's basins take their `recipeBackupCheck` with them: it is not saved, so a block
    /// entity that loads starts at 20 again.
    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        basin::forget_backups(dim);
        fan::air_sources_unloaded(dim, chunk);
        persist::column_left();
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        persist::save_entities(lv.dim, chunk, out);
    }

    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        persist::load_entity(lv.dim, pos, block, tag);
    }

    fn load_saved(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        if block == Block::BlazeBurner {
            persist::load_burner(lv.dim, pos, tag);
        } else {
            self.load_entity(lv, pos, block, tag);
        }
    }

    fn read_leaving(&self, dim: usize, pos: [i32; 3], block: create_engine::Block, tag: &Compound) {
        if matches!(
            block,
            Block::Deployer
                | Block::MechanicalSaw
                | Block::CrushingWheelController
                | Block::MechanicalCrafter
        ) {
            persist::load_entity(dim, pos, block, tag);
        }
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        persist::saved_keys(block)
    }

    fn steady(&self, block: create_engine::Block, fields: &mut Compound) {
        persist::steady(block, fields);
    }

    fn live_fields(
        &self,
        dim: usize,
        _now: i64,
        pos: [i32; 3],
        block: create_engine::Block,
        fields: &mut Compound,
    ) {
        persist::live_fields(dim, pos, block, fields);
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        drop_left(lv) | crafter::drop_removed(lv)
    }

    /// What comes before the level's block entities tick: the deployers' redstone, the drops of
    /// gone crafters, nozzles whose fan went, the controllers of crushing wheels placed or
    /// removed, burners, and what the basins kept for ones that are gone. The machines
    /// themselves work at their own turns in logistics' block-entity walk.
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        THROWN.with_borrow_mut(Vec::clear);
        automation::tell_level(lv);
        persist::save_left_cuts(&*lv.host);
        drop_left(lv);
        with_world(|w| {
            let d = &mut w.dims[lv.dim];
            d.removed_inventories.clear();
            d.removed_deployers.clear();
        });
        deployer::redstone_updates(lv);
        crafter::drop_removed(lv);
        fan::begin_tick(lv);
        crusher::fix_pending(lv);
        crusher::note_below_still(lv);
        basin::tick_burners(lv);
        spoutput::forget_gone(lv);
        basin::show_basins(lv);
    }

    /// `BeltProcessingBehaviour` of the machine two above belt segment `segment`
    /// (`BeltSide.process`): a deployer facing down (`BeltDeployerCallbacks`), else a press
    /// (`BeltPressingCallbacks`). A spout's is `fluids`'.
    fn belt_process(
        &self,
        lv: &mut ServerLevel<'_>,
        segment: [i32; 3],
        item: &mut create_engine::belt::Item,
        locked: bool,
    ) -> Option<create_engine::belt::Process> {
        if let Some((d, rpm)) = deployer::deployer_above(lv, segment) {
            return Some(deployer::deployer_on_belt(
                lv, segment, item, locked, d, rpm,
            ));
        }
        press::press_on_belt(lv, segment, item, locked)
    }

    /// `BasinBlock.onWrenched`: the basin's spout side is chosen or shut, not turned.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        _player: PlayerRef,
        pos: [i32; 3],
        block: Block,
        clicked: Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if sneaking {
            return false;
        }
        match block {
            Block::Basin => spoutput::wrenched(lv, pos, clicked),
            // `MechanicalCrafterBlock.onWrenched`: its front face cycles where it points
            // (`state.cycle(POINTING)`: up, left, down, right); any other face passes, so the
            // crafter is never turned.
            Block::MechanicalCrafter => {
                if lv.facing_of(pos, Block::MechanicalCrafter) == Some(clicked) {
                    let next = match lv.property(pos, "pointing").as_deref() {
                        Some("up") => "left",
                        Some("left") => "down",
                        Some("down") => "right",
                        _ => "up",
                    };
                    let _ = crate::glue::items::wrench::switch_property(lv, pos, "pointing", next);
                }
            }
            _ => return false,
        }
        true
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        automation::tell(host, &[player]);
        self.player_entered_level(host, player);
    }

    fn player_entered_level(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        toolbelt::player_entered_level(host, player);
    }

    fn show_columns(
        &self,
        lv: &mut ServerLevel<'_>,
        player: PlayerRef,
        columns: &crate::glue::nearby::Columns,
    ) {
        press::show_presses(lv, player, columns);
        deployer::show_deployers(lv, player, columns);
        fan::show_currents(lv, player, columns);
    }

    fn forget_columns(&self, columns: &crate::glue::nearby::Columns) {
        client::forget_columns(columns);
        air::forget_columns(columns);
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel == automation::CHANNEL {
            automation::from_server(data);
            return true;
        }
        if channel == air::CHANNEL {
            air::from_server(data);
            return true;
        }
        if channel == create_engine::machine_fx::CHANNEL {
            fx::server_message(host, data);
            return true;
        }
        toolbelt::server_message(host, channel, data) || client::server_message(host, channel, data)
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel != toolbelt::CHANNEL {
            return false;
        }
        toolbelt::client_message(host, player, data);
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        client::tick(host);
        fx::tick(host);
        toolbelt::client_tick(host);
        air::tick(host);
    }

    /// The fans' push on the local player, at the start of its tick (its client moves it).
    fn player_tick_pre(&self, host: HostSide, player: crate::platform::PlayerRef) {
        if let HostSide::Client(host) = host {
            air::push_player(host, player);
        }
    }

    fn particle_providers(&self, providers: &mut dyn crate::platform::ParticleProviders) {
        if let Some(&ty) = air::AIR_FLOW_TYPE.get() {
            providers.register_sprite_set(ty, |_sprites| air::AirFlow);
        }
        fx::particle_providers(providers);
    }

    fn client_reset(&self) {
        air::reset();
        automation::client_reset();
        crusher_client::reset();
        fx::reset();
        client::reset();
        toolbelt::client_reset();
        toolbox_lid::reset();
    }

    fn player_tick(&self, host: HostSide, event: &mut crate::platform::PlayerTickPostEvent) {
        match host {
            HostSide::Server(host) => toolbelt::player_tick(host, event.player),
            HostSide::Client(host) => crusher_client::player_ticked(host, event.player),
        }
    }

    /// `ToolboxBlock.attack`: a left click picks a toolbox up. The block between two crushing
    /// wheels is air to one.
    fn left_click_block(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::LeftClickBlockEvent,
    ) -> crate::platform::Flow {
        if crusher_client::is_controller(event.state) {
            return crate::platform::Flow::Cancel;
        }
        toolbelt::left_click(host, event.pos)
    }

    /// `ToolboxHandlerClient.onPickItem`: the picked item from a toolbox in reach.
    fn player_pick_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::PlayerPickItemEvent<'_>,
    ) -> crate::platform::Flow {
        toolbelt::pick_item(host, event)
    }

    fn render_gui_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        toolbelt::render_gui_post(host, event);
    }

    fn screen_render_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenRenderPostEvent<'_>,
    ) {
        toolbelt::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenMouseButtonPressedPreEvent<'_>,
    ) -> crate::platform::Flow {
        toolbelt::screen_mouse_pressed(host, event)
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenMouseScrolledPreEvent<'_>,
    ) -> crate::platform::Flow {
        toolbelt::screen_mouse_scrolled(host, event)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenKeyPressedPreEvent<'_>,
    ) -> crate::platform::Flow {
        toolbelt::screen_key_pressed(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, screen: &crate::platform::ScreenView<'_>) {
        toolbelt::screen_closing(host, screen);
    }

    fn screen_key_released(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenKeyReleasedPreEvent<'_>,
    ) -> crate::platform::Flow {
        toolbelt::screen_key_released(host, event)
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.push(burner_draw::FLAME_MODEL.to_owned());
        models.push(burner_draw::FLAME_SCROLLS_MODEL.to_owned());
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        burner_draw::models_baked(host);
        fx::models_baked();
    }

    fn right_click_block(
        &self,
        host: HostSide,
        event: &mut RightClickBlockEvent<'_>,
    ) -> crate::platform::Flow {
        match host {
            HostSide::Server(host) => {
                if deployer::calm_hive_harvest(host, event)
                    || application::apply_in_world(host, event)
                {
                    return crate::platform::Flow::Cancel;
                }
                use_block(host, event)
            }
            HostSide::Client(host) => {
                let click = event.click;
                let shown = host
                    .level(host.dimension())
                    .and_then(|l| l.block_state(&*host, click.pos))
                    .and_then(|state| super::client_state(&*host, state));
                let block = shown.map(|(block, _)| block);
                if let Some((block, info)) = shown
                    && predict_machine(&*host, block, &info, click).is_some()
                {
                    *event.cancellation_result = crate::platform::InteractionResult::Success;
                    return crate::platform::Flow::Cancel;
                }
                if let Some(block) = block
                    && passes_item_use(block, click.stack)
                {
                    *event.use_block = crate::platform::TriState::False;
                }
                crate::platform::Flow::Continue
            }
        }
    }
}

/// `useItemOn` of the basin, the deployer, the saw and the blaze burners on the client: a click on a
/// deployer's front half is its own, a burner answers from what it shows.
fn predict_machine(
    host: &dyn ClientHost,
    block: Block,
    info: &StateInfo,
    click: &crate::platform::BlockClick<'_>,
) -> Option<create_engine::block_use::Answer> {
    let player = host.player(click.player)?;
    if passes_sneaking(host, player) || player.entity().spectator(host) == Some(true) {
        return None;
    }
    let pos = click.pos;
    match block {
        // `BasinBlock.useItemOn`: an empty hand, an item that gives or takes a fluid, or a sponge
        // while there is any.
        Block::Basin => click
            .stack
            .is_none_or(|s| {
                crate::glue::fluids::clicks::client_takes(host, s)
                    || stacks::id(host, s) == basin::SPONGE && client::basin_wet(host, pos)
            })
            .then_some(create_engine::block_use::Answer::Success),
        Block::Deployer => {
            let wrench = crate::glue::items::is_wrench_stack(host, click.stack);
            let point = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(pos[i]) - 0.5);
            create_engine::block_use::deployer(wrench, info.facing?, point)
        }
        Block::MechanicalSaw => {
            create_engine::block_use::saw(info.facing == Some(Dir::Up), click.stack.is_none())
        }
        Block::BlazeBurner | Block::LitBlazeBurner => basin::predict_burner(
            host,
            host.level(host.dimension())?,
            (
                pos,
                block,
                info.heat.unwrap_or(create_engine::fan::Heat::None),
            ),
            click.stack,
        ),
        _ => None,
    }
}

/// `ServerPlayerGameMode.useItemOn`: whether the game skips a block's use for `player`, who
/// sneaks with something in hand.
fn passes_sneaking(host: &dyn crate::platform::Host, player: crate::platform::PlayerRef) -> bool {
    let hands_empty = [crate::platform::Hand::Main, crate::platform::Hand::Off]
        .into_iter()
        .all(|h| crate::glue::items::held(host, player, h).is_none());
    create_engine::block_use::skipped(crate::glue::items::sneaking(host, player), hands_empty)
}

/// A toolbox placed from its item takes the contents the item keeps.
struct ToolboxPart;

#[crate::platform::sunrise_part]
impl BlockPart for ToolboxPart {
    fn set_placed_by(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::SetPlacedByEvent<'_>,
    ) {
        let Some(stack) = event.stack else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        if let Some(mut lv) = ServerLevel::new(host, &dimension) {
            toolbelt::placed(&mut lv, event.pos, stack);
        }
    }
}

/// Whether a click with `stack` that `block` did not take passes to the item's own use (a block
/// placed against it), the block taking no part: `PASS_TO_DEFAULT_BLOCK_INTERACTION` and no `useWithoutItem`.
/// These blocks are templated on the barrel for their slots, whose own use would take the click.
fn passes_item_use(block: Block, stack: Option<&crate::platform::ItemStack>) -> bool {
    stack.is_some() && matches!(block, Block::Millstone | Block::Basin)
}

/// After logistics' block-entity walk: what the machines' turns leave for their clients (the
/// cracks of gone breakers, presses, deployers, crafters, fan currents) and the entities inside
/// turning saws and drills.
pub struct Tools;

impl Subsystem for Tools {
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        saw::clear_cracks(lv);
        saw::hurt_inside(lv);
        press::tick_presses(lv);
        deployer::send_deployer_changes(lv);
        crafter::show_crafters(lv);
        crafter::join_casings(lv);
        fan::end_tick(lv);
    }
}

/// The `ITEMS` handlers of the processing machines of the kinetic type: a crafter's group's, a
/// crushing wheel controller's and a saw's. None for the others, whose slots the game offers.
fn provide_items(
    _level: &dyn crate::platform::LevelHost,
    side: crate::platform::BlockSide,
    state: crate::platform::BlockState,
    _entity: crate::platform::BlockEntityRef,
    offer: &mut crate::platform::BlockCapabilityOffer<
        '_,
        dyn crate::platform::ResourceHandler<crate::platform::ItemResource>,
    >,
) {
    let Some(block) = super::states::id(state)
        .and_then(|id| with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten())
    else {
        return;
    };
    let Some(dim) = super::world::level_of(side.level) else {
        return;
    };
    match block {
        Block::MechanicalCrafter => offer.offer(|| crafter::provide_items(side, dim)),
        Block::CrushingWheelController => {
            offer.offer(|| Box::new(crusher::CrusherItems { dim, pos: side.pos }))
        }
        Block::Deployer => offer.offer(|| {
            Box::new(deployer::DeployerItems {
                level: side.level,
                dim,
                pos: side.pos,
            })
        }),
        Block::MechanicalSaw if side.side != Some(crate::platform::Direction::Down) => {
            let Some(dimension) = super::world::level_id(dim) else {
                return;
            };
            offer.offer(|| {
                Box::new(saw::SawItems {
                    dimension,
                    dim,
                    pos: side.pos,
                })
            })
        }
        _ => {}
    }
}

/// The basin, the saw and the millstone taking an item that lands on them
/// (`updateEntityAfterFallOn`): a basin puts it into its inputs, a saw
/// facing up takes it to cut, a millstone into its input when it can mill it.
struct Landing;

#[crate::platform::sunrise_part]
impl BlockPart for Landing {
    fn item_after_vertical_collision(
        &self,
        host: HostSide,
        event: &mut ItemAfterVerticalCollisionEvent<'_>,
    ) -> crate::platform::Flow {
        let HostSide::Server(host) = host else {
            return crate::platform::Flow::Continue;
        };
        let Some(mut lv) = ServerLevel::new(host, event.dimension) else {
            return crate::platform::Flow::Continue;
        };
        if matches!(
            lv.info(event.block_pos).map(|(b, _)| b),
            Some(Block::Basin | Block::MechanicalSaw | Block::Millstone)
        ) {
            lv.land(event, landing_take);
        }
        crate::platform::Flow::Continue
    }
}

/// What the basin, saw or millstone at `pos` takes of a stack landing on it.
fn landing_take(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    _at: [f64; 3],
    stack: &mut Option<crate::platform::ItemStack>,
) {
    match lv.info(pos).map(|(b, _)| b) {
        Some(Block::Basin) => basin::basin_take(lv, pos, stack),
        Some(Block::MechanicalSaw) => saw::saw_take(lv, pos, stack),
        Some(Block::Millstone) => millstone::millstone_take(lv, pos, stack),
        _ => {}
    }
}

/// `MechanicalPressBlock.canSurvive` and `MechanicalMixerBlock.canSurvive`: a press or a mixer
/// never stands on a basin, where it would work nothing.
struct OverBasin;

#[crate::platform::sunrise_part]
impl BlockPart for OverBasin {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = super::states::level_view(level);
        Some(fits_over(level, [event.pos.x, event.pos.y, event.pos.z]))
    }
}

/// Whether a press or mixer survives at `pos`: over anything but a basin.
fn fits_over(level: &dyn crate::platform::LevelHost, pos: [i32; 3]) -> bool {
    create_engine::basin::fits_over(block_above(level, pos, -1))
}

/// `BasinBlock.canSurvive`.
struct UnderWorker;

#[crate::platform::sunrise_part]
impl BlockPart for UnderWorker {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = super::states::level_view(level);
        Some(fits_under(level, [event.pos.x, event.pos.y, event.pos.z]))
    }
}

/// Whether a basin survives at `pos`: under anything but a press or a mixer.
fn fits_under(level: &dyn crate::platform::LevelHost, pos: [i32; 3]) -> bool {
    create_engine::basin::fits_under(block_above(level, pos, 1))
}

/// Create's block `up` cells above `pos` (below it when negative).
fn block_above(level: &dyn crate::platform::LevelHost, pos: [i32; 3], up: i32) -> Option<Block> {
    let y = pos[1].checked_add(up)?;
    let state = level.block_state([pos[0], y, pos[2]])?;
    super::states::level_info(level, state).map(|(b, _)| b)
}

/// `BlazeBurnerBlock.getStateForPlacement` for its own item (the empty burner's is decor's):
/// a captured blaze, smouldering, facing the player.
struct BurnerPlacement;

#[crate::platform::sunrise_part]
impl BlockPart for BurnerPlacement {
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::StateForPlacementEvent<'_>,
    ) -> Option<Option<crate::platform::BlockState>> {
        let (level, _) = crate::glue::states::level_view(level);
        let c = event.context;
        let (yaw, _, _) = crate::glue::states::placement_view(c.source);
        let facing = create_engine::decor::horizontal_facing(yaw).opposite();
        let state = level.state_with_property(event.state, "blaze", "smouldering")?;
        let state =
            level.state_with_property(state, "facing", super::kinetics::dir_name(facing))?;
        Some(Some(state))
    }
}

/// `MechanicalCrafterBlock.useItemOn` on the client: its answer from what the crafter's update
/// tag shows (`crafter::CRAFTER_KEY`: phase, cover and slot stack), the same clicks the server's
/// `use_crafter` takes.
fn predict_crafter(
    host: &mut dyn ClientHost,
    event: &crate::platform::UseItemOnEvent<'_>,
) -> Option<crate::platform::InteractionResult> {
    let click = event.click;
    let (Block::MechanicalCrafter, info) = crate::glue::client_state(&*host, event.state)? else {
        return None;
    };
    let level = host.level(host.dimension())?;
    let data = host.block_entity(level, click.pos)?.data(&*host)?;
    let (phase, covered, slot) = match data.get(&crafter::CRAFTER_KEY.into()) {
        Some(crate::platform::Tag::Compound(c)) => (
            match c.get(&"P".into()) {
                Some(crate::platform::Tag::Int(p)) => *p,
                _ => 0,
            },
            matches!(c.get(&"C".into()), Some(crate::platform::Tag::Byte(1))),
            grid_stacks::shown_stack(&*host, c.get(&"N".into()), c.get(&"I".into())),
        ),
        _ => (0, false, None),
    };
    let held = click.stack.map(|s| stacks::id(&*host, s));
    let wrenched = crate::glue::items::is_wrench_opt(held.as_deref());
    let is_hand = held.is_none() && click.hand == crate::platform::Hand::Main;
    if held.as_deref() == Some("create:mechanical_arm")
        || Some(Dir::from_offset(click.hit.face)?) != info.facing
    {
        return None;
    }
    let idle = phase == 0;
    let taken = if !wrenched && (!idle || !is_hand) {
        true
    } else if slot.is_none() {
        covered && !wrenched
    } else {
        is_hand
            || click
                .stack
                .zip(slot.as_ref())
                .is_some_and(|(h, s)| h.same_item(s) && h.same_components(s))
    };
    taken.then_some(crate::platform::InteractionResult::Success)
}

/// `MechanicalCrafterBlock.useItemOn`: runs after `ItemPart::on_item_use_first` so a cogwheel
/// clicked off-centre on an idle crafter's front face places beside it before the crafter takes
/// the held item.
struct CrafterUse;

#[crate::platform::sunrise_part]
impl BlockPart for CrafterUse {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut crate::platform::UseItemOnEvent<'_>,
    ) -> Option<crate::platform::InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict_crafter(host, event),
        };
        let click = event.click;
        let dimension = click.dimension.key().id().to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        let player = lv.host.players().acting_player()?;
        if player.entity().spectator(&*lv.host) == Some(true) {
            return None;
        }
        let main = click.hand == crate::platform::Hand::Main;
        crafter::use_crafter(&mut lv, click.pos, click, player, main)
            .then_some(crate::platform::InteractionResult::Success)
    }
}

/// `useItemOn` of the machines a player clicks in `right_click_block`: the millstone, the
/// deployer, the blaze burner, the saw and the basin. Cancelled as used when it took the click.
fn use_block(
    host: &mut dyn ServerHost,
    event: &mut RightClickBlockEvent<'_>,
) -> crate::platform::Flow {
    let click = event.click;
    let dimension = click.dimension.key().id().to_owned();
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return crate::platform::Flow::Continue;
    };
    let Some((block, used)) = clicked(&mut lv, click) else {
        return crate::platform::Flow::Continue;
    };
    if used {
        *event.cancellation_result = crate::platform::InteractionResult::Success;
        return crate::platform::Flow::Cancel;
    }
    if passes_item_use(block, click.stack) {
        *event.use_block = crate::platform::TriState::False;
    }
    crate::platform::Flow::Continue
}

/// The Create block clicked, and whether it took the click; None for a click on no Create block
/// or by a spectator.
pub(super) fn clicked(
    lv: &mut ServerLevel<'_>,
    click: &crate::platform::BlockClick<'_>,
) -> Option<(Block, bool)> {
    let player = super::clicker(&*lv.host, click)?;
    if player.entity().spectator(&*lv.host) == Some(true) {
        return None;
    }
    let pos = click.pos;
    let (block, info) = lv.info(pos)?;
    let main = click.hand == crate::platform::Hand::Main;
    // A filter slot takes the click first (`ValueSettingsInputHandler`).
    if matches!(block, Block::Basin | Block::MechanicalSaw | Block::Deployer)
        && filtering::click(lv, pos, click)
    {
        return Some((block, true));
    }
    // `DeployerBlock.useItemOn`: its placement helper first.
    if block == Block::Deployer
        && crate::glue::interaction::helpers::click(lv, player, click)
            .is_some_and(|answer| answer != crate::platform::InteractionResult::Pass)
    {
        return Some((block, true));
    }
    // The wrench (`WrenchItem.useOn`, not sneaking): a deployer's front half changes its mode
    // (`onWrenched`), a crafter's edge joins or parts its input (`EdgeInteractionHandler`).
    let wrench = crate::glue::items::is_wrench_stack(&*lv.host, click.stack);
    let sneaking = player.entity().is_shift_key_down(&*lv.host) == Some(true);
    if wrench && !sneaking {
        let wrenched = match block {
            Block::Deployer => deployer::wrench_deployer(lv, pos, click.hit.point),
            Block::MechanicalCrafter => Dir::from_offset(click.hit.face)
                .is_some_and(|face| crafter::crafter_edge(lv, pos, face, click.hit.point)),
            _ => false,
        };
        if wrenched {
            return Some((block, true));
        }
    }
    // The hook runs before the game skips a block's use for a sneaking player with a full hand.
    if passes_sneaking(&*lv.host, player) {
        return Some((block, false));
    }
    let used = match block {
        Block::Millstone => millstone::use_millstone(lv, pos, player, click.stack),
        Block::MechanicalSaw => saw::use_saw(lv, pos, info.facing, player, click.stack),
        Block::Deployer => info
            .facing
            .is_some_and(|f| deployer::use_deployer(lv, pos, f, click, player, main)),
        Block::BlazeBurner => {
            crate::glue::stock::keeper_burner(lv, pos, player, click.hand, click.stack)
                || basin::use_burner(lv, pos, player, click.hand, click.stack)
        }
        Block::LitBlazeBurner => basin::use_lit_burner(lv, pos, player, click.hand, click.stack),
        Block::Basin => basin::use_basin(lv, pos, player, click.hand, click.stack),
        _ => false,
    };
    Some((block, used))
}

/// What the processing glue reads of one level.
impl ServerLevel<'_> {
    /// The Create block at `pos` and its state's facts.
    pub fn info(&self, pos: [i32; 3]) -> Option<(Block, StateInfo)> {
        let id = self.block(pos);
        if id == 0 {
            return None;
        }
        with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()
    }

    /// The facing of the Create block `block` at `pos`; None for any other block.
    pub fn facing_of(&self, pos: [i32; 3], block: Block) -> Option<Dir> {
        self.info(pos).filter(|(b, _)| *b == block)?.1.facing
    }

    /// The block entity at `pos`.
    pub fn entity_at(&self, pos: [i32; 3]) -> Option<BlockEntityRef> {
        self.host.block_entity(self.level, pos)
    }

    /// Whether the block at `p` can be replaced (`canBeReplaced`: air, a fluid, grass).
    pub fn replaceable(&self, p: [i32; 3]) -> bool {
        self.block_state(p)
            .and_then(|s| self.host.block_states().replaceable(s))
            .unwrap_or(false)
    }

    /// Whether the block at `p` is air.
    pub fn is_air(&self, p: [i32; 3]) -> bool {
        self.block_name(p)
            .as_deref()
            .is_none_or(crate::glue::is_air)
    }

    /// Whether the block at `p` is in the block tag `tag`.
    pub fn block_tagged(&self, p: [i32; 3], tag: &str) -> bool {
        self.level
            .block(&*self.host, p)
            .and_then(|k| crate::glue::block_in_tag(self.host.tags(), k, tag))
            .unwrap_or(false)
    }

    /// A property of the block at `p`.
    pub fn property(&self, p: [i32; 3], key: &str) -> Option<String> {
        self.level
            .block_property(&*self.host, p, key)
            .map(str::to_owned)
    }

    /// The boxes of the block's shape at `p` (`kind`), in blocks from its corner.
    pub fn shape(&self, p: [i32; 3], kind: crate::platform::BlockShapeKind) -> Vec<[f64; 6]> {
        self.block_state(p)
            .and_then(|s| crate::glue::block_shape(self.level, &*self.host, s, p, kind))
            .unwrap_or_default()
    }

    /// `BeltProcessingBehaviour.isBlocked` for the processing space `space` (a belt segment or
    /// depot): the block over it keeps the machine above from a stack arriving there
    /// (`belt::processing_blocked`; a funnel never does).
    pub fn processing_blocked(&self, space: [i32; 3]) -> bool {
        let above = [space[0], space[1] + 1, space[2]];
        let block = self.info(above).map(|(b, _)| b);
        create_engine::belt::processing_blocked(block, || self.blocked(above))
    }

    /// Whether the block at `at` has a collision shape.
    pub fn blocked(&self, at: [i32; 3]) -> bool {
        !self
            .shape(at, crate::platform::BlockShapeKind::Collision)
            .is_empty()
    }

    /// The speed of the kinetic part at `pos`.
    pub fn speed(&self, pos: [i32; 3]) -> f32 {
        let dim = self.dim;
        with_world(|w| w.speed(dim, pos)).flatten().unwrap_or(0.0)
    }

    /// A seed for this tick's rolls at `pos`.
    pub fn seed_at(&self, pos: [i32; 3]) -> u64 {
        self.game_time() as u64 ^ (pos[0] as u64).wrapping_mul(0x9E37_79B9) ^ (pos[2] as u64) << 20
    }
}

/// Whether a processing machine at `pos` takes items from belts (`DirectBeltInputBehaviour`):
/// Some(None) from any side, Some(Some(d)) only for items moving toward `d` (a crushing wheel
/// controller between wheels above each other: `supportsDirectBeltInput`).
pub(crate) fn belt_input_side(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Option<Dir>> {
    let (block, info) = lv.info(pos)?;
    match block {
        Block::MechanicalSaw | Block::Basin | Block::Millstone => Some(None),
        Block::CrushingWheelController => Some(info.facing.filter(|&f| f != Dir::Down)),
        _ => None,
    }
}

/// `DirectBeltInputBehaviour.handleInsertion` of the processing machines at `next`, for `item`
/// moving toward `side` (off a belt's end, out of a saw or crusher): an upward saw, a basin, a
/// millstone or a crushing wheel controller, through their item handlers (the default
/// insertion callback). What is left of it; None when no such machine is there.
pub(crate) fn belt_input(
    lv: &mut ServerLevel<'_>,
    next: [i32; 3],
    side: Dir,
    item: &create_engine::belt::Item,
) -> Option<u8> {
    belt_input_sim(lv, next, side, item, false)
}

/// `belt_input`, or (`simulate`) what it would leave without taking any.
pub(crate) fn belt_input_sim(
    lv: &mut ServerLevel<'_>,
    next: [i32; 3],
    side: Dir,
    item: &create_engine::belt::Item,
    simulate: bool,
) -> Option<u8> {
    let (block, info) = lv.info(next)?;
    if simulate {
        belt_input_side(lv, next)?;
        return Some(belt_input_room(lv, next, block, info, side, item));
    }
    let count = item.count;
    let left =
        |s: &Option<crate::platform::ItemStack>| s.as_ref().map_or(0, |s| s.count().min(255) as u8);
    match block {
        // The saw's inventory is offered on every side but its bottom.
        Block::MechanicalSaw => {
            if info.facing != Some(Dir::Up) || side == Dir::Down {
                return Some(count);
            }
            Some(count - saw::saw_put(lv, next, &item.item, item.progress.clone(), count))
        }
        Block::Basin => {
            let Some(held) = lv.slots_for(next, create_engine::basin::INPUTS.end, &item.item)
            else {
                return Some(count);
            };
            let mut s = belt_stack(lv, item);
            if s.is_none() {
                return Some(count);
            }
            basin::basin_put(lv, next, &held, &mut s);
            Some(left(&s))
        }
        Block::Millstone => {
            let Some(held) = lv.slots_for(next, 1, &item.item) else {
                return Some(count);
            };
            let mut s = belt_stack(lv, item);
            if s.is_none() {
                return Some(count);
            }
            millstone::millstone_put(lv, next, &held, &mut s);
            Some(left(&s))
        }
        // Its inventory is offered on every side; `supportsDirectBeltInput` is for the caller to ask.
        Block::CrushingWheelController => {
            // A sequenced assembly's progress stays in the name here.
            let name = stacks::whole_name(&*lv.host, &item.item, item.progress.as_ref());
            Some(if crusher::crusher_put(lv, next, &name, count) {
                0
            } else {
                count
            })
        }
        _ => None,
    }
}

/// What `belt_input` would leave of `item` at the processing machine `block` at `pos`.
fn belt_input_room(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    info: create_engine::parts::StateInfo,
    side: Dir,
    item: &create_engine::belt::Item,
) -> u8 {
    let count = item.count;
    let dim = lv.dim;
    let id = crate::glue::logistics::items::base(&item.item);
    type Insert = fn(&mut [create_engine::processing::Slot], &str, u8, u8) -> u8;
    let stacked = |lv: &ServerLevel<'_>, inputs: usize, insert: Insert| {
        let Some(held) = lv.slots_for(pos, inputs, &item.item) else {
            return count;
        };
        let host = &*lv.host;
        let Some(stack) = belt_stack(lv, item) else {
            return count;
        };
        let mut slots = stacks::beside(host, &held, &stack);
        insert(
            &mut slots,
            id,
            count,
            crate::glue::logistics::items::slot_limit(host, &stack) as u8,
        )
    };
    match block {
        Block::MechanicalSaw => {
            let empty = with_world(|w| {
                w.dims[dim]
                    .saws
                    .get(&pos)
                    .is_none_or(|s| s.slots.is_empty())
            })
            .unwrap_or(false);
            if info.facing != Some(Dir::Up) || side == Dir::Down || !empty {
                count
            } else {
                count - saw::takes(&*lv.host, &item.item, count)
            }
        }
        Block::Basin => stacked(
            lv,
            create_engine::basin::INPUTS.end,
            create_engine::basin::insert_one_stack,
        ),
        Block::Millstone => {
            let mills = recipes::with(|r| r.milling.find_single(id))
                .flatten()
                .is_some();
            if mills {
                stacked(lv, 1, create_engine::processing::insert_stacked)
            } else {
                count
            }
        }
        Block::CrushingWheelController => {
            let free = with_world(|w| {
                w.dims[dim]
                    .crushers
                    .get(&pos)
                    .is_some_and(|(c, _)| !c.occupied())
            })
            .unwrap_or(false);
            if free { 0 } else { count }
        }
        _ => count,
    }
}

/// Whether something at `p` takes items handed to it moving toward `side`
/// (`DirectBeltInputBehaviour` there, and its `canInsertFromSide(side)`): a belt, depot, funnel,
/// chute, item drain or processing machine.
pub(crate) fn direct_input(lv: &ServerLevel<'_>, p: [i32; 3], side: Dir) -> bool {
    crate::glue::logistics::direct_input_at(lv, p)
        && crate::glue::logistics::direct_input_accepts(lv, p, side)
}

/// Whether a depot or a belt is at `p` (`DirectBeltInputBehaviour` there).
pub(crate) fn takes_from_side(dim: usize, p: [i32; 3]) -> bool {
    with_world(|w| {
        let d = &w.dims[dim];
        d.depots.contains_key(&p) || d.belt_of.contains_key(&p)
    }) == Some(true)
}

/// `pos` moved `n` along `d`.
pub(crate) fn step(pos: [i32; 3], d: Dir, n: i32) -> [i32; 3] {
    let o = d.offset();
    [pos[0] + o[0] * n, pos[1] + o[1] * n, pos[2] + o[2] * n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use create_engine::processing::Stack;
    use create_engine::world::{CreateWorld, StateTable};

    fn empty_world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            [("create:deployer", [("facing", "down")].into_iter())].into_iter(),
        ))
    }

    /// One position exists in every level: what a block left behind is the record of its own
    /// level, and the other level's record stays for its own removal.
    #[test]
    fn a_removal_reads_the_record_of_its_own_level() {
        let pos = [0, 64, 0];
        let mut world = empty_world();
        let overworld = create_engine::deployer::Deployer {
            held: Some(("minecraft:shears".to_owned(), 1)),
            ..Default::default()
        };
        let nether = create_engine::deployer::Deployer {
            held: Some(("minecraft:flint_and_steel".to_owned(), 1)),
            ..Default::default()
        };
        world.dims[0]
            .removed_deployers
            .insert(pos, overworld.clone());
        world.dims[1].removed_deployers.insert(pos, nether.clone());
        world.dims[0]
            .removed_inventories
            .insert(pos, vec![Some(Stack::new("minecraft:iron_ore", 2))]);
        world.dims[1]
            .removed_inventories
            .insert(pos, vec![Some(Stack::new("minecraft:gold_ore", 1))]);
        crate::glue::world::with_test_world(world, || {
            assert_eq!(removed_deployer(Some(1), pos), Some(nether));
            assert_eq!(
                removed_inventory(Some(1), pos),
                Some(vec![Some(Stack::new("minecraft:gold_ore", 1))])
            );
            // The overworld's own record is untouched.
            assert_eq!(removed_deployer(Some(0), pos), Some(overworld));
            assert_eq!(
                removed_inventory(Some(0), pos),
                Some(vec![Some(Stack::new("minecraft:iron_ore", 2))])
            );
            // With no level named nothing is taken.
            assert_eq!(removed_deployer(None, pos), None);
            assert_eq!(removed_inventory(None, pos), None);
        });
    }

    /// `/clone` sets a block over a deployer with the flags of any write, and the host runs no side
    /// effects of the removal: its stacks drop at the next tick, unless the side effects took them
    /// or `/clone … move` took it away.
    #[test]
    fn a_deployer_cloned_over_throws_its_stacks_out_once() {
        use crate::glue::trains::test_server::AIR;
        use crate::platform::BlockUpdateFlags as Flags;
        const AT: [i32; 3] = [4, 64, 4];
        const NAME: &str = "create:deployer[facing=down,axis_along_first=false]";
        isolated_assembly(
            "glue::processing::tests::a_deployer_cloned_over_throws_its_stacks_out_once",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(NAME, 0)],
                    &["minecraft:stone"],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                    },
                );
                crate::glue::world::with_test_world(world, || {
                    stacks::publish_test_items(&s, &["minecraft:stone"]);
                    let cleared = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                    let moved = cleared | Flags::SUPPRESS_DROPS;
                    let any = Flags::NEIGHBORS;
                    let write = |s: &mut TestServer, is: &str, flags| {
                        let old = s.level().block(AT);
                        s.place(AT, is);
                        let new = s.level().block(AT);
                        crate::glue::block_changed(0, AT, old, new, flags);
                        if new != 0 {
                            with_world(|w| {
                                let d = w.dims[0].deployers.get_mut(&AT).unwrap();
                                d.held = Some(("minecraft:stone".to_owned(), 5));
                            });
                        }
                    };
                    // How it goes, whether the side effects run, and whether another one set there
                    // is moved away in the same tick.
                    for (flags, effects, again, want) in [
                        (any, false, false, 1),
                        (any, true, false, 0),
                        (cleared, false, false, 1),
                        (moved, false, false, 0),
                        (any, false, true, 0),
                    ] {
                        write(&mut s, NAME, any);
                        write(&mut s, AIR, flags);
                        if effects {
                            assert!(removed_deployer(Some(0), AT).is_some());
                        }
                        if again {
                            write(&mut s, NAME, any);
                            write(&mut s, AIR, moved);
                        }
                        for _ in 0..2 {
                            Processing.level_tick(&mut s.level());
                        }
                        let fell = std::mem::take(&mut s.dropped).len();
                        assert_eq!(fell, want, "{flags:?} {effects} {again}");
                    }
                });
            },
        );
    }

    const PLAYER: u128 = 0xA11CE;
    const FAKE: u128 = create_engine::deployer::FAKE_UUID;
    const POS: [i32; 3] = [0, 64, 0];
    const ADDON_DEPLOYER: &str = "addon:deployer[axis_along_first=false,facing=down]";

    #[test]
    fn broken_addon_machines_spill_the_saw_inventory_and_deployer_hand() {
        use crate::glue::deployer_clicks::{clear, place};
        use crate::glue::states;

        isolated_assembly(
            "glue::processing::tests::broken_addon_machines_spill_the_saw_inventory_and_deployer_hand",
            || {
                const SAW: &str = "addon:saw[axis_along_first=false,facing=up,flipped=false]";
                let extra = [
                    (
                        "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]",
                        0,
                    ),
                    (SAW, 0),
                    (ADDON_DEPLOYER, 0),
                ];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:saw", Block::MechanicalSaw).unwrap();
                    states::add_alias(registrar, "addon:deployer", Block::Deployer).unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    let hand = [3, 64, 0];
                    place(&mut server, POS, SAW);
                    place(&mut server, hand, ADDON_DEPLOYER);
                    with_world(|world| {
                        let dim = &mut world.dims[0];
                        let saw = dim.saws.entry(POS).or_default();
                        assert!(saw.insert(0, Stack::new("minecraft:oak_log", 1), &[], true));
                        dim.deployers.get_mut(&hand).unwrap().held =
                            Some(("minecraft:coal".to_owned(), 3));
                    })
                    .unwrap();
                    clear(&mut server, POS);
                    clear(&mut server, hand);
                    let Some(Spill::Slots(slots)) = machine_spill(server.state(SAW), Some(0), POS)
                    else {
                        panic!("missing saw drops");
                    };
                    assert_eq!(slots[0], Some(Stack::new("minecraft:oak_log", 1)));
                    let Some(Spill::Throw { stacks, .. }) =
                        machine_spill(server.state(ADDON_DEPLOYER), Some(0), hand)
                    else {
                        panic!("missing deployer drops");
                    };
                    assert_eq!(stacks.len(), 1);
                    assert_eq!(
                        (stacks[0].item.as_str(), stacks[0].count),
                        ("minecraft:coal", 3)
                    );
                });
            },
        );
    }

    #[test]
    fn an_addon_deployer_has_output_only_overflow_and_keeps_its_placer() {
        use crate::glue::states;
        use crate::glue::subsystem::Placed;
        use crate::glue::trains::test_server::DEPLOYER;
        use crate::platform::{BlockPos, prelude::PlayersHost as _};

        isolated_assembly(
            "glue::processing::tests::an_addon_deployer_has_output_only_overflow_and_keeps_its_placer",
            || {
                let (mut server, world) =
                    TestServer::with_extra_states(&[], &[(ADDON_DEPLOYER, 0)], |registrar| {
                        states::add_alias(registrar, "addon:deployer", Block::Deployer).unwrap();
                    });
                let registered = crate::platform::__private::parts_installation::block_container(
                    "addon:deployer",
                )
                .expect("the alias deployer overflow");
                assert_eq!(registered.slots, deployer::OVERFLOW_SLOTS);
                assert!(registered.inputs.is_empty());
                assert_eq!(
                    registered.outputs,
                    (0..deployer::OVERFLOW_SLOTS).collect::<Vec<_>>()
                );
                crate::glue::world::with_test_world(world, || {
                    server.join(PLAYER);
                    server.act(PLAYER, None);
                    crate::glue::world::note_level(server.level().level, 0);
                    for (pos, name) in [(POS, DEPLOYER), ([3, 64, 0], ADDON_DEPLOYER)] {
                        let state = server.state(name);
                        let [x, y, z] = pos;
                        let mut event = Placed {
                            placer: Some(server.player(PLAYER).unwrap().entity()),
                            pos: BlockPos { x, y, z },
                            state,
                            cancelled: false,
                        };
                        let _ = Processing.entity_place(&mut server, &mut event);
                        let flags = crate::glue::server::update_all();
                        assert!(server.level().set_state(pos, state, flags));
                        Processing.block_changed(0, pos, 0, states::id(state).unwrap(), flags);
                        assert_eq!(
                            with_world(|world| world.dims[0].deployers[&pos].owner),
                            Some(Some(PLAYER)),
                            "{name}"
                        );
                    }
                });
            },
        );
    }

    /// `player` clicks the side of the block at [`POS`] low on the face, off any filter slot.
    fn click_side(
        s: &mut TestServer,
        player: u128,
        stack: Option<&crate::platform::ItemStack>,
    ) -> Option<bool> {
        s.act(player, stack);
        let click = crate::platform::__private::parts_installation::block_click(
            crate::platform::LogicalSide::Server,
            crate::platform::LevelDimension::Overworld,
            POS,
            crate::platform::BlockHit::new([0.05, 64.05, 0.0], [0, 0, -1], false),
            crate::platform::Hand::Main,
            stack,
            (player, 100),
        );
        clicked(&mut s.level(), &click).map(|(_, used)| used)
    }

    fn join_both(s: &mut TestServer) {
        s.join(PLAYER);
        let lv = s.level();
        lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
    }

    /// `BlazeBurnerBlock.useItemOn`: a burner takes a deployer's fuel, but overflows for a real
    /// player only (`forceOverflow = !(player instanceof FakePlayer)`).
    #[test]
    fn a_burner_takes_a_fake_player_s_fuel_without_overflow() {
        use create_engine::burner::{Burner, Fuel};
        const KINDLED: &str = "create:blaze_burner[blaze=kindled,facing=north]";
        isolated_assembly(
            "glue::processing::tests::a_burner_takes_a_fake_player_s_fuel_without_overflow",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(KINDLED, 0)], |_| {});
                crate::glue::world::with_test_world(world, || {
                    join_both(&mut s);
                    let kindled = s.state(KINDLED);
                    let flags = crate::glue::server::update_all();
                    assert!(s.level().set_state(POS, kindled, flags));
                    let coal = s.stack("minecraft:coal", 2);
                    for (player, before, used, after) in [
                        (FAKE, 400, true, 2000),
                        (FAKE, 600, false, 600),
                        (PLAYER, 600, true, 2200),
                    ] {
                        let burner = Burner {
                            fuel: Fuel::Normal,
                            remaining: before,
                            ..Default::default()
                        };
                        with_world(|w| w.dims[0].burners.insert(POS, burner));
                        assert_eq!(
                            click_side(&mut s, player, Some(&coal)),
                            Some(used),
                            "{player:x} at {before}"
                        );
                        let left = with_world(|w| w.dims[0].burners[&POS].remaining);
                        assert_eq!(left, Some(after), "{player:x} at {before}");
                    }
                });
            },
        );
    }

    /// `ValueSettingsInputHandler`: a fake player's click on a side with a filter slot is the
    /// slot's without `testHit`.
    #[test]
    fn a_fake_player_s_click_on_a_basin_s_side_sets_its_filter() {
        isolated_assembly(
            "glue::processing::tests::a_fake_player_s_click_on_a_basin_s_side_sets_its_filter",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                crate::glue::world::with_test_world(world, || {
                    join_both(&mut s);
                    let basin = s.state(crate::glue::trains::test_server::BASIN);
                    let flags = crate::glue::server::update_all();
                    assert!(s.level().set_state(POS, basin, flags));
                    let coal = s.stack("minecraft:coal", 1);
                    let filtered = || with_world(|w| w.dims[0].chute_filters.contains_key(&POS));
                    click_side(&mut s, PLAYER, Some(&coal));
                    assert_eq!(filtered(), Some(false));
                    assert_eq!(click_side(&mut s, FAKE, Some(&coal)), Some(true));
                    assert_eq!(filtered(), Some(true));
                });
            },
        );
    }

    /// `DeployerBlock.setPlacedBy`: a deployer placed by a deployer is its owner's.
    #[test]
    fn a_deployer_a_deployer_places_has_its_owner() {
        isolated_assembly(
            "glue::processing::tests::a_deployer_a_deployer_places_has_its_owner",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                crate::glue::world::with_test_world(world, || {
                    let state = s.state(crate::glue::trains::test_server::DEPLOYER);
                    let flags = crate::glue::server::update_all();
                    let mut place = |pos: [i32; 3]| {
                        deployer::placed_by(0, pos, FAKE);
                        assert!(s.level().set_state(pos, state, flags));
                        deployer::placed(0, pos);
                        with_world(|w| w.dims[0].deployers[&pos].owner).flatten()
                    };
                    assert_eq!(
                        as_deployer(Some(PLAYER), || place([0, 64, 0])),
                        Some(PLAYER)
                    );
                    assert_eq!(as_deployer(None, || place([2, 64, 0])), Some(FAKE));
                });
            },
        );
    }

    #[test]
    fn a_clicker_is_the_real_player_or_the_fake_one_acting() {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        join_both(&mut s);
        let clicker = |s: &mut TestServer, player, acting| {
            s.act(acting, None);
            let click = crate::platform::__private::parts_installation::block_click(
                crate::platform::LogicalSide::Server,
                crate::platform::LevelDimension::Overworld,
                POS,
                crate::platform::BlockHit::new([0.5, 65.0, 0.5], [0, 1, 0], false),
                crate::platform::Hand::Main,
                None,
                (player, 100),
            );
            crate::glue::clicker(s, &click).map(crate::platform::PlayerRef::uuid)
        };
        assert_eq!(clicker(&mut s, PLAYER, PLAYER), Some(PLAYER));
        assert_eq!(clicker(&mut s, FAKE, FAKE), Some(FAKE));
        // A click of neither: nobody else's is taken for it.
        assert_eq!(clicker(&mut s, FAKE, PLAYER), None);
        assert_eq!(clicker(&mut s, PLAYER, FAKE), Some(PLAYER));
    }
}

#[cfg(test)]
mod over_basin_tests {
    use super::*;
    use crate::glue::trains::test_server::{BASIN, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const PRESS: &str = "create:mechanical_press[facing=north]";
    const MIXER: &str = "create:mechanical_mixer";

    /// `MechanicalPressBlock.canSurvive`, `MechanicalMixerBlock.canSurvive` and
    /// `BasinBlock.canSurvive`: none stands with the other, and each stands with anything else.
    #[test]
    fn a_press_or_mixer_and_a_basin_do_not_stand_together() {
        isolated_assembly(
            "glue::processing::over_basin_tests::a_press_or_mixer_and_a_basin_do_not_stand_together",
            || {
                let extra = [(PRESS, 0), (MIXER, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    s.place([0, 64, 0], BASIN);
                    s.place([4, 64, 0], "minecraft:stone");
                    let view = s.level_view();
                    for block in [PRESS, MIXER] {
                        assert!(!fits_over(&view, [0, 65, 0]), "{block} on a basin");
                        assert!(fits_over(&view, [4, 65, 0]), "{block} on stone");
                        assert!(fits_over(&view, [8, 65, 0]), "{block} on air");
                    }
                    for (x, block) in [(12, PRESS), (16, MIXER), (20, "minecraft:stone")] {
                        s.place([x, 65, 0], block);
                        let under = fits_under(&s.level_view(), [x, 64, 0]);
                        assert_eq!(under, x == 20, "a basin under {block}");
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod click_prediction_tests {
    use super::*;
    use crate::glue::interaction::TestClient;
    use crate::glue::trains::test_server::{DEPLOYER, TestServer, isolated_assembly};
    use crate::platform::{BlockHit, Hand, InteractionResult, LevelDimension, LogicalSide};

    const BURNER: &str = "create:blaze_burner[blaze=smouldering,facing=north]";
    const SEETHING: &str = "create:blaze_burner[blaze=seething,facing=north]";
    const CRATE: &str = "create:creative_crate[facing=north]";
    const SAW: &str = "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
    const SAW_ASIDE: &str =
        "create:mechanical_saw[axis_along_first=false,facing=north,flipped=false]";

    /// A click of `held` at `at` in `block` is the block's on the client too, so neither the
    /// stack nor the other hand is used.
    #[test]
    fn the_client_takes_clicks_on_burners_deployers_saws_and_crates() {
        isolated_assembly(
            "glue::processing::click_prediction_tests::the_client_takes_clicks_on_burners_deployers_saws_and_crates",
            || {
                let (coal, stone) = ("minecraft:coal", "minecraft:stone");
                let (mut server, _) = TestServer::with_create(
                    &[
                        (BURNER, 0),
                        (SEETHING, 1),
                        (CRATE, 0),
                        (SAW, 0),
                        (SAW_ASIDE, 1),
                    ],
                    &[coal, stone, "create:wrench"],
                );
                server.fake.join(1, 1);
                let player = crate::glue::player_of(&server, 1).unwrap();
                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let pos = [1, 64, 1];
                let front = [0.5, 0.0, 0.5];
                let top = [0.5, 13.5 / 16.0, 0.5];
                for (block, held, at, want) in [
                    (BURNER, coal, top, true),
                    (BURNER, stone, top, false),
                    (SEETHING, coal, top, false),
                    (DEPLOYER, stone, front, true),
                    (DEPLOYER, "create:wrench", front, false),
                    (DEPLOYER, stone, top, false),
                    (CRATE, stone, top, true),
                    (CRATE, "create:wrench", top, false),
                    (CRATE, stone, front, false),
                    (SAW, stone, top, false),
                    (SAW, "", top, true),
                    (SAW_ASIDE, "", top, false),
                ] {
                    client.server.place(pos, block);
                    let stack = (!held.is_empty()).then(|| client.server.stack_of(held, 2));
                    let click = crate::platform::__private::parts_installation::block_click(
                        LogicalSide::Client,
                        LevelDimension::Overworld,
                        pos,
                        BlockHit::new([1.0 + at[0], 64.0 + at[1], 1.0 + at[2]], [0, 1, 0], false),
                        Hand::Main,
                        stack.as_ref(),
                        (1, 0),
                    );
                    let state = client.server.state(block);
                    let taken = if block == CRATE {
                        crate::glue::decor::predict_item_on(&mut client, state, &click)
                            == Some(InteractionResult::Success)
                    } else {
                        let (block, info) = crate::glue::client_state(&client, state).unwrap();
                        predict_machine(&client, block, &info, &click).is_some()
                    };
                    assert_eq!(taken, want, "{block} {held} {at:?}");
                }
            },
        );
    }
}
