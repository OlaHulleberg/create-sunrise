//! The Crafting Blueprint (`BlueprintEntity`, `BlueprintItem`, `BlueprintRenderer`; the rules are
//! `create_engine::blueprint`'s): a plate of one, four or nine sections hung on a wall, a floor or
//! a ceiling. A `create:crafting_blueprint` row holds its place and its sections, saved, and sent
//! to clients with the two items each section shows. `click` crafts from a section and keeps its
//! menu's result, `screen` is the menu's screen and `overlay` what the player looking at a section
//! needs for it.
//!
//! A general entity has one box for all its type, so the row's is a small one inside the plate and
//! the plate is met here: by the crosshair (`pick`), by projectiles and by other plates. The game
//! leaves out an entity whose box is off screen or, for a small one, a few blocks away; the client
//! keeps its own copy before the camera and draws the plate where it hangs. See `API_GAPS.md`.

pub(crate) mod click;
pub(crate) mod overlay;
pub(crate) mod screen;

use crate::glue::names::Named as _;
use crate::glue::nested;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec,
    AttackEntityEvent, BlockEntityDrawContext, BlockFace, ClientHost, ClientPickEvent,
    CodecContext, Compound, CrosshairTarget, EntityInteractEvent, EntityInteractSpecificEvent,
    EntityPart, EntityRef, EntityRenderState, EntityRenderer, EntitySpawn, EntityTypeKey, Flow,
    GameRuleValue, GeneralEntityCategory, GeneralEntityHurtEvent, GeneralEntityTickEvent,
    GeneralSavePolicy, Holder, Host, HostBlockStates as _, HostSide, HostTransaction as _,
    Identifier, InteractionKey, InteractionKeyMappingTriggeredEvent, InteractionResult,
    ItemDisplayContext, ItemPart, ItemStack, LevelRef, ModelRef, PlayerRef, ProjectileImpactEvent,
    Registrar, RemovalReason, ServerHost, SoundSource, SpawnBody, SupportType, Tag, UseOnEvent,
};
use create_engine::blueprint::{self as bp, ENTITY, Moved, Plate, RESULT, SECOND, SLOTS};
use create_engine::collider::overlaps;
use create_engine::copycat;
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::{Arc, OnceLock, RwLock};

/// The row's box: as thin as the plate.
const BOX: f64 = 1.0 / 16.0;

const MODELS: [&str; 3] = [
    "create:entity/crafting_blueprint_small",
    "create:entity/crafting_blueprint_medium",
    "create:entity/crafting_blueprint_large",
];

static TYPE: OnceLock<EntityTypeKey> = OnceLock::new();
static SHEET: RwLock<Option<AttachmentKey<Option<Arc<Sheet>>>>> = RwLock::new(None);
static BAKED: RwLock<[Option<ModelRef>; 3]> = RwLock::new([None, None, None]);

/// `BlueprintSection.getItems`: nine ingredients, the result shown and the second item.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Section {
    pub items: [Option<ItemStack>; SLOTS],
    /// The result is the recipe's, not the player's own.
    pub inferred: bool,
}

/// A blueprint's data.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub plate: Plate,
    pub sections: Vec<Section>,
}

impl Sheet {
    fn new(plate: Plate) -> Sheet {
        Sheet {
            plate,
            sections: vec![Section::default(); plate.sections()],
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Saved and sent

fn encode_stack(stack: &ItemStack, cx: &CodecContext) -> Option<Compound> {
    let id = cx.item_key_id(stack.item())?;
    Some(super::stack_nbt(stack, id))
}

fn decode_stack(saved: &Compound, cx: &CodecContext) -> Option<ItemStack> {
    let Some(Tag::String(id)) = saved.get(&"id".into()) else {
        return None;
    };
    let key = cx.item_key(&Identifier::parse(&id.to_string_lossy()).ok()?)?;
    let mut stack = ItemStack::of(key);
    if let Some(Tag::Compound(patch)) = saved.get(&"components".into()) {
        stack.set_components(patch.clone()).ok()?;
    }
    if let Some(Tag::Int(n)) = saved.get(&"count".into()) {
        stack.set_count(u32::try_from(*n).ok()?).ok()?;
    }
    Some(stack)
}

fn encode_sheet(
    sheet: Option<&Sheet>,
    stack: impl Fn(&ItemStack) -> Option<Compound>,
) -> Option<Compound> {
    let sheet = sheet?;
    let p = &sheet.plate;
    let dir = |d: Dir| Tag::Byte(d.index() as i8);
    let sections = sheet.sections.iter().map(|s| {
        let items = (0..SLOTS).filter_map(|i| {
            let mut c = stack(s.items[i].as_ref()?)?;
            c.insert("Slot".into(), Tag::Byte(i as i8));
            Some(Tag::Compound(c))
        });
        Tag::compound([
            ("Items", Tag::List(items.collect())),
            ("InferredIcon", Tag::Byte(i8::from(s.inferred))),
        ])
    });
    Some(Compound::from([
        ("Pos".into(), Tag::IntArray(p.pos.to_vec())),
        ("Facing".into(), dir(p.facing)),
        ("Orientation".into(), dir(p.orientation)),
        ("Size".into(), Tag::Int(i32::from(p.size))),
        ("Recipes".into(), Tag::List(sections.collect())),
    ]))
}

/// `Facing`, `Orientation` and `Size`.
fn sides(saved: &Compound) -> Option<(Dir, Dir, u8)> {
    let int = |key: &str| match saved.get(&key.into()) {
        Some(Tag::Byte(n)) => Some(i32::from(*n)),
        Some(Tag::Int(n)) => Some(*n),
        _ => None,
    };
    let dir = |key: &str| int(key).and_then(Dir::from_index);
    let size = u8::try_from(int("Size")?).ok()?;
    Some((dir("Facing")?, dir("Orientation")?, size))
}

fn read_section(
    section: &mut Section,
    saved: &Compound,
    stack: impl Fn(&Compound) -> Option<ItemStack>,
) {
    section.inferred = matches!(saved.get(&"InferredIcon".into()), Some(Tag::Byte(1)));
    let Some(Tag::List(items)) = saved.get(&"Items".into()) else {
        return;
    };
    for item in items {
        let Tag::Compound(item) = item else {
            continue;
        };
        let slot = match item.get(&"Slot".into()) {
            Some(Tag::Byte(slot)) => i32::from(*slot),
            Some(Tag::Int(slot)) => *slot,
            _ => continue,
        };
        let place = usize::try_from(slot).ok();
        if let Some(place) = place.and_then(|s| section.items.get_mut(s)) {
            *place = stack(item);
        }
    }
}

fn decode_sheet(
    saved: &Compound,
    cx: &CodecContext,
) -> Result<Option<Arc<Sheet>>, AttachmentError> {
    let pos = match saved.get(&"Pos".into()) {
        Some(Tag::IntArray(p)) => <[i32; 3]>::try_from(p.as_slice()).ok(),
        _ => None,
    };
    let plate = pos
        .zip(sides(saved))
        .and_then(|(pos, (facing, up, size))| Plate::new(pos, facing, up, size))
        .ok_or(AttachmentError::Decode)?;
    let mut sheet = Sheet::new(plate);
    if let Some(Tag::List(recipes)) = saved.get(&"Recipes".into()) {
        for (section, saved) in sheet.sections.iter_mut().zip(recipes) {
            if let Tag::Compound(saved) = saved {
                read_section(section, saved, |c| decode_stack(c, cx));
            }
        }
    }
    Ok(Some(Arc::new(sheet)))
}

const CODEC: AttachmentCodec<Option<Arc<Sheet>>> = AttachmentCodec {
    encode: |sheet, cx| {
        let sheet = encode_sheet(sheet.as_deref(), |s| encode_stack(s, cx));
        Ok(sheet.map(|s| nested::packed(s, nested::ATTACHED, "a crafting blueprint")))
    },
    decode: |saved, cx| decode_sheet(&nested::unpacked(saved), cx),
};

/// Clients are sent the items without data no picture needs: a schematic made on a client has the
/// sections too.
const SYNC_CODEC: AttachmentSyncCodec<Option<Arc<Sheet>>> = AttachmentSyncCodec {
    encode: |sheet, cx, _initial| {
        Ok(encode_sheet(sheet.as_deref(), |s| {
            use crate::glue::logistics::names;
            let mut c = encode_stack(s, cx)?;
            names::cut(&mut c, names::SHOWN_BYTES);
            Some(c)
        }))
    },
    decode: decode_sheet,
};

/// The blueprints of a level, by entity id, for its clients to find them by: nothing lists a
/// client's general entities (sunrise-org/sunrise#8326).
type Listed = Vec<u32>;

static LISTED: RwLock<Option<AttachmentKey<Listed>>> = RwLock::new(None);

const LISTED_SYNC: AttachmentSyncCodec<Listed> = AttachmentSyncCodec::new(
    |ids, _, _| {
        let ids = ids.iter().map(|id| id.cast_signed()).collect();
        Ok(Some(Compound::from([("Ids".into(), Tag::IntArray(ids))])))
    },
    |saved, _| match saved.get(&"Ids".into()) {
        Some(Tag::IntArray(ids)) => Ok(ids.iter().map(|id| id.cast_unsigned()).collect()),
        _ => Err(AttachmentError::Decode),
    },
);

fn listed() -> Option<AttachmentKey<Listed>> {
    LISTED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A level's blueprints as its clients know them.
struct Told {
    level: LevelRef,
    ids: HashSet<u32>,
    /// Some are new since.
    changed: bool,
}

thread_local! {
    static TOLD: RefCell<Vec<Told>> = const { RefCell::new(Vec::new()) };
}

/// The clients of `level` are told of `e` at the end of the tick, if they were not.
fn list(level: LevelRef, id: u32) {
    TOLD.with_borrow_mut(|t| {
        let at = t.iter().position(|t| t.level == level);
        let at = at.unwrap_or_else(|| {
            t.push(Told {
                level,
                ids: HashSet::new(),
                changed: false,
            });
            t.len() - 1
        });
        t[at].changed |= t[at].ids.insert(id);
    });
}

/// Sends a level's list once for all that are new in it; those gone since are left out then.
pub(super) fn level_tick(host: &mut dyn ServerHost, level: LevelRef) {
    let ids = TOLD.with_borrow_mut(|t| {
        let told = t.iter_mut().find(|t| t.level == level && t.changed)?;
        told.changed = false;
        Some(std::mem::take(&mut told.ids))
    });
    let (Some(mut ids), Some(key)) = (ids, listed()) else {
        return;
    };
    ids.retain(|id| host.entity(*id).is_some_and(|e| is_blueprint(&*host, e)));
    let mut sent: Listed = ids.iter().copied().collect();
    sent.sort_unstable();
    let told = key.set(&mut *host, Holder::Level, sent).is_ok()
        && key.sync_data(&mut *host, Holder::Level).is_ok();
    // Not told, they are new again as they next tick.
    if told {
        TOLD.with_borrow_mut(|t| {
            if let Some(t) = t.iter_mut().find(|t| t.level == level) {
                t.ids = ids;
            }
        });
    }
}

pub(super) fn world_closed() {
    TOLD.take();
}

fn no_sheet() -> Option<Arc<Sheet>> {
    None
}

fn key() -> Option<AttachmentKey<Option<Arc<Sheet>>>> {
    SHEET.read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn is_blueprint(host: &dyn Host, e: EntityRef) -> bool {
    TYPE.get().is_some_and(|t| e.kind(host) == Some(*t))
}

/// The data of the blueprint `e`; a client's has the shown items alone.
pub(crate) fn sheet_of(host: &mut dyn Host, e: EntityRef) -> Option<Arc<Sheet>> {
    key()?
        .get_existing(host, Holder::Entity(e.id()), |s| s.cloned().flatten())
        .ok()
        .flatten()
}

fn write(host: &mut dyn Host, e: EntityRef, sheet: Sheet) -> bool {
    key().is_some_and(|k| {
        k.set(host, Holder::Entity(e.id()), Some(Arc::new(sheet)))
            .is_ok()
    })
}

/// `BlueprintSection.save`.
pub(super) fn save_section(
    host: &mut dyn ServerHost,
    e: EntityRef,
    index: usize,
    section: Section,
) -> bool {
    let Some(sheet) = sheet_of(host, e) else {
        return false;
    };
    let mut sheet = Sheet::clone(&sheet);
    let Some(place) = sheet.sections.get_mut(index) else {
        return false;
    };
    *place = section;
    write(host, e, sheet)
}

// ---------------------------------------------------------------------------------------------
// Schematics

/// The blueprint `e` as a schematic keeps it; none for any other entity.
pub(crate) fn saved(host: &mut dyn ServerHost, e: EntityRef) -> Option<Compound> {
    if !is_blueprint(&*host, e) {
        return None;
    }
    let sheet = sheet_of(host, e)?;
    for_schematic(&sheet, &*host)
}

/// The sheet without its cell, which the schematic's place for the entity tells.
fn for_schematic(sheet: &Sheet, host: &dyn Host) -> Option<Compound> {
    let mut saved = encode_sheet(Some(sheet), |s| s.to_nbt(host))?;
    saved.remove(&"Pos".into());
    Some(saved)
}

/// The blueprints this client has in the box, with their places.
pub(crate) fn client_saved(
    host: &dyn ClientHost,
    min: [i32; 3],
    max: [i32; 3],
) -> Vec<([f64; 3], Compound)> {
    let inside = |at: &[f64; 3]| {
        (0..3).all(|i| at[i] >= f64::from(min[i]) && at[i] < f64::from(max[i]) + 1.0)
    };
    SEEN.with_borrow(|s| {
        let mut all: Vec<&Seen> = s.values().collect();
        all.sort_unstable_by_key(|s| s.entity.id());
        all.into_iter()
            .map(|s| (s.sheet.plate.at(), &s.sheet))
            .filter(|(at, _)| inside(at))
            .filter_map(|(at, s)| Some((at, for_schematic(s, host)?)))
            .collect()
    })
}

/// Puts the blueprint a schematic saved as `saved` at `at`, its sides turned by `turn`: also one
/// Java Create saved, whose sections are in the entity's persistent data.
pub(crate) fn print(
    host: &mut dyn ServerHost,
    level: LevelRef,
    saved: &Compound,
    at: [f64; 3],
    turn: impl Fn(&str) -> String,
) {
    let turned = |d: Dir| copycat::dir_named(&turn(copycat::dir_name(d)));
    let plate = sides(saved)
        .and_then(|(facing, up, size)| Plate::new([0; 3], facing, up, size)?.laid(at, turned));
    let Some(plate) = plate else {
        return;
    };
    let mut sheet = Sheet::new(plate);
    let stack = |c: &Compound| ItemStack::from_nbt(&*host, c);
    match saved.get(&"Recipes".into()) {
        Some(Tag::List(recipes)) => {
            for (section, saved) in sheet.sections.iter_mut().zip(recipes) {
                if let Tag::Compound(saved) = saved {
                    read_section(section, saved, stack);
                }
            }
        }
        _ => {
            let within = |c: Option<&Tag>, key: &str| match c {
                Some(Tag::Compound(c)) => c.get(&key.into()).cloned(),
                _ => None,
            };
            let recipes = within(saved.get(&"NeoForgeData".into()), "Recipes");
            for (i, section) in sheet.sections.iter_mut().enumerate() {
                if let Some(Tag::Compound(s)) = within(recipes.as_ref(), &i.to_string()) {
                    read_section(section, &s, stack);
                    section.inferred =
                        matches!(within(recipes.as_ref(), "InferredIcon"), Some(Tag::Byte(1)));
                }
            }
        }
    }
    spawn(host, level, sheet);
}

// ---------------------------------------------------------------------------------------------
// The world

pub(super) fn register(r: &mut dyn Registrar) {
    // `AllEntityTypes.CRAFTING_BLUEPRINT`: tracked 10 chunks.
    match r.declare_general_entity(
        "crafting_blueprint",
        GeneralEntityCategory::Misc,
        BOX,
        BOX,
        None,
        GeneralSavePolicy::Save,
        true,
        true,
        false,
        None,
        10,
        i32::MAX,
        1,
        &[],
    ) {
        Ok(key) => {
            let _ = TYPE.set(key);
        }
        Err(e) => crate::create_log!("[create] the blueprint entity type was refused: {e:?}"),
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:blueprint", no_sheet)
            .serialize(CODEC)
            .sync(SYNC_CODEC),
    ) {
        Ok(key) => *SHEET.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring the blueprint's data: {e:?}"),
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:blueprints", Listed::new).sync(LISTED_SYNC),
    ) {
        Ok(key) => *LISTED.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring the list of blueprints: {e:?}"),
    }
    r.entity_part(ENTITY, Blueprint);
    let item = r.item_key(ENTITY);
    r.item_part(item, BlueprintItem);
    screen::register(r);
}

/// The blueprints of `level` whose plate may meet the box `b`.
fn near(host: &mut dyn ServerHost, level: LevelRef, b: &[f64; 6]) -> Vec<(EntityRef, Arc<Sheet>)> {
    // A large plate reaches this far from its middle.
    let (lo, hi) = (
        [b[0] - 2.0, b[1] - 2.0, b[2] - 2.0],
        [b[3] + 2.0, b[4] + 2.0, b[5] + 2.0],
    );
    let mut found = Vec::new();
    {
        let h: &dyn Host = &*host;
        let _ = level.visit_entities_in(h, lo, hi, &mut |e| {
            if is_blueprint(h, e) {
                found.push(e);
            }
            ControlFlow::Continue(())
        });
    }
    found
        .into_iter()
        .filter_map(|e| Some((e, sheet_of(host, e)?)))
        .collect()
}

/// The blueprints whose plate is in the block `at`.
pub(crate) fn in_block(host: &mut dyn ServerHost, level: LevelRef, at: [i32; 3]) -> Vec<EntityRef> {
    let [x, y, z] = at.map(f64::from);
    let block = [x, y, z, x + 1.0, y + 1.0, z + 1.0];
    near(host, level, &block)
        .into_iter()
        .filter(|(_, s)| overlaps(&block, &s.plate.bounds()))
        .map(|(e, _)| e)
        .collect()
}

/// `HangingEntity.survives` but for the other hanging entities: nothing solid where it hangs, and
/// a block that holds it behind each section. One that isn't loaded holds it.
fn hangs(host: &dyn Host, level: LevelRef, plate: &Plate) -> bool {
    if level.has_collisions(host, plate.bounds()) == Some(true) {
        return false;
    }
    let states = host.block_states();
    let face = crate::glue::decor::face_of(plate.facing);
    plate.supports().into_iter().all(|pos| {
        let Some(state) = level.block_state(host, pos) else {
            return true;
        };
        let centre = level.block_face_sturdy(host, pos, face, SupportType::Center);
        let diode = || {
            let name = state.block().name(host);
            matches!(&*name, "minecraft:repeater" | "minecraft:comparator")
        };
        centre == Some(true) || states.is_solid(state) == Some(true) || diode()
    })
}

/// Whether `plate` is over a blueprint other than `own`.
fn on_another(
    host: &mut dyn ServerHost,
    level: LevelRef,
    plate: &Plate,
    own: Option<EntityRef>,
) -> bool {
    let b = plate.bounds();
    near(host, level, &b)
        .iter()
        .any(|(e, s)| Some(*e) != own && overlaps(&b, &s.plate.bounds()))
}

/// Whether one of the game's own hanging entities is in the box `b`.
fn hanging_in(host: &dyn Host, level: LevelRef, b: &[f64; 6]) -> bool {
    let mut found = false;
    let _ = level.visit_entities_in(host, [b[0], b[1], b[2]], [b[3], b[4], b[5]], &mut |e| {
        found = matches!(e.is_hanging(host), Ok(Some(true)));
        if found {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    found
}

fn spawn(host: &mut dyn ServerHost, level: LevelRef, sheet: Sheet) -> Option<EntityRef> {
    let key = key()?;
    let plate = sheet.plate;
    let sheet = Arc::new(sheet);
    let e = host
        .transaction(|host, _| {
            let mut spawn = EntitySpawn::new(SpawnBody::General);
            spawn.rotation = Some(plate.rotation());
            let Some(e) = level.spawn_entity(host, ENTITY, plate.at(), &spawn) else {
                return Ok::<_, AttachmentError>(None);
            };
            key.set(host, Holder::Entity(e.id()), Some(sheet))?;
            Ok(Some(e))
        })
        .ok()
        .flatten()?;
    e.position(&*host).map(|_| e)
}

pub(crate) fn rule(host: &dyn Host, level: LevelRef, name: &str) -> bool {
    !matches!(
        level.game_rule(host, name),
        Ok(Some(GameRuleValue::Bool(false)))
    )
}

fn play(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], sound: &str) {
    let _ = level.play_sound(host, sound, at, SoundSource::Neutral, 1.0, 1.0, None);
}

/// The blueprint comes down (`kill`, `dropItem`), by `by`.
fn fall(host: &mut dyn ServerHost, e: EntityRef, by: Option<PlayerRef>) {
    let (Some(level), Some(sheet)) = (e.level(&*host), sheet_of(host, e)) else {
        e.remove(host, RemovalReason::Killed);
        return;
    };
    e.remove(host, RemovalReason::Killed);
    if !rule(&*host, level, "minecraft:entity_drops") {
        return;
    }
    let at = sheet.plate.at();
    play(host, level, at, "minecraft:entity.painting.break");
    if by.is_some_and(|p| super::creative(&*host, p)) {
        return;
    }
    // `HangingEntity.spawnAtLocation`, and below a ceiling, not in it.
    let n = sheet.plate.facing.offset();
    let out = [0, 1, 2].map(|i| at[i] + f64::from(n[i]) * if n[1] < 0 { 0.3 } else { 0.15 });
    if let Some(stack) = crate::glue::packages::body::new_stack(&*host, ENTITY, 1) {
        let _ = level.spawn_item(host, out[0], out[1], out[2], stack, 10);
    }
}

struct Blueprint;

#[crate::platform::sunrise_part]
impl EntityPart for Blueprint {
    /// `HangingEntity.tick` and `move`.
    fn general_entity_tick(&self, event: &mut GeneralEntityTickEvent<'_>) {
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        tick(event.subject.host(), e);
    }

    /// `BlockAttachedEntity.hurtServer`: any hit brings it down, but a mob's where mobs may not
    /// grief.
    fn general_entity_hurt(&self, event: &mut GeneralEntityHurtEvent<'_>) {
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        let causing = event.source.causing;
        let host = event.subject.host();
        let causing = (causing != 0)
            .then(|| host.entity(causing as u32))
            .flatten();
        let mob = causing.is_some_and(|c| host.mob(c).is_some());
        if mob
            && e.level(&*host)
                .is_some_and(|l| !rule(&*host, l, "minecraft:mob_griefing"))
        {
            return;
        }
        let by = causing.and_then(|c| {
            let players = host.players().server_players();
            players.into_iter().find(|p| p.entity() == c)
        });
        fall(host, e, by);
        event.accepted = true;
    }
}

fn tick(host: &mut dyn ServerHost, e: EntityRef) {
    let (Some(at), Some(level)) = (e.position(&*host), e.level(&*host)) else {
        return;
    };
    let Some(sheet) = sheet_of(host, e) else {
        // A summoned one (`readAdditionalSaveData` without `Facing`).
        let pos = at.map(|v| v.floor() as i32);
        if let Some(plate) = Plate::new(pos, Dir::South, Dir::Down, 1)
            && write(host, e, Sheet::new(plate))
        {
            e.teleport_to(host, plate.at(), Some(plate.rotation()));
        }
        return;
    };
    match bp::moved(&sheet.plate, at) {
        Moved::No => {}
        Moved::Pushed => {
            fall(host, e, None);
            return;
        }
        Moved::Put(pos) => {
            let mut sheet = Sheet::clone(&sheet);
            sheet.plate.pos = pos;
            let plate = sheet.plate;
            if write(host, e, sheet) {
                e.teleport_to(host, plate.at(), Some(plate.rotation()));
            }
            return;
        }
    }
    list(level, e.id());
    let now = level.game_time(&*host).unwrap_or(0);
    if (now + i64::from(e.id())) % i64::from(bp::CHECK_TICKS) == 0
        && (!hangs(&*host, level, &sheet.plate) || on_another(host, level, &sheet.plate, Some(e)))
    {
        fall(host, e, None);
    }
}

struct BlueprintItem;

#[crate::platform::sunrise_part]
impl ItemPart for BlueprintItem {
    /// `BlueprintItem.useOn`.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let facing = Dir::from_offset(event.face)?;
        let n = event.face;
        let pos = [0, 1, 2].map(|i| event.pos[i].saturating_add(n[i]));
        let face: BlockFace = crate::glue::decor::face_of(facing);
        let toward = |host: &dyn Host, player: PlayerRef| {
            let [yaw, _] = player.entity().rotation(host)?;
            Some(create_engine::place::horizontal_direction(yaw))
        };
        match host {
            HostSide::Client(host) => {
                let player = host.player(event.player)?;
                if player.may_use_item_at(&*host, pos, face, event.stack) == Some(false) {
                    return Some(InteractionResult::Fail);
                }
                let level = host.level(host.dimension())?;
                let toward = toward(&*host, player)?;
                let placed = Plate::placed(pos, facing, toward, |p| {
                    let b = p.bounds();
                    hangs(&*host, level, p) && !hanging_in(&*host, level, &b) && !drawn_in(&b)
                });
                Some(match placed {
                    Some(_) => InteractionResult::Success,
                    None => InteractionResult::Consume,
                })
            }
            HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                if player.may_use_item_at(&*host, pos, face, event.stack) == Some(false) {
                    return Some(InteractionResult::Fail);
                }
                let level = player.level(&*host)?;
                let toward = toward(&*host, player)?;
                let placed = Plate::placed(pos, facing, toward, |p| {
                    hangs(&*host, level, p)
                        && !hanging_in(&*host, level, &p.bounds())
                        && !on_another(host, level, p, None)
                });
                let Some(plate) = placed else {
                    return Some(InteractionResult::Consume);
                };
                if spawn(host, level, Sheet::new(plate)).is_none() {
                    return Some(InteractionResult::Consume);
                }
                play(host, level, plate.at(), "minecraft:entity.painting.place");
                let _ = super::use_one(host, player, event.hand);
                Some(InteractionResult::Success)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Clicks

/// `skipAttackInteraction`: a player's hit on a section with a result empties the section, any
/// other takes the blueprint down.
pub(super) fn attack(host: &mut dyn ServerHost, event: &AttackEntityEvent<'_>) -> Flow {
    if event.kind != ENTITY {
        return Flow::Continue;
    }
    let (Some(player), Some(e)) = (
        host.players().acting_player(),
        u32::try_from(event.entity)
            .ok()
            .and_then(|id| host.entity(id)),
    ) else {
        return Flow::Continue;
    };
    let Some(sheet) = sheet_of(host, e) else {
        return Flow::Continue;
    };
    let me = player.entity();
    let (Some(eye), Some(look)) = (me.eye_position(&*host), me.view_vector(&*host)) else {
        return Flow::Continue;
    };
    let range = host
        .living(me)
        .and_then(|l| l.attribute_value(&*host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5);
    let range = range
        - if super::creative(&*host, player) {
            0.0
        } else {
            0.5
        };
    let to = [0, 1, 2].map(|i| eye[i] + look[i] * range);
    let Some(hit) = bp::clip(&sheet.plate.bounds(), eye, to) else {
        return Flow::Continue;
    };
    let at = sheet.plate.at();
    let index = sheet.plate.section_at([0, 1, 2].map(|i| hit[i] - at[i]));
    if sheet.sections[index].items[RESULT].is_none() {
        return Flow::Continue;
    }
    save_section(host, e, index, Section::default());
    Flow::Cancel
}

/// The client's and the server's answer to a click on a blueprint: taken, but for a machine's.
pub(super) fn interact(
    host: HostSide,
    event: &EntityInteractEvent<'_>,
) -> Option<InteractionResult> {
    if event.kind != ENTITY {
        return None;
    }
    let fake = match host {
        HostSide::Server(host) => host
            .players()
            .acting_player()
            .is_some_and(|p| crate::glue::is_fake(&*host, p)),
        HostSide::Client(_) => false,
    };
    Some(if fake {
        InteractionResult::Pass
    } else {
        InteractionResult::Success
    })
}

/// `interactAt`, with the point clicked.
pub(crate) fn interact_at(
    host: &mut dyn ServerHost,
    event: &EntityInteractSpecificEvent<'_>,
) -> Flow {
    if event.kind != ENTITY {
        return Flow::Continue;
    }
    let (Some(player), Some(e)) = (
        host.players().acting_player(),
        u32::try_from(event.entity)
            .ok()
            .and_then(|id| host.entity(id)),
    ) else {
        return Flow::Continue;
    };
    if crate::glue::is_fake(&*host, player) {
        return Flow::Continue;
    }
    let Some(sheet) = sheet_of(host, e) else {
        return Flow::Continue;
    };
    let index = sheet.plate.section_at(event.location);
    let wrench = super::wrench::is_wrench_stack(&*host, event.stack);
    if !wrench && sheet.sections[index].items[RESULT].is_some() {
        click::craft(host, player, &sheet.sections[index]);
    } else {
        super::filters::open_blueprint(host, player, e, index);
    }
    Flow::Cancel
}

/// A projectile that flies into a plate's front brings it down as any entity it hits
/// (`HangingEntity.hurt`): the small row's box alone would let most pass to the wall behind.
pub(super) fn projectile_impact(
    host: &mut dyn ServerHost,
    event: &ProjectileImpactEvent<'_>,
) -> Flow {
    if event.entity.is_some() {
        return Flow::Continue;
    }
    let at = event.at;
    let b = [at[0], at[1], at[2], at[0], at[1], at[2]].map(|v| v);
    let grown = [0, 1, 2, 3, 4, 5].map(|i| if i < 3 { b[i] - 1.0e-3 } else { b[i] + 1.0e-3 });
    let Some(shot) = host.entity(event.projectile) else {
        return Flow::Continue;
    };
    let Some(level) = shot.level(&*host) else {
        return Flow::Continue;
    };
    let hit = near(host, level, &grown).into_iter().find(|(_, s)| {
        Dir::from_offset(event.face) == Some(s.plate.facing) && overlaps(&grown, &s.plate.bounds())
    });
    let Some((e, _)) = hit else {
        return Flow::Continue;
    };
    let owner = (event.owner != 0)
        .then(|| host.entity(event.owner))
        .flatten();
    let _ = e.hurt(host, "minecraft:thrown", 0.0, Some(shot), owner);
    Flow::Continue
}

// ---------------------------------------------------------------------------------------------
// The client

/// A blueprint as the client knows it.
struct Seen {
    entity: EntityRef,
    sheet: Arc<Sheet>,
}

thread_local! {
    static SEEN: RefCell<HashMap<u32, Seen>> = RefCell::new(HashMap::new());
}

/// Whether a plate the client knows is in the box `b`.
fn drawn_in(b: &[f64; 6]) -> bool {
    SEEN.with_borrow(|s| s.values().any(|s| overlaps(b, &s.sheet.plate.bounds())))
}

pub(super) fn client_reset() {
    SEEN.take();
    overlay::reset();
}

/// The plates the client has, found anew each tick.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let ids = listed()
        .and_then(|k| k.get_existing(host, Holder::Level, |ids| ids.cloned()).ok())
        .flatten()
        .unwrap_or_default();
    let found: Vec<EntityRef> = ids
        .into_iter()
        .filter_map(|id| host.entity(id))
        .filter(|e| is_blueprint(&*host, *e))
        .collect();
    let seen = found
        .into_iter()
        .filter_map(|entity| {
            let sheet = sheet_of(host, entity)?;
            Some((entity.id(), Seen { entity, sheet }))
        })
        .collect();
    SEEN.set(seen);
    overlay::client_tick(host);
}

/// Before a frame: the client's copies go before the camera, whose view always has them.
pub(super) fn render_frame(host: &mut dyn ClientHost) {
    if SEEN.with_borrow(HashMap::is_empty) {
        return;
    }
    let Some(camera) = host.camera() else {
        return;
    };
    let at = bp::in_view(camera.position, camera.yaw, camera.pitch);
    let all: Vec<EntityRef> = SEEN.with_borrow(|s| s.values().map(|s| s.entity).collect());
    for e in all {
        let _ = e.interpolate_to(host, at, None);
    }
}

/// `GameRenderer.pick` for the plates: the nearest the look meets before anything else.
pub(crate) fn pick(host: &dyn ClientHost, event: &mut ClientPickEvent<'_>) {
    if SEEN.with_borrow(HashMap::is_empty) {
        return;
    }
    let Some(me) = host.local_player().map(|p| p.entity()) else {
        return;
    };
    if host.camera_entity() != Some(me) {
        return;
    }
    let Some([yaw, pitch]) = me.rotation(host) else {
        return;
    };
    let look = create_engine::place::look_angle(yaw, pitch);
    let range = host
        .living(me)
        .and_then(|l| l.attribute_value(host, "minecraft:entity_interaction_range"))
        .unwrap_or(3.0);
    let origin = event.origin;
    let far = |p: [f64; 3]| (0..3).map(|i| (p[i] - origin[i]).powi(2)).sum::<f64>();
    let to = [0, 1, 2].map(|i| origin[i] + look[i] * range);
    let ours = |e: EntityRef| SEEN.with_borrow(|s| s.contains_key(&e.id()));
    if matches!(&*event.result, Some(CrosshairTarget::Entity { entity, .. }) if ours(*entity)) {
        // The row's own box, met as the look turns quickly.
        *event.result = event.block_candidate;
    }
    let limit = match &*event.result {
        Some(CrosshairTarget::Block { hit, .. }) => far(hit.point),
        Some(CrosshairTarget::Entity { point, .. }) => far(*point),
        _ => f64::INFINITY,
    };
    let found = SEEN.with_borrow(|s| {
        s.values()
            .filter_map(|s| {
                let hit = bp::clip(&s.sheet.plate.bounds(), origin, to)?;
                Some((far(hit), hit, s.entity, s.sheet.plate.at()))
            })
            .filter(|h| h.0 < limit)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    });
    let Some((_, hit, entity, at)) = found else {
        return;
    };
    // The point the server is told is measured from where the client has the entity.
    let from = entity.position(host).unwrap_or(at);
    let point = [0, 1, 2].map(|i| from[i] + hit[i] - at[i]);
    *event.result = Some(CrosshairTarget::Entity { entity, point });
}

/// The section under the crosshair.
fn targeted(host: &dyn ClientHost) -> Option<(EntityRef, usize)> {
    let CrosshairTarget::Entity { entity, point } = host.crosshair_target()? else {
        return None;
    };
    let plate = SEEN.with_borrow(|s| s.get(&entity.id()).map(|s| s.sheet.plate))?;
    let from = entity.position(host)?;
    Some((
        entity,
        plate.section_at([0, 1, 2].map(|i| point[i] - from[i])),
    ))
}

pub(super) const CHANNEL: &str = "create:blueprint";
const PICK: u8 = 0;
const LOOK: u8 = 1;

/// `getPickedResult`: the server is asked for the item.
pub(super) fn interaction_key(
    host: &mut dyn ClientHost,
    event: &InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::PickBlock {
        return Flow::Continue;
    }
    let Some((e, _)) = targeted(&*host) else {
        return Flow::Continue;
    };
    let mut out = vec![PICK];
    out.extend(e.id().to_le_bytes());
    crate::glue::net::send_to_server(host, CHANNEL, &out);
    Flow::Cancel
}

/// `canPlayerUse` and the reach of a look: whether `player` is within `more` of the plate's reach.
pub(crate) fn within(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    e: EntityRef,
    more: f64,
) -> bool {
    let me = player.entity();
    if e.level(&*host).is_none() || e.level(&*host) != me.level(&*host) {
        return false;
    }
    let (Some(eye), Some(sheet)) = (me.eye_position(&*host), sheet_of(host, e)) else {
        return false;
    };
    let range = host
        .living(me)
        .and_then(|l| l.attribute_value(&*host, "minecraft:entity_interaction_range"))
        .unwrap_or(3.0);
    let b = sheet.plate.bounds();
    let off: f64 = (0..3)
        .map(|i| (eye[i] - eye[i].clamp(b[i], b[i + 3])).powi(2))
        .sum();
    off < (range + more).powi(2)
}

pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((op, rest)) = data.split_first() else {
        return;
    };
    let Some((id, rest)) = rest.split_first_chunk::<4>() else {
        return;
    };
    let Some(level) = player.level(&*host) else {
        return;
    };
    let e = EntityRef::new(level.epoch(), u32::from_le_bytes(*id));
    if !is_blueprint(&*host, e) || !within(host, player, e, 3.0) {
        return;
    }
    match (*op, rest) {
        (PICK, []) => {
            if let Some(stack) = crate::glue::packages::body::new_stack(&*host, ENTITY, 1) {
                crate::glue::packages::clicks::pick(host, player, stack);
            }
        }
        (LOOK, [section, sneaking]) => {
            overlay::answer(host, player, e, usize::from(*section), *sneaking != 0);
        }
        _ => {}
    }
}

pub(super) fn server_message(host: &dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != CHANNEL {
        return false;
    }
    match data {
        [LOOK, rest @ ..] => overlay::told(host, rest),
        _ => screen::server_message(data),
    }
    true
}

pub(super) fn models_baked(host: &dyn ClientHost) {
    let models = MODELS.map(|id| {
        let model = Identifier::parse(id)
            .ok()
            .and_then(|i| host.render_assets().model(&i).ok());
        if model.is_none() {
            crate::create_log!("[create] the blueprint's model {id} is missing");
        }
        model
    });
    *BAKED.write().unwrap_or_else(|e| e.into_inner()) = models;
}

pub(super) fn standalone_models(models: &mut Vec<String>) {
    models.extend(MODELS.iter().map(|m| (*m).to_owned()));
}

pub(super) fn entity_renderers(renderers: &mut dyn crate::platform::EntityRenderers) {
    renderers.register(ENTITY.to_owned(), Arc::new(Blueprint));
}

/// The plate's small model, for the screen.
fn small_model() -> Option<ModelRef> {
    BAKED.read().unwrap_or_else(|e| e.into_inner())[0]
}

impl EntityRenderer for Blueprint {
    /// `BlueprintRenderer.render`.
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(sheet) = key().and_then(|k| {
            let a = entity.attachments.as_ref()?;
            a.get(&k).ok().flatten().and_then(Clone::clone)
        }) else {
            return Ok(());
        };
        let plate = &sheet.plate;
        let size = plate.size;
        let at = plate.at();
        draw.level_light();
        draw.translate([0, 1, 2].map(|i| (at[i] - entity.position[i]) as f32));
        let [yaw, pitch] = plate.rotation();
        draw.rotate_about([0.0, 1.0, 0.0], -yaw, [0.0; 3]);
        let model = BAKED.read().unwrap_or_else(|e| e.into_inner())[usize::from(size) - 1];
        if let Some(model) = model {
            draw.push();
            draw.rotate_about([1.0, 0.0, 0.0], 90.0 + pitch, [0.0; 3]);
            let aside = if size == 2 { 0.5 } else { 0.0 };
            draw.translate([aside - 0.5, -1.0 / 32.0, -aside - 0.5]);
            let _ = draw.model(model, u32::MAX);
            draw.pop();
        }
        draw.rotate_about([1.0, 0.0, 0.0], pitch, [0.0; 3]);
        draw.translate([0.0, 0.0, 1.0 / 32.0 + 0.001]);
        let first = if size == 3 { -1.0 } else { 0.0 };
        for (i, section) in sheet.sections.iter().enumerate() {
            let (x, y) = (i % usize::from(size), i / usize::from(size));
            draw.push();
            draw.translate([first + x as f32, first + y as f32, 0.0]);
            draw.scale([0.5, 0.5, 1.0 / 1024.0]);
            for slot in [RESULT, SECOND] {
                let Some(stack) = &section.items[slot] else {
                    continue;
                };
                draw.push();
                if slot == SECOND {
                    draw.translate([0.325, -0.325, 1.0]);
                    draw.scale([0.625, 0.625, 1.0]);
                }
                draw.item(stack, ItemDisplayContext::Gui, None, 0);
                draw.pop();
            }
            draw.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;

    fn key(id: &str) -> Tag {
        Tag::String(id.into())
    }

    #[test]
    fn a_levels_clients_are_told_once_of_all_that_came_in_a_tick() {
        let level = FakeHost::new().level.level();
        let changed = || {
            TOLD.with_borrow_mut(|t| {
                let told = t.iter_mut().find(|t| t.level == level).unwrap();
                (std::mem::take(&mut told.changed), told.ids.len())
            })
        };
        (0..1000).for_each(|id| list(level, id));
        assert_eq!(changed(), (true, 1000));
        (0..1000).for_each(|id| list(level, id));
        assert_eq!(changed(), (false, 1000));
        list(level, 1000);
        assert_eq!(changed(), (true, 1001));
    }

    /// A blueprint of four with a recipe in its last section.
    fn sheet() -> (Sheet, ItemStack) {
        let mut host = FakeHost::new();
        let id = Identifier::parse("minecraft:stick").unwrap();
        host.registries.resolve_items([id.clone()]).unwrap();
        let stick = ItemStack::of(host.item_key(&id).unwrap());
        let plate = Plate::new([3, -4, 5], Dir::Up, Dir::West, 2).unwrap();
        let mut sheet = Sheet::new(plate);
        sheet.sections[3].inferred = true;
        for slot in [0, 8, RESULT, SECOND] {
            sheet.sections[3].items[slot] = Some(stick.clone());
        }
        (sheet, stick)
    }

    fn written(sheet: &Sheet) -> Compound {
        encode_sheet(Some(sheet), |s| {
            let count = Tag::Int(s.count() as i32);
            Some(Compound::from([("count".into(), count)]))
        })
        .unwrap()
    }

    #[test]
    fn a_blueprint_is_read_as_it_was_saved() {
        let (sheet, stick) = sheet();
        let saved = written(&sheet);
        let Some(Tag::List(recipes)) = saved.get(&"Recipes".into()) else {
            panic!("no sections");
        };
        assert_eq!(recipes.len(), 4);
        let mut section = Section::default();
        let Tag::Compound(last) = &recipes[3] else {
            panic!("no section");
        };
        read_section(&mut section, last, |_| Some(stick.clone()));
        assert_eq!(section, sheet.sections[3]);
        let empty = CodecContext::empty();
        let read = decode_sheet(&saved, &empty).unwrap().unwrap();
        assert_eq!(read.plate, sheet.plate);
        assert!(read.sections[3].inferred && !read.sections[0].inferred);
    }

    #[test]
    fn data_that_is_no_blueprint_s_is_refused() {
        let (sheet, _) = sheet();
        let cx = CodecContext::empty();
        for (name, value) in [
            ("Size", Tag::Int(4)),
            ("Size", Tag::Int(0)),
            ("Facing", Tag::Byte(6)),
            ("Pos", Tag::IntArray(vec![1, 2])),
            ("Orientation", key("north")),
        ] {
            let mut saved = written(&sheet);
            saved.insert(name.into(), value);
            assert!(decode_sheet(&saved, &cx).is_err(), "{name}");
        }
        let mut saved = written(&sheet);
        // A slot there is not, and more sections than the plate has.
        let slot = |n| Tag::compound([("Slot", Tag::Int(n))]);
        let section = Tag::compound([("Items", Tag::List(vec![slot(-1), slot(11)]))]);
        saved.insert("Recipes".into(), Tag::List(vec![section; 9]));
        let read = decode_sheet(&saved, &cx).unwrap().unwrap();
        assert_eq!(read.sections, vec![Section::default(); 4]);
    }

    #[test]
    fn a_level_s_blueprints_reach_its_clients_by_id() {
        let cx = CodecContext::empty();
        for ids in [vec![], vec![1, 7, 4_000_000_000]] {
            let sent = (LISTED_SYNC.encode)(&ids, &cx, true).unwrap().unwrap();
            assert_eq!((LISTED_SYNC.decode)(&sent, &cx).unwrap(), ids);
        }
    }
}
