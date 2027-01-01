//! Create's package entity (`PackageEntity`, `PackageItem`'s uses; the rules are
//! `create_engine::package_entity`'s). A `create:package` row holds its box (saved, and sent to
//! clients, which draw its model from it) and its health. Each tick it falls,
//! slides and stands on packages below it as a living body would, nudges and is nudged, pops in
//! water, and is drawn into the belts, depots, ejectors, chutes and funnels it lands on or enters
//! (`centerPackage`). A hit breaks it open; fire burns it; an empty hand takes it back. A package
//! item dropped into the world becomes one (`createEntity`), as does one placed against a block
//! or thrown with a bow's draw; sneaking opens it into the inventory. Spawn eggs in it hatch.
//! Punching and picking it are `clicks`.
//!
//! See `API_GAPS.md` for what the API leaves out (its box's size, other blocks' contacts, its
//! shadow).

use super::body;
use crate::glue::items;
use crate::glue::logistics::names;
use crate::glue::names::Named as _;
use crate::glue::nested;
use crate::glue::owned::OwnedStack as _;
use crate::glue::server::ServerLevel;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec,
    BlockEntityDrawContext, CodecContext, Compound, DamageTypeKey, EntityInteractEvent, EntityPart,
    EntityRef, EntityRenderState, EntityRenderer, EntitySpawn, EntityTypeKey,
    GeneralEntityCategory, GeneralEntityHurtEvent, GeneralEntityTickEvent, GeneralSavePolicy, Hand,
    Holder, Host, HostSide, HostTransaction as _, InteractionResult, ItemDisplayContext, ItemKey,
    ItemPart, MinecartKind, OnEntityItemUpdateEvent, ParticleKey, ParticleOptions, PlayerRef,
    Registrar, ReleaseUsingEvent, RemovalReason, ServerHost, SoundSource, SpawnBody, Tag, TagKey,
    Text, UseAnimation, UseAnimationEvent, UseDurationEvent, UseItemEvent, UseOnEvent,
};
use create_engine::Block;
use create_engine::collider::{Aabb, overlaps};
use create_engine::kinetics::Dir;
use create_engine::package;
use create_engine::package_entity::{self as pe, Hit, Hurt, VehicleAct};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

pub const KIND: &str = "create:package";

static TYPE: OnceLock<EntityTypeKey> = OnceLock::new();
static ITEM_KEYS: OnceLock<HashMap<&'static str, ItemKey>> = OnceLock::new();
static ITEM_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();

struct Tags {
    bypasses_invulnerability: TagKey<DamageTypeKey>,
    is_fall: TagKey<DamageTypeKey>,
    is_explosion: TagKey<DamageTypeKey>,
    is_fire: TagKey<DamageTypeKey>,
}
static TAGS: OnceLock<Tags> = OnceLock::new();

/// The box a package holds (`PackageEntity.box`), as saved and as drawn.
struct Boxed {
    saved: Compound,
    stack: ItemStack,
    /// `saved` as clients are sent it, once one is.
    shown: OnceLock<Compound>,
}

impl Boxed {
    fn new(saved: Compound, stack: ItemStack) -> Boxed {
        Boxed {
            saved,
            stack,
            shown: OnceLock::new(),
        }
    }

    /// Without the biggest of what its look doesn't need: a message holds 8 MiB, and nine shulker
    /// boxes of books come to more.
    fn shown(&self) -> &Compound {
        self.shown.get_or_init(|| {
            let mut shown = self.saved.clone();
            names::cut(&mut shown, names::SHOWN_BYTES);
            shown
        })
    }
}

use crate::platform::ItemStack;

/// The package's own counters, who threw it (`tossedBy`, kept only while it lives) and the entity
/// section the level has it filed under.
#[derive(Clone, Copy, Default, PartialEq)]
struct State {
    body: pe::Body,
    tossed_by: Option<u128>,
    filed: Option<[i32; 3]>,
}

static BOX: RwLock<Option<AttachmentKey<Option<Arc<Boxed>>>>> = RwLock::new(None);
static STATE: RwLock<Option<AttachmentKey<State>>> = RwLock::new(None);

fn issued<T>(slot: &RwLock<Option<AttachmentKey<T>>>) -> Option<AttachmentKey<T>> {
    slot.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn no_box() -> Option<Arc<Boxed>> {
    None
}

fn encode_box(
    b: &Option<Arc<Boxed>>,
    _: &CodecContext,
) -> Result<Option<Compound>, AttachmentError> {
    let packed = |b: &Arc<Boxed>| nested::packed(b.saved.clone(), nested::ATTACHED, "a package");
    Ok(b.as_ref().map(packed))
}

/// `ItemStack.parseOptional` of a saved box: a package item, its components kept.
fn decode_box(saved: &Compound, _: &CodecContext) -> Result<Option<Arc<Boxed>>, AttachmentError> {
    let Some(Tag::String(id)) = saved.get(&"id".into()) else {
        return Err(AttachmentError::Decode);
    };
    let id = id.to_string_lossy();
    let key = ITEM_KEYS
        .get()
        .and_then(|k| k.get(id.as_str()))
        .ok_or(AttachmentError::Decode)?;
    let mut stack = ItemStack::of(*key);
    match saved.get(&"components".into()) {
        Some(Tag::Compound(patch)) => stack
            .set_components(patch.clone())
            .map_err(|_| AttachmentError::Decode)?,
        None => {}
        _ => return Err(AttachmentError::Decode),
    }
    Ok(Some(Arc::new(Boxed::new(saved.clone(), stack))))
}

const BOX_CODEC: AttachmentCodec<Option<Arc<Boxed>>> = AttachmentCodec {
    encode: encode_box,
    decode: |saved, cx| decode_box(&nested::unpacked(saved), cx),
};

const BOX_SYNC_CODEC: AttachmentSyncCodec<Option<Arc<Boxed>>> = AttachmentSyncCodec {
    encode: |b, _, _initial| Ok(b.as_ref().map(|b| b.shown().clone())),
    decode: decode_box,
};

/// Its health is saved (`LivingEntity`'s `Health`); the insertion delay starts over.
const STATE_CODEC: AttachmentCodec<State> = AttachmentCodec {
    encode: |s, _| {
        Ok(Some(Compound::from([(
            "Health".into(),
            Tag::Float(s.body.health.to_bits()),
        )])))
    },
    decode: |saved, _| {
        let Some(Tag::Float(h)) = saved.get(&"Health".into()) else {
            return Err(AttachmentError::Decode);
        };
        let health = f32::from_bits(*h);
        if !health.is_finite() {
            return Err(AttachmentError::Decode);
        }
        Ok(State {
            body: pe::Body {
                health,
                ..pe::Body::default()
            },
            ..State::default()
        })
    },
};

/// `AllEntityTypes.PACKAGE` (`sized(1, 1)`, tracked 10 chunks, every 3 ticks), its data, its
/// parts and the package items' parts.
pub fn register(r: &mut dyn Registrar) {
    let _ = ITEM_PARTICLE.set(r.particle_key("minecraft:item"));
    let keys: HashMap<&'static str, ItemKey> = package::STYLES
        .iter()
        .map(|s| (s.item, r.item_key(s.item)))
        .collect();
    for key in keys.values() {
        r.item_part(*key, PackageItem);
    }
    let _ = ITEM_KEYS.set(keys);
    let _ = TAGS.set(Tags {
        bypasses_invulnerability: r.tag_key("minecraft:bypasses_invulnerability").typed(),
        is_fall: r.tag_key("minecraft:is_fall").typed(),
        is_explosion: r.tag_key("minecraft:is_explosion").typed(),
        is_fire: r.tag_key("minecraft:is_fire").typed(),
    });
    match r.declare_general_entity(
        "package",
        GeneralEntityCategory::Misc,
        pe::TYPE_SIZE,
        pe::TYPE_SIZE,
        Some(pe::PASSENGER_POINT),
        GeneralSavePolicy::Save,
        true,
        true,
        false,
        None,
        10,
        3,
        1,
        &[],
    ) {
        Ok(key) => {
            let _ = TYPE.set(key);
        }
        Err(e) => crate::create_log!("[create] the package entity type was refused: {e:?}"),
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:package_box", no_box)
            .serialize(BOX_CODEC)
            .sync(BOX_SYNC_CODEC),
    ) {
        Ok(key) => *BOX.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring the package's box: {e:?}"),
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:package_state", State::default).serialize(STATE_CODEC),
    ) {
        Ok(key) => *STATE.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring the package's state: {e:?}"),
    }
    r.entity_part(KIND, Package);
}

pub fn entity_renderers(renderers: &mut dyn crate::platform::EntityRenderers) {
    renderers.register(KIND.to_owned(), Arc::new(Package));
}

/// Whether `e` is a package entity.
pub fn is_package(host: &dyn Host, e: EntityRef) -> bool {
    TYPE.get().is_some_and(|t| e.kind(host) == Some(*t))
}

/// The box the package `e` holds (`ItemHelper.fromItemEntity`).
pub fn box_of(host: &mut dyn Host, e: EntityRef) -> Option<ItemStack> {
    issued(&BOX)?
        .get_existing(host, Holder::Entity(e.id()), |b| {
            b.and_then(Option::as_ref).map(|b| b.stack.clone())
        })
        .ok()
        .flatten()
}

fn state_of(host: &mut dyn Host, e: EntityRef) -> State {
    issued(&STATE)
        .and_then(|k| k.get(host, Holder::Entity(e.id()), |s| *s).ok())
        .unwrap_or_default()
}

fn set_state(host: &mut dyn Host, e: EntityRef, s: State) {
    if let Some(k) = issued(&STATE) {
        let _ = k.set(host, Holder::Entity(e.id()), s);
    }
}

/// A package of `stack` at `at` in `level`, moving at `velocity`, turned to `yaw` (a random turn,
/// as its constructor's, for None), thrown by `tossed_by`.
pub fn spawn(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    at: [f64; 3],
    stack: ItemStack,
    velocity: [f64; 3],
    yaw: Option<f32>,
    tossed_by: Option<u128>,
) -> Option<EntityRef> {
    let (Some(box_key), Some(state_key)) = (issued(&BOX), issued(&STATE)) else {
        return None;
    };
    let saved = stack.to_nbt(&*host)?;
    let yaw = match yaw {
        Some(y) => y,
        None => level.with_random(host, |r| r.next_float()).unwrap_or(0.0) * 360.0,
    };
    let boxed = Some(Arc::new(Boxed::new(saved, stack)));
    let e = host
        .transaction(|host, _| {
            let mut spawn = EntitySpawn::new(SpawnBody::General);
            spawn.velocity = velocity;
            spawn.rotation = Some([yaw, 0.0]);
            let Some(e) = level.spawn_entity(host, KIND, at, &spawn) else {
                return Ok::<_, AttachmentError>(None);
            };
            let holder = Holder::Entity(e.id());
            box_key.set(host, holder, boxed)?;
            state_key.set(
                host,
                holder,
                State {
                    tossed_by,
                    filed: Some(section(at)),
                    ..State::default()
                },
            )?;
            Ok(Some(e))
        })
        .ok()
        .flatten()?;
    // Stale when a mod kept it out. Within the level's tick it joins only after it, so
    // `added_to_level` is no answer.
    e.position(&*host).map(|_| e)
}

/// `PackageEntity.fromItemStack`: a package set down at `at`, still.
pub fn set_down(lv: &mut ServerLevel<'_>, at: [f64; 3], stack: ItemStack) {
    if spawn(
        &mut *lv.host,
        lv.level,
        at,
        stack.clone(),
        [0.0; 3],
        None,
        None,
    )
    .is_none()
    {
        let _ = lv
            .level
            .spawn_item(&mut *lv.host, at[0], at[1], at[2], stack, 10);
    }
}

fn random(host: &mut dyn ServerHost, level: crate::platform::LevelRef) -> f32 {
    level.with_random(host, |r| r.next_float()).unwrap_or(0.5)
}

fn play(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    at: [f64; 3],
    id: &str,
    source: SoundSource,
    volume: f32,
    pitch: f32,
) {
    let _ = level.play_sound(host, id, at, source, volume, pitch, None);
}

/// `AllSoundEvents.PACKAGE_POP.playOnServer` at the block `pos`.
fn pop_sound(host: &mut dyn ServerHost, level: crate::platform::LevelRef, pos: [i32; 3]) {
    let at = pos.map(|v| f64::from(v) + 0.5);
    play(
        host,
        level,
        at,
        "minecraft:block.chiseled_bookshelf.break",
        SoundSource::Blocks,
        0.75,
        1.0,
    );
    play(
        host,
        level,
        at,
        "minecraft:block.wool.break",
        SoundSource::Blocks,
        0.25,
        1.15,
    );
}

fn block_pos(at: [f64; 3]) -> [i32; 3] {
    at.map(|v| v.floor() as i32)
}

/// The box of the package `e` as Create sizes it: its style's (`getDefaultDimensions`).
fn body_of(host: &mut dyn Host, e: EntityRef) -> Option<Aabb> {
    let stack = box_of(host, e)?;
    let at = e.position(&*host)?;
    Some(pe::body_box(at, pe::size(&body::item_id(&*host, &stack))))
}

struct Package;

#[crate::platform::sunrise_part]
impl EntityPart for Package {
    /// `PackageEntity.tick`.
    fn general_entity_tick(&self, event: &mut GeneralEntityTickEvent<'_>) {
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        tick(event.subject.host(), e);
    }

    /// `PackageEntity.hurt`.
    fn general_entity_hurt(&self, event: &mut GeneralEntityHurtEvent<'_>) {
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        let source = (
            event.source.damage_type.to_owned(),
            event.source.direct,
            event.source.causing,
        );
        event.accepted = hurt(event.subject.host(), e, &source.0, source.1, source.2);
    }
}

/// `hurt(source, amount)`: what the ladder says, done.
fn hurt(
    host: &mut dyn ServerHost,
    e: EntityRef,
    damage_type: &str,
    direct: i32,
    causing: i32,
) -> bool {
    let Some(tags) = TAGS.get() else {
        return false;
    };
    let Some(stack) = box_of(host, e) else {
        return false;
    };
    let in_tag = |host: &dyn ServerHost, tag: TagKey<DamageTypeKey>| {
        host.tags().damage_type_in_tag(damage_type, tag) == Some(true)
    };
    let is_fire = in_tag(&*host, tags.is_fire);
    let entity = |id: i32| (id != 0).then(|| host.entity(id as u32)).flatten();
    let piercing_arrow = entity(direct)
        .and_then(|d| host.projectile(d))
        .is_some_and(|p| p.pierce_level(&*host).is_ok_and(|l| l > 0));
    let player_may_not_build = entity(causing)
        .and_then(|c| {
            host.players()
                .server_players()
                .into_iter()
                .find(|p| p.entity() == c)
        })
        .is_some_and(|p| p.may_build(&*host) == Some(false));
    let mut state = state_of(host, e);
    let hit = Hit {
        bypasses_invulnerability: in_tag(&*host, tags.bypasses_invulnerability),
        box_resists: is_fire && fire_resistant(&stack),
        in_wall: damage_type == "minecraft:in_wall",
        is_fall: in_tag(&*host, tags.is_fall),
        is_explosion: in_tag(&*host, tags.is_explosion),
        is_fire,
        passenger: e.is_passenger(&*host) == Some(true),
        on_fire: e.is_on_fire(&*host) == Some(true),
        piercing_arrow,
        player_may_not_build,
    };
    match pe::hurt(hit, state.body.insertion_delay) {
        Hurt::Refused => false,
        Hurt::Removed => {
            e.remove(host, RemovalReason::Killed);
            false
        }
        Hurt::Destroyed { accepted } => {
            destroy(host, e, &stack);
            e.remove(host, RemovalReason::Killed);
            accepted
        }
        Hurt::Ignited => {
            let _ = e.set_remaining_fire_ticks(host, pe::FIRE_TICKS);
            false
        }
        Hurt::Burnt => {
            if state.body.take_damage(pe::FIRE_DAMAGE) {
                destroy(host, e, &stack);
                e.remove(host, RemovalReason::Killed);
            } else {
                set_state(host, e, state);
            }
            false
        }
    }
}

/// `DataComponents.FIRE_RESISTANT` (vanilla's damage resistance to `#minecraft:is_fire`): the box
/// can't be hurt by fire (`Item.canBeHurtBy`) and never burns (`fireImmune`).
fn fire_resistant(stack: &ItemStack) -> bool {
    let types = stack.components().and_then(|c| {
        c.as_nbt()
            .get(&"minecraft:damage_resistant".into())
            .cloned()
    });
    match types {
        Some(Tag::Compound(c)) => matches!(
            c.get(&"types".into()),
            Some(Tag::String(t)) if t.to_string_lossy() == "#minecraft:is_fire"
        ),
        _ => false,
    }
}

/// `destroy`: a crumb of the box where it was (`PackageDestroyPacket`), the pop, and its
/// contents dropped where it stood (`dropAllDeathLoot`).
fn destroy(host: &mut dyn ServerHost, e: EntityRef, stack: &ItemStack) {
    let (Some(level), Some(at)) = (e.level(&*host), e.position(&*host)) else {
        return;
    };
    if let Some(key) = ITEM_PARTICLE.get() {
        let b = pe::body_box(at, pe::size(&body::item_id(&*host, stack)));
        let centre: [f64; 3] = std::array::from_fn(|i| (b[i] + b[i + 3]) / 2.0);
        let draws: [f32; 3] = std::array::from_fn(|_| random(host, level));
        let (from, motion) = pe::crumb(centre, draws);
        let options = ParticleOptions::item_stack(*key, looks_of(&*host, stack));
        let _ = level.send_particles(host, &options, None, from, motion, 1.0, 0);
    }
    pop_sound(host, level, block_pos(at));
    for content in body::contents(&*host, stack).into_iter().flatten() {
        if let Some(content) = hatch(host, level, block_pos(at), content) {
            let _ = level.spawn_item(host, at[0], at[1], at[2], content, 0);
        }
    }
}

/// A spawn egg's own data: the stack's `minecraft:entity_data` and `minecraft:custom_name`.
struct Egg {
    kind: String,
    data: Option<Compound>,
    name: Option<Tag>,
}

/// `SpawnEggItem.getType`: the mob a spawn egg makes, from the stack's own `minecraft:entity_data`,
/// else its item's; with what `EntityType.spawn` gives the mob from the stack. None for an item
/// that isn't an egg.
fn egg(host: &dyn Host, stack: &ItemStack) -> Option<Egg> {
    let id = |data: &Compound| match data.get(&"id".into()) {
        Some(Tag::String(id)) => Some(id.to_string_lossy()),
        _ => None,
    };
    let Tag::Compound(default) =
        host.item_default_component(stack.item(), "minecraft:entity_data")?
    else {
        return None;
    };
    let own = stack.components().map(|c| c.as_nbt().clone());
    let field = |key: &str| own.as_ref().and_then(|c| c.get(&key.into()).cloned());
    let data = match field("minecraft:entity_data") {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    let kind = data.as_ref().and_then(id).or_else(|| id(&default))?;
    Some(Egg {
        kind,
        data,
        name: field("minecraft:custom_name"),
    })
}

/// Whether `stack` is a spawn egg.
pub(crate) fn is_egg(host: &dyn Host, stack: &ItemStack) -> bool {
    egg(host, stack).is_some()
}

/// `EntityType.spawn(level, stack, ..., reason)`: the mob of the spawn egg `stack` at the bottom
/// middle of `pos`, named as the stack is (`appendCustomNameConfig`) and given its data
/// (`updateCustomEntityTag`).
pub(crate) fn spawn_from_egg(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
    reason: crate::platform::SpawnReason,
    stack: &ItemStack,
) -> Option<EntityRef> {
    let egg = egg(&*host, stack)?;
    let at = [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]),
        f64::from(pos[2]) + 0.5,
    ];
    let mob = level.spawn_mob(host, &egg.kind, at, reason)?;
    if let Some(name) = egg.name.and_then(|t| host.text_from_nbt(&t).ok().flatten()) {
        let _ = mob.set_custom_name(host, Some(name));
    }
    if let Some(mut data) = egg.data {
        data.remove(&"id".into());
        data.remove(&"UUID".into());
        if !data.is_empty() {
            mob.merge_nbt(host, data);
        }
    }
    Some(mob)
}

/// A spawn egg let out of a box makes its mob; any other stack stays. What is left of the stack.
fn hatch(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
    stack: ItemStack,
) -> Option<ItemStack> {
    let reason = crate::platform::SpawnReason::SpawnItemUse;
    match spawn_from_egg(host, level, pos, reason, &stack) {
        Some(_) => stack.shrink(1),
        None => Some(stack),
    }
}

/// `PackageEntity.tick` with `LivingEntity.tick`'s parts that move it: the insertion delay
/// counts back up; in a wall it is hurt; it falls and slides (`travel`), stands on packages
/// below it, nudges and is nudged (`pushEntities`); blocks it lands on and is in take it or
/// pop it; a box that is no package is dropped.
fn tick(host: &mut dyn ServerHost, e: EntityRef) {
    let Some(from) = e.position(&*host) else {
        return;
    };
    tick_body(host, e);
    if !e.added_to_level(&*host) {
        return;
    }
    if e.is_passenger(&*host) == Some(true) {
        // A teleport would take it off its seat; where its vehicle leaves it is filed again once
        // it is off.
        let mut s = state_of(host, e);
        if s.filed.take().is_some() {
            set_state(host, e, s);
        }
    } else {
        refile(host, e, from);
    }
}

fn tick_body(host: &mut dyn ServerHost, e: EntityRef) {
    let Some(stack) = box_of(host, e) else {
        e.discard(host);
        return;
    };
    let item = body::item_id(&*host, &stack);
    if !package::is_package(&item) {
        e.discard(host);
        return;
    }
    let was = state_of(host, e);
    let mut state = was;
    state.body.tick();
    if state != was {
        set_state(host, e, state);
    }
    let size = pe::size(&item);
    if fire_resistant(&stack) && e.is_on_fire(&*host) == Some(true) {
        let _ = e.clear_fire(host);
    }
    let Some(level) = e.level(&*host) else {
        return;
    };
    let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    // `Entity.baseTick`'s `lavaHurt`, unless the box is fire resistant (`fireImmune`).
    if e.is_in_lava(&*host) == Some(true) && !fire_resistant(&stack) {
        let ticks = e.fire_ticks(&*host).unwrap_or(0);
        let _ = e.set_remaining_fire_ticks(host, pe::lava_fire(ticks));
        let _ = e.hurt(host, "minecraft:lava", pe::LAVA_DAMAGE, None, None);
        if !e.added_to_level(&*host) {
            return;
        }
    }
    if in_wall(&*host, level, e, size) {
        let _ = e.hurt(host, "minecraft:in_wall", 1.0, None, None);
        if !e.added_to_level(&*host) {
            return;
        }
    }
    let riding = e.is_passenger(&*host) == Some(true);
    let landed = if riding {
        None
    } else {
        travel(host, level, e, size)
    };
    if !e.added_to_level(&*host) {
        return;
    }
    push(host, level, e, size);
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    if let Some(on) = landed {
        fell_on(&mut lv, e, on, &stack);
    }
    if e.added_to_level(&*lv.host) {
        inside(&mut lv, e, size, &stack);
    }
}

/// `Entity.isInWall`: a block that suffocates meets a thin box at its eyes (its width × 0.8).
fn in_wall(
    host: &dyn ServerHost,
    level: crate::platform::LevelRef,
    e: EntityRef,
    size: [f32; 2],
) -> bool {
    if e.no_physics(host) == Some(true) {
        return false;
    }
    let Some(at) = e.position(host) else {
        return false;
    };
    let b = pe::eye_box(at, size);
    let lo = block_pos([b[0], b[1], b[2]]);
    let hi = block_pos([b[3], b[4], b[5]]);
    for x in lo[0]..=hi[0] {
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                let pos = [x, y, z];
                let Some(state) = level.block_state(host, pos) else {
                    continue;
                };
                if level.state_is_suffocating(host, state, pos) != Some(true) {
                    continue;
                }
                let mut hit = false;
                let _ = level.visit_block_collision(host, pos, &mut |s| {
                    let s = [
                        s[0] + f64::from(x),
                        s[1] + f64::from(y),
                        s[2] + f64::from(z),
                        s[3] + f64::from(x),
                        s[4] + f64::from(y),
                        s[5] + f64::from(z),
                    ];
                    hit = overlaps(&s, &b);
                    if hit {
                        std::ops::ControlFlow::Break(())
                    } else {
                        std::ops::ControlFlow::Continue(())
                    }
                });
                if hit {
                    return true;
                }
            }
        }
    }
    false
}

/// Other packages' boxes around `me` that it stands on (`canCollideWith`), each its style's.
fn packages_under(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    e: EntityRef,
    me: &Aabb,
    reach: [f64; 3],
) -> Vec<Aabb> {
    let lo = [0, 1, 2].map(|i| me[i] + reach[i].min(0.0) - 1.0e-7);
    let hi = [0, 1, 2].map(|i| me[i + 3] + reach[i].max(0.0) + 1.0e-7);
    let mut near = Vec::new();
    let _ = level.visit_entities_in(&*host, lo, hi, &mut |o| {
        if o != e && is_package(&*host, o) {
            near.push(o);
        }
        std::ops::ControlFlow::Continue(())
    });
    near.into_iter()
        .filter_map(|o| body_of(host, o))
        .filter(|other| pe::stands_on(me, other))
        .collect()
}

fn section(at: [f64; 3]) -> [i32; 3] {
    block_pos(at).map(|v| v >> 4)
}

/// `move_by` and `set_pos` leave a general row in the entity section it is filed under, where
/// the level's searches no longer find it once it leaves. A teleport files it under the one it is
/// in, but only one that changes its position: so, once it has crossed, it is set back where the
/// tick found it and teleported to where it is. With no section known (loaded, or just off a
/// seat that carried it) it is filed again the same way.
fn refile(host: &mut dyn ServerHost, e: EntityRef, from: [f64; 3]) {
    let Some(at) = e.position(&*host) else {
        return;
    };
    let mut s = state_of(host, e);
    let now = section(at);
    if s.filed == Some(now) {
        return;
    }
    let back = if from == at {
        [at[0], at[1] + 1.0e-4, at[2]]
    } else {
        from
    };
    let _ = e.set_pos(host, back);
    if e.teleport_to(host, at, None) {
        s.filed = Some(now);
        set_state(host, e, s);
    } else {
        let _ = e.set_pos(host, at);
    }
}

/// `LivingEntity.aiStep` / `travel` in air: it moves by its velocity, stopped by blocks and the
/// packages it stands on, then falls and drags. The block it came down on, when it did.
fn travel(
    host: &mut dyn ServerHost,
    level: crate::platform::LevelRef,
    e: EntityRef,
    size: [f32; 2],
) -> Option<[i32; 3]> {
    let (Some(at), Some(v)) = (e.position(&*host), e.delta_movement(&*host)) else {
        return None;
    };
    let wanted = pe::travel::settle(v);
    let me = pe::body_box(at, size);
    let under = packages_under(host, level, e, &me, wanted);
    let clipped = pe::collide(&me, wanted, &under);
    let fallen = e.fall_distance(&*host).unwrap_or(0.0);
    let made = e
        .move_by(host, clipped, crate::platform::MoveCause::SelfMovement)
        .unwrap_or([0.0; 3]);
    if !e.added_to_level(&*host) {
        return None;
    }
    let mut motion = pe::travel::stopped(wanted, wanted, made);
    let fell = pe::travel::landed(wanted, made);
    if pe::travel::landed(wanted, clipped) {
        let _ = e.set_on_ground(host, true);
    }
    if fell {
        // `Block.updateEntityMovementAfterFallOn`: it stops falling.
        motion[1] = 0.0;
    }
    let at = e.position(&*host).unwrap_or(at);
    let wet = e.is_in_water(&*host) == Some(true);
    if fell && !wet && pe::travel::hard(fallen - made[1]) {
        thud(host, level, e, block_pos([at[0], at[1] - 0.2, at[2]]));
    }
    // `Entity.checkFallDamage` and `updateInWaterStateAndDoFluidPushing`.
    if (fell || wet) && fallen - made[1] > 0.0 {
        let _ = e.reset_fall_distance(host);
    }
    let ground = e.on_ground(&*host) == Some(true);
    // `getBlockPosBelowThatAffectsMyMovement`.
    let below = block_pos([at[0], at[1] - 0.500_001, at[2]]);
    let friction = ground
        .then(|| {
            let state = level.block_state(&*host, below)?;
            level.friction(&*host, below, state, Some(e)).ok().flatten()
        })
        .flatten();
    let next = pe::travel::after_move(
        motion,
        if ground {
            Some(friction.unwrap_or(0.6))
        } else {
            None
        },
    );
    let _ = e.set_delta_movement(host, next);
    // `getOnPosLegacy`: the block a fifth below its feet.
    fell.then(|| block_pos([at[0], at[1] - 0.2, at[2]]))
}

/// `LivingEntity.causeFallDamage`, which hurts no package: its own sound (`getFallSounds`) and
/// that of the block `on` it came down on. Slime takes a fall without a sound.
fn thud(host: &mut dyn ServerHost, level: crate::platform::LevelRef, e: EntityRef, on: [i32; 3]) {
    let ground = level.block_state(&*host, on);
    let named = ground.and_then(|s| host.block_state_string(s));
    if named.as_deref() == Some("minecraft:slime_block") {
        return;
    }
    e.play_sound(host, "minecraft:block.chiseled_bookshelf.fall", 1.0, 1.0);
    if let Some(sound) = ground
        .filter(|_| !named.is_some_and(|n| n.ends_with("air")))
        .and_then(|s| crate::platform::HostBlockStates::block_states(&*host).sound(s))
    {
        let (volume, pitch) = (sound.volume * 0.5, sound.pitch * 0.75);
        e.play_sound(host, sound.fall.as_str(), volume, pitch);
    }
}

/// `LivingEntity.pushEntities` from both sides: the package nudges what it meets
/// (`o.push(this)`), and what it meets pushes it back from its own tick (`this.push(o)` from a
/// living entity or a moving cart, `boat.push(this)` from a boat), or takes it in (a cart's
/// `pushAndPickupEntities`, a boat's tick).
fn push(host: &mut dyn ServerHost, level: crate::platform::LevelRef, e: EntityRef, size: [f32; 2]) {
    let Some(at) = e.position(&*host) else {
        return;
    };
    let me = pe::body_box(at, size);
    let reach = grown(&me, 0.2, 0.0);
    let mut found = Vec::new();
    let _ = level.visit_entities_in(
        &*host,
        [reach[0], reach[1], reach[2]],
        [reach[3], reach[4], reach[5]],
        &mut |o| {
            if o != e {
                found.push(o);
            }
            std::ops::ControlFlow::Continue(())
        },
    );
    for o in found {
        if is_package(&*host, o) {
            match body_of(host, o) {
                Some(b) if overlaps(&b, &me) => meet_package(host, e, at, &me, o, &b),
                _ => {}
            }
            continue;
        }
        if is_spectator(&*host, o) {
            continue;
        }
        let Some([lo, hi]) = o.bounding_box(&*host) else {
            continue;
        };
        let other = [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]];
        if host
            .living(o)
            .is_some_and(|l| l.alive(&*host) == Some(true))
        {
            if overlaps(&other, &me) {
                meet_living(host, e, at, &me, o, &other);
            }
        } else if host.minecart(o).is_some() {
            meet_cart(host, e, at, &me, o, &other);
        } else if let Some(chest) = boat(&*host, o) {
            meet_boat(host, e, at, &me, size, o, &other, chest);
        }
    }
}

/// Another package: each pushes from its own tick, so only `other.push(this)`.
fn meet_package(
    host: &mut dyn ServerHost,
    e: EntityRef,
    at: [f64; 3],
    me: &Aabb,
    o: EntityRef,
    other: &Aabb,
) {
    if pe::pushed_by(true, other, me)
        && apart(&*host, e, o)
        && let Some(op) = o.position(&*host)
        && let Some(n) = pe::nudge(at, op)
    {
        nudge_pair(host, o, e, n);
    }
}

/// A living entity: `o.push(this)` from the package's tick, `this.push(o)` from its own.
fn meet_living(
    host: &mut dyn ServerHost,
    e: EntityRef,
    at: [f64; 3],
    me: &Aabb,
    o: EntityRef,
    other: &Aabb,
) {
    untoss(host, e);
    if !apart(&*host, e, o) {
        return;
    }
    let Some(op) = o.position(&*host) else {
        return;
    };
    if let Some(n) = pe::nudge(at, op) {
        nudge_pair(host, o, e, n);
    }
    pushed_back(host, e, at, me, o, op, other);
}

/// A minecart: `cart.push(this)` (`AbstractMinecart.push`) from the package's tick, and the
/// cart's `pushAndPickupEntities` with the package in its box grown by 0.2 across.
fn meet_cart(
    host: &mut dyn ServerHost,
    e: EntityRef,
    at: [f64; 3],
    me: &Aabb,
    o: EntityRef,
    other: &Aabb,
) {
    let Some(op) = o.position(&*host) else {
        return;
    };
    if overlaps(other, me)
        && e.vehicle(&*host) != Some(o)
        && o.no_physics(&*host) != Some(true)
        && e.no_physics(&*host) != Some(true)
        && let Some((cart, package)) = pe::cart_push(op, at)
    {
        let _ = o.push(host, cart);
        let _ = e.push(host, package);
    }
    if !overlaps(&grown(other, 0.2, 0.0), me) {
        return;
    }
    let rideable = host
        .minecart(o)
        .is_some_and(|m| m.kind(&*host) == Some(MinecartKind::Rideable));
    let speed = o
        .delta_movement(&*host)
        .map_or(0.0, |v| v[0] * v[0] + v[2] * v[2]);
    let carries = o.is_vehicle(&*host) == Some(true);
    let riding = e.is_passenger(&*host) == Some(true);
    match pe::cart_tick(rideable, speed, carries, riding) {
        VehicleAct::Board => {
            let _ = e.start_riding(host, o, false);
        }
        VehicleAct::Push => {
            untoss(host, e);
            if apart(&*host, e, o) {
                pushed_back(host, e, at, me, o, op, other);
            }
        }
        VehicleAct::Nothing => {}
    }
}

/// A boat: `boat.push(this)` from the package's tick, and the boat's tick with the package in
/// its box grown by 0.2 across and shrunk by 0.01 up and down.
#[allow(clippy::too_many_arguments)]
fn meet_boat(
    host: &mut dyn ServerHost,
    e: EntityRef,
    at: [f64; 3],
    me: &Aabb,
    size: [f32; 2],
    o: EntityRef,
    other: &Aabb,
    chest: bool,
) {
    if overlaps(other, me) {
        boat_push(host, e, at, me, o, other);
    }
    if !overlaps(&grown(other, 0.2, -0.01), me) || o.vehicle(&*host) == Some(e) {
        return;
    }
    let steers = o
        .controlling_passenger(&*host)
        .is_some_and(|p| is_player(&*host, p.entity()));
    let passengers = crate::glue::passengers(o, &*host).map_or(usize::MAX, |p| p.len());
    let riding = e.is_passenger(&*host) == Some(true);
    let refused = e.kind(&*host).is_some_and(|k| {
        host.entity_type_in_tag(&k.name(&*host), "minecraft:cannot_be_pushed_onto_boats")
    });
    let act = pe::boat_tick(
        steers,
        passengers,
        pe::boat_seats(chest),
        riding,
        f64::from(size[0]),
        other[3] - other[0],
    );
    if act == VehicleAct::Board && !refused {
        let _ = e.start_riding(host, o, false);
    } else {
        boat_push(host, e, at, me, o, other);
    }
}

/// `AbstractBoat.push(this)`: only a package whose bottom is no higher than the boat's.
fn boat_push(
    host: &mut dyn ServerHost,
    e: EntityRef,
    at: [f64; 3],
    me: &Aabb,
    o: EntityRef,
    other: &Aabb,
) {
    if pe::boat_pushes(me, other)
        && apart(&*host, e, o)
        && let Some(op) = o.position(&*host)
        && let Some(n) = pe::nudge(at, op)
    {
        nudge_pair(host, o, e, n);
    }
}

/// `PackageEntity.push(o)`: only by what stands no higher than the package.
fn pushed_back(
    host: &mut dyn ServerHost,
    e: EntityRef,
    at: [f64; 3],
    me: &Aabb,
    o: EntityRef,
    op: [f64; 3],
    other: &Aabb,
) {
    if pe::pushed_by(false, me, other)
        && let Some(n) = pe::nudge(op, at)
    {
        nudge_pair(host, e, o, n);
    }
}

/// Met by anything but a package, it is no longer its thrower's (`push`: "no nudging").
fn untoss(host: &mut dyn ServerHost, e: EntityRef) {
    let mut s = state_of(host, e);
    if s.tossed_by.take().is_some() {
        set_state(host, e, s);
    }
}

/// `Entity.push(Entity)`'s guard: neither rides with the other nor passes through blocks.
fn apart(host: &dyn ServerHost, e: EntityRef, o: EntityRef) -> bool {
    e.is_passenger_of_same_vehicle(host, o) != Some(true)
        && o.no_physics(host) != Some(true)
        && e.no_physics(host) != Some(true)
}

fn is_player(host: &dyn ServerHost, o: EntityRef) -> bool {
    host.players()
        .server_players()
        .into_iter()
        .any(|p| p.entity() == o)
}

fn is_spectator(host: &dyn ServerHost, o: EntityRef) -> bool {
    host.players()
        .server_players()
        .into_iter()
        .find(|p| p.entity() == o)
        .is_some_and(|p| p.is_spectator(host) == Some(true))
}

/// A boat, and whether it carries a chest (`AbstractChestBoat`): the boats of `minecraft:boat`,
/// and vanilla's chest boats and chest raft by type, which no tag names.
fn boat(host: &dyn ServerHost, o: EntityRef) -> Option<bool> {
    boat_type(host, &o.kind(host)?.name(host))
}

/// The same of an entity type.
pub fn boat_type(host: &dyn Host, name: &str) -> Option<bool> {
    if host.entity_type_in_tag(name, "minecraft:boat") {
        Some(false)
    } else if name
        .strip_prefix("minecraft:")
        .is_some_and(|n| n.ends_with("_chest_boat") || n.ends_with("_chest_raft"))
    {
        Some(true)
    } else {
        None
    }
}

fn grown(b: &Aabb, across: f64, up: f64) -> Aabb {
    [
        b[0] - across,
        b[1] - up,
        b[2] - across,
        b[3] + across,
        b[4] + up,
        b[5] + across,
    ]
}

/// `Entity.push(Entity)` of `b` by `a`: `b` takes `n`, `a` its opposite, each unless it carries
/// a rider.
fn nudge_pair(host: &mut dyn ServerHost, b: EntityRef, a: EntityRef, n: [f64; 3]) {
    if b.is_vehicle(&*host) != Some(true) {
        let _ = b.push(host, n);
    }
    if a.is_vehicle(&*host) != Some(true) {
        let _ = a.push(host, n.map(|v| -v));
    }
}

/// Moves the package where `decreaseInsertionTimer` puts it; true once it may go in.
fn centre(lv: &mut ServerLevel<'_>, e: EntityRef, target: [f64; 3]) -> bool {
    let (Some(at), Some(v), Some([yaw, pitch])) = (
        e.position(&*lv.host),
        e.delta_movement(&*lv.host),
        e.rotation(&*lv.host),
    ) else {
        return false;
    };
    let was = state_of(lv.host, e);
    let mut s = was;
    let c = s.body.center(at, v, yaw, Some(target));
    if s != was {
        set_state(lv.host, e, s);
    }
    let _ = e.set_delta_movement(lv.host, c.motion);
    let _ = e.set_pos(lv.host, c.pos);
    let _ = e.set_rotation(lv.host, c.yaw, pitch);
    c.ready
}

/// Takes a package a block took whole: gone, and its thrower's advancement for a chute.
fn taken(lv: &mut ServerLevel<'_>, e: EntityRef, chute: bool) {
    let thrower = state_of(lv.host, e).tossed_by;
    e.discard(lv.host);
    if chute
        && let Some(uuid) = thrower
        && let Some(player) = lv.host.player(uuid)
    {
        crate::glue::advancements::award(lv.host, player, "package_chute_throw");
    }
}

/// `updateEntityAfterFallOn` of the block it came down on: a belt (`BeltBlock`, the one at its
/// feet or under it), a depot or an ejector (`SharedDepotBlockMethods.onLanded`), a chute
/// (`AbstractChuteBlock`). Each draws it in first. A seat seats it (`SeatBlock`).
fn fell_on(lv: &mut ServerLevel<'_>, e: EntityRef, on: [i32; 3], stack: &ItemStack) {
    let Some(at) = e.position(&*lv.host) else {
        return;
    };
    let own = block_pos(at);
    let kind = |lv: &ServerLevel<'_>, p| crate::glue::logistics::info_at(lv, p).map(|(b, _)| b);
    match kind(lv, on) {
        Some(Block::Belt) => {
            let below = [own[0], own[1] - 1, own[2]];
            if kind(lv, own) == Some(Block::Belt) {
                on_belt(lv, e, own, stack);
            } else if kind(lv, below) == Some(Block::Belt) {
                on_belt(lv, e, below, stack);
            }
        }
        Some(Block::Depot | Block::WeightedEjector) => {
            if centre(lv, e, pe::surface_target(own)) {
                insert_from_above(lv, e, on, at, stack, false);
            }
        }
        Some(Block::Chute | Block::SmartChute) => {
            let above = block_pos([at[0], at[1] + 0.5, at[2]]);
            let chute = [above[0], above[1] - 1, above[2]];
            if kind(lv, chute).is_some_and(|b| matches!(b, Block::Chute | Block::SmartChute))
                && crate::glue::logistics::chute::can_directly_insert(lv, chute)
                && centre(lv, e, pe::chute_target(chute))
            {
                insert_from_above(lv, e, chute, at, stack, true);
            }
        }
        _ if crate::glue::contraptions::seats::is_seat(lv, on) => {
            crate::glue::contraptions::seats::seat_inside(lv, on, e, true);
        }
        _ => {}
    }
}

/// `BeltBlock.entityInside` for a package: not while it rises; drawn to the segment's middle,
/// then onto it unless a tunnel stands over it.
fn on_belt(lv: &mut ServerLevel<'_>, e: EntityRef, belt: [i32; 3], stack: &ItemStack) {
    if e.delta_movement(&*lv.host).is_some_and(|v| v[1] > 0.0) {
        return;
    }
    if !centre(lv, e, pe::surface_target(belt)) {
        return;
    }
    let Some(at) = e.position(&*lv.host) else {
        return;
    };
    insert_from_above(lv, e, belt, at, stack, false);
}

/// What a block takes of a stack landing on it, as for an item: all of a package, or none.
fn insert_from_above(
    lv: &mut ServerLevel<'_>,
    e: EntityRef,
    pos: [i32; 3],
    at: [f64; 3],
    stack: &ItemStack,
    chute: bool,
) {
    let mut left = Some(stack.clone());
    crate::glue::logistics::item_landed(lv, pos, at, &mut left);
    if left.is_none() {
        taken(lv, e, chute);
    }
}

/// The blocks its box is in (`Entity.checkInsideBlocks`): water pops it (`onInsideBlock`), a
/// belt (`BeltBlock.entityInside`) and an inserting funnel (`FunnelBlock.entityInside`) draw it
/// in.
fn inside(lv: &mut ServerLevel<'_>, e: EntityRef, size: [f32; 2], stack: &ItemStack) {
    let Some(at) = e.position(&*lv.host) else {
        return;
    };
    let b = pe::body_box(at, size);
    let lo = block_pos([b[0] + 1.0e-5, b[1] + 1.0e-5, b[2] + 1.0e-5]);
    let hi = block_pos([b[3] - 1.0e-5, b[4] - 1.0e-5, b[5] - 1.0e-5]);
    for x in lo[0]..=hi[0] {
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                if !e.added_to_level(&*lv.host) {
                    return;
                }
                let pos = [x, y, z];
                if in_water(lv, pos) {
                    // `destroy(damageSources().drown())`, then `remove(KILLED)`.
                    destroy(lv.host, e, stack);
                    e.remove(lv.host, RemovalReason::Killed);
                    return;
                }
                match crate::glue::logistics::info_at(lv, pos).map(|(b, _)| b) {
                    Some(Block::Belt) => on_belt(lv, e, pos, stack),
                    Some(Block::AndesiteFunnel | Block::BrassFunnel) => {
                        in_funnel(lv, e, pos, stack)
                    }
                    Some(Block::CrushingWheelController) => {
                        crate::glue::processing::crusher_touched(lv.dim, pos, e.id());
                    }
                    _ => {}
                }
            }
        }
    }
}

/// `Blocks.WATER`, or a block waterlogged.
fn in_water(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    if state.block().name(&*lv.host) == "minecraft:water" {
        return true;
    }
    lv.level.block_property(&*lv.host, pos, "waterlogged") == Some("true")
}

/// `FunnelBlock.entityInside`: an inserting, unpowered funnel takes a package past its opening
/// (an eighth in from its middle) that its filter passes, drawn to its opening first.
fn in_funnel(lv: &mut ServerLevel<'_>, e: EntityRef, pos: [i32; 3], stack: &ItemStack) {
    use crate::glue::logistics::funnel;
    let Some(f) = funnel::funnel_at(lv, pos) else {
        return;
    };
    if f.powered || f.extracting {
        return;
    }
    let Some(at) = e.position(&*lv.host) else {
        return;
    };
    if !create_engine::funnel::past_opening_by(pos, f.facing, at, pe::FUNNEL_INSET) {
        return;
    }
    if funnel::funnel_passes(lv, pos, stack) && !centre(lv, e, pe::funnel_target(pos, f.facing)) {
        return;
    }
    if crate::glue::world::with_world(|w| w.funnel_inv_ready(lv.dim, pos)) != Some(true) {
        return;
    }
    let behind = create_engine::funnel::behind(pos, f.facing);
    let left = crate::glue::logistics::items::insert_item(
        lv,
        behind,
        crate::glue::logistics::items::face(f.facing),
        stack.clone(),
    );
    if left.is_none() {
        crate::glue::logistics::flaps::funnel(lv, pos, true);
        crate::glue::redstone::detectors::funnel_transfer(lv, pos, stack);
        taken(lv, e, false);
    }
}

impl EntityRenderer for Package {
    /// `PackageRenderer.renderBox`: the box's model (`AllPartialModels.PACKAGES`), turned to its
    /// yaw.
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(key) = issued(&BOX) else {
            return Ok(());
        };
        let Some(b) = entity
            .attachments
            .as_ref()
            .and_then(|a| a.get(&key).ok().flatten())
            .and_then(Option::as_ref)
        else {
            return Ok(());
        };
        draw.translate([0.0, 0.5, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], -(entity.yaw + 90.0), [0.0; 3]);
        draw.item(&b.stack, ItemDisplayContext::None, None, entity.id as i32);
        Ok(())
    }
}

/// The most bytes of `minecraft:custom_data` the game reads of an item it is sent, less some for
/// the rest of the item.
const CARRIED_BYTES: usize = (2 << 20) - (64 << 10);

/// Whether `stack` is a package of more data than a client can be told of in an inventory: one
/// holding it is disconnected, and again at each join.
pub(crate) fn too_big(host: &dyn Host, stack: &ItemStack) -> bool {
    let custom = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()));
    custom.is_some_and(|c| {
        package::is_package(&body::item_id(host, stack))
            && c.to_network_bytes()
                .map_or(true, |b| b.len() > CARRIED_BYTES)
    })
}

/// `stack` as clients are sent it to look at, without its megabytes ([`Boxed::shown`]).
fn looks_of(host: &dyn Host, stack: &ItemStack) -> ItemStack {
    let shown = stack.to_nbt(host).and_then(|mut nbt| {
        names::cut(&mut nbt, names::SHOWN_BYTES);
        ItemStack::from_nbt(host, &nbt)
    });
    shown.unwrap_or_else(|| ItemStack::of(stack.item()))
}

/// Says why a [`too_big`] package isn't handed over.
pub(crate) fn tell_too_big(host: &mut dyn ServerHost, player: PlayerRef) {
    let line = Text::translate(crate::glue::lang::PACKAGE_TOO_BIG, Vec::new());
    let _ = player.tell(host, line);
}

/// `PackageEntity.interact`: an empty hand takes the box back.
pub fn interact(host: HostSide, event: &EntityInteractEvent<'_>) -> Option<InteractionResult> {
    if event.kind != KIND || event.stack.is_some() {
        return None;
    }
    let host = match host {
        HostSide::Client(_) => return Some(InteractionResult::Success),
        HostSide::Server(host) => host,
    };
    let e = host.entity(event.entity as u32)?;
    let player = host.players().acting_player()?;
    let stack = box_of(host, e)?;
    if too_big(&*host, &stack) {
        tell_too_big(host, player);
        return Some(InteractionResult::Success);
    }
    let level = e.level(&*host)?;
    let at = e.position(&*host)?;
    if !items::set_held(host, player, event.hand, Some(stack)) {
        return None;
    }
    let pitch = 0.75 + random(host, level);
    play(
        host,
        level,
        block_pos(at).map(|v| f64::from(v) + 0.5),
        "minecraft:entity.item.pickup",
        SoundSource::Players,
        0.2,
        pitch,
    );
    e.remove(host, RemovalReason::Discarded);
    Some(InteractionResult::Success)
}

/// The package items (`PackageItem`).
struct PackageItem;

#[crate::platform::sunrise_part]
impl ItemPart for PackageItem {
    /// `getUseDuration`: 72000, as a bow's.
    fn use_duration(&self, _host: &dyn Host, event: &mut UseDurationEvent<'_>) {
        event.duration = 72000;
    }

    /// `getUseAnimation`: a bow's.
    fn use_animation(&self, _host: &dyn Host, event: &mut UseAnimationEvent<'_>) {
        *event.animation = UseAnimation::Bow;
    }

    /// `use`: sneaking opens it; else the throw is drawn (`startUsingItem`).
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                if !items::sneaking(&*host, player) {
                    return None;
                }
                open_particles(host, player, event.stack);
                Some(InteractionResult::Success)
            }
            HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                if !items::sneaking(&*host, player) {
                    return None;
                }
                open(host, player, event.hand, event.stack);
                Some(InteractionResult::Success)
            }
        }
    }

    /// `useOn`: sneaking opens it; else it is set down against the face clicked, unless a package
    /// is already there.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let face = dir_of(event.face)?;
        let click = event.hit.point;
        match host {
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                if items::sneaking(&*host, player) {
                    open_particles(host, player, event.stack);
                    return Some(InteractionResult::Success);
                }
                let item = event.stack.item().name(&*host);
                let (_, scan) = pe::placed(&item, click, face)?;
                let level = host.level(host.dimension())?;
                (!package_in(host, level, scan)).then_some(InteractionResult::Success)
            }
            HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                if items::sneaking(&*host, player) {
                    open(host, player, event.hand, event.stack);
                    return Some(InteractionResult::Success);
                }
                let item = body::item_id(&*host, event.stack);
                let (point, scan) = pe::placed(&item, click, face)?;
                let level = player.entity().level(&*host)?;
                if package_in(host, level, scan) {
                    return None;
                }
                let one = body::with_count(event.stack, 1)?;
                spawn(host, level, point, one, [0.0; 3], None, None)?;
                let _ = items::use_one(host, player, event.hand);
                Some(InteractionResult::Success)
            }
        }
    }

    /// `releaseUsing`: thrown as far as it was drawn, from the middle of the thrower.
    fn release_using(&self, host: HostSide, event: &mut ReleaseUsingEvent<'_>) {
        let HostSide::Server(host) = host else {
            return;
        };
        let Some(id) = event.entity else {
            return;
        };
        let Some(player) = host
            .players()
            .server_players()
            .into_iter()
            .find(|p| p.entity().id() as i64 == i64::from(id))
        else {
            return;
        };
        let held = 72000 - event.time_left;
        if held < 0 {
            return;
        }
        let strength = pe::throw_strength(held);
        let e = player.entity();
        let (Some(feet), Some([lo, hi]), Some(look), Some(level)) = (
            e.position(&*host),
            e.bounding_box(&*host),
            e.view_vector(&*host),
            e.level(&*host),
        ) else {
            return;
        };
        let Some((from, motion)) = pe::thrown(feet, hi[1] - lo[1], look, strength) else {
            return;
        };
        play(
            host,
            level,
            feet,
            "minecraft:entity.snowball.throw",
            SoundSource::Neutral,
            0.5,
            0.5,
        );
        let copy = event.stack.clone();
        if !items::creative(&*host, player) {
            let hand = [Hand::Main, Hand::Off].into_iter().find(|h| {
                items::held(&*host, player, *h).is_some_and(|s| s.same_item(event.stack))
            });
            if let Some(hand) = hand {
                let _ = items::shrink_held(host, player, hand, 1);
            }
        }
        let _ = spawn(host, level, from, copy, motion, None, Some(player.uuid()));
    }

    /// `hasCustomEntity` / `createEntity`: a dropped package item becomes a package
    /// (`fromDroppedItem`), half as fast again, turned square in a chute. `/give`'s display item
    /// (pickup delay 32767, `verifyInitialEntity`) stays an item.
    fn on_entity_item_update(
        &self,
        event: &mut OnEntityItemUpdateEvent<'_>,
    ) -> crate::platform::Flow {
        let Some((item, at, v, delay)) = event.subject.with_view(|v| {
            (
                v.handle(),
                v.position(),
                v.delta_movement(),
                v.pickup_delay(),
            )
        }) else {
            return crate::platform::Flow::Continue;
        };
        if delay == 32767 {
            return crate::platform::Flow::Continue;
        }
        let host = event.subject.host();
        let Some(stack) = item.stack(&*host) else {
            return crate::platform::Flow::Continue;
        };
        let Some(level) = item.entity().level(&*host) else {
            return crate::platform::Flow::Continue;
        };
        let chute_pos = block_pos([at[0], at[1] + 0.5, at[2]]);
        let chute = level.block_state(&*host, chute_pos).is_some_and(|s| {
            matches!(
                s.block().name(&*host).as_str(),
                "create:chute" | "create:smart_chute"
            )
        });
        let yaw = pe::dropped_yaw(random(host, level) * 360.0, chute);
        if spawn(
            host,
            level,
            at,
            stack,
            pe::dropped_motion(v),
            Some(yaw),
            None,
        )
        .is_none()
        {
            return crate::platform::Flow::Continue;
        }
        item.entity().discard(host);
        crate::platform::Flow::Cancel
    }
}

fn dir_of(face: [i32; 3]) -> Option<Dir> {
    Dir::ALL.into_iter().find(|d| d.offset() == face)
}

/// Whether a package entity is in the box `scan` (`getEntities(PACKAGE, scanBB)`), by its style's
/// box.
fn package_in(host: &mut dyn Host, level: crate::platform::LevelRef, scan: Aabb) -> bool {
    let mut near = Vec::new();
    let _ = level.visit_entities_in(
        &*host,
        [scan[0], scan[1], scan[2]],
        [scan[3], scan[4], scan[5]],
        &mut |o| {
            if is_package(&*host, o) {
                near.push(o);
            }
            std::ops::ControlFlow::Continue(())
        },
    );
    near.into_iter()
        .any(|o| body_of(host, o).is_some_and(|b| overlaps(&b, &scan)))
}

thread_local! {
    static OPEN_RNG: std::cell::RefCell<create_engine::processing::Rng> =
        std::cell::RefCell::new(create_engine::processing::Rng::new(0x0BE7_B0C5));
}

/// `PackageItem.open` on the client: ten crumbs of the box burst half a block before the player's
/// middle.
fn open_particles(
    host: &mut dyn crate::platform::ClientHost,
    player: PlayerRef,
    stack: &ItemStack,
) {
    let Some(options) = host.item_particle_options(stack) else {
        return;
    };
    let e = player.entity();
    let (Some(at), Some([yaw, pitch])) = (e.position(&*host), e.rotation(&*host)) else {
        return;
    };
    let look = create_engine::place::look_angle(yaw, pitch);
    let centre = [
        at[0] + look[0] * 0.5,
        at[1] + 0.5 + look[1] * 0.5,
        at[2] + look[2] * 0.5,
    ];
    for _ in 0..10 {
        let draws: [f32; 3] = OPEN_RNG.with_borrow_mut(|r| std::array::from_fn(|_| r.next_float()));
        let (from, motion) = pe::crumb(centre, draws);
        host.add_particle(&options, from, motion);
    }
}

/// `PackageItem.open`: the box leaves the hand, its contents go into the inventory
/// (`placeItemBackInInventory`), and it pops.
fn open(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand, stack: &ItemStack) {
    let contents = body::contents(&*host, stack);
    let _ = items::set_held(host, player, hand, stack.clone().shrink(1));
    let e = player.entity();
    // A block before the player, on the level of its feet.
    let before = match (e.position(&*host), e.view_vector(&*host)) {
        (Some(at), Some(look)) => {
            let flat = (look[0] * look[0] + look[2] * look[2]).sqrt();
            let step = if flat < 1.0e-4 {
                [0.0; 2]
            } else {
                [look[0] / flat, look[2] / flat]
            };
            Some(block_pos([at[0] + step[0], at[1], at[2] + step[1]]))
        }
        _ => None,
    };
    for s in contents.into_iter().flatten() {
        let s = match (before, e.level(&*host)) {
            (Some(pos), Some(level)) => hatch(host, level, pos, s),
            _ => Some(s),
        };
        if let Some(s) = s {
            items::give_back(host, player, s);
        }
    }
    if let (Some(level), Some(at)) = (e.level(&*host), e.position(&*host)) {
        pop_sound(host, level, block_pos(at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    const BOX: &str = "create:cardboard_package_12x12";

    impl crate::platform::prelude::ItemParticlesClientHost for TestServer {
        fn item_particle_options(&self, stack: &ItemStack) -> Option<ParticleOptions> {
            let layers = vec![stack.item().name(self)];
            Some(ParticleOptions::item(*ITEM_PARTICLE.get()?, layers))
        }
    }

    /// A client draws an item's crumbs only by its sprites: a stack is for a server to send.
    #[test]
    fn who_opens_a_package_sees_ten_crumbs_of_it() {
        use crate::platform::prelude::PlayersHost as _;
        isolated_assembly(
            "glue::packages::entity::tests::who_opens_a_package_sees_ten_crumbs_of_it",
            || {
                let (mut s, _world) = TestServer::with_create(&[], &[BOX]);
                s.join(7);
                s.standing.push((7, [2.5, 65.0, 0.5]));
                let player = s.player(7).unwrap();
                s.rotations = vec![(player.entity(), [0.0, 0.0])];
                let stack = s.stack(BOX, 1);
                open_particles(&mut s, player, &stack);
                assert_eq!(s.thrown.len(), 10);
                for (crumb, _) in &s.thrown {
                    assert_eq!(crumb.item.as_deref(), Some(&[BOX.to_owned()][..]));
                }
            },
        );
    }

    /// A package of nine things of `each` bytes, as it is saved.
    fn saved(each: usize) -> Compound {
        let contents = Tag::List(vec![Tag::ByteArray(vec![7; each]); 9]);
        let custom = Compound::from([
            ("create:package_address".into(), Tag::String("home".into())),
            ("create:package_contents".into(), contents),
        ]);
        let components = Compound::from([
            ("minecraft:custom_data".into(), Tag::Compound(custom)),
            (
                "minecraft:item_model".into(),
                Tag::String("mymod:box".into()),
            ),
        ]);
        Compound::from([
            ("id".into(), Tag::String(BOX.into())),
            ("count".into(), Tag::Int(1)),
            ("components".into(), Tag::Compound(components)),
        ])
    }

    #[test]
    fn clients_are_sent_a_box_without_its_megabytes_of_contents() {
        isolated_assembly(
            "glue::packages::entity::tests::clients_are_sent_a_box_without_its_megabytes_of_contents",
            || {
                let (s, _world) = TestServer::with_create(&[], &[BOX]);
                let saved = saved(1_000_000);
                let boxed = Boxed::new(saved.clone(), s.stack(BOX, 1));
                let bytes = Tag::Compound(boxed.shown().clone()).to_network_bytes();
                assert!(bytes.unwrap().len() <= names::SHOWN_BYTES);
                assert_eq!(boxed.shown().get(&"id".into()), saved.get(&"id".into()));
                let Some(Tag::Compound(shown)) = boxed.shown().get(&"components".into()) else {
                    panic!("its look is kept");
                };
                assert!(shown.contains_key(&"minecraft:item_model".into()));
                assert_eq!(boxed.saved, saved);
                let crumb = looks_of(&s, &ItemStack::from_nbt(&s, &saved).unwrap());
                let bytes = Tag::Compound(crumb.to_nbt(&s).unwrap()).to_network_bytes();
                assert!(bytes.unwrap().len() <= names::SHOWN_BYTES);
            },
        );
    }

    #[test]
    fn a_package_is_saved_with_boxes_in_boxes() {
        use crate::glue::nested::tests::{boxes, is_shallow};
        isolated_assembly(
            "glue::packages::entity::tests::a_package_is_saved_with_boxes_in_boxes",
            || {
                let (s, _world) = TestServer::with_create(&[], &[BOX]);
                let cx = CodecContext::empty();
                let mut data = saved(1);
                let Some(Tag::Compound(parts)) = data.get_mut(&"components".into()) else {
                    panic!();
                };
                parts.insert("held".into(), Tag::Compound(boxes(20)));
                let boxed = Some(Arc::new(Boxed::new(data.clone(), s.stack(BOX, 1))));
                let kept = (BOX_CODEC.encode)(&boxed, &cx).unwrap().unwrap();
                assert!(is_shallow(&kept));
                let back = (BOX_CODEC.decode)(&kept, &cx).unwrap().unwrap();
                assert!(back.saved == data);
            },
        );
    }

    #[test]
    fn a_package_no_client_can_be_told_of_is_too_big_to_carry() {
        isolated_assembly(
            "glue::packages::entity::tests::a_package_no_client_can_be_told_of_is_too_big_to_carry",
            || {
                let (s, _world) = TestServer::with_create(&[], &[BOX]);
                let of = |each| ItemStack::from_nbt(&s, &saved(each)).unwrap();
                assert!(!too_big(&s, &s.stack(BOX, 1)));
                assert!(!too_big(&s, &of(200_000)));
                assert!(too_big(&s, &of(240_000)));
            },
        );
    }
}
