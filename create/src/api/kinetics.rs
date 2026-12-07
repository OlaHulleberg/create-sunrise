//! Reading Create's rotation: a kinetic block's speed and its network's stress
//! (`KineticBlockEntity.getSpeed`, `getTheoreticalSpeed`, `isOverStressed`, and the network's
//! stress and capacity as a stressometer reads them).
//!
//! The server reads ([`speed`] and the rest) answer from Create's network on the server's thread.
//! The [`client`] reads answer from what the block entity last sent the client.
//! Either answers `None` for a position that holds no kinetic block of Create's.
//!
//! Another mod's block joins Create's networks as a [`KineticPart`]: [`register_part`] says what
//! each of its states is, and [`refresh`] asks again when something other than its state
//! changes it. The server reads answer for such a block too.

use crate::glue::world::{level_index_for_key, level_of, try_with_world};
use crate::platform::{
    BlockEntityPartError, BlockEntityTypeKey, BlockState, Compound, Direction, LevelRef, Registrar,
    ServerHost,
};
use create_engine::kinetics::{Dir, Kinetics};

/// A kinetic network's load, as of Create's last solve.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stress {
    /// The stress its members apply in all, in stress units (`KineticNetwork.calculateStress`):
    /// each member's impact per RPM times its speed.
    pub applied: f32,
    /// The stress its sources can take (`KineticNetwork.calculateCapacity`).
    pub capacity: f32,
    /// Whether the applied stress is over the capacity, which stops the network
    /// (`KineticBlockEntity.isOverStressed`).
    pub overstressed: bool,
}

/// `KineticBlockEntity.getSpeed`: the speed in RPM, signed along the block's axis, that the
/// block at `pos` turns at: 0 while its network is overstressed or the game's ticking is frozen
/// (`/tick freeze`).
///
/// Server thread only. `None` for a position without a kinetic block of Create's, or a level
/// Create hasn't opened, or when called while Create is changing the world (from inside one of
/// Create's own callbacks).
pub fn speed(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
    let speed = read(level, |k| k.speed(pos))?;
    Some(unless_frozen(host, speed))
}

/// `KineticBlockEntity.getTheoreticalSpeed`: the speed the network drives the block at `pos`
/// at, overstressed or frozen or not. Server thread only; `None` as for [`speed`].
pub fn theoretical_speed(level: LevelRef, pos: [i32; 3]) -> Option<f32> {
    read(level, |k| k.theoretical(pos).map(|(speed, _)| speed))
}

/// The speed the shaft end on face `face` of the block at `pos` turns at: [`speed`] with the
/// block's own ratio for that face, as a gearbox reverses and a gearshift or clutch changes it
/// (`RotationPropagator.getAxisModifier`). A block beside a shaft end reads it here.
///
/// Server thread only. `None` as for [`speed`], and for a face with no shaft end
/// (`IRotate.hasShaftTowards`): a shaft's sides, or a gearbox's faces along its axis.
pub fn face_speed(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    face: Direction,
) -> Option<f32> {
    let speed = read(level, |k| k.face_speed(pos, dir(face)))?;
    Some(unless_frozen(host, speed))
}

/// The load of the network the block at `pos` is in. Server thread only; `None` as for
/// [`speed`].
pub fn stress(level: LevelRef, pos: [i32; 3]) -> Option<Stress> {
    read(level, |k| stress_of(k, pos))
}

/// The axis a part turns on (`IRotate.getRotationAxis`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// The cogwheel a part has, which meshes with cogs beside it (`ICogWheel.isSmallCog`,
/// `isLargeCog`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cog {
    None,
    Small,
    Large,
}

/// How a part turns its shaft ends relative to the one its rotation comes from
/// (`RotationPropagator.getAxisModifier`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Rotation {
    /// Every end turns as the part does.
    Straight,
    /// A gearbox's: the ends away from the source turn back (`GearboxBlockEntity`).
    Gearbox,
    /// The source end turns as the part does, every other end at this many times its speed
    /// (`SplitShaftBlockEntity.getRotationSpeedModifier`: a clutch's 0, a gearshift's -1).
    Split(f32),
}

/// One state of another mod's block as Create's network sees it: where it connects, what it
/// drives and what it loads (`IRotate`, `ICogWheel`, `GeneratingKineticBlockEntity`,
/// `BlockStressValues`). Built from [`KineticPart::shaft`] or [`KineticPart::half`] and the
/// `with_` methods.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct KineticPart {
    pub axis: Axis,
    /// The faces with a shaft end, by [`Direction`] (`IRotate.hasShaftTowards`).
    pub shafts: [bool; 6],
    pub cog: Cog,
    pub rotation: Rotation,
    /// The speed it drives its network at, in RPM, signed along its axis
    /// (`GeneratingKineticBlockEntity.getGeneratedSpeed`): 0 for a part that drives nothing.
    pub generated: f32,
    /// The stress it can take per RPM it drives, in stress units (`BlockStressValues.getCapacity`).
    pub capacity: f32,
    /// The stress it applies per RPM it turns at, in stress units (`BlockStressValues.getImpact`).
    pub impact: f32,
}

impl KineticPart {
    /// A part with a shaft end at both ends of `axis`, as a shaft has.
    pub fn shaft(axis: Axis) -> Self {
        let mut shafts = [false; 6];
        for d in Dir::ALL {
            shafts[d as usize] = engine_axis(axis) == d.axis();
        }
        Self {
            axis,
            shafts,
            cog: Cog::None,
            rotation: Rotation::Straight,
            generated: 0.0,
            capacity: 0.0,
            impact: 0.0,
        }
    }

    /// A part with one shaft end, on `face`, as a motor's output.
    pub fn half(face: Direction) -> Self {
        let mut shafts = [false; 6];
        shafts[dir(face) as usize] = true;
        Self {
            shafts,
            ..Self::shaft(api_axis(dir(face).axis()))
        }
    }

    /// Shaft ends on the four faces around `axis`, reversing away from their source, as a
    /// gearbox's.
    pub fn gearbox(axis: Axis) -> Self {
        let mut shafts = [false; 6];
        for d in Dir::ALL {
            shafts[d as usize] = engine_axis(axis) != d.axis();
        }
        Self {
            shafts,
            rotation: Rotation::Gearbox,
            ..Self::shaft(axis)
        }
    }

    /// With `cog`.
    pub fn with_cog(self, cog: Cog) -> Self {
        Self { cog, ..self }
    }

    /// With `rotation`.
    pub fn with_rotation(self, rotation: Rotation) -> Self {
        Self { rotation, ..self }
    }

    /// Driving its network at `rpm` (signed along its axis), with `capacity` stress units per RPM.
    pub fn generating(self, rpm: f32, capacity: f32) -> Self {
        Self {
            generated: rpm,
            capacity,
            ..self
        }
    }

    /// Applying `impact` stress units per RPM.
    pub fn with_impact(self, impact: f32) -> Self {
        Self { impact, ..self }
    }

    /// Whether it has a shaft end on `face`.
    pub fn has_shaft(&self, face: Direction) -> bool {
        self.shafts[dir(face) as usize]
    }
}

/// What a block's part is asked from: one of its states and its block entity's data.
#[non_exhaustive]
pub struct PartQuery<'a> {
    pub state: BlockState,
    /// The state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's data: empty when it has none yet (as the block is placed). Create
    /// writes its own keys into it too (`Speeds`, `Theory`, `Over`, `KineticState`,
    /// `create:source_face`).
    pub data: &'a Compound,
}

impl<'a> PartQuery<'a> {
    pub(crate) fn new(
        state: BlockState,
        properties: &'a [(&'a str, &'a str)],
        data: &'a Compound,
    ) -> Self {
        Self {
            state,
            properties,
            data,
        }
    }

    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// What a block's state is as a part: `None` for a state that isn't kinetic.
pub type PartFn = fn(&PartQuery<'_>) -> Option<KineticPart>;

/// Makes `block` (`mymod:motor`), whose block entity type is `kind`, a kinetic block of Create's
/// networks: `part` says what each of its states is, asked as a state is placed or changed and
/// as its block entity loads (`IRotate`). Call it from the mod's registration, after declaring
/// the block entity type; Create's part on that type is what hears it load. Blocks that share
/// a block entity type each get a call. A second call for `block` replaces the first.
///
/// Create keeps the part's kinetic state in the block entity's data and reads it back on load,
/// as for its own blocks. It writes its keys again at each save and [`refresh`], so a block
/// entity that rewrites its data without them loses nothing; one loaded without them, or with
/// ones it can't read, joins its network afresh on Create's next tick.
pub fn register_part(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    part: PartFn,
) -> Result<(), BlockEntityPartError> {
    crate::glue::addon_parts::register(r, block, kind, part)
}

/// Asks the registered block at `pos` for its part again, after something other than its
/// state changed it (a motor's setting in its block entity): a new generated speed updates the
/// network as it turns (`GeneratingKineticBlockEntity.updateGeneratedRotation`), any other
/// change detaches the part until Create's next tick attaches it again (`detachKinetics`,
/// `attachKinetics`). A state change needs no call. Create's keys in the block entity's data
/// are written again at the level's next publication.
///
/// Server thread only. False when the block at `pos` isn't registered, its level isn't open,
/// or when called while Create is changing the world (from inside one of Create's callbacks).
pub fn refresh(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    crate::glue::addon_parts::refresh(host, level, pos)
}

/// Reads from the block entity's data on a client, as Create's own renderers and goggles do.
pub mod client {
    use crate::glue::kinetics::{client_speeds, theory_of};
    use crate::platform::{ClientHost, Compound, LevelRef};
    use create_engine::Block;
    use create_engine::parts::{Settings, StateInfo, parts};

    /// `KineticBlockEntity.getSpeed` on a client: the speed in RPM the block at `pos` was last
    /// sent, 0 while the game's tick rate is frozen. `None` for a position without a kinetic
    /// block of Create's, or one whose block entity has sent nothing yet.
    pub fn speed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
        synced(host, level, pos).map(|data| client_speeds(host, &data)[0])
    }

    /// `KineticBlockEntity.getTheoreticalSpeed` on a client, as the goggles show it. `None` as
    /// for [`speed`].
    pub fn theoretical_speed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
        synced(host, level, pos).map(|data| theory_of(&data).0)
    }

    /// `KineticBlockEntity.isOverStressed` on a client, as the goggles show it. `None` as for
    /// [`speed`].
    pub fn overstressed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        synced(host, level, pos).map(|data| theory_of(&data).1)
    }

    /// What the block entity at `pos` last sent, if the block there is one of Create's kinetic
    /// blocks.
    fn synced(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<Compound> {
        let state = level.block_state(host, pos)?;
        let (block, info) = crate::glue::client_state(host, state)?;
        kinetic_data(block, &info, || host.block_entity(level, pos)?.data(host))
    }

    /// `data()` for a state of `block` that has a kinetic part, `None` for any other.
    pub(super) fn kinetic_data(
        block: Block,
        info: &StateInfo,
        data: impl FnOnce() -> Option<Compound>,
    ) -> Option<Compound> {
        parts(block, info, &Settings::default())?;
        data()
    }
}

fn read<R>(level: LevelRef, f: impl FnOnce(&Kinetics) -> Option<R>) -> Option<R> {
    let dim = level_of(level).or_else(|| level_index_for_key(level.dimension()))?;
    read_dim(dim, f)
}

fn read_dim<R>(dim: usize, f: impl FnOnce(&Kinetics) -> Option<R>) -> Option<R> {
    try_with_world(|w| w.dims.get(dim).and_then(|d| f(&d.kinetics))).flatten()
}

/// `speed`, or 0 while the game's ticking is frozen, as `KineticBlockEntity.getSpeed` reads
/// `level.tickRateManager().isFrozen()` (still frozen during `/tick step`).
fn unless_frozen(host: &dyn ServerHost, speed: f32) -> f32 {
    if host.tick_rate_is_frozen().unwrap_or(false) {
        0.0
    } else {
        speed
    }
}

fn stress_of(k: &Kinetics, pos: [i32; 3]) -> Option<Stress> {
    let (_, applied, capacity, overstressed) = k.network(pos)?;
    Some(Stress {
        applied,
        capacity,
        overstressed,
    })
}

fn dir(d: Direction) -> Dir {
    Dir::ALL[d as usize]
}

fn engine_axis(a: Axis) -> create_engine::kinetics::Axis {
    use create_engine::kinetics::Axis as E;
    match a {
        Axis::X => E::X,
        Axis::Y => E::Y,
        Axis::Z => E::Z,
    }
}

fn api_axis(a: create_engine::kinetics::Axis) -> Axis {
    use create_engine::kinetics::Axis as E;
    match a {
        E::X => Axis::X,
        E::Y => Axis::Y,
        E::Z => Axis::Z,
    }
}

/// The engine's part for `p`. A figure that isn't finite counts as 0, and stress as no less.
pub(crate) fn engine_part(p: KineticPart) -> create_engine::kinetics::Part {
    use create_engine::kinetics::{Cog as C, Part, ShaftRotation as R};
    let finite = |x: f32| if x.is_finite() { x } else { 0.0 };
    Part {
        shafts: Dir::ALL
            .into_iter()
            .filter(|d| p.shafts[*d as usize])
            .fold(0, |mask, d| mask | d.bit()),
        cog: match p.cog {
            Cog::None => C::None,
            Cog::Small => C::Small,
            Cog::Large => C::Large,
        },
        rotation: match p.rotation {
            Rotation::Straight => R::Straight,
            Rotation::Gearbox => R::Gearbox,
            Rotation::Split(m) => R::Split(finite(m)),
        },
        generated: finite(p.generated),
        capacity: finite(p.capacity).max(0.0),
        impact: finite(p.impact).max(0.0),
        ..Part::shaft(engine_axis(p.axis))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics::{OVER, SPEEDS, THEORY};
    use crate::glue::world::{note_level_key, with_test_world, with_world};
    use crate::platform::prelude::ConfigServerHost;
    use crate::platform::testing::FakeHost;
    use crate::platform::{BackendMutRef, BackendRef, Compound, Host, Tag};
    use create_engine::Block;
    use create_engine::kinetics::{Axis, Part};
    use create_engine::parts::StateInfo;
    use create_engine::world::{CreateWorld, StateTable};

    const MOTOR: [i32; 3] = [0, 64, 0];
    const SHAFT: [i32; 3] = [1, 64, 0];
    const GEARBOX: [i32; 3] = [2, 64, 0];

    /// A server whose ticking is frozen (`/tick freeze`) or not; it answers nothing else.
    struct Clock {
        frozen: bool,
    }

    crate::platform::__mod_api_impl_host_areas!(Clock);
    crate::platform::__mod_api_impl_server_host_areas!(Clock, except(config));
    impl Host for Clock {
        fn backend(&self) -> Option<BackendRef<'_>> {
            None
        }
    }
    impl ServerHost for Clock {
        fn backend_mut(&mut self) -> Option<BackendMutRef<'_>> {
            None
        }
    }
    impl ConfigServerHost for Clock {
        fn tick_rate_is_frozen(&self) -> Option<bool> {
            Some(self.frozen)
        }
    }

    const RUNNING: Clock = Clock { frozen: false };
    const FROZEN: Clock = Clock { frozen: true };

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    /// The overworld, as Create's level 0.
    fn overworld() -> LevelRef {
        let level = FakeHost::new().level.level();
        note_level_key(level.dimension(), 0);
        level
    }

    /// A motor at 16 RPM turning a shaft that turns a gearbox, each applying `impact` per RPM
    /// against the motor's capacity of 4 per RPM.
    fn network(impact: f32) {
        with_world(|w| {
            let k = &mut w.dims[0].kinetics;
            k.set(
                MOTOR,
                Part {
                    generated: 16.0,
                    capacity: 4.0,
                    ..Part::shaft(Axis::X)
                },
            );
            k.set(
                SHAFT,
                Part {
                    impact,
                    ..Part::shaft(Axis::X)
                },
            );
            k.set(
                GEARBOX,
                Part {
                    impact,
                    ..Part::gearbox(Axis::Y)
                },
            );
            k.solve(&mut Vec::new());
        });
    }

    #[test]
    fn a_turning_network_reads_its_speed_and_stress() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(speed(&RUNNING, level, SHAFT), Some(16.0));
            assert_eq!(theoretical_speed(level, SHAFT), Some(16.0));
            assert_eq!(
                stress(level, SHAFT),
                Some(Stress {
                    applied: 32.0,
                    capacity: 64.0,
                    overstressed: false,
                })
            );
        });
    }

    #[test]
    fn an_overstressed_network_stands_still_at_its_theoretical_speed() {
        with_test_world(world(), || {
            network(3.0);
            let level = overworld();
            assert_eq!(speed(&RUNNING, level, SHAFT), Some(0.0));
            assert_eq!(theoretical_speed(level, SHAFT), Some(16.0));
            assert!(stress(level, SHAFT).is_some_and(|s| s.overstressed));
        });
    }

    #[test]
    fn a_frozen_game_stands_still_at_its_theoretical_speed() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(speed(&FROZEN, level, SHAFT), Some(0.0));
            assert_eq!(
                face_speed(&FROZEN, level, GEARBOX, Direction::East),
                Some(0.0)
            );
            assert_eq!(
                face_speed(&FROZEN, level, GEARBOX, Direction::Up),
                None,
                "frozen or not, no shaft"
            );
            assert_eq!(theoretical_speed(level, SHAFT), Some(16.0));
            assert!(stress(level, SHAFT).is_some_and(|s| !s.overstressed));
        });
    }

    #[test]
    fn a_gearbox_reverses_the_faces_away_from_its_source() {
        with_test_world(world(), || {
            network(0.0);
            let level = overworld();
            let at = |face| face_speed(&RUNNING, level, GEARBOX, face);
            let source = at(Direction::West).unwrap();
            assert_eq!(source.abs(), 16.0);
            assert_eq!(at(Direction::East), Some(-source));
        });
    }

    #[test]
    fn a_face_without_a_shaft_end_reads_nothing() {
        with_test_world(world(), || {
            network(0.0);
            let level = overworld();
            for face in [
                Direction::Up,
                Direction::Down,
                Direction::North,
                Direction::South,
            ] {
                assert_eq!(face_speed(&RUNNING, level, SHAFT, face), None, "{face:?}");
            }
            for face in [Direction::Up, Direction::Down] {
                assert_eq!(face_speed(&RUNNING, level, GEARBOX, face), None, "{face:?}");
            }
        });
    }

    #[test]
    fn a_position_without_a_kinetic_part_or_level_reads_nothing() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(speed(&RUNNING, level, [9, 64, 9]), None);
            assert_eq!(stress(level, [9, 64, 9]), None);
            assert_eq!(read_dim(7, |k| k.speed(SHAFT)), None);
        });
    }

    #[test]
    fn a_read_inside_a_write_reads_nothing() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(with_world(|_| speed(&RUNNING, level, SHAFT)), Some(None));
        });
    }

    #[test]
    fn an_addons_parts_are_the_engines_own() {
        use super::Axis as A;
        assert_eq!(engine_part(KineticPart::shaft(A::X)), Part::shaft(Axis::X));
        assert_eq!(
            engine_part(KineticPart::half(Direction::East)),
            Part::half(Dir::East)
        );
        assert_eq!(
            engine_part(KineticPart::gearbox(A::Y)),
            Part::gearbox(Axis::Y)
        );
        assert_eq!(
            engine_part(KineticPart::shaft(A::Z).with_cog(Cog::Large)),
            Part::cog(Axis::Z, true)
        );
        assert_eq!(
            engine_part(KineticPart::shaft(A::Z).with_rotation(Rotation::Split(-1.0))),
            Part::split_shaft(Axis::Z, -1.0)
        );
        let half = KineticPart::half(Direction::Up);
        assert!(half.has_shaft(Direction::Up) && !half.has_shaft(Direction::Down));
        assert_eq!(half.axis, A::Y);
    }

    #[test]
    fn figures_that_are_not_finite_or_negative_stress_count_as_nothing() {
        use super::Axis as A;
        let part = engine_part(
            KineticPart::shaft(A::X)
                .generating(f32::NAN, -4.0)
                .with_impact(f32::INFINITY)
                .with_rotation(Rotation::Split(f32::NAN)),
        );
        assert_eq!(
            (part.generated, part.capacity, part.impact),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(
            part.rotation,
            create_engine::kinetics::ShaftRotation::Split(0.0)
        );
    }

    const ADDON_MOTOR: [i32; 3] = [-1, 64, 0];

    /// Another mod's motor at 16 RPM beside a Create shaft it turns, its block entity loaded
    /// with `data` (`block_entity_on_load`), then solved.
    fn addon_motor_loaded(data: &Compound) {
        with_world(|w| {
            let motor = KineticPart::half(Direction::East).generating(16.0, 4.0);
            w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(motor)));
            crate::glue::kinetics::restore_addon_state(w, 0, ADDON_MOTOR, data);
            w.dims[0].kinetics.set(
                MOTOR,
                Part {
                    impact: 1.0,
                    ..Part::shaft(Axis::X)
                },
            );
            w.dims[0].kinetics.solve(&mut Vec::new());
        });
    }

    #[test]
    fn an_addon_part_saves_creates_keys_its_mod_dropped_or_left_stale() {
        use crate::platform::Tag;
        let tag = with_test_world(world(), || {
            addon_motor_loaded(&Compound::new());
            // The mod rewrote its data: its own key, Create's gone or stale.
            let mut tag = Compound::from([
                ("rpm".into(), Tag::Int(16)),
                ("Theory".into(), Tag::Float(99f32.to_bits())),
                ("Speeds".into(), Tag::String("stale".into())),
            ]);
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut tag);
            tag
        });
        assert_eq!(tag.get(&"rpm".into()), Some(&Tag::Int(16)));
        assert_eq!(
            tag.get(&"Theory".into()),
            Some(&Tag::Float(16f32.to_bits()))
        );
        assert_eq!(
            tag.get(&"Speeds".into()),
            Some(&Tag::List(vec![
                Tag::Float(16f32.to_bits()),
                Tag::Float(0f32.to_bits())
            ]))
        );
        assert!(matches!(
            tag.get(&"KineticState".into()),
            Some(Tag::Compound(_))
        ));
        // Loaded again from what was saved.
        with_test_world(world(), || {
            addon_motor_loaded(&tag);
            assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
        });
    }

    #[test]
    fn an_addon_part_loaded_without_creates_keys_or_with_unreadable_ones_turns_again() {
        use crate::platform::Tag;
        let unreadable = [
            Compound::new(),
            Compound::from([("KineticState".into(), Tag::Int(3))]),
            Compound::from([(
                "KineticState".into(),
                Tag::Compound(Compound::from([("0".into(), Tag::String("?".into()))])),
            )]),
        ];
        for data in unreadable {
            with_test_world(world(), || {
                addon_motor_loaded(&data);
                assert_eq!(read_dim(0, |k| k.speed(ADDON_MOTOR)), Some(16.0));
                assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
            });
        }
    }

    #[test]
    fn an_addon_motor_drives_create_and_reads_as_create_does() {
        with_test_world(world(), || {
            with_world(|w| {
                let motor = KineticPart::half(Direction::East)
                    .generating(16.0, 4.0)
                    .with_impact(0.0);
                w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(motor)));
                w.dims[0].kinetics.set(
                    MOTOR,
                    Part {
                        impact: 1.0,
                        ..Part::shaft(Axis::X)
                    },
                );
                w.dims[0].kinetics.solve(&mut Vec::new());
            });
            assert_eq!(read_dim(0, |k| k.speed(ADDON_MOTOR)), Some(16.0));
            assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
            assert_eq!(
                read_dim(0, |k| stress_of(k, ADDON_MOTOR)),
                Some(Stress {
                    applied: 16.0,
                    capacity: 64.0,
                    overstressed: false,
                })
            );
        });
    }

    #[test]
    fn nothing_is_read_without_a_world() {
        let level = FakeHost::new().level.level();
        assert_eq!(speed(&RUNNING, level, SHAFT), None);
        assert_eq!(theoretical_speed(level, SHAFT), None);
    }

    fn state(props: &[(&str, &str)]) -> StateInfo {
        StateInfo::read(props.iter().copied())
    }

    fn synced(speed: f32, over: bool) -> Compound {
        Compound::from([
            (
                SPEEDS.into(),
                Tag::List(vec![
                    Tag::Float(speed.to_bits()),
                    Tag::Float(0f32.to_bits()),
                ]),
            ),
            (THEORY.into(), Tag::Float(16f32.to_bits())),
            (OVER.into(), Tag::Byte(i8::from(over))),
        ])
    }

    #[test]
    fn a_client_reads_every_belt_segment() {
        // A belt's middle has no pulley and no shaft, but it is a kinetic block entity still.
        for part in ["start", "middle", "end", "pulley"] {
            let belt = state(&[
                ("facing", "east"),
                ("slope", "horizontal"),
                ("part", part),
                ("casing", "false"),
            ]);
            let data = client::kinetic_data(Block::Belt, &belt, || Some(synced(16.0, false)));
            assert_eq!(data, Some(synced(16.0, false)), "{part}");
        }
    }

    #[test]
    fn a_client_reads_nothing_off_a_kinetic_block_or_before_its_data() {
        let shaft = state(&[("axis", "x")]);
        assert_eq!(
            client::kinetic_data(Block::Shaft, &shaft, || None),
            None,
            "nothing sent yet"
        );
        assert_eq!(
            client::kinetic_data(Block::Shaft, &StateInfo::default(), || Some(synced(
                16.0, false
            ))),
            None,
            "a shaft's state without an axis is no part"
        );
    }

    #[test]
    fn a_client_reads_what_was_sent() {
        let data = synced(0.0, true);
        assert_eq!(crate::glue::kinetics::theory_of(&data), (16.0, true));
        assert_eq!(
            crate::glue::kinetics::displayed_speeds(&synced(16.0, false), true),
            [0.0; 2],
            "frozen"
        );
    }
}
