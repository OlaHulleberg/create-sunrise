//! The potato cannon (`PotatoCannonItem`, `PotatoProjectileEntity`; the rules are
//! `create_engine::potato`'s): a use fires the first ammunition found (the off hand, the main
//! hand, then the inventory, as `Player.getProjectile` looks) from the barrel beside the eyes,
//! split shots fanned round the aim, with the type's reload as the item's cooldown, the
//! cannon's durability or a backtank's air paid, and `FWOOMP`. A saved `create:potato_projectile`
//! owns its ammunition and flight state. Its tick sweeps for blocks and entities before moving,
//! with Create's gravity, drag and hit margin. Hits apply damage, sticking, ammo actions,
//! recovery or leftovers, and sound and crumbs. A shot is drawn as its type's render mode turns it:
//! facing the camera's eye (`Billboard`, `Tumble`), or along the heading its flight tick gives its
//! rotation (`TowardMotion`). Damage pops a shot unless it is fire, so shots hit each other.
//! See `API_GAPS.md` for the missing non-teleport move and shared projectile impact path.

use super::super::equipment;
use super::super::subsystem::Subsystem;
use super::{creative, custom, held};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedInventory as _;
use crate::platform::client::hud_layout::PoseOp;
use crate::platform::{
    ActiveEffect, AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey,
    AttachmentSyncCodec, BlockEntityDrawContext, BlockFace, ClientHost, ClipHit, ClipOutcome,
    CodecContext, CollisionContext, Compound, DamageTypeKey, EntityPart, EntityRef,
    EntityRenderState, EntityRenderer, EntitySpawn, EquipmentSlot, GeneralEntityCategory,
    GeneralEntityHurtEvent, GeneralEntityTickEvent, GeneralSavePolicy, Hand, Holder, Host,
    HostSide, HostTransaction, Identifier, InteractionResult, ItemDisplayContext, ItemKey,
    ItemPart, ItemPlace, ItemStack, LevelRef, ParticleKey, ParticleOptions, PlayerRef, Registrar,
    RegistrationContext, ServerHost, SoundSource, SpawnBody, Tag, TagKey, Text, TooltipEvent,
    UseItemEvent,
};
use create_engine::potato::{self, Type};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

const CANNON: &str = "create:potato_cannon";
const SHOT: &str = "create:potato_projectile";

/// Load-resolved ammo keys for decoding the saved stack in the renderer, which has no Host.
static AMMO_KEYS: OnceLock<HashMap<&'static str, ItemKey>> = OnceLock::new();
static PICKABLE_TYPES: OnceLock<HashSet<crate::platform::EntityTypeKey>> = OnceLock::new();
static SHOT_TYPE: OnceLock<crate::platform::EntityTypeKey> = OnceLock::new();
static IS_FIRE: OnceLock<TagKey<DamageTypeKey>> = OnceLock::new();

struct Ammo {
    saved: Compound,
    stack: ItemStack,
    kind: &'static Type,
}

/// A stuck potato's shared state.
type StuckCell = Arc<Mutex<Option<Stuck>>>;

/// The keys the registrar issued for this load's attachments (a reinstall issues new ones).
static AMMO: RwLock<Option<AttachmentKey<Option<Arc<Ammo>>>>> = RwLock::new(None);
static STUCK: RwLock<Option<AttachmentKey<StuckCell>>> = RwLock::new(None);
static FLIGHT: RwLock<Option<AttachmentKey<Flight>>> = RwLock::new(None);

/// The issued key in `slot`, once registration has run.
fn issued<T>(slot: &RwLock<Option<AttachmentKey<T>>>) -> Option<AttachmentKey<T>> {
    slot.read().unwrap_or_else(|err| err.into_inner()).clone()
}

/// Declares one attachment and keeps the key the registrar issues for it.
macro_rules! declare {
    ($r:expr, $slot:expr, $descriptor:expr) => {
        match $r.register_attachment_type($descriptor) {
            Ok(key) => *$slot.write().unwrap_or_else(|err| err.into_inner()) = Some(key),
            Err(e) => crate::create_log!("[create] declaring potato projectile data: {e:?}"),
        }
    };
}

fn no_ammo() -> Option<Arc<Ammo>> {
    None
}

fn encode_ammo(
    ammo: &Option<Arc<Ammo>>,
    _: &CodecContext,
) -> Result<Option<Compound>, AttachmentError> {
    Ok(ammo.as_ref().map(|ammo| ammo.saved.clone()))
}

fn decode_ammo(saved: &Compound, _: &CodecContext) -> Result<Option<Arc<Ammo>>, AttachmentError> {
    let Some(Tag::String(id)) = saved.get(&"id".into()) else {
        return Err(AttachmentError::Decode);
    };
    if !matches!(
        saved.get(&"count".into()),
        None | Some(Tag::Byte(1) | Tag::Short(1) | Tag::Int(1) | Tag::Long(1))
    ) {
        return Err(AttachmentError::Decode);
    }
    let id = id.to_string_lossy();
    let item = AMMO_KEYS
        .get()
        .and_then(|keys| keys.get(id.as_str()))
        .ok_or(AttachmentError::Decode)?;
    let kind = potato::type_for(id.as_ref()).ok_or(AttachmentError::Decode)?;
    let mut stack = ItemStack::of(*item);
    match saved.get(&"components".into()) {
        Some(Tag::Compound(patch)) => stack
            .set_components(patch.clone())
            .map_err(|_| AttachmentError::Decode)?,
        None => {}
        _ => return Err(AttachmentError::Decode),
    }
    Ok(Some(Arc::new(Ammo {
        saved: saved.clone(),
        stack,
        kind,
    })))
}

/// Saved, and sent to the clients, which draw the ammunition.
const AMMO_CODEC: AttachmentCodec<Option<Arc<Ammo>>> = AttachmentCodec {
    encode: encode_ammo,
    decode: decode_ammo,
};

const AMMO_SYNC_CODEC: AttachmentSyncCodec<Option<Arc<Ammo>>> = AttachmentSyncCodec {
    encode: |ammo, ctx, _initial| encode_ammo(ammo, ctx),
    decode: decode_ammo,
};

#[derive(Clone, Copy, Default)]
struct Flight {
    // Zero means ineligible or spent. Save the change before spawning any recovery drop.
    recovery: f32,
    left_owner: bool,
}

#[derive(Clone, Copy)]
struct Stuck {
    target: EntityRef,
    offset: [f64; 3],
    fall: f64,
}

// The target and follow offsets are transient in Create as well (the attachment has no codec).
// Read and update them in place rather than re-encoding the saved flight every tick.
fn no_stuck() -> Arc<Mutex<Option<Stuck>>> {
    Arc::default()
}

/// Saved with the shot, not sent.
const FLIGHT_CODEC: AttachmentCodec<Flight> = AttachmentCodec {
    encode: |flight, _| {
        Ok(Some(Compound::from([
            ("Recovery".into(), Tag::Float(flight.recovery.to_bits())),
            ("LeftOwner".into(), Tag::Byte(i8::from(flight.left_owner))),
        ])))
    },
    decode: |saved, _| {
        let (Some(Tag::Float(recovery)), Some(Tag::Byte(left_owner))) = (
            saved.get(&"Recovery".into()),
            saved.get(&"LeftOwner".into()),
        ) else {
            return Err(AttachmentError::Decode);
        };
        let recovery = f32::from_bits(*recovery);
        if !(0.0..=1.0).contains(&recovery) || !matches!(left_owner, 0 | 1) {
            return Err(AttachmentError::Decode);
        }
        Ok(Flight {
            recovery,
            left_owner: *left_owner == 1,
        })
    },
};

static ITEM_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
/// `AllDataComponents.SHAPER_SWAP`: the main hand's cannon lets the off hand's fire next.
const SWAP: &str = "create:shaper_swap";

thread_local! {
    /// The players whose main arm is the left (`Player.getMainArm`, from their client's
    /// information).
    static LEFT_HANDED: RefCell<std::collections::HashSet<u128>> =
        RefCell::new(std::collections::HashSet::new());
}

/// `Inventory.EQUIPMENT_SLOT_MAPPING`: this is the physical offhand slot in the
/// player's inventory view, not `ItemPlace`'s slot number.
const OFFHAND_SLOT: u32 = 40;

fn marked_for_swap(stack: &ItemStack) -> bool {
    matches!(custom(stack).get(&SWAP.into()), Some(Tag::Byte(b)) if *b != 0)
}

/// The air particle (`AirParticle` with `AirParticleData(1, 1/4)`): from where it spawns to its
/// velocity's end, twirling, 4 ticks a block (at most 60), a quarter visible.
const AIR: &str = "create:air";
static AIR_TYPE: std::sync::OnceLock<crate::platform::ParticleType<()>> =
    std::sync::OnceLock::new();

struct Air;

impl crate::platform::ParticleProvider for Air {
    fn create_particle(
        &self,
        spawn: &mut crate::platform::ParticleSpawn<'_, ()>,
        particle: &mut dyn crate::platform::ParticleTickView,
    ) -> Option<Box<dyn crate::platform::CustomParticle>> {
        let velocity = spawn.velocity;
        let len = velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
        if len == 0.0 {
            return None;
        }
        let mut rgba = particle.rgba();
        rgba[3] = 0.25;
        particle.set_rgba(rgba);
        let size = particle.size() * 0.75;
        particle.set_size(size);
        particle.set_lifetime(((len / 0.25) as i32).min(60) as _);
        Some(Box::new(Twirl {
            velocity,
            origin: particle.previous_position(),
        }))
    }
}

/// One air particle: it goes from `origin` along `velocity`, twirling.
struct Twirl {
    velocity: [f64; 3],
    origin: [f64; 3],
}

impl crate::platform::CustomParticle for Twirl {
    fn tick(
        &mut self,
        particle: &mut dyn crate::platform::ParticleTickView,
        _level: &dyn crate::platform::ParticleLevelView,
    ) {
        if !particle.advance_age() {
            return;
        }
        let velocity = self.velocity;
        let h = |salt: u64| {
            let mut x = salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            for v in velocity {
                x = (x ^ v.to_bits()).wrapping_mul(0x0100_0000_01B3);
            }
            ((x >> 11) % 10_000) as f64 / 10_000.0
        };
        let life = (particle.lifetime() as f64).max(1.0);
        let progress = particle.age() as f64 / life;
        let radius = h(1) / 6.0;
        let angle = ((progress * 2.0 * 360.0 + h(2) * 360.0) % 360.0).to_radians();
        let (sin, cos) = angle.sin_cos();
        // `VecHelper.rotate((0, r, 0), angle, X or Z)`.
        let twirl = if h(3) < 0.5 {
            [0.0, radius * cos, radius * sin]
        } else {
            [-radius * sin, radius * cos, 0.0]
        };
        let _ = particle.set_position(std::array::from_fn(|i| {
            self.origin[i] + velocity[i] * progress + twirl[i]
        }));
        // `setSpriteFromAge` over its 8 sprites.
        particle.set_sprite_from_age();
    }
}

pub struct PotatoCannon;

impl Subsystem for PotatoCannon {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let _ = ITEM_PARTICLE.set(r.particle_key("minecraft:item"));
        let air = crate::glue::particle_type(r, AIR);
        let _ = AIR_TYPE.set(air);
        let key = r.item_key(CANNON);
        r.item_part(key, CannonPart);
        let _ = AMMO_KEYS.set(
            potato::TYPES
                .iter()
                .flat_map(|t| t.items.iter().copied())
                .map(|id| (id, r.item_key(id)))
                .collect(),
        );
        match r.declare_general_entity(
            "potato_projectile",
            GeneralEntityCategory::Misc,
            f64::from(potato::SIZE),
            f64::from(potato::SIZE),
            None,
            GeneralSavePolicy::Save,
            false,
            true,
            false,
            None,
            4,
            1,
            1,
            &[],
        ) {
            Ok(key) => {
                let _ = SHOT_TYPE.set(key);
            }
            Err(e) => crate::create_log!("[create] potato projectile type was refused: {e:?}"),
        }
        let _ = IS_FIRE.set(r.tag_key("minecraft:is_fire").typed());
        // Nonliving, non-minecart targets of the sweep. Resolve names at registration,
        // not for every nearby entity on every flying tick.
        let _ = PICKABLE_TYPES.set(
            [
                "acacia", "birch", "cherry", "dark_oak", "jungle", "mangrove", "oak", "pale_oak",
                "spruce",
            ]
            .into_iter()
            .flat_map(|wood| {
                [
                    format!("minecraft:{wood}_boat"),
                    format!("minecraft:{wood}_chest_boat"),
                ]
            })
            .chain(
                [
                    "bamboo_raft",
                    "bamboo_chest_raft",
                    "end_crystal",
                    "item_frame",
                    "glow_item_frame",
                    "painting",
                ]
                .map(|id| format!("minecraft:{id}")),
            )
            .map(|id| r.entity_type_key(&id))
            .chain(SHOT_TYPE.get().copied())
            .collect(),
        );
        declare!(
            r,
            AMMO,
            AttachmentDescriptor::new("create:potato_ammo", no_ammo)
                .serialize(AMMO_CODEC)
                .sync(AMMO_SYNC_CODEC)
        );
        declare!(
            r,
            FLIGHT,
            AttachmentDescriptor::new("create:potato_flight", Flight::default)
                .serialize(FLIGHT_CODEC)
        );
        declare!(
            r,
            STUCK,
            AttachmentDescriptor::new("create:potato_stuck", no_stuck)
        );
        r.entity_part(SHOT, Projectile);
    }

    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        renderers.register(SHOT.to_owned(), Arc::new(Projectile));
    }

    /// Each player's main arm, for the barrel's side.
    fn client_info(&self, player: u128, info: &crate::platform::ClientInfo) {
        let left = matches!(info.main_hand, crate::platform::MainHand::Left);
        LEFT_HANDED.with_borrow_mut(|l| {
            if left {
                l.insert(player);
            } else {
                l.remove(&player);
            }
        });
    }

    fn particle_providers(&self, providers: &mut dyn crate::platform::ParticleProviders) {
        if let Some(&ty) = AIR_TYPE.get() {
            providers.register_sprite_set(ty, |_sprites| Air);
        }
    }
}

struct Projectile;

#[crate::platform::sunrise_part]
impl EntityPart for Projectile {
    fn general_entity_tick(&self, event: &mut GeneralEntityTickEvent<'_>) {
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        let host = event.subject.host();

        if let Some(level) = e.level(host) {
            fly(host, level, e);
        }
    }

    /// `PotatoProjectileEntity.hurt`: fire is refused; anything else kills the shot with `POTATO_HIT`.
    /// Its `pop` crumbs are `level().addParticle`, which shows nothing on a server level.
    fn general_entity_hurt(&self, event: &mut GeneralEntityHurtEvent<'_>) {
        let host = event.subject.host();
        let fire = IS_FIRE.get().is_some_and(|tag| {
            host.tags()
                .damage_type_in_tag(event.source.damage_type, *tag)
                == Some(true)
        });
        if !potato::shot_hurt_by(fire) {
            return;
        }
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        let host = event.subject.host();
        if let (Some(level), Some(at)) = (e.level(host), e.position(host)) {
            hit_sound(host, level, at);
        }
        e.remove(host, crate::platform::RemovalReason::Killed);
        event.accepted = true;
    }
}

impl EntityRenderer for Projectile {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(key) = issued(&AMMO) else {
            return Ok(());
        };
        let Some(ammo) = entity
            .attachments
            .as_ref()
            .and_then(|a| a.get(&key).ok().flatten())
            .and_then(Option::as_ref)
        else {
            return Ok(());
        };
        // `AllPotatoProjectileRenderModes`: the pose starts at the shot's centre, as
        // `PotatoProjectileRenderer.render` places it.
        draw.translate([0.0, entity.size[1] / 2.0 - 1.0 / 8.0, 0.0]);
        // `entityRandom`: the shot's own constant (the network id stands for the identity hash).
        let random = |max: i32| (entity.id as i32).wrapping_mul(31) % max;
        let facing_camera = |draw: &mut dyn BlockEntityDrawContext| {
            // `Billboard`: from the camera entity's eye to the shot's box centre, both at the
            // frame's interpolated placement.
            let Some(eye) = draw.view().camera_entity_eye else {
                return;
            };
            let centre = [
                entity.position[0],
                entity.position[1] + f64::from(entity.size[1]) / 2.0,
                entity.position[2],
            ];
            let diff = std::array::from_fn::<_, 3, _>(|i| (centre[i] - eye[i]) as f32);
            let flat = diff[0].hypot(diff[2]);
            draw.rotate_about(
                [0.0, 1.0, 0.0],
                diff[0].atan2(diff[2]).to_degrees() + 180.0,
                [0.0; 3],
            );
            draw.rotate_about([1.0, 0.0, 0.0], diff[1].atan2(flat).to_degrees(), [0.0; 3]);
        };
        match ammo.kind.render {
            potato::Render::Billboard => facing_camera(draw),
            potato::Render::Tumble => {
                facing_camera(draw);
                draw.rotate_about(
                    [0.0, 0.0, 1.0],
                    entity.age * 2.0 * random(16) as f32,
                    [0.0; 3],
                );
                draw.rotate_about([1.0, 0.0, 0.0], entity.age * random(32) as f32, [0.0; 3]);
            }
            potato::Render::TowardMotion {
                sprite_angle_offset,
                spin,
            } => {
                // The flight tick turns the shot to its motion (yaw `-atan2(x, z)`, pitch
                // `-atan2(y, horizontal)`), so the heading `getDeltaMovement` gives is read back
                // from the entity's own rotation: Y by `atan2(x, z)`, X by `270 + atan2(y, -h)`.
                draw.rotate_about([0.0, 1.0, 0.0], -entity.yaw, [0.0; 3]);
                draw.rotate_about([1.0, 0.0, 0.0], 90.0 + entity.pitch, [0.0; 3]);
                draw.rotate_about(
                    [0.0, 1.0, 0.0],
                    entity.age * 20.0 * spin + random(360) as f32,
                    [0.0; 3],
                );
                draw.rotate_about([0.0, 0.0, 1.0], -(sprite_angle_offset as f32), [0.0; 3]);
            }
        }
        draw.item(&ammo.stack, ItemDisplayContext::Ground, None, 0);
        Ok(())
    }
}

struct CannonPart;

#[crate::platform::sunrise_part]
impl ItemPart for CannonPart {
    /// `PotatoCannonItem.use`: passes without ammunition.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => fire(host, event).then_some(InteractionResult::Success),
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                if event.hand == Hand::Main
                    && marked_for_swap(event.stack)
                    && held(host, player, Hand::Off).is_some_and(|s| s.item() == event.stack.item())
                {
                    return None;
                }
                ammo(host, player)?;
                super::gadgets::used(&*host, event.stack, event.hand);
                Some(InteractionResult::Consume)
            }
        }
    }

    /// `isBarVisible` / `getBarWidth` (`BacktankUtil`): the worn backtanks' air while there is
    /// any, else the cannon's wear.
    fn item_bar(&self, host: &dyn ClientHost, event: &mut crate::platform::ItemBarEvent<'_>) {
        if let Some(bar) =
            super::super::equipment::backtank_bar(host, config::told().max_potato_cannon_shots)
        {
            *event.bar = Some(bar);
        }
    }

    /// `PotatoCannonItemRenderer.DECORATOR`: the ammunition it would fire, small in the icon's
    /// lower left.
    fn item_decorations(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ItemDecorationsEvent<'_>,
    ) {
        let Some((_, round, _)) = host.local_player().and_then(|p| ammo(host, p)) else {
            return;
        };
        let at = [
            PoseOp::Translate(event.x, event.y + 8.0),
            PoseOp::Scale(0.5, 0.5),
        ];
        let _ = event
            .draw
            .scope(&at, None, &mut |draw| draw.item(&round, [0.0; 2], 0));
    }

    fn should_cause_reequip_animation(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::ShouldCauseReequipAnimationEvent<'_>,
    ) {
        event.reequip =
            event.slot_changed || event.old.is_none_or(|old| old.item() != event.stack.item());
    }

    /// `PotatoCannonItem.appendHoverText`: the ammunition found and what it does.
    fn tooltip(&self, host: &dyn ClientHost, event: &mut TooltipEvent<'_, '_>) {
        let Some(player) = host.local_player() else {
            return;
        };
        let Some((_, stack, t)) = ammo(host, player) else {
            return;
        };
        const DARK_GREEN: u32 = 0xFF00_AA00;
        const GRAY: u32 = 0xFFAA_AAAA;
        let line = |key: &str, value: String| {
            let text = host
                .translate(&format!("create.potato_cannon.ammo.{key}"))
                .unwrap_or_default()
                .replace("%1$s", &value);
            (Text::literal(format!(" {text}")), DARK_GREEN)
        };
        let _ = event.lines.push((Text::literal(""), u32::MAX));
        let name = host.hover_name(&stack).unwrap_or_default();
        let _ = event.lines.push((name.append(Text::literal(":")), GRAY));
        let _ = event
            .lines
            .push(line("attack_damage", t.damage.to_string()));
        let _ = event
            .lines
            .push(line("reload_ticks", t.reload_ticks.to_string()));
        let _ = event.lines.push(line("knockback", t.knockback.to_string()));
    }
}

/// Where the ammunition is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Hand(Hand),
    Slot(u32),
}

/// `Player.getProjectile` for the cannon: the off hand, the main hand, then the inventory's
/// slots in order; the first stack Create has a projectile type for.
fn ammo(host: &dyn Host, player: PlayerRef) -> Option<(Source, ItemStack, &'static Type)> {
    let kind = |s: &ItemStack| potato::type_for(&s.item().name(host));
    for hand in [Hand::Off, Hand::Main] {
        if let Some(stack) = held(host, player, hand)
            && let Some(t) = kind(&stack)
        {
            return Some((Source::Hand(hand), stack, t));
        }
    }
    let mut slots = player.inventory_slots(host)?;
    slots.sort_by_key(|(slot, _)| *slot);
    slots
        .into_iter()
        .filter(|(slot, _)| *slot < 36)
        .find_map(|(slot, stack)| kind(&stack).map(|t| (Source::Slot(slot), stack, t)))
}

/// `Entity.isAlive`: a living entity's, or any other's presence in its level.
pub(crate) fn alive(host: &dyn Host, e: EntityRef) -> bool {
    match host.living(e) {
        Some(l) => l.alive(host) == Some(true),
        None => e.added_to_level(host),
    }
}

/// One of `stack`.
fn one(stack: &ItemStack) -> ItemStack {
    let mut s = stack.clone();
    let _ = s.set_count(1);
    s
}

/// `Create.RANDOM.nextFloat()`, from the level's random.
fn random(host: &mut dyn ServerHost, level: LevelRef) -> f32 {
    level.with_random(host, |r| r.next_float()).unwrap_or(0.5)
}

/// The cannon's `potato_recovery` enchantment level.
fn recovery_level(stack: &ItemStack) -> i32 {
    let levels = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:enchantments".into()).cloned());
    match levels {
        Some(Tag::Compound(c)) => match c.get(&"create:potato_recovery".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        },
        _ => 0,
    }
}

/// A use of the cannon as it was when its shots were made.
struct Use<'a> {
    hand: Hand,
    cannon: &'a ItemStack,
    other_cannon: Option<&'a ItemStack>,
    selected_slot: u32,
    /// The ammunition's slot and stack.
    ammo: (u32, &'a ItemStack),
}

/// What a use costs: a piece of the ammunition, and a backtank's air or the cannon's wear. False
/// when it can't be paid.
///
/// Join listeners can change the held items. Check the captured stacks and selection
/// before debiting, then use only physical slots, even if an inventory listener changes
/// the selection during payment. Inventory and marker edits are journaled with tank air.
fn pay(host: &mut dyn ServerHost, player: PlayerRef, paid: &Use<'_>) -> bool {
    let &Use {
        hand,
        cannon,
        other_cannon,
        selected_slot,
        ammo: (ammo_slot, ammo_stack),
    } = paid;
    let main = hand == Hand::Main;
    let cannon_slot = if main { selected_slot } else { OFFHAND_SLOT };
    let payment = host.transaction(|host, tx| {
        let slots = player.inventory_slots(host).ok_or(())?;
        let at = |slot| slots.iter().find(|(i, _)| *i == slot).map(|(_, s)| s);
        let other_slot = if main { OFFHAND_SLOT } else { selected_slot };
        if ((cannon_slot == selected_slot || ammo_slot == selected_slot || other_cannon.is_some())
            && player.selected_slot(host) != Some(selected_slot as usize))
            || at(cannon_slot) != Some(cannon)
            || at(ammo_slot) != Some(ammo_stack)
            || other_cannon.is_some_and(|other| at(other_slot) != Some(other))
        {
            return Err(());
        }
        let warnings =
            equipment::debit_backtank(host, tx, player, config::rules().max_potato_cannon_shots)?;
        let marker = |host: &mut dyn ServerHost, slot, expected: &ItemStack, value| {
            let place = ItemPlace::PlayerSlot {
                player: player.uuid(),
                slot,
            };
            let mut matched = false;
            place
                .edit(host, tx, |stack| {
                    if stack.original().project().as_ref() == Some(expected) {
                        matched = true;
                        super::edit_custom(stack, &[(SWAP, value)]);
                    }
                })
                .map_err(|_| ())?;
            matched.then_some(()).ok_or(())
        };
        if main && other_cannon.is_some() {
            marker(host, selected_slot as i32, cannon, Some(Tag::Byte(1)))?;
        } else if !main {
            if custom(cannon).contains_key(&SWAP.into()) {
                marker(host, -106, cannon, None)?;
            }
            if let Some(other) = other_cannon
                && custom(other).contains_key(&SWAP.into())
            {
                marker(host, selected_slot as i32, other, None)?;
            }
        }
        if !creative(host, player) {
            // This write can notify synchronously on the pin. Make it the last journal
            // write so that listener sees the completed payment, not just the ammo debit.
            player
                .set_inventory_slot(host, ammo_slot, ammo_stack.clone().shrink(1))
                .map_err(|_| ())?;
        }
        Ok(warnings)
    });
    let Ok(warnings) = payment else {
        return false;
    };
    match warnings {
        Some(warnings) => equipment::warn_air(host, player, warnings),
        // Listeners to the payment can have put something else in the hand.
        None => {
            if let Some(living) = host.living(player.entity())
                && held(host, player, hand).is_some_and(|s| s.same_item(cannon))
            {
                let slot = if main {
                    EquipmentSlot::MainHand
                } else {
                    EquipmentSlot::OffHand
                };
                living.hurt_and_break(host, slot, 1);
            }
        }
    }
    true
}

/// `mainHand == (getMainArm() == RIGHT)`: the barrel is on the side of the hand holding it.
pub(super) fn holds_right(player: PlayerRef, hand: Hand) -> bool {
    (hand == Hand::Main) != LEFT_HANDED.with_borrow(|l| l.contains(&player.uuid()))
}

fn fire(host: &mut dyn ServerHost, event: &UseItemEvent<'_>) -> bool {
    let Some(player) = crate::glue::player_of(&*host, event.player) else {
        return false;
    };
    let main = event.hand == Hand::Main;
    let other_hand = if main { Hand::Off } else { Hand::Main };
    let cannon = event.stack;
    let other_cannon = held(host, player, other_hand).filter(|stack| stack.same_item(cannon));
    if main && other_cannon.is_some() && marked_for_swap(cannon) {
        return false;
    }
    let Some(selected_slot) = player.selected_slot(host).map(|slot| slot as u32) else {
        return false;
    };
    let Some((source, ammo_stack, t)) = ammo(host, player) else {
        return false;
    };
    let ammo_slot = match source {
        Source::Hand(Hand::Main) => selected_slot,
        Source::Hand(Hand::Off) => OFFHAND_SLOT,
        Source::Slot(slot) => slot,
    };
    let entity = player.entity();
    let (Some(eye), Some([yaw, pitch]), Some(look)) = (
        entity.eye_position(&*host),
        entity.rotation(&*host),
        entity.view_vector(&*host),
    ) else {
        return false;
    };
    let Some(level) = entity.level(host) else {
        return false;
    };
    let right_side = holds_right(player, event.hand);
    let barrel = potato::barrel(eye, yaw, pitch, right_side, [0.75, -0.15, 1.5]);
    let side = potato::barrel(eye, yaw, pitch, right_side, [-0.05, 0.0, 0.0]);
    let correction = [side[0] - eye[0], side[1] - eye[1], side[2] - eye[2]];
    let motion = potato::motion(look, correction, t);
    let pitch_shift = t.sound_pitch + (random(host, level) - 0.5) / 4.0;
    let base = 360.0 * random(host, level);
    let imperfections: Vec<f32> = (0..t.split)
        .map(|_| 40.0 * (random(host, level) - 0.5))
        .collect();
    let motions = potato::spray(motion, t, base, &imperfections);
    let recovery = potato::recovery_chance(recovery_level(cannon));
    let shot_stack = one(&ammo_stack);
    let Some(item) = shot_stack.to_nbt(host) else {
        return false;
    };
    let (Some(ammo_key), Some(flight_key)) = (issued(&AMMO), issued(&FLIGHT)) else {
        return false;
    };
    let ammo = Some(Arc::new(Ammo {
        saved: item,
        stack: shot_stack.clone(),
        kind: t,
    }));
    // The use callback is outside a transaction. Stage initialized shots together so the
    // join hook and first tracking snapshot see their ammo; check admission after commit.
    let Ok(mut shots) = host.transaction(|host, _| {
        let mut shots = Vec::with_capacity(motions.len());
        for motion in motions {
            let mut spawn = EntitySpawn::new(SpawnBody::General);
            spawn.owner = Some(entity);
            spawn.velocity = motion;
            let Some(e) = level.spawn_entity(host, SHOT, barrel, &spawn) else {
                continue;
            };
            let holder = Holder::Entity(e.id());
            ammo_key.set(host, holder, ammo.clone())?;
            flight_key.set(host, holder, Flight::default())?;
            shots.push(e);
        }
        Ok::<_, AttachmentError>(shots)
    }) else {
        return false;
    };
    shots.retain(|e| e.added_to_level(host));
    let Some(first) = shots.first() else {
        return false;
    };
    if recovery > 0.0
        && flight_key
            .set(
                host,
                Holder::Entity(first.id()),
                Flight {
                    recovery,
                    left_owner: false,
                },
            )
            .is_err()
    {
        for shot in shots {
            shot.remove(host, crate::platform::RemovalReason::Discarded);
        }
        return false;
    }
    let shot = Use {
        hand: event.hand,
        cannon,
        other_cannon: other_cannon.as_ref(),
        selected_slot,
        ammo: (ammo_slot, &ammo_stack),
    };
    if !pay(host, player, &shot) {
        for shot in shots {
            shot.remove(host, crate::platform::RemovalReason::Discarded);
        }
        return false;
    }
    let cooldown = potato::cooldown(t, other_cannon.is_some());
    if cooldown > 0 {
        player.set_item_cooldown(host, CANNON, cooldown);
    }
    // `PotatoCannonPacket` (`beforeShoot`): two crumbs of the ammunition and two puffs of air
    // from the barrel along the look.
    let look_n = {
        let l = (look[0] * look[0] + look[1] * look[1] + look[2] * look[2])
            .sqrt()
            .max(1e-9);
        look.map(|v| v / l)
    };
    for _ in 0..2 {
        let r: [f32; 6] = std::array::from_fn(|_| random(host, level));
        let off = |i: usize, radius: f64| (f64::from(r[i]) - 0.5) * 2.0 * radius;
        if let Some(key) = ITEM_PARTICLE.get() {
            let v = [0, 1, 2].map(|i| look_n[i] * 0.1 + off(i, 0.025));
            let options = crate::platform::ParticleOptions::item_stack(*key, shot_stack.clone());
            let _ = level.send_particles(host, &options, None, barrel, v, 1.0, 0);
        }
        if let Some(ty) = AIR_TYPE.get() {
            let v = [0, 1, 2].map(|i| look_n[i] * 2.0 + off(i + 3, 0.5));
            let options = ty.options(());
            let _ = level.send_particles(host, &options, None, barrel, v, 1.0, 0);
        }
    }
    // `PotatoCannonPacket`: `FWOOMP` at the barrel for everyone.
    level.play_sound(
        host,
        "create:fwoomp",
        barrel,
        SoundSource::Players,
        1.0,
        pitch_shift,
        None,
    );
    super::gadgets::shot(host, player, event.hand, None);
    true
}

/// `PotatoProjectileEntity.tick`: follow a stuck target or sweep the flight vector.
fn fly(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef) {
    let holder = Holder::Entity(e.id());
    let (Some(ammo_key), Some(flight_key), Some(stuck_key)) =
        (issued(&AMMO), issued(&FLIGHT), issued(&STUCK))
    else {
        return;
    };
    let (Ok(Some(Some(ammo))), Ok(Some(mut flight))) = (
        ammo_key.get_existing(host, holder, |value| value.cloned()),
        flight_key.get_existing(host, holder, |value| value.copied()),
    ) else {
        e.remove(host, crate::platform::RemovalReason::Discarded);
        return;
    };
    let (Some(from), Some(velocity)) = (e.position(host), e.delta_movement(host)) else {
        return;
    };
    if let Ok(Some(stuck)) = stuck_key.get_existing(host, holder, |value| value.cloned()) {
        let follow = *stuck.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(mut follow) = follow {
            if alive(host, follow.target)
                && let Some(at) = follow.target.position(host)
            {
                if from[1] < at[1] - 0.1 {
                    pop(host, level, &ammo, from);
                    e.remove(host, crate::platform::RemovalReason::Discarded);
                    return;
                }
                follow.fall += 0.007 * f64::from(ammo.kind.gravity);
                follow.offset[1] -= follow.fall;
                let to = std::array::from_fn(|i| at[i] + follow.offset[i]);
                // A refused follow leaves the last successful offset in place; retry next tick.
                if e.teleport_to(host, to, None) {
                    *stuck.lock().unwrap_or_else(|err| err.into_inner()) = Some(follow);
                }
                return;
            }
            *stuck.lock().unwrap_or_else(|err| err.into_inner()) = None;
        }
    }

    let motion = potato::fly(velocity, ammo.kind);
    let to = std::array::from_fn(|i| from[i] + motion[i]);
    let reached = match level.clip(
        host,
        from,
        to,
        crate::platform::ClipBlock::Collider,
        crate::platform::ClipFluid::None,
        CollisionContext::Entity(e),
    ) {
        Ok(ClipOutcome::Hit(block)) => Some((block.location, Some(block))),
        Ok(ClipOutcome::Miss) => Some((to, None)),
        // The ray enters a column that isn't loaded: the loaded part of it still checks for
        // entities, as a miss ending at that cell.
        Ok(ClipOutcome::Unloaded { at }) => Some((at.map(f64::from), None)),
        _ => None,
    };
    if let Some((end, block)) = reached {
        let owner = e.owner(host);
        let had_left = flight.left_owner;
        let candidate = ahead(
            host,
            level,
            e,
            [from, end],
            motion,
            owner,
            &mut flight.left_owner,
        );
        if flight.left_owner != had_left && flight_key.set(host, holder, flight).is_err() {
            return;
        }
        if let Some(hit) = candidate {
            match hit_entity(host, level, (e, motion), hit, owner, &ammo, flight) {
                Impact::Gone => {
                    e.remove(host, crate::platform::RemovalReason::Discarded);
                    return;
                }
                Impact::Stick(follow) => {
                    if let Ok(stuck) = stuck_key.get(host, holder, Clone::clone) {
                        *stuck.lock().unwrap_or_else(|err| err.into_inner()) = Some(follow);
                        let _ = e.set_delta_movement(host, [0.0; 3]);
                        return;
                    }
                }
                Impact::Continue => {}
            }
        } else if let Some(block) = block {
            pop(host, level, &ammo, block.location);
            if !block_hit(host, level, &ammo, block) {
                leave_item(host, level, e, &ammo, flight);
            }
            e.remove(host, crate::platform::RemovalReason::Discarded);
            return;
        }
    }
    // An unanswered clip isn't evidence of either kind of hit. Keep flying, including
    // above the build ceiling; don't publish any impact on an unanswered segment.
    // `ProjectileUtil.rotateTowardsMovement`'s heading, which `TowardMotion` draws along.
    let flat = motion[0].hypot(motion[2]);
    let turn = (flat > 1e-5 || motion[1].abs() > 1e-5).then(|| {
        [
            (-motion[0].atan2(motion[2])).to_degrees() as f32,
            (-motion[1].atan2(flat)).to_degrees() as f32,
        ]
    });
    let _ = e.teleport_to(host, to, turn);
    let _ = e.set_delta_movement(host, motion);
}

/// `AbstractHurtingProjectile.tick`'s entity hit, with the ray already clipped against blocks.
fn ahead(
    host: &dyn ServerHost,
    level: LevelRef,
    e: EntityRef,
    [from, to]: [[f64; 3]; 2],
    motion: [f64; 3],
    owner: Option<EntityRef>,
    left_owner: &mut bool,
) -> Option<(EntityRef, [f64; 3])> {
    // `getBoundingBox().expandTowards(motion).inflate(1.0)`: the shot's box is 0.25 a side.
    let mut lo = [from[0] - 0.125, from[1], from[2] - 0.125];
    let mut hi = [from[0] + 0.125, from[1] + 0.25, from[2] + 0.125];
    for i in 0..3 {
        if motion[i] < 0.0 {
            lo[i] += motion[i];
        } else {
            hi[i] += motion[i];
        }
        lo[i] -= 1.0;
        hi[i] += 1.0;
    }
    let owner_root = owner
        .filter(|_| !*left_owner)
        .map(|o| o.root_vehicle(host).unwrap_or(o));
    let mut near_owner = false;
    let candidates = level
        .entities_in(host, lo, hi)?
        .into_iter()
        .filter_map(|o| {
            if o == e || !pickable(host, o) {
                return None;
            }
            if owner_root.is_some_and(|r| o.root_vehicle(host).unwrap_or(o) == r) {
                near_owner = true;
                return None;
            }
            Some((o, o.bounding_box(host)?))
        });
    let hit = potato::entity_hit(from, to, candidates, potato::HIT_MARGIN);
    *left_owner = *left_owner || !near_owner;
    hit
}

fn pickable(host: &dyn ServerHost, e: EntityRef) -> bool {
    if let Some(living) = host.living(e) {
        return living.alive(host) == Some(true) && e.spectator(host) != Some(true);
    }
    host.minecart(e).is_some()
        || e.kind(host).is_some_and(|kind| {
            PICKABLE_TYPES
                .get()
                .is_some_and(|kinds| kinds.contains(&kind))
        })
}

/// `pop`: the item's crumbs and `POTATO_HIT` where it hit.
fn pop(host: &mut dyn ServerHost, level: LevelRef, ammo: &Ammo, at: [f64; 3]) {
    if let Some(key) = ITEM_PARTICLE.get() {
        let options = ParticleOptions::item_stack(*key, ammo.stack.clone());
        level.send_particles(host, &options, None, at, [0.0; 3], 0.25, 7);
    }
    hit_sound(host, level, at);
}

/// `playHitSound`.
fn hit_sound(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) {
    level.play_sound(
        host,
        "create:potato_hit",
        at,
        SoundSource::Neutral,
        1.0,
        1.0,
        None,
    );
}

/// `recoverItem` or `spawnAtLocation(type.dropStack())` where the shot is.
fn leave_item(
    host: &mut dyn ServerHost,
    level: LevelRef,
    projectile: EntityRef,
    ammo: &Ammo,
    mut flight: Flight,
) {
    let chance = std::mem::take(&mut flight.recovery);
    let recovered = chance > 0.0
        && issued(&FLIGHT).is_some_and(|key| {
            key.set(host, Holder::Entity(projectile.id()), flight)
                .is_ok()
        })
        && level
            .with_random(host, |r| r.next_double())
            .is_some_and(|roll| potato::recovers(chance, roll));
    let stack = if recovered {
        Some(ammo.stack.clone())
    } else {
        ammo.kind.drop.and_then(|id| {
            let key = host.item_key(&Identifier::parse(id).ok()?)?;
            ItemStack::new(key, 1)
        })
    };
    if let Some(stack) = stack {
        let _ = projectile.spawn_at_location(host, stack, 0.0);
    }
}

enum Impact {
    Gone,
    Continue,
    Stick(Stuck),
}

fn hit_entity(
    host: &mut dyn ServerHost,
    level: LevelRef,
    (projectile, motion): (EntityRef, [f64; 3]),
    (target, at): (EntityRef, [f64; 3]),
    owner: Option<EntityRef>,
    ammo: &Ammo,
    flight: Flight,
) -> Impact {
    if !alive(host, target) {
        return Impact::Continue;
    }
    if SHOT_TYPE.get().is_some() && target.kind(host) == SHOT_TYPE.get().copied() {
        let age = |e: EntityRef| e.tick_count(host).unwrap_or(i32::MAX);
        if !potato::shots_collide(age(projectile), age(target)) {
            return Impact::Continue;
        }
        let other = issued(&AMMO)
            .and_then(|key| {
                key.get_existing(host, Holder::Entity(target.id()), |a| a.cloned())
                    .ok()
            })
            .flatten()
            .flatten();
        if other.is_some_and(|other| potato::collide_awards(ammo.kind, other.kind)) {
            for o in [owner, target.owner(host)] {
                if let Some(player) = o.and_then(|o| o.uuid(host)).and_then(|u| host.player(u)) {
                    super::super::advancements::award(host, player, "potato_cannon_collide");
                }
            }
        }
    }
    let kind = target.kind(host).map(|k| k.name(host));
    pop(host, level, ammo, at);
    // A powered wither (at half its health or less) takes nothing.
    if kind.as_deref() == Some("minecraft:wither")
        && let Some(l) = host.living(target)
        && let (Some(h), Some(max)) = (l.health(host), l.max_health(host))
        && h <= max / 2.0
    {
        return Impact::Gone;
    }
    if let Some(ticks) = action_arg(ammo.kind, "set_on_fire").and_then(|a| a.parse().ok()) {
        target.set_remaining_fire_ticks(host, ticks);
    }
    let (damage, invulnerable) = potato::hit(ammo.kind);
    if target.hurt(host, CANNON, damage, Some(projectile), owner) != Some(true) {
        return Impact::Gone;
    }
    if kind.as_deref() == Some("minecraft:enderman") {
        return Impact::Continue;
    }
    if !entity_hit(host, level, ammo, target) {
        leave_item(host, level, projectile, ammo, flight);
    }
    let Some(living) = host.living(target) else {
        if let Some(position) = projectile.position(host) {
            hit_sound(host, level, position);
        }
        return Impact::Gone;
    };
    if let Some(ticks) = invulnerable {
        target.set_invulnerable_time(host, ticks);
    }
    if let Some((strength, dir)) = potato::knockback(ammo.kind, motion) {
        living.knockback(host, strength, dir);
    }
    // `AllAdvancements.POTATO_CANNON`: a monster killed, or another player hit.
    let monster = !alive(host, target)
        && target.classification(host) == Some(crate::platform::MobCategory::Monster);
    let other_player = kind.as_deref() == Some("minecraft:player") && Some(target) != owner;
    if (monster || other_player)
        && let Some(owner) = owner
            .and_then(|o| o.uuid(host))
            .and_then(|uuid| host.player(uuid))
    {
        super::super::advancements::award(host, owner, "potato_cannon");
    }
    if ammo.kind.sticky
        && alive(host, target)
        && let (Some(target_position), Some(position)) =
            (target.position(host), projectile.position(host))
    {
        return Impact::Stick(Stuck {
            target,
            offset: std::array::from_fn(|i| position[i] - target_position[i]),
            fall: 0.0,
        });
    }
    Impact::Gone
}

/// The argument of the type's action named `name` (`"set_on_fire 60"` gives `"60"`).
fn action_arg(t: &Type, name: &str) -> Option<&'static str> {
    let action = t.action?;
    let rest = action.strip_prefix(name)?;
    Some(rest.trim_start())
}

/// `MobEffectInstance(effect, ticks, amplifier)` on `target`.
fn give(host: &mut dyn ServerHost, target: EntityRef, effect: &str, ticks: i32, amplifier: i32) {
    let (Some(living), Some(key)) = (host.living(target), host.effect_key(effect)) else {
        return;
    };
    living.add_effect(
        host,
        &ActiveEffect::new(key, ticks, amplifier, false, true, true),
    );
}

/// `onEntityHit`: true when the type took care of the item (nothing recovered or dropped).
fn entity_hit(host: &mut dyn ServerHost, level: LevelRef, ammo: &Ammo, target: EntityRef) -> bool {
    let t = ammo.kind;
    let Some(action) = t.action else {
        return false;
    };
    let mut words = action.split_whitespace();
    match words.next() {
        // `PotionEffect`: recoverable for all but the glow berry.
        Some("potion_effect") => {
            let (Some(effect), Some(level), Some(ticks)) = (
                words.next(),
                words.next().and_then(|w| w.parse::<i32>().ok()),
                words.next().and_then(|w| w.parse::<i32>().ok()),
            ) else {
                return false;
            };
            give(host, target, effect, ticks, level - 1);
            t.id == "glow_berry"
        }
        // `FoodEffects` of the food, not recoverable.
        Some("food_effects") => {
            let effects: &[(&str, i32, i32)] = match t.id {
                "enchanted_golden_apple" => &[
                    ("minecraft:regeneration", 400, 1),
                    ("minecraft:resistance", 6000, 0),
                    ("minecraft:fire_resistance", 6000, 0),
                    ("minecraft:absorption", 2400, 3),
                ],
                "pufferfish" => &[
                    ("minecraft:poison", 1200, 1),
                    ("minecraft:hunger", 300, 2),
                    ("minecraft:nausea", 300, 0),
                ],
                _ => &[],
            };
            for (effect, ticks, amplifier) in effects {
                give(host, target, effect, *ticks, *amplifier);
            }
            true
        }
        // The regular golden-apple effects are available. The weakened villager's live
        // conversion is not; don't replace it by rewriting a live mob's saved data.
        Some("cure_zombie_villager") => {
            let weak = host.effect_key("minecraft:weakness").is_some_and(|k| {
                host.living(target)
                    .is_some_and(|l| l.effect(host, k).is_some())
            });
            let zombie = target
                .kind(host)
                .is_some_and(|k| k.name(host) == "minecraft:zombie_villager");
            if zombie && weak {
                return false;
            }
            give(host, target, "minecraft:regeneration", 100, 1);
            give(host, target, "minecraft:absorption", 2400, 0);
            true
        }
        Some("chorus_teleport") => {
            let diameter = words
                .next()
                .and_then(|w| w.parse::<f64>().ok())
                .unwrap_or(20.0);
            chorus(host, level, target, diameter)
        }
        Some("suspicious_stew") => {
            for (effect, ticks) in stew_effects(&ammo.stack) {
                give(host, target, &effect, ticks, 0);
            }
            false
        }
        _ => false,
    }
}

/// `SuspiciousStewEffects` of the stack: each effect and its duration.
fn stew_effects(stack: &ItemStack) -> Vec<(String, i32)> {
    let list = stack.components().and_then(|c| {
        c.as_nbt()
            .get(&"minecraft:suspicious_stew_effects".into())
            .cloned()
    });
    let Some(Tag::List(list)) = list else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|e| {
            let Tag::Compound(c) = e else {
                return None;
            };
            let id = match c.get(&"id".into())? {
                Tag::String(s) => s.to_string_lossy(),
                _ => return None,
            };
            let ticks = match c.get(&"duration".into()) {
                Some(Tag::Int(d)) => *d,
                // `SuspiciousEffectHolder.EFFECT_DURATION`'s default.
                _ => 160,
            };
            Some((id, ticks))
        })
        .collect()
}

/// `ChorusTeleport`: up to sixteen tries of `randomTeleport` within `diameter`.
fn chorus(host: &mut dyn ServerHost, level: LevelRef, target: EntityRef, diameter: f64) -> bool {
    let (Some(living), Some(at)) = (host.living(target), target.position(host)) else {
        return false;
    };
    let fox = target.kind(host).map(|k| k.name(host)).as_deref() == Some("minecraft:fox");
    let sound = if fox {
        "minecraft:entity.fox.teleport"
    } else {
        "minecraft:item.chorus_fruit.teleport"
    };
    let span = diameter as i32;
    for _ in 0..16 {
        let (rx, rz) = (
            f64::from(random(host, level)),
            f64::from(random(host, level)),
        );
        let ry = f64::from((random(host, level) * span.max(1) as f32) as i32);
        let to = [
            at[0] + (rx - 0.5) * diameter,
            (at[1] + ry - f64::from(span / 2)).max(0.0),
            at[2] + (rz - 0.5) * diameter,
        ];
        if living.random_teleport(host, to, None) {
            level.play_sound(host, sound, at, SoundSource::Players, 1.0, 1.0, None);
            let _ = target.set_delta_movement(host, [0.0; 3]);
            let _ = target.sync_velocity(host);
            return true;
        }
    }
    false
}

/// `onBlockHit`: true when the type took care of the item.
fn block_hit(host: &mut dyn ServerHost, level: LevelRef, ammo: &Ammo, hit: ClipHit) -> bool {
    let Some(action) = ammo.kind.action else {
        return false;
    };
    let mut words = action.split_whitespace();
    let (Some(kind), Some(block)) = (words.next(), words.next()) else {
        return false;
    };
    let face = match hit.face {
        BlockFace::Down => [0, -1, 0],
        BlockFace::Up => [0, 1, 0],
        BlockFace::North => [0, 0, -1],
        BlockFace::South => [0, 0, 1],
        BlockFace::West => [-1, 0, 0],
        BlockFace::East => [1, 0, 0],
        _ => return false,
    };
    let place = std::array::from_fn(|i| hit.block[i] + face[i]);
    let is_air = |host: &dyn Host, pos| {
        level
            .block(host, pos)
            .is_none_or(|b| crate::glue::is_air(&b.name(host)))
    };
    let replaceable = is_air(host, place)
        || level.block(host, place).is_some_and(|b| {
            crate::glue::block_in_tag(host.tags(), b, "minecraft:replaceable") == Some(true)
        });
    match kind {
        // `PlantCrop`: on top of farmland.
        "plant_crop" => {
            if face != [0, 1, 0] || !replaceable {
                return false;
            }
            let farmland = level
                .block(host, hit.block)
                .is_some_and(|b| b.name(host) == "minecraft:farmland");
            if farmland && let Some(state) = host.block_state_id(block) {
                let _ = level.set_block(host, place, state, super::super::server::update_all());
            }
            true
        }
        // `PlaceBlockOnGround`: set on top, else falling beside where it hit.
        "place_block_on_ground" => {
            if !replaceable {
                return false;
            }
            if face == [0, 1, 0] {
                if let Some(state) = host.block_state_id(block) {
                    let _ = level.set_block(host, place, state, super::super::server::update_all());
                }
            } else {
                let mut y = hit.location[1] - 0.5;
                if !is_air(host, [place[0], place[1] + 1, place[2]]) {
                    y = y.min(f64::from(place[1]));
                }
                if !is_air(host, [place[0], place[1] - 1, place[2]]) {
                    y = y.max(f64::from(place[1]));
                }
                let nbt = Compound::from([
                    (
                        "BlockState".into(),
                        Tag::Compound(Compound::from([("Name".into(), Tag::String(block.into()))])),
                    ),
                    ("Time".into(), Tag::Int(1)),
                ]);
                let at = [f64::from(place[0]) + 0.5, y, f64::from(place[2]) + 0.5];
                let _ = level.summon(host, "minecraft:falling_block", at, nbt);
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::prelude::ItemsHost;

    /// `PotatoCannonItem.use` with no backtank: the game's wear, in the hand that fired.
    #[test]
    fn a_cannon_wears_by_the_game_s_rule_when_no_air_pays() {
        use crate::glue::deployer_clicks::{PLAYER, run};
        use crate::platform::GameMode;
        run(
            "glue::items::potato::tests::a_cannon_wears_by_the_game_s_rule_when_no_air_pays",
            &[],
            &[CANNON, "minecraft:potato"],
            |s| {
                s.whole_transactions = true;
                let mut worn = s.stack(CANNON, 1);
                worn.set_damage(41);
                let mut last = worn.clone();
                last.set_damage(99);
                let mut spared = worn.clone();
                let levels = Compound::from([("minecraft:unbreaking".into(), Tag::Int(3))]);
                spared
                    .set_components(Compound::from([
                        ("minecraft:damage".into(), Tag::Int(41)),
                        ("minecraft:enchantments".into(), Tag::Compound(levels)),
                    ]))
                    .unwrap();
                for (mode, hand, cannon, left) in [
                    (GameMode::Survival, Hand::Main, &worn, Some(42)),
                    (GameMode::Survival, Hand::Off, &worn, Some(42)),
                    (GameMode::Survival, Hand::Main, &last, None),
                    (GameMode::Survival, Hand::Main, &spared, Some(41)),
                    (GameMode::Creative, Hand::Main, &worn, Some(41)),
                ] {
                    s.set_game_mode(PLAYER, mode);
                    s.act(PLAYER, None);
                    let player = crate::glue::player_of(s, PLAYER).unwrap();
                    let potatoes = s.stack("minecraft:potato", 5);
                    let other = if hand == Hand::Main {
                        Hand::Off
                    } else {
                        Hand::Main
                    };
                    assert!(crate::glue::items::set_held(
                        s,
                        player,
                        hand,
                        Some(cannon.clone())
                    ));
                    assert!(crate::glue::items::set_held(
                        s,
                        player,
                        other,
                        Some(potatoes.clone())
                    ));
                    let shot = Use {
                        hand,
                        cannon,
                        other_cannon: None,
                        selected_slot: player.selected_slot(s).unwrap() as u32,
                        ammo: match hand {
                            Hand::Main => (OFFHAND_SLOT, &potatoes),
                            Hand::Off => (player.selected_slot(s).unwrap() as u32, &potatoes),
                        },
                    };
                    assert!(pay(s, player, &shot));
                    let now = held(s, player, hand).map(|c| c.damage());
                    assert_eq!(now, left, "{mode:?} {hand:?}");
                    let spent = u32::from(mode == GameMode::Survival);
                    assert_eq!(held(s, player, other).unwrap().count(), 5 - spent);
                }
            },
        );
    }

    #[test]
    fn a_saved_flight_keeps_recovery_and_the_owner_exit_flag() {
        let flight = Flight {
            recovery: 0.375,
            left_owner: true,
        };
        let codec = &FLIGHT_CODEC;
        let ctx = CodecContext::empty();
        let saved = (codec.encode)(&flight, &ctx).unwrap().unwrap();
        let loaded = (codec.decode)(&saved, &ctx).unwrap();
        assert_eq!(loaded.recovery, 0.375);
        assert!(loaded.left_owner);
        let spent = (codec.encode)(
            &Flight {
                recovery: 0.0,
                ..loaded
            },
            &ctx,
        )
        .unwrap()
        .unwrap();
        assert_eq!((codec.decode)(&spent, &ctx).unwrap().recovery, 0.0);
    }

    #[test]
    fn saved_ammo_must_be_a_known_single_round() {
        let mut host = crate::platform::testing::FakeHost::new();
        let id = Identifier::parse("minecraft:potato").unwrap();
        host.registries.resolve_items([id.clone()]).unwrap();
        let key = host.item_key(&id).unwrap();
        AMMO_KEYS.get_or_init(|| HashMap::from([("minecraft:potato", key)]));
        let codec = &AMMO_CODEC;
        let ctx = CodecContext::empty();
        assert!((codec.decode)(&Compound::new(), &ctx).is_err());
        let saved = ItemStack::of(key).to_nbt(&host).unwrap();
        let decoded = (codec.decode)(&saved, &ctx).unwrap().unwrap();
        assert_eq!(decoded.stack, ItemStack::of(key));
        assert_eq!(
            (codec.encode)(&Some(decoded), &ctx).unwrap(),
            Some(saved.clone())
        );
        for bad in [
            Tag::Int(0),
            Tag::Int(-1),
            Tag::Int(2),
            Tag::String("1".into()),
        ] {
            let mut invalid = saved.clone();
            invalid.insert("count".into(), bad);
            assert!((codec.decode)(&invalid, &ctx).is_err());
        }
        let mut unknown = saved;
        unknown.insert("id".into(), Tag::String("minecraft:stone".into()));
        assert!((codec.decode)(&unknown, &ctx).is_err());
    }

    #[test]
    fn saved_flight_refuses_bad_recovery_and_owner_exit() {
        let codec = &FLIGHT_CODEC;
        let ctx = CodecContext::empty();
        for chance in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.1, 1.1] {
            let mut saved = (codec.encode)(&Flight::default(), &ctx).unwrap().unwrap();
            saved.insert("Recovery".into(), Tag::Float(chance.to_bits()));
            assert!((codec.decode)(&saved, &ctx).is_err());
        }
        for invalid in [Tag::Byte(2), Tag::Byte(-1), Tag::Int(1)] {
            let mut saved = (codec.encode)(&Flight::default(), &ctx).unwrap().unwrap();
            saved.insert("LeftOwner".into(), invalid);
            assert!((codec.decode)(&saved, &ctx).is_err());
        }
    }

    #[test]
    fn actions_read_their_arguments() {
        let baked = potato::type_for("minecraft:baked_potato").unwrap();
        assert_eq!(action_arg(baked, "set_on_fire"), Some("60"));
        assert_eq!(action_arg(baked, "plant_crop"), None);
        assert_eq!(action_arg(potato::fallback(), "set_on_fire"), None);
    }
}
