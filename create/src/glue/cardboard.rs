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
    Identifier, ItemDisplayContext, ItemKey, ItemStack, LayerTarget, LevelRef,
    LivingChangeTargetEvent, LivingVisibilityEvent, PlayerModel, PlayerTickPostEvent, Pose,
    Registrar, RegistrationContext, RenderPlayerPreEvent, RenderStateModifiers, ServerHost, Tag,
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
    /// The mobs whose revenge goal still runs for someone they lost, and the level they are in.
    static LOST: RefCell<HashMap<u32, (LevelRef, Lost)>> = RefCell::new(HashMap::new());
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
        if let Some(level) = entity.level(host).filter(|_| avenging) {
            let who = who.id();
            LOST.with_borrow_mut(|l| {
                let calmed = calmed || (l.get(&id)).is_some_and(|(_, l)| l.who == who && l.calmed);
                l.insert(id, (level, Lost { who, calmed }));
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
    let Some((_, lost)) = LOST.with_borrow(|l| l.get(&mob.id()).copied()) else {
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

    /// Lets go of the mobs of this level that are gone, or whom they lost is.
    fn level_tick(&self, lv: &mut super::server::ServerLevel<'_>) {
        LOST.with_borrow_mut(|l| {
            l.retain(|&mob, (level, lost)| {
                *level != lv.level || [mob, lost.who].iter().all(|&e| lv.host.entity(e).is_some())
            });
        });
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
        hurt(event.entity as u32, event.source.causing as u32);
        Flow::Continue
    }
}

fn hurt(mob: u32, by: u32) {
    LOST.with_borrow_mut(|l| {
        if l.get(&mob).is_some_and(|(_, l)| l.who == by) {
            l.remove(&mob);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{Hunt, LevelView, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::__private::{DamageContainerBackend, DamageContainerRead};
    use crate::platform::{
        DamageContainer, DamageContainerView, HurtSource, LivingRef, MobRef, Reduction, Victim,
    };

    const HIDER: u128 = 0xA11CE;
    const TALL: [f32; 3] = [0.6, 1.5, 1.27];

    /// Runs `f` as the test `test` with a player in the whole set.
    fn run(test: &str, f: impl FnOnce(&mut TestServer, EntityRef)) {
        let test = format!("glue::cardboard::tests::{test}");
        isolated_assembly(&test, || {
            let (mut s, world) = TestServer::with_create(
                &[],
                &[&rules::PIECES[..], &["minecraft:leather_boots"]].concat(),
            );
            with_test_world(world, || {
                s.join(HIDER);
                s.standing.push((HIDER, [5.0, 64.0, 0.0]));
                wear(&mut s, &[0, 1, 2, 3]);
                let hider = crate::glue::player_of(&s, HIDER).unwrap().entity();
                f(&mut s, hider);
            });
        });
    }

    fn wear(s: &mut TestServer, pieces: &[usize]) {
        s.worn = (pieces.iter())
            .map(|&i| (HIDER, ARMOR[i], s.stack(rules::PIECES[i], 1)))
            .collect();
    }

    /// The player crouches or stands up, and ticks.
    fn crouch(s: &mut TestServer, crouches: bool) {
        s.sneaking = crouches;
        let player = crate::glue::player_of(&*s, HIDER).unwrap();
        let call = crate::platform::__private::PlayerTickPostCall { player };
        crate::platform::dispatch_player_tick_post(HostSide::Server(s), call);
    }

    fn size(s: &TestServer, who: EntityRef, pose: Pose) -> [f32; 3] {
        let mut size = TALL;
        crate::platform::dispatch_entity_size(s, who, pose, TALL, &mut size);
        size
    }

    /// A mob of `kind` after `hunted`, which hurt it.
    fn hunter(s: &mut TestServer, kind: &str, hunted: EntityRef, nbt: Compound) -> EntityRef {
        let mob = s.mob(kind, 50 + s.hunts.len() as u128, nbt);
        let hunt = Hunt {
            target: Some(hunted),
            attacker: Some(hunted),
            avenging: true,
        };
        s.hunts.insert(mob, hunt);
        mob
    }

    fn ticks(s: &mut TestServer, mob: EntityRef, ticks: i32) {
        s.ticks = ticks;
        entity_ticked(s, mob.id());
    }

    /// Whether `mob` may turn on `who`, who stands five blocks off.
    fn turns_on(s: &TestServer, mob: EntityRef, who: EntityRef) -> bool {
        let mut target = Some(LivingRef::new(who));
        let mut cancel = false;
        let call = crate::platform::__private::LivingChangeTargetCall {
            mob: MobRef::new(mob),
            original_target: None,
            new_target: &mut target,
            is_brain: false,
            cancel: &mut cancel,
        };
        crate::platform::dispatch_living_change_target(s, call);
        !cancel
    }

    /// What a blow is worth, which nothing here asks.
    struct Blow;

    #[rustfmt::skip]
    impl DamageContainerRead for Blow {
        fn original(&self) -> f32 { 1.0 }
        fn new_damage(&self) -> f32 { 1.0 }
        fn blocked(&self) -> f32 { 0.0 }
        fn shield_damage(&self) -> f32 { 0.0 }
        fn post_attack_invulnerability_ticks(&self) -> i32 { 0 }
        fn should_cause_side_effects(&self) -> bool { true }
        fn inflicted(&self) -> f32 { 0.0 }
        fn health_damage(&self) -> f32 { 0.0 }
        fn reduction(&self, _: Reduction) -> f32 { 0.0 }
    }

    impl DamageContainerBackend for Blow {
        fn set_new_damage(&mut self, _: f32) {}
        fn set_post_attack_invulnerability_ticks(&mut self, _: i32) {}
        fn add_reduction_modifier(
            &mut self,
            _: Reduction,
            _: Option<&'static str>,
            _: Box<dyn FnMut(DamageContainerView<'_>, f32) -> f32>,
        ) {
        }
    }

    /// The entity `by` hits `mob`.
    fn hit(s: &TestServer, mob: EntityRef, by: u32) {
        let source = HurtSource {
            damage_type: "minecraft:player_attack",
            causing: by as i32,
            direct: by as i32,
            direct_type: None,
            position: None,
        };
        let victim = Victim {
            position: [0.0; 3],
            view: [0.0; 3],
        };
        let (mut blow, mut spared) = (Blow, false);
        let call = crate::platform::__private::LivingIncomingDamageCall {
            entity: mob.id() as i32,
            kind: "minecraft:zombie",
            source: &source,
            victim: &victim,
            weapon: None,
            causing_weapon: None,
            container: DamageContainer::new(&mut blow),
            canceled: &mut spared,
        };
        crate::platform::dispatch_living_incoming_damage(&mut LevelView(s), call);
    }

    #[test]
    fn only_who_crouches_in_the_whole_set_is_a_box() {
        run("only_who_crouches_in_the_whole_set_is_a_box", |s, hider| {
            assert_eq!(size(s, hider, Pose::Crouching), [0.6, 0.8, 0.6]);
            assert_eq!(size(s, hider, Pose::Standing), TALL);
            for missing in 0..4 {
                let rest: Vec<usize> = (0..4).filter(|i| *i != missing).collect();
                wear(s, &rest);
                assert_eq!(size(s, hider, Pose::Crouching), TALL, "without {missing}");
            }
            wear(s, &[0, 1, 2, 3]);
            s.worn[3].2 = s.stack("minecraft:leather_boots", 1);
            assert_eq!(size(s, hider, Pose::Crouching), TALL, "other boots");
            wear(s, &[0, 1, 2, 3]);
            for flying in [false, true] {
                let may = crate::platform::__private::built::PlayerAbilities {
                    flying,
                    invulnerable: false,
                    may_fly: true,
                    instabuild: false,
                    may_build: true,
                    fly_speed: 0.05,
                    walk_speed: 0.1,
                };
                s.abilities = Some(may.into());
                let low = size(s, hider, Pose::Crouching) != TALL;
                assert_eq!(low, !flying, "flying: {flying}");
            }
        });
    }

    #[test]
    fn a_mob_loses_who_hides_and_is_looked_at_every_16_ticks() {
        run(
            "a_mob_loses_who_hides_and_is_looked_at_every_16_ticks",
            |s, hider| {
                let zombie = hunter(s, "minecraft:zombie", hider, Compound::new());
                let target = |s: &TestServer| s.hunts[&zombie].target;
                ticks(s, zombie, 16);
                assert_eq!(target(s), Some(hider), "in sight");
                crouch(s, true);
                ticks(s, zombie, 17);
                assert_eq!(target(s), Some(hider), "not its turn");
                ticks(s, zombie, 32);
                assert_eq!(target(s), None);
            },
        );
    }

    #[test]
    fn a_hidden_player_is_not_seen() {
        run("a_hidden_player_is_not_seen", |s, hider| {
            let seen = |s: &TestServer| {
                let mut visibility = 1.0;
                let living = LivingRef::new(hider);
                crate::platform::dispatch_living_visibility(s, living, None, &mut visibility);
                visibility
            };
            crouch(s, false);
            assert_eq!(seen(s), 1.0);
            crouch(s, true);
            assert_eq!(seen(s), 0.0);
        });
    }

    #[test]
    fn a_mob_out_for_revenge_does_not_find_who_it_lost() {
        run(
            "a_mob_out_for_revenge_does_not_find_who_it_lost",
            |s, hider| {
                let zombie = hunter(s, "minecraft:zombie", hider, Compound::new());
                s.place_mob(zombie, [0.0, 64.0, 0.0]);
                crouch(s, true);
                assert!(turns_on(s, zombie, hider), "not lost yet");
                ticks(s, zombie, 16);
                assert!(!turns_on(s, zombie, hider));
                assert!(turns_on(s, zombie, zombie), "someone else");
                s.place_mob(zombie, [4.0, 64.0, 0.0]);
                assert!(turns_on(s, zombie, hider), "beside them");
                s.place_mob(zombie, [0.0, 64.0, 0.0]);
                crouch(s, false);
                assert!(turns_on(s, zombie, hider), "stood up");

                // Hurt by them again, or once its revenge is over, it has lost no one.
                crouch(s, true);
                for over in [false, true] {
                    s.hunts.get_mut(&zombie).unwrap().avenging = true;
                    ticks(s, zombie, 32);
                    assert!(!turns_on(s, zombie, hider));
                    if over {
                        s.hunts.get_mut(&zombie).unwrap().avenging = false;
                        ticks(s, zombie, 48);
                    } else {
                        hit(s, zombie, 1);
                        assert!(!turns_on(s, zombie, hider), "hurt by another");
                        hit(s, zombie, hider.id());
                    }
                    assert!(turns_on(s, zombie, hider), "over: {over}");
                }
            },
        );
    }

    #[test]
    fn a_neutral_mob_calms_down() {
        run("a_neutral_mob_calms_down", |s, hider| {
            let angry_at = |id: u128| {
                let id = [96, 64, 32, 0].map(|by| (id >> by) as u32 as i32);
                Compound::from([
                    ("anger_end_time".into(), Tag::Long(900)),
                    ("angry_at".into(), Tag::IntArray(id.to_vec())),
                ])
            };
            let anger = |s: &mut TestServer, mob: EntityRef| {
                let nbt = mob.nbt(s).unwrap();
                nbt.get(&"anger_end_time".into()).cloned()
            };
            let wolf = hunter(s, "minecraft:wolf", hider, angry_at(7));
            let bee = hunter(s, "minecraft:bee", hider, angry_at(HIDER));
            let other = hunter(s, "minecraft:bee", hider, angry_at(7));
            for mob in [bee, other] {
                s.hunts.insert(mob, Hunt::default());
            }
            let zombie = hunter(s, "minecraft:zombie", hider, angry_at(HIDER));
            let all = [wolf, bee, other, zombie];
            crouch(s, false);
            for mob in all {
                ticks(s, mob, 16);
                assert_eq!(anger(s, mob), Some(Tag::Long(900)));
            }
            crouch(s, true);
            for (mob, left) in all.into_iter().zip([-1, -1, 900, 900]) {
                ticks(s, mob, 32);
                assert_eq!(anger(s, mob), Some(Tag::Long(left)), "{mob:?}");
            }
            // It has no quarrel left, stood up or not.
            crouch(s, false);
            for mob in [wolf, zombie] {
                s.place_mob(mob, [0.0, 64.0, 0.0]);
            }
            assert!(!turns_on(s, wolf, hider));
            assert!(turns_on(s, zombie, hider));
            // Whom it is angry at may hide no more.
            bee.merge_nbt(s, angry_at(HIDER));
            ticks(s, bee, 48);
            assert_eq!(anger(s, bee), Some(Tag::Long(900)));
        });
    }

    #[test]
    fn a_mob_that_is_gone_is_forgotten() {
        run("a_mob_that_is_gone_is_forgotten", |s, hider| {
            let [stays, goes] =
                [0, 1].map(|_| hunter(s, "minecraft:zombie", hider, Compound::new()));
            crouch(s, true);
            for mob in [stays, goes] {
                ticks(s, mob, 16);
            }
            let left = |s: &mut TestServer| {
                Cardboard.level_tick(&mut s.level());
                let mut left = LOST.with_borrow(|l| l.keys().copied().collect::<Vec<_>>());
                left.sort_unstable();
                left
            };
            assert_eq!(left(s), [stays.id(), goes.id()]);
            s.take_mob(goes);
            assert_eq!(left(s), [stays.id()]);
            // What is out of sight here may stand in the level that isn't ticked.
            s.take_mob(stays);
            s.nether = true;
            let nether = &mut crate::glue::server::ServerLevel::new(s, "minecraft:the_nether");
            Cardboard.level_tick(nether.as_mut().unwrap());
            assert_eq!(LOST.with_borrow(HashMap::len), 1);
            assert!(left(s).is_empty());

            let left_behind = hunter(s, "minecraft:zombie", hider, Compound::new());
            ticks(s, left_behind, 16);
            assert_eq!(left(s), [left_behind.id()]);
            s.everyone_leaves();
            assert!(left(s).is_empty());
        });
    }
}
