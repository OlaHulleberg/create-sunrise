//! Create's blaze burner (`BlazeBurnerBlockEntity`, `BlazeBurnerBlock`): fuel given to the blaze
//! burns down tick by tick and sets its heat (smouldering without fuel, kindled, fading near the
//! end, seething on special fuel). A burner with nothing burning does nothing.

use crate::block_entity::SmartBlockEntity;
use crate::fan::Heat;

pub const MAX_HEAT_CAPACITY: i32 = 10_000;
pub const INSERTION_THRESHOLD: i32 = 500;

/// `AllSoundEvents.BLAZE_MUNCH`'s event (a generic eat).
pub const MUNCH: (&str, f32, f32) = ("minecraft:entity.generic.eat", 0.5, 1.0);

/// `BlazeBurnerBlockEntity.playSound`: a blaze taking fuel, from two `nextFloat`s.
pub fn fuelled(volume: f32, pitch: f32) -> (&'static str, f32, f32) {
    let [volume, pitch] = [0.125 + volume * 0.125, 0.75 - pitch * 0.25];
    ("minecraft:entity.blaze.shoot", volume, pitch)
}

/// `tryUpdateFuel`: a blaze whose fuel changed the heat it shows, from two `nextFloat`s.
pub fn heat_changed(volume: f32, pitch: f32) -> (&'static str, f32, f32) {
    let [volume, pitch] = [0.125 + volume * 0.125, 1.15 - pitch * 0.25];
    ("minecraft:entity.blaze.ambient", volume, pitch)
}

/// `BlazeBurnerHandler.extinguishLitBurners`: a flame put out, from two `nextFloat`s.
pub fn extinguished(a: f32, b: f32) -> (&'static str, f32, f32) {
    ("minecraft:block.fire.extinguish", 0.5, 2.6 + (a - b) * 0.8)
}

/// Where a splash bottle of water that hit block `hit` on its side `face` puts out burners with
/// a flame and no blaze (`BlazeBurnerHandler.splashExtinguishesBurner`): before that side, the
/// block itself, and around the first.
pub fn splashed(hit: [i32; 3], face: [i32; 3]) -> [[i32; 3]; 6] {
    let add = |a: [i32; 3], b: [i32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let before = add(hit, face);
    let around = [[0, 0, -1], [1, 0, 0], [0, 0, 1], [-1, 0, 0]].map(|o| add(before, o));
    [before, hit, around[0], around[1], around[2], around[3]]
}

/// `BlazeBurnerHandler.thrownEggsGetEatenByBurner`: an egg gives the burner 80 ticks of
/// normal fuel, up to the capacity, unless it burns special fuel; a creative one keeps its
/// heat. The heat it shows after.
pub fn munch(b: &mut Burner) -> Heat {
    if b.creative.is_none() && b.fuel != Fuel::Special {
        b.fuel = Fuel::Normal;
        b.remaining = b.remaining.saturating_add(80).clamp(0, MAX_HEAT_CAPACITY);
    }
    b.heat()
}

/// `BlazeBurnerBlockEntity.FuelType`, in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fuel {
    #[default]
    None,
    Normal,
    Special,
}

impl Fuel {
    pub fn index(self) -> i32 {
        self as i32
    }
    pub fn from_index(i: i32) -> Fuel {
        match i {
            1 => Fuel::Normal,
            2 => Fuel::Special,
            _ => Fuel::None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Burner {
    pub fuel: Fuel,
    pub remaining: i32,
    /// `isCreative`: fed a creative blaze cake, it holds this heat and takes no fuel.
    pub creative: Option<Heat>,
    /// `SmartBlockEntity`'s lazy tick (the default rate, 10), for `lazyTick`.
    pub lazy: SmartBlockEntity,
    /// `stockKeeper`: a stock ticker was beside it at its last lazy tick.
    pub stock_keeper: bool,
}

impl Burner {
    /// Whether it has anything to burn down (the only burners that tick).
    pub fn burning(&self) -> bool {
        self.creative.is_none() && (self.fuel != Fuel::None || self.remaining > 0)
    }

    /// Whether it has anything to save: fuel, or a creative heat.
    pub fn saved(&self) -> bool {
        self.creative.is_some() || self.burning()
    }

    /// `applyCreativeFuel`: no fuel, creative, the heat after `shown`, the block's
    /// (`getHeatLevelFromBlock().nextActiveLevel()`, fading skipped): smouldering, kindled,
    /// seething, round.
    pub fn creative_fuel(&mut self, shown: Heat) -> Heat {
        let next = match shown {
            Heat::Smouldering | Heat::Fading => Heat::Kindled,
            Heat::Kindled => Heat::Seething,
            Heat::None | Heat::Seething => Heat::Smouldering,
        };
        *self = Burner {
            creative: Some(next),
            ..Burner::default()
        };
        next
    }

    /// `getHeatLevel`.
    pub fn heat(&self) -> Heat {
        if let Some(h) = self.creative {
            return h;
        }
        match self.fuel {
            Fuel::Special => Heat::Seething,
            Fuel::Normal if (self.remaining as f64) / (MAX_HEAT_CAPACITY as f64) < 0.0125 => {
                Heat::Fading
            }
            Fuel::Normal => Heat::Kindled,
            Fuel::None => Heat::Smouldering,
        }
    }

    /// `BlazeBurnerBlockEntity.getHeatLevelForRender` for a block showing `shown`: a stock
    /// keeper shows at least fading.
    pub fn render_heat(&self, shown: Heat) -> Heat {
        if shown < Heat::Fading && self.stock_keeper {
            Heat::Fading
        } else {
            shown
        }
    }

    /// `SmartBlockEntity.tick`'s lazy tick, on the client too: `lazyTick` sets `stockKeeper` to
    /// whether `ticker_beside` (`getStockTicker` found a ticker on a side) says so.
    pub fn lazy_tick(&mut self, ticker_beside: impl FnOnce() -> bool) {
        if self.lazy.tick() {
            self.stock_keeper = ticker_beside();
        }
    }

    /// `tryUpdateFuel` for an item that is `fuel` burning `time` ticks; `overflow` lets a player
    /// top normal fuel up to the capacity. False when it doesn't take it.
    pub fn try_fuel(&mut self, fuel: Fuel, time: i32, overflow: bool) -> bool {
        if self.creative.is_some() || fuel == Fuel::None || fuel < self.fuel {
            return false;
        }
        let mut time = time;
        if fuel == self.fuel {
            if self.remaining <= INSERTION_THRESHOLD {
                time = time.wrapping_add(self.remaining);
            } else if overflow && fuel == Fuel::Normal {
                time = if self.remaining < MAX_HEAT_CAPACITY {
                    self.remaining.wrapping_add(time).min(MAX_HEAT_CAPACITY)
                } else {
                    self.remaining
                };
            } else {
                return false;
            }
        }
        self.fuel = fuel;
        self.remaining = time;
        true
    }

    /// `tick` on the server (not creative): the time burns down; special fuel ends in half a
    /// capacity of normal fuel. True when it calls `updateBlockState` (its block then shows
    /// [`heat`](Self::heat)): every tick on normal fuel, and when the time runs out. Special
    /// fuel, or a time left with none, leaves the block as it is.
    pub fn tick(&mut self) -> bool {
        if self.remaining > 0 {
            self.remaining -= 1;
        }
        let normal = self.fuel == Fuel::Normal;
        if self.remaining > 0 {
            return normal;
        }
        if self.fuel == Fuel::Special {
            self.fuel = Fuel::Normal;
            self.remaining = MAX_HEAT_CAPACITY / 2;
        } else {
            self.fuel = Fuel::None;
        }
        true
    }
}

/// The `blaze` property's value for a heat level.
pub fn heat_name(h: Heat) -> &'static str {
    match h {
        Heat::None => "none",
        Heat::Smouldering => "smouldering",
        Heat::Fading => "fading",
        Heat::Kindled => "kindled",
        Heat::Seething => "seething",
    }
}

/// `BlazeBurnerRenderer.getBlazeModel` with nothing above it: the head's partial.
pub fn head(h: Heat) -> &'static str {
    match h {
        Heat::Seething => "part_blaze_super",
        Heat::Fading | Heat::Kindled => "part_blaze_idle",
        _ => "part_blaze_inert",
    }
}

/// `AngleHelper.getShortestAngleDiff`.
pub fn shortest_angle(from: f32, to: f32) -> f32 {
    let d = (to - from).rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// `BlazeBurnerMovementBehaviour`'s `headAngle`: the head of a burner riding a structure, in the
/// structure's own frame (degrees), this tick's and the last's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RidingHead {
    pub angle: f32,
    pub last: f32,
}

impl RidingHead {
    /// `startWithValue`.
    pub fn new(angle: f32) -> RidingHead {
        RidingHead { angle, last: angle }
    }

    /// `tick`: half the way to `target`, at most 5 degrees unless it is `quick` (a conductor on
    /// the move).
    pub fn tick(&mut self, target: f32, quick: bool) {
        self.last = self.angle;
        let step = shortest_angle(self.angle, target) * 0.5;
        self.angle += if quick { step } else { step.clamp(-5.0, 5.0) };
    }
}

/// `getTargetAngle` of a conductor on the move: along `motion` (`relativeMotion`), in a carriage
/// assembled toward `heading`. None while it stands.
pub fn conductor_angle(motion: [f64; 3], heading: [i32; 2]) -> Option<f32> {
    if motion.iter().all(|v| v.abs() < 1.0e-5) {
        return None;
    }
    let angle = (-motion[0].atan2(motion[2])).to_degrees() as f32;
    // `getInitialOrientation` is across the way the carriage was assembled.
    Some(if heading[1] != 0 {
        angle + 180.0
    } else {
        angle
    })
}

/// `getTargetAngle` toward a player at `to` from the burner, both in the structure's own frame.
pub fn player_angle(to: [f64; 3]) -> f32 {
    (-to[2].atan2(to[0])).to_degrees() as f32 - 90.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `BlazeBurnerMovementBehaviour`: a head at 0 looks north, and a conductor looks ahead.
    #[test]
    fn a_splash_reaches_the_block_it_hits_and_around_the_side_it_hit() {
        let up = splashed([0, 64, 0], [0, 1, 0]);
        assert_eq!(up[..2], [[0, 65, 0], [0, 64, 0]]);
        for beside in [[1, 65, 0], [-1, 65, 0], [0, 65, 1], [0, 65, -1]] {
            assert!(up[2..].contains(&beside));
        }
        assert_eq!(splashed([0, 64, 0], [1, 0, 0])[0], [1, 64, 0]);
    }

    #[test]
    fn a_burner_s_sounds_vary_as_create_s() {
        assert_eq!(fuelled(0.0, 0.0).1..fuelled(1.0, 1.0).1, 0.125..0.25);
        assert_eq!([fuelled(0.0, 0.0).2, fuelled(0.0, 1.0).2], [0.75, 0.5]);
        let ambient = [heat_changed(0.0, 0.0), heat_changed(1.0, 1.0)];
        assert_eq!(ambient.map(|(_, volume, _)| volume), [0.125, 0.25]);
        assert_eq!(
            ambient.map(|(_, _, pitch)| (pitch * 100.0).round()),
            [115.0, 90.0]
        );
        assert_eq!(extinguished(0.5, 0.5).1, 0.5);
    }

    #[test]
    fn a_riding_head_looks_ahead_or_at_the_player() {
        let same = |a: f32, b: f32| shortest_angle(a, b).abs() < 1.0e-3;
        for (way, angle) in [
            ([0, -1], 0.0),
            ([0, 1], 180.0),
            ([1, 0], -90.0),
            ([-1, 0], 90.0),
        ] {
            let to = [f64::from(way[0]), 0.0, f64::from(way[1])];
            assert!(same(player_angle(to), angle), "{way:?}");
            let ahead = conductor_angle(to.map(|v| v * 0.3), way).unwrap();
            assert!(same(ahead, angle), "{way:?} {ahead}");
        }
        assert_eq!(conductor_angle([0.0; 3], [1, 0]), None);
        let mut head = RidingHead::new(170.0);
        head.tick(-170.0, false);
        assert_eq!((head.last, head.angle), (170.0, 175.0));
        head.tick(95.0, true);
        assert_eq!((head.last, head.angle), (175.0, 135.0));
    }

    #[test]
    fn coal_burns_down_through_the_heat_levels() {
        let mut b = Burner::default();
        assert_eq!(b.heat(), Heat::Smouldering);
        assert!(b.try_fuel(Fuel::Normal, 1600, true));
        assert_eq!(b.heat(), Heat::Kindled);
        // A second coal tops it up (a player overflows past the threshold).
        assert!(b.try_fuel(Fuel::Normal, 1600, true));
        assert_eq!(b.remaining, 3200);
        assert!(
            !b.try_fuel(Fuel::Normal, 1600, false),
            "a machine can't overfill it"
        );
        for _ in 0..3200 - 124 {
            b.tick();
        }
        assert_eq!(b.heat(), Heat::Fading, "under 1.25% of capacity");
        for _ in 0..124 {
            b.tick();
        }
        assert_eq!((b.fuel, b.heat()), (Fuel::None, Heat::Smouldering));
        assert!(!b.burning());
    }

    #[test]
    fn fuel_times_wrap_as_java_ints() {
        let mut b = Burner {
            fuel: Fuel::Normal,
            remaining: 1,
            ..Burner::default()
        };
        assert!(b.try_fuel(Fuel::Normal, i32::MAX, false));
        assert_eq!(b.remaining, -2147483648);
        assert_eq!(b.heat(), Heat::Fading);
        b.tick();
        assert_eq!((b.fuel, b.remaining), (Fuel::None, -2147483648));

        let mut b = Burner {
            fuel: Fuel::Normal,
            remaining: 600,
            ..Burner::default()
        };
        assert!(b.try_fuel(Fuel::Normal, i32::MAX, true));
        assert_eq!(b.remaining, -2147483049);
    }

    #[test]
    fn the_lazy_tick_looks_for_a_ticker_at_initialize_then_every_eleven_ticks() {
        let mut b = Burner::default();
        let mut looked = Vec::new();
        for tick in 1..=33 {
            b.lazy_tick(|| {
                looked.push(tick);
                tick > 5
            });
        }
        assert_eq!(looked, [1, 11, 22, 33]);
        // The last look found a ticker; one found nothing before it.
        assert!(b.stock_keeper);
        let mut b = Burner::default();
        b.lazy_tick(|| true);
        assert!(b.stock_keeper);
        for _ in 0..9 {
            b.lazy_tick(|| false);
            assert!(b.stock_keeper, "it only looks again at the next lazy tick");
        }
        b.lazy_tick(|| false);
        assert!(!b.stock_keeper);
    }

    #[test]
    fn a_stock_keeper_renders_at_least_fading() {
        let mut b = Burner::default();
        for h in [
            Heat::None,
            Heat::Smouldering,
            Heat::Fading,
            Heat::Kindled,
            Heat::Seething,
        ] {
            assert_eq!(b.render_heat(h), h, "not a keeper");
        }
        b.stock_keeper = true;
        assert_eq!(b.render_heat(Heat::Smouldering), Heat::Fading);
        assert_eq!(b.render_heat(Heat::None), Heat::Fading);
        assert_eq!(b.render_heat(Heat::Fading), Heat::Fading);
        assert_eq!(b.render_heat(Heat::Kindled), Heat::Kindled);
        assert_eq!(b.render_heat(Heat::Seething), Heat::Seething);
    }

    #[test]
    fn a_blaze_cake_superheats_then_falls_back() {
        let mut b = Burner::default();
        assert!(b.try_fuel(Fuel::Special, 3200, true));
        assert!(
            !b.try_fuel(Fuel::Normal, 1600, true),
            "normal fuel can't replace special"
        );
        assert_eq!(b.heat(), Heat::Seething);
        for _ in 0..3200 {
            b.tick();
        }
        assert_eq!((b.fuel, b.remaining), (Fuel::Normal, 5000));
        assert_eq!(head(b.heat()), "part_blaze_idle");
    }

    #[test]
    fn a_tick_sets_the_block_s_heat_on_normal_fuel_and_when_it_runs_out() {
        // `tick`: `updateBlockState` every tick of normal fuel.
        let mut b = Burner::default();
        assert!(b.try_fuel(Fuel::Normal, 2, true));
        assert!(b.tick(), "normal fuel, time left");
        assert!(b.tick(), "normal fuel ran out");
        assert_eq!(b.fuel, Fuel::None);
        // Special fuel leaves the block as it is until it ends in normal fuel.
        let mut b = Burner::default();
        assert!(b.try_fuel(Fuel::Special, 2, true));
        assert!(!b.tick(), "special fuel, time left");
        assert!(b.tick(), "special fuel ran out");
        assert_eq!((b.fuel, b.remaining), (Fuel::Normal, 5000));
        assert!(b.tick());
        // A time left without fuel (`fuelLevel` 0 with `burnTimeRemaining`) burns down unseen.
        let mut b = Burner {
            remaining: 2,
            ..Burner::default()
        };
        assert!(!b.tick());
        assert!(b.tick(), "the time ran out");
        assert!(!b.burning());
    }

    #[test]
    fn a_creative_cake_cycles_the_heat_and_refuses_fuel() {
        let mut b = Burner::default();
        assert!(b.try_fuel(Fuel::Normal, 1600, true));
        assert_eq!(
            b.creative_fuel(b.heat()),
            Heat::Seething,
            "kindled goes on to seething"
        );
        assert_eq!(b.creative_fuel(b.heat()), Heat::Smouldering);
        assert_eq!(
            b.creative_fuel(b.heat()),
            Heat::Kindled,
            "fading is skipped"
        );
        // The block's heat counts, not what the burner last burned.
        assert_eq!(b.creative_fuel(Heat::Smouldering), Heat::Kindled);
        assert!(!b.try_fuel(Fuel::Special, 3200, true));
        assert!(!b.burning() && b.saved());
        assert_eq!(b.heat(), Heat::Kindled);
    }

    /// `thrownEggsGetEatenByBurner`: 80 ticks of normal fuel, up to the capacity; special fuel
    /// and a creative heat are left as they are.
    #[test]
    fn an_egg_feeds_a_burner_normal_fuel_up_to_its_capacity() {
        let mut b = Burner::default();
        assert_eq!(
            munch(&mut b),
            Heat::Fading,
            "80 ticks is under the fading mark"
        );
        assert_eq!((b.fuel, b.remaining), (Fuel::Normal, 80));
        b.remaining = MAX_HEAT_CAPACITY - 10;
        munch(&mut b);
        assert_eq!(b.remaining, MAX_HEAT_CAPACITY);

        let mut special = Burner {
            fuel: Fuel::Special,
            remaining: 3200,
            ..Burner::default()
        };
        assert_eq!(munch(&mut special), Heat::Seething);
        assert_eq!(special.remaining, 3200);

        let mut creative = Burner {
            creative: Some(Heat::Fading),
            ..Burner::default()
        };
        assert_eq!(munch(&mut creative), Heat::Fading);
        assert_eq!((creative.fuel, creative.remaining), (Fuel::None, 0));
    }
}
