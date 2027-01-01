//! Create's package entity (`PackageEntity`): a box lying in the world, the size of its style,
//! falling and sliding as a living body does, popping in water, burning, broken by a hit and
//! given back to an empty hand. How it is placed, thrown and dropped (`PackageItem.useOn`,
//! `releaseUsing`, `PackageEntity.fromDroppedItem`), how blocks draw it in
//! (`decreaseInsertionTimer`) and which hits break it (`hurt`). No game types.

use crate::collider::Aabb;
use crate::kinetics::Dir;
use crate::package::style;

/// `createPackageAttributes`: `MAX_HEALTH`.
pub const MAX_HEALTH: f32 = 5.0;
/// The insertion delay a package starts with and counts back up to.
pub const INSERTION_DELAY: i32 = 30;
/// `hurt` by fire while not burning: `setRemainingFireTicks(100)`.
pub const FIRE_TICKS: i32 = 100;
/// `hurt` by fire while burning: `takeDamage(source, 0.15F)`.
pub const FIRE_DAMAGE: f32 = 0.15;
/// `Entity.lavaHurt`: lava's hurt (4), after it sets the body burning for 15 seconds.
pub const LAVA_DAMAGE: f32 = 4.0;

/// `Entity.igniteForSeconds(15)` in lava: burning for at least 300 ticks.
pub fn lava_fire(ticks: i32) -> i32 {
    ticks.max(300)
}
/// `SeatEntity.getCustomEntitySeatOffset` for a package.
pub const SEAT_OFFSET: f64 = 3.0 / 32.0;
/// `build`'s `sized(1, 1)`: the type's box before its box is known.
pub const TYPE_SIZE: f64 = 1.0;
/// `getPassengerAttachmentPoint`: two pixels above vanilla's, the top of its box.
pub const PASSENGER_POINT: [f64; 3] = [0.0, TYPE_SIZE + 2.0 / 16.0, 0.0];

/// `getDefaultDimensions`: `PackageItem.getWidth` and `getHeight`, the style's size in blocks
/// (a block each way for an item that is no package).
pub fn size(item: &str) -> [f32; 2] {
    style(item).map_or([1.0, 1.0], |s| {
        [f32::from(s.width) / 16.0, f32::from(s.height) / 16.0]
    })
}

/// `EntityDimensions.fixed`'s eye height: 0.85 of the height.
pub fn eye_height(size: [f32; 2]) -> f32 {
    size[1] * 0.85
}

/// The box of a package `size` big standing at `at` (its feet centred).
pub fn body_box(at: [f64; 3], size: [f32; 2]) -> Aabb {
    let r = f64::from(size[0]) / 2.0;
    [
        at[0] - r,
        at[1],
        at[2] - r,
        at[0] + r,
        at[1] + f64::from(size[1]),
        at[2] + r,
    ]
}

/// `Entity.isInWall`'s box: as wide as 0.8 of the body, a millionth thick at its eyes.
pub fn eye_box(at: [f64; 3], size: [f32; 2]) -> Aabb {
    let eye = at[1] + f64::from(eye_height(size));
    let r = f64::from(size[0] * 0.8) / 2.0;
    [
        at[0] - r,
        eye - 5.0e-7,
        at[2] - r,
        at[0] + r,
        eye + 5.0e-7,
        at[2] + r,
    ]
}

/// A crumb of a burst box (`PackageEntity.destroy`'s particle, `PackageItem.open`'s ten): from
/// three draws, `offsetRandomly(ZERO, r, .125)` as its motion, starting four motions from `centre`.
pub fn crumb(centre: [f64; 3], draws: [f32; 3]) -> ([f64; 3], [f64; 3]) {
    let motion = draws.map(|v| f64::from((v - 0.5) * 2.0 * 0.125));
    (std::array::from_fn(|i| centre[i] + motion[i] * 4.0), motion)
}

/// Vanilla's living travel in air: gravity (`Attributes.GRAVITY`'s 0.08), the vertical drag
/// (0.98), the horizontal drag (0.91, times the friction of the block under it on the ground)
/// and the speed `LivingEntity.aiStep` rounds to nothing (0.003).
const GRAVITY: f64 = 0.08;
const VERTICAL_DRAG: f64 = 0.98;
const HORIZONTAL_DRAG: f64 = 0.91;
const STILL: f64 = 0.003;

/// A package's own counters: `insertionDelay` and its health.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub insertion_delay: i32,
    pub health: f32,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            insertion_delay: INSERTION_DELAY,
            health: MAX_HEALTH,
        }
    }
}

/// Where `decreaseInsertionTimer` leaves a package.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Centred {
    pub pos: [f64; 3],
    pub motion: [f64; 3],
    pub yaw: f32,
    /// The timer ran out: the block may take it (`centerPackage`'s answer).
    pub ready: bool,
}

impl Body {
    /// `tick`: `insertionDelay = Math.min(insertionDelay + 1, 30)`.
    pub fn tick(&mut self) {
        self.insertion_delay = (self.insertion_delay + 1).min(INSERTION_DELAY);
    }

    /// `decreaseInsertionTimer(targetSpot)`: slowed, drawn a fifth of the way to `target` and
    /// turned half way to its nearest quarter turn; the timer goes down by three.
    pub fn center(
        &mut self,
        pos: [f64; 3],
        motion: [f64; 3],
        yaw: f32,
        target: Option<[f64; 3]>,
    ) -> Centred {
        let (mut pos, mut motion, mut yaw) = (pos, motion, yaw);
        if let Some(t) = target {
            let slowed = motion.map(|v| v * f64::from(0.75f32));
            motion = [slowed[0], slowed[1] * f64::from(0.25f32), slowed[2]];
            pos = std::array::from_fn(|i| pos[i] + (t[i] - pos[i]) * f64::from(0.2f32));
            yaw = crate::arm::angle_lerp(0.5, yaw, quarter_turn(yaw));
        }
        self.insertion_delay = (self.insertion_delay - 3).max(0);
        Centred {
            pos,
            motion,
            yaw,
            ready: self.insertion_delay == 0,
        }
    }

    /// `takeDamage`: down by `amount`; true when it is at half a heart or less and breaks.
    pub fn take_damage(&mut self, amount: f32) -> bool {
        let hp = self.health - amount;
        if hp <= 0.5 {
            return true;
        }
        self.health = hp;
        false
    }
}

/// `((int) getYRot()) / 90 * 90`: the yaw truncated to a quarter turn.
pub fn quarter_turn(yaw: f32) -> f32 {
    ((yaw as i32) / 90 * 90) as f32
}

/// `fromDroppedItem`: a dropped item's motion, half as fast again.
pub fn dropped_motion(item_motion: [f64; 3]) -> [f64; 3] {
    item_motion.map(|v| v * f64::from(1.5f32))
}

/// `fromDroppedItem`: a package dropped with a chute half a block above its feet turns to a
/// quarter turn, to fit it.
pub fn dropped_yaw(yaw: f32, chute_above: bool) -> f32 {
    if chute_above { quarter_turn(yaw) } else { yaw }
}

/// `PackageItem.getPackageVelocity`: the throw's strength after `ticks` held, as a bow's.
pub fn throw_strength(ticks: i32) -> f32 {
    let f = ticks as f32 / 20.0;
    ((f * f + f * 2.0) / 3.0).min(1.0)
}

/// `PackageItem.releaseUsing`: where a package thrown with `strength` from a thrower at `feet`
/// with a box `height` tall, looking along `look`, starts and how fast; None for a throw weaker
/// than a tenth.
pub fn thrown(
    feet: [f64; 3],
    height: f64,
    look: [f64; 3],
    strength: f32,
) -> Option<([f64; 3], [f64; 3])> {
    if f64::from(strength) < 0.1 {
        return None;
    }
    let motion = look.map(|v| v * f64::from(strength * 2.0));
    let from = [feet[0], feet[1] + height / f64::from(2.0f32), feet[2]];
    Some((std::array::from_fn(|i| from[i] + motion[i]), motion))
}

/// `PackageItem.useOn`: where a package of `item` placed against `face` at `click` stands, and
/// the box no other package may be in for it to go there.
pub fn placed(item: &str, click: [f64; 3], face: Dir) -> Option<([f64; 3], Aabb)> {
    let s = style(item)?;
    let h = f64::from(f32::from(s.height) / 16.0);
    let r = f64::from(f32::from(s.width) / 2.0 / 16.0);
    let point = match face {
        Dir::Down => [click[0], click[1] - (h + 0.25), click[2]],
        Dir::Up => click,
        _ => {
            let n = face.offset();
            std::array::from_fn(|i| click[i] + f64::from(n[i]) * r)
        }
    };
    let scan = [
        point[0] - r,
        point[1],
        point[2] - r,
        point[0] + r,
        point[1] + h,
        point[2] + r,
    ];
    Some((point, scan))
}

/// One tick of a package's own motion: what vanilla's `LivingEntity.aiStep` and `travel` do with
/// no one steering it.
pub mod travel {
    use super::*;

    /// `aiStep`: a speed under 0.003 on an axis is none.
    pub fn settle(motion: [f64; 3]) -> [f64; 3] {
        motion.map(|v| if v.abs() < STILL { 0.0 } else { v })
    }

    /// After the move: gravity, then the drags; `ground_friction` is the friction of the block
    /// under it while on the ground.
    pub fn after_move(moved: [f64; 3], ground_friction: Option<f32>) -> [f64; 3] {
        let f = f64::from(ground_friction.unwrap_or(1.0) * HORIZONTAL_DRAG as f32);
        [
            moved[0] * f,
            (moved[1] - GRAVITY) * f64::from(VERTICAL_DRAG as f32),
            moved[2] * f,
        ]
    }

    /// `Entity.move`'s collision flags: an axis the collisions shortened (`!Mth.equal`, so
    /// rounding in the move is no collision).
    pub fn blocked(wanted: [f64; 3], made: [f64; 3]) -> [bool; 3] {
        std::array::from_fn(|i| (wanted[i] - made[i]).abs() >= 1.0e-5)
    }

    /// `Entity.move`'s answer to the velocity: an axis the collisions shortened stops.
    pub fn stopped(motion: [f64; 3], wanted: [f64; 3], made: [f64; 3]) -> [f64; 3] {
        let blocked = blocked(wanted, made);
        std::array::from_fn(|i| if blocked[i] { 0.0 } else { motion[i] })
    }

    /// `LivingEntity.calculateFallDamage` is more than none: a fall of `distance` blocks is heard.
    pub fn hard(distance: f64) -> bool {
        (distance - 3.0).ceil() > 0.0
    }

    /// `verticalCollisionBelow`: it came down on something.
    pub fn landed(wanted: [f64; 3], made: [f64; 3]) -> bool {
        wanted[1] < 0.0 && blocked(wanted, made)[1]
    }
}

/// `canCollideWith`: a package stands only on another package whose top is less than an eighth
/// above its own bottom.
pub fn stands_on(me: &Aabb, other: &Aabb) -> bool {
    other[4] < me[1] + 0.125
}

/// `Shapes.collide` of a box moving by `delta` against `boxes`: y first, then the larger of x
/// and z (`Direction.axisStepOrder`), each axis shortened to the nearest box in the way.
pub fn collide(me: &Aabb, delta: [f64; 3], boxes: &[Aabb]) -> [f64; 3] {
    let order = if delta[0].abs() < delta[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    let mut at = *me;
    let mut out = [0.0; 3];
    for axis in order {
        let mut d = delta[axis];
        for b in boxes {
            d = clip(&at, b, axis, d);
        }
        at[axis] += d;
        at[axis + 3] += d;
        out[axis] = d;
    }
    out
}

/// Vanilla's `AABB` clip on one axis: how far `me` may go along `axis` before touching `b`.
fn clip(me: &Aabb, b: &Aabb, axis: usize, d: f64) -> f64 {
    const EPS: f64 = 1.0e-7;
    let overlaps = (0..3)
        .filter(|&i| i != axis)
        .all(|i| me[i + 3] - EPS > b[i] && me[i] + EPS < b[i + 3]);
    if !overlaps || d == 0.0 {
        return d;
    }
    if d > 0.0 && me[axis + 3] - EPS <= b[axis] {
        d.min(b[axis] - me[axis + 3])
    } else if d < 0.0 && me[axis] + EPS >= b[axis + 3] {
        d.max(b[axis + 3] - me[axis])
    } else {
        d
    }
}

/// `push(Entity)`: whom a package is nudged by. Another package only while that one's bottom is
/// below its top; anything else only while standing no higher than it.
pub fn pushed_by(other_is_package: bool, me: &Aabb, other: &Aabb) -> bool {
    if other_is_package {
        other[1] < me[4]
    } else {
        other[1] <= me[1]
    }
}

/// Vanilla's `Entity.push(Entity)` between two bodies at `a` and `b`: the nudge `b` takes (`a`
/// takes its opposite), None when they are too close on both horizontal axes to tell apart.
pub fn nudge(a: [f64; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let (mut dx, mut dz) = (b[0] - a[0], b[2] - a[2]);
    let mut d = dx.abs().max(dz.abs());
    if d < 0.01 {
        return None;
    }
    d = d.sqrt();
    dx /= d;
    dz /= d;
    let scale = (1.0 / d).min(1.0);
    Some([dx * scale * 0.05, 0.0, dz * scale * 0.05])
}

/// `AbstractMinecart.push(Entity)` of a body at `other` by a cart at `cart`: what the cart takes
/// and what the body takes, None when they are within a hundredth of a block on the ground plane.
pub fn cart_push(cart: [f64; 3], other: [f64; 3]) -> Option<([f64; 3], [f64; 3])> {
    let (dx, dz) = (other[0] - cart[0], other[2] - cart[2]);
    let d2 = dx * dx + dz * dz;
    if d2 < f64::from(1.0e-4_f32) {
        return None;
    }
    let len = d2.sqrt();
    let scale = (1.0 / len).min(1.0) * f64::from(0.1_f32) * 0.5;
    let (x, z) = (dx / len * scale, dz / len * scale);
    Some(([-x, 0.0, -z], [x / 4.0, 0.0, z / 4.0]))
}

/// What a vehicle's own tick does to a package beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VehicleAct {
    /// The package gets in (`startRiding`).
    Board,
    /// It pushes the package.
    Push,
    /// Nothing.
    Nothing,
}

/// A minecart's tick (`OldMinecartBehavior.pushAndPickupEntities`) with a package in its box
/// grown by 0.2 across: a rideable cart moving at least 0.1 a tick takes it in when it carries
/// nothing and the package rides nothing, else the package pushes against it
/// (`package.push(cart)`); a slower or other cart leaves it alone.
pub fn cart_tick(rideable: bool, speed_sq: f64, cart_carries: bool, riding: bool) -> VehicleAct {
    if !rideable || speed_sq < 0.01 {
        VehicleAct::Nothing
    } else if !cart_carries && !riding {
        VehicleAct::Board
    } else {
        VehicleAct::Push
    }
}

/// `AbstractBoat.getMaxPassengers`: one beside a chest, else two.
pub fn boat_seats(chest: bool) -> usize {
    if chest { 1 } else { 2 }
}

/// A boat's tick (`AbstractBoat.tick`) with a package in its box grown by 0.2 across and shrunk
/// by 0.01 up and down: on the server, unless a player steers it, a boat with a free seat takes
/// in a package that rides nothing and is narrower than it; else it pushes the package
/// (`boat.push(package)`).
pub fn boat_tick(
    player_steers: bool,
    passengers: usize,
    seats: usize,
    riding: bool,
    width: f64,
    boat_width: f64,
) -> VehicleAct {
    if !player_steers && passengers < seats && !riding && width < boat_width {
        VehicleAct::Board
    } else {
        VehicleAct::Push
    }
}

/// `AbstractBoat.push(Entity)` of a body that is not a boat: only one whose bottom is no higher
/// than the boat's.
pub fn boat_pushes(other: &Aabb, boat: &Aabb) -> bool {
    other[1] <= boat[1]
}

/// What a hit is, as `hurt` reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hit {
    /// `DamageTypeTags.BYPASSES_INVULNERABILITY`.
    pub bypasses_invulnerability: bool,
    /// The box's item can't be hurt by it (`Item.canBeHurtBy`: a damage-resistant box).
    pub box_resists: bool,
    /// `damageSources().inWall()`.
    pub in_wall: bool,
    pub is_fall: bool,
    pub is_explosion: bool,
    pub is_fire: bool,
    /// The package rides something.
    pub passenger: bool,
    /// The package is burning (`isOnFire`).
    pub on_fire: bool,
    /// The hit's direct entity is an arrow that pierces (`getPierceLevel() > 0`).
    pub piercing_arrow: bool,
    /// The hit's causing entity is a player who may not build (`getAbilities().mayBuild`).
    pub player_may_not_build: bool,
}

/// What `hurt` does to the package.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hurt {
    /// Nothing: the hit is refused.
    Refused,
    /// `remove(KILLED)` without breaking open: nothing drops.
    Removed,
    /// `destroy` and `remove(KILLED)`: it pops and its contents drop. `accepted` is the hit's
    /// answer (a piercing arrow's hit counts).
    Destroyed { accepted: bool },
    /// Set burning for `FIRE_TICKS`.
    Ignited,
    /// `takeDamage(FIRE_DAMAGE)` while burning.
    Burnt,
}

/// `PackageEntity.hurt`, after the guards the game runs first (a removed package, the
/// `Invulnerable` flag, `isInvulnerableTo`).
pub fn hurt(hit: Hit, insertion_delay: i32) -> Hurt {
    if hit.bypasses_invulnerability {
        return Hurt::Removed;
    }
    if hit.box_resists {
        return Hurt::Refused;
    }
    if hit.in_wall && (hit.passenger || insertion_delay < 20) {
        return Hurt::Refused;
    }
    if hit.is_fall {
        return Hurt::Refused;
    }
    if hit.is_explosion {
        return Hurt::Destroyed { accepted: false };
    }
    if hit.is_fire {
        return if hit.on_fire {
            Hurt::Burnt
        } else {
            Hurt::Ignited
        };
    }
    if hit.player_may_not_build {
        return Hurt::Refused;
    }
    Hurt::Destroyed {
        accepted: hit.piercing_arrow,
    }
}

/// `FunnelBlock.entityInside` for a package: the funnel's opening, an eighth in from its centre
/// toward its back (an item's is a quarter).
pub const FUNNEL_INSET: f64 = 0.125;

/// `FunnelBlock.entityInside`: where a package in the funnel at `pos` facing `facing` is drawn
/// to (its opening, lowered half a block, or raised a quarter for a floor funnel).
pub fn funnel_target(pos: [i32; 3], facing: Dir) -> [f64; 3] {
    let o = facing.offset();
    let y = match facing {
        Dir::Up => 0.25,
        _ => -0.5,
    };
    let open: [f64; 3] =
        std::array::from_fn(|i| f64::from(pos[i]) + 0.5 - f64::from(o[i]) * FUNNEL_INSET);
    [open[0], open[1] + f64::from(y as f32), open[2]]
}

/// `BeltBlock.entityInside` and `SharedDepotBlockMethods.onLanded`: the block's centre lifted five
/// pixels.
pub fn surface_target(pos: [i32; 3]) -> [f64; 3] {
    [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 0.5 + f64::from(5.0f32 / 16.0),
        f64::from(pos[2]) + 0.5,
    ]
}

/// `AbstractChuteBlock.updateEntityAfterFallOn`: the bottom centre of the block above the chute.
pub fn chute_target(pos: [i32; 3]) -> [f64; 3] {
    [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 1.0,
        f64::from(pos[2]) + 0.5,
    ]
}

/// `PackageClientInteractionHandler.onPlayerPunchPackage`: the client's attack wait
/// (`Minecraft.missTime`) after its player punches a package, so a held click doesn't go on to
/// mine the block behind it.
pub const PUNCH_MISS_TIME: u8 = 10;

/// The local player's attack wait (`Minecraft.missTime`) as a package punch sets it: counted
/// down once a client tick and cleared once the attack key is up (`continueAttack(false)`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MissTime(u8);

impl MissTime {
    /// A package was punched.
    pub fn punched(&mut self) {
        self.0 = PUNCH_MISS_TIME;
    }

    /// The end of a client tick, with whether the attack key is held.
    pub fn tick(&mut self, attack_down: bool) {
        self.0 = if attack_down {
            self.0.saturating_sub(1)
        } else {
            0
        };
    }

    /// Whether an attack, pressed or held, does nothing (`startAttack`, `continueAttack`).
    pub fn waiting(self) -> bool {
        self.0 > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fall_of_more_than_three_blocks_is_heard() {
        assert!(!travel::hard(3.0) && travel::hard(3.1));
    }

    #[test]
    fn centring_takes_ten_calls_from_a_full_timer() {
        let mut b = Body::default();
        let mut c = b.center([0.0; 3], [0.0; 3], 0.0, None);
        let mut calls = 1;
        while !c.ready {
            c = b.center([0.0; 3], [0.0; 3], 0.0, None);
            calls += 1;
        }
        assert_eq!(calls, 10);
    }

    #[test]
    fn a_tick_and_a_centring_net_two_down() {
        let mut b = Body::default();
        b.tick();
        assert_eq!(b.insertion_delay, 30);
        b.center([0.0; 3], [0.0; 3], 0.0, None);
        b.tick();
        assert_eq!(b.insertion_delay, 28);
    }

    #[test]
    fn centring_draws_slows_and_turns() {
        let mut b = Body::default();
        let c = b.center(
            [0.0, 1.0, 0.0],
            [0.4, 0.4, 0.0],
            130.0,
            Some([1.0, 0.0, 1.0]),
        );
        assert!((c.pos[0] - 0.2).abs() < 1e-6);
        assert!((c.pos[1] - 0.8).abs() < 1e-6);
        assert!((c.motion[0] - 0.3).abs() < 1e-6);
        assert!((c.motion[1] - 0.075).abs() < 1e-6);
        // Half way from 130 to 90.
        assert!((c.yaw - 110.0).abs() < 1e-4);
    }

    #[test]
    fn quarter_turns_truncate_toward_zero() {
        assert_eq!(quarter_turn(179.0), 90.0);
        assert_eq!(quarter_turn(-100.0), -90.0);
        assert_eq!(dropped_yaw(271.0, true), 270.0);
        assert_eq!(dropped_yaw(271.0, false), 271.0);
    }

    #[test]
    fn a_throw_is_a_bows_draw() {
        assert_eq!(throw_strength(20), 1.0);
        assert!((throw_strength(10) - 0.416_666_66).abs() < 1e-6);
        assert!(thrown([0.0; 3], 1.8, [0.0, 0.0, 1.0], 0.05).is_none());
        let (from, motion) = thrown([0.0; 3], 1.8, [0.0, 0.0, 1.0], 1.0).unwrap();
        assert_eq!(motion, [0.0, 0.0, 2.0]);
        assert!((from[1] - 0.9).abs() < 1e-6);
        assert_eq!(from[2], 2.0);
    }

    #[test]
    fn placing_below_a_ceiling_hangs_the_box_under_it() {
        let (p, scan) =
            placed("create:cardboard_package_12x12", [0.5, 3.0, 0.5], Dir::Down).unwrap();
        assert_eq!(p, [0.5, 2.0, 0.5]);
        assert_eq!(scan, [0.125, 2.0, 0.125, 0.875, 2.75, 0.875]);
        let (p, _) = placed("create:cardboard_package_12x12", [1.0, 0.2, 0.5], Dir::East).unwrap();
        assert_eq!(p, [1.375, 0.2, 0.5]);
        assert!(placed("minecraft:stone", [0.0; 3], Dir::Up).is_none());
    }

    #[test]
    fn lava_keeps_it_burning_a_while() {
        assert_eq!(lava_fire(0), 300);
        assert_eq!(lava_fire(420), 420);
    }

    #[test]
    fn falling_follows_vanillas_living_drag() {
        let v = travel::after_move([0.0, 0.0, 0.0], None);
        assert!((v[1] + 0.0784).abs() < 1e-6);
        let v = travel::after_move([1.0, 0.0, 0.0], Some(0.6));
        assert!((v[0] - 0.546).abs() < 1e-6);
        assert_eq!(travel::settle([0.002, -0.5, -0.0029]), [0.0, -0.5, 0.0]);
        assert_eq!(
            travel::stopped([0.3, -0.2, 0.1], [0.3, -0.2, 0.1], [0.3, -0.05, 0.1]),
            [0.3, 0.0, 0.1]
        );
        // The move's rounding is no collision: a thrown package keeps its speed.
        let wanted = [2.3e-16, 0.6838801503181458, -1.8793779611587524];
        let made = [0.0, 0.683880150318146, -1.879377961158753];
        assert_eq!(travel::stopped(wanted, wanted, made), wanted);
        assert!(!travel::landed(
            [0.0, -0.5, 0.0],
            [0.0, -0.500_000_000_1, 0.0]
        ));
        assert!(travel::landed([0.0, -0.5, 0.0], [0.0, -0.2, 0.0]));
    }

    #[test]
    fn its_box_is_its_styles() {
        let small = size("create:cardboard_package_10x8");
        assert_eq!(small, [10.0 / 16.0, 8.0 / 16.0]);
        assert_eq!(size("minecraft:stone"), [1.0, 1.0]);
        let b = body_box([0.5, 64.0, 0.5], small);
        assert_eq!(b, [0.1875, 64.0, 0.1875, 0.8125, 64.5, 0.8125]);
    }

    #[test]
    fn a_crumb_flies_out_from_four_motions_off() {
        let (from, motion) = crumb([1.0, 2.0, 3.0], [0.0, 0.5, 1.0]);
        assert_eq!(motion, [-0.125, 0.0, 0.125]);
        assert_eq!(from, [0.5, 2.0, 3.5]);
    }

    #[test]
    fn its_eyes_are_low_in_a_small_box() {
        let small = size("create:cardboard_package_10x8");
        let e = eye_box([0.5, 64.0, 0.5], small);
        assert!((e[1] - 64.425).abs() < 1.0e-6 && e[4] - e[1] < 1.1e-6);
        assert!((e[3] - e[0] - 0.5).abs() < 1.0e-6);
        let full = eye_box([0.5, 64.0, 0.5], [1.0, 1.0]);
        assert!((full[1] - 64.85).abs() < 1.0e-6);
    }

    #[test]
    fn a_package_lands_on_one_below_it() {
        let me = [0.0, 1.0, 0.0, 1.0, 2.0, 1.0];
        let below = [0.0, 0.0, 0.0, 1.0, 0.9, 1.0];
        assert!(stands_on(&me, &below));
        assert!(!stands_on(&me, &[0.0, 0.5, 0.0, 1.0, 1.2, 1.0]));
        let d = collide(&me, [0.0, -0.5, 0.0], &[below]);
        assert!((d[1] + 0.1).abs() < 1e-9);
        // Beside it: no stop.
        let d = collide(&me, [0.0, -0.5, 0.0], &[[2.0, 0.0, 0.0, 3.0, 0.9, 1.0]]);
        assert_eq!(d, [0.0, -0.5, 0.0]);
    }

    #[test]
    fn nudges_push_apart_by_at_most_a_twentieth() {
        let n = nudge([0.0; 3], [0.5, 0.0, 0.0]).unwrap();
        assert!((n[0] - 0.05 * 0.5f64.sqrt()).abs() < 1e-9);
        let far = nudge([0.0; 3], [4.0, 0.0, 0.0]).unwrap();
        assert!((far[0] - 0.05).abs() < 1e-9);
        assert!(nudge([0.0; 3], [0.005, 3.0, 0.0]).is_none());
        let me = [0.0, 1.0, 0.0, 1.0, 2.0, 1.0];
        assert!(pushed_by(true, &me, &[0.0, 1.5, 0.0, 1.0, 2.5, 1.0]));
        assert!(!pushed_by(true, &me, &[0.0, 2.0, 0.0, 1.0, 3.0, 1.0]));
        assert!(pushed_by(false, &me, &[0.0, 0.5, 0.0, 1.0, 2.5, 1.0]));
        assert!(!pushed_by(false, &me, &[0.0, 1.2, 0.0, 1.0, 2.5, 1.0]));
    }

    #[test]
    fn the_hurt_ladder() {
        let h = |hit: Hit| hurt(hit, 30);
        assert_eq!(h(Hit::default()), Hurt::Destroyed { accepted: false });
        assert_eq!(
            h(Hit {
                piercing_arrow: true,
                ..Hit::default()
            }),
            Hurt::Destroyed { accepted: true }
        );
        assert_eq!(
            h(Hit {
                bypasses_invulnerability: true,
                box_resists: true,
                ..Hit::default()
            }),
            Hurt::Removed
        );
        assert_eq!(
            h(Hit {
                is_fall: true,
                ..Hit::default()
            }),
            Hurt::Refused
        );
        let wall = Hit {
            in_wall: true,
            ..Hit::default()
        };
        assert_eq!(hurt(wall, 19), Hurt::Refused);
        assert_eq!(hurt(wall, 20), Hurt::Destroyed { accepted: false });
        assert_eq!(
            h(Hit {
                is_explosion: true,
                player_may_not_build: true,
                ..Hit::default()
            }),
            Hurt::Destroyed { accepted: false }
        );
        let fire = Hit {
            is_fire: true,
            ..Hit::default()
        };
        assert_eq!(h(fire), Hurt::Ignited);
        assert_eq!(
            h(Hit {
                on_fire: true,
                ..fire
            }),
            Hurt::Burnt
        );
        assert_eq!(
            h(Hit {
                player_may_not_build: true,
                ..Hit::default()
            }),
            Hurt::Refused
        );
    }

    #[test]
    fn fire_breaks_a_full_box_on_its_thirtieth_burn() {
        let mut b = Body::default();
        let burns = (1..100).find(|_| b.take_damage(FIRE_DAMAGE)).unwrap();
        assert_eq!(burns, 30);
    }

    #[test]
    fn funnel_and_surface_targets() {
        assert_eq!(funnel_target([0, 0, 0], Dir::Up), [0.5, 0.625, 0.5]);
        assert_eq!(funnel_target([0, 0, 0], Dir::North), [0.5, 0.0, 0.625]);
        assert_eq!(surface_target([1, 2, 3])[1], 2.8125);
        assert_eq!(chute_target([1, 2, 3]), [1.5, 3.0, 3.5]);
    }

    #[test]
    fn a_punch_holds_the_attack_for_nine_ticks_while_held() {
        let mut m = MissTime::default();
        m.punched();
        let mut held = 0;
        loop {
            m.tick(true);
            if !m.waiting() {
                break;
            }
            held += 1;
        }
        assert_eq!(held, 9);
    }

    #[test]
    fn releasing_the_attack_ends_the_wait() {
        let mut m = MissTime::default();
        m.punched();
        m.tick(true);
        m.tick(false);
        assert!(!m.waiting());
    }

    #[test]
    fn a_cart_takes_the_push_and_the_body_a_quarter() {
        let (cart, body) = cart_push([0.0, 0.0, 0.0], [0.5, 0.0, 0.0]).unwrap();
        let full = f64::from(0.1_f32) * 0.5;
        assert!((cart[0] + full).abs() < 1e-12);
        assert!((body[0] - full / 4.0).abs() < 1e-12);
        let (cart, _) = cart_push([0.0, 0.0, 0.0], [3.0, 0.0, 4.0]).unwrap();
        assert!((cart[0] + 0.6 / 5.0 * full).abs() < 1e-12);
        assert_eq!(cart_push([0.0, 5.0, 0.0], [0.005, 0.0, 0.005]), None);
    }

    #[test]
    fn carts_take_in_only_when_rideable_moving_and_empty() {
        assert_eq!(cart_tick(true, 0.01, false, false), VehicleAct::Board);
        assert_eq!(cart_tick(true, 0.01, true, false), VehicleAct::Push);
        assert_eq!(cart_tick(true, 0.01, false, true), VehicleAct::Push);
        assert_eq!(cart_tick(true, 0.009, false, false), VehicleAct::Nothing);
        assert_eq!(cart_tick(false, 1.0, false, false), VehicleAct::Nothing);
    }

    #[test]
    fn boats_take_in_a_narrower_package_with_a_seat_free() {
        assert_eq!(
            boat_tick(false, 0, boat_seats(false), false, 0.75, 1.375),
            VehicleAct::Board
        );
        assert_eq!(
            boat_tick(false, 1, boat_seats(true), false, 0.75, 1.375),
            VehicleAct::Push
        );
        assert_eq!(
            boat_tick(true, 1, boat_seats(false), false, 0.75, 1.375),
            VehicleAct::Push
        );
        assert_eq!(boat_tick(false, 0, 2, false, 1.5, 1.375), VehicleAct::Push);
        assert_eq!(boat_tick(false, 0, 2, true, 0.75, 1.375), VehicleAct::Push);
        let boat = [0.0, 1.0, 0.0, 1.0, 1.5, 1.0];
        assert!(boat_pushes(&[0.0, 1.0, 0.0, 1.0, 2.0, 1.0], &boat));
        assert!(!boat_pushes(&[0.0, 1.1, 0.0, 1.0, 2.0, 1.0], &boat));
    }
}
