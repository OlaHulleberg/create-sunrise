//! What a dispenser on a moving structure does with an item (`MountedDispenseBehavior`,
//! `DropperMovementBehaviour`): which of its slots fires, which behaviour an item has, and where
//! what it fires starts and how fast.

/// What a dispenser does with an item (`MountedDispenseBehavior.REGISTRY`): what
/// `AllMountedDispenseItemBehaviors` registers and the vanilla behaviours
/// `DispenserBehaviorConverter` wraps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Behaviour {
    /// `DefaultMountedDispenseBehavior`: the item is thrown out.
    Default,
    /// Armour and the like: put on who stands there, else thrown out.
    Wear,
    Shot(Shot),
    Firework,
    FireCharge,
    SpawnEgg,
    Tnt,
    Bucket,
    FullBucket,
    MobBucket(MobBucket),
    PowderSnow,
    GlassBottle,
    Potion,
    BoneMeal,
    Honeycomb,
    FlintAndSteel,
    Shears,
    Shulker,
    Boat,
    Minecart,
    ArmorStand,
    /// Completes a golem, else as [`Behaviour::Wear`], but it stays where nobody wears it.
    CarvedPumpkin,
    /// The same for a wither.
    WitherSkull,
    /// Charges a respawn anchor.
    Glowstone,
    /// Brushes an armadillo.
    Brush,
}

/// A bucket with a mob in it (`MobBucketItem`): what it lets out, and whether water comes too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MobBucket {
    pub entity: &'static str,
    pub water: bool,
}

/// A `MountedProjectileDispenseBehavior`: the entity it shoots, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub entity: &'static str,
    /// An arrow, which keeps its item under `item`; the others are thrown items.
    pub arrow: bool,
    pub power: f64,
    pub uncertainty: f64,
}

impl Behaviour {
    /// One of `AllMountedDispenseItemBehaviors`, not a vanilla one Create wraps.
    pub fn is_create_s(self) -> bool {
        matches!(
            self,
            Behaviour::Firework
                | Behaviour::FireCharge
                | Behaviour::SpawnEgg
                | Behaviour::Tnt
                | Behaviour::Bucket
                | Behaviour::GlassBottle
        ) || matches!(self, Behaviour::Shot(s) if s.entity.ends_with("_potion"))
    }
}

/// `ProjectileItem.DispenseConfig.DEFAULT`.
const POWER: f64 = 1.1;
const UNCERTAINTY: f64 = 6.0;

const fn thrown(entity: &'static str) -> Behaviour {
    Behaviour::Shot(Shot {
        entity,
        arrow: false,
        power: POWER,
        uncertainty: UNCERTAINTY,
    })
}

const fn arrow(entity: &'static str) -> Behaviour {
    Behaviour::Shot(Shot {
        entity,
        arrow: true,
        power: POWER,
        uncertainty: UNCERTAINTY,
    })
}

/// Bottles fly further and straighter.
const fn bottle(entity: &'static str) -> Behaviour {
    Behaviour::Shot(Shot {
        entity,
        arrow: false,
        power: POWER * 1.25,
        uncertainty: UNCERTAINTY * 0.5,
    })
}

const fn fish(entity: &'static str) -> Behaviour {
    Behaviour::MobBucket(MobBucket {
        entity,
        water: true,
    })
}

/// The behaviour of item `id`. Another mod's spawn egg is told by
/// its data, not its name.
pub fn behaviour(id: &str) -> Behaviour {
    // `AllFluids.registerFluidDispenseBehavior`.
    if matches!(id, "create:honey_bucket" | "create:chocolate_bucket") {
        return Behaviour::FullBucket;
    }
    let Some(name) = id.strip_prefix("minecraft:") else {
        return Behaviour::Default;
    };
    match name {
        "arrow" | "tipped_arrow" => arrow("minecraft:arrow"),
        "spectral_arrow" => arrow("minecraft:spectral_arrow"),
        "snowball" => thrown("minecraft:snowball"),
        "egg" | "blue_egg" | "brown_egg" => thrown("minecraft:egg"),
        "experience_bottle" => bottle("minecraft:experience_bottle"),
        "splash_potion" => bottle("minecraft:splash_potion"),
        "lingering_potion" => bottle("minecraft:lingering_potion"),
        "wind_charge" => Behaviour::Shot(Shot {
            entity: "minecraft:wind_charge",
            arrow: false,
            power: 1.0,
            uncertainty: 6.666_666_5,
        }),
        "firework_rocket" => Behaviour::Firework,
        "fire_charge" => Behaviour::FireCharge,
        "tnt" => Behaviour::Tnt,
        "bucket" => Behaviour::Bucket,
        "water_bucket" | "lava_bucket" => Behaviour::FullBucket,
        "cod_bucket" => fish("minecraft:cod"),
        "salmon_bucket" => fish("minecraft:salmon"),
        "tropical_fish_bucket" => fish("minecraft:tropical_fish"),
        "pufferfish_bucket" => fish("minecraft:pufferfish"),
        "axolotl_bucket" => fish("minecraft:axolotl"),
        "tadpole_bucket" => fish("minecraft:tadpole"),
        "sulfur_cube_bucket" => Behaviour::MobBucket(MobBucket {
            entity: "minecraft:sulfur_cube",
            water: false,
        }),
        "powder_snow_bucket" => Behaviour::PowderSnow,
        "glass_bottle" => Behaviour::GlassBottle,
        "potion" => Behaviour::Potion,
        "bone_meal" => Behaviour::BoneMeal,
        "honeycomb" => Behaviour::Honeycomb,
        "flint_and_steel" => Behaviour::FlintAndSteel,
        "shears" => Behaviour::Shears,
        "carved_pumpkin" => Behaviour::CarvedPumpkin,
        "wither_skeleton_skull" => Behaviour::WitherSkull,
        "glowstone" => Behaviour::Glowstone,
        "brush" => Behaviour::Brush,
        "armor_stand" => Behaviour::ArmorStand,
        "minecart"
        | "chest_minecart"
        | "furnace_minecart"
        | "hopper_minecart"
        | "tnt_minecart"
        | "command_block_minecart" => Behaviour::Minecart,
        _ if name.ends_with("_spawn_egg") => Behaviour::SpawnEgg,
        _ if name.ends_with("shulker_box") => Behaviour::Shulker,
        _ if name.ends_with("_boat") || name.ends_with("_raft") => Behaviour::Boat,
        _ => Behaviour::Default,
    }
}

/// A blockstate as the patterns of golems and the wither tell them apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Air,
    Snow,
    Iron,
    Copper,
    /// `#minecraft:wither_summon_base_blocks`.
    Soul,
    Other,
}

/// `CarvedPumpkinBlock.canSpawnGolem`: whether the blocks around `[0; 3]`, where the pumpkin
/// goes, are a snow, iron or copper golem but for its head.
pub fn golem_waits(at: impl Fn([i32; 3]) -> Part) -> bool {
    pattern(&at, &[" ", "#", "#"], Part::Snow)
        || pattern(&at, &["~ ~", "###", "~#~"], Part::Iron)
        || pattern(&at, &[" ", "#"], Part::Copper)
}

/// `WitherSkullBlock.canSpawnMob`: whether they are a wither's body.
pub fn wither_waits(at: impl Fn([i32; 3]) -> Part) -> bool {
    pattern(&at, &["   ", "###", "~#~"], Part::Soul)
}

/// `BlockPattern.find` of one layer from `[0; 3]`: `#` is `body`, `~` air and a space anything,
/// lying any way round.
fn pattern(at: &impl Fn([i32; 3]) -> Part, rows: &[&str], body: Part) -> bool {
    use crate::kinetics::Dir;
    let most = rows.len().max(rows[0].len()) as i32;
    let fits = |start: [i32; 3], up: [i32; 3], right: [i32; 3]| {
        rows.iter().enumerate().all(|(down, row)| {
            row.chars().enumerate().all(|(along, c)| {
                let part = || {
                    at([0, 1, 2].map(|i| start[i] - up[i] * down as i32 + right[i] * along as i32))
                };
                match c {
                    '#' => part() == body,
                    '~' => part() == Part::Air,
                    _ => true,
                }
            })
        })
    };
    let starts = (0..most.pow(3)).map(|n| [n / most / most, n / most % most, n % most]);
    let mut turned = starts.flat_map(|start| {
        Dir::ALL.into_iter().flat_map(move |up| {
            let across = move |right: &Dir| right.axis() != up.axis();
            let rights = Dir::ALL.into_iter().filter(across);
            rights.map(move |right| (start, up.offset(), right.offset()))
        })
    });
    turned.any(|(start, up, right)| fits(start, up, right))
}

/// Someone in front of a dispenser, as it asks who may wear an item.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wearer<'a> {
    /// Its entity type.
    pub kind: &'a str,
    /// A player, not a spectator.
    pub player: bool,
    /// An armour stand: its arms, and its `DisabledSlots`.
    pub stand: Option<(bool, i32)>,
    pub baby: bool,
    /// None for one that can't be tamed.
    pub tamed: Option<bool>,
    /// `Mob.canPickUpLoot`.
    pub picks_up: bool,
}

/// `LivingEntity.canEquipWithDispenser` for slot `slot`, where it is empty and the item is for it.
pub fn wears(slot: &str, w: &Wearer<'_>) -> bool {
    const SLOTS: [&str; 6] = ["mainhand", "feet", "legs", "chest", "head", "offhand"];
    let animal = matches!(slot, "body" | "saddle");
    if let Some((arms, disabled)) = w.stand {
        let bit = SLOTS.iter().position(|s| *s == slot);
        return bit.is_some_and(|b| disabled & (1 << b) == 0 && (arms || !matches!(b, 0 | 5)));
    }
    if animal {
        let name = w.kind.strip_prefix("minecraft:").unwrap_or(w.kind);
        // `AbstractHorse` asks no foal to be grown; a wolf has no rule of its own.
        let foal = matches!(
            name,
            "horse"
                | "donkey"
                | "mule"
                | "skeleton_horse"
                | "zombie_horse"
                | "llama"
                | "trader_llama"
        );
        return match name {
            "wolf" => w.picks_up,
            _ => !w.player && (foal || !w.baby) && w.tamed != Some(false),
        };
    }
    w.player || w.picks_up
}

/// `TropicalFish`'s `Variant` of a bucket's components: its pattern and the colours of its body
/// and pattern.
pub fn tropical_fish(pattern: &str, body: i32, over: i32) -> Option<i32> {
    const PATTERNS: [&str; 12] = [
        "kob",
        "sunstreak",
        "snooper",
        "dasher",
        "brinely",
        "spotty",
        "flopper",
        "stripey",
        "glitter",
        "blockfish",
        "betty",
        "clayfish",
    ];
    let i = PATTERNS.iter().position(|p| *p == pattern)? as i32;
    Some((i / 6) | ((i % 6) << 8) | (body << 16) | (over << 24))
}

/// `Axolotl.Variant`'s number.
pub fn axolotl(variant: &str) -> Option<i32> {
    const VARIANTS: [&str; 5] = ["lucy", "wild", "gold", "cyan", "blue"];
    Some(VARIANTS.iter().position(|v| *v == variant)? as i32)
}

/// `SkullBlock.ROTATION` of a skull a dispenser pointing `facing` puts down.
pub fn skull_rotation(facing: crate::kinetics::Dir) -> &'static str {
    use crate::kinetics::Dir;
    match facing {
        Dir::West => "4",
        Dir::North => "8",
        Dir::East => "12",
        Dir::South | Dir::Up | Dir::Down => "0",
    }
}

/// `DropperMovementBehaviour.getSlot`: the slots that may fire, of slots with these counts and
/// stack sizes. The last item of a stack stays as the slot's pattern: `top_off(slot, needed)`
/// brings more of it from the structure's storage and says how many came, and with none the slot
/// is passed over.
pub fn loaded(
    slots: &[Option<(u32, u32)>],
    mut top_off: impl FnMut(usize, u32) -> u32,
) -> Vec<usize> {
    let mut filled = Vec::new();
    for (i, slot) in slots.iter().enumerate() {
        let Some((count, max)) = *slot else { continue };
        if count == 1 && max != 1 && top_off(i, max - count) == 0 {
            continue;
        }
        filled.push(i);
    }
    filled
}

fn along(pos: [i32; 3], facing: [f64; 3], by: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| f64::from(pos[i]) + facing[i] * by + 0.5)
}

/// `DefaultMountedDispenseBehavior.spawnItem`: where an item thrown from block `pos` along
/// `facing` starts, `vertical` when that is nearest to up or down.
pub fn item_position(pos: [i32; 3], facing: [f64; 3], vertical: bool) -> [f64; 3] {
    let [x, y, z] = along(pos, facing, 1.0);
    [x, y - if vertical { 0.125 } else { 0.15625 }, z]
}

/// Its motion: `roll` in 0..1 and one `nextGaussian` an axis.
pub fn item_motion(facing: [f64; 3], motion: [f64; 3], roll: f64, gauss: [f64; 3]) -> [f64; 3] {
    const SPEED: f64 = 6.0;
    let push = roll * 0.1 + 0.2;
    [0, 1, 2].map(|i| gauss[i] * 0.0075 * SPEED + facing[i] * push + motion[i])
}

/// Where a projectile, lit TNT, a firework or a fire charge starts.
pub fn shot_position(pos: [i32; 3], facing: [f64; 3]) -> [f64; 3] {
    along(pos, facing, 0.7)
}

fn normalized(v: [f64; 3]) -> [f64; 3] {
    let l = v.iter().map(|c| c * c).sum::<f64>().sqrt();
    if l < 1.0e-5 {
        [0.0; 3]
    } else {
        v.map(|c| c / l)
    }
}

/// `Projectile.shoot(direction, power, uncertainty)`'s motion, `spread` being a triangle draw in
/// -1..1 an axis.
pub fn shoot(direction: [f64; 3], power: f64, uncertainty: f64, spread: [f64; 3]) -> [f64; 3] {
    let n = normalized(direction);
    [0, 1, 2].map(|i| (n[i] + spread[i] * 0.017_227_5 * uncertainty) * power)
}

/// `MountedProjectileDispenseBehavior.execute`: the shot's motion, the structure's added to it.
pub fn shot_motion(shot: &Shot, facing: [f64; 3], motion: [f64; 3], spread: [f64; 3]) -> [f64; 3] {
    let v = [0, 1, 2].map(|i| facing[i] * shot.power + motion[i]);
    let speed = v.iter().map(|c| c * c).sum::<f64>().sqrt();
    shoot(v, speed, shot.uncertainty, spread)
}

/// `FIRE_CHARGE`'s motion as it starts: `AbstractHurtingProjectile.assignDirectionalMovement` at
/// its acceleration of 0.1.
pub fn fire_charge_motion(facing: [f64; 3], motion: [f64; 3], gauss: [f64; 3]) -> [f64; 3] {
    normalized([0, 1, 2].map(|i| gauss[i] * 0.05 + facing[i] + motion[i])).map(|c| c * 0.1)
}

/// `Projectile.shoot`'s yaw and pitch, in degrees.
pub fn rotation(v: [f64; 3]) -> [f32; 2] {
    let flat = (v[0] * v[0] + v[2] * v[2]).sqrt();
    [v[0].atan2(v[2]), v[1].atan2(flat)].map(|r| r.to_degrees() as f32)
}

/// `BoatDispenseItemBehavior`: where a boat `width` wide starts from a dispenser at `pos`, over
/// water before it (`afloat`) or over air above water. `facing` is a whole direction.
pub fn boat_position(pos: [i32; 3], facing: [i32; 3], width: f64, afloat: bool) -> [f64; 3] {
    let out = 0.5625 + width / 2.0;
    let f = facing.map(f64::from);
    [
        f64::from(pos[0]) + 0.5 + f[0] * out,
        f64::from(pos[1]) + 0.5 + f[1] * 1.125 + if afloat { 1.0 } else { 0.0 },
        f64::from(pos[2]) + 0.5 + f[2] * out,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_of_a_stack_stays_unless_the_storage_has_more() {
        let slots = [
            None,
            Some((3, 64)),
            Some((1, 64)),
            Some((1, 1)),
            Some((1, 16)),
        ];
        let mut asked = Vec::new();
        let fires = loaded(&slots, |slot, needed| {
            asked.push((slot, needed));
            u32::from(slot == 4) * 2
        });
        assert_eq!(fires, [1, 3, 4]);
        assert_eq!(asked, [(2, 63), (4, 15)]);
        assert!(loaded(&[Some((1, 64)), None], |_, _| 0).is_empty());
    }

    #[test]
    fn each_item_has_its_own_behaviour_and_the_rest_are_thrown() {
        for (item, is) in [
            ("minecraft:tnt", Behaviour::Tnt),
            ("minecraft:cow_spawn_egg", Behaviour::SpawnEgg),
            ("minecraft:shulker_box", Behaviour::Shulker),
            ("minecraft:red_shulker_box", Behaviour::Shulker),
            ("minecraft:oak_chest_boat", Behaviour::Boat),
            ("minecraft:bamboo_raft", Behaviour::Boat),
            ("minecraft:hopper_minecart", Behaviour::Minecart),
            ("minecraft:cobblestone", Behaviour::Default),
            ("minecraft:milk_bucket", Behaviour::Default),
            ("minecraft:axolotl_bucket", fish("minecraft:axolotl")),
            ("minecraft:carved_pumpkin", Behaviour::CarvedPumpkin),
            ("minecraft:pumpkin", Behaviour::Default),
            ("minecraft:saddle", Behaviour::Default),
            ("othermod:tnt", Behaviour::Default),
        ] {
            assert_eq!(behaviour(item), is, "{item}");
        }
        assert!(
            matches!(behaviour("minecraft:tipped_arrow"), Behaviour::Shot(s) if s.arrow && s.entity == "minecraft:arrow")
        );
    }

    #[test]
    fn a_golem_waits_for_its_head_whichever_way_it_lies() {
        let of = |blocks: &[([i32; 3], Part)], at| {
            let found = blocks.iter().find(|(p, _)| *p == at);
            found.map_or(Part::Air, |(_, part)| *part)
        };
        let upright = [([0, -1, 0], Part::Snow), ([0, -2, 0], Part::Snow)];
        let lying = [([-1, 0, 0], Part::Snow), ([-2, 0, 0], Part::Snow)];
        let short = [([0, -1, 0], Part::Snow)];
        assert!(golem_waits(|p| of(&upright, p)));
        assert!(golem_waits(|p| of(&lying, p)));
        assert!(!golem_waits(|p| of(&short, p)));
        assert!(golem_waits(|p| of(&[([0, -1, 0], Part::Copper)], p)));
        let body = |part, z: i32| {
            [[0, -1, -1], [0, -1, 0], [0, -1, 1], [0, -2, 0]]
                .map(|p| ([p[0], p[1], p[2] + z], part))
        };
        assert!(golem_waits(|p| of(&body(Part::Iron, 0), p)));
        assert!(!golem_waits(|p| of(&body(Part::Iron, 5), p)));
        let mut grass = body(Part::Iron, 0).to_vec();
        grass.push(([0, -2, 1], Part::Other));
        assert!(!golem_waits(|p| of(&grass, p)), "its legs stand free");
        // Any of its three heads.
        for z in -1..=1 {
            assert!(wither_waits(|p| of(&body(Part::Soul, z), p)));
        }
        assert!(!wither_waits(|p| of(&body(Part::Iron, 0), p)));
    }

    #[test]
    fn an_animal_wears_a_saddle_tame_and_grown_and_a_stand_a_shield_with_arms() {
        let animal = |kind, tamed, baby| Wearer {
            kind,
            tamed,
            baby,
            ..Default::default()
        };
        let (horse, pig) = ("minecraft:horse", "minecraft:pig");
        assert!(wears("saddle", &animal(horse, Some(true), false)));
        assert!(wears("body", &animal(horse, Some(true), true)));
        assert!(!wears("saddle", &animal(horse, Some(false), false)));
        assert!(!wears("head", &animal(horse, Some(true), false)));
        assert!(wears("saddle", &animal(pig, None, false)));
        assert!(!wears("saddle", &animal(pig, None, true)));
        let wolf = animal("minecraft:wolf", Some(true), false);
        assert!(!wears("body", &wolf));
        let picks_up = true;
        assert!(wears("body", &Wearer { picks_up, ..wolf }));
        let stand = |arms, disabled| Wearer {
            stand: Some((arms, disabled)),
            ..Default::default()
        };
        assert!(wears("offhand", &stand(true, 0)));
        assert!(!wears("offhand", &stand(false, 0)));
        assert!(wears("head", &stand(false, 1 << 3)));
        assert!(!wears("head", &stand(false, 1 << 4)));
        assert!(!wears("saddle", &stand(true, 0)));
        let player = Wearer {
            player: true,
            ..Default::default()
        };
        assert!(wears("chest", &player) && !wears("body", &player));
        assert!(!wears("chest", &Wearer::default()));
    }

    #[test]
    fn a_bucketed_fish_keeps_its_looks() {
        // Orange stripey with grey: the first of `TropicalFish.COMMON_VARIANTS`.
        assert_eq!(tropical_fish("stripey", 1, 7), Some(117_506_305));
        assert_eq!(tropical_fish("trout", 1, 7), None);
        assert_eq!(axolotl("blue"), Some(4));
    }

    #[test]
    fn the_structure_s_motion_goes_into_what_it_fires() {
        let east = [1.0, 0.0, 0.0];
        let moving = [0.0, 0.0, 0.5];
        assert_eq!(
            item_position([4, 64, 7], east, false),
            [5.5, 64.5 - 0.15625, 7.5]
        );
        let thrown = item_motion(east, moving, 0.5, [0.0; 3]);
        assert_eq!(thrown, [0.25, 0.0, 0.5]);
        let Behaviour::Shot(arrow) = behaviour("minecraft:arrow") else {
            panic!("an arrow is shot");
        };
        let shot = shot_motion(&arrow, east, moving, [0.0; 3]);
        assert!((shot[0] - 1.1).abs() < 1e-9 && (shot[2] - 0.5).abs() < 1e-9);
        let fire = fire_charge_motion(east, [0.0; 3], [0.0; 3]);
        assert!((fire[0] - 0.1).abs() < 1e-9);
        assert_eq!(rotation(east), [90.0, 0.0]);
    }
}
