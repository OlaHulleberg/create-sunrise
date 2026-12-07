//! Reading Create's rotation: a kinetic block's speed and its network's stress
//! (`KineticBlockEntity.getSpeed`, `getTheoreticalSpeed`, `isOverStressed`, and the network's
//! stress and capacity as a stressometer reads them).
//!
//! The server reads ([`speed`] and the rest) answer from Create's network on the server's thread.
//! The [`client`] reads answer from what the block entity last sent the client.
//! Either answers `None` for a position that holds no kinetic block of Create's.

use crate::glue::world::{level_index_for_key, level_of, try_with_world};
use crate::platform::{Direction, LevelRef, ServerHost};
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
