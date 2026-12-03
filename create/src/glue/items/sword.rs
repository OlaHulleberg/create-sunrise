//! The cardboard sword: it bonks instead of hurting (`CardboardSwordItem`), knocking the target
//! back as a blow would, slowing creatures it hits (`MobCategory.CREATURE`/`MISC`, players not)
//! and the attacker, as hard as the attacker's `ATTACK_KNOCKBACK` + 2, the sword's Knockback
//! level and a sprint make it, less the target’s knockback resistance.
//! `CardboardSwordItem` also stops the attacker’s sprint after a positive-strength blow.

use super::{Item, held, is};
use crate::platform::{
    ActiveEffect, AttackEntityEvent, Flow, Hand, LeftClickBlockEvent, MobCategory, ServerHost,
    SoundSource,
};

/// `EntityTypeTags.ARTHROPOD` (vanilla 26.3's `entity_type/arthropod`).
const ARTHROPODS: &str = "minecraft:arthropod";

/// A left click on a block with the sword in the main hand: the bonk.
pub(super) fn left_click(host: &mut dyn ServerHost, event: &LeftClickBlockEvent) {
    let Some(player) = host.players().acting_player() else {
        return;
    };
    if !is(
        held(&*host, player, Hand::Main).as_ref(),
        Item::CardboardSword,
    ) {
        return;
    }
    let Some(level) = player.level(&*host) else {
        return;
    };
    let at = event.pos.map(|v| f64::from(v) + 0.5);
    level.play_sound(
        host,
        "create:cardboard_bonk",
        at,
        SoundSource::Players,
        0.5,
        1.85,
        Some(player),
    );
}

/// `cardboardSwordsMakeNoiseOnClick`: the starting click sounds locally immediately.
pub(super) fn client_mining(
    host: &dyn crate::platform::ClientHost,
    event: &crate::platform::ClientMiningPredictEvent,
) {
    if !event.prediction.starting {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    if !is(
        held(host, player, Hand::Main).as_ref(),
        Item::CardboardSword,
    ) {
        return;
    }
    let at = event.prediction.pos.map(|v| f64::from(v) + 0.5);
    host.play_local_sound(
        &crate::platform::SoundPlay::at("create:cardboard_bonk", SoundSource::Players, at)
            .with_volume(0.5)
            .with_pitch(1.85),
        0,
    );
}

/// `CardboardSwordItem.cardboardSwordsCannotHurtYou`: a cardboard sword in the main hand bonks a
/// living target other than an arthropod instead of hurting it.
pub(super) fn attack(host: &mut dyn ServerHost, event: &AttackEntityEvent<'_>) -> Flow {
    let Some(player) = host.players().acting_player() else {
        return Flow::Continue;
    };
    if !is(
        held(&*host, player, Hand::Main).as_ref(),
        Item::CardboardSword,
    ) || host.entity_type_in_tag(event.kind, ARTHROPODS)
    {
        return Flow::Continue;
    }
    let Some(target) = u32::try_from(event.entity)
        .ok()
        .and_then(|id| host.entity(id))
        .filter(|e| host.living(*e).is_some())
    else {
        return Flow::Continue;
    };
    if let (Some(level), Some(at)) = (player.level(&*host), player.entity().position(&*host)) {
        level.play_sound(
            host,
            "create:cardboard_bonk",
            at,
            SoundSource::Players,
            0.75,
            1.85,
            None,
        );
    }
    knock_back(host, player, target);
    if event.kind != "minecraft:player" {
        slow_creature(host, target);
    }
    Flow::Cancel
}

/// `MobEffectInstance(MOVEMENT_SLOWDOWN, 60, 9, true, false, false)` on a creature or a
/// `MISC` mob the sword hits (players are left out by the caller).
fn slow_creature(host: &mut dyn ServerHost, target: crate::platform::EntityRef) {
    if !matches!(
        target.classification(&*host),
        Some(MobCategory::Creature | MobCategory::Misc)
    ) {
        return;
    }
    let (Some(living), Some(key)) = (host.living(target), host.effect_key("minecraft:slowness"))
    else {
        return;
    };
    living.add_effect(host, &ActiveEffect::new(key, 60, 9, true, false, false));
}

/// The knockback of `player.attack()`, without the hurt: `ATTACK_KNOCKBACK` (0) + 2, one more
/// for a sprinting blow, through `LivingEntity.knockback(strength / 2, sin yaw, -cos yaw)`;
/// then the attacker's own motion is cut to 0.6 across.
fn knock_back(
    host: &mut dyn ServerHost,
    player: crate::platform::PlayerRef,
    target: crate::platform::EntityRef,
) {
    let attacker = player.entity();
    target.stop_riding(host);
    let yaw = attacker.rotation(&*host).map_or(0.0, |r| r[0]).to_radians();
    // A sprinting blow, charged past 0.9 (`getAttackStrengthScale(0.5f)`).
    let sprinting = attacker.is_sprinting(&*host).unwrap_or(false)
        && player.attack_strength_scale(&*host, 0.5).unwrap_or(1.0) > 0.9;
    // `ATTACK_KNOCKBACK + 2`, `EnchantmentHelper.modifyKnockback` (vanilla's Knockback: one per
    // level), one more sprinting.
    let base = host
        .living(attacker)
        .and_then(|l| l.attribute_value(&*host, "minecraft:attack_knockback"))
        .unwrap_or(0.0)
        + 2.0;
    let enchanted = held(&*host, player, Hand::Main)
        .and_then(|s| super::filters::component(&*host, &s, "minecraft:enchantments"))
        .and_then(|t| match t {
            crate::platform::Tag::Compound(c) => {
                let map = match c.get(&"levels".into()) {
                    Some(crate::platform::Tag::Compound(l)) => l.clone(),
                    _ => c,
                };
                match map.get(&"minecraft:knockback".into()) {
                    Some(crate::platform::Tag::Int(i)) => Some(f64::from(*i)),
                    _ => None,
                }
            }
            _ => None,
        })
        .unwrap_or(0.0);
    let knockback = base + enchanted + if sprinting { 1.0 } else { 0.0 };
    if knockback <= 0.0 {
        return;
    }
    if let Some(living) = host.living(target) {
        living.knockback(
            host,
            knockback * 0.5,
            [f64::from(yaw.sin()), f64::from(-yaw.cos())],
        );
    }
    if let Some(v) = attacker.delta_movement(&*host) {
        let _ = attacker.set_delta_movement(host, [v[0] * 0.6, v[1], v[2] * 0.6]);
        // The attacker is a player, whose own client takes the cut motion only from a sync.
        let _ = attacker.sync_velocity(host);
    }
    attacker.set_sprinting(host, false);
}
