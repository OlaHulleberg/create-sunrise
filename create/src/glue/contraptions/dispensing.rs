//! Dispensers and droppers on moving structures (`DropperMovementBehaviour`,
//! `DispenserMovementBehaviour`): in each block one reaches it fires one item
//! (`MountedDispenseBehavior`), by the rules of [`create_engine::mounted_dispense`].
//!
//! Vanilla's own dispenser behaviours ask for a standing dispenser, so those Create wraps
//! (`DispenserBehaviorConverter`) are done here from the calls the mod API has. An item whose
//! behaviour needs a call it lacks is thrown out as any other, or stays in the dispenser.

use super::actors;
use crate::api::contraptions::MovementContext;
use crate::glue::addon_calls::Role;
use crate::glue::items::filters::{box_slots, component};
use crate::glue::logistics::items;
use crate::glue::names::Named as _;
use crate::glue::owned::{LevelLists as _, OwnedEquipment as _};
use crate::glue::packages::entity as package_entity;
use crate::glue::server::{ServerLevel, update_all};
use crate::glue::trains::{property, with_props};
use crate::platform::world::snapshots::PlacementContext;
use crate::platform::{
    BlockState, Compound, Direction, EntityRef, EntitySpawn, EquipmentSlot, GameEventContext,
    GameRuleValue, Host, HostBlockStates as _, HostTransaction as _, ItemResource, ItemStack,
    RootCommitJournal, ServerHost, SnapshotJournal as _, SoundSource, SpawnBody, SpawnReason, Tag,
};
use create_engine::actors::{Actor, Kind, Turns, turn_all};
use create_engine::kinetics::{Axis, Dir};
use create_engine::mounted::{self, RailShape};
use create_engine::mounted_dispense::{self as rules, Behaviour, Part, Shot};
use create_engine::pos::saturating_add as add;

/// `LevelEvent`'s.
const SOUND_DISPENSE: i32 = 1000;
const SOUND_FAIL: i32 = 1001;
const SOUND_LAUNCH: i32 = 1002;
const SOUND_FIREWORK: i32 = 1004;
const SOUND_FIRE_CHARGE: i32 = 1018;
const SHOOT_SMOKE: i32 = 2000;
const WAX_ON: i32 = 3003;

/// A dispenser riding contraption `key`, in the block `pos` it reached.
struct Mouth {
    key: [i32; 3],
    local: [i32; 3],
    motion: [f64; 3],
    pos: [i32; 3],
    /// `getDispenserNormal`: the way it points, turned as its structure is.
    normal: [f64; 3],
    /// `getClosestFacingDirection` of that.
    nearest: Dir,
}

impl Mouth {
    fn new(
        key: [i32; 3],
        local: [i32; 3],
        motion: [f64; 3],
        pos: [i32; 3],
        facing: Dir,
        turns: &Turns,
    ) -> Mouth {
        Mouth {
            key,
            local,
            motion,
            pos,
            normal: turn_all(facing.offset().map(f64::from), turns),
            nearest: create_engine::actors::posed_facing(facing, turns),
        }
    }

    /// The mouth of the actor `context` is of, facing as its block's state does.
    fn of(host: &dyn Host, context: &MovementContext, pos: [i32; 3]) -> Mouth {
        let facing = property(host, context.state, "facing").and_then(|f| super::dir_of(&f));
        let facing = facing.unwrap_or(Dir::North);
        let (key, local) = (context.key, context.local);
        Mouth::new(key, local, context.motion, pos, facing, &context.turns)
    }

    fn front(&self) -> [i32; 3] {
        add(self.pos, self.nearest.offset())
    }

    fn face(&self) -> Direction {
        items::face(self.nearest)
    }
}

/// What came of an item: what is left of its stack, and what it turned into, which goes back into
/// the dispenser or the structure (`placeItemInInventory`).
struct Fired {
    rest: Option<ItemStack>,
    back: Option<ItemStack>,
    sound: i32,
}

impl Fired {
    /// One of `stack` went.
    fn one(stack: ItemStack) -> Fired {
        Fired {
            rest: stack.shrink(1),
            back: None,
            sound: SOUND_DISPENSE,
        }
    }

    /// One of `stack` became `into`.
    fn into(stack: ItemStack, into: Option<ItemStack>) -> Fired {
        Fired {
            back: into,
            ..Fired::one(stack)
        }
    }

    fn sounding(self, sound: i32) -> Fired {
        Fired { sound, ..self }
    }

    /// Nothing happened: the dispenser clicks.
    fn failed(stack: ItemStack) -> Fired {
        Fired {
            rest: Some(stack),
            back: None,
            sound: SOUND_FAIL,
        }
    }
}

/// `DropperMovementBehaviour.visitNewPosition`.
pub(super) fn visit(lv: &mut ServerLevel<'_>, key: [i32; 3], a: &Actor, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(slots) = actors::own_items(dim, key, a.local) else {
        return;
    };
    let counts: Vec<_> = slots
        .iter()
        .map(|s| {
            s.as_ref()
                .map(|s| (s.count(), items::max_stack(&*lv.host, s)))
        })
        .collect();
    let filled = rules::loaded(&counts, |slot, needed| {
        let Some(stack) = &slots[slot] else { return 0 };
        let more = actors::extract(&mut *lv.host, dim, key, needed, false, |_, s| {
            s.is_stackable_with(stack)
        });
        let more = more.map_or(0, |s| s.count());
        if more > 0 {
            let topped = items::with_count(stack, stack.count() + more);
            actors::set_own_slot(dim, key, a.local, slot, topped);
        }
        more
    });
    let slot = match filled.len() {
        0 => None,
        1 => Some(filled[0]),
        n => {
            let roll = lv
                .level
                .with_random(&mut *lv.host, |r| r.next_int_bound(n as i32));
            filled.get(roll.unwrap_or(0) as usize).copied()
        }
    };
    let stack = slot.and_then(|i| Some((i, actors::own_items(dim, key, a.local)?[i].clone()?)));
    let Some((slot, stack)) = stack else {
        lv.level.level_event(&mut *lv.host, SOUND_FAIL, pos, 0);
        return;
    };
    let mouth = Mouth::new(key, a.local, a.motion, pos, a.facing, &a.turns);
    let dropper = a.kind == Kind::Dispenser { dropper: true };
    let id = stack.item().name(&*lv.host);
    if !dropper && let Some(callback) = crate::api::contraptions::dispense_callback(&id) {
        let Some(query) = super::addon::context_of(lv, key, a) else {
            return;
        };
        if let Some(rest) = call(lv.host, &query, callback, &id, stack, pos) {
            actors::set_own_slot(dim, key, a.local, slot, rest);
        }
        return;
    }
    let behaviour = if dropper {
        Behaviour::Default
    } else {
        behaviour(&*lv.host, &id, &stack)
    };
    let Fired { rest, back, .. } = fire(lv, &mouth, stack, behaviour);
    actors::set_own_slot(dim, key, a.local, slot, rest);
    if let Some(back) = back {
        put_back(lv, &mouth, back);
    }
}

/// Calls the behaviour registered for item `id`; None if it panicked. What it dispenses of the
/// same item meanwhile goes by the item's other behaviour.
fn call(
    host: &mut dyn crate::platform::ServerHost,
    query: &MovementContext,
    callback: crate::api::contraptions::MountedDispenseFn,
    id: &str,
    stack: ItemStack,
    pos: [i32; 3],
) -> Option<Option<ItemStack>> {
    query.dispensing.borrow_mut().push(id.to_owned());
    let rest = Role::DispenseBehaviour.call(id, "dispense", || callback(host, query, stack, pos));
    query.dispensing.borrow_mut().pop();
    rest
}

/// `MovementContext::dispense`.
pub(crate) fn api_dispense(
    host: &mut dyn crate::platform::ServerHost,
    query: &MovementContext,
    stack: ItemStack,
    pos: [i32; 3],
    plain: bool,
) -> Option<ItemStack> {
    let id = stack.item().name(host);
    let own = query.dispensing.borrow().contains(&id);
    if !plain
        && !own
        && let Some(callback) = crate::api::contraptions::dispense_callback(&id)
    {
        let kept = stack.clone();
        return call(host, query, callback, &id, stack, pos).unwrap_or(Some(kept));
    }
    let kept = stack.clone();
    actors::in_context(host, query, |lv| {
        let mouth = Mouth::of(&*lv.host, query, pos);
        let behaviour = if plain {
            Behaviour::Default
        } else {
            behaviour(&*lv.host, &id, &stack)
        };
        let Fired { rest, back, .. } = fire(lv, &mouth, stack, behaviour);
        if let Some(back) = back {
            put_back(lv, &mouth, back);
        }
        rest
    })
    .unwrap_or(Some(kept))
}

/// `MovementContext::put_back`.
pub(crate) fn api_put_back(
    host: &mut dyn crate::platform::ServerHost,
    query: &MovementContext,
    stack: ItemStack,
    pos: [i32; 3],
) {
    actors::in_context(host, query, |lv| {
        let mouth = Mouth::of(&*lv.host, query, pos);
        put_back(lv, &mouth, stack);
    });
}

/// `MountedDispenseBehavior.placeItemInInventory`: into the dispenser, else the structure's
/// storage, else thrown out. Create throws out what the dispenser refused, even what the storage
/// then took; here only what is left is.
fn put_back(lv: &mut ServerLevel<'_>, m: &Mouth, stack: ItemStack) {
    let left = actors::store_own(lv, m.key, m.local, stack);
    let left = left.and_then(|s| actors::store(lv, m.key, s));
    for stack in left.map(|s| items::pieces(&s, 1)).unwrap_or_default() {
        fire(lv, m, stack, Behaviour::Default);
    }
}

/// `MountedDispenseBehavior.getDispenseBehavior`.
fn behaviour(host: &dyn Host, id: &str, stack: &ItemStack) -> Behaviour {
    let found = if package_entity::is_egg(host, stack) {
        Behaviour::SpawnEgg
    } else {
        match rules::behaviour(id) {
            Behaviour::Default if worn_on(host, stack).is_some() => Behaviour::Wear,
            found => found,
        }
    };
    // Create's own behaviours are registered for the item, and the tag only stops the vanilla
    // ones it wraps.
    let wrapped = found != Behaviour::Default && !found.is_create_s();
    let refused = || {
        crate::glue::processing::stacks::item_tagged(
            host,
            id,
            "create:dispense_behavior_wrap_blacklist",
        )
    };
    if wrapped && refused() {
        Behaviour::Default
    } else {
        found
    }
}

/// `MountedDispenseBehavior.dispense` of one of `stack`, with its sound and smoke.
fn fire(lv: &mut ServerLevel<'_>, m: &Mouth, stack: ItemStack, behaviour: Behaviour) -> Fired {
    if is_container(lv, m.front()) {
        let side = items::face(m.nearest.opposite());
        let Some(one) = items::with_count(&stack, 1) else {
            return Fired::failed(stack);
        };
        return match items::insert_item(lv, m.front(), side, one) {
            None => Fired::one(stack),
            Some(_) => Fired::failed(stack),
        };
    }
    let fired = execute(lv, m, stack, behaviour);
    let smoke = m.nearest as i32;
    lv.level.level_event(&mut *lv.host, fired.sound, m.pos, 0);
    lv.level
        .level_event(&mut *lv.host, SHOOT_SMOKE, m.pos, smoke);
    fired
}

/// `HopperBlockEntity.getContainerAt`: a chest, a furnace, a composter... None of Create's blocks
/// is a `Container`.
fn is_container(lv: &mut ServerLevel<'_>, at: [i32; 3]) -> bool {
    if lv.create_block(at).is_some() {
        return false;
    }
    if lv.block_name(at).as_deref() == Some("minecraft:composter") {
        return true;
    }
    let Some(handler) = items::items_at(lv, at, None) else {
        return false;
    };
    handler.size(lv.host) > 0 && handler.backing(lv.host, 0).is_some()
}

/// `DefaultMountedDispenseBehavior.spawnItem` of one of `stack`.
fn throw(lv: &mut ServerLevel<'_>, m: &Mouth, stack: ItemStack) -> Fired {
    let Some(one) = items::with_count(&stack, 1) else {
        return Fired::failed(stack);
    };
    let at = rules::item_position(m.pos, m.normal, m.nearest.axis() == Axis::Y);
    let (roll, gauss) = lv
        .level
        .with_random(&mut *lv.host, |r| {
            (r.next_double(), std::array::from_fn(|_| r.next_gaussian()))
        })
        .unwrap_or((0.5, [0.0; 3]));
    let motion = rules::item_motion(m.normal, m.motion, roll, gauss);
    lv.drop_stack(at, motion, one, 0);
    Fired::one(stack)
}

fn execute(lv: &mut ServerLevel<'_>, m: &Mouth, stack: ItemStack, behaviour: Behaviour) -> Fired {
    let front = m.front();
    let state = lv.block_state(front);
    let done = match behaviour {
        Behaviour::Default => None,
        Behaviour::Wear => equip(lv, front, &stack).then(|| Fired::one(stack.clone())),
        Behaviour::Shot(shot) => {
            return if shoot(lv, m, &stack, &shot) {
                Fired::one(stack).sounding(SOUND_LAUNCH)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::Firework => {
            return if firework(lv, m, &stack) {
                Fired::one(stack).sounding(SOUND_FIREWORK)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::FireCharge => {
            return if fire_charge(lv, m, &stack) {
                Fired::one(stack).sounding(SOUND_FIRE_CHARGE)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::SpawnEgg => {
            spawn_egg(lv, m, &stack);
            return Fired::one(stack);
        }
        Behaviour::Tnt => {
            return if tnt(lv, m) {
                Fired::one(stack)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::Bucket => {
            pick_up_fluid(lv, front, state).map(|full| Fired::into(stack.clone(), Some(full)))
        }
        Behaviour::FullBucket => empty_bucket(lv, front, &stack)
            .then(|| Fired::into(stack.clone(), named(lv, "minecraft:bucket"))),
        Behaviour::MobBucket(held) => {
            // One without water lets its mob out anywhere, even into stone.
            let emptied = !held.water || place_fluid(lv, front, create_engine::tank::Fluid::Water);
            if emptied {
                let_out(lv, front, held, &stack);
            }
            emptied.then(|| Fired::into(stack.clone(), named(lv, "minecraft:bucket")))
        }
        Behaviour::PowderSnow => {
            let snow = lv.host.block_state_id("minecraft:powder_snow");
            let empty = lv
                .block_name(front)
                .is_some_and(|n| crate::glue::is_air(&n));
            let placed = empty && snow.is_some_and(|s| lv.set_state(front, s, update_all()));
            if placed {
                sound(lv, front, "minecraft:item.bucket.empty_powder_snow");
                event(lv, front, "minecraft:fluid_place", None);
            }
            placed.then(|| Fired::into(stack.clone(), named(lv, "minecraft:bucket")))
        }
        Behaviour::GlassBottle => {
            // A hive's honey needs its bees let out, which the mod API can't do: it stays in.
            let water = crate::glue::fluids::world_fluid(lv, front)
                .is_some_and(|(f, _)| f == create_engine::tank::Fluid::Water);
            return if water {
                Fired::into(stack, water_bottle(lv))
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::Potion => {
            let mud = lv.host.block_state_id("minecraft:mud");
            let soil =
                state.is_some_and(|s| super::in_tag(&*lv.host, s, "minecraft:convertible_to_mud"));
            let is_water = water_bottle(lv).is_some_and(|w| w.is_stackable_with(&stack));
            let made =
                is_water && soil && mud.is_some_and(|s| lv.set_state(front, s, update_all()));
            if made {
                sound(lv, front, "minecraft:item.bottle.empty");
                event(lv, front, "minecraft:fluid_place", None);
            }
            made.then(|| Fired::into(stack.clone(), named(lv, "minecraft:glass_bottle")))
        }
        Behaviour::BoneMeal => {
            return if lv.level.bone_meal(&mut *lv.host, front) {
                Fired::one(stack)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::Honeycomb => {
            let waxed = state.and_then(|s| {
                let vanilla = lv.host.block_states().waxed(s);
                vanilla.or_else(|| crate::glue::decor::copper::waxed(&*lv.host, s))
            });
            let done = waxed.is_some_and(|s| lv.set_state(front, s, update_all()));
            if done {
                lv.level.level_event(&mut *lv.host, WAX_ON, front, 0);
            }
            done.then(|| Fired::one(stack.clone()))
        }
        Behaviour::FlintAndSteel => {
            return if light(lv, m, front, state) {
                let worn = stack.hurt_and_break(&mut *lv.host, lv.level, 1, None);
                Fired {
                    rest: worn.unwrap_or(Some(stack)),
                    back: None,
                    sound: SOUND_DISPENSE,
                }
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::CarvedPumpkin | Behaviour::WitherSkull => {
            return if head(lv, m, front, behaviour) || equip(lv, front, &stack) {
                Fired::one(stack)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::Glowstone => {
            let charges = state
                .filter(|_| lv.block_name(front).as_deref() == Some("minecraft:respawn_anchor"))
                .and_then(|s| property(&*lv.host, s, "charges")?.parse::<u8>().ok());
            match charges {
                None => None,
                Some(n) if n < 4 && charge(lv, front, state, n + 1) => {
                    Some(Fired::one(stack.clone()))
                }
                Some(_) => return Fired::failed(stack),
            }
        }
        Behaviour::Brush => {
            return if brush(lv, front, &stack) {
                let worn = stack.hurt_and_break(&mut *lv.host, lv.level, 16, None);
                Fired {
                    rest: worn.unwrap_or(Some(stack)),
                    back: None,
                    sound: SOUND_DISPENSE,
                }
            } else {
                Fired::failed(stack)
            };
        }
        // The mod API shears no entity.
        Behaviour::Shears => return Fired::failed(stack),
        Behaviour::Shulker => {
            return if place_box(lv, m, front, &stack) {
                Fired::one(stack)
            } else {
                Fired::failed(stack)
            };
        }
        Behaviour::Boat => boat(lv, m, front, &stack).then(|| Fired::one(stack.clone())),
        Behaviour::Minecart => minecart(lv, m, front, &stack).then(|| Fired::one(stack.clone())),
        Behaviour::ArmorStand => {
            armor_stand(lv, m, front, &stack).then(|| Fired::one(stack.clone()))
        }
    };
    match done {
        Some(fired) => fired,
        None => throw(lv, m, stack),
    }
}

fn named(lv: &ServerLevel<'_>, id: &str) -> Option<ItemStack> {
    crate::glue::processing::stacks::stack(&*lv.host, id, 1)
}

fn water_bottle(lv: &ServerLevel<'_>) -> Option<ItemStack> {
    lv.host.item_from_snbt(
        "{id:\"minecraft:potion\",components:{\"minecraft:potion_contents\":{potion:\"minecraft:water\"}}}",
    )
}

fn sound(lv: &mut ServerLevel<'_>, at: [i32; 3], name: &str) {
    let at = super::center(at);
    lv.level
        .play_sound(&mut *lv.host, name, at, SoundSource::Blocks, 1.0, 1.0, None);
}

fn event(lv: &mut ServerLevel<'_>, at: [i32; 3], name: &str, state: Option<BlockState>) {
    let context = GameEventContext {
        source_entity: None,
        affected_state: state,
    };
    lv.level
        .game_event(&mut *lv.host, name, super::center(at), context);
}

fn spread(lv: &mut ServerLevel<'_>) -> [f64; 3] {
    // `RandomSource.triangle(0, 1)`.
    let draw = lv.level.with_random(&mut *lv.host, |r| {
        std::array::from_fn(|_| r.next_double() - r.next_double())
    });
    draw.unwrap_or([0.0; 3])
}

fn doubles(v: [f64; 3]) -> Tag {
    Tag::List(v.map(|v| Tag::Double(v.to_bits())).to_vec())
}

fn floats(v: [f32; 2]) -> Tag {
    Tag::List(v.map(|v| Tag::Float(v.to_bits())).to_vec())
}

fn one_nbt(lv: &ServerLevel<'_>, stack: &ItemStack) -> Option<Tag> {
    let one = items::with_count(stack, 1)?;
    one.to_nbt(&*lv.host).map(Tag::Compound)
}

fn summon(lv: &mut ServerLevel<'_>, kind: &str, at: [f64; 3], data: Compound) -> Option<EntityRef> {
    let made = lv.level.summon(&mut *lv.host, kind, at, data);
    made.ok().flatten()
}

/// `MountedProjectileDispenseBehavior.execute`.
fn shoot(lv: &mut ServerLevel<'_>, m: &Mouth, stack: &ItemStack, shot: &Shot) -> bool {
    let at = rules::shot_position(m.pos, m.normal);
    let spread = spread(lv);
    let v = rules::shot_motion(shot, m.normal, m.motion, spread);
    if shot.arrow {
        let Some(item) = one_nbt(lv, stack) else {
            return false;
        };
        let data = Compound::from([
            ("item".into(), item),
            // `AbstractArrow.Pickup.ALLOWED`.
            ("pickup".into(), Tag::Byte(1)),
            ("Motion".into(), doubles(v)),
            ("Rotation".into(), floats(rules::rotation(v))),
        ]);
        return summon(lv, shot.entity, at, data).is_some();
    }
    let Some(item) = items::with_count(stack, 1) else {
        return false;
    };
    let mut spawn = EntitySpawn::new(SpawnBody::Thrown { item });
    spawn.velocity = v;
    let thrown = lv
        .level
        .spawn_entity(&mut *lv.host, shot.entity, at, &spawn);
    thrown.is_some()
}

/// `AllMountedDispenseItemBehaviors.FIREWORK`; `FireworkRocketEntity`'s lifetime.
fn firework(lv: &mut ServerLevel<'_>, m: &Mouth, stack: &ItemStack) -> bool {
    let flight = match component(&*lv.host, stack, "minecraft:fireworks") {
        Some(Tag::Compound(c)) => match c.get(&"flight_duration".into()) {
            Some(Tag::Byte(n)) => i32::from(*n),
            Some(Tag::Int(n)) => *n,
            _ => 0,
        },
        _ => 0,
    };
    let roll = lv
        .level
        .with_random(&mut *lv.host, |r| r.next_int_bound(6) + r.next_int_bound(7));
    let spread = spread(lv);
    let v = rules::shoot(m.normal, 0.5, 1.0, spread);
    let Some(item) = one_nbt(lv, stack) else {
        return false;
    };
    let life = 10 * (1 + flight.clamp(0, 255)) + roll.unwrap_or(5);
    let data = Compound::from([
        ("FireworksItem".into(), item),
        ("ShotAtAngle".into(), Tag::Byte(1)),
        ("LifeTime".into(), Tag::Int(life)),
        ("Motion".into(), doubles(v)),
        ("Rotation".into(), floats(rules::rotation(v))),
    ]);
    let at = rules::shot_position(m.pos, m.normal);
    summon(lv, "minecraft:firework_rocket", at, data).is_some()
}

/// `AllMountedDispenseItemBehaviors.FIRE_CHARGE`.
fn fire_charge(lv: &mut ServerLevel<'_>, m: &Mouth, stack: &ItemStack) -> bool {
    let gauss = lv.level.with_random(&mut *lv.host, |r| {
        std::array::from_fn(|_| r.next_gaussian())
    });
    let v = rules::fire_charge_motion(m.normal, m.motion, gauss.unwrap_or([0.0; 3]));
    let Some(item) = one_nbt(lv, stack) else {
        return false;
    };
    let data = Compound::from([
        ("Item".into(), item),
        ("acceleration_power".into(), Tag::Double(0.1f64.to_bits())),
        ("Motion".into(), doubles(v)),
    ]);
    let at = rules::shot_position(m.pos, m.normal);
    summon(lv, "minecraft:small_fireball", at, data).is_some()
}

/// `AllMountedDispenseItemBehaviors.SPAWN_EGG`: the egg goes even where nothing may spawn, as
/// from a standing dispenser.
fn spawn_egg(lv: &mut ServerLevel<'_>, m: &Mouth, stack: &ItemStack) {
    let step = m.normal.map(|v| (v + 0.7).floor() as i32);
    let at = add(m.pos, step);
    let level = lv.level;
    let mob = package_entity::spawn_from_egg(lv.host, level, at, SpawnReason::Dispenser, stack);
    if let Some(mob) = mob {
        let _ = mob.set_delta_movement(&mut *lv.host, m.motion.map(|v| v * 2.0));
    }
}

/// `AllMountedDispenseItemBehaviors.TNT`: `PrimedTnt`'s own hop, pushed along. Where TNT may not
/// explode the game's dispensers keep it.
fn tnt(lv: &mut ServerLevel<'_>, m: &Mouth) -> bool {
    let rule = lv.level.game_rule(&*lv.host, "minecraft:tnt_explodes");
    if matches!(rule, Ok(Some(GameRuleValue::Bool(false)))) {
        return false;
    }
    let at = rules::shot_position(m.pos, m.normal);
    let made = prime(lv, at, m.motion);
    if made {
        lv.level.play_sound(
            &mut *lv.host,
            "minecraft:entity.tnt.primed",
            at,
            SoundSource::Blocks,
            1.0,
            1.0,
            None,
        );
    }
    made
}

fn prime(lv: &mut ServerLevel<'_>, at: [f64; 3], push: [f64; 3]) -> bool {
    let turn = f64::from(lv.random_float()) * std::f64::consts::TAU;
    let hop = [-turn.sin() * 0.02, 0.2, -turn.cos() * 0.02];
    let v = [0, 1, 2].map(|i| hop[i] + push[i]);
    let data = Compound::from([
        ("fuse".into(), Tag::Short(80)),
        ("Motion".into(), doubles(v)),
    ]);
    summon(lv, "minecraft:tnt", at, data).is_some()
}

/// `BucketPickup.pickupBlock` at `at`: the bucket of what was there. None where there is nothing
/// to pick up: the bucket is thrown out then, as a standing dispenser does, where Create loses it
/// to a block that could hold a fluid and has none.
fn pick_up_fluid(
    lv: &mut ServerLevel<'_>,
    at: [i32; 3],
    state: Option<BlockState>,
) -> Option<ItemStack> {
    if lv.block_name(at).as_deref() == Some("minecraft:powder_snow") {
        let full = named(lv, "minecraft:powder_snow_bucket")?;
        let air = lv.host.block_state_id("minecraft:air")?;
        lv.set_state(at, air, update_all()).then_some(())?;
        lv.destroy_effect(at, state?);
        return Some(full);
    }
    let level = lv.level;
    let taken = lv.host.transaction(|host, tx| {
        let fluid = level
            .pickup_fluid(host, at, None, tx)
            .map_err(|_| ())?
            .ok_or(())?;
        let bucket = fluid
            .fluid
            .key()
            .and_then(|f| f.bucket(&host.block_states()));
        let bucket = bucket.ok_or(())?;
        Ok::<_, ()>(ItemStack::of(bucket))
    });
    taken.ok()
}

/// A full bucket emptied at `at` (`DispensibleContainerItem.emptyContents`).
fn empty_bucket(lv: &mut ServerLevel<'_>, at: [i32; 3], stack: &ItemStack) -> bool {
    let id = stack.item().name(&*lv.host);
    create_engine::tank::Fluid::of_bucket(&id).is_some_and(|f| place_fluid(lv, at, f))
}

fn place_fluid(lv: &mut ServerLevel<'_>, at: [i32; 3], fluid: create_engine::tank::Fluid) -> bool {
    let Some(fluid) = lv.host.fluid_key(fluid.id()) else {
        return false;
    };
    let level = lv.level;
    let placed =
        lv.host.transaction(
            |host, tx| match level.place_fluid(host, at, fluid, None, false, tx) {
                Ok(true) => Ok(()),
                _ => Err(()),
            },
        );
    placed.is_ok()
}

/// `MobBucketItem.checkExtraContent`: the mob in the bucket `stack`, with what the bucket
/// kept of it (`Bucketable.loadFromBucketTag`).
fn let_out(lv: &mut ServerLevel<'_>, at: [i32; 3], held: rules::MobBucket, stack: &ItemStack) {
    let kind = held.entity;
    let level = lv.level;
    let place = [
        f64::from(at[0]) + 0.5,
        f64::from(at[1]),
        f64::from(at[2]) + 0.5,
    ];
    let Some(mob) = level.spawn_mob(&mut *lv.host, kind, place, SpawnReason::Bucket) else {
        return;
    };
    named_like(lv, mob, stack);
    let mut data = kept_in_bucket(&*lv.host, kind, stack);
    let mark = match kind {
        "minecraft:sulfur_cube" => "from_bucket",
        _ => "FromBucket",
    };
    data.insert(mark.into(), Tag::Byte(1));
    mob.merge_nbt(&mut *lv.host, data);
    event(lv, at, "minecraft:entity_place", None);
}

/// The entity data of the mob of `kind` in the bucket `stack`.
fn kept_in_bucket(host: &dyn Host, kind: &str, stack: &ItemStack) -> Compound {
    const KEPT: [&str; 9] = [
        "NoAI",
        "Silent",
        "NoGravity",
        "Glowing",
        "Invulnerable",
        "Health",
        "Age",
        "AgeLocked",
        "Size",
    ];
    let mut data = match component(host, stack, "minecraft:bucket_entity_data") {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    };
    data.retain(|key, _| KEPT.iter().any(|k| *key == (*k).into()));
    let text = |id: &str| match component(host, stack, id) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    let colour = |id: &str| {
        let name = text(id)?;
        let all = create_engine::dye::DyeColor::ALL;
        Some(all.iter().position(|c| c.name() == name)? as i32)
    };
    match kind {
        "minecraft:axolotl" => {
            let variant = text("minecraft:axolotl/variant").and_then(|v| rules::axolotl(&v));
            data.extend(variant.map(|v| ("Variant".into(), Tag::Int(v))));
        }
        "minecraft:salmon" => {
            let size = text("minecraft:salmon/size");
            data.extend(size.map(|v| ("type".into(), Tag::String(v.as_str().into()))));
        }
        "minecraft:tropical_fish" => {
            let looks = || {
                rules::tropical_fish(
                    &text("minecraft:tropical_fish/pattern")?,
                    colour("minecraft:tropical_fish/base_color")?,
                    colour("minecraft:tropical_fish/pattern_color")?,
                )
            };
            data.extend(looks().map(|v| ("Variant".into(), Tag::Int(v))));
        }
        _ => {}
    }
    data
}

/// A carved pumpkin or wither skull put on the golem or wither that waits for it at `at`.
fn head(lv: &mut ServerLevel<'_>, m: &Mouth, at: [i32; 3], behaviour: Behaviour) -> bool {
    let skull = behaviour == Behaviour::WitherSkull;
    if !lv.block_name(at).is_some_and(|n| crate::glue::is_air(&n))
        || skull && lv.level.difficulty(&*lv.host) == Some("peaceful")
    {
        return false;
    }
    let part = |by: [i32; 3]| {
        let Some(state) = lv.block_state(add(at, by)) else {
            return Part::Other;
        };
        let tagged = |tag| super::in_tag(&*lv.host, state, tag);
        match &*state.block().name(&*lv.host) {
            n if crate::glue::is_air(n) => Part::Air,
            "minecraft:snow_block" => Part::Snow,
            "minecraft:iron_block" => Part::Iron,
            _ if tagged("minecraft:copper") => Part::Copper,
            _ if tagged("minecraft:wither_summon_base_blocks") => Part::Soul,
            _ => Part::Other,
        }
    };
    let (waits, name) = if skull {
        (rules::wither_waits(part), "minecraft:wither_skeleton_skull")
    } else {
        (rules::golem_waits(part), "minecraft:carved_pumpkin")
    };
    let Some(mut state) = lv.host.block_state_id(name).filter(|_| waits) else {
        return false;
    };
    if skull {
        let turned = [("rotation", rules::skull_rotation(m.nearest))];
        state = with_props(&*lv.host, state, &turned).unwrap_or(state);
        return complete_wither(lv, at, state);
    }
    if lv.level.place_block(&mut *lv.host, at, state, true) != Ok(true) {
        return false;
    }
    event(lv, at, "minecraft:block_place", Some(state));
    true
}

/// `WitherSkullBlock.checkSpawn` with the last skull at `at`. The game makes no wither inside a
/// transaction, as a structure's tick is: the skull is placed right after it.
fn complete_wither(lv: &mut ServerLevel<'_>, at: [i32; 3], skull: BlockState) -> bool {
    let dimension = lv.dimension.to_owned();
    let place = RootCommitJournal::new(move |host: &mut dyn ServerHost| {
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        if lv.level.place_block(&mut *lv.host, at, skull, true) == Ok(true) {
            event(&mut lv, at, "minecraft:block_place", Some(skull));
        } else if let Some(skull) = named(&lv, "minecraft:wither_skeleton_skull") {
            lv.drop_stack(super::center(at), [0.0; 3], skull, 10);
        }
    });
    let waits = lv
        .host
        .transaction(|host, tx| place.update_snapshots(host, tx).map_err(|_| ()));
    waits.is_ok()
}

/// `RespawnAnchorBlock.charge`.
fn charge(lv: &mut ServerLevel<'_>, at: [i32; 3], state: Option<BlockState>, to: u8) -> bool {
    let charged = state.and_then(|s| with_props(&*lv.host, s, &[("charges", &to.to_string())]));
    let done = charged.is_some_and(|s| lv.set_state(at, s, update_all()));
    if done {
        event(lv, at, "minecraft:block_change", charged);
        sound(lv, at, "minecraft:block.respawn_anchor.charge");
    }
    done
}

/// `Armadillo.brushOffScute` of the first grown one at `at`.
fn brush(lv: &mut ServerLevel<'_>, at: [i32; 3], stack: &ItemStack) -> bool {
    let lo = at.map(f64::from);
    let hi = lo.map(|v| v + 1.0);
    let level = lv.level;
    for e in level.entities_in(&*lv.host, lo, hi).unwrap_or_default() {
        let host: &dyn Host = &*lv.host;
        let kind = e.kind(host).map(|k| k.name(host));
        let grown = lv.host.living(e).and_then(|l| l.baby(host)) == Some(false);
        if kind.as_deref() != Some("minecraft:armadillo")
            || !grown
            || e.is_alive(host) != Some(true)
        {
            continue;
        }
        let from = e.position(host).unwrap_or(super::center(at));
        let table = "minecraft:brush/armadillo";
        let loot = level.roll_loot(&mut *lv.host, table, from, Some(stack), Some(e));
        for drop in loot.ok().flatten().unwrap_or_default() {
            let _ = e.spawn_at_location(&mut *lv.host, drop, 0.0);
        }
        e.play_sound(&mut *lv.host, "minecraft:entity.armadillo.brush", 1.0, 1.0);
        e.game_event(&mut *lv.host, "minecraft:entity_interact");
        return true;
    }
    false
}

/// `FlintAndSteelDispenseItemBehavior`: a fire where one can burn, a campfire or candle lit, TNT
/// set off.
fn light(lv: &mut ServerLevel<'_>, m: &Mouth, at: [i32; 3], state: Option<BlockState>) -> bool {
    let (Some(state), Some(name)) = (state, lv.block_name(at)) else {
        return false;
    };
    let prop = |k: &str| property(&*lv.host, state, k);
    if crate::glue::is_air(&name) {
        let below = lv.block_state(add(at, [0, -1, 0]));
        let soul =
            below.is_some_and(|s| super::in_tag(&*lv.host, s, "minecraft:soul_fire_base_blocks"));
        let fire = if soul {
            lv.host.block_state_id("minecraft:soul_fire")
        } else {
            placed(lv, m, at, "minecraft:fire", None)
        };
        let Some(fire) = fire else {
            return false;
        };
        if lv.level.can_survive(&*lv.host, at, fire) != Ok(true)
            || !lv.set_state(at, fire, update_all())
        {
            return false;
        }
        event(lv, at, "minecraft:block_place", Some(fire));
        return true;
    }
    let lightable = super::in_tag(&*lv.host, state, "minecraft:campfires")
        || super::in_tag(&*lv.host, state, "minecraft:candles")
        || super::in_tag(&*lv.host, state, "minecraft:candle_cakes");
    if lightable
        && prop("lit").as_deref() == Some("false")
        && prop("waterlogged").as_deref() != Some("true")
    {
        let lit = with_props(&*lv.host, state, &[("lit", "true")]);
        let done = lit.is_some_and(|s| lv.set_state(at, s, update_all()));
        if done {
            event(lv, at, "minecraft:block_change", lit);
        }
        return done;
    }
    if name == "minecraft:tnt" {
        let rule = lv.level.game_rule(&*lv.host, "minecraft:tnt_explodes");
        if matches!(rule, Ok(Some(GameRuleValue::Bool(false)))) {
            return false;
        }
        let from = [
            f64::from(at[0]) + 0.5,
            f64::from(at[1]),
            f64::from(at[2]) + 0.5,
        ];
        let air = lv.host.block_state_id("minecraft:air");
        if !air.is_some_and(|air| lv.set_state(at, air, update_all())) {
            return false;
        }
        prime(lv, from, [0.0; 3]);
        sound(lv, at, "minecraft:entity.tnt.primed");
        return true;
    }
    false
}

/// `getStateForPlacement` of block `name` put at `at` by a dispenser (`DirectionalPlaceContext`),
/// clicked on its `face`, the one the dispenser faces unless given.
fn placed(
    lv: &ServerLevel<'_>,
    m: &Mouth,
    at: [i32; 3],
    name: &str,
    face: Option<Direction>,
) -> Option<BlockState> {
    let block = lv.host.block_state_id(name)?.block();
    let face = face.unwrap_or(m.face());
    let item = lv.host.block_item(block);
    let context = PlacementContext::directional(
        crate::platform::BlockPos::new(at[0], at[1], at[2]),
        m.face(),
        face,
        item,
    );
    let state = lv.level.state_for_placement(&*lv.host, block, &context);
    state.ok().flatten()
}

/// `ShulkerBoxDispenseBehavior`: the box placed with what is in it. It stays in the dispenser
/// where it can't stand.
fn place_box(lv: &mut ServerLevel<'_>, m: &Mouth, at: [i32; 3], stack: &ItemStack) -> bool {
    let replaceable = lv
        .block_state(at)
        .is_some_and(|s| lv.host.block_states().replaceable(s) == Some(true));
    let below = lv.block_name(add(at, [0, -1, 0]));
    let face = if below.is_some_and(|n| crate::glue::is_air(&n)) {
        m.face()
    } else {
        Direction::Up
    };
    let id = stack.item().name(&*lv.host);
    let Some(state) = placed(lv, m, at, &id, Some(face)).filter(|_| replaceable) else {
        return false;
    };
    if lv.level.is_unobstructed(&*lv.host, at, state) != Ok(true) {
        return false;
    }
    let mut slots = vec![None; 27];
    for (i, held) in box_slots(&*lv.host, stack) {
        if let Some(slot) = usize::try_from(i).ok().and_then(|i| slots.get_mut(i)) {
            *slot = held;
        }
    }
    let was = lv.block_state(at);
    if lv.level.place_block(&mut *lv.host, at, state, true) != Ok(true) {
        return false;
    }
    if slots.iter().any(Option::is_some) && !actors::restore_storage(lv, at, slots).is_empty() {
        if let Some(was) = was {
            lv.set_state(at, was, update_all());
        }
        return false;
    }
    if let Some(data) = box_data(stack)
        && let Some(entity) = items::entity(lv, at)
    {
        let _ = entity.merge_data(&mut *lv.host, data);
    }
    event(lv, at, "minecraft:block_place", Some(state));
    true
}

/// `BlockEntity.applyComponentsFromItemStack`: what a shulker box keeps of its item besides its
/// slots: its name, its loot table, and the components it has no field for.
fn box_data(stack: &ItemStack) -> Option<Compound> {
    let mut rest = stack.components()?.as_nbt().clone();
    rest.remove(&"minecraft:container".into());
    let mut data = Compound::new();
    if let Some(name) = rest.remove(&"minecraft:custom_name".into()) {
        data.insert("CustomName".into(), name);
    }
    if let Some(Tag::Compound(mut loot)) = rest.remove(&"minecraft:container_loot".into()) {
        for (from, to) in [("loot_table", "LootTable"), ("seed", "LootTableSeed")] {
            if let Some(v) = loot.remove(&from.into()) {
                data.insert(to.into(), v);
            }
        }
    }
    if !rest.is_empty() {
        data.insert("components".into(), Tag::Compound(rest));
    }
    (!data.is_empty()).then_some(data)
}

/// `EntityType.createDefaultStackConfig`: an entity from `stack` has its name.
fn named_like(lv: &mut ServerLevel<'_>, entity: EntityRef, stack: &ItemStack) {
    let name = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_name".into()).cloned());
    if let Some(name) = name.and_then(|t| lv.host.text_from_nbt(&t).ok().flatten()) {
        let _ = entity.set_custom_name(&mut *lv.host, Some(name));
    }
}

/// `BoatDispenseItemBehavior`: on water before the dispenser, or below the air there.
fn boat(lv: &mut ServerLevel<'_>, m: &Mouth, front: [i32; 3], stack: &ItemStack) -> bool {
    use create_engine::tank::Fluid;
    let kind = stack.item().name(&*lv.host);
    let Some(size) = lv.host.entity_type_dimensions(&kind) else {
        return false;
    };
    let water = |lv: &ServerLevel<'_>, p| {
        crate::glue::fluids::world_fluid(lv, p).is_some_and(|(f, _)| f == Fluid::Water)
    };
    let afloat = water(lv, front);
    let over = lv
        .block_name(front)
        .is_some_and(|n| crate::glue::is_air(&n))
        && water(lv, add(front, [0, -1, 0]));
    if !afloat && !over {
        return false;
    }
    let at = rules::boat_position(m.pos, m.nearest.offset(), f64::from(size.width), afloat);
    let yaw = to_y_rot(m.nearest);
    let data = Compound::from([("Rotation".into(), floats([yaw, 0.0]))]);
    let Some(boat) = summon(lv, &kind, at, data) else {
        return false;
    };
    named_like(lv, boat, stack);
    true
}

/// `Direction.toYRot`; of up and down east's.
fn to_y_rot(d: Dir) -> f32 {
    match d {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East | Dir::Up | Dir::Down => 270.0,
    }
}

/// `MinecartDispenseItemBehavior`: on the rail before the dispenser, or below the air there.
fn minecart(lv: &mut ServerLevel<'_>, m: &Mouth, front: [i32; 3], stack: &ItemStack) -> bool {
    let rail = |lv: &ServerLevel<'_>, p| {
        let state = lv.block_state(p)?;
        super::in_tag(&*lv.host, state, "minecraft:rails").then_some(())?;
        RailShape::read(&property(&*lv.host, state, "shape")?)
    };
    let on_front = rail(lv, front);
    let air = lv
        .block_name(front)
        .is_some_and(|n| crate::glue::is_air(&n));
    let below = air.then(|| rail(lv, add(front, [0, -1, 0]))).flatten();
    let Some(shape) = on_front.or(below) else {
        return false;
    };
    let at = mounted::dispensed_cart(m.pos, m.nearest, shape, on_front.is_some());
    let kind = stack.item().name(&*lv.host);
    let Some(cart) = summon(lv, &kind, at, Compound::new()) else {
        return false;
    };
    named_like(lv, cart, stack);
    true
}

/// `DispenseItemBehavior`'s for armor stands.
fn armor_stand(lv: &mut ServerLevel<'_>, m: &Mouth, front: [i32; 3], stack: &ItemStack) -> bool {
    let at = [
        f64::from(front[0]) + 0.5,
        f64::from(front[1]),
        f64::from(front[2]) + 0.5,
    ];
    let data = Compound::from([("Rotation".into(), floats([to_y_rot(m.nearest), 0.0]))]);
    let Some(stand) = summon(lv, "minecraft:armor_stand", at, data) else {
        return false;
    };
    named_like(lv, stand, stack);
    true
}

/// The slot a dispenser puts `stack` on in (`Equippable`).
fn worn_on(host: &dyn Host, stack: &ItemStack) -> Option<(String, EquipmentSlot)> {
    let name = ItemResource::of(stack).equippable_slot(host)?;
    let slot = match name.as_str() {
        "head" => EquipmentSlot::Head,
        "chest" => EquipmentSlot::Chest,
        "legs" => EquipmentSlot::Legs,
        "feet" => EquipmentSlot::Feet,
        "offhand" => EquipmentSlot::OffHand,
        "body" => EquipmentSlot::Body,
        "saddle" => EquipmentSlot::Saddle,
        _ => return None,
    };
    let kept = match component(host, stack, "minecraft:equippable") {
        Some(Tag::Compound(c)) => c.get(&"dispensable".into()) == Some(&Tag::Byte(0)),
        _ => false,
    };
    (!kept).then_some((name, slot))
}

/// `Equippable.canBeEquippedBy`: whether `stack` names no wearers, or an entity of `kind` among
/// them.
fn made_for(host: &dyn Host, stack: &ItemStack, kind: &str) -> bool {
    let named = |tag: &Tag| match tag {
        Tag::String(s) => {
            let s = s.to_string_lossy();
            match s.strip_prefix('#') {
                Some(tag) => host.entity_type_in_tag(kind, tag),
                None => s == kind,
            }
        }
        _ => false,
    };
    let Some(Tag::Compound(c)) = component(host, stack, "minecraft:equippable") else {
        return true;
    };
    match c.get(&"allowed_entities".into()) {
        None => true,
        Some(Tag::List(list)) => list.iter().any(named),
        Some(one) => named(one),
    }
}

/// `e` as a dispenser asks who may wear an item.
fn wearer<'a>(lv: &mut ServerLevel<'_>, e: EntityRef, kind: &'a str) -> rules::Wearer<'a> {
    let host: &dyn Host = &*lv.host;
    let living = lv.host.living(e);
    let mut wearer = rules::Wearer {
        kind,
        player: kind == "minecraft:player"
            && lv
                .players()
                .into_iter()
                .any(|p| p.entity() == e && p.is_spectator(host) == Some(false)),
        stand: None,
        baby: living.and_then(|l| l.baby(host)) == Some(true),
        tamed: living.and_then(|l| l.is_tamed(host)),
        picks_up: lv.host.mob(e).and_then(|m| m.can_pick_up_loot(host)) == Some(true),
    };
    if kind == "minecraft:armor_stand" {
        let arms = e.armor_stand_flags(host).is_some_and(|f| f.show_arms);
        let data = e.nbt(&mut *lv.host).unwrap_or_default();
        let disabled = match data.get(&"DisabledSlots".into()) {
            Some(Tag::Int(n)) => *n,
            _ => 0,
        };
        wearer.stand = Some((arms, disabled));
    }
    wearer
}

/// `EquipmentDispenseItemBehavior.dispenseEquipment`: one of `stack` put on the first in block
/// `at` that has that slot free and may wear it.
fn equip(lv: &mut ServerLevel<'_>, at: [i32; 3], stack: &ItemStack) -> bool {
    let Some((name, slot)) = worn_on(&*lv.host, stack) else {
        return false;
    };
    let lo = at.map(f64::from);
    let hi = lo.map(|v| v + 1.0);
    for e in lv.level.entities_in(&*lv.host, lo, hi).unwrap_or_default() {
        let host: &dyn Host = &*lv.host;
        let kind = e.kind(host).map(|k| k.name(host)).unwrap_or_default();
        let Some(living) = lv.host.living(e) else {
            continue;
        };
        if e.is_alive(host) != Some(true)
            || living.equipment(host, slot).is_some()
            || !made_for(host, stack, &kind)
            || !rules::wears(&name, &wearer(lv, e, &kind))
        {
            continue;
        }
        let one = items::with_count(stack, 1);
        if living.set_equipment(&mut *lv.host, slot, one) != Ok(true) {
            continue;
        }
        if let Some(mob) = lv.host.mob(e) {
            let chance = Compound::from([(name.as_str().into(), Tag::Float(2.0f32.to_bits()))]);
            e.merge_nbt(
                &mut *lv.host,
                Compound::from([("drop_chances".into(), Tag::Compound(chance))]),
            );
            mob.set_persistence_required(&mut *lv.host);
        }
        return true;
    }
    false
}
