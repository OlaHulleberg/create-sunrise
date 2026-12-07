//! Reading Create's rotation: a kinetic block's speed and its network's stress
//! (`KineticBlockEntity.getSpeed`, `getTheoreticalSpeed`, `isOverStressed`, and the network's
//! stress and capacity as a stressometer reads them).
//!
//! The server reads ([`speed`] and the rest) answer from Create's network on the server's thread.
//! The [`client`] reads answer from what the block entity last sent the client.
//! Either answers `None` for a position that holds no kinetic block of Create's.

use crate::glue::world::{level_index_for_key, level_of, try_with_world};
use crate::platform::{Direction, LevelRef};
use create_engine::kinetics::{Dir, Kinetics};

/// A kinetic network's load, as of Create's last solve.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stress {
    /// The stress its members apply, in stress units (`KineticNetwork.calculateStress`).
    pub impact: f32,
    /// The stress its sources can take (`KineticNetwork.calculateCapacity`).
    pub capacity: f32,
    /// Whether the impact is over the capacity, which stops the network
    /// (`KineticBlockEntity.isOverStressed`).
    pub overstressed: bool,
}

/// `KineticBlockEntity.getSpeed`: the speed in RPM, signed along the block's axis, that the
/// block at `pos` turns at: 0 while its network is overstressed.
///
/// Server thread only. `None` for a position without a kinetic block of Create's, or a level
/// Create hasn't opened, or when called while Create is changing the world (from inside one of
/// Create's own callbacks).
pub fn speed(level: LevelRef, pos: [i32; 3]) -> Option<f32> {
    read(level, |k| k.speed(pos))
}

/// `KineticBlockEntity.getTheoreticalSpeed`: the speed the network drives the block at `pos`
/// at, overstressed or not. Server thread only; `None` as for [`speed`].
pub fn theoretical_speed(level: LevelRef, pos: [i32; 3]) -> Option<f32> {
    read(level, |k| k.theoretical(pos).map(|(speed, _)| speed))
}

/// The speed the shaft end on face `face` of the block at `pos` turns at: [`speed`] with the
/// block's own ratio for that face, as a gearbox reverses and a gearshift or clutch changes it
/// (`RotationPropagator.getAxisModifier`). A block beside a shaft end reads it here.
/// Server thread only; `None` as for [`speed`].
pub fn face_speed(level: LevelRef, pos: [i32; 3], face: Direction) -> Option<f32> {
    read(level, |k| k.face_speed(pos, dir(face)))
}

/// The load of the network the block at `pos` is in. Server thread only; `None` as for
/// [`speed`].
pub fn stress(level: LevelRef, pos: [i32; 3]) -> Option<Stress> {
    read(level, |k| stress_of(k, pos))
}

/// Reads from the block entity's data on a client, as Create's own renderers and goggles do.
pub mod client {
    use crate::glue::kinetics::{client_speeds, shown_theory};
    use crate::platform::{ClientHost, LevelRef};
    use create_engine::parts::is_kinetic;

    /// `KineticBlockEntity.getSpeed` on a client: the speed in RPM the block at `pos` was last
    /// sent, 0 while the game's tick rate is frozen. `None` for a position without a kinetic
    /// block of Create's.
    pub fn speed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
        let data = host.block_entity(level, pos)?.data(host)?;
        kinetic_at(host, level, pos).then(|| client_speeds(host, &data)[0])
    }

    /// `KineticBlockEntity.getTheoreticalSpeed` on a client, as the goggles show it. `None` for a
    /// position without a kinetic block of Create's.
    pub fn theoretical_speed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
        kinetic_at(host, level, pos).then(|| shown_theory(host, level, pos).0)
    }

    /// `KineticBlockEntity.isOverStressed` on a client, as the goggles show it. `None` for a
    /// position without a kinetic block of Create's.
    pub fn overstressed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        kinetic_at(host, level, pos).then(|| shown_theory(host, level, pos).1)
    }

    fn kinetic_at(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> bool {
        level
            .block_state(host, pos)
            .and_then(|state| crate::glue::client_state(host, state))
            .is_some_and(|(block, _)| is_kinetic(block))
    }
}

fn read<R>(level: LevelRef, f: impl FnOnce(&Kinetics) -> Option<R>) -> Option<R> {
    let dim = level_of(level).or_else(|| level_index_for_key(level.dimension()))?;
    read_dim(dim, f)
}

fn read_dim<R>(dim: usize, f: impl FnOnce(&Kinetics) -> Option<R>) -> Option<R> {
    try_with_world(|w| w.dims.get(dim).and_then(|d| f(&d.kinetics))).flatten()
}

fn stress_of(k: &Kinetics, pos: [i32; 3]) -> Option<Stress> {
    let (_, impact, capacity, overstressed) = k.network(pos)?;
    Some(Stress {
        impact,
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
    use crate::glue::world::{with_test_world, with_world};
    use create_engine::kinetics::{Axis, Part};
    use create_engine::world::{CreateWorld, StateTable};

    const MOTOR: [i32; 3] = [0, 64, 0];
    const SHAFT: [i32; 3] = [1, 64, 0];
    const GEARBOX: [i32; 3] = [2, 64, 0];

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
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
            assert_eq!(read_dim(0, |k| k.speed(SHAFT)), Some(16.0));
            assert_eq!(
                read_dim(0, |k| k.theoretical(SHAFT).map(|t| t.0)),
                Some(16.0)
            );
            assert_eq!(
                read_dim(0, |k| stress_of(k, SHAFT)),
                Some(Stress {
                    impact: 32.0,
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
            assert_eq!(read_dim(0, |k| k.speed(SHAFT)), Some(0.0));
            assert_eq!(
                read_dim(0, |k| k.theoretical(SHAFT).map(|t| t.0)),
                Some(16.0)
            );
            assert!(read_dim(0, |k| stress_of(k, SHAFT)).is_some_and(|s| s.overstressed));
        });
    }

    #[test]
    fn a_gearbox_reverses_the_faces_away_from_its_source() {
        with_test_world(world(), || {
            network(0.0);
            let at = |face| read_dim(0, |k| k.face_speed(GEARBOX, dir(face)));
            let source = at(Direction::West).unwrap();
            assert_eq!(source.abs(), 16.0);
            assert_eq!(at(Direction::East), Some(-source));
        });
    }

    #[test]
    fn a_position_without_a_kinetic_part_or_level_reads_nothing() {
        with_test_world(world(), || {
            network(1.0);
            assert_eq!(read_dim(0, |k| k.speed([9, 64, 9])), None);
            assert_eq!(read_dim(7, |k| k.speed(SHAFT)), None);
        });
    }

    #[test]
    fn a_read_inside_a_write_reads_nothing() {
        with_test_world(world(), || {
            network(1.0);
            assert_eq!(with_world(|_| read_dim(0, |k| k.speed(SHAFT))), Some(None));
        });
    }

    #[test]
    fn nothing_is_read_without_a_world() {
        assert_eq!(read_dim(0, |k| k.speed(SHAFT)), None);
    }
}
