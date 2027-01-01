//! Create's equipment (`create_engine::equipment` holds the rules): backtanks filled by their
//! shaft, their air kept on the item (and shown as its bar, and on a potato cannon's while it
//! uses it: `backtank_bar`), the diving helmet's breathing, the extendo grip's reach (blocks and,
//! as Create's client pick and `ExtendoGripInteractionPacket` give, entities as far), its +2
//! knockback and its wear on any damage its holder deals, paid with backtank air when there is
//! some. The grip lends the game's entity interaction range the reach Create picks to (the
//! block reach, half a block less out of creative). On the pick used by clicks, a block still
//! wins over an entity hit that needed the added reach, as in Create's supplemental ray.
//! A whole netherite diving set makes its wearer immune to fire (`NetheriteDivingHandler`), and a
//! diving helmet sees further under water, the netherite one in lava (`getFogDensity`). The
//! extendo grip is drawn by a special item model (`GripModel`) posed as Create's: an item model
//! node of the glue's (`create:extendo_grip_pose`) picks, by where it is drawn and the game time,
//! one of the poses `create-data prepare` lists (the cog turned to a tenth of its 45° repeat,
//! the swing in eight steps, the hand pointing, punching or holding). `render_hand` supplies
//! the actual main-hand swing and identifies the hand showing the grip.
//! Free when unused: a player's tick reads their armour and hands and looks each item up once
//! (the gear each item is, cached by key), and only backtanks with something to do tick.
//!
//! The diving boots sink the local player on its client (`DivingBootsItem
//! .accelerateDescentUnderwater`, from its movement input and its velocity and ground flag);
//! their hold on swimming (`HeavyBootsOnPlayerMixin`: `isUnderWater` false, so no
//! sprint-swimming) is `can_start_swimming`, and `verticalCollision` against a ceiling is a
//! block shape just over the player's box. Netherite diving boots stride and jump through lava
//! (`LavaSwimmingMixin`) wherever the body travels; that hook has no host, so the server keeps
//! each wearer's sprint and eyes as its last tick left them, and the client the local player's.
//!
//! A placed backtank is put on by a click with the chest free (`BacktankBlock.useItemOn`).

use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::{level_index, with_world};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::subsystem::Placed;
use crate::platform::{
    AttributeModifier, AttributeOperation, BlockPart, BreakBlockEvent, Compound, EntityRef,
    EquipmentSlot, Flow, GameMode, Hand, HostSide, HostTransaction, Identifier, ItemKey, ItemPart,
    ItemPlace, ItemStack, LivingRef, ModifierLifetime, PlayerRef, PlayerTickPostEvent, Registrar,
    RegistrationContext, ServerHost, SetPlacedByEvent, SoundSource, StackError, Tag, TagKey,
    TransactionContext,
};
use create_engine::Block;
use create_engine::equipment::{
    self as eq, AIR_KEY, CAPACITY, DOUBLE_RANGE, Gear, MAX_AIR_SUPPLY, SINGLE_RANGE, Tank,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The column's own data key: Create's equipment state beside the rest of Create's.
/// A backtank's air a moving structure carries (`Subsystem::carry_out`).
const CARRIED_AIR: &str = "BacktankAir";
const KEY: &str = "create_equipment";
const AIR: &str = "Air";

/// The backtank every path reads (the save loader, the carry path and the older column): its air
/// and capacity are never negative, and its timer is 0 to 20.
fn backtank(air: i32, timer: i32, capacity: i32) -> eq::Backtank {
    eq::Backtank {
        air: air.max(0),
        timer: timer.clamp(0, 20),
        capacity: capacity.max(0),
    }
}

fn is_backtank(block: create_engine::Block) -> bool {
    matches!(
        block,
        create_engine::Block::CopperBacktank | create_engine::Block::NetheriteBacktank
    )
}
const TIMER: &str = "Timer";
const CAPACITY_KEY: &str = "CapacityEnchantment";

const BLOCK_RANGE: &str = "minecraft:block_interaction_range";
const ENTITY_RANGE: &str = "minecraft:entity_interaction_range";
/// Vanilla's entity interaction range bounds (`RangedAttribute::sanitizeValue`).
/// The pinned SDK has no read for the registered bounds.
const ENTITY_RANGE_BOUNDS: (f64, f64) = (0.0, 64.0);
/// The port's entity reach for a held grip (`dontMissEntitiesWhenYouHaveHighReachDistance`).
static ENTITY_REACH: std::sync::LazyLock<Identifier> = std::sync::LazyLock::new(|| {
    Identifier::parse("create:extendo_entity_range").expect("valid grip reach identifier")
});

/// The extendo grip's item key, requested at registration.
static GRIP_ITEM: std::sync::OnceLock<ItemKey> = std::sync::OnceLock::new();

/// The armour slots in the order the engine's `Tank::slot` counts (head first).
pub(super) const ARMOR: [EquipmentSlot; 4] = [
    EquipmentSlot::Head,
    EquipmentSlot::Chest,
    EquipmentSlot::Legs,
    EquipmentSlot::Feet,
];
/// `ItemPlace::PlayerSlot` numbers the four armour slots from feet (100) to head.
const HEAD_INVENTORY_SLOT: i32 = 103;

/// The copper and netherite backtanks' item keys, requested at registration.
static BACKTANK_ITEMS: std::sync::OnceLock<[ItemKey; 2]> = std::sync::OnceLock::new();
/// The netherite diving helmet's item key, requested at registration.
static NETHERITE_HELMET_ITEM: std::sync::OnceLock<ItemKey> = std::sync::OnceLock::new();
/// `#create:pressurized_air_sources`, resolved at registration so worn-tank checks allocate nothing.
static PRESSURIZED_AIR_SOURCES: std::sync::OnceLock<TagKey<ItemKey>> = std::sync::OnceLock::new();

thread_local! {
    /// The gear each item seen in a gear slot is.
    static GEAR: RefCell<HashMap<ItemKey, Gear>> = RefCell::new(HashMap::new());
    /// Players given an extendo grip's reach (`EXTENDO_MARKER`): empty while nobody holds one.
    static REACH: RefCell<Vec<u128>> = const { RefCell::new(Vec::new()) };
    /// The players (by entity id) whose damage an entity took this tick
    /// (`bufferLivingAttackEvent`): a grip they hold wears.
    static HITTERS: RefCell<Vec<(i32, u8)>> = const { RefCell::new(Vec::new()) };
    /// Players wearing a whole netherite diving set, by entity id: fire can't hurt them
    /// (`NetheriteDivingHandler.setFireImmune`).
    static SERVER_FIRE_GRANTS: RefCell<HashMap<u128, EntityRef>> = RefCell::new(HashMap::new());
    static CLIENT_FIRE_GRANT: std::cell::Cell<Option<EntityRef>> = const { std::cell::Cell::new(None) };
    /// Players (entity ids) whose diving helmet gives them breath this tick.
    static BREATHING: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// Bodies the server moves wearing netherite diving boots, by entity id, as their last tick
    /// left them: the lava travel hook has no host to read them.
    static SERVER_LAVA_BOOTS: RefCell<HashMap<u32, LavaBoots>> = RefCell::new(HashMap::new());
    /// The local player, if it wears netherite diving boots, as its last tick left it.
    static CLIENT_LAVA_BOOTS: std::cell::Cell<Option<(u32, LavaBoots)>> =
        const { std::cell::Cell::new(None) };
}

/// What `DivingBootsItem.getMovementMultiplier` reads of a wearer beyond its travel.
#[derive(Clone, Copy)]
struct LavaBoots {
    sprinting: bool,
    eye_in_lava: bool,
}

fn lava_boots(host: &dyn crate::platform::Host, entity: EntityRef) -> LavaBoots {
    LavaBoots {
        sprinting: entity.is_sprinting(host) == Some(true),
        eye_in_lava: entity.eye_fluid(host).flatten() == Some("minecraft:lava"),
    }
}

/// `LavaSwimmingMixin.onLavaTravel`: after its move in lava, a wearer of netherite diving boots
/// keeps more of its velocity (`DivingBootsItem.getMovementMultiplier`). `LavaGrounded` is
/// whether it began this move on the ground; sprinting and the eyes in lava are as its last
/// tick left them.
pub(crate) fn lava_travel(
    context: &dyn crate::platform::LoopContext,
    event: &mut crate::platform::LivingTravelMovedEvent<'_>,
) {
    if event.mode != crate::platform::TravelMode::Lava {
        return;
    }
    let boots = match context.side() {
        crate::platform::LoopSide::Server => {
            SERVER_LAVA_BOOTS.with_borrow(|m| m.get(&event.entity).copied())
        }
        crate::platform::LoopSide::Client => CLIENT_LAVA_BOOTS
            .get()
            .filter(|(id, _)| *id == event.entity)
            .map(|(_, b)| b),
        _ => None,
    };
    let Some(boots) = boots else {
        return;
    };
    *event.velocity = eq::lava_travel(&eq::LavaWalker {
        motion: *event.velocity,
        on_ground: event.on_ground,
        jumping: event.jumping,
        was_grounded: event.on_ground_before,
        eye_in_lava: boots.eye_in_lava,
        sprinting: boots.sprinting,
    });
}

/// A body's feet took netherite diving boots, or lost them, on the server.
pub(crate) fn feet_changed(
    host: &dyn crate::platform::Host,
    event: &crate::platform::LivingEquipmentChangeEvent<'_>,
) {
    if event.slot != EquipmentSlot::Feet {
        return;
    }
    let entity = event.entity.entity();
    let netherite = event
        .to
        .as_ref()
        .is_some_and(|s| Gear::of(&s.item().name(host)) == Gear::Boots(true));
    SERVER_LAVA_BOOTS.with_borrow_mut(|m| {
        if netherite {
            m.insert(entity.id(), lava_boots(host, entity));
        } else {
            m.remove(&entity.id());
        }
    });
}

/// The end of a body's server tick: what its next lava travel reads.
pub(crate) fn entity_ticked(host: &dyn crate::platform::Host, id: u32) {
    if SERVER_LAVA_BOOTS.with_borrow(|m| !m.contains_key(&id)) {
        return;
    }
    let Some(entity) = host.entity(id) else {
        return;
    };
    let boots = lava_boots(host, entity);
    SERVER_LAVA_BOOTS.with_borrow_mut(|m| m.insert(id, boots));
}

pub struct Equipment;

thread_local! {
    /// The local player's last movement input: forward, strafe, jump, sneak.
    static INPUT: std::cell::Cell<(f32, f32, bool, bool)> =
        const { std::cell::Cell::new((0.0, 0.0, false, false)) };
}

/// Share the final sampled movement input with the diving boots and belt travel.
pub(crate) fn sample_movement(input: &crate::platform::MovementInput) {
    let keys = &input.key_presses;
    INPUT.set((
        input.move_vector[1],
        input.move_vector[0],
        keys.jump,
        keys.sneak,
    ));
}

/// The applied horizontal axes observed by the movement input hook this travel tick.
pub(crate) fn player_steering() -> bool {
    let (forward, strafe, _, _) = INPUT.get();
    forward != 0.0 || strafe != 0.0
}

pub(crate) fn wears_diving_boots(host: &dyn crate::platform::Host, stack: &ItemStack) -> bool {
    matches!(gear_of(host, stack), Gear::Boots(_))
}

/// `HeavyBootsOnPlayerMixin.create$noSwimmingWithHeavyBootsOn`: a diving boots wearer is never
/// under water to the swim checks, so it neither starts swimming nor sprints in deep water.
pub(crate) fn can_start_swimming(
    host: &dyn crate::platform::Host,
    event: &crate::platform::CanStartSwimmingEvent,
) -> Option<bool> {
    let boots = host
        .living(event.player.entity())
        .and_then(|l| l.equipment(host, EquipmentSlot::Feet));
    boots
        .is_some_and(|b| wears_diving_boots(host, &b))
        .then_some(false)
}

/// `DivingBootsItem.accelerateDescentUnderwater` for the local player, on its client (which
/// moves it): in water, not swimming or flying, it sinks 0.05 a tick faster, jumps 0.5 off the
/// ground, and walks 1.3 times as fast while slower than 0.145. Netherite ones are kept for its
/// lava travel (`lava_travel`).
fn diving_boots(host: &mut dyn crate::platform::ClientHost, player: PlayerRef) {
    if host.local_player() != Some(player) {
        return;
    }
    let h: &dyn crate::platform::Host = &*host;
    let e = player.entity();
    let boots = h
        .living(e)
        .and_then(|l| l.equipment(h, EquipmentSlot::Feet))
        .map(|s| gear_of(h, &s));
    CLIENT_LAVA_BOOTS.set((boots == Some(Gear::Boots(true))).then(|| (e.id(), lava_boots(h, e))));
    if !matches!(boots, Some(Gear::Boots(_))) {
        return;
    }
    let mut in_water = false;
    let read = e.visit_fluid_heights(h, &mut |id, _| {
        in_water = id == "minecraft:water";
        if in_water {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    });
    let in_water = read.is_ok() && in_water;
    let swimming = e.pose(h) == Some("swimming");
    let flying = player.abilities(h).is_some_and(|a| a.flying);
    if !eq::boots_affect(true, in_water, swimming, flying) {
        return;
    }
    let Some(motion) = e.delta_movement(h) else {
        return;
    };
    // `verticalCollision` has no read: a block shape just over the box stands in for a ceiling.
    let ceiling = e.bounding_box(h).is_some_and(|[lo, hi]| {
        h.level(h.dimension()).is_some_and(|l| {
            let probe = [lo[0], hi[1], lo[2], hi[0], hi[1] + 1.0e-3, hi[2]];
            l.has_collisions(h, probe) == Some(true)
        })
    });
    let (forward, strafe, jumping, shift) = INPUT.get();
    let (v, on_ground) = eq::accelerate_descent(&eq::Diver {
        motion,
        jumping,
        on_ground: e.on_ground(h) == Some(true),
        vertical_collision: ceiling,
        zza: forward,
        xxa: strafe,
        shift,
    });
    let _ = e.set_on_ground(&mut *host, on_ground);
    let _ = e.set_delta_movement(&mut *host, v);
}

/// A hitter not found by its player tick within two ticks was no player (a mob's hit).
fn age_hitters() {
    HITTERS.with_borrow_mut(|h| {
        h.retain_mut(|(_, age)| {
            *age += 1;
            *age <= 2
        })
    });
}

impl Subsystem for Equipment {
    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if matches!(block, Block::CopperBacktank | Block::NetheriteBacktank) {
            BacktankCogs.submit(host, event);
        }
        false
    }

    /// `BacktankBlock.useItemOn`: a player not sneaking, with no block in the main hand and
    /// nothing worn on the chest, puts a placed backtank on (`getCloneItemStack`), with
    /// an item pickup sound; the block goes without drops.
    fn right_click_block(
        &self,
        host: HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> Flow {
        let HostSide::Server(host) = host else {
            return Flow::Continue;
        };
        let click = event.click;
        let Some(player) = host.player(click.player) else {
            return Flow::Continue;
        };
        let dimension = click.dimension.key().id().to_owned();
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return Flow::Continue;
        };
        let pos = click.pos;
        let Some((block, _)) = lv.block_state(pos).and_then(backtank_block) else {
            return Flow::Continue;
        };
        let Some(living) = lv.host.living(player.entity()) else {
            return Flow::Continue;
        };
        let host = &*lv.host;
        let sneaking = player.entity().is_shift_key_down(host) == Some(true);
        let block_in_hand = living
            .hand_item(host, Hand::Main)
            .is_some_and(|s| host.item_block(s.item()).is_some());
        let worn = living.equipment(host, EquipmentSlot::Chest).is_some();
        if sneaking || block_in_hand || worn {
            return Flow::Continue;
        }
        let entity = host.block_entity(lv.level, pos);
        let Some(stack) = picked(host, entity, lv.dim, pos, block) else {
            return Flow::Continue;
        };
        // Worn first: a refused write leaves the backtank where it stands.
        if living
            .set_equipment(lv.host, EquipmentSlot::Chest, Some(stack))
            .is_err()
        {
            return Flow::Continue;
        }
        if !lv.destroy_block(pos, false) {
            let _ = living.set_equipment(lv.host, EquipmentSlot::Chest, None);
            *event.cancellation_result = crate::platform::InteractionResult::Fail;
            return Flow::Cancel;
        }
        let at = pos.map(|v| f64::from(v) + 0.5);
        lv.level.play_sound(
            &mut *lv.host,
            "minecraft:entity.item.pickup",
            at,
            SoundSource::Players,
            0.75,
            1.0,
            None,
        );
        *event.cancellation_result = crate::platform::InteractionResult::Success;
        Flow::Cancel
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let keys = [
            r.item_key("create:copper_backtank"),
            r.item_key("create:netherite_backtank"),
        ];
        for key in keys {
            r.item_part(key, BacktankBar);
        }
        for block in [Block::CopperBacktank, Block::NetheriteBacktank] {
            states::block_part(r, block, BacktankPlacement);
        }
        let _ = BACKTANK_ITEMS.set(keys);
        super::worn::request(&mut |id| r.item_key(id));
        let _ = GRIP_ITEM.set(r.item_key("create:extendo_grip"));
        let _ = NETHERITE_HELMET_ITEM.set(r.item_key("create:netherite_diving_helmet"));
        let _ = PRESSURIZED_AIR_SOURCES.set(r.tag_key("create:pressurized_air_sources").typed());
    }

    fn entity_leave_level(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityLeaveLevelEvent<'_>,
    ) {
        SERVER_LAVA_BOOTS.with_borrow_mut(|m| m.remove(&event.entity));
    }

    fn world_closed(&self) {
        GEAR.with_borrow_mut(HashMap::clear);
        REACH.with_borrow_mut(Vec::clear);
        HITTERS.with_borrow_mut(Vec::clear);
        SERVER_FIRE_GRANTS.with_borrow_mut(HashMap::clear);
        BREATHING.with_borrow_mut(Vec::clear);
        SERVER_LAVA_BOOTS.with_borrow_mut(HashMap::clear);
    }

    /// A backtank's air (`BacktankBlockEntity.write`) rides with it.
    fn carry_out(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        _b: create_engine::Block,
        out: &mut Compound,
    ) {
        let dim = lv.dim;
        if let Some(b) = with_world(|w| w.dims[dim].backtanks.remove(&pos)).flatten() {
            out.insert(
                CARRIED_AIR.into(),
                Tag::IntArray(vec![b.air, b.timer, b.capacity]),
            );
        }
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: create_engine::Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        if !is_backtank(block) {
            return;
        }
        let int = |k: &str| match own.get(&k.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        let b = backtank(int(AIR), int(TIMER), int(CAPACITY_KEY));
        out.insert(
            CARRIED_AIR.into(),
            Tag::IntArray(vec![b.air, b.timer, b.capacity]),
        );
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        _b: create_engine::Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        if let Some(Tag::IntArray(v)) = data.get(&CARRIED_AIR.into())
            && let [air, timer, capacity] = v[..]
        {
            let dim = lv.dim;
            let b = backtank(air, timer, capacity);
            with_world(|w| w.load_backtanks(dim, std::iter::once((pos, b))));
        }
    }

    /// The `backtanks` an older version kept in the column.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        let Some(Tag::Compound(own)) = data.get(&KEY.into()) else {
            return;
        };
        let Some(Tag::IntArray(v)) = own.get(&"backtanks".into()) else {
            return;
        };
        let saved: Vec<([i32; 3], eq::Backtank)> = v
            .as_chunks::<6>()
            .0
            .iter()
            .map(|c| ([c[0], c[1], c[2]], backtank(c[3], c[4], c[5])))
            .collect();
        let dim = lv.dim;
        with_world(|w| w.load_backtanks(dim, saved.into_iter()));
    }

    /// `BacktankBlockEntity.write`: `Air`, `Timer` and `CapacityEnchantment` of each backtank
    /// holding air.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        let dim = lv.dim;
        let tanks = with_world(|w| w.column_backtanks(dim, chunk[0], chunk[1])).unwrap_or_default();
        for (pos, b) in tanks {
            out.entry(pos).or_default().extend([
                (AIR.into(), Tag::Int(b.air)),
                (TIMER.into(), Tag::Int(b.timer)),
                (CAPACITY_KEY.into(), Tag::Int(b.capacity)),
            ]);
        }
    }

    /// `BacktankBlockEntity.read`.
    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        if !is_backtank(block) {
            return;
        }
        let int = |k: &str| match tag.get(&k.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        let b = backtank(int(AIR), int(TIMER), int(CAPACITY_KEY));
        let dim = lv.dim;
        with_world(|w| w.load_backtanks(dim, std::iter::once((pos, b))));
    }

    fn steady(&self, block: create_engine::Block, fields: &mut Compound) {
        if is_backtank(block) {
            super::entity_data::strip(fields, &[TIMER]);
        }
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        if is_backtank(block) {
            &[AIR, TIMER, CAPACITY_KEY]
        } else {
            &[]
        }
    }

    fn idle_tick(&self, lv: &mut ServerLevel<'_>) {
        if lv.dim == 0 {
            age_hitters();
        }
    }

    /// Before the solve: backtanks with something to do fill (`BacktankBlockEntity.tick`).
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        if lv.dim == 0 {
            age_hitters();
        }
        let dim = lv.dim;
        let rules = config::rules();
        for (pos, speed) in with_world(|w| w.filling_backtanks(dim)).unwrap_or_default() {
            let filled = with_world(|w| {
                let f = w.dims[dim]
                    .backtanks
                    .get_mut(&pos)?
                    .tick(speed, false, &rules);
                if f.is_some() {
                    w.backtank_changed(dim, pos);
                }
                // `if (getComparatorOutput() != prevComparatorLevel)
                // updateNeighbourForOutputSignal`.
                if f.is_some_and(|f| f.comparator_changed) {
                    w.dims[dim].analog_checks.push(pos);
                }
                f
            })
            .flatten();
            if filled.is_some_and(|f| f.full) {
                // `playFilledEffect`.
                let at = pos.map(|v| f64::from(v) + 0.5);
                let entry = &create_engine::sound::CONFIRM;
                crate::glue::processing::play_entry(
                    &mut *lv.host,
                    lv.level,
                    at,
                    SoundSource::Players,
                    entry,
                    0.4,
                    1.0,
                );
            }
        }
    }

    /// `ExtendoGripRenderHandler.tick`: retract the grip and refresh its block-holding pose.
    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        let hold = host.local_player().is_some_and(|p| {
            let off = super::items::held(host, p, Hand::Off);
            let main = super::items::held(host, p, Hand::Main);
            off.is_some_and(|s| matches!(gear_of(host, &s), Gear::ExtendoGrip))
                && main.is_some_and(|s| {
                    host.item_block(s.item()).is_some()
                        && host.item_uses_block_light(&s, crate::platform::ItemDisplayContext::Gui)
                })
        });
        let mut grip = GRIP_RENDER.get();
        grip.swing.tick();
        grip.hold = hold;
        GRIP_RENDER.set(grip);
    }

    fn client_reset(&self) {
        GRIP_RENDER.set(GripRender::default());
        CLIENT_FIRE_GRANT.set(None);
        CLIENT_LAVA_BOOTS.set(None);
    }

    /// The start of a player's tick: on the server the diving helmet's air, before this tick's
    /// breathing; on the local player's client the diving boots and fire prediction.
    fn player_tick_pre(&self, host: HostSide, player: crate::platform::PlayerRef) {
        match host {
            HostSide::Server(host) => helmet_breath(host, player),
            HostSide::Client(host) => {
                diving_boots(host, player);
                if host.local_player() != Some(player) {
                    return;
                }
                let entity = player.entity();
                if full_netherite(host, player) {
                    if (CLIENT_FIRE_GRANT.get() == Some(entity)
                        || entity.fire_immune(host) != Some(true))
                        && entity.set_client_fire_immunity(host, true)
                    {
                        CLIENT_FIRE_GRANT.set(Some(entity));
                    }
                } else if CLIENT_FIRE_GRANT.take() == Some(entity) {
                    entity.set_client_fire_immunity(host, false);
                }
            }
        }
    }

    /// The end of a player's server tick (`EntityTickEvent`): the extendo grip's reach and the
    /// netherite diving set.
    fn player_tick(&self, host: HostSide, event: &mut PlayerTickPostEvent) {
        let HostSide::Server(host) = host else {
            return;
        };
        let player = event.player;
        extendo_reach(host, player);
        let id = player.entity().id() as i32;
        let hits = HITTERS.with_borrow_mut(|h| {
            let n = h.len();
            h.retain(|(e, _)| *e != id);
            n - h.len()
        });
        for _ in 0..hits {
            wear_extendo(host, player);
        }
        netherite_set(host, player);
    }

    /// `bufferLivingAttackEvent`: damage a player caused wears the grip they hold.
    fn living_incoming_damage(
        &self,
        _level: &mut dyn crate::platform::HitHost,
        event: &mut crate::platform::LivingIncomingDamageEvent<'_>,
    ) -> Flow {
        if event.source.causing != 0 {
            HITTERS.with_borrow_mut(|h| h.push((event.source.causing, 0)));
        }
        Flow::Continue
    }

    /// `attacksByExtendoGripHaveMoreKnockback`: a hit by a player (its direct entity) holding a
    /// grip in either hand pushes 2 harder.
    fn living_knockback(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut crate::platform::LivingKnockbackEvent<'_>,
    ) {
        let Some(grip) = GRIP_ITEM.get() else {
            return;
        };
        if event.attacker == 0 || event.source.direct != event.attacker {
            return;
        }
        let holds = [&event.attacker_main, &event.attacker_off]
            .into_iter()
            .any(|s| s.as_ref().is_some_and(|s| s.item() == *grip));
        if holds {
            event.strength += 2.0;
        }
    }

    fn special_model_renderers(&self, renderers: &mut dyn crate::platform::SpecialModelRenderers) {
        let id =
            crate::platform::Identifier::parse("create:extendo_grip").expect("valid identifier");
        renderers.register(
            id,
            crate::platform::SpecialModelFactory::new(
                |config| config.decode::<crate::platform::serde_json::Value>(),
                GripModel::bake,
            ),
        );
        super::worn::special_models(renderers);
    }

    /// `ClientEvents.getFogDensity`: under water a diving helmet sees 6.25 times as far; in lava
    /// the netherite one sees 20 blocks.
    fn render_fog(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::RenderFogEvent<'_>,
    ) {
        use crate::platform::FogType;
        if !matches!(event.fog_type, FogType::Water | FogType::Lava) {
            return;
        }
        let Some(player) = host.local_player() else {
            return;
        };
        if matches!(player.game_mode(host), Some(GameMode::Spectator)) {
            return;
        }
        let Some(living) = host.living(player.entity()) else {
            return;
        };
        let Some(helmet) = living.equipment(host, ARMOR[0]) else {
            return;
        };
        match (gear_of(host, &helmet), event.fog_type) {
            (Gear::Helmet(_), FogType::Water) => event.fog.environmental_end *= 6.25,
            (Gear::Helmet(true), FogType::Lava) => {
                event.fog.environmental_start = -4.0;
                event.fog.environmental_end = 20.0;
            }
            _ => {}
        }
    }

    /// A player breaks a block (`BreakEvent`): a grip wears.
    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        if event.cancelled || super::items::wrench::turning() {
            return Flow::Continue;
        }
        let Some(player) = host.players().acting_player() else {
            return Flow::Continue;
        };
        wear_extendo(host, player);
        Flow::Continue
    }

    /// Any placement wears a held grip (`Placed`).
    fn entity_place(&self, host: &mut dyn ServerHost, event: &mut Placed) -> Flow {
        if event.cancelled {
            return Flow::Continue;
        }
        if let Some(placer) = event.placer
            && let Some(player) = placer.uuid(host).and_then(|u| host.player(u))
        {
            wear_extendo(host, player);
        }
        Flow::Continue
    }

    fn image_place(&self, host: &mut dyn ServerHost, event: &mut Placed) -> Flow {
        self.entity_place(host, event)
    }
}

/// The item always shows its air as a bar (`BacktankItem.isBarVisible`, `getBarWidth`).
struct BacktankBar;

/// `BacktankItem.BAR_COLOR`.
const BAR_COLOR: u32 = 0xEFEFEF;

#[crate::platform::sunrise_part]
impl ItemPart for BacktankBar {
    fn item_bar(
        &self,
        _host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::ItemBarEvent<'_>,
    ) {
        let max = eq::max_air(capacity(event.stack), &config::told());
        let width = eq::air_bar_width(stack_air(event.stack), max);
        *event.bar = Some((width, BAR_COLOR));
    }
}

/// `BacktankBlock.setPlacedBy`: a placed backtank takes the stack's air and Capacity level.
struct BacktankPlacement;

#[crate::platform::sunrise_part]
impl BlockPart for BacktankPlacement {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let Some(stack) = event.stack else {
            return;
        };
        let Some(dim) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| level_index(&d))
        else {
            return;
        };
        let pos = event.pos;
        let (air, capacity) = (stack_air(stack), capacity(stack));
        with_world(|w| {
            if let Some(b) = w.dims[dim].backtanks.get_mut(&pos) {
                b.air = air;
                b.capacity = capacity;
                w.backtank_changed(dim, pos);
                w.dims[dim].analog_checks.push(pos);
            }
        });
    }
}

/// The gear a stack is, by its item once seen.
fn gear(host: &dyn ServerHost, stack: Option<ItemStack>) -> Gear {
    let Some(stack) = stack else {
        return Gear::Other;
    };
    let key = stack.item();
    if let Some(g) = GEAR.with_borrow(|c| c.get(&key).copied()) {
        return g;
    }
    let g = Gear::of(&key.name(host));
    GEAR.with_borrow_mut(|c| c.insert(key, g));
    g
}

/// The gear a stack is, on either side.
fn gear_of(host: &dyn crate::platform::Host, stack: &ItemStack) -> Gear {
    Gear::of(&stack.item().name(host))
}

fn backtank_block(state: crate::platform::BlockState) -> Option<(Block, bool)> {
    let id = states::id(state)?;
    with_world(|w| {
        w.table.get(id).and_then(|(b, i)| {
            matches!(b, Block::CopperBacktank | Block::NetheriteBacktank)
                .then_some((b, i.waterlogged))
        })
    })
    .flatten()
}

/// The item key of `block`'s item.
fn backtank_item(block: Block) -> Option<ItemKey> {
    let [copper, netherite] = *BACKTANK_ITEMS.get()?;
    Some(if block == Block::NetheriteBacktank {
        netherite
    } else {
        copper
    })
}

/// `BacktankBlock.getCloneItemStack`: the backtank `entity` at `pos` with the components it was
/// placed with, its air and its Capacity level.
pub(crate) fn picked(
    host: &dyn crate::platform::Host,
    entity: Option<crate::platform::BlockEntityRef>,
    dim: usize,
    pos: [i32; 3],
    block: Block,
) -> Option<ItemStack> {
    let mut stack = ItemStack::new(backtank_item(block)?, 1)?;
    if let Some(Tag::Compound(kept)) = entity
        .and_then(|e| e.data(host))
        .and_then(|mut data| data.remove(&"components".into()))
    {
        let _ = stack.apply_components(&kept);
    }
    let tank = with_world(|w| w.dims[dim].backtanks.get(&pos).copied())
        .flatten()
        .unwrap_or_default();
    if let Err(error) = set_stack_air(&mut stack, tank.air) {
        crate::create_log!("[create] picked backtank air could not be written: {error:?}");
    }
    set_capacity(&mut stack, tank.capacity);
    Some(stack)
}

/// The air stored on a backtank stack (0 when none), in `minecraft:custom_data`.
fn stack_air(stack: &ItemStack) -> i32 {
    let data = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()));
    match data {
        Some(Tag::Compound(c)) => match c.get(&AIR_KEY.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        },
        _ => 0,
    }
}

fn set_stack_air(stack: &mut ItemStack, air: i32) -> Result<(), StackError> {
    let patch = air_patch(stack, air);
    stack.apply_components(&patch)
}

/// The backtank `stack` as Create's tab hands it out (`BacktankUtil.maxAirWithoutEnchants`).
pub fn full_tank(stack: &ItemStack) -> ItemStack {
    let mut full = stack.clone();
    let _ = set_stack_air(&mut full, eq::max_air(0, &config::told()));
    full
}

/// The component patch that gives `stack` `air`.
fn air_patch(stack: &ItemStack, air: i32) -> Compound {
    let mut c = match stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()))
    {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    c.insert(AIR_KEY.into(), Tag::Int(air));
    Compound::from([("minecraft:custom_data".into(), Tag::Compound(c))])
}

/// The stack's Capacity enchantment level (`getEnchantmentLevel(CAPACITY)`).
fn capacity(stack: &ItemStack) -> i32 {
    let levels = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:enchantments".into()));
    match levels {
        Some(Tag::Compound(c)) => match c.get(&CAPACITY.into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        },
        _ => 0,
    }
}

fn set_capacity(stack: &mut ItemStack, level: i32) {
    if level <= 0 {
        return;
    }
    let mut c = match stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:enchantments".into()))
    {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    c.insert(CAPACITY.into(), Tag::Int(level));
    let patch = Compound::from([("minecraft:enchantments".into(), Tag::Compound(c))]);
    let _ = stack.apply_components(&patch);
}

/// Whether `stack` is a pressurized air source: `#create:pressurized_air_sources`
/// (`BacktankUtil`'s supplier), which Create's own backtanks and other mods' are in.
fn is_pressurized_air_source(host: &dyn crate::platform::Host, stack: &ItemStack) -> bool {
    let tag = PRESSURIZED_AIR_SOURCES.get().copied().or_else(|| {
        Identifier::parse("create:pressurized_air_sources")
            .ok()
            .and_then(|t| host.tags().key(&t))
            .map(TagKey::typed)
    });
    tag.is_some_and(|tag| host.tags().is_in_tag(stack.item(), tag) == Some(true))
}

/// Whether a `minecraft:damage_resistant` component tag resists `#minecraft:is_fire`
/// (`DataComponents.FIRE_RESISTANT` on earlier versions).
fn resists_fire(component: Option<&Tag>) -> bool {
    match component {
        Some(Tag::Compound(c)) => matches!(
            c.get(&"types".into()),
            Some(Tag::String(t)) if t.to_string_lossy() == "#minecraft:is_fire"
        ),
        _ => false,
    }
}

/// `stack.has(DataComponents.FIRE_RESISTANT)`: the stack's `minecraft:damage_resistant`
/// component (patched on it or by its item's default) resists `#minecraft:is_fire`.
fn is_fire_resistant(host: &dyn crate::platform::Host, stack: &ItemStack) -> bool {
    resists_fire(
        super::items::filters::component(host, stack, "minecraft:damage_resistant").as_ref(),
    )
}

/// The worn tanks (`BacktankUtil`'s supplier: every armour slot holding a backtank).
fn worn_tanks(
    host: &dyn crate::platform::Host,
    living: LivingRef,
    rules: &create_engine::config::Server,
) -> Vec<Tank> {
    ARMOR
        .iter()
        .enumerate()
        .filter_map(|(slot, &s)| {
            let stack = living.equipment(host, s)?;
            Tank::worn(slot, is_pressurized_air_source(host, &stack), || {
                (
                    stack_air(&stack),
                    eq::max_air(capacity(&stack), rules),
                    is_fire_resistant(host, &stack),
                )
            })
        })
        .collect()
}

/// Whether `player` wears a whole netherite diving set (`NetheriteDivingHandler`'s four bits),
/// on either side.
fn full_netherite(host: &dyn crate::platform::Host, player: PlayerRef) -> bool {
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    let Some(head) = living.equipment(host, ARMOR[0]) else {
        return false;
    };
    let helmet = match NETHERITE_HELMET_ITEM.get() {
        Some(&key) => head.item() == key,
        None => head.item().name(host) == "create:netherite_diving_helmet",
    };
    if !helmet {
        return false;
    }
    let Some(chest) = living.equipment(host, ARMOR[1]) else {
        return false;
    };
    if !(is_pressurized_air_source(host, &chest)
        && is_fire_resistant(host, &chest)
        && stack_air(&chest) > 0)
    {
        return false;
    }
    // `isNetheriteArmor`: any fire-resistant piece in the legs and boots slots.
    living
        .equipment(host, ARMOR[2])
        .is_some_and(|s| is_fire_resistant(host, &s))
        && living
            .equipment(host, ARMOR[3])
            .is_some_and(|s| is_fire_resistant(host, &s))
}

/// `NetheriteDivingHandler`: a netherite diving helmet, a netherite backtank with air, and
/// fire-resistant (netherite) leggings and boots make the wearer immune to fire; while they are,
/// they stop burning.
fn netherite_set(host: &mut dyn ServerHost, player: PlayerRef) {
    let entity = player.entity();
    let uuid = player.uuid();
    if full_netherite(&*host, player) {
        let own = SERVER_FIRE_GRANTS.with_borrow(|grants| grants.get(&uuid) == Some(&entity));
        if (own || entity.fire_immune(&*host) != Some(true)) && entity.set_fire_immunity(host, true)
        {
            SERVER_FIRE_GRANTS.with_borrow_mut(|grants| grants.insert(uuid, entity));
        }
    } else if SERVER_FIRE_GRANTS.with_borrow_mut(|grants| grants.remove(&uuid)) == Some(entity) {
        entity.set_fire_immunity(host, false);
    }
}

pub(crate) fn player_logged_out(uuid: u128) {
    SERVER_FIRE_GRANTS.with_borrow_mut(|grants| grants.remove(&uuid));
}

/// Whether `player`'s diving helmet gives breath this tick, for `living_breathe`.
fn helmet_breath(host: &mut dyn ServerHost, player: PlayerRef) {
    let helmet = host
        .living(player.entity())
        .map(|living| gear(host, living.equipment(&*host, ARMOR[0])));
    let breathes = match helmet {
        Some(Gear::Helmet(fire_resistant)) => breathe(host, player, fire_resistant),
        _ => false,
    };
    let id = player.entity().id();
    BREATHING.with_borrow_mut(|b| {
        b.retain(|e| *e != id);
        if breathes {
            b.push(id);
        }
    });
}

/// What a diving helmet asks of its wearer, on either side.
struct Diver {
    tanks: Vec<Tank>,
    in_lava: bool,
    /// Without the helmet: `!isEyeInFluid(WATER) || hasEffect(WATER_BREATHING) ||
    /// abilities.invulnerable`.
    can_breathe: bool,
}

fn diver(host: &dyn crate::platform::Host, player: PlayerRef) -> Option<Diver> {
    let entity = player.entity();
    let living = host.living(entity)?;
    let tanks = worn_tanks(host, living, &config::told());
    let eye_in_water = (entity.eye_fluid(host).flatten())
        .is_some_and(|f| f == "minecraft:water" || f == "minecraft:flowing_water")
        && !eye_in_bubbles(host, player);
    let water_breathing = (host.effect_key("minecraft:water_breathing"))
        .is_some_and(|e| living.effect(host, e).is_some());
    let invulnerable = matches!(
        player.game_mode(host),
        Some(GameMode::Creative | GameMode::Spectator)
    );
    Some(Diver {
        tanks,
        in_lava: entity.is_in_lava(host).unwrap_or(false),
        can_breathe: !eye_in_water || water_breathing || invulnerable,
    })
}

/// A bubble column holds air to breathe (`LivingEntity.baseTick`).
fn eye_in_bubbles(host: &dyn crate::platform::Host, player: PlayerRef) -> bool {
    (player.entity().eye_position(host))
        .zip(player.level(host))
        .and_then(|(eye, level)| level.block(host, eye.map(|v| v.floor() as i32)))
        .is_some_and(|b| b.name(host) == "minecraft:bubble_column")
}

/// `RemainingAirOverlay`, over the air bar: the tank in use and the time its wearer has left.
pub(crate) fn air_layer(
    host: &dyn crate::platform::ClientHost,
    draw: &mut dyn crate::platform::DrawContext,
) {
    let Some(player) = host.local_player() else {
        return;
    };
    if host.hud_mode() != crate::platform::HudMode::AllVisible
        || matches!(
            player.game_mode(host),
            Some(GameMode::Creative | GameMode::Spectator)
        )
    {
        return;
    }
    let Some(living) = host.living(player.entity()) else {
        return;
    };
    let helmet = living.equipment(host, ARMOR[0]).map(|s| gear_of(host, &s));
    let Some(Gear::Helmet(fire_resistant)) = helmet else {
        return;
    };
    let Some(diver) = diver(host, player) else {
        return;
    };
    let left = eq::air_left(
        Some(fire_resistant),
        diver.in_lava,
        diver.can_breathe,
        &diver.tanks,
    );
    let (Some(air), Some(used)) = (left, eq::with_air(&diver.tanks).first().copied()) else {
        return;
    };
    let Some(tank) = living.equipment(host, ARMOR[used.slot]) else {
        return;
    };
    let [w, h] = draw.size();
    let x = (w / 2.0).floor() + 90.0;
    let y = h - 53.0 + if used.fire_resistant { 9.0 } else { 0.0 };
    let rate = host.tick_rate().map_or(20.0, |t| t.tick_rate);
    let (time, color) = eq::time_left(air, rate);
    draw.item(tank.item(), [x, y], 16.0);
    draw.text(&time, [x + 16.0, y + 5.0], color, true);
}

/// `DivingHelmetItem.breatheUnderwater`: one air a second from the emptiest tank; true when
/// the helmet gives breath this tick (`living_breathe` answers it).
fn breathe(host: &mut dyn ServerHost, player: PlayerRef, fire_resistant: bool) -> bool {
    let Some(diver) = diver(&*host, player).filter(|d| !d.tanks.is_empty()) else {
        return false;
    };
    let now = player
        .level(&*host)
        .and_then(|l| l.game_time(&*host))
        .unwrap_or(0);
    let breath = eq::breathe(
        Some(fire_resistant),
        diver.in_lava,
        diver.can_breathe,
        &diver.tanks,
        now,
    );
    super::advancements::diving(host, player, breath.refill, breath.lava_diving);
    if let Some(slot) = breath.consume
        && !consume_air(host, player, slot, 1)
    {
        return false;
    }
    breath.refill
}

/// `LivingBreatheEvent` for a player the helmet gives breath this tick: `setCanBreathe(true)`,
/// `setRefillAirAmount(getMaxAirSupply())`.
pub(crate) fn living_breathe(event: &mut crate::platform::LivingBreatheEvent) {
    if BREATHING.with_borrow_mut(|b| {
        let at = b.iter().position(|e| *e == event.entity.entity().id());
        at.map(|i| b.swap_remove(i)).is_some()
    }) {
        event.can_breathe = true;
        event.refill = MAX_AIR_SUPPLY;
    }
}

/// `BacktankUtil.consumeAir` on the tank in armour slot `slot`, with its warnings.
/// A refused write spends no air and grants no protection.
fn consume_air(host: &mut dyn ServerHost, player: PlayerRef, slot: usize, amount: i32) -> bool {
    let Ok(warnings) = host.transaction(|host, tx| debit_air(host, tx, player, slot, amount))
    else {
        return false;
    };
    warn_air(host, player, warnings);
    true
}

fn debit_air(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    player: PlayerRef,
    slot: usize,
    amount: i32,
) -> Result<Vec<eq::Warning>, ()> {
    let place = ItemPlace::PlayerSlot {
        player: player.uuid(),
        // Our armour order starts at the head; inventory slots count from the feet.
        slot: HEAD_INVENTORY_SLOT - slot as i32,
    };
    let mut warnings = None;
    place
        .edit(host, tx, |stack| {
            let Some(before) = stack.original().project() else {
                return;
            };
            let max = eq::max_air(capacity(&before), &config::rules());
            let (after, triggered) = eq::consume_air(stack_air(&before), max, amount);
            if stack.apply_components(&air_patch(&before, after)).is_ok() {
                warnings = Some(triggered);
            }
        })
        .map_err(|_| ())?;
    warnings.ok_or(())
}

pub(crate) fn warn_air(host: &mut dyn ServerHost, player: PlayerRef, warnings: Vec<eq::Warning>) {
    if warnings.is_empty() {
        return;
    }
    let Some(name) = player.name(&*host).map(str::to_owned) else {
        return;
    };
    for w in warnings {
        // sendWarning: DENY and STEAM at the player, then a subtitle under an empty title.
        if let (Some(level), Some(at)) = (player.level(&*host), player.entity().position(&*host)) {
            let at = at.map(|v| v.floor() + 0.5);
            let entry = &create_engine::sound::DENY;
            crate::glue::processing::play_entry(
                host,
                level,
                at,
                SoundSource::Players,
                entry,
                1.0,
                1.25,
            );
            level.play_sound(
                host,
                "create:steam",
                at,
                SoundSource::Neutral,
                0.5,
                0.5,
                None,
            );
        }
        let color = if w == eq::Warning::Depleted {
            "red"
        } else {
            "gold"
        };
        let commands = host.commands();
        commands.run_command(&format!("title {name} times 10 40 10"));
        commands.run_command(&format!(
            "title {name} subtitle {{\"text\":\"\u{26A0} \",\"color\":\"{color}\",\"extra\":[{{\"translate\":\"{}\",\"color\":\"gray\"}}]}}",
            w.key()
        ));
        commands.run_command(&format!("title {name} title \"\""));
    }
}

/// `BacktankUtil.canAbsorbDamage`: the emptiest nonempty worn tank pays for a tool use.
fn absorb(host: &mut dyn ServerHost, player: PlayerRef, uses_per_tank: i32) -> bool {
    let Ok(Some(warnings)) =
        host.transaction(|host, tx| debit_backtank(host, tx, player, uses_per_tank))
    else {
        return false;
    };
    warn_air(host, player, warnings);
    true
}

/// Journal a use against the tank; `None` means the tool must pay wear instead.
/// Warn only after the caller's transaction commits.
pub(crate) fn debit_backtank(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    player: PlayerRef,
    uses_per_tank: i32,
) -> Result<Option<Vec<eq::Warning>>, ()> {
    if uses_per_tank == 0 || player.is_creative(host) == Some(true) {
        return Ok(Some(Vec::new()));
    }
    let living = host.living(player.entity()).ok_or(())?;
    let rules = config::rules();
    let tanks = worn_tanks(host, living, &rules);
    let available = eq::with_air(&tanks);
    let Some(first) = available.first() else {
        return Ok(None);
    };
    debit_air(
        host,
        tx,
        player,
        first.slot,
        eq::absorb_cost(uses_per_tank, &rules),
    )
    .map(Some)
}

/// The gear in each hand.
fn hands(host: &dyn ServerHost, living: LivingRef) -> (Gear, Gear) {
    (
        gear(host, living.hand_item(host, Hand::Main)),
        gear(host, living.hand_item(host, Hand::Off)),
    )
}

/// `dontMissEntitiesWhenYouHaveHighReachDistance`: keep the ordinary block hit when only the
/// grip made the entity reachable.
pub(crate) fn grip_pick(
    host: &dyn crate::platform::ClientHost,
    event: &mut crate::platform::ClientPickEvent<'_>,
) {
    use crate::platform::CrosshairTarget;

    if *event.result != event.original || event.original != event.entity_candidate {
        return;
    }
    let (Some(CrosshairTarget::Entity { point, .. }), Some(block @ CrosshairTarget::Block { .. })) =
        (event.original, event.block_candidate)
    else {
        return;
    };
    let (Some(&grip), Some(player)) = (GRIP_ITEM.get(), host.local_player()) else {
        return;
    };
    let entity = player.entity();
    if host.camera_entity() != Some(entity) {
        return;
    }
    let Some(living) = host.living(entity) else {
        return;
    };
    if ![Hand::Main, Hand::Off].into_iter().any(|hand| {
        living
            .hand_item(host, hand)
            .is_some_and(|stack| stack.item() == grip)
    }) {
        return;
    }
    let (Some(base), Some(modifiers)) = (
        living.attribute_base(host, ENTITY_RANGE),
        crate::glue::attribute_modifiers(living, host, ENTITY_RANGE),
    ) else {
        return;
    };
    if entity_range_without_grip(base, &modifiers)
        .is_some_and(|range| eq::grip_pick_preserves_block(event.origin, point, range))
    {
        *event.result = Some(block);
    }
}

/// Re-evaluate the synced attribute with only the grip's modifier removed. Subtracting its
/// amount from the effective value would also undo the wrong amount under a multiplier.
fn entity_range_without_grip(base: f64, modifiers: &[AttributeModifier]) -> Option<f64> {
    let id = &*ENTITY_REACH;
    if !modifiers.iter().any(|m| &m.id == id) {
        return None;
    }

    let amounts = |operation| {
        modifiers
            .iter()
            .filter(move |m| m.operation == operation && &m.id != id)
            .map(|m| m.amount)
    };
    let additive = amounts(AttributeOperation::AddValue).fold(base, |sum, amount| sum + amount);
    let scaled = amounts(AttributeOperation::AddMultipliedBase)
        .fold(additive, |sum, amount| sum + additive * amount);
    let range = amounts(AttributeOperation::AddMultipliedTotal)
        .fold(scaled, |value, amount| value * (1.0 + amount));
    let (min, max) = ENTITY_RANGE_BOUNDS;
    Some(if range.is_nan() {
        min
    } else {
        range.clamp(min, max)
    })
}

/// `holdingExtendoGripIncreasesRange`: +3 block reach with a grip in one hand, +5 with two.
fn extendo_reach(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(living) = host.living(player.entity()) else {
        return;
    };
    let (main, off) = hands(&*host, living);
    let (main, off) = (main == Gear::ExtendoGrip, off == Gear::ExtendoGrip);
    let uuid = player.uuid();
    if !main && !off && !REACH.with_borrow(|r| r.contains(&uuid)) {
        return;
    }
    let (single, dual) = eq::extendo_reach(main, off);
    for (modifier, on) in [(SINGLE_RANGE, single), (DOUBLE_RANGE, dual)] {
        let Ok(id) = Identifier::parse(modifier.0) else {
            continue;
        };
        let has = crate::glue::attribute_modifiers(living, &*host, BLOCK_RANGE)
            .is_some_and(|m| m.iter().any(|m| m.id == id));
        if has == on {
            continue;
        }
        if on {
            // `AllAdvancements.EXTENDO_GRIP` / `EXTENDO_GRIP_DUAL` as the grip is taken up.
            let name = if modifier.0 == SINGLE_RANGE.0 {
                "extendo_grip"
            } else {
                "extendo_grip_dual"
            };
            super::advancements::award(host, player, name);
            let m = AttributeModifier::new(id, modifier.1, AttributeOperation::AddValue);
            living.add_attribute_modifier(host, BLOCK_RANGE, m, ModifierLifetime::Transient);
        } else {
            living.remove_attribute_modifier(host, BLOCK_RANGE, &id);
        }
    }
    // `dontMissEntitiesWhenYouHaveHighReachDistance`: the client picks entities as far as the
    // block reach (half a block less out of creative), and the server takes the hit
    // (`ExtendoGripInteractionPacket`); the port lends the entity reach the same distance
    // (from 3, or creative's 5).
    let creative = player.is_creative(&*host) == Some(true);
    let entity = match (single, dual) {
        (_, true) => DOUBLE_RANGE.1,
        (true, _) => SINGLE_RANGE.1,
        _ => 0.0,
    };
    let entity = if entity > 0.0 && !creative {
        entity + 1.0
    } else {
        entity
    };
    let id = &*ENTITY_REACH;
    let now = crate::glue::attribute_modifiers(living, &*host, ENTITY_RANGE)
        .and_then(|m| m.iter().find(|m| &m.id == id).map(|m| m.amount));
    if entity == 0.0 && now.is_some() {
        living.remove_attribute_modifier(host, ENTITY_RANGE, id);
    } else if entity > 0.0 && now != Some(entity) {
        if now.is_some() {
            living.remove_attribute_modifier(host, ENTITY_RANGE, id);
        }
        let m = AttributeModifier::new(id.clone(), entity, AttributeOperation::AddValue);
        living.add_attribute_modifier(host, ENTITY_RANGE, m, ModifierLifetime::Transient);
    }
    REACH.with_borrow_mut(|r| {
        r.retain(|p| *p != uuid);
        if single || dual {
            r.push(uuid);
        }
    });
}

/// `findAndDamageExtendoGrip`: a block broken or placed, or a hit landed, with a grip in hand
/// wears it by one unless a worn backtank pays for it.
fn wear_extendo(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(living) = host.living(player.entity()) else {
        return;
    };
    let (main, off) = hands(&*host, living);
    let main = main == Gear::ExtendoGrip;
    if !main && off != Gear::ExtendoGrip {
        return;
    }
    if !absorb(host, player, config::rules().max_extendo_grip_actions) {
        // `hurtAndBreak(1)` (Unbreaking applies; none in creative).
        let slot = if main {
            EquipmentSlot::MainHand
        } else {
            EquipmentSlot::OffHand
        };
        living.hurt_and_break(host, slot, 1);
    }
}

/// The backtanks' drawing on Create's block entity type, registered once kinetics made it.
pub(crate) fn register_cogs(r: &mut dyn Registrar, kind: &crate::platform::BlockEntityTypeKey) {
    if let Err(e) = r.block_entity_part(kind, BacktankCogs) {
        crate::create_log!("[create] the backtanks' block entity part was refused: {e:?}");
    }
}

/// `BacktankRenderer`: the cogs on a backtank's back, turned to its facing (as modelled, north)
/// and spinning about their own axis (x, through 6.5 and 11 sixteenths) at a quarter of its
/// speed in degrees a tick.
struct BacktankCogs;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for BacktankCogs {}

#[crate::platform::sunrise_part]
impl crate::platform::BlockEntityPart for BacktankCogs {
    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl BacktankCogs {
    pub(crate) fn submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::glue::Submit<'_>,
    ) {
        let Some((block, info)) = super::client_state(host, event.state) else {
            return;
        };
        let name = match block {
            Block::CopperBacktank => "part_copper_backtank_cogs",
            Block::NetheriteBacktank => "part_netherite_backtank_cogs",
            _ => return,
        };
        let (Some(part), Some(facing)) = (states::partial(name), info.facing) else {
            return;
        };
        use create_engine::kinetics::Dir;
        // Quarter turns clockwise (seen from above) from north to the facing: (x, z) about the
        // centre becomes (-z, x) each.
        let turns = match facing {
            Dir::East => 1,
            Dir::South => 2,
            Dir::West => 3,
            _ => 0,
        };
        let turn = |v: [f32; 2]| (0..turns).fold(v, |[x, z], _| [-z, x]);
        let [ax, az] = turn([1.0, 0.0]);
        let [px, pz] = turn([0.0, 11.0 / 16.0 - 0.5]);
        let speed = super::kinetics::speeds_of(event.entity.nbt())[0];
        let draw = &mut *event.draw;
        draw.spin(
            [ax, 0.0, az],
            [px + 0.5, 6.5 / 16.0, pz + 0.5],
            speed / 4.0,
            0.0,
        );
        crate::glue::states::draw_block(
            &mut *draw,
            part,
            &[("facing", super::kinetics::dir_name(facing))],
        );
        draw.still();
    }
}

/// `BacktankUtil.isBarVisible` / `getBarWidth` for an air-using tool held by the local player:
/// the worn backtanks' air as a bar while there is any. None for a tool that uses none.
pub(crate) fn backtank_bar(
    host: &dyn crate::platform::ClientHost,
    uses_per_tank: i32,
) -> Option<(i32, u32)> {
    if uses_per_tank == 0 {
        return None;
    }
    let player = host.local_player()?;
    let living = host.living(player.entity())?;
    eq::bar_width(&worn_tanks(host, living, &config::told())).map(|width| (width, BAR_COLOR))
}

/// `ExtendoGripItemRenderer` for one pose its node names: the grip, its scissor arms folded to
/// their angle, the deployer hand at their end and the cog, each baked with its transform.
struct GripModel(Vec<(crate::platform::SpecialModelGeometry, [f32; 12])>);

/// A 4×4 pose, row-major, multiplied on the right as `PoseStack` does.
#[derive(Clone, Copy)]
struct Pose([[f32; 4]; 4]);

impl Pose {
    const IDENTITY: Pose = Pose([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    fn mul(self, o: Pose) -> Pose {
        let mut r = [[0.0; 4]; 4];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..4).map(|k| self.0[i][k] * o.0[k][j]).sum();
            }
        }
        Pose(r)
    }
    fn translate(self, v: [f32; 3]) -> Pose {
        let mut t = Pose::IDENTITY;
        t.0[0][3] = v[0];
        t.0[1][3] = v[1];
        t.0[2][3] = v[2];
        self.mul(t)
    }
    fn scale(self, v: [f32; 3]) -> Pose {
        let mut t = Pose::IDENTITY;
        t.0[0][0] = v[0];
        t.0[1][1] = v[1];
        t.0[2][2] = v[2];
        self.mul(t)
    }
    /// `Axis.XP/YP/ZP.rotationDegrees`.
    fn rotate(self, axis: usize, degrees: f32) -> Pose {
        let (s, c) = degrees.to_radians().sin_cos();
        let mut t = Pose::IDENTITY;
        let (a, b) = match axis {
            0 => (1, 2),
            1 => (2, 0),
            _ => (0, 1),
        };
        t.0[a][a] = c;
        t.0[a][b] = -s;
        t.0[b][a] = s;
        t.0[b][b] = c;
        self.mul(t)
    }
    /// The part's 3×4 transform from the item's corner: Create's pose is about the item's
    /// middle, and draws each model from its own middle (`PartialItemModelRenderer`).
    fn part(self, model: &str) -> (String, [f32; 12]) {
        let m = Pose::IDENTITY
            .translate([0.5; 3])
            .mul(self)
            .translate([-0.5; 3]);
        let t = m.0;
        (
            model.to_owned(),
            [
                t[0][0], t[0][1], t[0][2], t[0][3], t[1][0], t[1][1], t[1][2], t[1][3], t[2][0],
                t[2][1], t[2][2], t[2][3],
            ],
        )
    }
}

/// The item model node type that picks the grip's pose (`create-data prepare` writes its
/// models: `rest_<cog>` and `hand_<swing>_<cog>_<hand>`).
pub(crate) const GRIP_POSE: &str = "create:extendo_grip_pose";
/// The cog's angles within its 45° repeat, and the swing's steps, as `create-data` makes them.
const GRIP_COG_STEPS: i64 = 10;
const GRIP_SWING_STEPS: f32 = 8.0;

#[derive(Clone, Copy, Default)]
struct GripRender {
    swing: eq::GripSwing,
    hold: bool,
    /// The main hand's swing this frame (zero if the main hand was not drawn).
    main_swing: f32,
    /// The interpolated extension and pose for the grip being resolved next.
    pose: (f32, bool),
}

thread_local! {
    static GRIP_RENDER: std::cell::Cell<GripRender> = std::cell::Cell::new(GripRender::default());
}

/// Some frames show only the off hand. Don't reuse an earlier frame's main-hand swing.
pub(crate) fn grip_frame() {
    let mut grip = GRIP_RENDER.get();
    grip.main_swing = 0.0;
    grip.pose = (0.0, false);
    GRIP_RENDER.set(grip);
}

/// `onRenderPlayerHand`: a displayed grip follows the main-hand swing. When both hands
/// draw, their hooks run in main/off order, each before that hand's item model is resolved.
pub(crate) fn grip_hand(render: &crate::platform::HandRender<'_>) {
    let shows_grip = GRIP_ITEM
        .get()
        .is_some_and(|&item| render.stack.is_some_and(|stack| stack.item() == item));
    let mut grip = GRIP_RENDER.get();
    grip.for_hand(render.hand, render.swing, render.partial, shows_grip);
    GRIP_RENDER.set(grip);
}

impl GripRender {
    fn for_hand(&mut self, hand: Hand, swing: f32, partial: f32, shows_grip: bool) {
        let main = hand == Hand::Main;
        if main {
            self.main_swing = swing;
        }
        self.pose = (0.0, false);
        if shows_grip {
            self.swing.observe(self.main_swing);
            // `hold` uses tick-held stacks, not the old stack still shown as the hand lowers.
            self.pose = (self.swing.at(partial), !main && self.hold);
        }
    }
}

/// The grip's item model node: its posed children, picked per stack by [`grip_pose`].
pub(crate) fn register_grip_pose(event: &mut crate::platform::RegisterItemModelsEvent<'_>) {
    let id = crate::platform::Identifier::parse(GRIP_POSE).expect("valid identifier");
    event.register(id, |_config, children| {
        children.add_named_models()?;
        Ok(grip_pose)
    });
}

/// The grip's node: in a first-person hand, the swing's pose and the cog turned on by it;
/// elsewhere at rest (`animation` 0.25); the cog at `renderTime * -2`.
fn grip_pose(
    _host: &dyn crate::platform::ClientHost,
    input: &crate::platform::ItemModelUpdateInput<'_>,
    layers: &mut Vec<crate::platform::ItemModelLayer>,
) {
    let time = input.context.level.as_ref().map_or(0, |l| l.game_time);
    let hand = matches!(
        input.context.display,
        crate::platform::ItemDisplayContext::FirstPersonLeftHand
            | crate::platform::ItemDisplayContext::FirstPersonRightHand
    );
    let (swing, hold) = GRIP_RENDER.get().pose;
    let step = (swing * (GRIP_SWING_STEPS - 1.0)).round() as i64;
    let shown = step as f32 / (GRIP_SWING_STEPS - 1.0);
    let mut angle = time as f32 * -2.0;
    if hand {
        angle += 360.0 * shown.powi(3);
    }
    let cog = ((angle.rem_euclid(45.0) / 45.0 * GRIP_COG_STEPS as f32) as i64) % GRIP_COG_STEPS;
    layers.push(crate::platform::ItemModelLayer::new(if hand {
        let pose = if hold { "holding" } else { "punching" };
        format!("hand_{step}_{cog}_{pose}")
    } else {
        format!("rest_{cog}")
    }));
}

impl GripModel {
    /// `ExtendoGripItemRenderer.render` for the pose its node names: `animation` (before it is
    /// cubed), the cog's turn `cog` and the hand.
    fn bake(
        config: crate::platform::serde_json::Value,
        bake: &dyn crate::platform::SpecialModelBakeContext,
    ) -> Result<GripModel, String> {
        const ROT: [f32; 3] = [0.0, 0.5, 0.5];
        const BACK: [f32; 3] = [0.0, -0.5, -0.5];
        let item = |m: &str| format!("create:item/extendo_grip/{m}");
        let number = |key: &str| config[key].as_f64().map(|v| v as f32);
        let animation: f32 = number("animation").unwrap_or(0.25).powi(3);
        let cog = number("cog").unwrap_or(0.0);
        let hand = config["hand"].as_str().unwrap_or("pointing");
        let extension = 24.0 + (156.0 - 24.0) * animation;
        let half = extension / 2.0;
        let opposite = 180.0 - extension;
        let mut parts = vec![Pose::IDENTITY.part(&item("item"))];
        let base = Pose::IDENTITY
            .translate([0.0, 1.0 / 16.0, -7.0 / 16.0])
            .scale([1.0, 1.0, 1.0 + animation]);
        // One scissor arm.
        let mut ms = base.rotate(0, -half).translate(ROT);
        parts.push(ms.part(&item("thin_short")));
        ms = ms.translate(BACK).translate([0.0, 5.5 / 16.0, 0.0]);
        ms = ms.rotate(0, -opposite).translate(ROT);
        parts.push(ms.part(&item("wide_long")));
        ms = ms.translate(BACK).translate([0.0, 11.0 / 16.0, 0.0]);
        ms = ms.rotate(0, opposite).translate(ROT);
        ms = ms.translate([0.0, 0.5 / 16.0, 0.0]);
        parts.push(ms.part(&item("thin_short")));
        // The other, and the hand at its end.
        let mut ms = base.rotate(0, -180.0 + half).translate(ROT);
        parts.push(ms.part(&item("wide_short")));
        ms = ms.translate(BACK).translate([0.0, 5.5 / 16.0, 0.0]);
        ms = ms.rotate(0, opposite).translate(ROT);
        parts.push(ms.part(&item("thin_long")));
        ms = ms.translate(BACK).translate([0.0, 11.0 / 16.0, 0.0]);
        ms = ms.rotate(0, -opposite).translate(ROT);
        ms = ms.translate([0.0, 0.5 / 16.0, 0.0]);
        parts.push(ms.part(&item("wide_short")));
        ms = ms.translate(BACK).translate([0.0, 5.5 / 16.0, 0.0]);
        ms = ms.rotate(0, 180.0 - half).rotate(1, 180.0);
        ms = ms.translate([0.0, 0.0, -4.0 / 16.0]);
        ms = ms.scale([1.0, 1.0, 1.0 / (1.0 + animation)]);
        parts.push(ms.part(&format!("create:block/deployer/hand_{hand}")));
        // The cog, turned about its middle (`COG_ROTATION_OFFSET`).
        let cog_pose = Pose::IDENTITY
            .translate([0.0, 1.0 / 16.0, 0.0])
            .rotate(2, cog)
            .translate([0.0, -1.0 / 16.0, 0.0]);
        parts.push(cog_pose.part(&item("cog")));
        let parts = parts
            .into_iter()
            .map(|(model, pose)| Ok((bake.bake_model(&model)?, pose)))
            .collect::<Result<_, String>>()?;
        Ok(GripModel(parts))
    }
}

impl crate::platform::SpecialModelRenderer for GripModel {
    type Argument = ();

    fn extract_argument(
        &self,
        _host: &dyn crate::platform::ClientHost,
        _stack: &crate::platform::SpecialModelStack<'_>,
        _context: &crate::platform::SpecialModelContext,
    ) {
    }

    fn submit(
        &self,
        _: &(),
        _context: &crate::platform::SpecialModelContext,
        collector: &mut crate::platform::SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        for (geometry, pose) in &self.0 {
            collector.with_pose(*pose, |c| {
                c.submit_model(
                    geometry,
                    crate::platform::SpecialModelTints::Untinted,
                    crate::platform::SpecialModelSubmitOptions::default(),
                )
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod grip_pick_tests {
    use super::*;

    #[test]
    fn ordinary_entity_range_excludes_only_the_grip_and_keeps_other_modifiers() {
        let modifier = |id, amount, operation| {
            AttributeModifier::new(Identifier::parse(id).unwrap(), amount, operation)
        };
        let other = [
            modifier("test:flat", 1.0, AttributeOperation::AddValue),
            modifier(
                "test:base_scale",
                0.25,
                AttributeOperation::AddMultipliedBase,
            ),
            modifier(
                "test:total_scale",
                0.5,
                AttributeOperation::AddMultipliedTotal,
            ),
        ];
        assert_eq!(entity_range_without_grip(3.0, &other), None);
        let mut all = other.to_vec();
        all.push(AttributeModifier::new(
            ENTITY_REACH.clone(),
            4.0,
            AttributeOperation::AddValue,
        ));
        // (3 + 1) * (1 + 0.25) * (1 + 0.5).
        assert_eq!(entity_range_without_grip(3.0, &all), Some(7.5));
        assert_eq!(entity_range_without_grip(-10.0, &all), Some(0.0));
        assert_eq!(entity_range_without_grip(60.0, &all), Some(64.0));
    }
}

#[cfg(test)]
mod grip_render_tests {
    use super::*;

    #[test]
    fn off_hand_grip_uses_only_the_main_hands_swing_in_this_frame() {
        grip_frame();
        let mut grip = GRIP_RENDER.get();
        grip.for_hand(Hand::Main, 0.25, 0.5, false);
        assert_eq!(grip.pose, (0.0, false));
        grip.for_hand(Hand::Off, 0.0, 0.5, true);
        assert_eq!(grip.pose, (0.475, false));

        // An off-hand-only render must not trigger extension from a hidden main hand.
        GRIP_RENDER.set(GripRender {
            main_swing: 0.25,
            ..GripRender::default()
        });
        grip_frame();
        let mut grip = GRIP_RENDER.get();
        grip.for_hand(Hand::Off, 0.25, 0.5, true);
        assert_eq!(grip.pose, (0.0, false));
    }
}

#[cfg(test)]
mod backtank_tests {
    use super::{Compound, Tag, backtank, resists_fire};

    #[test]
    fn carried_saved_and_legacy_backtanks_share_their_bounds() {
        let b = backtank(i32::MIN, i32::MIN, i32::MIN);
        assert_eq!((b.air, b.timer, b.capacity), (0, 0, 0));
        let b = backtank(i32::MAX, i32::MAX, i32::MAX);
        assert_eq!((b.air, b.timer, b.capacity), (i32::MAX, 20, i32::MAX));
        let b = backtank(300, 7, 1000);
        assert_eq!((b.air, b.timer, b.capacity), (300, 7, 1000));
    }

    #[test]
    fn fire_resistance_requires_is_fire_damage_tag() {
        let of = |types: &str| {
            Tag::Compound(Compound::from([(
                "types".into(),
                Tag::String(types.into()),
            )]))
        };
        assert!(!resists_fire(None));
        assert!(resists_fire(Some(&of("#minecraft:is_fire"))));
        assert!(!resists_fire(Some(&of("#minecraft:is_explosion"))));
        assert!(!resists_fire(Some(&of("#minecraft:is_fall"))));
        assert!(!resists_fire(Some(&Tag::Compound(Compound::new()))));
        assert!(!resists_fire(Some(&Tag::Int(1))));
    }
}

#[cfg(test)]
mod backtank_click_tests {
    use super::*;
    use crate::glue::deployer_clicks::{PLAYER, POS, middle, place, run};
    use crate::platform::prelude::LivingHost as _;
    use create_engine::kinetics::Dir;

    /// `BacktankBlock.useItemOn` gives the backtank and takes the block: both, or neither.
    #[test]
    fn a_backtank_the_world_keeps_is_not_worn() {
        const TANK: &str = "create:copper_backtank[facing=north,waterlogged=false]";
        run(
            "glue::equipment::backtank_click_tests::a_backtank_the_world_keeps_is_not_worn",
            &[(TANK, 0)],
            &[],
            |s| {
                place(s, POS, TANK);
                for refused in [true, false] {
                    s.refuse.clear();
                    if refused {
                        s.refuse.insert(POS);
                    }
                    s.act(PLAYER, None);
                    s.click(PLAYER, None, middle(Dir::North), &[]);
                    let player = crate::glue::player_of(s, PLAYER).unwrap().entity();
                    let living = s.living(player).unwrap();
                    let worn = living.equipment(&*s, EquipmentSlot::Chest);
                    assert_eq!(worn.is_some(), !refused);
                    assert_eq!(s.blocks[&POS] == s.state(TANK), refused);
                }
            },
        );
    }
}
