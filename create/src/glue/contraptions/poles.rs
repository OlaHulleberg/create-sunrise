//! Addon encased piston extension poles (`create::api::blocks::register_encased_pole`):
//! sleeves with six-way `facing` and boolean `empty` whose casing stays in place while the pole
//! moves, and refills when a returning pole lands on an empty aligned sleeve.

use crate::glue::server::ServerLevel;
use crate::platform::{BlockState, HostBlockStates, Registrar};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::piston::PoleCell;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ENCASED_POLES: RwLock<Vec<String>> = RwLock::new(Vec::new());
static ANY_ENCASED_POLE: AtomicBool = AtomicBool::new(false);

pub(crate) struct PoleTaken;

pub(crate) fn is_registered(block: &str) -> bool {
    if !ANY_ENCASED_POLE.load(Ordering::Relaxed) {
        return false;
    }
    ENCASED_POLES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|id| id == block)
}

pub(crate) fn add(r: &mut dyn Registrar, block: &str) -> Result<(), PoleTaken> {
    let mut list = ENCASED_POLES.write().unwrap_or_else(|e| e.into_inner());
    if list.iter().any(|id| id == block) {
        return Err(PoleTaken);
    }
    r.block_key(block);
    list.push(block.to_owned());
    ANY_ENCASED_POLE.store(true, Ordering::Relaxed);
    Ok(())
}

/// A second registration in this process registers its poles anew, as Create's own register
/// does for its addon registries.
pub(super) fn clear() {
    ENCASED_POLES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    ANY_ENCASED_POLE.store(false, Ordering::Relaxed);
}

fn dir_from_name(name: &str) -> Option<Dir> {
    match name {
        "down" => Some(Dir::Down),
        "up" => Some(Dir::Up),
        "north" => Some(Dir::North),
        "south" => Some(Dir::South),
        "west" => Some(Dir::West),
        "east" => Some(Dir::East),
        _ => None,
    }
}

/// The facing and `empty` flag of a registered encased pole's state, from its name and
/// properties.
fn encased_props(name: &str, props: &[(String, String)]) -> Option<(Axis, bool)> {
    if !is_registered(name) {
        return None;
    }
    let facing = props
        .iter()
        .find(|(k, _)| k == "facing")
        .and_then(|(_, v)| dir_from_name(v))?;
    let empty = props
        .iter()
        .find(|(k, _)| k == "empty")
        .and_then(|(_, v)| match v.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        })?;
    Some((facing.axis(), empty))
}

/// Inspect `pos` as a piston pole/head/encased-pole cell.
pub(super) fn pole_cell(lv: &ServerLevel<'_>, pos: [i32; 3]) -> PoleCell {
    match super::create_info(lv.block(pos)).map(|(b, i)| (b, i.facing)) {
        Some((Block::PistonExtensionPole, Some(f))) => return PoleCell::Pole(f.axis()),
        Some((Block::MechanicalPistonHead, Some(f))) => return PoleCell::Head(f),
        _ => {}
    }
    if !ANY_ENCASED_POLE.load(Ordering::Relaxed) {
        return PoleCell::Other;
    }
    let Some((name, props)) = lv.name_props(pos) else {
        return PoleCell::Other;
    };
    let Some((axis, empty)) = encased_props(&name, &props) else {
        return PoleCell::Other;
    };
    PoleCell::EncasedPole { axis, empty }
}

/// Whether `state` is Create's stock piston extension pole along `axis`.
pub(super) fn is_stock_pole_aligned(state: u32, axis: Axis) -> bool {
    super::create_info(state).is_some_and(|(b, i)| {
        b == Block::PistonExtensionPole && i.facing.is_some_and(|f| f.axis() == axis)
    })
}

/// The axis of any extension pole at `pos` for Create's break rules: a stock pole or any
/// registered encased pole, empty sleeve included (`MechanicalPistonBlock.isExtensionPole`).
pub(super) fn extension_pole_axis(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Axis> {
    match pole_cell(lv, pos) {
        PoleCell::Pole(axis) | PoleCell::EncasedPole { axis, .. } => Some(axis),
        _ => None,
    }
}

fn toggled_sleeve(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    axis: Axis,
    expect_empty: bool,
) -> Option<BlockState> {
    if !ANY_ENCASED_POLE.load(Ordering::Relaxed) {
        return None;
    }
    let state = lv.block_state(pos)?;
    let (name, props) = lv.name_props(pos)?;
    let (pole_axis, empty) = encased_props(&name, &props)?;
    if pole_axis != axis || empty != expect_empty {
        return None;
    }
    let next = if expect_empty { "false" } else { "true" };
    state.with(&lv.host.block_states(), "empty", next).ok()
}

/// If `pos` is an occupied aligned encased pole (`empty=false`), return its `empty=true` state so
/// piston assembly leaves the sleeve in place.
pub(super) fn empty_sleeve_state(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    axis: Axis,
) -> Option<BlockState> {
    toggled_sleeve(lv, pos, axis, false)
}

/// If `pos` is an empty aligned encased pole (`empty=true`), return its `empty=false` state so a
/// returning piston pole refills the sleeve in place.
pub(super) fn refill_sleeve_state(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    axis: Axis,
) -> Option<BlockState> {
    toggled_sleeve(lv, pos, axis, true)
}

/// Whether `pos` currently holds an empty aligned encased pole on `axis`.
pub(super) fn is_empty_sleeve_at(lv: &ServerLevel<'_>, pos: [i32; 3], axis: Axis) -> bool {
    pole_cell(lv, pos).is_empty_sleeve(axis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::blocks::{FamilyError, register_encased_pole};
    use crate::glue::contraptions::poles;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};

    #[test]
    fn register_encased_pole_validates_and_toggles_sleeve_states() {
        isolated_assembly(
            "glue::contraptions::poles::tests::register_encased_pole_validates_and_toggles_sleeve_states",
            || {
                const FULL: &str = "mymod:brass_encased_pole[empty=false,facing=east]";
                const EMPTY: &str = "mymod:brass_encased_pole[empty=true,facing=east]";
                const UP_EMPTY: &str = "mymod:brass_encased_pole[empty=true,facing=up]";

                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(FULL, 0), (EMPTY, 1), (UP_EMPTY, 2)],
                    |r| {
                        assert_eq!(
                            register_encased_pole(r, "bad"),
                            Err(FamilyError::InvalidId { id: "bad".into() })
                        );
                        assert_eq!(
                            register_encased_pole(r, "create:piston_extension_pole"),
                            Err(FamilyError::ReservedNamespace {
                                id: "create:piston_extension_pole".into()
                            })
                        );
                        assert_eq!(register_encased_pole(r, "mymod:brass_encased_pole"), Ok(()));
                        assert_eq!(
                            register_encased_pole(r, "mymod:brass_encased_pole"),
                            Err(FamilyError::Duplicate {
                                id: "mymod:brass_encased_pole".into()
                            })
                        );
                    },
                );
                with_test_world(world, || {
                    let pos = [1, 64, 1];
                    s.place(pos, FULL);
                    assert_eq!(
                        pole_cell(&s.level(), pos),
                        PoleCell::EncasedPole {
                            axis: Axis::X,
                            empty: false,
                        }
                    );
                    assert_eq!(
                        empty_sleeve_state(&s.level(), pos, Axis::X),
                        Some(s.state(EMPTY))
                    );
                    assert_eq!(empty_sleeve_state(&s.level(), pos, Axis::Y), None);
                    assert_eq!(refill_sleeve_state(&s.level(), pos, Axis::X), None);

                    s.place(pos, EMPTY);
                    assert!(is_empty_sleeve_at(&s.level(), pos, Axis::X));
                    assert!(!is_empty_sleeve_at(&s.level(), pos, Axis::Y));
                    assert_eq!(
                        refill_sleeve_state(&s.level(), pos, Axis::X),
                        Some(s.state(FULL))
                    );

                    s.place(pos, UP_EMPTY);
                    assert!(!is_empty_sleeve_at(&s.level(), pos, Axis::X));
                    assert!(is_empty_sleeve_at(&s.level(), pos, Axis::Y));
                });
            },
        );
    }

    const OCC_EAST: &str = "mymod:brass_encased_pole[empty=false,facing=east]";
    const EMPTY_EAST: &str = "mymod:brass_encased_pole[empty=true,facing=east]";

    fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        assert!(
            s.level()
                .set_state(pos, state, crate::glue::server::update_all())
        );
    }

    fn tick_piston(s: &mut TestServer) {
        use crate::glue::subsystem::Subsystem as _;
        crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
        crate::glue::logistics::Logistics.level_tick(&mut s.level());
    }

    fn walk_piston(s: &mut TestServer, motor: [i32; 3], rpm: i32) {
        with_world(|w| {
            w.read_motor_setting(0, motor, rpm);
            w.tick(0, &mut Vec::new());
        });
        tick_piston(s);
    }

    /// A piston extending from a retracted state with an occupied encased pole behind it
    /// leaves an empty sleeve while it moves and extended, and refills the sleeve when the
    /// pole returns into it (including entering the empty sleeve without colliding).
    #[test]
    fn an_encased_pole_behind_a_piston_empties_and_refills_its_sleeve() {
        isolated_assembly(
            "glue::contraptions::poles::tests::an_encased_pole_behind_a_piston_empties_and_refills_its_sleeve",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(OCC_EAST, 0), (EMPTY_EAST, 1)], |r| {
                        poles::clear();
                        register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
                    });
                with_test_world(world, || {
                    let motor = [1, 63, 0];
                    let piston = [1, 64, 0];
                    let sleeve = [0, 64, 0];
                    let front = [2, 64, 0];
                    place(&mut s, motor, crate::glue::trains::test_server::MOTOR_UP);
                    place(&mut s, sleeve, OCC_EAST);
                    place(
                        &mut s,
                        piston,
                        crate::glue::trains::test_server::PISTON_EAST,
                    );
                    place(&mut s, front, crate::glue::trains::test_server::STONE);
                    walk_piston(&mut s, motor, -16);
                    assert_eq!(
                        s.level().block_state(sleeve),
                        Some(s.state(EMPTY_EAST)),
                        "assembly leaves the sleeve empty"
                    );
                    assert_eq!(
                        s.level().block_state(piston),
                        Some(s.state(crate::glue::trains::test_server::PISTON_EAST_MOVING))
                    );
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        tick_piston(&mut s);
                    }
                    assert_eq!(
                        s.level().block_state(piston),
                        Some(s.state(crate::glue::trains::test_server::PISTON_EAST_EXTENDED))
                    );
                    assert_eq!(
                        s.level().block_state(sleeve),
                        Some(s.state(EMPTY_EAST)),
                        "the sleeve stays empty while extended"
                    );
                    assert_eq!(
                        s.level().block_state(front),
                        Some(s.state(crate::glue::trains::test_server::HEAD_EAST)),
                        "the head reaches the front cell"
                    );
                    walk_piston(&mut s, motor, 16);
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        tick_piston(&mut s);
                    }
                    assert_eq!(
                        s.level().block_state(piston),
                        Some(s.state(crate::glue::trains::test_server::PISTON_EAST)),
                        "the piston retracts"
                    );
                    assert_eq!(
                        s.level().block_state(sleeve),
                        Some(s.state(OCC_EAST)),
                        "the returning pole refills its sleeve"
                    );
                });
            },
        );
    }

    /// Replacing an empty sleeve while the piston is extended means the returning pole lands
    /// on the replacement instead of refilling the sleeve.
    #[test]
    fn a_replaced_sleeve_is_not_refilled() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_replaced_sleeve_is_not_refilled",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(OCC_EAST, 0), (EMPTY_EAST, 1)], |r| {
                        poles::clear();
                        register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
                    });
                with_test_world(world, || {
                    let grass = s.state(crate::glue::trains::test_server::GRASS);
                    s.hollow.insert(grass);
                    let motor = [1, 63, 0];
                    let piston = [1, 64, 0];
                    let sleeve = [0, 64, 0];
                    place(&mut s, motor, crate::glue::trains::test_server::MOTOR_UP);
                    place(&mut s, sleeve, OCC_EAST);
                    place(
                        &mut s,
                        piston,
                        crate::glue::trains::test_server::PISTON_EAST,
                    );
                    walk_piston(&mut s, motor, -16);
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        tick_piston(&mut s);
                    }
                    assert_eq!(s.level().block_state(sleeve), Some(s.state(EMPTY_EAST)));
                    place(&mut s, sleeve, crate::glue::trains::test_server::GRASS);
                    walk_piston(&mut s, motor, 16);
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        tick_piston(&mut s);
                    }
                    assert_eq!(
                        s.level().block_state(sleeve),
                        Some(s.state(crate::glue::trains::test_server::POLE_EAST)),
                        "the returning pole lands as a stock pole, not an encased sleeve"
                    );
                });
            },
        );
    }

    /// An occupied encased pole in front of a piston is an ordinary moving structure block,
    /// not one of the piston's poles: assembly removes it to air instead of leaving its sleeve.
    #[test]
    fn an_encased_pole_in_front_moves_as_an_ordinary_block() {
        isolated_assembly(
            "glue::contraptions::poles::tests::an_encased_pole_in_front_moves_as_an_ordinary_block",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(OCC_EAST, 0), (EMPTY_EAST, 1)], |r| {
                        poles::clear();
                        register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
                    });
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{AIR, HEAD_EAST, PISTON_EAST_EXTENDED};
                    let motor = [1, 63, 0];
                    let piston = [1, 64, 0];
                    place(&mut s, motor, crate::glue::trains::test_server::MOTOR_UP);
                    place(
                        &mut s,
                        [0, 64, 0],
                        crate::glue::trains::test_server::POLE_EAST,
                    );
                    place(
                        &mut s,
                        piston,
                        crate::glue::trains::test_server::PISTON_EAST,
                    );
                    place(&mut s, [2, 64, 0], OCC_EAST);
                    walk_piston(&mut s, motor, -16);
                    assert_eq!(
                        s.level().block_state([2, 64, 0]),
                        Some(s.state(AIR)),
                        "the structure cell becomes air, not an empty sleeve"
                    );
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        tick_piston(&mut s);
                    }
                    assert_eq!(
                        s.level().block_state(piston),
                        Some(s.state(PISTON_EAST_EXTENDED))
                    );
                    assert_eq!(s.level().block_state([2, 64, 0]), Some(s.state(HEAD_EAST)));
                    assert_eq!(
                        s.level().block_state([3, 64, 0]),
                        Some(s.state(OCC_EAST)),
                        "the encased pole moves with the structure"
                    );
                });
            },
        );
    }

    struct PoleAddon;

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for PoleAddon {
        fn register(
            &self,
            r: &mut dyn crate::platform::Registrar,
            _: &crate::platform::RegistrationContext,
        ) {
            register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
        }
    }

    const PLAYER: u128 = 7;

    fn break_at(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        let (mut exp, mut cancelled) = (None, false);
        crate::platform::dispatch_break_block(s, pos, state, &mut exp, &mut cancelled);
        assert!(!cancelled);
    }

    fn full_create_with_pole() -> (TestServer, create_engine::world::CreateWorld) {
        let extra = [(OCC_EAST, 0), (EMPTY_EAST, 1)];
        TestServer::with_create_and_addon(
            &extra,
            &[],
            Some(crate::platform::ModEntry::new("mymod", Box::new(PoleAddon))),
        )
    }

    fn setup_player(s: &mut TestServer, mode: crate::platform::GameMode) {
        crate::glue::world::note_level(s.level().level, 0);
        s.join(PLAYER);
        s.set_game_mode(PLAYER, mode);
        s.act(PLAYER, None);
    }

    /// Breaking a piston destroys the extension poles in front and behind it, registered
    /// encased ones included, and the head in front.
    #[test]
    fn breaking_a_piston_destroys_encased_poles_and_its_head() {
        isolated_assembly(
            "glue::contraptions::poles::tests::breaking_a_piston_destroys_encased_poles_and_its_head",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        HEAD_EAST, PISTON_EAST_EXTENDED, STONE,
                    };
                    setup_player(&mut s, crate::platform::GameMode::Creative);
                    let base = [0, 64, 0];
                    place(&mut s, base, PISTON_EAST_EXTENDED);
                    place(&mut s, [-1, 64, 0], OCC_EAST);
                    place(&mut s, [-2, 64, 0], EMPTY_EAST);
                    place(&mut s, [-3, 64, 0], STONE);
                    place(&mut s, [1, 64, 0], OCC_EAST);
                    place(&mut s, [2, 64, 0], EMPTY_EAST);
                    place(&mut s, [3, 64, 0], HEAD_EAST);
                    s.destroyed.clear();
                    break_at(&mut s, base, PISTON_EAST_EXTENDED);
                    assert_eq!(
                        s.destroyed,
                        [
                            ([1, 64, 0], false),
                            ([2, 64, 0], false),
                            ([3, 64, 0], false),
                            ([-1, 64, 0], false),
                            ([-2, 64, 0], false),
                        ]
                    );
                    assert_eq!(s.level().block_state([-3, 64, 0]), Some(s.state(STONE)));
                });
            },
        );
    }

    /// Breaking a piston head destroys the poles between it and the piston and retracts the
    /// piston, with a registered encased pole in the line recognized as a pole.
    #[test]
    fn breaking_a_head_retracts_the_piston_through_encased_poles() {
        isolated_assembly(
            "glue::contraptions::poles::tests::breaking_a_head_retracts_the_piston_through_encased_poles",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        HEAD_EAST, PISTON_EAST, PISTON_EAST_EXTENDED, POLE_EAST,
                    };
                    setup_player(&mut s, crate::platform::GameMode::Creative);
                    place(&mut s, [0, 64, 0], PISTON_EAST_EXTENDED);
                    place(&mut s, [1, 64, 0], OCC_EAST);
                    place(&mut s, [2, 64, 0], POLE_EAST);
                    place(&mut s, [3, 64, 0], HEAD_EAST);
                    s.destroyed.clear();
                    break_at(&mut s, [3, 64, 0], HEAD_EAST);
                    assert_eq!(s.destroyed, [([1, 64, 0], false), ([2, 64, 0], false)]);
                    assert_eq!(
                        s.level().block_state([0, 64, 0]),
                        Some(s.state(PISTON_EAST))
                    );
                });
            },
        );
    }

    /// Breaking an encased pole between a piston and its head destroys the remaining poles
    /// and the head and retracts the piston.
    #[test]
    fn breaking_an_encased_pole_retracts_its_piston_and_destroys_the_head() {
        isolated_assembly(
            "glue::contraptions::poles::tests::breaking_an_encased_pole_retracts_its_piston_and_destroys_the_head",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        HEAD_EAST, PISTON_EAST, PISTON_EAST_EXTENDED, POLE_EAST,
                    };
                    setup_player(&mut s, crate::platform::GameMode::Survival);
                    place(&mut s, [0, 64, 0], PISTON_EAST_EXTENDED);
                    place(&mut s, [1, 64, 0], OCC_EAST);
                    place(&mut s, [2, 64, 0], POLE_EAST);
                    place(&mut s, [3, 64, 0], HEAD_EAST);
                    s.destroyed.clear();
                    break_at(&mut s, [1, 64, 0], OCC_EAST);
                    assert_eq!(s.destroyed, [([2, 64, 0], true), ([3, 64, 0], true)]);
                    assert_eq!(
                        s.level().block_state([0, 64, 0]),
                        Some(s.state(PISTON_EAST))
                    );
                });
            },
        );
    }
}
