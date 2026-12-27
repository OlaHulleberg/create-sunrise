//! The drops on a basin's fluids (`BasinBlockEntity.createFluidParticles`, `BasinFluidParticle`): while
//! it holds two fluids or more, now and then one of each lies on them, growing and shrinking; while a
//! mixer stirs them, one of each runs outward from the middle every tick.

/// The lifetimes of a drop that lies and of one that runs outward, in ticks.
const LYING: i32 = 60;
const RUNNING: i32 = 20;
/// How far out a stirred drop runs, in blocks from the middle.
const REACH: f32 = 0.375;

/// How far from the camera the game still adds particles that may be left out, in blocks.
const SEEN: f64 = 32.0;

/// Whether a basin at `pos` gets new drops, seen from `camera`.
pub fn seen(camera: [f64; 3], pos: [i32; 3]) -> bool {
    let away = |i: usize| f64::from(pos[i]) + 0.5 - camera[i];
    (0..3).map(|i| away(i).powi(2)).sum::<f64>() <= SEEN * SEEN
}

/// One drop of the fluid `fluid`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop<F> {
    pub fluid: F,
    age: i32,
    /// Where it lies in the block, or runs to.
    at: [f32; 2],
    stirred: bool,
    /// `yOffset`: how high it lies over the fluid.
    pub lift: f32,
}

impl<F> Drop<F> {
    fn lifetime(&self) -> i32 {
        if self.stirred { RUNNING } else { LYING }
    }

    /// `quadSize`: half its width, in blocks.
    pub fn half_width(&self) -> f32 {
        let (age, life) = (self.age as f32, self.lifetime() as f32);
        if self.stirred {
            (age / life / 8.0).max(1.0 / 32.0)
        } else if self.age == 0 {
            0.0
        } else {
            (1.0 - (age - life / 2.0).abs() / life) / 8.0
        }
    }

    /// Its middle in the block, `partial` of a tick on.
    pub fn middle(&self, partial: f32) -> [f32; 2] {
        if !self.stirred {
            return self.at;
        }
        let gone = (self.age as f32 - 1.0 + partial).max(0.0) / RUNNING as f32;
        self.at.map(|v| 0.5 + (v - 0.5) * gone)
    }
}

/// The drops of one basin.
#[derive(Clone, Debug, PartialEq)]
pub struct Drops<F> {
    pub drops: Vec<Drop<F>>,
}

impl<F> Default for Drops<F> {
    fn default() -> Self {
        Drops { drops: Vec::new() }
    }
}

/// `LevelRenderer.calculateParticleLevel` for a particle that shows with few particles too: whether
/// one is drawn with the Particles setting `level` (0 all, 1 decreased, 2 minimal).
fn admitted(level: u8, random: &mut dyn FnMut() -> f32) -> bool {
    let few = level == 1 || level >= 2 && random() < 0.1;
    level == 0 || few && random() >= 1.0 / 3.0
}

impl<F: Copy> Drops<F> {
    /// A tick of the basin holding `fluids`, `stirred` by a mixer, at client tick `time`.
    pub fn tick(
        &mut self,
        fluids: &[F],
        stirred: bool,
        time: i64,
        particles: u8,
        random: &mut dyn FnMut() -> f32,
    ) {
        self.drops.retain_mut(|d| {
            d.age += 1;
            d.age <= d.lifetime()
        });
        if fluids.len() < 2 || !stirred && random() > 1.0 / 8.0 {
            return;
        }
        let turn = (time.rem_euclid(20) * 18) as f32;
        let interval = 360.0 / fluids.len() as f32;
        for (i, &fluid) in fluids.iter().enumerate() {
            let at = if stirred {
                let (sin, cos) = (interval * (1 + i) as f32 + turn).to_radians().sin_cos();
                [0.5 + REACH * cos, 0.5 - REACH * sin]
            } else {
                [0; 2].map(|_| (2.0 + 12.0 * random()) / 16.0)
            };
            let lift = random() / 32.0;
            if admitted(particles, random) {
                self.drops.push(Drop {
                    fluid,
                    age: 0,
                    at,
                    stirred,
                    lift,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (0..2).all(|i| (a[i] - b[i]).abs() < 1e-5)
    }

    #[test]
    fn a_basin_further_off_than_32_blocks_gets_no_drops() {
        assert!(seen([0.5, 64.5, 0.5], [32, 64, 0]));
        assert!(!seen([0.4, 64.5, 0.5], [32, 64, 0]));
        assert!(!seen([0.5, 64.5, 0.5], [24, 88, 0]));
    }

    #[test]
    fn stirred_fluids_run_out_from_the_middle_each_its_own_way() {
        let mut drops = Drops::default();
        // One fluid alone shows none.
        drops.tick(&["a"], true, 0, 0, &mut || 0.0);
        assert!(drops.drops.is_empty());
        drops.tick(&["a", "b"], true, 0, 0, &mut || 1.0);
        let [a, b] = drops.drops[..] else { panic!() };
        assert_eq!((a.fluid, b.fluid), ("a", "b"));
        assert_eq!(a.middle(0.0), [0.5; 2]);
        assert_eq!(a.half_width(), 1.0 / 32.0);
        for _ in 0..20 {
            drops.tick(&[], true, 0, 0, &mut || 1.0);
        }
        let [a, b] = drops.drops[..] else { panic!() };
        assert!(close(a.middle(1.0), [0.125, 0.5]), "{a:?}");
        assert!(close(b.middle(1.0), [0.875, 0.5]), "{b:?}");
        assert_eq!(a.half_width(), 0.125);
        drops.tick(&[], true, 0, 0, &mut || 1.0);
        assert!(drops.drops.is_empty());
        // A quarter round five ticks on.
        drops.tick(&["a", "b"], true, 5, 0, &mut || 1.0);
        assert!(close(drops.drops[0].at, [0.5, 0.875]), "{drops:?}");
    }

    #[test]
    fn still_fluids_show_a_drop_now_and_then_where_it_fell() {
        let mut drops = Drops::default();
        drops.tick(&["a", "b"], false, 0, 0, &mut || 0.13);
        assert!(drops.drops.is_empty());
        drops.tick(&["a", "b"], false, 0, 0, &mut || 0.0);
        let d = drops.drops[1];
        assert_eq!(d.middle(0.5), [0.125; 2]);
        assert_eq!(d.half_width(), 0.0);
        let mut widths = Vec::new();
        for _ in 0..60 {
            drops.tick(&[], false, 0, 0, &mut || 1.0);
            widths.push(drops.drops[1].half_width());
        }
        assert_eq!(widths[29], 0.125);
        assert_eq!(widths[59], 0.0625);
        drops.tick(&[], false, 0, 0, &mut || 1.0);
        assert!(drops.drops.is_empty());
    }

    #[test]
    fn fewer_particles_leave_most_drops_out() {
        let shown = |level: u8| {
            let mut n = 0;
            (0..3000)
                .filter(|_| {
                    admitted(level, &mut || {
                        n += 1;
                        (n * 7919 % 1000) as f32 / 1000.0
                    })
                })
                .count()
        };
        assert_eq!(shown(0), 3000);
        assert!((1900..2100).contains(&shown(1)), "{}", shown(1));
        assert!(shown(2) < 300, "{}", shown(2));
    }
}
