//! Hiding as a box (`content/equipment/armor`: `CardboardArmorHandler`,
//! `CardboardArmorHandlerClient`, `CardboardArmorStealthOverlay`; `create_engine::cardboard` holds
//! the rules). A player crouching in the whole set is as low as a box on both sides, so they fit
//! where only a box does, mobs lose them, others see a package, and their own screen darkens at its
//! edge.
//!
//! A mob's revenge goal can't be stopped from here: it asks for its target again each tick, and
//! those it lost are refused (`Lost`) until it is hurt by them again or the goal ends.

use super::equipment::ARMOR;
use super::names::Named as _;
use super::owned::OwnedEquipment as _;
use super::subsystem::Subsystem;
use crate::platform::{
    CameraType, ClientHost, Compound, EntityRef, EntityRenderState, EntityRenderStateModifier,
    EntitySizeEvent, Flow, GuiLayerPlacement, GuiLayerRegistrar, Host, HostSide, HudMode,
    Identifier, ItemDisplayContext, ItemKey, ItemStack, LayerTarget, LivingChangeTargetEvent,
    LivingVisibilityEvent, PlayerModel, PlayerTickPostEvent, Pose, Registrar, RegistrationContext,
    RenderPlayerPreEvent, RenderStateModifiers, ServerHost, Tag,
};
use create_engine::cardboard::{self as rules, Boxes, Lost};
use create_engine::chase::ExpChase;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// `AllPartialModels.PACKAGES_TO_HIDE_AS`: the packages that aren't rare.
const BOXES: [&str; 4] = [
    "create:cardboard_package_12x12",
    "create:cardboard_package_10x12",
    "create:cardboard_package_10x8",
    "create:cardboard_package_12x10",
];

/// `NeutralMob`: the mobs that stay angry at whom they were hurt by.
const NEUTRAL: [&str; 6] = [
    "minecraft:bee",
    "minecraft:enderman",
    "minecraft:iron_golem",
    "minecraft:polar_bear",
    "minecraft:wolf",
    "minecraft:zombified_piglin",
];

/// `create_engine::cardboard::PIECES`' item keys, requested at registration.
pub(super) static PIECES: OnceLock<[ItemKey; 4]> = OnceLock::new();

thread_local! {
    /// The players hiding, by uuid.
    static HIDING: RefCell<HashSet<u128>> = RefCell::new(HashSet::new());
    /// The mobs whose revenge goal still runs for someone they lost.
    static LOST: RefCell<HashMap<u32, Lost>> = RefCell::new(HashMap::new());
    /// The other players this client last drew in the whole set, and their scale: it reads those
    /// of no player but its own.
    static DRAWN_IN_IT: RefCell<HashMap<u32, f32>> = RefCell::new(HashMap::new());
    static SHOWN_AS: RefCell<Boxes> = RefCell::new(Boxes::default());
    /// This client's own player, while it flies.
    static FLIES: Cell<Option<EntityRef>> = const { Cell::new(None) };
    static TICKS: Cell<u64> = const { Cell::new(0) };
    static PARTIAL: Cell<f32> = const { Cell::new(0.0) };
    /// `CardboardArmorStealthOverlay.opacity`.
    static EDGE: RefCell<Option<ExpChase>> = const { RefCell::new(None) };
}

/// `CardboardArmorHandler.testForStealth`.
pub(crate) fn hides(host: &dyn Host, entity: EntityRef) -> bool {
    entity.is_crouching(host) == Some(true) && would_hide(host, entity)
}

/// Whether `entity` hides once it crouches.
fn would_hide(host: &dyn Host, entity: EntityRef) -> bool {
    if DRAWN_IN_IT.with_borrow(|d| d.contains_key(&entity.id())) {
        return true;
    }
    let (Some(pieces), Some(living)) = (PIECES.get(), host.living(entity)) else {
        return false;
    };
    // A client is told of no flight but its own player's, in Create too.
    let flying = match living.player(host) {
        Some(player) => player.abilities(host).is_some_and(|a| a.flying),
        None => FLIES.get() == Some(entity),
    };
    rules::hides(true, flying, |i| {
        (living.equipment(host, ARMOR[i])).is_some_and(|s| s.item() == pieces[i])
    })
}

/// `playerHitboxChangesWhenHidingAsBox`, by the pose asked for: the answer is kept from before
/// the pose is taken.
pub(crate) fn entity_size(host: &dyn Host, event: &mut EntitySizeEvent<'_>) {
    if event.pose == Pose::Crouching && would_hide(host, event.entity) {
        *event.size = rules::size(scale(host, event.entity));
    }
}

/// `LivingEntity.getScale`.
fn scale(host: &dyn Host, entity: EntityRef) -> f32 {
    if let Some(scale) = DRAWN_IN_IT.with_borrow(|d| d.get(&entity.id()).copied()) {
        return scale;
    }
    (host.living(entity))
        .and_then(|l| l.attribute_value(host, "minecraft:scale"))
        .unwrap_or(1.0) as f32
}

/// `playersStealthWhenWearingCardboard`.
pub(crate) fn living_visibility(host: &dyn Host, event: &mut LivingVisibilityEvent) {
    if HIDING.with_borrow(HashSet::is_empty) {
        return;
    }
    if hides(host, event.entity.entity()) {
        event.visibility = 0.0;
    }
}

/// `mobsMayLoseTargetWhenItIsWearingCardboard`.
pub(crate) fn entity_ticked(host: &mut dyn ServerHost, id: u32) {
    if HIDING.with_borrow(HashSet::is_empty) && LOST.with_borrow(HashMap::is_empty) {
        return;
    }
    let Some(entity) = host.entity(id) else {
        return;
    };
    if (entity.tick_count(host)).is_none_or(|t| t % rules::LOOKED_AT_EVERY != 0) {
        return;
    }
    let (Some(mob), Some(living)) = (host.mob(entity), host.living(entity)) else {
        return;
    };
    let avenging = (mob.target_goals(host).unwrap_or_default().iter())
        .any(|g| g.running && g.id.to_string().ends_with("hurt_by_target"));
    if !avenging {
        LOST.with_borrow_mut(|l| l.remove(&id));
    }
    let attacker = living.last_attacker(host);
    let lost = [mob.target(host).map(|t| t.entity()), attacker]
        .into_iter()
        .flatten()
        .find(|&e| hides(host, e));
    let calmed = calm(host, entity, lost.is_some());
    if let Some(who) = lost {
        if avenging {
            let who = who.id();
            LOST.with_borrow_mut(|l| {
                let calmed = calmed || l.get(&id).is_some_and(|l| l.who == who && l.calmed);
                l.insert(id, Lost { who, calmed });
            });
        }
        if mob.target(host).is_some_and(|t| t.entity() == who) {
            mob.set_target(host, None);
        }
    }
}

/// `NeutralMob.stopBeingAngry` at someone hiding, which one it `lost` is; whether the mob is of
/// those that calm down. The game saves the host player's id under another than their own, so that
/// alone doesn't tell.
fn calm(host: &mut dyn ServerHost, entity: EntityRef, lost: bool) -> bool {
    let kind = entity.kind(host).map(|k| k.name(host));
    if !kind.is_some_and(|k| NEUTRAL.contains(&k.as_str())) {
        return false;
    }
    let saved = entity.nbt(host).unwrap_or_default();
    let angry = matches!(saved.get(&"anger_end_time".into()), Some(Tag::Long(t)) if *t > 0);
    let at_hider = match saved.get(&"angry_at".into()) {
        Some(Tag::IntArray(id)) if id.len() == 4 => {
            let id = (id.iter()).fold(0, |all, part| all << 32 | u128::from(*part as u32));
            HIDING.with_borrow(|h| h.contains(&id))
        }
        _ => false,
    };
    if angry && (lost || at_hider) {
        let calm = Compound::from([("anger_end_time".into(), Tag::Long(-1))]);
        entity.merge_nbt(host, calm);
    }
    true
}

/// A mob asks for a target: not one it lost.
pub(crate) fn change_target(host: &dyn Host, event: &mut LivingChangeTargetEvent<'_>) -> Flow {
    let mob = event.mob.entity();
    let Some(lost) = LOST.with_borrow(|l| l.get(&mob.id()).copied()) else {
        return Flow::Continue;
    };
    let Some(target) = event.new_target.map(|t| t.entity()) else {
        return Flow::Continue;
    };
    let distance = match (mob.position(host), target.position(host)) {
        (Some(a), Some(b)) => (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt(),
        _ => return Flow::Continue,
    };
    if lost.may_target(target.id(), hides(host, target), distance) {
        Flow::Continue
    } else {
        Flow::Cancel
    }
}

struct SeesSet;

impl EntityRenderStateModifier for SeesSet {
    fn modify(
        &self,
        host: &dyn ClientHost,
        entity: Option<EntityRef>,
        state: &mut EntityRenderState,
    ) {
        let (Some(entity), Some(pieces)) = (entity, PIECES.get()) else {
            return;
        };
        if host.local_player().is_some_and(|p| p.entity() == entity) {
            return;
        }
        let worn = [
            state.head_equipment(),
            state.chest_equipment(),
            state.legs_equipment(),
            state.feet_equipment(),
        ];
        let whole = (worn.iter().zip(pieces)).all(|(w, p)| w.is_some_and(|w| w.item() == *p));
        DRAWN_IN_IT.with_borrow_mut(|d| {
            if whole {
                d.insert(entity.id(), state.living.map_or(1.0, |l| l.scale));
            } else {
                d.remove(&entity.id());
            }
        });
    }
}

pub(crate) fn render_state_modifiers(modifiers: &mut dyn RenderStateModifiers) {
    for model in [PlayerModel::Wide, PlayerModel::Slim] {
        if let Err(why) = modifiers.register(LayerTarget::Player(model), Arc::new(SeesSet)) {
            log::warn!("[create] others hiding in cardboard are drawn as players: {why}");
        }
    }
}

/// `playerRendersAsBoxWhenSneaking`, over the ground and turned the way the player looks.
pub(crate) fn render_player(host: &dyn ClientHost, event: &mut RenderPlayerPreEvent<'_>) -> Flow {
    let id = event.player.id;
    let Some(entity) = host.entity(id) else {
        return Flow::Continue;
    };
    if !hides(host, entity) {
        return Flow::Continue;
    }
    if event.who.local && host.camera_type() == CameraType::FirstPerson {
        return Flow::Cancel;
    }
    let shown = SHOWN_AS.with_borrow_mut(|b| {
        b.of(id, BOXES.len(), || {
            (super::processing::fx::random() * BOXES.len() as f32) as usize
        })
    });
    let Some(stack) = (Identifier::parse(BOXES[shown]).ok())
        .and_then(|id| host.item_key(&id))
        .and_then(|item| ItemStack::new(item, 1))
    else {
        return Flow::Continue;
    };
    let scale = scale(host, entity);
    let hop = if event.player.on_ground {
        let moved = match (entity.position(host), entity.previous_position(host)) {
            (Some(a), Some(b)) => (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt(),
            _ => 0.0,
        };
        let time = TICKS.get() as f64 + f64::from(event.player.partial);
        rules::hop(time, moved, scale)
    } else {
        0.0
    };
    event.draw.translate([0.0, hop, 0.0]);
    event.draw.scale([scale; 3]);
    event.draw.translate([0.0, 0.5, 0.0]);
    event
        .draw
        .rotate_about([0.0, 1.0, 0.0], -(event.player.head_yaw + 90.0), [0.0; 3]);
    event
        .draw
        .item(&stack, ItemDisplayContext::None, None, id as i32);
    Flow::Cancel
}

/// `CardboardArmorStealthOverlay.renderHelmetOverlay`: with the game's own helmet overlay.
pub(crate) fn gui_layers(layers: &mut dyn GuiLayerRegistrar) {
    layers.register(
        "create:cardboard_stealth".into(),
        GuiLayerPlacement::BelowAll,
        Box::new(|host, draw| {
            if host.hud_mode() != HudMode::AllVisible
                || host.camera_type() != CameraType::FirstPerson
            {
                return;
            }
            let now = TICKS.get() as f64 + f64::from(PARTIAL.get());
            let opacity = EDGE.with_borrow_mut(|e| e.as_mut().map_or(0.0, |e| e.shown(now)));
            let alpha = (opacity * 255.0) as u32;
            if alpha > 0 {
                let [w, h] = draw.size();
                let tint = Some(alpha << 24 | 0xFF_FFFF);
                draw.sprite_whole("create:misc/package_blur", [0.0, 0.0, w, h], tint);
            }
        }),
    );
}

pub(crate) fn player_logged_out(player: u128) {
    HIDING.with_borrow_mut(|h| h.remove(&player));
}

pub struct Cardboard;

impl Subsystem for Cardboard {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let _ = PIECES.set(rules::PIECES.map(|piece| r.item_key(piece)));
    }

    fn world_closed(&self) {
        HIDING.with_borrow_mut(HashSet::clear);
        LOST.with_borrow_mut(HashMap::clear);
    }

    fn client_reset(&self) {
        DRAWN_IN_IT.with_borrow_mut(HashMap::clear);
        SHOWN_AS.with_borrow_mut(Boxes::clear);
        EDGE.set(None);
    }

    fn render_frame(&self, _host: &mut dyn ClientHost, partial: f32) {
        PARTIAL.set(partial);
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        let now = TICKS.get() + 1;
        TICKS.set(now);
        let own = host.local_player();
        FLIES.set(
            own.filter(|p| p.abilities(host).is_some_and(|a| a.flying))
                .map(|p| p.entity()),
        );
        SHOWN_AS.with_borrow_mut(|b| {
            b.tick(|id| (host.entity(id)).is_some_and(|e| hides(&*host, e)));
        });
        let hiding = own.is_some_and(|p| hides(&*host, p.entity()));
        EDGE.with_borrow_mut(|e| {
            let now = now as f64;
            e.get_or_insert_with(|| ExpChase::starting_at(0.0, now))
                .chase(f32::from(u8::from(hiding)), 0.25, now);
        });
    }

    fn player_tick(&self, host: HostSide, event: &mut PlayerTickPostEvent) {
        let HostSide::Server(host) = host else {
            return;
        };
        let player = event.player;
        let started = if hides(&*host, player.entity()) {
            HIDING.with_borrow_mut(|h| h.insert(player.uuid()))
        } else {
            HIDING.with_borrow_mut(|h| h.remove(&player.uuid()));
            false
        };
        if started {
            super::advancements::hides_as_box(host, player);
        }
    }

    /// Hurt by whom it lost, a mob turns on them again.
    fn living_incoming_damage(
        &self,
        _level: &mut dyn crate::platform::HitHost,
        event: &mut crate::platform::LivingIncomingDamageEvent<'_>,
    ) -> Flow {
        let (hurt, by) = (event.entity as u32, event.source.causing);
        LOST.with_borrow_mut(|l| {
            if l.get(&hurt).is_some_and(|l| l.who as i32 == by) {
                l.remove(&hurt);
            }
        });
        Flow::Continue
    }
}
