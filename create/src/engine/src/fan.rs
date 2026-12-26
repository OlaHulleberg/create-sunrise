//! Create's encased fan (`EncasedFanBlockEntity`, `AirCurrent`, `FanProcessing`,
//! `AllFanProcessingTypes`): a current in front of the fan (or into it), split into segments by
//! the catalysts it passes (water washes, soul fire haunts, fire smokes, lava blasts), and the
//! items lying in it on depots and belts processed after a while.

use crate::config::Server;
use crate::kinetics::{Dir, convert_to_direction};
use crate::processing::{Book, Recipe, Rng, can_be_automated, roll};

/// `FanProcessingType`s, in `FanProcessingTypeRegistry`'s order (highest priority first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Splashing,
    Haunting,
    Smoking,
    Blasting,
    Custom(&'static str),
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Splashing => "create:splashing",
            Self::Haunting => "create:haunting",
            Self::Smoking => "create:smoking",
            Self::Blasting => "create:blasting",
            Self::Custom(id) => id,
        }
    }
}

pub fn threshold(builtin: Option<Kind>) -> i64 {
    match builtin {
        Some(Kind::Splashing) => 400,
        Some(Kind::Haunting) => 300,
        Some(Kind::Smoking) => 200,
        Some(Kind::Blasting) => 100,
        _ => i64::MIN,
    }
}

pub fn select<T>(
    builtin: Option<Kind>,
    candidates: impl IntoIterator<Item = (&'static str, i32, T)>,
    valid: impl Fn(&T) -> bool,
) -> Option<Kind> {
    let threshold = threshold(builtin);
    candidates
        .into_iter()
        .take_while(|(_, priority, _)| i64::from(*priority) > threshold)
        .find(|(_, _, candidate)| valid(candidate))
        .map(|(id, _, _)| Kind::Custom(id))
        .or(builtin)
}

/// Blaze burner heat (`BlazeBurnerBlock.HeatLevel`), in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heat {
    None,
    Smouldering,
    Fading,
    Kindled,
    Seething,
}

/// `BlazeBurnerBlockEntity.isValidBlockAbove`: whether a burner with `above` over it faces its
/// front and holds still, a basin or any fluid tank.
pub fn stands_over_burner(above: crate::Block) -> bool {
    use crate::Block;
    matches!(
        above,
        Block::Basin | Block::FluidTank | Block::CreativeFluidTank
    )
}

impl Heat {
    /// The heat a `blaze` property value names.
    pub fn from_name(name: &str) -> Option<Heat> {
        Some(match name {
            "none" => Heat::None,
            "smouldering" => Heat::Smouldering,
            "fading" => Heat::Fading,
            "kindled" => Heat::Kindled,
            "seething" => Heat::Seething,
            _ => return None,
        })
    }
}

/// What lies at a block of the current, as `isValidAt` reads it: the catalyst fluid tags, the
/// catalyst block tags, and the state properties they look at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Catalyst {
    /// Fluid tags `fan_processing_catalysts/splashing` and `.../blasting` (water, lava).
    pub water: bool,
    pub lava: bool,
    /// Block tags `fan_processing_catalysts/{splashing,haunting,smoking,blasting}`.
    pub splashing: bool,
    pub haunting: bool,
    pub smoking: bool,
    pub blasting: bool,
    /// `LIT` of a block in `#minecraft:campfires`.
    pub campfire_lit: Option<bool>,
    /// `FLAME_TYPE` of a lit blaze burner: true for soul.
    pub soul_flame: Option<bool>,
    /// `HEAT_LEVEL` of a blaze burner.
    pub heat: Option<Heat>,
}

/// `FanProcessingType.getAt`: the first type, by priority, valid at the block.
pub fn kind_at(c: &Catalyst) -> Option<Kind> {
    if c.water || c.splashing {
        return Some(Kind::Splashing);
    }
    let unlit = c.campfire_lit == Some(false);
    if c.haunting && !unlit && c.soul_flame != Some(false) {
        return Some(Kind::Haunting);
    }
    if c.smoking
        && !unlit
        && c.soul_flame != Some(true)
        && c.heat.is_none_or(|h| h == Heat::Smouldering)
    {
        return Some(Kind::Smoking);
    }
    if c.lava || (c.blasting && c.heat.is_none_or(|h| h >= Heat::Fading)) {
        return Some(Kind::Blasting);
    }
    None
}

/// The farthest another mod's air source may reach (`IAirCurrentSource.getMaxDistance` of its
/// own).
pub const MAX_CUSTOM_DISTANCE: f32 = 64.0;

/// `IAirCurrentSource.getMaxDistance`.
pub fn max_distance(speed: f32, rules: &Server) -> f32 {
    let factor = (speed.abs() / rules.fan_rotation_argmax as f32).min(1.0);
    if speed > 0.0 {
        3.0 + factor * (rules.fan_push_distance as f32 - 3.0)
    } else {
        3.0 + factor * (rules.fan_pull_distance as f32 - 3.0)
    }
}

/// `getAirFlowDirection` against `getAirflowOriginSide` (its facing): pushing when the air
/// leaves through its facing.
pub fn pushing(speed: f32, facing: Dir) -> bool {
    convert_to_direction(speed, facing) > 0.0
}

/// How far a current of `speed` reaches: `custom` (another mod's source's own
/// `getMaxDistance`) clamped to `0..=MAX_CUSTOM_DISTANCE`, nowhere when it is not a finite
/// number, or an encased fan's [`max_distance`] without one.
pub fn reach(custom: Option<f32>, speed: f32, rules: &Server) -> f32 {
    match custom {
        Some(distance) if distance.is_finite() => distance.clamp(0.0, MAX_CUSTOM_DISTANCE),
        Some(_) => 0.0,
        None => max_distance(speed, rules),
    }
}

/// The way the air moves through a current leaving from `facing` (`AirCurrent.direction`): out
/// through it while pushing, in through it while pulling.
pub fn flow_direction(speed: f32, facing: Dir) -> Dir {
    if pushing(speed, facing) {
        facing
    } else {
        facing.opposite()
    }
}

/// The signed speed of a fan facing `facing` whose current is as strong as `magnitude` and
/// pushes when `push`: [`pushing`] of it is `push`. Zero for a zero or not finite `magnitude`.
pub fn signed_speed(magnitude: f32, facing: Dir, push: bool) -> f32 {
    if !magnitude.is_finite() || magnitude == 0.0 {
        return 0.0;
    }
    let size = magnitude.abs();
    if pushing(size, facing) == push {
        size
    } else {
        -size
    }
}

/// A block in the current's way, for `getFlowLimit`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    /// Nothing that stops air (no collision, or `fan_transparent`).
    Open,
    /// A full block: the current ends before it.
    Full,
    /// A partial shape: how deep the air gets into it (`findMaxDepth`); infinite for a hole.
    Depth(f32),
    /// Not loaded.
    Unloaded,
}

/// `AirCurrent.getFlowLimit`.
pub fn flow_limit(max: f32, way: impl Fn(i32) -> Way) -> f32 {
    let mut i = 0;
    while (i as f32) < max {
        match way(i + 1) {
            Way::Unloaded | Way::Full => return i as f32,
            Way::Open => {}
            Way::Depth(d) if d.is_infinite() => {}
            Way::Depth(d) => return (i as f32 + d + 1.0 / 32.0).min(max),
        }
        i += 1;
    }
    max
}

/// The current: its reach and, block by block from the fan, the processing at each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Current {
    pub max: f32,
    pub pushing: bool,
    /// Segments as `AirCurrent.rebuild` makes them: (start, end, type) in offsets from the fan.
    pub segments: Vec<(i32, i32, Option<Kind>)>,
}

impl Current {
    /// `AirCurrent.getLimit`.
    pub fn limit(&self) -> i32 {
        if self.max.fract() == 0.0 {
            self.max as i32
        } else {
            self.max as i32 + 1
        }
    }

    /// `AirCurrent.rebuild` past the flow limit: `kind(i)` the type valid at offset `i`.
    pub fn build(max: f32, pushing: bool, kind: impl Fn(i32) -> Option<Kind>) -> Current {
        let mut c = Current {
            max,
            pushing,
            segments: Vec::new(),
        };
        let limit = c.limit();
        let (start, end, step, to_offset) = if pushing {
            (1, limit, 1, -1)
        } else {
            (limit, 1, -1, 0)
        };
        let mut current: Option<(i32, Option<Kind>)> = None;
        let mut ty = None;
        let mut i = start;
        while i * step <= end * step {
            if let Some(k) = kind(i) {
                ty = Some(k);
            }
            match current {
                None => current = Some((i + to_offset, ty)),
                Some((s, t)) if t != ty => {
                    c.segments.push((s, i + to_offset, t));
                    current = Some((i + to_offset, ty));
                }
                _ => {}
            }
            i += step;
        }
        if let Some((s, t)) = current {
            c.segments.push((s, end + step + to_offset, t));
        }
        c
    }

    /// `AirCurrent.getTypeAt`.
    pub fn type_at(&self, offset: f32) -> Option<Kind> {
        if !(0.0..=self.max).contains(&offset) {
            return None;
        }
        if self.pushing {
            for &(_, end, t) in &self.segments {
                if offset <= end as f32 {
                    return t;
                }
            }
        } else {
            for &(_, end, t) in &self.segments {
                if offset >= end as f32 {
                    return t;
                }
            }
        }
        None
    }
}

/// An item's progress in a current (`TransportedItemStack.processedBy` / `processingTime`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub by: Option<Kind>,
    pub time: i32,
}

impl Progress {
    /// `TransportedItemStack.clearFanProcessingData`.
    pub fn clear(&mut self) {
        *self = Progress::default();
    }
}

/// `time` (`fanProcessingTime`) for each 16 of the stack, and one more.
fn processing_ticks(count: u32, time: i32) -> i32 {
    let modifier = (count.max(1) as i32 - 1) / 16 + 1;
    time.saturating_mul(modifier).saturating_add(1)
}

/// `FanProcessing.applyProcessing` for a transported stack, one tick: true when it is done now
/// (the caller applies the recipe). `can` says whether `kind` processes the stack at all.
pub fn advance(p: &mut Progress, kind: Kind, count: u32, can: bool, time: i32) -> bool {
    if p.by != Some(kind) {
        p.by = Some(kind);
        p.time = processing_ticks(count, time);
        if !can {
            p.time = -1;
        }
        return false;
    }
    if p.time == -1 {
        return false;
    }
    let was = p.time;
    p.time = p.time.wrapping_sub(1);
    was <= 0
}

/// `AirCurrent.bounds`: the block in front of the fan stretched `max` blocks along `facing`
/// (empty under a quarter block), as (min, max) corners.
pub fn bounds(fan: [i32; 3], facing: Dir, max: f32) -> Option<([f64; 3], [f64; 3])> {
    if max < 0.25 {
        return None;
    }
    let o = facing.offset();
    let mut lo = [0.0; 3];
    let mut hi = [0.0; 3];
    for a in 0..3 {
        let start = f64::from(fan[a] + o[a]);
        lo[a] = start;
        hi[a] = start + 1.0;
        let reach = f64::from(max) - 1.0;
        if o[a] > 0 {
            hi[a] += reach;
        } else if o[a] < 0 {
            lo[a] -= reach;
        }
    }
    Some((lo, hi))
}

/// Catnip's `VecHelper.alignedDistanceToFace`: how far `pos` is from the fan's `facing` face along
/// its axis.
pub fn aligned_distance(pos: [f64; 3], fan: [i32; 3], facing: Dir) -> f64 {
    let a = match facing.axis() {
        crate::kinetics::Axis::X => 0,
        crate::kinetics::Axis::Y => 1,
        crate::kinetics::Axis::Z => 2,
    };
    let face = f64::from(fan[a]) + if facing.positive() { 1.0 } else { 0.0 };
    (pos[a] - face).abs()
}

/// `tickAffectedEntities`' push on an entity (an item, a mob, a player): its new motion, `flow`
/// the way the air goes, `distance` from the fan's centre, `sneaking` for one holding sneak.
pub fn push(
    flow: Dir,
    speed: f32,
    max: f32,
    distance: f64,
    motion: [f64; 3],
    sneaking: bool,
) -> [f64; 3] {
    let o = flow.offset();
    let sneak_modifier = if sneaking { 4096.0 } else { 512.0 };
    let acceleration =
        (f64::from(speed.abs()) / sneak_modifier / (distance / f64::from(max))) as f32;
    let mut out = motion;
    for a in 0..3 {
        let add = (f64::from(o[a] as f32 * acceleration) - motion[a]).clamp(-5.0, 5.0);
        out[a] = motion[a] + add / 8.0;
    }
    out
}

/// `FanProcessing.canProcess` for an item entity: its own progress decides once it has some,
/// except below -1, where only `can` does.
pub fn entity_can(p: &Progress, kind: Kind, can: bool) -> bool {
    if p.by != Some(kind) {
        return can;
    }
    match p.time {
        0.. => true,
        -1 => false,
        _ => can,
    }
}

/// `decrementProcessingTime` for an item entity, one tick: true when done now. Unlike a stack on
/// a belt it counts down from the first tick and is done at 0.
pub fn advance_entity(p: &mut Progress, kind: Kind, count: u32, time: i32) -> bool {
    if p.by != Some(kind) {
        p.by = Some(kind);
        p.time = processing_ticks(count, time);
    }
    p.time = p.time.wrapping_sub(1);
    p.time == 0
}

/// The recipe books the fan's types read: Create's splashing and haunting, vanilla's smoking,
/// smelting and blasting (cooking recipes: one ingredient, one result, chance 1).
#[derive(Clone, Copy)]
pub struct Books<'a> {
    pub splashing: &'a Book,
    pub haunting: &'a Book,
    pub smoking: &'a Book,
    pub smelting: &'a Book,
    pub blasting: &'a Book,
}

/// `getRecipeFor(...).filter(CAN_BE_AUTOMATED)`: the first recipe the item fits, unless that one
/// is `_manual_only`.
fn automated<'a>(book: &'a Book, item: &str) -> Option<&'a Recipe> {
    let r = book.get(book.find_single(item)?);
    can_be_automated(&r.id).then_some(r)
}

/// `canProcess`. A blasting current takes any item that doesn't resist fire: without a recipe it
/// burns up.
pub fn can_process(kind: Kind, item: &str, fire_resistant: bool, b: Books) -> bool {
    match kind {
        Kind::Custom(_) => false,
        Kind::Splashing => b.splashing.find_single(item).is_some(),
        Kind::Haunting => b.haunting.find_single(item).is_some(),
        Kind::Smoking => automated(b.smoking, item).is_some(),
        Kind::Blasting => {
            automated(b.smelting, item).is_some()
                || automated(b.blasting, item).is_some()
                || !fire_resistant
        }
    }
}

/// `process` with `RecipeApplier.applyRecipeOn`: the stacks `count` of `item` turn into, or None
/// when nothing happens (`null`). An empty list destroys the stack. `max` gives stack limits.
pub fn process(
    kind: Kind,
    item: &str,
    count: u8,
    b: Books,
    max: impl Fn(&str) -> u8,
    rng: &mut Rng,
) -> Option<Vec<(String, u8)>> {
    match kind {
        Kind::Custom(_) => None,
        Kind::Splashing | Kind::Haunting => {
            let book = if kind == Kind::Splashing {
                b.splashing
            } else {
                b.haunting
            };
            let r = book.get(book.find_single(item)?);
            let mut stacks: Vec<(String, u8)> = Vec::new();
            for _ in 0..count {
                for (it, mut n) in roll(r, rng) {
                    for (prev, m) in stacks.iter_mut() {
                        if n > 0 && *prev == it {
                            let moved = n.min(max(prev).saturating_sub(*m));
                            *m += moved;
                            n -= moved;
                        }
                    }
                    if n > 0 {
                        stacks.push((it, n));
                    }
                }
            }
            Some(stacks)
        }
        Kind::Smoking => Some(multiplied(automated(b.smoking, item)?, count, &max)),
        Kind::Blasting => {
            let smelt = automated(b.smelting, item).or_else(|| automated(b.blasting, item));
            let Some(smelt) = smelt else {
                return Some(Vec::new());
            };
            // What a smoker cooks to the same item, whatever its data (`isSameItem`), burns up
            // instead (an empty list).
            fn same(r: &Recipe) -> Option<&str> {
                let id = crate::arm::item_id(&r.results.first()?.item);
                Some(crate::tank::split_potion_item(id).map_or(id, |(item, _)| item))
            }
            match automated(b.smoking, item) {
                Some(smoked) if same(smoked) == same(smelt) => Some(Vec::new()),
                _ => Some(multiplied(smelt, count, &max)),
            }
        }
    }
}

/// `ItemHelper.multipliedOutput` of a cooking recipe's result.
fn multiplied(r: &Recipe, count: u8, max: &impl Fn(&str) -> u8) -> Vec<(String, u8)> {
    let Some(out) = r.results.first() else {
        return Vec::new();
    };
    let limit = u32::from(max(&out.item).max(1));
    let mut total = u32::from(count) * u32::from(out.count);
    let mut stacks = Vec::new();
    while total > limit {
        stacks.push((out.item.clone(), limit as u8));
        total -= limit;
    }
    stacks.push((out.item.clone(), total as u8));
    stacks
}

/// `EncasedFanRenderer`: the propeller turns five times the fan's speed, at least 80 and at most
/// 1,280 rpm either way.
pub fn propeller_rpm(speed: f32) -> f32 {
    let s = speed * 5.0;
    if s > 0.0 {
        s.clamp(80.0, 1280.0)
    } else if s < 0.0 {
        s.clamp(-1280.0, -80.0)
    } else {
        0.0
    }
}

/// A turning fan's current as its clients know it: `AirCurrent` with its source's position,
/// facing (`getAirflowOriginSide`) and speed.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub pos: [i32; 3],
    pub facing: Dir,
    pub speed: f32,
    pub current: Current,
}

impl Seen {
    /// `AirCurrent.bounds`.
    pub fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        bounds(self.pos, self.facing, self.current.max)
    }

    /// The way the air goes (`pushing ? direction : direction.getOpposite()`).
    pub fn flow(&self) -> Dir {
        if self.current.pushing {
            self.facing
        } else {
            self.facing.opposite()
        }
    }

    /// The distance from the fan's centre `push` scales by (`entityDistanceOld`).
    pub fn distance(&self, at: [f64; 3]) -> f64 {
        (0..3)
            .map(|a| (at[a] - (f64::from(self.pos[a]) + 0.5)).powi(2))
            .sum::<f64>()
            .sqrt()
    }

    /// `tickAffectedEntities` for an entity at `at` moving at `motion`: its new motion.
    pub fn push(&self, at: [f64; 3], motion: [f64; 3], sneaking: bool) -> [f64; 3] {
        let (flow, max) = (self.flow(), self.current.max);
        push(flow, self.speed, max, self.distance(at), motion, sneaking)
    }

    /// `AirCurrent.tick` on the client: where its air flow particle spawns, before the
    /// particle's own random offset (`pushing ? .5 : maxDistance + .5` from the fan's centre).
    pub fn particle_origin(&self) -> [f64; 3] {
        let o = self.facing.offset();
        let offset = if self.current.pushing {
            0.5
        } else {
            f64::from(self.current.max) + 0.5
        };
        [0, 1, 2].map(|a| f64::from(self.pos[a]) + 0.5 + f64::from(o[a]) * offset)
    }

    /// `AirFlowParticle.tick` past its age check, for a particle at `at`: its motion and the
    /// processing type there, or None when it leaves the current (`remove`).
    pub fn particle_step(&self, at: [f64; 3]) -> Option<([f64; 3], Option<Kind>)> {
        let (lo, hi) = self.bounds()?;
        if (0..3).any(|a| at[a] < lo[a] - 0.25 || at[a] >= hi[a] + 0.25) {
            return None;
        }
        let o = self.facing.offset();
        let max = f64::from(self.current.max);
        // `subtract(centre).multiply(directionVec).length() - .5f`.
        let distance = (0..3)
            .map(|a| ((at[a] - (f64::from(self.pos[a]) + 0.5)) * f64::from(o[a])).powi(2))
            .sum::<f64>()
            .sqrt()
            - 0.5;
        if distance > max + 1.0 || distance < -0.25 {
            return None;
        }
        let sign = if self.current.pushing { 1.0 } else { -1.0 };
        let scale = sign / 8.0 * (max - (distance - 1.0)) * 0.5;
        let motion = o.map(|v| f64::from(v) * scale);
        Some((motion, self.current.type_at(distance as f32)))
    }
}

/// The turning fans' currents of a level, as the server tells its clients.
pub fn encode_seen(fans: &[Seen]) -> Vec<u8> {
    let mut out = Vec::with_capacity(fans.len() * 32);
    out.extend_from_slice(&(fans.len() as u32).to_le_bytes());
    for f in fans {
        for v in f.pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(f.facing.index() as u8);
        out.extend_from_slice(&f.speed.to_le_bytes());
        out.extend_from_slice(&f.current.max.to_le_bytes());
        out.push(u8::from(f.current.pushing));
        out.extend_from_slice(&(f.current.segments.len() as u16).to_le_bytes());
        for &(start, end, kind) in &f.current.segments {
            out.extend_from_slice(&start.to_le_bytes());
            out.extend_from_slice(&end.to_le_bytes());
            let code = match kind {
                None => 0,
                Some(Kind::Splashing) => 1,
                Some(Kind::Haunting) => 2,
                Some(Kind::Smoking) => 3,
                Some(Kind::Blasting) => 4,
                Some(Kind::Custom(id)) => {
                    out.push(5);
                    out.extend_from_slice(&(id.len() as u32).to_le_bytes());
                    out.extend_from_slice(id.as_bytes());
                    continue;
                }
            };
            out.push(code);
        }
    }
    out
}

/// What `encode_seen` wrote; None for a message that is not one.
pub fn decode_seen(data: &[u8], resolve: impl Fn(&str) -> Option<Kind>) -> Option<Vec<Seen>> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let end = at.checked_add(n)?;
        let s = data.get(at..end)?;
        at = end;
        Some(s)
    };
    let int = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap_or_default());
    let float = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap_or_default());
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?);
    let mut fans = Vec::new();
    for _ in 0..count {
        let pos = [int(take(4)?), int(take(4)?), int(take(4)?)];
        let facing = Dir::from_index(i32::from(take(1)?[0]))?;
        let speed = float(take(4)?);
        let max = float(take(4)?);
        let pushing = take(1)?[0] != 0;
        let n = u16::from_le_bytes(take(2)?.try_into().ok()?);
        let mut segments = Vec::new();
        for _ in 0..n {
            let (start, end) = (int(take(4)?), int(take(4)?));
            let kind = match take(1)?[0] {
                0 => None,
                1 => Some(Kind::Splashing),
                2 => Some(Kind::Haunting),
                3 => Some(Kind::Smoking),
                4 => Some(Kind::Blasting),
                5 => {
                    let len =
                        usize::try_from(u32::from_le_bytes(take(4)?.try_into().ok()?)).ok()?;
                    resolve(std::str::from_utf8(take(len)?).ok()?)
                }
                _ => return None,
            };
            segments.push((start, end, kind));
        }
        fans.push(Seen {
            pos,
            facing,
            speed,
            current: Current {
                max,
                pushing,
                segments,
            },
        });
    }
    let whole = at == data.len();
    fans.retain(|f| crate::sane::place(f.pos) && crate::sane::finite([f.speed, f.current.max]));
    whole.then_some(fans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_priority_includes_builtins_and_preserves_ties() {
        let types = [
            ("test:absent", 500, false),
            ("test:freeze", 300, true),
            ("test:second", 300, true),
        ];
        assert_eq!(
            select(Some(Kind::Haunting), types, |matched| *matched),
            Some(Kind::Haunting)
        );
        assert_eq!(
            select(Some(Kind::Smoking), types, |matched| *matched),
            Some(Kind::Custom("test:freeze"))
        );
        assert_eq!(
            select(None, [("test:last", i32::MIN, true)], |matched| *matched),
            Some(Kind::Custom("test:last"))
        );
    }

    #[test]
    fn a_creative_tank_stands_over_a_burner_as_a_plain_one_does() {
        use crate::Block;
        for b in [Block::Basin, Block::FluidTank, Block::CreativeFluidTank] {
            assert!(stands_over_burner(b));
        }
        assert!(!stands_over_burner(Block::Depot));
    }

    #[test]
    fn seen_currents_survive_the_wire() {
        let fans = vec![
            Seen {
                pos: [1, -64, 300],
                facing: Dir::West,
                speed: -128.0,
                current: Current::build(7.5, false, |i| (i == 3).then_some(Kind::Splashing)),
            },
            Seen {
                pos: [0, 100, 0],
                facing: Dir::Up,
                speed: 16.0,
                current: Current::build(4.0, true, |_| Some(Kind::Custom("test:freeze"))),
            },
        ];
        let bytes = encode_seen(&fans);
        let resolve = |id: &str| (id == "test:freeze").then_some(Kind::Custom("test:freeze"));
        assert_eq!(decode_seen(&bytes, resolve), Some(fans));
        assert_eq!(
            decode_seen(&bytes, |_| None).unwrap()[1]
                .current
                .type_at(1.0),
            None
        );
        assert_eq!(decode_seen(&bytes[..bytes.len() - 1], resolve), None);
        assert_eq!(decode_seen(&[1, 0, 0, 0], resolve), None);

        // Overflowing custom type length at a nonzero offset returns None cleanly.
        let mut overflow = Vec::new();
        overflow.extend_from_slice(&1u32.to_le_bytes());
        overflow.extend_from_slice(&[0u8; 12]);
        overflow.push(0);
        overflow.extend_from_slice(&16.0f32.to_le_bytes());
        overflow.extend_from_slice(&4.0f32.to_le_bytes());
        overflow.push(1);
        overflow.extend_from_slice(&1u16.to_le_bytes());
        overflow.extend_from_slice(&[0u8; 8]);
        overflow.push(5);
        overflow.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode_seen(&overflow, resolve), None);
    }

    #[test]
    fn air_flow_particles_ride_the_current_and_leave_it() {
        let fan = Seen {
            pos: [0, 0, 0],
            facing: Dir::East,
            speed: 64.0,
            current: Current::build(6.0, true, |i| (i >= 3).then_some(Kind::Smoking)),
        };
        assert_eq!(fan.particle_origin(), [1.0, 0.5, 0.5]);
        // A block from the fan's face (distance 1): `(6 - (1 - 1)) * .5 / 8` east, in plain air.
        let (motion, kind) = fan.particle_step([2.0, 0.5, 0.5]).unwrap();
        assert!((motion[0] - 6.0 * 0.5 / 8.0).abs() < 1e-9 && motion[1] == 0.0);
        assert_eq!(kind, None);
        assert_eq!(
            fan.particle_step([4.5, 0.5, 0.5]).unwrap().1,
            Some(Kind::Smoking)
        );
        // Past the current's box, or behind the fan's face.
        assert!(fan.particle_step([8.0, 0.5, 0.5]).is_none());
        assert!(fan.particle_step([0.2, 0.5, 0.5]).is_none());
        let pulling = Seen {
            current: Current::build(6.0, false, |_| None),
            ..fan
        };
        assert!(pulling.particle_step([2.0, 0.5, 0.5]).unwrap().0[0] < 0.0);
        assert_eq!(pulling.particle_origin(), [7.0, 0.5, 0.5]);
    }

    fn book(recipes: &[(&str, &str, &str, u8, f32)]) -> Book {
        Book::new(
            recipes
                .iter()
                .map(|&(id, input, out, count, chance)| Recipe {
                    id: id.into(),
                    ingredients: vec![vec![input.into()]],
                    results: vec![crate::processing::Output {
                        item: out.into(),
                        count,
                        chance,
                    }],
                    time: 0,
                })
                .collect(),
        )
    }

    #[test]
    fn types_take_their_recipes() {
        let splashing = book(&[(
            "create:splashing/sand",
            "minecraft:sand",
            "minecraft:clay_ball",
            1,
            0.25,
        )]);
        let haunting = Book::default();
        let smoking = book(&[(
            "minecraft:cooked_beef_from_smoking",
            "minecraft:beef",
            "minecraft:cooked_beef",
            1,
            1.0,
        )]);
        let smelting = book(&[
            (
                "minecraft:glass",
                "minecraft:sand",
                "minecraft:glass",
                1,
                1.0,
            ),
            (
                "minecraft:cooked_beef",
                "minecraft:beef",
                "minecraft:cooked_beef",
                1,
                1.0,
            ),
            (
                "x:iron_manual_only",
                "minecraft:raw_iron",
                "minecraft:iron_ingot",
                1,
                1.0,
            ),
        ]);
        let blasting = book(&[(
            "minecraft:iron_from_blasting",
            "minecraft:raw_iron",
            "minecraft:iron_ingot",
            1,
            1.0,
        )]);
        let b = Books {
            splashing: &splashing,
            haunting: &haunting,
            smoking: &smoking,
            smelting: &smelting,
            blasting: &blasting,
        };
        let max = |_: &str| 64;
        let mut rng = Rng::new(7);
        // Sand: smelted to glass, 40 of it in one stack; beef smokes to the same thing: burnt.
        assert_eq!(
            process(Kind::Blasting, "minecraft:sand", 40, b, max, &mut rng),
            Some(vec![("minecraft:glass".into(), 40)])
        );
        assert_eq!(
            process(Kind::Blasting, "minecraft:beef", 1, b, max, &mut rng),
            Some(vec![])
        );
        assert_eq!(
            process(Kind::Smoking, "minecraft:beef", 2, b, max, &mut rng),
            Some(vec![("minecraft:cooked_beef".into(), 2)])
        );
        // The same item with data of its own is the same.
        let named = book(&[(
            "x:named_beef",
            "minecraft:beef",
            "minecraft:cooked_beef#named",
            1,
            1.0,
        )]);
        let named = Books {
            smoking: &named,
            ..b
        };
        assert_eq!(
            process(Kind::Blasting, "minecraft:beef", 1, named, max, &mut rng),
            Some(vec![])
        );
        assert_eq!(
            process(Kind::Smoking, "minecraft:sand", 1, b, max, &mut rng),
            None
        );
        // The first smelting recipe for raw iron is manual only: blasting's is used.
        assert!(can_process(Kind::Blasting, "minecraft:raw_iron", false, b));
        assert!(can_process(Kind::Blasting, "minecraft:dirt", false, b));
        assert!(!can_process(
            Kind::Blasting,
            "minecraft:netherite_ingot",
            true,
            b
        ));
        // A quarter of 64 sand washes to clay, merged in one stack.
        let washed = process(Kind::Splashing, "minecraft:sand", 64, b, max, &mut rng).unwrap();
        assert_eq!(washed.len(), 1);
        assert!((5..30).contains(&washed[0].1), "{washed:?}");
    }

    #[test]
    fn items_in_the_air() {
        // A fan facing east at 0,0,0 reaching 4: the box from x 1 to 5.
        assert_eq!(
            bounds([0, 0, 0], Dir::East, 4.0),
            Some(([1.0, 0.0, 0.0], [5.0, 1.0, 1.0]))
        );
        assert_eq!(
            bounds([0, 0, 0], Dir::West, 2.0),
            Some(([-2.0, 0.0, 0.0], [0.0, 1.0, 1.0]))
        );
        assert_eq!(aligned_distance([3.5, 0.2, 0.5], [0, 0, 0], Dir::East), 2.5);
        // Pushed east: an eighth of the way to speed/512 over distance/max.
        let v = push(Dir::East, 64.0, 4.0, 2.0, [0.0, 0.0, 0.0], false);
        assert!((v[0] - 0.25 / 8.0).abs() < 1e-6 && v[1] == 0.0, "{v:?}");
        // Sneaking: an eighth of that (`sneakModifier` 4096 in place of 512).
        let v = push(Dir::East, 64.0, 4.0, 2.0, [0.0, 0.0, 0.0], true);
        assert!((v[0] - 0.25 / 64.0).abs() < 1e-6, "{v:?}");
        // An entity's timer: 151 ticks for one stack, then never again by that type.
        let mut p = Progress::default();
        let ticks = (1..)
            .find(|_| advance_entity(&mut p, Kind::Splashing, 1, 150))
            .unwrap();
        assert_eq!(ticks, 151);
        assert!(entity_can(&p, Kind::Splashing, false));
        advance_entity(&mut p, Kind::Splashing, 1, 150);
        assert!(!entity_can(&p, Kind::Splashing, true));
    }

    #[test]
    fn an_entity_timer_below_minus_one_runs_on_while_the_type_can_process() {
        let mut p = Progress {
            by: Some(Kind::Blasting),
            time: -3,
        };
        assert!(!entity_can(&p, Kind::Blasting, false));
        let mut times = Vec::new();
        for _ in 0..4 {
            assert!(entity_can(&p, Kind::Blasting, true));
            assert!(!advance_entity(&mut p, Kind::Blasting, 17, 150));
            times.push(p.time);
        }
        assert_eq!(times, [-4, -5, -6, -7]);
        p.time = i32::MIN;
        advance_entity(&mut p, Kind::Blasting, 17, 150);
        assert_eq!(p.time, i32::MAX);
    }

    #[test]
    fn reach_grows_with_speed() {
        assert_eq!(
            max_distance(0.0001, &Server::default()),
            3.0 + 0.0001 / 256.0 * 17.0
        );
        assert_eq!(max_distance(128.0, &Server::default()), 11.5);
        assert_eq!(max_distance(-512.0, &Server::default()), 20.0);
        assert!(pushing(16.0, Dir::North) != pushing(-16.0, Dir::North));
    }

    #[test]
    fn water_two_blocks_out_washes_from_there_on() {
        // Pushing, reach 6: water at offset 2; segments: before it untyped, from it on washing.
        let c = Current::build(6.0, true, |i| (i == 2).then_some(Kind::Splashing));
        assert_eq!(c.type_at(0.5), None);
        assert_eq!(c.type_at(1.0), None, "the first segment ends at 1");
        assert_eq!(c.type_at(1.01), Some(Kind::Splashing));
        assert_eq!(c.type_at(5.5), Some(Kind::Splashing));
        assert_eq!(c.type_at(7.0), None);
        let water_and_lava = Catalyst {
            water: true,
            lava: true,
            ..Default::default()
        };
        assert_eq!(kind_at(&water_and_lava), Some(Kind::Splashing));
        let unlit = Catalyst {
            smoking: true,
            campfire_lit: Some(false),
            ..Default::default()
        };
        assert_eq!(kind_at(&unlit), None);
        let burner = |heat| Catalyst {
            smoking: true,
            blasting: true,
            heat: Some(heat),
            ..Default::default()
        };
        assert_eq!(kind_at(&burner(Heat::Smouldering)), Some(Kind::Smoking));
        assert_eq!(kind_at(&burner(Heat::Kindled)), Some(Kind::Blasting));
    }

    #[test]
    fn a_block_ends_the_current() {
        assert_eq!(
            flow_limit(10.0, |i| if i == 4 { Way::Full } else { Way::Open }),
            3.0
        );
        assert_eq!(
            flow_limit(10.0, |i| if i == 2 { Way::Depth(0.5) } else { Way::Open }),
            1.0 + 0.5 + 1.0 / 32.0
        );
        assert_eq!(flow_limit(5.0, |_| Way::Open), 5.0);
    }

    #[test]
    fn a_stack_is_done_after_its_time() {
        let mut p = Progress::default();
        assert!(!advance(&mut p, Kind::Splashing, 1, true, 150));
        assert_eq!(p.time, 151);
        let mut ticks = 0;
        while !advance(&mut p, Kind::Splashing, 1, true, 150) {
            ticks += 1;
        }
        assert_eq!(ticks, 151);
        // 17 items take twice as long; an item no recipe takes never finishes.
        let mut q = Progress::default();
        advance(&mut q, Kind::Smoking, 17, true, 150);
        assert_eq!(q.time, 301);
        let mut r = Progress::default();
        advance(&mut r, Kind::Smoking, 1, false, 150);
        assert!((0..1000).all(|_| !advance(&mut r, Kind::Smoking, 1, false, 150)));
        assert_eq!(propeller_rpm(4.0), 80.0);
        assert_eq!(propeller_rpm(-512.0), -1280.0);
    }

    #[test]
    fn another_mods_source_pushes_or_pulls_whichever_way_it_faces() {
        for facing in Dir::ALL {
            let push = signed_speed(64.0, facing, true);
            assert_eq!(push.abs(), 64.0);
            assert!(pushing(push, facing), "{facing:?}");
            assert_eq!(flow_direction(push, facing), facing);
            let pull = signed_speed(-64.0, facing, false);
            assert_eq!(pull.abs(), 64.0);
            assert!(!pushing(pull, facing), "{facing:?}");
            assert_eq!(flow_direction(pull, facing), facing.opposite());
            for nothing in [0.0, -0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert_eq!(signed_speed(nothing, facing, true), 0.0);
            }
        }
        assert_eq!(reach(Some(12.0), 64.0, &Server::default()), 12.0);
        assert_eq!(reach(Some(-5.0), 64.0, &Server::default()), 0.0);
        assert_eq!(
            reach(Some(999.0), 64.0, &Server::default()),
            MAX_CUSTOM_DISTANCE
        );
        assert_eq!(reach(Some(f32::NAN), 64.0, &Server::default()), 0.0);
        assert_eq!(reach(Some(f32::INFINITY), 64.0, &Server::default()), 0.0);
        assert_eq!(
            reach(None, 64.0, &Server::default()),
            max_distance(64.0, &Server::default())
        );
        assert_eq!(reach(None, -256.0, &Server::default()), 20.0);
    }
}
