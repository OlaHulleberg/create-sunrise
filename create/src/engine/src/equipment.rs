//! Create's diving gear, backtank and extendo grip (`content/equipment/armor`,
//! `content/equipment/extendoGrip`): the backtank filled by its shaft (`BacktankBlockEntity.tick`),
//! the air kept on the item (`BacktankUtil`), the diving helmet's breathing
//! (`DivingHelmetItem.breatheUnderwater`), the diving boots' sinking (`DivingBootsItem`) and the
//! extendo grip's reach (`ExtendoGripItem`).

use crate::config::Server;

/// `Entity.getMaxAirSupply` of a player: what the helmet refills to.
pub const MAX_AIR_SUPPLY: i32 = 300;
/// `ExtendoGripItem.MAX_DAMAGE`.
pub const EXTENDO_GRIP_DURABILITY: u32 = 200;
/// The id of Create's backtank air (`AllDataComponents.BACKTANK_AIR`), kept in the stack's
/// `minecraft:custom_data` here (Horizon adds no component types).
pub const AIR_KEY: &str = "create:backtank_air";
/// `AllEnchantments.CAPACITY`.
pub const CAPACITY: &str = "create:capacity";

/// `BacktankUtil.maxAir(enchantLevel)`.
pub fn max_air(capacity_level: i32, rules: &Server) -> i32 {
    (rules.enchanted_backtank_capacity)
        .saturating_mul(capacity_level)
        .saturating_add(rules.air_in_backtank)
}

/// `BacktankUtil.getAir`: the stored air, at most the stack's maximum.
pub fn air(stored: i32, max: i32) -> i32 {
    stored.min(max)
}

/// `ComparatorUtil.fractionToRedstoneLevel`.
pub fn fraction_to_redstone_level(frac: f64) -> i32 {
    (frac * 14.0 + if frac > 0.0 { 1.0 } else { 0.0 })
        .clamp(0.0, 15.0)
        .floor() as i32
}

/// Air added per fill of a backtank turning at `speed` RPM
/// (`Mth.clamp(((int) abs - 100) / 20, 1, 5)`).
pub fn fill_increment(speed: f32) -> i32 {
    ((speed.abs() as i32 - 100) / 20).clamp(1, 5)
}

/// Ticks waited after a fill (`Mth.clamp((int) (128f - abs / 5f) - 108, 0, 20)`).
pub fn fill_delay(speed: f32) -> i32 {
    ((128.0f32 - speed.abs() / 5.0) as i32 - 108).clamp(0, 20)
}

/// A placed backtank (`BacktankBlockEntity`): `airLevel`, `airLevelTimer` and
/// `capacityEnchantLevel`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Backtank {
    pub air: i32,
    pub timer: i32,
    pub capacity: i32,
}

/// What one fill changed: whether the comparator output moved, and whether it is now full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filled {
    pub comparator_changed: bool,
    pub full: bool,
}

impl Backtank {
    pub fn max_air(&self, rules: &Server) -> i32 {
        max_air(self.capacity, rules)
    }

    /// `getComparatorOutput`.
    pub fn comparator(&self, rules: &Server) -> i32 {
        fraction_to_redstone_level(f64::from(self.air as f32 / self.max_air(rules) as f32))
    }

    /// Whether its tick does anything: turning, not waterlogged, and waiting or not full.
    pub fn ticks(&self, speed: f32, waterlogged: bool, rules: &Server) -> bool {
        speed != 0.0 && !waterlogged && (self.timer > 0 || self.air != self.max_air(rules))
    }

    /// The server's `tick`: nothing without speed or when waterlogged; else the timer counts
    /// down, then air is added by the speed, up to the maximum, and the timer set again.
    pub fn tick(&mut self, speed: f32, waterlogged: bool, rules: &Server) -> Option<Filled> {
        if speed == 0.0 || waterlogged {
            return None;
        }
        if self.timer > 0 {
            self.timer -= 1;
            return None;
        }
        let max = self.max_air(rules);
        if self.air == max {
            return None;
        }
        let before = self.comparator(rules);
        self.air = max.min(self.air.saturating_add(fill_increment(speed)));
        let filled = Filled {
            comparator_changed: self.comparator(rules) != before,
            full: self.air == max,
        };
        self.timer = fill_delay(speed);
        Some(filled)
    }
}

/// A warning `BacktankUtil.sendWarning` shows as a subtitle: the tank went to a tenth, or ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// `create.backtank.low`, gold.
    Low,
    /// `create.backtank.depleted`, red.
    Depleted,
}

impl Warning {
    pub fn key(self) -> &'static str {
        match self {
            Warning::Low => "create.backtank.low",
            Warning::Depleted => "create.backtank.depleted",
        }
    }
}

/// `BacktankUtil.consumeAir`: the air left after taking `amount` from a tank holding `stored`
/// that holds `max`, and the warnings crossed (a tenth of the maximum, then 1).
pub fn consume_air(stored: i32, max: i32, amount: i32) -> (i32, Vec<Warning>) {
    let before = air(stored, max);
    let after = (before - amount).max(0);
    let mut warnings = Vec::new();
    for threshold in [max as f32 / 10.0, 1.0] {
        // sendWarning: only when this use crossed the threshold.
        if after as f32 > threshold || before as f32 <= threshold {
            continue;
        }
        warnings.push(if threshold == 1.0 {
            Warning::Depleted
        } else {
            Warning::Low
        });
    }
    (after.min(max), warnings)
}

/// `BacktankUtil.canAbsorbDamage`'s cost for a tool with `uses_per_tank` free uses, one at least.
pub fn absorb_cost(uses_per_tank: i32, rules: &Server) -> i32 {
    (rules.air_in_backtank / uses_per_tank.max(1)).max(1)
}

/// A worn tank as `BacktankUtil.getAllWithAir` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tank {
    /// Its slot, for the glue.
    pub slot: usize,
    /// Its stored air and the most it holds (`BacktankUtil.maxAir`).
    pub stored: i32,
    pub max: i32,
    /// `has(DataComponents.FIRE_RESISTANT)`: the netherite backtank.
    pub fire_resistant: bool,
}

impl Tank {
    pub fn air(&self) -> i32 {
        air(self.stored, self.max)
    }

    /// `BacktankItem.getBarWidth`: 13 steps of the air left.
    pub fn bar_width(&self) -> i32 {
        air_bar_width(self.stored, self.max)
    }

    /// A worn armour stack as `BacktankUtil`'s supplier takes it: only a stack whose item is
    /// in `#create:pressurized_air_sources` is a tank. `read` runs only for tagged stacks.
    pub fn worn(
        slot: usize,
        pressurized_air_source: bool,
        read: impl FnOnce() -> (i32, i32, bool),
    ) -> Option<Tank> {
        pressurized_air_source.then(|| {
            let (stored, max, fire_resistant) = read();
            Tank {
                slot,
                stored,
                max,
                fire_resistant,
            }
        })
    }
}

/// `BacktankItem.getBarWidth`: 13 steps of the air left for `stored` air of `max`.
pub fn air_bar_width(stored: i32, max: i32) -> i32 {
    let air = air(stored, max);
    (13.0 * (air as f32 / max as f32).clamp(0.0, 1.0)).round() as i32
}

/// `BacktankUtil.getAllWithAir`: the tanks with air left, the emptiest first (a stable sort, as
/// Java's `List.sort`).
pub fn with_air(tanks: &[Tank]) -> Vec<Tank> {
    let mut all: Vec<Tank> = tanks.iter().copied().filter(|t| t.air() > 0).collect();
    all.sort_by_key(|t| t.air());
    all
}

/// `BacktankUtil.getBarWidth` over the worn tanks: none without air; one tank's width, or the
/// rounded average of each tank's.
pub fn bar_width(tanks: &[Tank]) -> Option<i32> {
    let widths: Vec<i32> = with_air(tanks).iter().map(Tank::bar_width).collect();
    match widths.as_slice() {
        [] => None,
        [one] => Some(*one),
        many => Some((many.iter().sum::<i32>() as f32 / many.len() as f32).round() as i32),
    }
}

/// What the diving helmet does this tick (`DivingHelmetItem.breatheUnderwater`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Breath {
    /// The slot of the tank to take one air from (every 20 game ticks).
    pub consume: Option<usize>,
    /// Breathe (`setCanBreathe`) and refill the air supply to its maximum.
    pub refill: bool,
    /// Diving in lava in a netherite helmet with air in a tank (`DIVING_SUIT_LAVA`).
    pub lava_diving: bool,
}

/// `DivingHelmetItem.breatheUnderwater` for a helmet (`Some(fire_resistant)`, the netherite one)
/// or none, in lava or not, able to breathe without it or not, with the worn tanks.
pub fn breathe(
    helmet: Option<bool>,
    in_lava: bool,
    can_breathe: bool,
    tanks: &[Tank],
    game_time: i64,
) -> Breath {
    let Some(fire_resistant) = helmet else {
        return Breath::default();
    };
    if !fire_resistant && in_lava {
        return Breath::default();
    }
    if can_breathe && !in_lava {
        return Breath::default();
    }
    let tanks = with_air(tanks);
    let Some(first) = tanks.first() else {
        return Breath::default();
    };
    if in_lava && !tanks.iter().any(|t| t.fire_resistant) {
        return Breath {
            lava_diving: true,
            ..Breath::default()
        };
    }
    Breath {
        consume: (game_time % 20 == 0).then_some(first.slot),
        refill: !in_lava,
        lava_diving: in_lava,
    }
}

/// `VisualBacktankAir`, what `RemainingAirOverlay` tells the time left by: the air of all the worn
/// tanks while the helmet gives its wearer breath or, in lava, uses it up.
pub fn air_left(
    helmet: Option<bool>,
    in_lava: bool,
    can_breathe: bool,
    tanks: &[Tank],
) -> Option<i32> {
    let used = breathe(helmet, in_lava, can_breathe, tanks, 0)
        .consume
        .is_some();
    used.then(|| {
        tanks
            .iter()
            .map(|t| t.air().max(0))
            .fold(0, i32::saturating_add)
    })
}

/// The overlay's time, `StringUtil.formatTickDuration` of a second for each air but the one in use
/// at `tick_rate` ticks a second, and its colour: under a minute it flashes redder and redder.
pub fn time_left(air: i32, tick_rate: f32) -> (String, u32) {
    let ticks = i64::from((air - 1).max(0)) * 20;
    let seconds = (ticks as f32 / tick_rate) as i64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let time = if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    };
    let mut color = 0xFFFF_FFFF;
    if air < 60 && air % 2 == 0 {
        let white = (255.0 * (air as f32 / 60.0).max(0.25)) as u32;
        color = 0xFFFF_0000 | white << 8 | white;
    }
    (time, color)
}

/// What `DivingBootsItem.accelerateDescentUnderwater` reads of the wearer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Diver {
    pub motion: [f64; 3],
    pub jumping: bool,
    pub on_ground: bool,
    pub vertical_collision: bool,
    /// `zza` and `xxa`: forward and sideways input.
    pub zza: f32,
    pub xxa: f32,
    pub shift: bool,
}

/// `DivingBootsItem.affects`: worn, in water, not swimming, not flying.
pub fn boots_affect(worn: bool, in_water: bool, swimming: bool, flying: bool) -> bool {
    worn && in_water && !swimming && !flying
}

/// `DivingBootsItem.accelerateDescentUnderwater`: the new motion and whether on the ground.
pub fn accelerate_descent(d: &Diver) -> ([f64; 3], bool) {
    let mut motion = d.motion;
    let mut on_ground = d.on_ground || d.vertical_collision;
    if d.jumping && on_ground {
        motion[1] += f64::from(0.5f32);
        on_ground = false;
    } else {
        motion[1] += f64::from(-0.05f32);
    }
    let multiplier = f64::from(1.3f32);
    let horizontal = (motion[0] * motion[0] + motion[2] * motion[2]).sqrt();
    if horizontal < f64::from(0.145f32) && (d.zza > 0.0 || d.xxa != 0.0) && !d.shift {
        motion[0] *= multiplier;
        motion[2] *= multiplier;
    }
    (motion, on_ground)
}

/// What `DivingBootsItem.getMovementMultiplier` reads of a wearer of netherite diving boots
/// after its move in lava.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LavaWalker {
    pub motion: [f64; 3],
    pub on_ground: bool,
    pub jumping: bool,
    /// `LavaGrounded`: on the ground when this tick's move began.
    pub was_grounded: bool,
    pub eye_in_lava: bool,
    pub sprinting: bool,
}

/// `DivingBootsItem.getMovementMultiplier`.
pub fn lava_movement_multiplier(w: &LavaWalker) -> [f64; 3] {
    let y = w.motion[1];
    let mut vertical = if y < 0.0 {
        (2.5 - y.abs() * 2.0).max(0.0)
    } else {
        1.0
    };
    if !w.on_ground {
        if w.jumping && w.was_grounded {
            vertical = if y == 0.0 {
                0.0
            } else {
                (if w.eye_in_lava { 1.0 } else { 0.5 }) / y
            };
        } else if y > 0.0 {
            vertical = 1.3;
        }
        return [1.75, vertical, 1.75];
    }
    let horizontal = if w.sprinting { 1.85 } else { 1.75 };
    [horizontal, vertical, horizontal]
}

/// `LavaSwimmingMixin.onLavaTravel`: the velocity after the move in lava, scaled.
pub fn lava_travel(w: &LavaWalker) -> [f64; 3] {
    let m = lava_movement_multiplier(w);
    [w.motion[0] * m[0], w.motion[1] * m[1], w.motion[2] * m[2]]
}

/// `ExtendoGripItem.singleRangeAttributeModifier` / `doubleRangeAttributeModifier`, on
/// `BLOCK_INTERACTION_RANGE`.
pub const SINGLE_RANGE: (&str, f64) = ("create:single_range_attribute_modifier", 3.0);
pub const DOUBLE_RANGE: (&str, f64) = ("create:double_range_attribute_modifier", 5.0);

/// `holdingExtendoGripIncreasesRange`: (one grip, two grips) for grips in the main and off hand.
pub fn extendo_reach(main: bool, off: bool) -> (bool, bool) {
    let dual = main && off;
    ((main ^ off) && !dual, dual)
}

/// `dontMissEntitiesWhenYouHaveHighReachDistance`: keep the block if the entity's ray hit
/// is outside the effective reach the player would have without the grip.
pub fn grip_pick_preserves_block(eye: [f64; 3], hit: [f64; 3], ordinary_reach: f64) -> bool {
    let distance_squared: f64 = eye.into_iter().zip(hit).map(|(a, b)| (a - b).powi(2)).sum();
    distance_squared > ordinary_reach.powi(2)
}

/// The parts turned by Create's wrench, potato cannon and worldshaper item renderers.
#[derive(Clone, Copy)]
pub enum ToolSpin {
    Wrench,
    PotatoCannon,
    Worldshaper,
}

impl ToolSpin {
    /// Passive turn in degrees, axis and pivot in model blocks from the item's corner. The
    /// extra turns when scrolling, shooting or using the worldshaper are separate animations.
    pub fn pose(self, seconds: f64) -> (f64, [f64; 3], [f64; 3]) {
        let (speed, axis, pivot) = match self {
            // `ScrollValueHandler`'s passive half degree per tick, one pixel to the right.
            Self::Wrench => (10.0, [0.0, 1.0, 0.0], [9.0 / 16.0, 0.5, 0.5]),
            // `PotatoCannonItemRenderer`: -2.5 degrees per tick, half a pixel up.
            Self::PotatoCannon => (-50.0, [0.0, 0.0, 1.0], [0.5, 8.5 / 16.0, 0.5]),
            // `WorldshaperItemRenderer`: -25 degrees per second, .155 blocks down.
            Self::Worldshaper => (-25.0, [0.0, 0.0, 1.0], [0.5, 0.5 - 0.155, 0.5]),
        };
        ((seconds * speed).rem_euclid(360.0), axis, pivot)
    }
}

/// The first-person grip's extension (`ExtendoGripRenderHandler`).
#[derive(Clone, Copy, Default)]
pub struct GripSwing {
    previous: f32,
    current: f32,
}

impl GripSwing {
    /// The main hand has swung while a grip is shown.
    pub fn observe(&mut self, swing: f32) {
        if swing > 0.0 && 1.0 - swing > self.current {
            self.current = 0.95;
        }
    }

    /// The extension retracts on client ticks, not on render frames.
    pub fn tick(&mut self) {
        self.previous = self.current;
        self.current *= self.current.clamp(0.8, 0.99);
    }

    /// The extension before it is cubed for the grip's model pose.
    pub fn at(self, partial: f32) -> f32 {
        self.previous + partial * (self.current - self.previous)
    }
}

/// Create's wearable and held equipment, by item id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gear {
    Other,
    /// A diving helmet; `true` for the netherite one (fire resistant).
    Helmet(bool),
    /// Diving boots; `true` for the netherite ones.
    Boots(bool),
    ExtendoGrip,
}

impl Gear {
    /// The gear an item id is. A string match: the glue caches it per item, so a tick
    /// compares pointers only. Backtanks are matched by `#create:pressurized_air_sources`
    /// rather than by item id.
    pub fn of(item: &str) -> Gear {
        match item {
            "create:copper_diving_helmet" => Gear::Helmet(false),
            "create:netherite_diving_helmet" => Gear::Helmet(true),
            "create:copper_diving_boots" => Gear::Boots(false),
            "create:netherite_diving_boots" => Gear::Boots(true),
            "create:extendo_grip" => Gear::ExtendoGrip,
            _ => Gear::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grip_extends_on_a_swing_and_retracts_between_ticks() {
        let mut grip = GripSwing::default();
        grip.observe(0.0);
        assert_eq!(grip.at(1.0), 0.0);
        grip.observe(0.25);
        assert_eq!(grip.at(0.5), 0.475);
        grip.tick();
        assert_eq!(grip.at(0.0), 0.95);
        assert!((grip.at(1.0) - 0.9025).abs() < 1e-6);
        grip.observe(0.5);
        assert!((grip.at(1.0) - 0.9025).abs() < 1e-6);
        grip.observe(0.08);
        assert_eq!(grip.at(1.0), 0.95);
    }

    #[test]
    fn the_time_left_is_all_the_worn_air_while_the_helmet_uses_it() {
        let tank = |slot, stored, fire_resistant| Tank {
            slot,
            stored,
            max: 900,
            fire_resistant,
        };
        let copper = [tank(1, 300, false), tank(2, 45, false)];
        assert_eq!(air_left(Some(false), false, false, &copper), Some(345));
        assert_eq!(air_left(None, false, false, &copper), None);
        assert_eq!(air_left(Some(false), false, true, &copper), None);
        assert_eq!(air_left(Some(false), false, false, &[]), None);
        assert_eq!(air_left(Some(true), true, true, &copper), None);
        let netherite = [tank(1, 300, true)];
        assert_eq!(air_left(Some(true), true, true, &netherite), Some(300));
        assert_eq!(air_left(Some(false), true, true, &netherite), None);
    }

    #[test]
    fn the_time_left_flashes_red_in_the_last_minute() {
        let white = 0xFFFF_FFFF;
        assert_eq!(time_left(901, 20.0), ("15:00".into(), white));
        assert_eq!(time_left(4202, 20.0), ("01:10:01".into(), white));
        assert_eq!(time_left(61, 10.0), ("02:00".into(), white));
        assert_eq!(time_left(31, 20.0), ("00:30".into(), white));
        assert_eq!(time_left(30, 20.0), ("00:29".into(), 0xFFFF_7F7F));
        assert_eq!(time_left(2, 20.0), ("00:01".into(), 0xFFFF_3F3F));
    }

    fn fill_ticks(speed: f32) -> (u32, Vec<i32>) {
        let mut b = Backtank::default();
        let mut ticks = 0;
        let mut levels = Vec::new();
        while b.air < b.max_air(&Server::default()) {
            ticks += 1;
            if b.tick(speed, false, &Server::default()).is_some() {
                levels.push(b.air);
            }
            assert!(ticks < 100_000);
        }
        (ticks, levels)
    }

    #[test]
    fn air_per_fill_and_wait_follow_the_speed() {
        // ((int) abs - 100) / 20, clamped to 1..5; (int) (128 - abs / 5) - 108, clamped to 0..20.
        assert_eq!((fill_increment(16.0), fill_delay(16.0)), (1, 16));
        assert_eq!((fill_increment(-16.0), fill_delay(-16.0)), (1, 16));
        assert_eq!((fill_increment(64.0), fill_delay(64.0)), (1, 7));
        assert_eq!((fill_increment(128.0), fill_delay(128.0)), (1, 0));
        assert_eq!((fill_increment(160.0), fill_delay(160.0)), (3, 0));
        assert_eq!((fill_increment(256.0), fill_delay(256.0)), (5, 0));
        assert_eq!((fill_increment(1.0), fill_delay(1.0)), (1, 19));
    }

    #[test]
    fn a_backtank_fills_to_900_at_create_s_rates() {
        // 256 rpm: 5 air a tick, 180 ticks.
        let (ticks, levels) = fill_ticks(256.0);
        assert_eq!((ticks, levels[0], levels.len()), (180, 5, 180));
        // 16 rpm: 1 air, then 16 ticks waiting: 17 ticks a point.
        let (ticks, levels) = fill_ticks(16.0);
        assert_eq!(levels[..3], [1, 2, 3]);
        assert_eq!(ticks, 1 + 899 * 17);
        // 128 rpm: 1 a tick.
        assert_eq!(fill_ticks(128.0).0, 900);
        // Capacity II holds 900 + 2 * 300.
        let mut b = Backtank {
            capacity: 2,
            ..Backtank::default()
        };
        assert_eq!(b.max_air(&Server::default()), 1500);
        for _ in 0..400 {
            b.tick(256.0, false, &Server::default());
        }
        assert_eq!(b.air, 1500);
    }

    #[test]
    fn a_backtank_waits_without_speed_or_in_water_and_stops_when_full() {
        let mut b = Backtank::default();
        assert_eq!(b.tick(0.0, false, &Server::default()), None);
        assert_eq!(b.tick(256.0, true, &Server::default()), None);
        assert_eq!(b.air, 0);
        assert!(
            !b.ticks(0.0, false, &Server::default())
                && !b.ticks(32.0, true, &Server::default())
                && b.ticks(32.0, false, &Server::default())
        );
        b.air = 898;
        let f = b.tick(256.0, false, &Server::default()).unwrap();
        assert_eq!((b.air, f.full, f.comparator_changed), (900, true, true));
        assert_eq!(b.tick(256.0, false, &Server::default()), None);
        assert!(
            !b.ticks(256.0, false, &Server::default()),
            "full and not waiting: nothing to do"
        );
    }

    #[test]
    fn the_comparator_reads_the_fill() {
        let at = |air| {
            Backtank {
                air,
                ..Backtank::default()
            }
            .comparator(&Server::default())
        };
        assert_eq!(at(0), 0);
        assert_eq!(at(1), 1);
        assert_eq!(at(450), 8);
        assert_eq!(at(899), 14);
        assert_eq!(at(900), 15);
    }

    #[test]
    fn only_a_stack_in_pressurized_air_sources_is_a_worn_tank() {
        assert_eq!(
            Tank::worn(2, false, || panic!("non-backtank stack should not be read")),
            None
        );
        assert_eq!(
            Tank::worn(2, true, || (900, 1200, true)),
            Some(Tank {
                slot: 2,
                stored: 900,
                max: 1200,
                fire_resistant: true,
            })
        );
    }

    #[test]
    fn the_tool_bar_averages_each_tank_with_air() {
        let tank = |stored, level| Tank {
            slot: 0,
            stored,
            max: 900 + 300 * level,
            fire_resistant: false,
        };
        assert_eq!(bar_width(&[]), None);
        assert_eq!(bar_width(&[tank(0, 0)]), None);
        assert_eq!(bar_width(&[tank(900, 0)]), Some(13));
        // An empty tank is not in getAllWithAir, so it does not pull the bar down.
        assert_eq!(bar_width(&[tank(900, 0), tank(0, 0)]), Some(13));
        // Each tank's width is rounded before the average: (7 + 13) / 2.
        assert_eq!(bar_width(&[tank(450, 0), tank(900, 0)]), Some(10));
        // A Capacity level raises the tank's maximum, so 900 is 3/4 of 1200.
        assert_eq!(bar_width(&[tank(900, 1)]), Some(10));
    }

    #[test]
    fn air_drains_one_a_second_under_water_with_warnings() {
        let tank = Tank {
            slot: 2,
            stored: 900,
            max: 900,
            fire_resistant: false,
        };
        // Under water (can't breathe): one air every 20 ticks, and breathing is refilled.
        let mut stored = tank.stored;
        for t in 0..200i64 {
            let b = breathe(Some(false), false, false, &[Tank { stored, ..tank }], t);
            assert!(b.refill);
            if let Some(slot) = b.consume {
                assert_eq!(slot, 2);
                stored = consume_air(stored, 900, 1).0;
            }
        }
        assert_eq!(stored, 890);
        // Above water: nothing.
        assert_eq!(
            breathe(Some(false), false, true, &[tank], 0),
            Breath::default()
        );
        // No helmet, or an empty tank: nothing.
        assert_eq!(breathe(None, false, false, &[tank], 0), Breath::default());
        let empty = Tank { stored: 0, ..tank };
        assert_eq!(
            breathe(Some(false), false, false, &[empty], 0),
            Breath::default()
        );
        // The tenth and the last air warn once each.
        assert_eq!(consume_air(91, 900, 1), (90, vec![Warning::Low]));
        assert_eq!(consume_air(90, 900, 1), (89, vec![]));
        assert_eq!(consume_air(2, 900, 1), (1, vec![Warning::Depleted]));
        assert_eq!(consume_air(1, 900, 1), (0, vec![]));
        assert_eq!(consume_air(0, 900, 1), (0, vec![]));
        // More stored than the maximum counts as the maximum.
        assert_eq!(consume_air(5000, 900, 1).0, 899);
    }

    #[test]
    fn passive_tool_parts_turn_about_create_s_axes_and_pivots() {
        assert_eq!(
            ToolSpin::Wrench.pose(2.0),
            (20.0, [0.0, 1.0, 0.0], [0.5625, 0.5, 0.5])
        );
        assert_eq!(
            ToolSpin::PotatoCannon.pose(2.0),
            (260.0, [0.0, 0.0, 1.0], [0.5, 0.53125, 0.5])
        );
        assert_eq!(
            ToolSpin::Worldshaper.pose(2.0),
            (310.0, [0.0, 0.0, 1.0], [0.5, 0.345, 0.5])
        );
    }

    #[test]
    fn the_emptiest_tank_is_used_first() {
        let t = |slot, stored| Tank {
            slot,
            stored,
            max: 900,
            fire_resistant: false,
        };
        let b = breathe(
            Some(false),
            false,
            false,
            &[t(2, 500), t(0, 30), t(1, 0)],
            40,
        );
        assert_eq!(b.consume, Some(0));
    }

    #[test]
    fn lava_needs_netherite_and_only_drains() {
        let copper = Tank {
            slot: 2,
            stored: 900,
            max: 900,
            fire_resistant: false,
        };
        let netherite = Tank {
            fire_resistant: true,
            ..copper
        };
        assert_eq!(
            breathe(Some(false), true, false, &[netherite], 0),
            Breath::default()
        );
        assert_eq!(
            breathe(Some(true), true, false, &[copper], 0),
            Breath {
                lava_diving: true,
                ..Breath::default()
            }
        );
        let b = breathe(Some(true), true, true, &[netherite], 0);
        assert_eq!(
            b,
            Breath {
                consume: Some(2),
                refill: false,
                lava_diving: true
            }
        );
        assert_eq!(
            breathe(Some(true), true, true, &[netherite], 1).consume,
            None
        );
    }

    #[test]
    fn boots_sink_and_jump_off_the_floor() {
        let d = Diver {
            motion: [0.0, 0.0, 0.0],
            jumping: false,
            on_ground: false,
            vertical_collision: false,
            zza: 0.0,
            xxa: 0.0,
            shift: false,
        };
        let (m, ground) = accelerate_descent(&d);
        assert_eq!((m[1], ground), (f64::from(-0.05f32), false));
        let (m, ground) = accelerate_descent(&Diver {
            jumping: true,
            vertical_collision: true,
            ..d
        });
        assert_eq!((m[1], ground), (0.5, false));
        // Walking slowly forward speeds up by 1.3; faster or sneaking does not.
        let walk = Diver {
            motion: [0.1, 0.0, 0.0],
            zza: 1.0,
            ..d
        };
        assert_eq!(accelerate_descent(&walk).0[0], 0.1 * f64::from(1.3f32));
        let fast = Diver {
            motion: [0.2, 0.0, 0.0],
            ..walk
        };
        assert_eq!(accelerate_descent(&fast).0[0], 0.2);
        let sneak = Diver {
            shift: true,
            ..walk
        };
        assert_eq!(accelerate_descent(&sneak).0[0], 0.1);
        assert!(boots_affect(true, true, false, false));
        assert!(!boots_affect(true, true, true, false) && !boots_affect(true, false, false, false));
        assert!(!boots_affect(true, true, false, true) && !boots_affect(false, true, false, false));
    }

    #[test]
    fn netherite_boots_stride_through_lava() {
        let ground = LavaWalker {
            motion: [0.1, -0.2, 0.05],
            on_ground: true,
            jumping: false,
            was_grounded: true,
            eye_in_lava: true,
            sprinting: false,
        };
        assert_eq!(lava_movement_multiplier(&ground), [1.75, 2.1, 1.75]);
        let sprint = LavaWalker {
            sprinting: true,
            ..ground
        };
        assert_eq!(lava_movement_multiplier(&sprint)[0], 1.85);
        let falling = LavaWalker {
            motion: [0.0, -2.0, 0.0],
            ..ground
        };
        assert_eq!(lava_movement_multiplier(&falling)[1], 0.0);
        let rising = LavaWalker {
            motion: [0.0, 0.1, 0.0],
            on_ground: false,
            was_grounded: false,
            ..sprint
        };
        assert_eq!(lava_movement_multiplier(&rising), [1.75, 1.3, 1.75]);
        // Jumping off the lava floor: up 1 with the eyes under, 0.5 with them out.
        let jump = LavaWalker {
            motion: [0.0, 0.04, 0.0],
            jumping: true,
            was_grounded: true,
            ..rising
        };
        assert!((lava_travel(&jump)[1] - 1.0).abs() < 1e-12);
        let shallow = LavaWalker {
            eye_in_lava: false,
            ..jump
        };
        assert!((lava_travel(&shallow)[1] - 0.5).abs() < 1e-12);
        let still = LavaWalker {
            motion: [0.0, 0.0, 0.0],
            ..jump
        };
        assert_eq!(lava_movement_multiplier(&still)[1], 0.0);
        let held = LavaWalker {
            was_grounded: false,
            ..jump
        };
        assert_eq!(lava_movement_multiplier(&held)[1], 1.3);
    }

    #[test]
    fn netherite_boots_walk_four_times_as_far_in_lava() {
        // The game's lava travel: 0.02 of input, the move, then half the velocity. Measured in
        // game: 0.0392 a tick barefoot, 0.1567 in the boots (input 0.98).
        let stride = |boots: bool| {
            let (mut v, mut moved) = (0.0, 0.0);
            for _ in 0..200 {
                moved = v + 0.02;
                v = if boots {
                    lava_travel(&LavaWalker {
                        motion: [moved, 0.0, 0.0],
                        on_ground: true,
                        jumping: false,
                        was_grounded: true,
                        eye_in_lava: true,
                        sprinting: false,
                    })[0]
                } else {
                    moved
                } * 0.5;
            }
            moved
        };
        assert!((stride(false) - 0.04).abs() < 1e-12);
        assert!((stride(true) - 0.16).abs() < 1e-12);
    }

    #[test]
    fn grips_reach_three_further_or_five_with_two() {
        assert_eq!(extendo_reach(false, false), (false, false));
        assert_eq!(extendo_reach(true, false), (true, false));
        assert_eq!(extendo_reach(false, true), (true, false));
        assert_eq!(extendo_reach(true, true), (false, true));
        // One full copper tank pays for 1000 actions: one air each.
        assert_eq!(absorb_cost(1000, &Server::default()), 1);
        assert_eq!(absorb_cost(200, &Server::default()), 4);
    }

    #[test]
    fn grips_preserve_block_hits_only_beyond_ordinary_entity_reach() {
        let eye = [10.0, 20.0, 30.0];
        assert!(!grip_pick_preserves_block(eye, [10.0, 20.0, 32.0], 3.0));
        assert!(!grip_pick_preserves_block(eye, [10.0, 20.0, 33.0], 3.0));
        let hit = [13.0, 24.0, 30.0];
        assert!(grip_pick_preserves_block(eye, hit, 3.0));
        assert!(!grip_pick_preserves_block(eye, hit, 5.0));
    }

    #[test]
    fn gear_is_known_by_id() {
        assert_eq!(
            Gear::of("create:netherite_diving_helmet"),
            Gear::Helmet(true)
        );
        assert_eq!(Gear::of("create:copper_backtank"), Gear::Other);
        assert_eq!(Gear::of("create:copper_diving_boots"), Gear::Boots(false));
        assert_eq!(Gear::of("create:extendo_grip"), Gear::ExtendoGrip);
        assert_eq!(Gear::of("minecraft:iron_helmet"), Gear::Other);
    }
}
