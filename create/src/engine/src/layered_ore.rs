//! `LayeredOreFeature` and `LayerPattern`: the striated stones (scoria, crimsite, asurine and the
//! rest) as the world is made.

/// Java's `RandomSource`, in the draws the feature makes.
pub trait Random {
    fn next_int(&mut self, bound: i32) -> i32;
    fn next_float(&mut self) -> f32;
    fn next_double(&mut self) -> f64;
}

/// The level around the origin, with the feature's random. `T` is an
/// `OreConfiguration.TargetBlockState`: what it may replace, and with what.
pub trait Ground<T>: Random {
    /// `getHeight(OCEAN_FLOOR_WG)`.
    fn floor(&mut self, x: i32, z: i32) -> i32;
    /// Inside the build height, and a place this feature may write to.
    fn writable(&mut self, pos: [i32; 3]) -> bool;
    /// `RuleTest.test` of the block at `pos`.
    fn replaceable(&mut self, pos: [i32; 3], target: &T) -> bool;
    /// `Feature.isAdjacentToAir`.
    fn beside_air(&mut self, pos: [i32; 3]) -> bool;
    fn set(&mut self, pos: [i32; 3], target: &T) -> bool;
}

/// `LayerPattern.Layer`.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer<T> {
    pub targets: Vec<Vec<T>>,
    pub min_size: i32,
    pub max_size: i32,
    pub weight: i32,
}

/// `LayeredOreConfiguration`.
#[derive(Clone, Debug, PartialEq)]
pub struct Config<T> {
    pub patterns: Vec<Vec<Layer<T>>>,
    pub size: i32,
    pub discard_chance_on_air_exposure: f32,
}

impl<T> Config<T> {
    /// Whether [`place`] always has a layer to go on with.
    pub fn is_sound(&self) -> bool {
        let sound = |layers: &Vec<Layer<T>>| {
            let next = |last: Option<usize>| total_weight(layers, last) > 0;
            let layer = |l: &Layer<T>| {
                !l.targets.is_empty() && l.weight >= 0 && 0 < l.min_size && l.min_size <= l.max_size
            };
            layers.iter().all(layer) && next(None) && (0..layers.len()).all(|i| next(Some(i)))
        };
        (0..=64).contains(&self.size) && self.patterns.iter().all(sound)
    }
}

const MAX_LAYER_DISPLACEMENT: f32 = 1.75;
const LAYER_NOISE_FREQUENCY: f32 = 0.125;
const MAX_RADIAL_THRESHOLD_REDUCTION: f32 = 0.25;
const RADIAL_NOISE_FREQUENCY: f32 = 0.125;

fn total_weight<T>(layers: &[Layer<T>], last: Option<usize>) -> i32 {
    let weights = layers.iter().enumerate();
    weights
        .filter(|(i, _)| Some(*i) != last)
        .fold(0, |sum, (_, l)| sum.saturating_add(l.weight))
}

/// `LayerPattern.rollNext`: any layer but the last one.
fn roll_next<T>(layers: &[Layer<T>], last: Option<usize>, random: &mut dyn Random) -> usize {
    let mut rolled = random.next_int(total_weight(layers, last));
    for (i, layer) in layers.iter().enumerate() {
        if Some(i) == last {
            continue;
        }
        rolled -= layer.weight;
        if rolled < 0 {
            return i;
        }
    }
    0
}

/// `Mth.randomBetween`.
fn between(random: &mut dyn Random, min: f32, max: f32) -> f32 {
    random.next_float() * (max - min) + min
}

struct Resolved {
    layer: usize,
    radial_threshold: f32,
    ramp_start: f32,
}

/// `LayeredOreFeature.place`. A `config` has to be [`Config::is_sound`].
pub fn place<T>(config: &Config<T>, origin: [i32; 3], ground: &mut dyn Ground<T>) -> bool {
    if config.patterns.is_empty() {
        return false;
    }
    let pattern = &config.patterns[ground.next_int(config.patterns.len() as i32) as usize];
    let size = (config.size + 1) as f32;
    let radius = config.size as f32 * 0.5;
    let bound = radius.ceil() as i32 - 1;
    if origin[1] >= ground.floor(origin[0], origin[2]) {
        return false;
    }

    let mut rolled: Vec<(usize, f32)> = Vec::new();
    let mut total = 0.0;
    while total < size {
        let next = roll_next(pattern, rolled.last().map(|l| l.0), ground);
        let layer = &pattern[next];
        let thick = between(ground, layer.min_size as f32, layer.max_size as f32);
        rolled.push((next, thick));
        total += thick;
    }
    let mut layers: Vec<Resolved> = Vec::with_capacity(rolled.len());
    let mut reached = -(total - size) * ground.next_float();
    for (layer, thick) in rolled {
        let ramp_start = if layers.is_empty() {
            f32::NEG_INFINITY
        } else {
            reached * (2.0 / size) - 1.0
        };
        reached += thick;
        if reached < 0.0 {
            continue;
        }
        layers.push(Resolved {
            layer,
            radial_threshold: between(ground, 0.5, 1.0),
            ramp_start,
        });
    }

    // The way the layers are stacked, rather up than sideways.
    let gy = f64::from(between(ground, -1.0, 1.0)).cbrt() as f32;
    let flat = (1.0 - gy * gy).sqrt();
    let theta = ground.next_float() * std::f32::consts::TAU;
    let (gx, gz) = (theta.cos() * flat, theta.sin() * flat);
    let displacement = Simplex::new(ground);
    let edge = Simplex::new(ground);

    let mut placed = false;
    for bz in -bound..=bound {
        let dz = bz as f32 * (1.0 / radius);
        for bx in -bound..=bound {
            let dx = bx as f32 * (1.0 / radius);
            if dz * dz + dx * dx > 1.0 {
                continue;
            }
            for by in -bound..=bound {
                let dy = by as f32 * (1.0 / radius);
                let far = dz * dz + dx * dx + dy * dy;
                if far > 1.0 {
                    continue;
                }
                let pos = [origin[0] + bx, origin[1] + by, origin[2] + bz];
                let noise =
                    |n: &Simplex, f: f32| n.value(pos.map(|v| f64::from(v as f32 * f))) as f32;
                let ramp = gx * dx
                    + gy * dy
                    + gz * dz
                    + noise(&displacement, LAYER_NOISE_FREQUENCY) * (MAX_LAYER_DISPLACEMENT / size);
                let at = layers.partition_point(|l| l.ramp_start <= ramp);
                let Some(entry) = at.checked_sub(1).map(|i| &layers[i]) else {
                    continue;
                };
                if far > entry.radial_threshold {
                    continue;
                }
                let narrowed = (noise(&edge, RADIAL_NOISE_FREQUENCY) + 1.0) / 2.0
                    * MAX_RADIAL_THRESHOLD_REDUCTION
                    + (1.0 - MAX_RADIAL_THRESHOLD_REDUCTION);
                if far > entry.radial_threshold * narrowed {
                    continue;
                }
                let choices = &pattern[entry.layer].targets;
                let roll = match choices.len() {
                    1 => 0,
                    n => ground.next_int(n as i32) as usize,
                };
                if !ground.writable(pos) {
                    continue;
                }
                for target in &choices[roll] {
                    if !ground.replaceable(pos, target) {
                        continue;
                    }
                    let chance = config.discard_chance_on_air_exposure;
                    let skips = chance <= 0.0 || (chance < 1.0 && ground.next_float() >= chance);
                    if !skips && ground.beside_air(pos) {
                        continue;
                    }
                    placed |= ground.set(pos, target);
                    break;
                }
            }
        }
    }
    placed
}

/// Simplex noise in three dimensions, seeded as the game's `SimplexNoise` is.
pub struct Simplex([u8; 256]);

impl Simplex {
    const GRADIENTS: [[f64; 3]; 12] = [
        [1.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
        [-1.0, -1.0, 0.0],
        [1.0, 0.0, 1.0],
        [-1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [-1.0, 0.0, -1.0],
        [0.0, 1.0, 1.0],
        [0.0, -1.0, 1.0],
        [0.0, 1.0, -1.0],
        [0.0, -1.0, -1.0],
    ];

    pub fn new(random: &mut dyn Random) -> Simplex {
        // An offset along each axis, which the noise in three dimensions doesn't use.
        for _ in 0..3 {
            random.next_double();
        }
        let mut table = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            table.swap(i, i + random.next_int(256 - i as i32) as usize);
        }
        Simplex(table)
    }

    fn hash(&self, i: i32) -> i32 {
        i32::from(self.0[(i & 255) as usize])
    }

    /// From -1 to 1.
    pub fn value(&self, [x, y, z]: [f64; 3]) -> f64 {
        const SKEW: f64 = 1.0 / 3.0;
        const UNSKEW: f64 = 1.0 / 6.0;
        let skewed = (x + y + z) * SKEW;
        let cell = [x, y, z].map(|v| (v + skewed).floor() as i32);
        let back = f64::from(cell[0] + cell[1] + cell[2]) * UNSKEW;
        let from = [
            x - (f64::from(cell[0]) - back),
            y - (f64::from(cell[1]) - back),
            z - (f64::from(cell[2]) - back),
        ];
        // The axes by how far along them the point is: the corners are reached in that order.
        let [x0, y0, z0] = from;
        let (second, third) = if x0 >= y0 {
            if y0 >= z0 {
                ([1, 0, 0], [1, 1, 0])
            } else if x0 >= z0 {
                ([1, 0, 0], [1, 0, 1])
            } else {
                ([0, 0, 1], [1, 0, 1])
            }
        } else if y0 < z0 {
            ([0, 0, 1], [0, 1, 1])
        } else if x0 < z0 {
            ([0, 1, 0], [0, 1, 1])
        } else {
            ([0, 1, 0], [1, 1, 0])
        };
        let corners: [[i32; 3]; 4] = [[0; 3], second, third, [1; 3]];
        let mut sum = 0.0;
        for (n, corner) in corners.into_iter().enumerate() {
            let d: [f64; 3] =
                std::array::from_fn(|i| from[i] - f64::from(corner[i]) + n as f64 * UNSKEW);
            let t = 0.6 - d[0] * d[0] - d[1] * d[1] - d[2] * d[2];
            if t < 0.0 {
                continue;
            }
            let hash = self.hash(cell[2] + corner[2]);
            let hash = self.hash(cell[1] + corner[1] + hash);
            let hash = self.hash(cell[0] + corner[0] + hash);
            let g = Self::GRADIENTS[(hash % 12) as usize];
            sum += t * t * t * t * (g[0] * d[0] + g[1] * d[1] + g[2] * d[2]);
        }
        32.0 * sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Lcg(u64);
    impl Lcg {
        fn bits(&mut self, n: u32) -> u64 {
            self.0 = self.0.wrapping_mul(0x5_DEEC_E66D).wrapping_add(0xB) & ((1 << 48) - 1);
            self.0 >> (48 - n)
        }
    }
    impl Random for Lcg {
        fn next_int(&mut self, bound: i32) -> i32 {
            assert!(bound > 0);
            let (bits, bound) = (self.bits(31), bound as u64);
            if bound.is_power_of_two() {
                return ((bound * bits) >> 31) as i32;
            }
            (bits % bound) as i32
        }
        fn next_float(&mut self) -> f32 {
            self.bits(24) as f32 / (1 << 24) as f32
        }
        fn next_double(&mut self) -> f64 {
            ((self.bits(26) << 27) + self.bits(27)) as f64 / (1_u64 << 53) as f64
        }
    }

    /// Solid ground up to `top`; a target is (what it replaces below zero, its own letter).
    struct Rock {
        random: Lcg,
        top: i32,
        set: HashMap<[i32; 3], char>,
    }
    impl Random for Rock {
        fn next_int(&mut self, bound: i32) -> i32 {
            self.random.next_int(bound)
        }
        fn next_float(&mut self) -> f32 {
            self.random.next_float()
        }
        fn next_double(&mut self) -> f64 {
            self.random.next_double()
        }
    }
    impl Ground<(bool, char)> for Rock {
        fn floor(&mut self, _: i32, _: i32) -> i32 {
            self.top
        }
        fn writable(&mut self, pos: [i32; 3]) -> bool {
            pos[1] >= -64
        }
        fn replaceable(&mut self, pos: [i32; 3], target: &(bool, char)) -> bool {
            pos[1] < self.top && target.0 == (pos[1] < 0)
        }
        fn beside_air(&mut self, pos: [i32; 3]) -> bool {
            pos[1] + 1 >= self.top
        }
        fn set(&mut self, pos: [i32; 3], target: &(bool, char)) -> bool {
            self.set.insert(pos, target.1);
            true
        }
    }

    fn layer(blocks: &[(char, char)], sizes: (i32, i32), weight: i32) -> Layer<(bool, char)> {
        let of = |&(stone, deep): &(char, char)| vec![(false, stone), (true, deep)];
        Layer {
            targets: blocks.iter().map(of).collect(),
            min_size: sizes.0,
            max_size: sizes.1,
            weight,
        }
    }

    fn scoria() -> Config<(bool, char)> {
        let pattern = vec![
            layer(&[('s', 's')], (2, 5), 2),
            layer(&[('t', 't'), ('a', 'a')], (2, 3), 2),
            layer(&[('t', 'a')], (2, 2), 1),
            layer(&[('d', 'd')], (1, 2), 1),
        ];
        Config {
            patterns: vec![pattern],
            size: 32,
            discard_chance_on_air_exposure: 0.0,
        }
    }

    fn rock(origin: [i32; 3], top: i32, seed: u64, c: &Config<(bool, char)>) -> Rock {
        let (random, set) = (Lcg(seed), HashMap::new());
        let mut rock = Rock { random, top, set };
        let placed = place(c, origin, &mut rock);
        assert_eq!(placed, !rock.set.is_empty());
        rock
    }

    #[test]
    fn a_ball_of_layers_lies_around_the_origin() {
        let mut amounts = Vec::new();
        for seed in 0..40 {
            let rock = rock([100, 40, -7], 200, seed, &scoria());
            amounts.push(rock.set.len());
            for pos in rock.set.keys() {
                let d = [pos[0] - 100, pos[1] - 40, pos[2] + 7];
                assert!(d.iter().map(|v| v * v).sum::<i32>() <= 256, "{d:?}");
            }
        }
        // The whole ball has 17,077 blocks; the layers' edges take from half to all of it.
        let mean = amounts.iter().sum::<usize>() / amounts.len();
        assert!((6_000..12_000).contains(&mean), "{mean}");
    }

    /// What `LayeredOreFeature.place` lays with Java's own `Random`, `Mth` and `SimplexNoise`: how
    /// much of each stone, and which way the scoria lies. (With other seeds a block or two at an
    /// edge can differ by rounding.)
    #[test]
    fn a_deposit_is_the_one_java_lays() {
        let java = [
            (1, [4692, 2854, 1472, 399], [-658, 3977, 41]),
            (2, [3170, 4262, 1871, 460], [1089, -3945, -1397]),
        ];
        let origin = [100, 40, -7];
        for (seed, stones, lies) in java {
            let rock = rock(origin, 1000, seed ^ 0x5_DEEC_E66D, &scoria());
            let of = |c: char| rock.set.values().filter(|b| **b == c).count();
            assert_eq!(['s', 't', 'a', 'd'].map(of), stones, "seed {seed}");
            let mut sum = [0; 3];
            for (pos, _) in rock.set.iter().filter(|(_, b)| **b == 's') {
                sum = std::array::from_fn(|i| sum[i] + pos[i] - origin[i]);
            }
            assert_eq!(sum, lies, "seed {seed}");
        }
    }

    #[test]
    fn no_layer_follows_itself_and_the_heavy_ones_come_more_often() {
        let layers = &scoria().patterns[0];
        let mut random = Lcg(3);
        let mut seen = [0; 4];
        let mut last = None;
        for _ in 0..6_000 {
            let next = roll_next(layers, last, &mut random);
            assert_ne!(Some(next), last);
            seen[next] += 1;
            last = Some(next);
        }
        assert!(
            seen[0] > seen[2] * 3 / 2 && seen[1] > seen[3] * 3 / 2,
            "{seen:?}"
        );
    }

    #[test]
    fn nothing_is_placed_from_an_origin_at_the_sea_floor_or_above() {
        assert!(rock([0, 50, 0], 50, 1, &scoria()).set.is_empty());
        assert!(!rock([0, 49, 0], 50, 1, &scoria()).set.is_empty());
    }

    #[test]
    fn a_target_goes_by_the_stone_it_replaces_and_the_build_height_holds() {
        let c = Config {
            patterns: vec![vec![
                layer(&[('s', 'd')], (1, 3), 1),
                layer(&[('s', 'd')], (1, 3), 1),
            ]],
            ..scoria()
        };
        let low = rock([0, 0, 0], 100, 5, &c);
        assert!(low.set.iter().all(|(p, b)| (*b == 'd') == (p[1] < 0)));
        let deep = rock([0, -63, 0], 100, 5, &c);
        assert!(!deep.set.is_empty() && deep.set.keys().all(|p| p[1] >= -64));
    }

    #[test]
    fn ore_beside_air_is_left_out_by_the_chance() {
        let mut c = scoria();
        let shown = |c: &Config<_>| {
            let rock = rock([0, 30, 0], 31, 9, c);
            rock.set.keys().filter(|p| p[1] == 30).count()
        };
        let all = shown(&c);
        c.discard_chance_on_air_exposure = 1.0;
        assert_eq!(shown(&c), 0);
        c.discard_chance_on_air_exposure = 0.5;
        assert!((all / 3..all * 2 / 3).contains(&shown(&c)));
    }

    #[test]
    fn a_pattern_that_would_never_end_is_not_sound() {
        assert!(scoria().is_sound());
        let mut thin = scoria();
        thin.patterns[0][0].min_size = 0;
        assert!(!thin.is_sound());
        let mut alone = scoria();
        alone.patterns[0].truncate(1);
        assert!(!alone.is_sound());
        let mut none = scoria();
        none.patterns[0].clear();
        assert!(!none.is_sound());
    }
}
