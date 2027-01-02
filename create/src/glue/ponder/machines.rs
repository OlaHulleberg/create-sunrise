//! The blocks of a scene: Create's structure from the player's jar, and what its block entities and sparks do
//! as it plays.

use crate::glue::sources::indicators;
use crate::glue::{block_shape, config, schematics::body, states};
use crate::platform::{
    BlockShapeKind, ClientHost, Identifier, PackType, ParticleKey, ParticleOptions, Registrar,
    SceneParticle,
};
use create_engine::gauge::{Needle, SpeedLevel, speed_dial};
use create_engine::kinetics::{Axis, Dir};
use create_engine::ponder::program::{Datum, Program};
use create_engine::ponder::select::Bounds;
use create_engine::ponder::stage::{Blocks, Cell, Entity, World};
use create_engine::ponder::{Chase, Lerp, Pos};
use create_engine::processing::Rng;
use create_engine::schematic::{AIR, Nbt, STRUCTURE_VOID};
use create_engine::{Block, parts};
use std::collections::{BTreeMap, HashMap};
use std::io::Read as _;
use std::sync::OnceLock;

const DUST_A_TICK: usize = 10;
const RING_SPARKS: usize = 20;
/// `rotationDirectionIndicator`'s colours, for a speed above and below 0.
const DIRECTIONS: [u32; 2] = [0xEB_5E0B, 0x16_87A7];
/// Sparks of a scene that was wound on don't show.
const FRESH: u64 = 2;

static PARTICLES: OnceLock<[ParticleKey; 2]> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let keys = ["minecraft:dust", "minecraft:block"].map(|id| r.particle_key(id));
    let _ = PARTICLES.set(keys);
}

/// What a block entity shows that it eases to by itself.
#[derive(Clone, Copy, Default)]
pub(super) struct Eased {
    pub needle: Needle,
    /// A crank's handle, and how far it goes a tick.
    pub handle: f32,
    pub handle_speed: f32,
    pub lever: Lerp<f32>,
}

enum Spark {
    Dust(u32),
    Ring([f64; 3], usize),
    Debris(String),
}

/// What the structure's block entities turn from, and how those that ease stand.
#[derive(Default)]
pub(super) struct Machines {
    sources: HashMap<Pos, Dir>,
    pub eased: HashMap<Pos, Eased>,
    sparks: Vec<(u64, Pos, Spark)>,
    /// Ticks since the scene began.
    pub now: u64,
    random: Option<Rng>,
    /// The middle of a block of the floor.
    floor: [f64; 3],
}

fn split(state: &str) -> &str {
    state.split('[').next().unwrap_or(state)
}

fn block_of(state: &str) -> Option<Block> {
    Block::from_name(split(state).strip_prefix("create:")?)
}

impl Blocks for Machines {
    /// `BlockEntityType`, by the block entity that stays as a casing is put on.
    fn entity(&self, state: &str) -> Option<String> {
        let name = split(state);
        let create = name.strip_prefix("create:")?;
        let kind = match create {
            "shaft" | "cogwheel" | "large_cogwheel" => "bracketed_kinetic",
            "andesite_encased_shaft" | "brass_encased_shaft" => "encased_shaft",
            "andesite_encased_cogwheel" | "brass_encased_cogwheel" => "encased_cogwheel",
            "andesite_encased_large_cogwheel" | "brass_encased_large_cogwheel" => {
                "encased_large_cogwheel"
            }
            _ if create.ends_with("_valve_handle") => "valve_handle",
            _ => create,
        };
        Some(kind.to_owned())
    }

    fn clear(&mut self) {
        self.eased.clear();
        self.sparks.clear();
        self.now = 0;
    }

    fn start(&mut self) {
        self.now += 1;
    }

    fn tick(&mut self, at: Pos, cell: &Cell) {
        let Some(e) = &cell.entity else { return };
        let Some(block) = block_of(&cell.state) else {
            return;
        };
        let random = self.random.get_or_insert_with(|| Rng::new(1));
        match block {
            Block::Speedometer | Block::Stressometer => {
                let needle = &mut self.eased.entry(at).or_default().needle;
                needle.target = match (number(e, "Value"), block) {
                    (Some(value), _) => value,
                    (None, Block::Speedometer) => speed_dial(e.speed, &config::told()),
                    _ => 0.0,
                };
                needle.tick(random);
            }
            Block::HandCrank => {
                let it = self.eased.entry(at).or_default();
                it.handle_speed += (e.speed * 0.3 - it.handle_speed) / 4.0;
                it.handle += it.handle_speed;
            }
            Block::AnalogLever => {
                let it = self.eased.entry(at).or_default();
                let mut chase = Chase::new(it.lever.now, number(e, "State").unwrap_or(0.0), 0.2);
                chase.tick();
                it.lever = chase.value;
            }
            _ => {}
        }
    }

    fn dust(&mut self, at: Pos, rgb: u32) {
        self.sparks.push((self.now, at, Spark::Dust(rgb)));
    }

    fn ring(&mut self, at: Pos, direction: bool, cell: &Cell) {
        let Some(e) = &cell.entity else {
            return;
        };
        let Some(block) = block_of(&cell.state) else {
            return;
        };
        let Some(axis) = axis_of(&cell.state, block) else {
            return;
        };
        let level = SpeedLevel::of(e.speed, &config::told());
        let color = match direction {
            true => DIRECTIONS[usize::from(e.speed <= 0.0)],
            false => level.color(),
        };
        let speed = level.particle_speed() * e.speed.signum() as i32;
        let (from, to) = indicators::radii(block);
        let data = indicators::encode_in_scene(color, speed, axis, from, to);
        let ring = Spark::Ring(data, RING_SPARKS);
        self.sparks.push((self.now, at, ring));
    }

    fn debris(&mut self, at: Pos, state: &str) {
        let debris = Spark::Debris(state.to_owned());
        self.sparks.push((self.now, at, debris));
    }
}

fn axis_of(state: &str, block: Block) -> Option<Axis> {
    let (_, props) = states::split(state);
    let info = parts::StateInfo::read(props.into_iter());
    Some(parts::parts(block, &info, &Default::default())?.axis)
}

impl Machines {
    /// The side `at` is turned from, while the structure's block entity is there.
    pub fn source(&self, at: Pos, e: &Entity) -> Option<Dir> {
        self.sources.get(&at).copied().filter(|_| e.kept)
    }

    /// What flew up since the last frame.
    pub fn sparks(&mut self, host: &dyn ClientHost) -> Vec<SceneParticle> {
        let Some([dust, block]) = PARTICLES.get().copied() else {
            return Vec::new();
        };
        let now = self.now;
        let mut out = Vec::new();
        let random = self.random.get_or_insert_with(|| Rng::new(1));
        for (_, at, spark) in self.sparks.drain(..).filter(|(t, ..)| t + FRESH > now) {
            let corner = at.map(f64::from);
            match spark {
                Spark::Dust(rgb) => {
                    let options = ParticleOptions::dust(dust, channels(rgb), 1.0);
                    out.extend((0..DUST_A_TICK).map(|_| {
                        let to = corner.map(|v| v + f64::from(random.next_float()));
                        SceneParticle::new(options.clone(), to, [0.0; 3])
                    }));
                }
                Spark::Ring(data, sparks) => {
                    let Some(ty) = indicators::TYPE.get() else {
                        continue;
                    };
                    let center = corner.map(|v| v + 0.5);
                    let spark = SceneParticle::new(ty.options(()), center, data);
                    out.extend(std::iter::repeat_n(spark, sparks));
                }
                Spark::Debris(state) => debris(host, block, corner, &state, &mut out),
            }
        }
        // A scene that is given no particles in a frame forgets those it had. This one is gone in a tick, and inside
        // of the floor.
        if out.is_empty() {
            let speck = ParticleOptions::dust(dust, [1.0; 3], 0.01);
            out.push(SceneParticle::new(speck, self.floor, [0.0; 3]));
        }
        out
    }
}

fn channels(rgb: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| (rgb >> s & 0xFF) as f32 / 255.0)
}

/// `PonderLevel.addBlockDestroyEffects`.
fn debris(
    host: &dyn ClientHost,
    key: ParticleKey,
    corner: [f64; 3],
    state: &str,
    out: &mut Vec<SceneParticle>,
) {
    let Some(state) = host.block_state_id(state) else {
        return;
    };
    let Some(shape) = bounds(host, state) else {
        return;
    };
    let assets = host.render_assets();
    let keys = assets.block_state_models(state).ok();
    let sprite = keys.iter().flat_map(|keys| keys.iter()).find_map(|k| {
        let model = assets.baked_model(k).ok()?;
        Some(model.particle?.to_owned())
    });
    let Some(sprite) = sprite else { return };
    let sprite = sprite.strip_prefix("minecraft:").unwrap_or(&sprite);
    let options = ParticleOptions::block(key, sprite.to_owned(), 0xFF_FFFF);
    let size: [f64; 3] = std::array::from_fn(|i| (shape[i + 3] - shape[i]).min(1.0));
    let count = size.map(|d| ((d / 0.25).ceil() as i32).max(2));
    for x in 0..count[0] {
        for y in 0..count[1] {
            for z in 0..count[2] {
                let of = [x, y, z];
                let part: [f64; 3] =
                    std::array::from_fn(|i| (f64::from(of[i]) + 0.5) / f64::from(count[i]));
                let at = std::array::from_fn(|i| corner[i] + part[i] * size[i] + shape[i]);
                let away = part.map(|v| v - 0.5);
                out.push(SceneParticle::new(options.clone(), at, away));
            }
        }
    }
}

/// The boxes of a block's shape.
pub(super) fn shape(host: &dyn ClientHost, state: crate::platform::BlockState) -> Vec<[f64; 6]> {
    let level = host.level(host.dimension());
    let boxes = level.and_then(|l| block_shape(l, host, state, [0, 0, 0], BlockShapeKind::Outline));
    boxes.unwrap_or_default()
}

/// The box around a block's shape.
pub(super) fn bounds(
    host: &dyn ClientHost,
    state: crate::platform::BlockState,
) -> Option<[f64; 6]> {
    shape(host, state).into_iter().reduce(|a, b| {
        std::array::from_fn(|i| {
            if i < 3 {
                a[i].min(b[i])
            } else {
                a[i].max(b[i])
            }
        })
    })
}

fn field<'a>(of: &'a Nbt, name: &str) -> Option<&'a Nbt> {
    match of {
        Nbt::Compound(c) => c.get(name),
        _ => None,
    }
}

/// `NBTHelper.readBlockPos`.
fn pos(tag: &Nbt) -> Option<Pos> {
    if let Nbt::IntArray(v) = tag {
        return v.as_slice().try_into().ok();
    }
    let side = |name| match field(tag, name) {
        Some(Nbt::Int(v)) => *v,
        _ => 0,
    };
    Some(["X", "Y", "Z"].map(side))
}

/// `Direction.getNearest`.
fn nearest(way: Pos) -> Dir {
    let along = |d: Dir| (0..3).map(|i| d.offset()[i] * way[i]).sum::<i32>();
    let first = |best, d| if along(d) > along(best) { d } else { best };
    Dir::ALL.into_iter().reduce(first).unwrap_or(Dir::Down)
}

fn read_entity(kind: String, saved: Option<&Nbt>) -> Entity {
    let get = |name| saved.and_then(|s| field(s, name));
    let mut data = BTreeMap::new();
    if let Some(Nbt::Int(v)) = get("State") {
        data.insert("State".to_owned(), Datum::Number(*v as f32));
    }
    if let Some(Nbt::String(v)) = get("Material").and_then(|m| field(m, "Name")) {
        data.insert("Material".to_owned(), Datum::Word(v.clone()));
    }
    Entity {
        kind,
        kept: true,
        speed: match get("Speed") {
            Some(Nbt::Float(bits)) => f32::from_bits(*bits),
            _ => 0.0,
        },
        data,
        ..Entity::default()
    }
}

pub(super) fn number(e: &Entity, key: &str) -> Option<f32> {
    match e.data.get(key) {
        Some(Datum::Number(v)) => Some(*v),
        _ => None,
    }
}

pub(super) fn word<'a>(e: &'a Entity, key: &str) -> Option<&'a str> {
    match e.data.get(key) {
        Some(Datum::Word(v)) => Some(v),
        _ => None,
    }
}

/// The structure a scene plays in; none where no pack has it.
pub(super) fn load(host: &dyn ClientHost, program: &Program) -> Option<(World, Bounds, Machines)> {
    let id = Identifier::parse(&format!("create:ponder/{}.nbt", program.structure)).ok()?;
    let mut bytes = Vec::new();
    let mut file = host.open_resource(PackType::ClientResources, &id).ok()??;
    file.read_to_end(&mut bytes).ok()?;
    let structure = body::read_resource(&bytes)?;
    let [x, z, _] = program.plate.map(|v| f64::from(v) + 1.5);
    let mut machines = Machines {
        floor: [x, 0.5, z],
        ..Machines::default()
    };
    let mut world = World::new();
    for b in &structure.blocks {
        let state = structure.palette.get(b.state)?;
        if [AIR, STRUCTURE_VOID].contains(&state.name()) {
            continue;
        }
        let state = state.text();
        let entity = machines.entity(&state).map(|kind| {
            let saved = b.nbt.as_ref();
            // Where it was when it was saved, as Create reads it, not where it is in the scene.
            if let Some(from) = saved.and_then(|s| pos(field(s, "Source")?)) {
                let way = std::array::from_fn(|i| from[i] - b.pos[i]);
                machines.sources.insert(b.pos, nearest(way));
            }
            read_entity(kind, saved)
        });
        world.insert(b.pos, Cell { state, entity });
    }
    let all = structure.blocks.iter().map(|b| b.pos);
    Some((world, Bounds::of(all), machines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(state: &str, speed: f32) -> Cell {
        let entity = Entity {
            kept: true,
            speed,
            ..Entity::default()
        };
        Cell {
            state: state.to_owned(),
            entity: Some(entity),
        }
    }

    #[test]
    fn a_crank_turns_and_a_needle_rises() {
        let mut m = Machines::default();
        let crank = cell("create:hand_crank[facing=up]", 32.0);
        let gauge = cell("create:speedometer[axis_along_first=true,facing=up]", 32.0);
        for _ in 0..40 {
            m.tick([0; 3], &crank);
            m.tick([1; 3], &gauge);
        }
        assert!((m.eased[&[0; 3]].handle_speed - 9.6).abs() < 0.01);
        assert!(m.eased[&[1; 3]].needle.state > 0.0);
    }

    #[test]
    fn a_turning_block_has_a_ring_of_sparks() {
        let mut m = Machines::default();
        m.ring(
            [0; 3],
            false,
            &cell("create:water_wheel[facing=west]", -8.0),
        );
        m.ring([0; 3], true, &cell("create:shaft[axis=x]", 16.0));
        m.ring([0; 3], true, &cell("minecraft:stone", 16.0));
        assert_eq!(m.sparks.len(), 2);
    }
}
