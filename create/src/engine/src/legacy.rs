//! The chromatic compound and the two things it turns into (`ChromaticCompoundItem`,
//! `NoGravMagicalDohickyItem`, `ShadowSteelItem`, `RefinedRadianceItem`): what a dropped one does.

pub const CHROMATIC_COMPOUND: &str = "create:chromatic_compound";
pub const SHADOW_STEEL: &str = "create:shadow_steel";
pub const REFINED_RADIANCE: &str = "create:refined_radiance";

/// `AllDataComponents.CHROMATIC_COMPOUND_COLLECTING_LIGHT`.
pub const LIGHT: &str = "create:chromatic_compound_collecting_light";

/// How far a compound finds a light, and the share of the ticks in which it looks for one.
pub const RANGE: f64 = 3.0;
pub const LOOKS: f32 = 0.5;

/// `getBarWidth`, `getBarColor`: how full the bar of a compound with `light` of `lights` is; none
/// without any.
pub fn bar(light: i32, lights: i32) -> Option<f32> {
    (light > 0).then(|| (light as f32 / lights as f32).min(1.0))
}

/// Whether a compound at `y`, moving by `motion`, is far enough under a level that begins at
/// `lowest` to become shadow steel.
pub fn in_the_void(y: f64, motion: f64, lowest: i32) -> bool {
    let lowest = f64::from(lowest);
    y < lowest && y - motion < lowest - 10.0
}

/// What the look down from a compound for a beacon meets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Under {
    Beacon,
    Bedrock,
    /// Any other block, and how much light it takes away.
    Block(u8),
}

/// Whether a compound floats in a beacon's beam: `under` tells the blocks below it, from its own
/// downwards, and `over` those above that beacon, both as far as there are any. Nothing that light
/// can't pass is in either, bedrock aside, as in the beam itself.
pub fn in_beam(under: impl Iterator<Item = Under>, over: impl FnOnce(usize) -> Vec<Under>) -> bool {
    let shut = |b: &Under| matches!(b, Under::Block(dark) if *dark >= 15);
    for (depth, block) in under.enumerate() {
        if shut(&block) {
            return false;
        }
        if block == Under::Beacon {
            return !over(depth).iter().any(shut);
        }
    }
    false
}

/// `checkLight`: whether a block is a light a compound takes in. `emits` is its light, `hardness`
/// its `getDestroySpeed`.
pub fn is_light(emits: u8, hardness: f32, beacon: bool) -> bool {
    emits != 0 && hardness != -1.0 && !beacon
}

/// `onCreated`: how new shadow steel moves after falling `fallen` blocks, up out of the void.
pub fn shadow_steel_rises(fallen: f64) -> [f64; 3] {
    [0.0, (fallen + 3.0) / 50.0, 0.0]
}

/// `onCreated`: how new refined radiance moves, made of something moving by `motion`.
pub fn refined_radiance_rises(motion: [f64; 3]) -> [f64; 3] {
    [motion[0], motion[1] + 0.25, motion[2]]
}

/// `getIdleParticleChance`: how likely a tick shows a spark around `count` of `item` moving up by
/// `up`.
pub fn spark_chance(item: &str, count: u32, up: f64) -> f32 {
    let least = if item == SHADOW_STEEL {
        (up as f32 * 20.0).clamp(5.0, 20.0)
    } else {
        5.0
    };
    (count as f32 - 10.0).clamp(least, 100.0) / 64.0
}

/// How likely a tick shows a spark flying into a compound with `light` of `lights`
/// (`random.nextInt(lights + 20) < light`).
pub fn gather_chance(light: i32, lights: i32) -> f32 {
    light as f32 / (lights as f32 + 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compound_turns_ten_blocks_under_the_level() {
        assert!(!in_the_void(-60.0, -0.5, -64));
        assert!(!in_the_void(-73.0, -0.5, -64));
        assert!(!in_the_void(-74.2, -0.5, -64), "where it was still isn't");
        assert!(in_the_void(-74.6, -0.5, -64));
    }

    #[test]
    fn a_beam_needs_a_beacon_below_and_the_sky_above() {
        let glass = Under::Block(0);
        let stone = Under::Block(15);
        let above = |blocks: Vec<Under>| move |_| blocks;
        assert!(in_beam(
            [glass, Under::Beacon].into_iter(),
            above(vec![glass])
        ));
        assert!(in_beam(
            [Under::Bedrock, Under::Beacon].into_iter(),
            above(vec![Under::Bedrock])
        ));
        assert!(!in_beam([stone, Under::Beacon].into_iter(), above(vec![])));
        assert!(!in_beam([Under::Beacon].into_iter(), above(vec![stone])));
        assert!(!in_beam([glass, glass].into_iter(), above(vec![])));
    }

    #[test]
    fn a_compound_takes_no_unbreakable_light() {
        assert!(is_light(14, 0.0, false));
        assert!(!is_light(0, 1.5, false));
        assert!(!is_light(11, -1.0, false));
        assert!(!is_light(15, 3.0, true));
    }

    #[test]
    fn a_bar_shows_only_once_there_is_light() {
        assert_eq!(bar(0, 10), None);
        assert_eq!(bar(5, 10), Some(0.5));
        assert_eq!(bar(5, 20), Some(0.25));
    }
}
