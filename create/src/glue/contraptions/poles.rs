//! Addon encased piston extension poles (`create::api::blocks::register_encased_pole`):
//! sleeves with six-way `facing` and boolean `empty` whose casing stays in place while the pole
//! moves, and refills when a returning pole lands on an empty aligned sleeve.

use crate::glue::server::ServerLevel;
use crate::platform::{BlockState, Host, HostBlockStates, Registrar};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::piston::PoleCell;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Another mod's registered encased pole: its id and whether it is active in the open world
/// (`check`).
struct Pole {
    id: String,
    active: bool,
}

static ENCASED_POLES: RwLock<Vec<Pole>> = RwLock::new(Vec::new());
static ANY_ENCASED_POLE: AtomicBool = AtomicBool::new(false);

pub(crate) struct PoleTaken;

/// Whether `block` was registered as an encased pole (active or not).
pub(crate) fn is_registered(block: &str) -> bool {
    if !ANY_ENCASED_POLE.load(Ordering::Relaxed) {
        return false;
    }
    ENCASED_POLES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|p| p.id == block)
}

/// Whether `block` is a registered encased pole that is active in the current world.
fn is_active(block: &str) -> bool {
    if !ANY_ENCASED_POLE.load(Ordering::Relaxed) {
        return false;
    }
    ENCASED_POLES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|p| p.active && p.id == block)
}

pub(crate) fn add(r: &mut dyn Registrar, block: &str) -> Result<(), PoleTaken> {
    let mut list = ENCASED_POLES.write().unwrap_or_else(|e| e.into_inner());
    if list.iter().any(|p| p.id == block) {
        return Err(PoleTaken);
    }
    let key = r.block_key(block);
    r.block_part(key, super::bearings::PistonPart);
    list.push(Pole {
        id: block.to_owned(),
        active: true,
    });
    ANY_ENCASED_POLE.store(true, Ordering::Relaxed);
    Ok(())
}

/// Checks each registered encased pole when a world opens: its block must have all six `facing`
/// values and both `empty` values. One that fails is off in this world (it acts as an ordinary
/// block) and the game's log says why.
pub(super) fn check(host: &dyn Host) {
    let facings = ["down", "up", "north", "south", "west", "east"];
    let mut list = ENCASED_POLES.write().unwrap_or_else(|e| e.into_inner());
    for pole in list.iter_mut() {
        let missing = ["false", "true"].into_iter().find_map(|empty| {
            facings.iter().find_map(|facing| {
                let text = format!("{}[empty={empty},facing={facing}]", pole.id);
                host.block_state_id(&text).is_none().then_some(text)
            })
        });
        pole.active = missing.is_none();
        if let Some(text) = missing {
            log::warn!(
                "create: {} can't be an encased piston pole: the game has no state {text}",
                pole.id
            );
        }
    }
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
    if !is_active(name) {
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

/// The offsets in `blocks` holding a stock piston extension pole aligned with `axis`: the only
/// moving blocks an empty aligned encased sleeve lets through.
pub(super) fn aligned_pole_offsets(
    blocks: &[([i32; 3], u32)],
    axis: Axis,
) -> std::collections::HashSet<[i32; 3]> {
    if !ANY_ENCASED_POLE.load(Ordering::Relaxed) {
        return std::collections::HashSet::new();
    }
    blocks
        .iter()
        .filter(|(_, state)| is_stock_pole_aligned(*state, axis))
        .map(|(local, _)| *local)
        .collect()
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

    /// Without a registered encased pole there is no collision offset to look up, so moving
    /// structures skip the encased-pole work.
    #[test]
    fn aligned_pole_offsets_stop_without_registered_poles() {
        isolated_assembly(
            "glue::contraptions::poles::tests::aligned_pole_offsets_stop_without_registered_poles",
            || {
                let (s, world) = TestServer::with_extra_states(&[], &[], |_| {
                    poles::clear();
                });
                with_test_world(world, || {
                    let pole = crate::glue::contraptions::num(
                        s.state(crate::glue::trains::test_server::POLE_EAST),
                    );
                    assert!(
                        aligned_pole_offsets(&[([0, 0, 0], pole)], Axis::X).is_empty(),
                        "no encased pole is registered, so there are no offsets to check"
                    );
                });
            },
        );
    }

    /// Only an aligned stock piston extension pole may enter an empty aligned sleeve: a piston
    /// head, a pushed block and a gantry's leading load are all stopped by it in every collision
    /// check.
    #[test]
    fn an_empty_sleeve_lets_only_an_aligned_pole_through() {
        isolated_assembly(
            "glue::contraptions::poles::tests::an_empty_sleeve_lets_only_an_aligned_pole_through",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(OCC_EAST, 0), (EMPTY_EAST, 1)], |r| {
                        poles::clear();
                        register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
                    });
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{HEAD_EAST, POLE_EAST, STONE};
                    let pole = crate::glue::contraptions::num(s.state(POLE_EAST));
                    let head = crate::glue::contraptions::num(s.state(HEAD_EAST));
                    let stone = crate::glue::contraptions::num(s.state(STONE));
                    assert!(
                        aligned_pole_offsets(&[([0, 0, 0], pole)], Axis::X).contains(&[0, 0, 0]),
                        "a registered pole's offset is reported for collision checks"
                    );
                    place(&mut s, [1, 64, 0], EMPTY_EAST);
                    let cases = [(pole, false), (head, true), (stone, true)];
                    for (state, blocked) in cases {
                        let start = super::super::collides_at_start(
                            &s.level(),
                            [0, 64, 0],
                            Dir::East,
                            &[([0, 0, 0], state)],
                        );
                        assert_eq!(start, blocked, "collides_at_start for state {state}");

                        with_world(|w| {
                            w.dims[0].pistons.insert(
                                [0, 64, 0],
                                create_engine::world::Moving {
                                    anchor: [0, 64, 0],
                                    blocks: vec![([0, 0, 0], state)],
                                    offset: 0.0,
                                    range: 1,
                                    carried: Default::default(),
                                    initial: 0,
                                    facing: Some(Dir::East),
                                    waiting: false,
                                    limit: None,
                                },
                            );
                        });
                        let piston = super::super::bearings::piston_collides(
                            &s.level(),
                            [0, 64, 0],
                            Dir::East,
                            -16.0,
                        );
                        assert_eq!(piston, blocked, "piston_collides for state {state}");
                        with_world(|w| w.dims[0].pistons.clear());

                        let gantry = create_engine::gantry::Moving {
                            start: [0, 64, 0],
                            carriage_facing: Dir::Up,
                            shaft_facing: Dir::East,
                            offset: 0.0,
                            per_tick: 0.0,
                            blocks: vec![([0, 0, 0], state)],
                            carried: Default::default(),
                            limit: None,
                        };
                        let gantry =
                            super::super::bearings::gantry_collides(&s.level(), &gantry, 0.03125);
                        assert_eq!(gantry, blocked, "gantry_collides for state {state}");
                    }
                });
            },
        );
    }

    /// An occupied encased pole in front of an extended piston's base is collected by the
    /// retraction scan too: the line retracts whole, leaving the sleeve empty instead of tearing
    /// the head off.
    #[test]
    fn an_occupied_sleeve_in_front_retracts_with_the_piston() {
        isolated_assembly(
            "glue::contraptions::poles::tests::an_occupied_sleeve_in_front_retracts_with_the_piston",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(OCC_EAST, 0), (EMPTY_EAST, 1)], |r| {
                        poles::clear();
                        register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
                    });
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        AIR, HEAD_EAST, MOTOR_UP, PISTON_EAST, PISTON_EAST_EXTENDED,
                    };
                    let motor = [0, 63, 0];
                    let piston = [0, 64, 0];
                    place(&mut s, motor, MOTOR_UP);
                    place(&mut s, piston, PISTON_EAST_EXTENDED);
                    place(&mut s, [1, 64, 0], OCC_EAST);
                    place(&mut s, [2, 64, 0], HEAD_EAST);
                    walk_piston(&mut s, motor, 16);
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        tick_piston(&mut s);
                    }
                    assert_eq!(
                        s.level().block_state(piston),
                        Some(s.state(PISTON_EAST)),
                        "the extended piston retracts through the occupied front sleeve"
                    );
                    assert_eq!(s.level().block_state([2, 64, 0]), Some(s.state(AIR)));
                    assert_eq!(
                        s.level().block_state([1, 64, 0]),
                        Some(s.state(EMPTY_EAST)),
                        "the front sleeve was emptied for the moving pole"
                    );
                });
            },
        );
    }

    /// A registered pole whose block lacks Create's states is off once a world opens: its states
    /// stop reading as encased poles while it stays registered for role conflicts; a valid block
    /// stays active.
    #[test]
    fn a_pole_missing_its_states_is_off_when_a_world_opens() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_pole_missing_its_states_is_off_when_a_world_opens",
            || {
                const PARTIAL: &str = "mymod:partial_pole[empty=false,facing=east]";
                const NO_EMPTY: &str = "mymod:no_empty[facing=east]";
                let mut extra: Vec<(&'static str, u16)> = vec![(PARTIAL, 0), (NO_EMPTY, 0)];
                let mut ordinal = 0u16;
                for empty in ["false", "true"] {
                    for facing in ["down", "up", "north", "south", "west", "east"] {
                        let text = Box::leak(
                            format!("mymod:valid_pole[empty={empty},facing={facing}]")
                                .into_boxed_str(),
                        );
                        extra.push((text, ordinal));
                        ordinal += 1;
                    }
                }
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    poles::clear();
                    register_encased_pole(r, "mymod:partial_pole").unwrap();
                    register_encased_pole(r, "mymod:no_empty").unwrap();
                    register_encased_pole(r, "mymod:valid_pole").unwrap();
                });
                with_test_world(world, || {
                    let pos = [1, 64, 1];
                    place(&mut s, pos, PARTIAL);
                    assert_eq!(
                        pole_cell(&s.level(), pos),
                        PoleCell::EncasedPole {
                            axis: Axis::X,
                            empty: false,
                        }
                    );
                    assert!(is_active("mymod:partial_pole"));
                    assert!(is_active("mymod:no_empty"));
                    assert!(is_active("mymod:valid_pole"));
                    check(&s);
                    assert!(is_registered("mymod:partial_pole"));
                    assert!(!is_active("mymod:partial_pole"));
                    assert!(!is_active("mymod:no_empty"));
                    assert!(is_active("mymod:valid_pole"));
                    assert_eq!(pole_cell(&s.level(), pos), PoleCell::Other);
                });
            },
        );
    }

    fn no_link(
        _: &crate::glue::redstone::addon_links::LinkQuery<'_>,
    ) -> Option<crate::glue::redstone::addon_links::LinkParticipant> {
        None
    }

    fn spout_fill(
        _: &mut dyn crate::platform::ServerHost,
        _: &crate::api::spouting::Fill,
        _: bool,
    ) -> u32 {
        0
    }

    /// A block registered as an encased pole is refused by every other addon role registration
    /// checked after it.
    #[test]
    fn a_registered_pole_refuses_other_roles_after_it() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_registered_pole_refuses_other_roles_after_it",
            || {
                let _ = TestServer::with_extra_states(&[], &[], |r| {
                    poles::clear();
                    register_encased_pole(r, "mymod:pole").unwrap();
                    let kind = r
                        .block_entity_type("mymod:pole_kind")
                        .blocks(&["mymod:pole"])
                        .build();
                    assert_eq!(
                        crate::api::blocks::acts_as(r, "mymod:pole", &kind, "create:shaft"),
                        Err(crate::api::blocks::ActsAsError::AlreadyRegistered {
                            block: "mymod:pole".into()
                        })
                    );
                    assert_eq!(
                        crate::api::kinetics::register_part(r, "mymod:pole", &kind, |_| None),
                        Err(crate::api::kinetics::RegisterPartError::ConflictingRole {
                            block: "mymod:pole".into()
                        })
                    );
                    assert_eq!(
                        crate::api::kinetics::register_forwarder(r, "mymod:pole", |_| [false; 3]),
                        Err(crate::api::kinetics::RegisterPartError::ConflictingRole {
                            block: "mymod:pole".into()
                        })
                    );
                    assert_eq!(
                        crate::api::processing::register_belt_processing("mymod:pole", |_| {
                            crate::api::processing::Process::Pass
                        }),
                        Err(
                            crate::api::processing::RegisterProcessingError::ConflictingRole {
                                block: "mymod:pole".into()
                            }
                        )
                    );
                    assert_eq!(
                        crate::api::spouting::register_block(
                            "mymod:pole",
                            crate::api::spouting::Behaviour::new(spout_fill)
                        ),
                        Err(
                            crate::api::spouting::RegisterSpoutingError::ConflictingRole {
                                target: "mymod:pole".into()
                            }
                        )
                    );
                    assert_eq!(
                        crate::glue::redstone::addon_links::register_link(
                            r,
                            "mymod:pole",
                            &kind,
                            no_link
                        ),
                        Err(crate::glue::redstone::addon_links::RegisterLinkError::ConflictingRole {
                            block: "mymod:pole".into()
                        })
                    );
                });
            },
        );
    }

    struct PoleAddon {
        cancel_breaks: bool,
    }

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for PoleAddon {
        fn register(
            &self,
            r: &mut dyn crate::platform::Registrar,
            _: &crate::platform::RegistrationContext,
        ) {
            register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
        }

        fn break_block(
            &self,
            _host: &mut dyn crate::platform::ServerHost,
            _event: &mut crate::platform::BreakBlockEvent<'_>,
        ) -> crate::platform::Flow {
            if self.cancel_breaks {
                crate::platform::Flow::Cancel
            } else {
                crate::platform::Flow::Continue
            }
        }
    }

    const PLAYER: u128 = 7;
    const STICKY_EXTENDED: &str =
        "create:sticky_mechanical_piston[axis_along_first=true,facing=east,state=extended]";

    /// Dispatch a break as the game does: the `break_block` hooks first, then, only when the
    /// break was allowed, the block's `on_destroyed_by_player` part.
    fn break_at(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        let (mut exp, mut cancelled) = (None, false);
        crate::platform::dispatch_break_block(s, pos, state, &mut exp, &mut cancelled);
        assert!(!cancelled);
        // The fixture has no game block-state definitions for the SDK's block-part table,
        // so call the break part's body directly after the hook allows the break.
        super::super::bearings::broken(s, PLAYER, pos);
    }

    fn create_with_pole_addon(
        cancel_breaks: bool,
    ) -> (TestServer, create_engine::world::CreateWorld) {
        let extra = [(OCC_EAST, 0), (EMPTY_EAST, 1), (STICKY_EXTENDED, 0)];
        TestServer::with_create_and_addon(
            &extra,
            &[],
            Some(crate::platform::ModEntry::new(
                "mymod",
                Box::new(PoleAddon { cancel_breaks }),
            )),
        )
    }

    fn full_create_with_pole() -> (TestServer, create_engine::world::CreateWorld) {
        create_with_pole_addon(false)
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

    /// Breaking a stock extension pole between a piston and its head retracts the piston and
    /// destroys the head with its drops.
    #[test]
    fn breaking_a_stock_pole_retracts_its_piston_and_destroys_the_head() {
        isolated_assembly(
            "glue::contraptions::poles::tests::breaking_a_stock_pole_retracts_its_piston_and_destroys_the_head",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        HEAD_EAST, PISTON_EAST, PISTON_EAST_EXTENDED, POLE_EAST,
                    };
                    setup_player(&mut s, crate::platform::GameMode::Survival);
                    place(&mut s, [0, 64, 0], PISTON_EAST_EXTENDED);
                    place(&mut s, [1, 64, 0], POLE_EAST);
                    place(&mut s, [2, 64, 0], HEAD_EAST);
                    s.destroyed.clear();
                    break_at(&mut s, [1, 64, 0], POLE_EAST);
                    assert_eq!(s.destroyed, [([2, 64, 0], true)]);
                    assert_eq!(
                        s.level().block_state([0, 64, 0]),
                        Some(s.state(PISTON_EAST))
                    );
                });
            },
        );
    }

    /// A sticky mechanical piston has the same break part as a plain one: breaking it while
    /// extended destroys the line in front and behind it.
    #[test]
    fn breaking_a_sticky_piston_destroys_its_line() {
        isolated_assembly(
            "glue::contraptions::poles::tests::breaking_a_sticky_piston_destroys_its_line",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::HEAD_EAST;
                    setup_player(&mut s, crate::platform::GameMode::Creative);
                    let base = [0, 64, 0];
                    place(&mut s, base, STICKY_EXTENDED);
                    place(&mut s, [-1, 64, 0], OCC_EAST);
                    place(&mut s, [1, 64, 0], HEAD_EAST);
                    s.destroyed.clear();
                    break_at(&mut s, base, STICKY_EXTENDED);
                    assert_eq!(s.destroyed, [([1, 64, 0], false), ([-1, 64, 0], false)]);
                });
            },
        );
    }

    /// A mod listening after Create cancels the break: the piston stays and so do its head and
    /// poles, since the break rules run from `on_destroyed_by_player` only once the break is
    /// allowed.
    #[test]
    fn a_cancelled_break_leaves_the_piston_line_standing() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_cancelled_break_leaves_the_piston_line_standing",
            || {
                let (mut s, world) = create_with_pole_addon(true);
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        HEAD_EAST, PISTON_EAST_EXTENDED, STONE,
                    };
                    setup_player(&mut s, crate::platform::GameMode::Survival);
                    let base = [0, 64, 0];
                    place(&mut s, base, PISTON_EAST_EXTENDED);
                    place(&mut s, [-1, 64, 0], OCC_EAST);
                    place(&mut s, [1, 64, 0], HEAD_EAST);
                    place(&mut s, [2, 64, 0], STONE);
                    s.destroyed.clear();
                    let state = s.state(PISTON_EAST_EXTENDED);
                    let (mut exp, mut cancelled) = (None, false);
                    crate::platform::dispatch_break_block(
                        &mut s,
                        base,
                        state,
                        &mut exp,
                        &mut cancelled,
                    );
                    assert!(cancelled, "the addon after Create cancels the break");
                    assert!(s.destroyed.is_empty(), "{:?}", s.destroyed);
                    assert_eq!(
                        s.level().block_state(base),
                        Some(s.state(PISTON_EAST_EXTENDED))
                    );
                    assert_eq!(s.level().block_state([1, 64, 0]), Some(s.state(HEAD_EAST)));
                    assert_eq!(s.level().block_state([-1, 64, 0]), Some(s.state(OCC_EAST)));
                });
            },
        );
    }
}
