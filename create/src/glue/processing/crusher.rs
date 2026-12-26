//! Crushing wheels (`CrushingWheelBlock`) and the controller between two of them
//! (`CrushingWheelControllerBlockEntity`): the item it draws in, crushes and lets out.

use super::{crusher_client, recipes, stacks};
use crate::glue::config;
use crate::glue::kinetics::dir_name;
use crate::glue::logistics::{insert_into_from, items, random_angle, upright};
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedStack as _;
use crate::glue::server::{ServerLevel, update_all};
use crate::glue::states;
use crate::glue::world::{known_level_index, level_index, try_with_world, with_world};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, BlockPart, BlockState,
    CollisionShapeEvent, Compound, EntityInsideEvent, EntityJoinLevelEvent, EntityRef, Flow,
    Holder, HopperPickupItemEvent, HostBlockStates as _, InsideEffect, LevelRandomHost,
    LoopContext, LoopSide, Registrar, ServerHost, Tag,
};
use create_engine::kinetics::{Axis, Dir};
use create_engine::{Block, belt, crusher, processing};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

/// `CrushingWheelBlock.updateControllers` of the wheels whose controllers must be looked at:
/// placed or removed since, or whose speed changed (`CrushingWheelBlockEntity.onSpeedChanged`,
/// `fixControllers`) in a base tick before the next turn, or due for their `lazyTick`.
pub fn fix_pending(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut checks = with_world(|w| {
        let c = &mut w.dims[dim].crusher_checks;
        if c.is_empty() {
            Vec::new()
        } else {
            std::mem::take(c)
        }
    })
    .unwrap_or_default();
    checks.sort();
    checks.dedup();
    for pos in checks {
        fix_controllers(lv, pos);
    }
}

/// `CrushingWheelControllerBlockEntity.tick` at the controller's turn in the level's
/// block-entity order.
pub(crate) fn crusher_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if recipes::ready() {
        tick_crusher(lv, pos);
    }
    note_below(lv, pos);
    tell_heard(lv, pos);
}

/// A controller's block entity key its clients hear its grinding from: `S`, its crushing
/// speed, and `O`, whether it holds an entity or its input (`tickAudio`); `I`, the input it
/// crushes with no entity in it, which they throw crumbs of (`spawnParticles`); and `E`, the entity
/// it holds, which the client that moves it holds too (`crusher_client`).
pub const HEARD_KEY: &str = "Crush";

/// A controller's told speed bits, whether it is heard, what it crushes and whom it holds.
type Told = (u32, bool, Option<String>, Option<u32>);

thread_local! {
    /// What each controller's clients were last told, by dimension and controller.
    static HEARD: RefCell<HashMap<(usize, [i32; 3]), Told>> = RefCell::new(HashMap::new());
}

/// Forgets the controllers' told state (the world closed).
pub fn clear_heard() {
    HEARD.with_borrow_mut(HashMap::clear);
}

/// Tells the controller at `pos`'s clients its speed and whether it is heard, when they changed: the
/// background sound of `SoundScapes` needs both.
fn tell_heard(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((audible, speed, input, entity)) = with_world(|w| {
        w.dims[dim].crushers.get(&pos).map(|(c, speed)| {
            let input = c.entity.is_none().then(|| {
                c.slots
                    .first()
                    .map(|s| super::basin::shown(&s.0).into_owned())
            });
            (c.audible(), *speed, input.flatten(), c.entity)
        })
    })
    .flatten() else {
        HEARD.with_borrow_mut(|h| h.remove(&(dim, pos)));
        return;
    };
    let value = (speed.to_bits(), audible, input, entity);
    if HEARD.with_borrow(|h| h.get(&(dim, pos)) == Some(&value)) {
        return;
    }
    if lv.host.block_entity(lv.level, pos).is_none() {
        return;
    }
    let mut told = Compound::from([
        ("S".into(), Tag::Float(speed.to_bits())),
        ("O".into(), Tag::Byte(i8::from(audible))),
    ]);
    if let Some(i) = &value.2 {
        told.insert("I".into(), Tag::String(i.as_str().into()));
    }
    if let Some(id) = value.3 {
        told.insert("E".into(), Tag::Int(id as i32));
    }
    // Not merged, which would leave an old `I` or `E` in it.
    super::basin::set_shown(lv, pos, &[(HEARD_KEY, Some(Tag::Compound(told)))]);
    HEARD.with_borrow_mut(|h| h.insert((dim, pos), value));
}

/// A removed controller's clients stop hearing it, and who moved into it is forgotten.
pub fn heard_gone(dim: usize, pos: [i32; 3]) {
    HEARD.with_borrow_mut(|h| h.remove(&(dim, pos)));
    TOUCHING.with_borrow_mut(|t| t.remove(&(dim, pos)));
    BELOW.with_borrow_mut(|b| b.remove(&(dim, pos)));
}

/// `BypassCrushingWheel` in an item's persistent data: the controller that let it out, which
/// neither catches it again nor stops it.
static BYPASS: RwLock<Option<AttachmentKey<Option<[i32; 3]>>>> = RwLock::new(None);

/// Entities by the level and place of the controller they moved into.
type Touching = HashMap<(usize, [i32; 3]), Vec<u32>>;

/// Items by the level and place of the controller over them.
type Below = HashMap<(usize, [i32; 3]), Vec<String>>;

thread_local! {
    /// [`BYPASS`] of the loaded items that have one, by entity id, for the collision rule.
    static BYPASSING: RefCell<HashMap<u32, [i32; 3]>> = RefCell::new(HashMap::new());
    /// The entities that moved into a free, running controller since its last turn, in order.
    static TOUCHING: RefCell<Touching> = RefCell::new(HashMap::new());
    /// The held entities whose next move is slowed ([`moving`]), with how their controllers face.
    static STUCK: RefCell<HashMap<u32, Dir>> = RefCell::new(HashMap::new());
    /// The items in the hopper under each controller that has one, at its last turn.
    static BELOW: RefCell<Below> = RefCell::new(HashMap::new());
}

static VALID_FACINGS: OnceLock<HashMap<BlockState, Dir>> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let descriptor =
        AttachmentDescriptor::<Option<[i32; 3]>>::new("create:bypass_crushing_wheel", || None)
            .serialize(AttachmentCodec {
                encode: |pos, _| {
                    Ok(Some(Compound::from([(
                        "Pos".into(),
                        Tag::IntArray(pos.map_or_else(Vec::new, |p| p.to_vec())),
                    )])))
                },
                decode: |saved, _| match saved.get(&"Pos".into()) {
                    Some(Tag::IntArray(p)) => Ok(p.as_slice().try_into().ok()),
                    _ => Err(AttachmentError::Decode),
                },
            });
    match r.register_attachment_type(descriptor) {
        Ok(key) => {
            *BYPASS
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(key)
        }
        Err(e) => crate::create_log!("[create] declaring bypass_crushing_wheel: {e:?}"),
    }
    states::block_part(r, Block::CrushingWheelController, Passage);
}

pub(super) fn world_opened(host: &dyn crate::platform::Host) {
    valid_facings(host);
}

/// The way a working controller's `state` faces.
pub(super) fn valid_facing(host: &dyn crate::platform::Host, state: BlockState) -> Option<Dir> {
    valid_facings(host)?.get(&state).copied()
}

fn valid_facings(host: &dyn crate::platform::Host) -> Option<&'static HashMap<BlockState, Dir>> {
    if let Some(facings) = VALID_FACINGS.get() {
        return Some(facings);
    }
    let key = states::key(Block::CrushingWheelController);
    let range = host.block_states().states_of(key)?;
    let facings = range
        .iter()
        .filter_map(|state| {
            let text = host.block_state_string(state)?;
            let (_, props) = states::split(&text);
            if !props.contains(&("valid", "true")) {
                return None;
            }
            Dir::ALL
                .into_iter()
                .find(|&dir| props.contains(&("facing", dir_name(dir))))
                .map(|dir| (state, dir))
        })
        .collect();
    Some(VALID_FACINGS.get_or_init(|| facings))
}

pub(super) fn clear() {
    BYPASSING.with_borrow_mut(HashMap::clear);
    TOUCHING.with_borrow_mut(HashMap::clear);
    STUCK.with_borrow_mut(HashMap::clear);
    BELOW.with_borrow_mut(HashMap::clear);
}

fn bypassing(entity: u32) -> Option<[i32; 3]> {
    BYPASSING.with_borrow(|m| m.get(&entity).copied())
}

fn bypass(host: &mut dyn ServerHost, entity: u32, controller: [i32; 3]) {
    let key = BYPASS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(key) = key
        && let Err(e) = key.set(host, Holder::Entity(entity), Some(controller))
    {
        crate::create_log!("[create] tagging a crushed item: {e:?}");
    }
    BYPASSING.with_borrow_mut(|m| m.insert(entity, controller));
}

/// An item back with its chunk keeps its tag.
pub(super) fn item_joined(host: &mut dyn ServerHost, event: &EntityJoinLevelEvent<'_>) {
    let key = BYPASS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if event.loaded_from_disk
        && event.kind == "minecraft:item"
        && let Some(key) = key
        && let Ok(Some(Some(controller))) =
            key.get_existing(host, Holder::Entity(event.subject.id()), |value| {
                value.copied()
            })
    {
        BYPASSING.with_borrow_mut(|m| m.insert(event.subject.id(), controller));
    }
}

pub(super) fn entity_left(entity: u32) {
    BYPASSING.with_borrow_mut(|m| m.remove(&entity));
    STUCK.with_borrow_mut(|s| s.remove(&entity));
}

/// A hopper takes no loose item out of the controller over it: Create's has an item handler, which
/// the hopper looks at instead. What lies in the hopper itself it does take.
pub(crate) fn hopper_takes(event: &HopperPickupItemEvent<'_>) -> Flow {
    let above = [event.pos.x, event.pos.y + 1, event.pos.z];
    let left = level_index(event.dimension.key().id())
        .is_some_and(|dim| left_to_controller(dim, above, event.item));
    if left { Flow::Cancel } else { Flow::Continue }
}

/// Whether there is a controller at `pos` and no `item` in the hopper under it.
fn left_to_controller(dim: usize, pos: [i32; 3], item: &str) -> bool {
    with_world(|w| w.dims[dim].crushers.contains_key(&pos)) == Some(true)
        && !BELOW.with_borrow(|b| {
            b.get(&(dim, pos))
                .is_some_and(|items| items.iter().any(|i| i == item))
        })
}

/// [`note_below`] for the controllers that stand still, which get no turn.
pub(super) fn note_below_still(lv: &ServerLevel<'_>) {
    let still: Vec<_> = with_world(|w| {
        let all = w.dims[lv.dim].crushers.iter();
        all.filter(|(_, (_, speed))| *speed == 0.0)
            .map(|(pos, _)| *pos)
            .collect()
    })
    .unwrap_or_default();
    for pos in still {
        note_below(lv, pos);
    }
}

/// Notes the items that lie in the hopper under the controller at `pos`.
fn note_below(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let key = (lv.dim, pos);
    let below = [pos[0], pos[1] - 1, pos[2]];
    if lv.block_name(below).as_deref() != Some("minecraft:hopper") {
        BELOW.with_borrow_mut(|b| b.remove(&key));
        return;
    }
    let held = with_world(|w| w.dims[lv.dim].crushers.get(&pos)?.0.entity).flatten();
    let host = &*lv.host;
    let low = below.map(f64::from);
    let mut items = Vec::new();
    let _ = lv
        .level
        .visit_entities_in(host, low, low.map(|v| v + 1.0), &mut |entity| {
            if Some(entity.id()) != held
                && entity
                    .position(host)
                    .is_some_and(|p| p[1] < f64::from(pos[1]))
                && let Some(stack) = host.item_entity(entity).and_then(|i| i.stack(host))
            {
                items.push(items::base(&items::key_of(host, &stack)).to_owned());
            }
            std::ops::ControlFlow::Continue(())
        });
    BELOW.with_borrow_mut(|b| b.insert(key, items));
}

struct Passage;

#[crate::platform::sunrise_part]
impl BlockPart for Passage {
    /// `CrushingWheelControllerBlock.getCollisionShape`.
    fn collision_shape(&self, context: &dyn LoopContext, event: &mut CollisionShapeEvent<'_>) {
        let Some(facing) = VALID_FACINGS.get().and_then(|f| f.get(&event.state)) else {
            return;
        };
        let Some(entity) = event.query.entity() else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if bypassing(entity) == Some(pos) && *facing != Dir::Up {
            *event.shape = Some(crate::platform::VoxelShape::empty());
            return;
        }
        if context.side() == LoopSide::Client {
            if crusher_client::holds(pos, entity) {
                *event.shape = Some(crate::platform::VoxelShape::empty());
            }
            return;
        }
        // One position exists in every level: only the controller of the level the query is in
        // takes the entity (`CollisionQuery::dimension`).
        if event
            .query
            .dimension()
            .and_then(known_level_index)
            .is_some_and(|dim| holds_entity(dim, pos, entity) == Some(true))
        {
            *event.shape = Some(crate::platform::VoxelShape::empty());
        }
    }

    /// `CrushingWheelControllerBlock.entityInside`. The game doesn't call it for an item it is
    /// pushing out of a block, so those pass the controller.
    fn entity_inside(&self, _level: &mut dyn LevelRandomHost, event: &mut EntityInsideEvent<'_>) {
        let Some(&facing) = VALID_FACINGS.get().and_then(|f| f.get(&event.state)) else {
            return;
        };
        let Some(dim) = level_index(event.dimension) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        touched(dim, pos, event.entity as u32);
        if !slowed_here(event.kind) && holds_entity(dim, pos, event.entity as u32) == Some(true) {
            let multiplier = crusher::stuck_multiplier(facing);
            event.run_before(InsideEffect::Freeze, move |view| {
                view.make_stuck_in_block(multiplier);
            });
        }
    }
}

/// Whether entities of `kind` run no `entity_inside` in this game, though they move through blocks:
/// a controller looks for them itself (API_GAPS.md).
fn is_unswept(kind: &str) -> bool {
    let Some(name) = kind.strip_prefix("minecraft:") else {
        return false;
    };
    ["minecart", "_boat", "_raft"]
        .iter()
        .any(|end| name.ends_with(end))
        || matches!(
            name,
            "armor_stand" | "tnt" | "falling_block" | "experience_orb"
        )
}

/// Whether a controller slows entities of `kind` itself ([`moving`]): the unswept ones, packages,
/// and dropped items, whose next move `make_stuck_in_block` doesn't slow (API_GAPS.md).
fn slowed_here(kind: &str) -> bool {
    kind == "minecraft:item" || kind == PACKAGE || is_unswept(kind)
}

/// The entities in the controller at `pos` that the game tells no block of.
fn unswept(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<u32> {
    let host = &*lv.host;
    let low = pos.map(f64::from);
    let mut found = Vec::new();
    let _ = lv
        .level
        .visit_entities_in(host, low, low.map(|v| v + 1.0), &mut |entity| {
            if entity.kind(host).is_some_and(|k| is_unswept(&k.name(host))) {
                found.push(entity.id());
            }
            std::ops::ControlFlow::Continue(())
        });
    found
}

/// The next move of an entity a controller holds, slowed as `entity_inside` slows the others'.
pub(crate) fn moving(side: LoopSide, event: &mut crate::platform::EntityMoveEvent<'_>) {
    if side == LoopSide::Client {
        return crusher_client::moving(event);
    }
    if event.cause == crate::platform::MoveCause::SelfMovement
        && let Some(facing) = STUCK.with_borrow_mut(|s| s.remove(&event.entity))
    {
        crusher::slow(event.delta, facing);
    }
}

/// `checkEntityForProcessing`, for the controller's turn: the rest of the entity can't be read
/// inside its move.
pub(crate) fn touched(dim: usize, pos: [i32; 3], entity: u32) {
    let free = try_with_world(|w| {
        w.dims[dim]
            .crushers
            .get(&pos)
            .is_some_and(|(c, speed)| *speed != 0.0 && !c.occupied())
    });
    if free == Some(true) {
        TOUCHING.with_borrow_mut(|t| t.entry((dim, pos)).or_default().push(entity));
    }
}

/// Whether the controller at `pos` of level `dim` holds `entity`.
fn holds_entity(dim: usize, pos: [i32; 3], entity: u32) -> Option<bool> {
    try_with_world(|w| {
        w.dims[dim]
            .crushers
            .get(&pos)
            .is_some_and(|(c, _)| c.entity == Some(entity))
    })
}

/// `updateControllers` for the wheel (or the place a wheel left) at `pos`.
fn fix_controllers(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let wheel = lv
        .info(pos)
        .filter(|(b, _)| *b == Block::CrushingWheel)
        .map(|(_, i)| i.axis);
    for side in Dir::ALL {
        let cpos = super::step(pos, side, 1);
        let opos = super::step(pos, side, 2);
        // Create's game loads the other wheel's chunk to look; until it is loaded here, the
        // controller stays as it is.
        if wheel.is_some() && !lv.is_loaded(opos) {
            continue;
        }
        let found = lv
            .info(cpos)
            .filter(|(b, _)| *b == Block::CrushingWheelController)
            .and_then(|(_, i)| i.facing);
        let existing = found.is_some();
        let want = wheel.and_then(|axis| {
            let axis = axis?;
            let speed = lv.speed(pos);
            let other = lv
                .info(opos)
                .filter(|(b, _)| *b == Block::CrushingWheel)
                .and_then(|(_, i)| i.axis)
                .map(|a| (a, lv.speed(opos)));
            crusher::controller(axis, side, speed, other).map(|c| (c, speed))
        });
        match want {
            // A wheel that went (`onRemove`) or no partner: no controller.
            None => {
                if existing && (wheel.is_none() || wheel.flatten() != Some(side.axis())) {
                    let _ = lv.level.remove_block(&mut *lv.host, cpos, false);
                }
            }
            Some(((valid, facing), speed)) => {
                if !existing && !lv.replaceable(cpos) {
                    continue;
                }
                let stands = found == Some(facing)
                    && lv
                        .block_state(cpos)
                        .zip(VALID_FACINGS.get())
                        .is_some_and(|(s, valid_ones)| valid_ones.contains_key(&s) == valid);
                if !stands {
                    let Some(state) = lv.host.block_state_id(&format!(
                        "create:crushing_wheel_controller[facing={},valid={valid}]",
                        dir_name(facing)
                    )) else {
                        continue;
                    };
                    // The engine takes the controller as it is written: `updateSpeed` below
                    // reads its block entity, which Create has by now.
                    crate::glue::kinetics::write_now(lv, cpos, |lv| {
                        lv.set_state(cpos, state, update_all())
                    });
                }
                let crushing = if valid {
                    crate::glue::advancements::crushing(lv, pos, side);
                    crusher::crushing_speed(speed)
                } else {
                    0.0
                };
                with_world(|w| w.set_crusher_speed(dim, cpos, crushing));
                // The controller's clients hear its grinding from its speed: one that stops or
                // starts is told here, where its turn no longer runs (`running_crushers`).
                tell_heard(lv, cpos);
            }
        }
    }
}

/// `CrushingWheelControllerBlockEntity.tick` (and the controller block's `entityInside`).
fn tick_crusher(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let touching = TOUCHING.with_borrow_mut(|t| t.remove(&(dim, pos)));
    let Some(facing) = lv.facing_of(pos, Block::CrushingWheelController) else {
        return;
    };
    // One with an entity or nothing holds no stacks; the other keeps them where they are while it
    // waits, as an item's name can be long.
    let Some((stacked, speed)) = with_world(|w| {
        w.dims[dim]
            .crushers
            .get(&pos)
            .map(|(c, v)| (!c.slots.is_empty(), *v))
    })
    .flatten() else {
        return;
    };
    if speed == 0.0 {
        return;
    }
    let changed = if stacked {
        let step = with_world(|w| {
            let (c, _) = w.dims[dim].crushers.get_mut(&pos)?;
            match crusher::tick_inventory(c, speed) {
                crusher::Step::Wait => None,
                step => Some((step, c.clone())),
            }
        });
        let Some((step, mut c)) = step.flatten() else {
            return;
        };
        let changed = match step {
            crusher::Step::Output => let_out(lv, pos, facing, &mut c),
            _ => {
                apply(lv, pos, &mut c);
                true
            }
        };
        put_back(dim, pos, c);
        changed
    } else {
        let Some(mut c) = with_world(|w| Some(w.dims[dim].crushers.get(&pos)?.0.clone())).flatten()
        else {
            return;
        };
        match c.entity {
            Some(id) => tick_entity(lv, pos, facing, speed, &mut c, id),
            None => {
                let mut touching = touching.unwrap_or_default();
                touching.extend(unswept(lv, pos));
                c.entity = crushable(lv, pos, &touching);
                if let Some(id) = c.entity {
                    tick_entity(lv, pos, facing, speed, &mut c, id);
                    // `entityInside` slows it from its first move on; a player's is their client's.
                    if c.entity.is_some()
                        && lv
                            .host
                            .entity(id)
                            .and_then(|e| e.kind(&*lv.host))
                            .is_some_and(|k| k.name(&*lv.host) != "minecraft:player")
                    {
                        STUCK.with_borrow_mut(|s| s.insert(id, facing));
                    }
                }
            }
        }
        let took = !c.slots.is_empty();
        put_back(dim, pos, c);
        took
    };
    if changed {
        with_world(|w| w.mark_unsaved(dim, pos));
    }
}

/// The controller's state back after its tick.
fn put_back(dim: usize, pos: [i32; 3], c: crusher::Crusher) {
    with_world(|w| {
        if let Some(e) = w.dims[dim].crushers.get_mut(&pos) {
            e.0 = c;
        }
    });
}

/// `applyRecipe`: the input crushed into its results, its crafting remainder with them.
fn apply(lv: &ServerLevel<'_>, pos: [i32; 3], c: &mut crusher::Crusher) {
    let host = &*lv.host;
    let max = |i: &str| stacks::limit(host, i);
    let mut rng = processing::Rng::new(lv.seed_at(pos));
    let item = c.slots[0].0.clone();
    let left = stacks::remainder(host, &item);
    recipes::with(|r| {
        let recipe = crusher::recipe(&r.crushing, &r.milling, items::base(&item));
        crusher::apply(c, recipe, max, &mut rng, left.as_deref());
    });
}

/// The results out of the controller: whether any left it.
fn let_out(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir, c: &mut crusher::Crusher) -> bool {
    // Facing anywhere but up: a belt or depot below (and on, past a sideways
    // facing) takes the results from that side; what it doesn't take waits.
    let side = if facing.axis() == Axis::Y {
        [0, 0, 0]
    } else {
        facing.offset()
    };
    let next = [pos[0] + side[0], pos[1] - 1, pos[2] + side[2]];
    if facing != Dir::Up && crate::glue::logistics::direct_input_at(lv, next) {
        // `canInsertFromSide`: what it takes nothing from this side waits.
        if !crate::glue::logistics::direct_input_accepts(lv, next, facing) {
            return false;
        }
        let mut left = Vec::new();
        let mut any = false;
        for (item, count) in std::mem::take(&mut c.slots) {
            let up = upright(&*lv.host, &item);
            let one = belt::Item::new(&item, count, random_angle(lv, pos), up);
            let n = insert_into_from(lv, next, facing, &one, false).unwrap_or(count);
            any |= n < count;
            if n > 0 {
                left.push((item, n));
            }
        }
        c.slots = left;
        any
    } else {
        // Results thrown out past the facing side (`outPos`, `outSpeed`), tagged
        // `BypassCrushingWheel`.
        let (at, v) = crusher::output(pos, facing);
        for (item, count) in crusher::ejected(c) {
            let Some(stack) = stacks::stack(&*lv.host, &item, u32::from(count)) else {
                continue;
            };
            for stack in items::full_stacks(&*lv.host, &stack) {
                if let Ok(Some(entity)) =
                    lv.level
                        .spawn_item_with_motion(&mut *lv.host, at[0], at[1], at[2], stack, v, 0)
                {
                    bypass(&mut *lv.host, entity.id(), pos);
                }
            }
        }
        true
    }
}

/// The time the recipe of the stack named `name` takes, if it has one.
fn crushing_time(name: &str) -> Option<i32> {
    let item = items::base(name);
    recipes::with(|r| crusher::recipe(&r.crushing, &r.milling, item).map(|x| x.time)).flatten()
}

/// The controller's inventory taking `count` of `item` from a belt, a saw or another crusher
/// (`ProcessingInventory.insertItem` through its handler): only while it holds nothing and
/// draws in no entity. Whether it took them.
pub fn crusher_put(lv: &mut ServerLevel<'_>, pos: [i32; 3], item: &str, count: u8) -> bool {
    let dim = lv.dim;
    let time = crushing_time(item);
    with_world(|w| {
        let (c, _) = w.dims[dim].crushers.get_mut(&pos)?;
        if c.occupied() {
            return None;
        }
        crusher::intake(c, item, count, time);
        w.mark_unsaved(dim, pos);
        Some(())
    })
    .flatten()
    .is_some()
}

/// The controller's `ITEMS` handler (`CrushingWheelControllerBlockEntity.registerCapabilities`:
/// its `ProcessingInventory` on every side): a stack into slot 0 while it holds nothing
/// (`crusher::insert`), nothing out (`extractItem` gives nothing). The insert goes straight to
/// the engine's controller under its [`StoreJournal`](crate::glue::journal::StoreJournal).
pub struct CrusherItems {
    pub dim: usize,
    pub pos: [i32; 3],
}

impl CrusherItems {
    fn slot(&self, index: usize) -> Option<(String, u8)> {
        with_world(|w| {
            let (c, _) = w.dims[self.dim].crushers.get(&self.pos)?;
            // Results sit after the input's slot 0 in Create's inventory.
            let i = if c.applied {
                index.checked_sub(1)?
            } else {
                index
            };
            c.slots.get(i).cloned()
        })
        .flatten()
    }
}

impl crate::platform::ResourceHandler<crate::platform::ItemResource> for CrusherItems {
    fn size(&self, _host: &mut dyn crate::platform::ServerHost) -> usize {
        32
    }
    fn resource(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        index: usize,
    ) -> Option<crate::platform::ItemResource> {
        let (item, n) = self.slot(index)?;
        stacks::stack(&*host, &item, u32::from(n)).map(|s| crate::platform::ItemResource::of(&s))
    }
    fn amount(&self, _host: &mut dyn crate::platform::ServerHost, index: usize) -> u32 {
        self.slot(index).map_or(0, |(_, n)| u32::from(n))
    }
    fn capacity(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        _index: usize,
        resource: Option<&crate::platform::ItemResource>,
    ) -> u32 {
        resource.map_or(64, |r| {
            u32::from(stacks::limit(&*host, &items::key_of(&*host, r.as_stack())))
        })
    }
    fn is_valid(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        index: usize,
        _resource: &crate::platform::ItemResource,
    ) -> bool {
        index == 0
            && with_world(|w| {
                w.dims[self.dim]
                    .crushers
                    .get(&self.pos)
                    .is_some_and(|(c, _)| !c.occupied())
            })
            .unwrap_or(false)
    }
    fn insert_at(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        tx: &crate::platform::TransactionContext,
        index: usize,
        resource: &crate::platform::ItemResource,
        amount: u32,
    ) -> Result<u32, crate::platform::TransactionError<crate::platform::Overanswered>> {
        if amount == 0 || !self.is_valid(host, index, resource) {
            return Ok(0);
        }
        let item = items::key_of(&*host, resource.as_stack());
        let max = stacks::limit(&*host, &item);
        let time = crushing_time(&item);
        let count = amount.min(255) as u8;
        let (dim, pos) = (self.dim, self.pos);
        let takes = with_world(|w| {
            let mut c = w.dims[dim].crushers.get(&pos)?.0.clone();
            Some(crusher::insert(&mut c, index, &item, count, max, time) > 0)
        })
        .flatten()
        .unwrap_or(false);
        if !takes {
            return Ok(0);
        }
        crate::glue::journal::StoreJournal::enlist(
            host,
            tx,
            dim,
            create_engine::journal::Store::Crusher,
            pos,
        )?;
        Ok(with_world(|w| {
            let c = w.tx_crusher_mut(dim, pos)?;
            Some(u32::from(crusher::insert(
                c, index, &item, count, max, time,
            )))
        })
        .flatten()
        .unwrap_or(0))
    }
    fn extract_at(
        &self,
        _host: &mut dyn crate::platform::ServerHost,
        _tx: &crate::platform::TransactionContext,
        _index: usize,
        _resource: &crate::platform::ItemResource,
        _amount: u32,
    ) -> Result<u32, crate::platform::TransactionError<crate::platform::Overanswered>> {
        Ok(0)
    }
}

const PACKAGE: &str = "create:package";

/// The damage the wheels deal: Create's own `create:crush`.
const CRUSH: &str = "create:crush";

/// `CrushingWheelControllerBlock.checkEntityForProcessing`.
fn crushable(lv: &mut ServerLevel<'_>, pos: [i32; 3], touching: &[u32]) -> Option<u32> {
    if touching.is_empty() {
        return None;
    }
    touching
        .iter()
        .filter_map(|&id| lv.host.entity(id))
        .collect::<Vec<_>>()
        .into_iter()
        .find(|&entity| {
            if bypassing(entity.id()) == Some(pos)
                || lv
                    .host
                    .living(entity)
                    .is_some_and(|living| living.alive(&*lv.host) != Some(true))
            {
                return false;
            }
            if entity.kind(&*lv.host).map(|k| k.name(&*lv.host)).as_deref()
                == Some("minecraft:player")
            {
                return lv.level.difficulty(&*lv.host) != Some("peaceful")
                    && !entity
                        .uuid(&mut *lv.host)
                        .and_then(|u| lv.host.player(u))
                        .is_some_and(|p| {
                            p.is_creative(&*lv.host) == Some(true)
                                || p.is_spectator(&*lv.host) == Some(true)
                        });
            }
            true
        })
        .map(|e| e.id())
}

/// `CrushingWheelControllerBlockEntity.tick`.
fn tick_entity(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    facing: Dir,
    speed: f32,
    c: &mut crusher::Crusher,
    id: u32,
) {
    let Some(entity) = lv.host.entity(id).filter(|&entity| {
        entity.level(&*lv.host) == Some(lv.level)
            && entity
                .bounding_box(&*lv.host)
                .is_some_and(|bounds| crusher::overlaps(pos, 0.5, bounds))
            && lv
                .host
                .living(entity)
                .is_none_or(|l| l.alive(&*lv.host) == Some(true))
    }) else {
        c.entity = None;
        return;
    };
    let Some(at) = entity.position(&*lv.host) else {
        c.entity = None;
        return;
    };
    let sneaking = entity.is_shift_key_down(&*lv.host) == Some(true);
    let (motion, taken) = crusher::hold(pos, facing, speed, at, sneaking);
    let _ = entity.set_delta_movement(&mut *lv.host, motion);
    let host = &*lv.host;
    if entity
        .kind(host)
        .is_some_and(|k| slowed_here(&k.name(host)))
        && entity
            .bounding_box(host)
            .is_some_and(|b| crusher::overlaps(pos, 0.0, b))
    {
        STUCK.with_borrow_mut(|s| s.insert(id, facing));
    }
    if let Some(item) = lv.host.item_entity(entity) {
        let _ = item.set_pickup_delay(&mut *lv.host, 20);
        if taken && let Some(stack) = item.stack(&*lv.host) {
            let item = items::key_of(&*lv.host, &stack);
            let count = stack.count().min(255) as u8;
            let time = crushing_time(&item);
            crusher::intake(c, &item, count, time);
            entity.discard(&mut *lv.host);
            c.entity = None;
        }
        return;
    }
    crush_entity(lv, pos, facing, entity);
}

fn crush_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir, entity: EntityRef) {
    let out = crusher::entity_output(pos, facing);
    let cooldown = entity.damage_cooldown_time(&*lv.host).unwrap_or(0);
    let damage = config::rules().crushing_damage as f32;
    let living = lv.host.living(entity);
    if living
        .and_then(|l| l.health(&*lv.host))
        .is_some_and(|h| crusher::moves_out(h, damage, cooldown))
    {
        entity.teleport_to(&mut *lv.host, out, None);
    }
    let _ = entity.hurt(&mut *lv.host, CRUSH, damage, None, None);
    if living.is_some_and(|l| l.alive(&*lv.host) != Some(true)) {
        entity.teleport_to(&mut *lv.host, out, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{AIR, STONE, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::world::{CreateWorld, StateTable};

    /// A pair of wheels on axis x, side by side along z, at 64 rpm against each other: wheels
    /// turn at these speeds (`-16` and `16`), the controller between them faces down.
    const WHEEL: &str = "create:crushing_wheel[axis=x,waterlogged=false]";
    const CONTROLLER: &str = "create:crushing_wheel_controller[facing=down,valid=false]";
    const CONTROLLER_VALID: &str = "create:crushing_wheel_controller[facing=down,valid=true]";

    const A: [i32; 3] = [10, 64, 20];
    const B: [i32; 3] = [10, 64, 22];
    const C: [i32; 3] = [10, 64, 21];

    fn pair() -> (TestServer, CreateWorld) {
        TestServer::with_create(&[(WHEEL, 0), (CONTROLLER, 0), (CONTROLLER_VALID, 1)], &[])
    }

    /// The pair in the fake level and the engine, its wheels turning at `speeds` (`None`: as
    /// a pair placed while the level is frozen, its speeds not yet solved).
    fn place_pair(s: &mut TestServer, world: &mut CreateWorld, speeds: Option<[f32; 2]>) {
        let state = states::id(s.state(WHEEL)).unwrap();
        for pos in [A, B] {
            s.place(pos, WHEEL);
            world.block_loaded(0, pos, state);
            if let Some(speeds) = speeds {
                let mut saved = world.dims[0].kinetics.saved_state(pos).unwrap();
                saved.speed = if pos == A { speeds[0] } else { speeds[1] };
                assert!(world.dims[0].kinetics.restore_state(pos, saved));
            }
        }
    }

    /// The controller's crushing speed in the engine, if it has the controller at all.
    fn speed_at(world: &CreateWorld, pos: [i32; 3]) -> Option<f32> {
        world.dims[0].crushers.get(&pos).map(|(_, speed)| *speed)
    }

    /// A wheel taken and put back: the engine loses the controller with it (`onRemove`), and
    /// `updateControllers` writes a new one between the wheels.
    fn a_replaced_wheel_takes_its_controller_speed_before_the_notice(wheel: [i32; 3]) {
        let (mut s, mut world) = pair();
        place_pair(&mut s, &mut world, Some([16.0, -16.0]));
        with_test_world(world, || {
            let wheel_state = states::id(s.state(WHEEL)).unwrap();
            let controller = states::id(s.state(CONTROLLER_VALID)).unwrap();
            let change = |pos, old, new| {
                with_world(|w| w.apply_block_change(0, pos, old, new, false));
            };
            // A working pair, its controller's notice out.
            s.held_notices = Some(Vec::new());
            {
                let mut lv = s.level();
                fix_controllers(&mut lv, wheel);
            }
            s.release_notices();
            assert_eq!(
                try_with_world(|w| speed_at(w, C)).unwrap(),
                Some(crusher::crushing_speed(16.0))
            );
            // The wheel is taken and put back; its controller went with it.
            s.place(wheel, AIR);
            change(wheel, wheel_state, 0);
            s.place(C, AIR);
            change(C, controller, 0);
            s.place(wheel, WHEEL);
            change(wheel, 0, wheel_state);
            // The controller is written again inside the tick, its notice still to come; the
            // wheel's speed only solves after that first look.
            s.held_notices = Some(Vec::new());
            {
                let mut lv = s.level();
                fix_controllers(&mut lv, wheel);
            }
            with_world(|w| {
                let mut saved = w.dims[0].kinetics.saved_state(wheel).unwrap();
                saved.speed = if wheel == A { 16.0 } else { -16.0 };
                w.dims[0].kinetics.restore_state(wheel, saved);
            });
            {
                let mut lv = s.level();
                fix_controllers(&mut lv, wheel);
                assert_eq!(
                    try_with_world(|w| speed_at(w, C)).unwrap(),
                    Some(crusher::crushing_speed(16.0)),
                    "wheel {wheel:?}"
                );
            }
            s.release_notices();
            assert_eq!(
                try_with_world(|w| speed_at(w, C)).unwrap(),
                Some(crusher::crushing_speed(16.0))
            );
        });
    }

    #[test]
    fn a_replaced_north_wheel_takes_its_controller_speed_before_the_notice() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_replaced_north_wheel_takes_its_controller_speed_before_the_notice",
            || a_replaced_wheel_takes_its_controller_speed_before_the_notice(A),
        );
    }

    #[test]
    fn a_replaced_south_wheel_takes_its_controller_speed_before_the_notice() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_replaced_south_wheel_takes_its_controller_speed_before_the_notice",
            || a_replaced_wheel_takes_its_controller_speed_before_the_notice(B),
        );
    }

    /// Both wheels go and come back while the level is frozen: their speeds only solve after
    /// the controller's first writes, all inside one tick before its notice.
    #[test]
    fn a_pair_placed_while_frozen_starts_when_its_wheels_turn() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_pair_placed_while_frozen_starts_when_its_wheels_turn",
            || {
                let (mut s, mut world) = pair();
                place_pair(&mut s, &mut world, None);
                with_test_world(world, || {
                    s.held_notices = Some(Vec::new());
                    {
                        let mut lv = s.level();
                        // Placed while frozen: no wheel has a speed yet.
                        fix_controllers(&mut lv, A);
                        fix_controllers(&mut lv, B);
                    }
                    with_world(|w| {
                        for (pos, speed) in [(A, 16.0), (B, -16.0)] {
                            let mut saved = w.dims[0].kinetics.saved_state(pos).unwrap();
                            saved.speed = speed;
                            w.dims[0].kinetics.restore_state(pos, saved);
                        }
                    });
                    {
                        let mut lv = s.level();
                        fix_controllers(&mut lv, A);
                        fix_controllers(&mut lv, B);
                    }
                    // Still inside the tick: the controller's notice has not gone out.
                    assert_eq!(
                        try_with_world(|w| speed_at(w, C)).unwrap(),
                        Some(crusher::crushing_speed(16.0))
                    );
                    s.release_notices();
                    assert_eq!(s.blocks.get(&C), Some(&s.state(CONTROLLER_VALID)));
                });
            },
        );
    }

    /// `CrushingWheelControllerBlockEntity.spawnParticles`: its clients are told the input it
    /// crushes, and none while it holds an entity or nothing.
    #[test]
    fn a_controller_tells_its_clients_what_it_crushes() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_controller_tells_its_clients_what_it_crushes",
            || {
                let (mut s, mut world) = pair();
                place_pair(&mut s, &mut world, Some([16.0, -16.0]));
                with_test_world(world, || {
                    let kind = crate::glue::kinetics::kind().unwrap();
                    s.with_entity(C, CONTROLLER_VALID, kind, Compound::new());
                    let mut told = |slots: Vec<(String, u8)>, entity| {
                        let c = crusher::Crusher {
                            slots,
                            entity,
                            ..Default::default()
                        };
                        with_world(|w| w.dims[0].crushers.insert(C, (c, 16.0)));
                        tell_heard(&mut s.level(), C);
                        match &s.entity_data[&C][&HEARD_KEY.into()] {
                            Tag::Compound(c) => c.get(&"I".into()).cloned(),
                            _ => None,
                        }
                    };
                    let gravel = || vec![("minecraft:gravel".to_owned(), 3)];
                    assert_eq!(told(vec![], None), None);
                    assert_eq!(
                        told(gravel(), None),
                        Some(Tag::String("minecraft:gravel".into()))
                    );
                    let whole = vec![("minecraft:gravel#0a00".to_owned(), 3)];
                    assert_eq!(
                        told(whole, None),
                        Some(Tag::String("minecraft:gravel#0a00".into()))
                    );
                    assert_eq!(told(gravel(), Some(7)), None);
                    assert!(told(gravel(), None).is_some());
                    assert_eq!(told(vec![], None), None);
                });
            },
        );
    }

    /// Level ticks until the pair's controller crushes, at most `limit`.
    fn ticks_until_it_crushes(s: &mut TestServer, limit: usize) -> Option<usize> {
        use crate::glue::subsystem::Subsystem as _;
        (1..=limit).find(|_| {
            s.held_notices = Some(Vec::new());
            crate::glue::kinetics::Kinetics.level_tick(&mut s.level());
            crate::glue::logistics::Logistics.level_tick(&mut s.level());
            crate::glue::kinetics::Solve.level_tick(&mut s.level());
            s.release_notices();
            s.blocks.get(&C) == Some(&s.state(CONTROLLER_VALID))
                && try_with_world(|w| speed_at(w, C)).unwrap()
                    == Some(crusher::crushing_speed(16.0))
        })
    }

    /// `CrushingWheelBlockEntity.lazyTick`: what stood between the wheels is dug out, or a
    /// command takes their controller. No wheel hears of either.
    #[test]
    fn a_pair_gets_its_controller_back_by_itself() {
        const EAST: &str = "create:creative_motor[facing=east]";
        const WEST: &str = "create:creative_motor[facing=west]";
        isolated_assembly(
            "glue::processing::crusher::tests::a_pair_gets_its_controller_back_by_itself",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[
                        (WHEEL, 0),
                        (CONTROLLER, 0),
                        (CONTROLLER_VALID, 1),
                        (EAST, 0),
                        (WEST, 1),
                    ],
                    &[],
                );
                with_test_world(world, || {
                    s.place(C, STONE);
                    for (pos, block) in [
                        (A, WHEEL),
                        (B, WHEEL),
                        ([A[0] - 1, A[1], A[2]], EAST),
                        ([B[0] + 1, B[1], B[2]], WEST),
                    ] {
                        let state = s.state(block);
                        assert!(s.level().set_state(pos, state, update_all()));
                    }
                    assert_eq!(ticks_until_it_crushes(&mut s, 30), None);
                    assert_eq!(s.blocks.get(&C), Some(&s.state(STONE)));
                    s.place(C, AIR);
                    assert!(ticks_until_it_crushes(&mut s, 21).is_some(), "dug out");
                    let controller = states::id(s.state(CONTROLLER_VALID)).unwrap();
                    s.place(C, AIR);
                    with_world(|w| w.apply_block_change(0, C, controller, 0, false));
                    assert!(ticks_until_it_crushes(&mut s, 21).is_some(), "taken");
                });
            },
        );
    }

    /// A wheel whose partner's chunk is not loaded leaves the controller alone.
    #[test]
    fn a_controller_stays_while_the_other_wheel_s_chunk_is_away() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_controller_stays_while_the_other_wheel_s_chunk_is_away",
            || {
                let (mut s, world) = pair();
                let (wheel, controller, other) = ([10, 64, 14], [10, 64, 15], [10, 64, 16]);
                s.place(wheel, WHEEL);
                s.place(controller, CONTROLLER_VALID);
                with_test_world(world, || {
                    s.unloaded.insert([other[0] >> 4, other[2] >> 4]);
                    fix_controllers(&mut s.level(), wheel);
                    let valid = s.state(CONTROLLER_VALID);
                    assert_eq!(s.blocks.get(&controller), Some(&valid));
                });
            },
        );
    }

    const GRAVEL: &str = "minecraft:gravel";
    const FLINT: &str = "minecraft:flint";
    const HOPPER: &str = "minecraft:hopper[enabled=true,facing=down]";

    /// An entity of the fake level at height `y` over the controller's place.
    fn loose(
        s: &mut TestServer,
        id: u32,
        kind: &str,
        y: f64,
        stack: crate::platform::ItemStack,
    ) -> EntityRef {
        use crate::platform::prelude::EntitiesHost as _;
        s.fake.level.entity(id, kind);
        let entity = s.fake.entity(id).unwrap();
        s.loose_items.push((entity, [10.5, y, 21.5], stack));
        entity
    }

    /// Create's controller has an item handler, so a hopper under it takes no loose item from it.
    #[test]
    fn a_hopper_leaves_the_controller_its_items() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_hopper_leaves_the_controller_its_items",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[
                        (WHEEL, 0),
                        (CONTROLLER, 0),
                        (CONTROLLER_VALID, 1),
                        (HOPPER, 0),
                    ],
                    &[GRAVEL, FLINT],
                );
                with_test_world(world, || {
                    let below = [C[0], C[1] - 1, C[2]];
                    s.place(below, HOPPER);
                    for (id, y, item) in [(7100, 64.8, GRAVEL), (7101, 63.95, FLINT)] {
                        let stack = s.stack(item, 1);
                        loose(&mut s, id, "minecraft:item", y, stack);
                    }
                    assert!(!left_to_controller(0, C, GRAVEL), "no controller");
                    with_world(|w| w.dims[0].crushers.insert(C, Default::default()));
                    note_below(&s.level(), C);
                    assert!(left_to_controller(0, C, GRAVEL));
                    assert!(!left_to_controller(0, C, FLINT), "let out");
                    s.loose_items.clear();
                    note_below(&s.level(), C);
                    assert!(left_to_controller(0, C, FLINT));
                    // Wheels that stand still get no turn; the hopper takes what lies in it.
                    let stack = s.stack(FLINT, 1);
                    loose(&mut s, 7102, "minecraft:item", 63.95, stack);
                    note_below_still(&s.level());
                    assert!(!left_to_controller(0, C, FLINT), "standing still");
                    assert!(left_to_controller(0, C, GRAVEL));
                });
            },
        );
    }

    /// `entityInside` takes an item and slows it in one call, and the controller's tick that follows
    /// draws it down: it never moves at full speed, past the controller and onto a chute.
    #[test]
    fn a_dropped_item_is_held_and_slowed_in_the_tick_it_is_taken() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_dropped_item_is_held_and_slowed_in_the_tick_it_is_taken",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[(WHEEL, 0), (CONTROLLER, 0), (CONTROLLER_VALID, 1)],
                    &[GRAVEL],
                );
                with_test_world(world, || {
                    s.place(C, CONTROLLER_VALID);
                    with_world(|w| w.dims[0].crushers.insert(C, Default::default()));
                    with_world(|w| w.dims[0].crushers.get_mut(&C).unwrap().1 = 1.28);
                    let stack = s.stack(GRAVEL, 5);
                    let item = loose(&mut s, 7100, "minecraft:item", 64.8, stack);
                    let slowed = || STUCK.with_borrow_mut(|s| s.remove(&7100));
                    touched(0, C, 7100);
                    for tick in 0..3 {
                        tick_crusher(&mut s.level(), C);
                        assert_eq!(holds_entity(0, C, 7100), Some(true));
                        assert_eq!(s.motions.len(), tick + 1);
                        assert_eq!(s.motions[tick], (item, [0.0, -0.5, 0.0]));
                        assert_eq!(slowed(), Some(Dir::Down), "tick {tick}");
                    }
                });
            },
        );
    }

    /// `checkEntityForProcessing` takes any entity; the game tells no block of a minecart.
    #[test]
    fn a_running_controller_takes_a_minecart_in_it() {
        isolated_assembly(
            "glue::processing::crusher::tests::a_running_controller_takes_a_minecart_in_it",
            || {
                let states = [(WHEEL, 0), (CONTROLLER, 0), (CONTROLLER_VALID, 1)];
                let at = [10.5, 64.8, 21.5];
                let (mut s, world) =
                    TestServer::with_create_and_addon_carts(&[at], &states, &[], None);
                with_test_world(world, || {
                    s.place(C, CONTROLLER_VALID);
                    let held = |s: &mut TestServer, speed| {
                        with_world(|w| {
                            w.dims[0]
                                .crushers
                                .insert(C, (crusher::Crusher::default(), speed))
                        });
                        tick_crusher(&mut s.level(), C);
                        with_world(|w| w.dims[0].crushers[&C].0.entity).flatten()
                    };
                    assert_eq!(held(&mut s, 0.0), None);
                    assert!(held(&mut s, 1.28).is_some());
                });
            },
        );
    }

    #[test]
    fn a_controller_looks_for_what_the_game_tells_no_block_of() {
        for kind in [
            "minecart",
            "chest_minecart",
            "oak_boat",
            "bamboo_raft",
            "armor_stand",
        ] {
            assert!(is_unswept(&format!("minecraft:{kind}")), "{kind}");
        }
        for kind in [
            "minecraft:cow",
            "minecraft:item",
            "minecraft:player",
            "create:contraption",
        ] {
            assert!(!is_unswept(kind), "{kind}");
        }
    }

    fn empty_world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            [(
                "create:crushing_wheel_controller",
                [("facing", "down")].into_iter(),
            )]
            .into_iter(),
        ))
    }

    /// `checkEntityForProcessing`: only a running controller that holds nothing notes who came in.
    #[test]
    fn a_running_free_controller_notes_who_moves_into_it() {
        let [free, still, busy, full, none] = [0, 1, 2, 3, 4].map(|x| [x, 64, 0]);
        let mut world = empty_world();
        let crushers = &mut world.dims[0].crushers;
        crushers.insert(free, (crusher::Crusher::default(), 1.28));
        crushers.insert(still, (crusher::Crusher::default(), 0.0));
        let holding = crusher::Crusher {
            entity: Some(7),
            ..crusher::Crusher::default()
        };
        crushers.insert(busy, (holding, 1.28));
        let mut crushing = crusher::Crusher::default();
        crusher::intake(&mut crushing, "minecraft:stone", 1, None);
        crushers.insert(full, (crushing, 1.28));
        with_test_world(world, || {
            for pos in [free, still, busy, full, none] {
                touched(0, pos, 1);
                touched(0, pos, 2);
            }
            let noted = TOUCHING.with_borrow(Clone::clone);
            assert_eq!(noted, HashMap::from([((0, free), vec![1, 2])]));
            heard_gone(0, free);
            assert!(TOUCHING.with_borrow(HashMap::is_empty));
        });
    }

    /// One position exists in every level: a controller holds only the entity of its own level.
    #[test]
    fn a_controller_holds_the_entity_of_its_own_level() {
        let pos = [0, 64, 0];
        let mut world = empty_world();
        world.dims[0].crushers.insert(
            pos,
            (
                crusher::Crusher {
                    entity: Some(7),
                    ..crusher::Crusher::default()
                },
                64.0,
            ),
        );
        world.dims[1].crushers.insert(
            pos,
            (
                crusher::Crusher {
                    entity: Some(8),
                    ..crusher::Crusher::default()
                },
                64.0,
            ),
        );
        crate::glue::world::with_test_world(world, || {
            assert_eq!(holds_entity(0, pos, 7), Some(true));
            assert_eq!(holds_entity(1, pos, 7), Some(false));
            assert_eq!(holds_entity(1, pos, 8), Some(true));
            assert_eq!(holds_entity(2, pos, 7), Some(false));
        });
    }
}
