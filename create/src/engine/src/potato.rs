//! Create's potato cannon (`PotatoCannonItem`, `PotatoCannonProjectileType`,
//! `PotatoProjectileEntity`): its ammunition and the projectile's flight, damage and recovery.
//!
//! Only the rules: the glue (`glue/items/potato.rs`) applies them to the port's general entity.
//! The types are Create's data (`data/create/create/potato_projectile/type/*.json`).

/// `CEquipment.maxPotatoCannonShots`'s default: shots a backtank's air pays for.
pub const MAX_SHOTS: i32 = 200;
/// `PotatoProjectileEntity.build`: `sized(.25f, .25f)`.
pub const SIZE: f32 = 0.25;
/// `getDefaultProjectileRange`.
pub const RANGE: i32 = 15;

/// How a shot is turned when drawn (`PotatoProjectileRenderMode`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Render {
    /// `Billboard`: faces the camera.
    Billboard,
    /// `Tumble`: faces the camera, spinning about its own axes with the shot's age.
    Tumble,
    /// `TowardMotion`: points along its motion, spinning about that axis.
    TowardMotion { sprite_angle_offset: i32, spin: f32 },
}

/// A projectile type (`PotatoCannonProjectileType`) with Create's defaults filled in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub id: &'static str,
    pub items: &'static [&'static str],
    pub reload_ticks: i32,
    pub damage: i32,
    pub split: i32,
    pub knockback: f32,
    pub drag: f32,
    pub velocity: f32,
    pub gravity: f32,
    pub sound_pitch: f32,
    pub sticky: bool,
    /// `drop_stack`: what is left where it lands (none: nothing).
    pub drop: Option<&'static str>,
    /// What its `pre_entity_hit` / `on_entity_hit` / `on_block_hit` does, as Create's data
    /// names it (none: nothing more).
    pub action: Option<&'static str>,
    /// `render_mode`.
    pub render: Render,
}

const DEFAULT: Type = Type {
    id: "",
    items: &[],
    reload_ticks: 10,
    damage: 1,
    split: 1,
    knockback: 1.0,
    drag: 0.99,
    velocity: 1.0,
    gravity: 1.0,
    sound_pitch: 1.0,
    sticky: false,
    drop: None,
    action: None,
    render: Render::Billboard,
};

macro_rules! t {
    ($id:literal, [$($i:literal),*] $(, $f:ident: $v:expr)* $(,)?) => {
        Type { id: $id, items: &[$($i),*], $($f: $v,)* ..DEFAULT }
    };
}

/// Create's types in the registry's order (by id).
pub const TYPES: &[Type] = &[
    t!("apple", ["minecraft:apple"], damage: 5, knockback: 0.5, sound_pitch: 1.1, velocity: 1.45,
        render: Render::Tumble),
    t!("baked_potato", ["minecraft:baked_potato"], damage: 5, knockback: 0.5, reload_ticks: 15,
        velocity: 1.25, action: Some("set_on_fire 60"),
        render: Render::Tumble),
    t!("beetroot", ["minecraft:beetroot"], damage: 2, knockback: 0.1, reload_ticks: 5,
        sound_pitch: 1.6, velocity: 1.6,
        render: Render::TowardMotion { sprite_angle_offset: 140, spin: 2.0 }),
    t!("blaze_cake", ["create:blaze_cake"], damage: 15, knockback: 0.3, reload_ticks: 20,
        sticky: true, velocity: 1.1, action: Some("set_on_fire 240"),
        render: Render::Tumble),
    t!("cake", ["minecraft:cake"], damage: 8, knockback: 0.1, reload_ticks: 15, sticky: true,
        velocity: 1.1,
        render: Render::Tumble),
    t!("carrot", ["minecraft:carrot"], damage: 4, knockback: 0.3, reload_ticks: 12,
        sound_pitch: 1.5, velocity: 1.45, action: Some("plant_crop minecraft:carrots"),
        render: Render::TowardMotion { sprite_angle_offset: 140, spin: 1.0 }),
    t!("chocolate_berry", ["create:chocolate_glazed_berries"], damage: 4, knockback: 0.2,
        sound_pitch: 1.25, split: 3, velocity: 1.05,
        render: Render::Tumble),
    t!("chorus_fruit", ["minecraft:chorus_fruit"], damage: 3, knockback: 0.05, reload_ticks: 15,
        velocity: 1.2, action: Some("chorus_teleport 20"),
        render: Render::Tumble),
    t!("enchanted_golden_apple", ["minecraft:enchanted_golden_apple"], knockback: 0.05,
        reload_ticks: 100, sound_pitch: 1.1, velocity: 1.45, action: Some("food_effects"),
        render: Render::Tumble),
    t!("fallback", [], damage: 0),
    t!("fish", ["minecraft:cod", "minecraft:cooked_cod", "minecraft:salmon",
        "minecraft:cooked_salmon", "minecraft:tropical_fish"], damage: 4, knockback: 0.6,
        sound_pitch: 1.3, sticky: true, velocity: 1.3,
        render: Render::TowardMotion { sprite_angle_offset: 140, spin: 1.0 }),
    t!("glistering_melon", ["minecraft:glistering_melon_slice"], damage: 5, knockback: 0.1,
        reload_ticks: 8, sound_pitch: 1.5, velocity: 1.45,
        action: Some("potion_effect minecraft:glowing 1 100"),
        render: Render::Tumble),
    t!("glow_berry", ["minecraft:glow_berries"], damage: 2, knockback: 0.05, sound_pitch: 1.2,
        split: 2, velocity: 1.05, action: Some("potion_effect minecraft:glowing 1 200"),
        render: Render::Tumble),
    t!("golden_apple", ["minecraft:golden_apple"], knockback: 0.05, reload_ticks: 100,
        sound_pitch: 1.1, velocity: 1.45, action: Some("cure_zombie_villager"),
        render: Render::Tumble),
    t!("golden_carrot", ["minecraft:golden_carrot"], damage: 12, knockback: 0.5,
        reload_ticks: 15, sound_pitch: 1.5, velocity: 1.45,
        render: Render::TowardMotion { sprite_angle_offset: 140, spin: 2.0 }),
    t!("honeyed_apple", ["create:honeyed_apple"], damage: 6, knockback: 0.1, reload_ticks: 15,
        sound_pitch: 1.1, velocity: 1.35, action: Some("potion_effect minecraft:slowness 2 160"),
        render: Render::Tumble),
    t!("melon_block", ["minecraft:melon"], damage: 8, knockback: 2.0, reload_ticks: 20,
        sound_pitch: 0.9, velocity: 0.95, action: Some("place_block_on_ground minecraft:melon"),
        render: Render::Tumble),
    t!("melon_slice", ["minecraft:melon_slice"], damage: 3, knockback: 0.1, reload_ticks: 8,
        sound_pitch: 1.5, velocity: 1.45,
        render: Render::Tumble),
    t!("poison_potato", ["minecraft:poisonous_potato"], damage: 5, knockback: 0.05,
        reload_ticks: 15, velocity: 1.25, action: Some("potion_effect minecraft:poison 1 160"),
        render: Render::Tumble),
    t!("potato", ["minecraft:potato"], damage: 5, knockback: 1.5, reload_ticks: 15,
        velocity: 1.25, action: Some("plant_crop minecraft:potatoes"),
        render: Render::Tumble),
    t!("pufferfish", ["minecraft:pufferfish"], damage: 4, knockback: 0.4, sound_pitch: 1.1,
        sticky: true, velocity: 1.1, action: Some("food_effects"),
        render: Render::TowardMotion { sprite_angle_offset: 140, spin: 1.0 }),
    t!("pumpkin_block", ["minecraft:pumpkin"], damage: 6, knockback: 2.0, reload_ticks: 15,
        sound_pitch: 0.9, velocity: 0.95, action: Some("place_block_on_ground minecraft:pumpkin"),
        render: Render::Tumble),
    t!("pumpkin_pie", ["minecraft:pumpkin_pie"], damage: 7, knockback: 0.05, reload_ticks: 15,
        sound_pitch: 1.1, sticky: true, velocity: 1.1,
        render: Render::Tumble),
    t!("suspicious_stew", ["minecraft:suspicious_stew"], damage: 3, knockback: 0.2,
        reload_ticks: 40, velocity: 0.8, drop: Some("minecraft:bowl"),
        action: Some("suspicious_stew"),
        render: Render::TowardMotion { sprite_angle_offset: 140, spin: 1.0 }),
    t!("sweet_berry", ["minecraft:sweet_berries"], damage: 3, knockback: 0.1, sound_pitch: 1.25,
        split: 3, velocity: 1.05,
        render: Render::Tumble),
];

/// `getTypeForItem`: the first type listing the item (none: not ammunition).
pub fn type_for(item: &str) -> Option<&'static Type> {
    TYPES.iter().find(|t| t.items.contains(&item))
}

/// `setItem`'s fallback for an item no type lists.
pub fn fallback() -> &'static Type {
    TYPES.iter().find(|t| t.id == "fallback").expect("fallback")
}

fn norm(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-4 { [0.0; 3] } else { v.map(|c| c / l) }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `ShootableGadgetItemMethods.getGunBarrelVec`: a point before the eyes, the right hand's
/// `forward` mirrored for the left one (`flip`), turned by pitch then yaw (degrees).
pub fn barrel(
    eye: [f64; 3],
    yaw: f32,
    pitch: f32,
    right_hand: bool,
    forward: [f64; 3],
) -> [f64; 3] {
    let yaw = (f64::from(yaw) / -180.0 * std::f64::consts::PI) as f32;
    let pitch = (f64::from(pitch) / -180.0 * std::f64::consts::PI) as f32;
    let flip = if right_hand { -1.0 } else { 1.0 };
    let v = [flip * forward[0], forward[1], forward[2]];
    // `Vec3.xRot`, then `yRot`.
    let (c, s) = (f64::from(pitch.cos()), f64::from(pitch.sin()));
    let v = [v[0], v[1] * c + v[2] * s, v[2] * c - v[1] * s];
    let (c, s) = (f64::from(yaw.cos()), f64::from(yaw.sin()));
    let v = [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s];
    [eye[0] + v[0], eye[1] + v[1], eye[2] + v[2]]
}

/// `PotatoCannonItem.use`'s motion: the look corrected toward the barrel, normalized, × 2 × the
/// type's velocity.
pub fn motion(look: [f64; 3], correction: [f64; 3], t: &Type) -> [f64; 3] {
    let n = norm([
        look[0] + correction[0],
        look[1] + correction[1],
        look[2] + correction[2],
    ]);
    n.map(|c| c * 2.0 * f64::from(t.velocity))
}

/// `ProjectileUtil.getEntityHitResult` as Create's projectile (an `AbstractHurtingProjectile`
/// on 1.21.1) calls it: from `from` to `to`, the nearest of `boxes` (each id with its box's
/// corners) grown by the margin (`0.3`, from the first tick) that the line meets, or that holds
/// `from`; where the line enters it.
pub const HIT_MARGIN: f64 = 0.3;

pub fn entity_hit<T>(
    from: [f64; 3],
    to: [f64; 3],
    boxes: impl IntoIterator<Item = (T, [[f64; 3]; 2])>,
    margin: f64,
) -> Option<(T, [f64; 3])> {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let mut best: Option<(f64, T, [f64; 3])> = None;
    for (id, [lo, hi]) in boxes {
        let lo = lo.map(|v| v - margin);
        let hi = hi.map(|v| v + margin);
        let inside = (0..3).all(|i| from[i] >= lo[i] && from[i] <= hi[i]);
        let t = if inside {
            Some(0.0)
        } else {
            // The slab test: where the segment enters the box, if it does within it.
            let (mut t0, mut t1) = (0.0f64, 1.0f64);
            let mut meets = true;
            for i in 0..3 {
                if d[i].abs() < 1e-12 {
                    if from[i] < lo[i] || from[i] > hi[i] {
                        meets = false;
                        break;
                    }
                    continue;
                }
                let (a, b) = ((lo[i] - from[i]) / d[i], (hi[i] - from[i]) / d[i]);
                let (a, b) = if a < b { (a, b) } else { (b, a) };
                t0 = t0.max(a);
                t1 = t1.min(b);
                if t0 > t1 {
                    meets = false;
                    break;
                }
            }
            meets.then_some(t0)
        };
        if let Some(t) = t
            && best.as_ref().is_none_or(|(bt, ..)| t < *bt)
        {
            best = Some((t, id, [0, 1, 2].map(|i| from[i] + d[i] * t)));
        }
    }
    best.map(|(_, id, at)| (id, at))
}

/// `VecHelper.lookAt`: `vec` in the frame whose forward is `fwd`.
fn look_at(vec: [f64; 3], fwd: [f64; 3]) -> [f64; 3] {
    let fwd = norm(fwd);
    let mut up = [0.0, 1.0, 0.0];
    let dot = fwd[1];
    if dot.abs() > 1.0 - 1.0e-3 {
        up = [0.0, 0.0, if dot > 0.0 { 1.0 } else { -1.0 }];
    }
    let right = norm(cross(fwd, up));
    let up = norm(cross(right, fwd));
    [0, 1, 2].map(|i| vec[0] * right[i] + vec[1] * up[i] + vec[2] * fwd[i])
}

/// `VecHelper.rotate(vec, deg, Z)`.
fn rotate_z(v: [f64; 3], deg: f64) -> [f64; 3] {
    if deg == 0.0 {
        return v;
    }
    let a = (deg / 180.0 * std::f64::consts::PI) as f32;
    let (s, c) = (f64::from(a.sin()), f64::from(a.cos()));
    [v[0] * c - v[1] * s, v[1] * c + v[0] * s, v[2]]
}

/// The motions of a shot's projectiles: one, or `split` spread around the motion
/// (`sprayBase` turned `base_deg` (`360 × nextFloat`), each turned `360 / split` on plus its `imperfection`).
pub fn spray(motion: [f64; 3], t: &Type, base_deg: f32, imperfections: &[f32]) -> Vec<[f64; 3]> {
    if t.split <= 1 {
        return vec![motion];
    }
    let base = rotate_z([0.0, 0.1, 0.0], f64::from(base_deg));
    let change = 360.0 / t.split as f32;
    (0..t.split as usize)
        .map(|i| {
            let imperfection = imperfections.get(i).copied().unwrap_or(0.0);
            let offset = rotate_z(base, f64::from(i as f32 * change + imperfection));
            let o = look_at(offset, motion);
            [motion[0] + o[0], motion[1] + o[1], motion[2] + o[2]]
        })
        .collect()
}

/// `PotatoProjectileEntity.tick` in flight: gravity × the type's, then its drag
/// (`getInertia` 1: the hurting projectile's own drag is none).
pub fn fly(motion: [f64; 3], t: &Type) -> [f64; 3] {
    let m = [
        motion[0],
        motion[1] - 0.05 * f64::from(t.gravity),
        motion[2],
    ];
    m.map(|c| c * f64::from(t.drag))
}

/// `setEnchantmentEffectsFromCannon`: the chance a landed shot gives its item back.
pub fn recovery_chance(level: i32) -> f32 {
    if level > 0 {
        // A chance of one or more always succeeds, even at command-applied levels.
        (0.125 + level as f32 * 0.125).min(1.0)
    } else {
        0.0
    }
}

/// Create compares a double to the chance inclusively. Zero is not an entitlement,
/// even if the random draw is zero.
pub fn recovers(chance: f32, roll: f64) -> bool {
    chance > 0.0 && roll <= f64::from(chance)
}

/// `onHitEntity`: the damage a hit deals, and the target's invulnerability afterward when
/// the cannon reloads faster than 10 ticks.
pub fn hit(t: &Type) -> (f32, Option<i32>) {
    (
        t.damage as f32,
        (t.reload_ticks < 10).then_some(t.reload_ticks + 10),
    )
}

/// `PotatoProjectileEntity.onHitEntity`: knockback strength and `LivingEntity.knockback`
/// direction (`knockback * 0.6`, `-appliedMotion.x`, `-appliedMotion.z`) from the shot's
/// horizontal motion. None when the type has no knockback or the shot has no horizontal
/// motion (`Vec3.normalize()` threshold `1e-4`).
pub fn knockback(t: &Type, motion: [f64; 3]) -> Option<(f64, [f64; 2])> {
    if t.knockback <= 0.0 {
        return None;
    }
    let len = (motion[0] * motion[0] + motion[2] * motion[2]).sqrt();
    if !len.is_finite() || len < 1.0e-4 {
        return None;
    }
    Some((
        f64::from(t.knockback) * 0.6,
        [-motion[0] / len, -motion[2] / len],
    ))
}

/// `ShootableGadgetItemMethods.applyCooldown`: a cannon in the other hand too shortens it.
pub fn cooldown(t: &Type, gun_in_other_hand: bool) -> i32 {
    if gun_in_other_hand {
        t.reload_ticks * 2 / 3
    } else {
        t.reload_ticks
    }
}

/// `PotatoProjectileEntity.hurt`: fire (`#is_fire`) leaves a shot alone; any other damage
/// pops it.
pub fn shot_hurt_by(fire: bool) -> bool {
    !fire
}

/// `onHitEntity` on another shot: two shots both under 10 ticks old pass through each other.
pub fn shots_collide(own_age: i32, other_age: i32) -> bool {
    own_age >= 10 || other_age >= 10
}

/// `onHitEntity`: shots of different types meeting earn their owners `potato_cannon_collide`.
pub fn collide_awards(own: &Type, other: &Type) -> bool {
    own.id != other.id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shots_meet_as_in_create() {
        assert!(!shot_hurt_by(true));
        assert!(shot_hurt_by(false));
        assert!(!shots_collide(0, 9));
        assert!(shots_collide(10, 0));
        assert!(shots_collide(3, 10));
        let potato = type_for("minecraft:potato").unwrap();
        let carrot = type_for("minecraft:carrot").unwrap();
        assert!(!collide_awards(potato, potato));
        assert!(collide_awards(potato, carrot));
    }

    #[test]
    fn ammunition_is_found_by_item() {
        let potato = type_for("minecraft:potato").unwrap();
        assert_eq!((potato.damage, potato.reload_ticks), (5, 15));
        assert_eq!(potato.knockback, 1.5);
        let (strength, dir) = knockback(potato, [3.0, -5.0, 4.0]).expect("horizontal knockback");
        assert!((strength - 0.9).abs() < 1e-12);
        assert!((dir[0] + 0.6).abs() < 1e-12 && (dir[1] + 0.8).abs() < 1e-12);
        assert_eq!(knockback(potato, [0.0, -1.0, 0.0]), None);
        let melon = type_for("minecraft:melon").unwrap();
        assert!((knockback(melon, [1.0, 0.0, 0.0]).unwrap().0 - 1.2).abs() < 1e-12);
        assert_eq!(potato.drag, 0.99);
        assert_eq!(type_for("minecraft:salmon").unwrap().id, "fish");
        assert!(type_for("minecraft:dirt").is_none());
        assert_eq!(fallback().damage, 0);
        assert_eq!(
            type_for("minecraft:suspicious_stew").unwrap().drop,
            Some("minecraft:bowl")
        );
        // Each item in one type only.
        let mut all: Vec<&str> = TYPES.iter().flat_map(|t| t.items.iter().copied()).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
        assert_eq!(TYPES.len(), 25);
    }

    #[test]
    fn a_shot_hits_what_passes_within_the_margin() {
        // A chicken's box (0.4 wide) half a block beside the line: missed without the margin,
        // hit with Create's 0.3.
        let chicken = (7, [[0.3, 0.0, 4.8], [0.7, 0.7, 5.2]]);
        let (from, to) = ([0.05, 0.3, 3.0], [0.05, 0.3, 5.5]);
        assert_eq!(entity_hit(from, to, [chicken], 0.0), None);
        let (id, at) = entity_hit(from, to, [chicken], HIT_MARGIN).unwrap();
        assert_eq!(id, 7);
        assert!((at[2] - 4.5).abs() < 1e-9);
        // The nearer of two; one holding the start is hit at once.
        let near = (8, [[-0.2, 0.0, 3.9], [0.2, 0.7, 4.1]]);
        assert_eq!(
            entity_hit(from, to, [chicken, near], HIT_MARGIN).unwrap().0,
            8
        );
        let around = (9, [[-0.5, 0.0, 2.5], [0.5, 1.0, 3.5]]);
        assert_eq!(entity_hit(from, to, [around], 0.0), Some((9, from)));
    }

    #[test]
    fn shots_leave_the_barrel_and_fall() {
        // Looking south (yaw 0) level: the right hand's barrel .75 left of the eye, 1.5 ahead.
        let b = barrel([0.0, 1.62, 0.0], 0.0, 0.0, true, [0.75, -0.15, 1.5]);
        assert!(
            (b[0] + 0.75).abs() < 1e-6 && (b[1] - 1.47).abs() < 1e-6 && (b[2] - 1.5).abs() < 1e-6
        );
        let potato = type_for("minecraft:potato").unwrap();
        let m = motion([0.0, 0.0, 1.0], [0.0; 3], potato);
        assert!((m[2] - 2.5).abs() < 1e-9);
        let next = fly(m, potato);
        assert!((next[1] + 0.05 * 0.99).abs() < 1e-6 && (next[2] - 2.5 * 0.99).abs() < 1e-6);
        // Split shots fan out around the motion, each about 0.1 off it.
        let berry = type_for("minecraft:sweet_berries").unwrap();
        let s = spray(m, berry, 0.0, &[0.0, 0.0, 0.0]);
        assert_eq!(s.len(), 3);
        for v in &s {
            let d = [v[0] - m[0], v[1] - m[1], v[2] - m[2]];
            assert!(((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() - 0.1).abs() < 1e-6);
        }
        assert_eq!(spray(m, potato, 0.0, &[]), vec![m]);
        assert_eq!(recovery_chance(0), 0.0);
        assert_eq!(recovery_chance(3), 0.5);
        assert_eq!(
            hit(type_for("minecraft:beetroot").unwrap()),
            (2.0, Some(15))
        );
        assert_eq!(hit(potato).1, None);
    }

    #[test]
    fn recovery_is_inclusive_only_for_an_eligible_round() {
        assert!(!recovers(0.0, 0.0));
        assert!(recovers(0.5, 0.5));
        assert!(!recovers(0.5, 0.5_f64.next_up()));
        assert_eq!(recovery_chance(i32::MAX), 1.0);
    }

    #[test]
    fn two_cannons_shorten_reload() {
        let berry = type_for("minecraft:sweet_berries").unwrap();
        assert_eq!((cooldown(berry, false), cooldown(berry, true)), (10, 6));
    }
}
