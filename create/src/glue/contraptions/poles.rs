//! Addon encased piston extension poles (`create::api::blocks::register_encased_pole`):
//! sleeves with six-way `facing` and boolean `empty` whose casing stays in place while the pole
//! moves, and refills when a returning pole lands on an empty aligned sleeve.

use super::{create_info, dir_name, dir_of};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{
    BlockKey, BlockState, BlockStates, Host, HostBlockStates, LevelHost, Registrar,
};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::piston::PoleCell;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Another mod's registered encased pole, and whether it is active in the open world (`check`).
struct Pole {
    id: String,
    block: BlockKey,
    active: bool,
}

static ENCASED_POLES: RwLock<Vec<Pole>> = RwLock::new(Vec::new());
static ANY_ENCASED_POLE: AtomicBool = AtomicBool::new(false);

pub(crate) struct PoleTaken;

fn any(found: impl Fn(&Pole) -> bool) -> bool {
    ANY_ENCASED_POLE.load(Ordering::Relaxed)
        && ENCASED_POLES
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(found)
}

/// Whether `block` was registered as an encased pole (active or not).
pub(crate) fn is_registered(block: &str) -> bool {
    any(|p| p.id == block)
}

pub(crate) fn add(r: &mut dyn Registrar, id: &str) -> Result<(), PoleTaken> {
    let mut list = ENCASED_POLES.write().unwrap_or_else(|e| e.into_inner());
    if list.iter().any(|p| p.id == id) {
        return Err(PoleTaken);
    }
    let block = r.block_key(id);
    r.block_part(block, super::bearings::PistonPart);
    list.push(Pole {
        id: id.to_owned(),
        block,
        active: true,
    });
    ANY_ENCASED_POLE.store(true, Ordering::Relaxed);
    Ok(())
}

/// Checks each registered encased pole when a world opens: its block must have all six `facing`
/// values and both `empty` values. One that fails is off in this world (it acts as an ordinary
/// block) and the game's log says why.
pub(super) fn check(host: &dyn Host) {
    let mut list = ENCASED_POLES.write().unwrap_or_else(|e| e.into_inner());
    for pole in list.iter_mut() {
        let missing = ["false", "true"].into_iter().find_map(|empty| {
            Dir::ALL.into_iter().find_map(|facing| {
                let text = format!("{}[empty={empty},facing={}]", pole.id, dir_name(facing));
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

/// The axis of the encased pole `state` is in the open world, and whether its sleeve is empty.
fn sleeve(states: &BlockStates<'_>, state: BlockState) -> Option<(Axis, bool)> {
    if !any(|p| p.active && p.block == state.block()) {
        return None;
    }
    let facing = dir_of(state.property(states, "facing").ok()??)?;
    let empty = state.property(states, "empty").ok()?? == "true";
    Some((facing.axis(), empty))
}

/// The axis of the encased pole `state` is, whether or not its sleeve holds its pole
/// (`MechanicalPistonBlock.isExtensionPole`).
pub(super) fn encased_axis(host: &dyn Host, state: BlockState) -> Option<Axis> {
    sleeve(&host.block_states(), state).map(|(axis, _)| axis)
}

/// What Create's `state` is in a piston's line.
pub(super) fn line_cell(state: u32) -> PoleCell {
    match create_info(state).map(|(b, i)| (b, i.facing)) {
        Some((Block::PistonExtensionPole, Some(f))) => PoleCell::Pole(f.axis()),
        Some((Block::MechanicalPistonHead, Some(f))) => PoleCell::Head(f),
        Some((Block::MechanicalPiston | Block::StickyMechanicalPiston, Some(f))) => {
            PoleCell::Piston(f)
        }
        _ => PoleCell::Other,
    }
}

/// What the block at `pos` is in a piston's line.
pub(super) fn pole_cell(lv: &ServerLevel<'_>, pos: [i32; 3]) -> PoleCell {
    let Some(state) = lv.block_state(pos) else {
        return PoleCell::Other;
    };
    match sleeve(&lv.host.block_states(), state) {
        Some((axis, empty)) => PoleCell::EncasedPole { axis, empty },
        None => line_cell(super::num(state)),
    }
}

/// A block was written at `pos`: an encased pole placed behind a piston counts as a pole placed
/// there.
pub(crate) fn changed(level: &dyn LevelHost, dim: usize, pos: [i32; 3], new: BlockState) {
    if let Some((axis, false)) = sleeve(&level.block_states(), new) {
        with_world(|w| w.pole_placed(dim, pos, axis));
    }
}

/// Whether `state` is Create's stock piston extension pole along `axis`.
pub(super) fn is_stock_pole_aligned(state: u32, axis: Axis) -> bool {
    line_cell(state) == PoleCell::Pole(axis)
}

fn toggled_sleeve(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    axis: Axis,
    was_empty: bool,
) -> Option<BlockState> {
    let state = lv.block_state(pos)?;
    let states = lv.host.block_states();
    if sleeve(&states, state)? != (axis, was_empty) {
        return None;
    }
    let empty = if was_empty { "false" } else { "true" };
    state.with(&states, "empty", empty).ok()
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

                    let part = |s: &mut TestServer| {
                        crate::glue::contraptions::found(&s.level(), pos).and_then(|f| f.part)
                    };
                    let pole = create_engine::contraption::Part::Pole(Axis::X);
                    assert_eq!(part(&mut s), Some(pole));

                    s.place(pos, EMPTY);
                    assert_eq!(part(&mut s), Some(pole));
                    assert!(pole_cell(&s.level(), pos).is_empty_sleeve(Axis::X));
                    assert!(!pole_cell(&s.level(), pos).is_empty_sleeve(Axis::Y));
                    assert_eq!(
                        refill_sleeve_state(&s.level(), pos, Axis::X),
                        Some(s.state(FULL))
                    );

                    s.place(pos, UP_EMPTY);
                    assert!(!pole_cell(&s.level(), pos).is_empty_sleeve(Axis::X));
                    assert!(pole_cell(&s.level(), pos).is_empty_sleeve(Axis::Y));
                });
            },
        );
    }

    const OCC_EAST: &str = "mymod:brass_encased_pole[empty=false,facing=east]";
    const EMPTY_EAST: &str = "mymod:brass_encased_pole[empty=true,facing=east]";

    fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        if s.level().block_state(pos) != Some(state) {
            assert!(
                s.level()
                    .set_state(pos, state, crate::glue::server::update_all())
            );
        }
    }

    fn is_active(block: &str) -> bool {
        any(|p| p.active && p.id == block)
    }

    fn tick_piston(s: &mut TestServer) {
        use crate::glue::subsystem::Subsystem as _;
        crate::glue::contraptions::put_back_removed(&mut s.level());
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

    /// An empty sleeve lets only the piston's own poles through: its head, a pushed block, a pole it
    /// carries and any load of a gantry stop at it.
    #[test]
    fn an_empty_sleeve_lets_only_the_pistons_own_poles_through() {
        isolated_assembly(
            "glue::contraptions::poles::tests::an_empty_sleeve_lets_only_the_pistons_own_poles_through",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(OCC_EAST, 0), (EMPTY_EAST, 1)], |r| {
                        poles::clear();
                        register_encased_pole(r, "mymod:brass_encased_pole").unwrap();
                    });
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{HEAD_EAST, POLE_EAST, STONE};
                    let num = crate::glue::contraptions::num;
                    let pole = num(s.state(POLE_EAST));
                    let head = num(s.state(HEAD_EAST));
                    let stone = num(s.state(STONE));
                    let piston = [0, 64, 0];
                    // A piston facing east with two poles, one block out: its head in the cell of
                    // the anchor. The sleeve stands in the cell the checked block enters.
                    let line = [([-1, 0, 0], head), ([-2, 0, 0], pole), ([-3, 0, 0], pole)];
                    let cases = [
                        ("its pole going back", None, 16.0, [-2, 64, 0], false),
                        ("its head", None, -16.0, [2, 64, 0], true),
                        ("a stone", Some(stone), -16.0, [3, 64, 0], true),
                        ("a pole it carries", Some(pole), -16.0, [3, 64, 0], true),
                        ("its head going back", None, 16.0, [0, 64, 0], true),
                    ];
                    for (what, load, rpm, sleeve, stops) in cases {
                        place(&mut s, sleeve, EMPTY_EAST);
                        let blocks = line.into_iter().chain(load.map(|l| ([0, 0, 0], l)));
                        with_world(|w| {
                            w.dims[0].pistons.insert(
                                piston,
                                create_engine::world::Moving {
                                    anchor: [1, 64, 0],
                                    blocks: blocks.collect(),
                                    offset: 1.0,
                                    range: 2,
                                    facing: Some(Dir::East),
                                    ..Default::default()
                                },
                            );
                        });
                        let met = super::super::bearings::piston_collides(
                            &s.level(),
                            piston,
                            Dir::East,
                            rpm,
                        );
                        assert_eq!(met, stops, "{what}");
                        place(&mut s, sleeve, crate::glue::trains::test_server::AIR);
                    }
                    with_world(|w| w.dims[0].pistons.clear());

                    place(&mut s, [1, 64, 0], EMPTY_EAST);
                    for load in [pole, stone] {
                        let blocks = vec![([0, 0, 0], load)];
                        assert!(super::super::collides_at_start(
                            &s.level(),
                            [0, 64, 0],
                            Dir::East,
                            &blocks
                        ));
                        let gantry = create_engine::gantry::Moving {
                            start: [0, 64, 0],
                            nth: 1,
                            carriage_facing: Dir::Up,
                            shaft_facing: Dir::East,
                            offset: 0.0,
                            per_tick: None,
                            axis_motion: 0.0,
                            blocks,
                            carried: Default::default(),
                            limit: None,
                        };
                        assert!(super::super::bearings::gantry_collides(
                            &s.level(),
                            &gantry,
                            0.03125
                        ));
                    }
                });
            },
        );
    }

    /// A piston with an occupied sleeve in front of it goes back until its head, with what a
    /// sticky one pulls, meets the sleeve, and out again: nothing lands in the sleeve.
    #[test]
    fn a_head_going_back_stops_at_a_sleeve_in_front() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_head_going_back_stops_at_a_sleeve_in_front",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{AIR, MOTOR_UP, POLE_EAST, STONE};
                    crate::glue::world::note_level(s.level().level, 0);
                    let motor = [0, 63, 0];
                    place(&mut s, motor, MOTOR_UP);
                    place(&mut s, [0, 64, 0], STICKY_EXTENDED);
                    let out = [OCC_EAST, POLE_EAST, STICKY_HEAD, STONE];
                    let back = [OCC_EAST, STICKY_HEAD, STONE, AIR];
                    for (x, name) in (1..).zip(out) {
                        place(&mut s, [x, 64, 0], name);
                    }
                    s.destroyed.clear();
                    for (rpm, line, behind) in [(16, back, POLE_EAST), (-16, out, AIR)] {
                        walk_piston(&mut s, motor, rpm);
                        for _ in 0..200 {
                            tick_piston(&mut s);
                        }
                        assert_eq!(with_world(|w| w.dims[0].pistons.is_empty()), Some(true));
                        for (x, name) in
                            (-1..).zip([behind, STICKY_EXTENDED].into_iter().chain(line))
                        {
                            assert_eq!(
                                s.level().block_state([x, 64, 0]),
                                Some(s.state(name)),
                                "at {x} after {rpm}"
                            );
                        }
                    }
                    assert!(s.destroyed.is_empty(), "{:?}", s.destroyed);

                    // Its head against the sleeve, it doesn't start.
                    place(&mut s, [3, 64, 0], AIR);
                    place(&mut s, [4, 64, 0], AIR);
                    place(&mut s, [2, 64, 0], STICKY_HEAD);
                    walk_piston(&mut s, motor, 16);
                    assert_eq!(with_world(|w| w.dims[0].pistons.is_empty()), Some(true));
                    assert_eq!(s.level().block_state([1, 64, 0]), Some(s.state(OCC_EAST)));
                });
            },
        );
    }

    /// A filled sleeve put behind a piston clears its "no poles" message as a pole does; an empty
    /// one and one across don't.
    #[test]
    fn a_filled_sleeve_behind_a_piston_clears_its_message() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_filled_sleeve_behind_a_piston_clears_its_message",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    place(
                        &mut s,
                        [1, 64, 0],
                        crate::glue::trains::test_server::PISTON_EAST,
                    );
                    let clears = |s: &mut TestServer, pos, name| {
                        let state = s.state(name);
                        changed(&s.level_view(), 0, pos, state);
                        with_world(|w| std::mem::take(&mut w.dims[0].piston_exception_clears))
                    };
                    assert_eq!(clears(&mut s, [0, 64, 0], OCC_EAST), Some(vec![[1, 64, 0]]));
                    assert_eq!(clears(&mut s, [0, 64, 0], EMPTY_EAST), Some(vec![]));
                    assert_eq!(
                        clears(&mut s, [2, 64, 0], OCC_EAST),
                        Some(vec![]),
                        "in front"
                    );
                    assert_eq!(clears(&mut s, [1, 63, 0], OCC_EAST), Some(vec![]), "beside");
                });
            },
        );
    }

    /// A piston removed while it moves puts its structure back and its line breaks with drops;
    /// only what it carried stays. What was written meanwhile stays as written.
    #[test]
    fn a_piston_removed_as_it_moves_takes_its_line_with_it() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_piston_removed_as_it_moves_takes_its_line_with_it",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        AIR, MOTOR_UP, PISTON_EAST, POLE_EAST, STONE,
                    };
                    crate::glue::world::note_level(s.level().level, 0);
                    for written in [false, true] {
                        let (motor, piston) = ([0, 63, 0], [0, 64, 0]);
                        place(&mut s, motor, MOTOR_UP);
                        place(&mut s, [-1, 64, 0], OCC_EAST);
                        place(&mut s, [-2, 64, 0], POLE_EAST);
                        place(&mut s, [-3, 64, 0], POLE_EAST);
                        place(&mut s, piston, PISTON_EAST);
                        place(&mut s, [1, 64, 0], STONE);
                        walk_piston(&mut s, motor, -16);
                        let offset = || with_world(|w| w.dims[0].pistons[&piston].offset).unwrap();
                        while offset() < 1.1 {
                            tick_piston(&mut s);
                        }
                        s.destroyed.clear();
                        place(&mut s, piston, AIR);
                        let wrote = |s: &mut TestServer, p: [i32; 3], name| {
                            place(s, p, name);
                            with_world(|w| w.removed_anchor_written(0, p));
                        };
                        if written {
                            wrote(&mut s, [-2, 64, 0], STONE);
                        }
                        tick_piston(&mut s);
                        // One block out: the head at 1, a pole in the sleeve at -1 and one at -2.
                        let mut broken = vec![([1, 64, 0], true), ([-1, 64, 0], true)];
                        if !written {
                            broken.push(([-2, 64, 0], true));
                        }
                        assert_eq!(s.destroyed, broken);
                        let left = if written { STONE } else { AIR };
                        assert_eq!(s.level().block_state([-2, 64, 0]), Some(s.state(left)));
                        assert_eq!(s.level().block_state([2, 64, 0]), Some(s.state(STONE)));
                        for x in -3..=2 {
                            place(&mut s, [x, 64, 0], AIR);
                        }
                    }
                });
            },
        );
    }

    /// Create's pistons, head and pole each have the part that breaks the rest of their line once
    /// a player's break is allowed.
    #[test]
    fn create_blocks_of_a_line_have_the_break_part() {
        isolated_assembly(
            "glue::contraptions::poles::tests::create_blocks_of_a_line_have_the_break_part",
            || {
                let _create = full_create_with_pole();
                for block in [
                    Block::MechanicalPiston,
                    Block::StickyMechanicalPiston,
                    Block::MechanicalPistonHead,
                    Block::PistonExtensionPole,
                ] {
                    let parts =
                        crate::glue::states::recorded::<super::super::bearings::PistonPart>(block);
                    let hooks = parts.iter().flat_map(|p| p.block_subscribed());
                    let breaks = hooks.flatten().filter(|hook| {
                        matches!(hook, crate::platform::HookId::OnDestroyedByPlayer)
                    });
                    assert_eq!(breaks.count(), 1, "{block:?}");
                }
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

    const STICKY_HEAD: &str = "create:mechanical_piston_head[facing=east,type=sticky]";

    /// A break as the game does it: the `break_block` hooks first, then, only when the break was
    /// allowed, what `on_destroyed_by_player` runs. The fixture has no block definitions for the
    /// game's own dispatch; [`create_blocks_of_a_line_have_the_break_part`] covers it.
    fn break_at(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        let (mut exp, mut cancelled) = (None, false);
        crate::platform::dispatch_break_block(s, pos, state, &mut exp, &mut cancelled);
        assert!(!cancelled);
        super::super::bearings::broken(s, PLAYER, pos);
    }

    fn create_with_pole_addon(
        cancel_breaks: bool,
    ) -> (TestServer, create_engine::world::CreateWorld) {
        let extra = [
            (OCC_EAST, 0),
            (EMPTY_EAST, 1),
            (STICKY_EXTENDED, 0),
            (STICKY_HEAD, 1),
        ];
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

    /// A deployer's break takes the rest of the line as a player's does: its fake player is only
    /// found as the one acting.
    #[test]
    fn a_deployer_breaking_a_pole_takes_the_line_with_it() {
        isolated_assembly(
            "glue::contraptions::poles::tests::a_deployer_breaking_a_pole_takes_the_line_with_it",
            || {
                let (mut s, world) = full_create_with_pole();
                with_test_world(world, || {
                    use crate::glue::trains::test_server::{
                        HEAD_EAST, PISTON_EAST, PISTON_EAST_EXTENDED, POLE_EAST,
                    };
                    const FAKE: u128 = 9;
                    crate::glue::world::note_level(s.level().level, 0);
                    let lv = s.level();
                    lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
                    s.act(FAKE, None);
                    place(&mut s, [0, 64, 0], PISTON_EAST_EXTENDED);
                    place(&mut s, [1, 64, 0], POLE_EAST);
                    place(&mut s, [2, 64, 0], HEAD_EAST);
                    s.destroyed.clear();
                    super::super::bearings::broken(&mut s, FAKE, [1, 64, 0]);
                    assert_eq!(s.destroyed, [([2, 64, 0], true)]);
                    assert_eq!(
                        s.level().block_state([0, 64, 0]),
                        Some(s.state(PISTON_EAST))
                    );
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
