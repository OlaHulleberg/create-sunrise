//! Train doors at stations (`SlidingDoorMovementBehaviour` on a carriage, the station's
//! `DoorControlBehaviour`): while a train stands still at a station, the sliding doors on its
//! carriages facing a way the station's door control lets open (all, one side, or none) open,
//! as does a door in the world right in front of one; they close when it leaves. The mode is the
//! station's block entity data (`DoorControl`, Create's key), set from its screen. Doors are
//! looked at every 4 ticks, not every tick as Create's movement behaviour does.
//!
//! A door is moved only as that answer changes (`shouldUpdate`), so one a player opened or closed
//! by hand stays until its train next stops or leaves. Doors that contraption controls turned
//! off are to be closed. A door that changed slides its panel on the clients (`decor::doors`).

use super::super::server::{ServerLevel, update_all};
use super::super::world::with_world;
use crate::platform::{Compound, LevelRef, ServerHost, Tag};
use create_engine::kinetics::{Axis, Dir};
use create_engine::network::Place;
use std::cell::RefCell;
use std::collections::HashMap;

/// What each sliding door of a structure, by its offset, was last asked to be
/// (`SlidingDoorMovementBehaviour`'s `Open`: true for open).
#[derive(Debug, Default)]
pub(crate) struct Asked(HashMap<[i32; 3], bool>);

impl Asked {
    /// `shouldUpdate`: the door at `at` is asked to be `open`; whether it was not asked that before.
    pub(crate) fn ask(&mut self, at: [i32; 3], open: bool) -> bool {
        self.0.insert(at, open) != Some(open)
    }

    /// Each door's offset, and 1 for open.
    pub(crate) fn to_nbt(&self) -> Tag {
        let mut doors: Vec<_> = self.0.iter().collect();
        doors.sort_unstable();
        let row = |(at, open): (&[i32; 3], &bool)| [at[0], at[1], at[2], i32::from(*open)];
        Tag::IntArray(doors.into_iter().flat_map(row).collect())
    }

    /// What [`Asked::to_nbt`] saved.
    pub(crate) fn from_nbt(saved: Option<&Tag>) -> Option<Asked> {
        let Some(Tag::IntArray(v)) = saved else {
            return None;
        };
        let doors = v.as_chunks::<4>().0.iter();
        Some(Asked(
            doors
                .map(|&[x, y, z, open]| ([x, y, z], open != 0))
                .collect(),
        ))
    }
}

thread_local! {
    /// What the doors of each carriage, by its key, were asked; saved with the train's cargo.
    static ASKED: RefCell<HashMap<[i32; 3], Asked>> = RefCell::new(HashMap::new());
}

/// What the doors of the carriages `gone` names were asked is forgotten.
pub(super) fn forget(gone: impl Fn([i32; 3]) -> bool) {
    ASKED.with_borrow_mut(|m| m.retain(|k, _| !gone(*k)));
}

/// Whether the door at `at` of carriage `key`, asked to be `open`, was not asked that before.
fn asked(key: [i32; 3], at: [i32; 3], open: bool) -> bool {
    ASKED.with_borrow_mut(|m| m.entry(key).or_default().ask(at, open))
}

/// What carriage `key`'s doors were last asked.
pub(super) fn to_nbt(key: [i32; 3]) -> Option<Tag> {
    ASKED.with_borrow(|m| m.get(&key).map(Asked::to_nbt))
}

/// What [`to_nbt`] saved.
pub(super) fn from_nbt(key: [i32; 3], saved: Option<&Tag>) {
    if let Some(doors) = Asked::from_nbt(saved) {
        ASKED.with_borrow_mut(|m| m.insert(key, doors));
    }
}

/// `DoorControlBehaviour`'s data key.
pub const KEY: &str = "DoorControl";

/// `DoorControl`'s ids in order (`ALL, NORTH, EAST, SOUTH, WEST, NONE`).
pub const MODES: [&str; 6] = ["all", "north", "east", "south", "west", "none"];

/// The station's door control (0: all).
pub fn mode(lv: &ServerLevel<'_>, pos: [i32; 3]) -> u8 {
    mode_in(&*lv.host, lv.level, pos)
}

/// The door control of the station at `pos` of `level`.
fn mode_in(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> u8 {
    let Some(e) = host.block_entity(level, pos) else {
        return 0;
    };
    match e.data(host).and_then(|d| d.get(&KEY.into()).cloned()) {
        Some(Tag::Int(m)) => m.rem_euclid(MODES.len() as i32) as u8,
        _ => 0,
    }
}

/// The station's door control set (`StationEditPacket`'s `doorControl`).
pub fn set_mode(lv: &mut ServerLevel<'_>, pos: [i32; 3], mode: u8) {
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let data = Compound::from([(KEY.into(), Tag::Int(i32::from(mode) % MODES.len() as i32))]);
    let _ = e.merge_data(&mut *lv.host, data);
}

/// `DoorControl.matches` of a door facing `d`.
fn matches(mode: u8, d: Dir) -> bool {
    create_engine::lifts::door_control_matches(mode, d)
}

pub fn is_sliding_door(name: &str) -> bool {
    matches!(
        name,
        "create:andesite_door"
            | "create:brass_door"
            | "create:copper_door"
            | "create:train_door"
            | "create:framed_glass_door"
    ) || crate::glue::contraptions::addon::is_door(name)
}

fn dir_named(name: &str) -> Option<Dir> {
    Dir::ALL
        .into_iter()
        .find(|d| super::super::kinetics::dir_name(*d) == name)
}

/// A door to open or close: its carriage's key, its block's offset, its state now, where it
/// stands in the world, the way it faces there and whether it opens.
type Change = ([i32; 3], [i32; 3], u32, [i32; 3], Dir, bool);

/// Each standing train's doors follow its station's door control; moving trains' close.
pub fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let host = &*lv.host;
    // Each train: its id, the station it stands still at, and each carriage's doors (offset,
    // state, open now, turned off, local facing) with the carriage's centre, turn and pivot.
    type CarDoors = (
        usize,
        Vec<([i32; 3], u32, bool, bool, Dir)>,
        [f64; 3],
        i32,
        [f64; 3],
    );
    let trains: Vec<(u32, Option<Place>, Vec<CarDoors>)> = with_world(|w| {
        let r = &w.railway;
        r.present_in(dim)
            .filter_map(|t| {
                let cars: Vec<CarDoors> = t
                    .cars
                    .iter()
                    .enumerate()
                    .filter_map(|(c, car)| {
                        let doors: Vec<([i32; 3], u32, bool, bool, Dir)> = car
                            .iter()
                            .filter_map(|(o, s)| {
                                let st = super::car_state(*s)?;
                                let (name, props) = super::state_parts(host, st)?;
                                if !is_sliding_door(&name) {
                                    return None;
                                }
                                let prop = |k: &str| {
                                    props.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
                                };
                                let facing = prop("facing").and_then(dir_named)?;
                                let off =
                                    super::cargo::is_disabled(super::cargo_key(t.id, c), &name);
                                Some((*o, *s, prop("open") == Some("true"), off, facing))
                            })
                            .collect();
                        if doors.is_empty() {
                            return None;
                        }
                        // `contraption.bounds.getCenter()`.
                        let mut lo = [f64::MAX; 3];
                        let mut hi = [f64::MIN; 3];
                        for (o, _) in car {
                            for i in 0..3 {
                                lo[i] = lo[i].min(f64::from(o[i]));
                                hi[i] = hi[i].max(f64::from(o[i]) + 1.0);
                            }
                        }
                        let centre = [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.0);
                        let (pivot, front) = t.train.level_pose(&r.net.graph, c, dim, t.heading)?;
                        let (yaw, _) = create_engine::trains::yaw_pitch(front, t.heading);
                        let quarter = ((yaw / 90.0).round() as i32 * 90).rem_euclid(360);
                        Some((c, doors, centre, quarter, pivot))
                    })
                    .collect();
                if cars.is_empty() {
                    return None;
                }
                // `canOpen`: standing still (`motion < 1/128`) at a station.
                let still = t.train.running_speed().abs() < 1.0 / 128.0;
                Some((t.id, t.train.current_station().filter(|_| still), cars))
            })
            .collect()
    })
    .unwrap_or_default();
    let mut changes: Vec<Change> = Vec::new();
    for (id, station, cars) in trains {
        // The station's block entity is in the station's own level.
        let mode = station.and_then(|p| {
            let level = crate::glue::world::level_id(p.dim).and_then(|id| lv.host.level(&id))?;
            Some(mode_in(&*lv.host, level, p.pos))
        });
        for (c, doors, centre, quarter, pivot) in cars {
            let key = super::cargo_key(id, c);
            for (o, s, open, off, facing) in doors {
                // `getDoorFacing`: the positive way along its axis, turned outward from the
                // carriage's centre, then turned with the carriage.
                let axis = facing.axis();
                let mut local = match axis {
                    Axis::X => Dir::East,
                    Axis::Z => Dir::South,
                    Axis::Y => Dir::Up,
                };
                let f = facing.offset();
                let at = [0, 1, 2].map(|i| f64::from(o[i]) + 0.5 - f64::from(f[i]) * 0.45);
                let k = match axis {
                    Axis::X => 0,
                    Axis::Y => 1,
                    Axis::Z => 2,
                };
                if at[k] - centre[k] < 0.0 {
                    local = local.opposite();
                }
                let turned = create_engine::contraption::rotate(local.offset(), quarter, Axis::Y);
                let Some(world) = Dir::ALL.into_iter().find(|d| d.offset() == turned) else {
                    continue;
                };
                let should = !off && mode.is_some_and(|m| matches(m, world));
                if !asked(key, o, should) {
                    continue;
                }
                super::railway_data::mark_unsaved();
                if should == open {
                    continue;
                }
                let r = create_engine::contraption::rotate([o[0], 0, o[2]], quarter, Axis::Y);
                let block = [
                    (pivot[0] + f64::from(r[0])).floor() as i32,
                    (pivot[1] + f64::from(o[1]) + 1.0).round() as i32,
                    (pivot[2] + f64::from(r[2])).floor() as i32,
                ];
                changes.push((key, o, s, block, world, should));
            }
        }
    }
    if changes.is_empty() {
        return;
    }
    for (key, o, s, block, world, open) in changes {
        let Some(st) = super::car_state(s) else {
            continue;
        };
        let (o_, v) = if open {
            ("true", "false")
        } else {
            ("false", "true")
        };
        let Some(next) = super::with_props(&*lv.host, st, &[("open", o_)]) else {
            continue;
        };
        // Another mod's door may have no `visible`.
        let next = super::with_props(&*lv.host, next, &[("visible", v)]).unwrap_or(next);
        super::set_carriage_states(lv, key, &[(o, next)]);
        // A door in the world in front of it, along the same axis, opens and closes with it.
        let f = world.offset();
        let front = [block[0] + f[0], block[1] + f[1], block[2] + f[2]];
        if let Some(name) = lv.block_name(front)
            && name.ends_with("_door")
            && let Some(state) = lv.block_state(front)
            && super::property(&*lv.host, state, "facing")
                .and_then(|n| dir_named(&n))
                .is_some_and(|d| d.axis() == world.axis())
            && super::property(&*lv.host, state, "open").is_some()
        {
            lv.set_property(
                front,
                "open",
                if open { "true" } else { "false" },
                update_all(),
            );
        }
        if open {
            let p = [0, 1, 2].map(|i| f64::from(block[i]) + 0.5);
            lv.level.play_sound(
                &mut *lv.host,
                "minecraft:block.iron_door.open",
                p,
                crate::platform::SoundSource::Blocks,
                0.125,
                1.0,
                None,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `shouldUpdate`: a door is moved as its answer changes, so a player's click on it stays;
    /// what it was asked is kept by a save.
    #[test]
    fn a_train_s_save_keeps_what_its_doors_were_asked() {
        use crate::glue::trains::cargo;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        isolated_assembly(
            "glue::trains::doors::tests::a_train_s_save_keeps_what_its_doors_were_asked",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let at = [0, 1, 0];
                    asked(cargo::key(3, 1), at, true);
                    let saved = cargo::to_nbt(&lv, 3, 2);
                    forget(|_| true);
                    cargo::from_nbt(&lv, 5, saved.as_ref());
                    assert!(!asked(cargo::key(5, 1), at, true));
                });
            },
        );
    }

    #[test]
    fn an_addons_sliding_door_without_visible_closes_away_from_a_station() {
        use crate::glue::trains::riding::tests::one_car_train;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        const SHUT: &str = "example:sliding[facing=west,open=false]";
        const AJAR: &str = "example:sliding[facing=west,open=true]";
        isolated_assembly(
            "glue::trains::doors::tests::an_addons_sliding_door_without_visible_closes_away_from_a_station",
            || {
                let states = [(SHUT, 0), (AJAR, 1)];
                let (mut s, mut world) = TestServer::with_extra_states(&[], &states, |r| {
                    r.block_key("example:sliding");
                    crate::api::contraptions::register_sliding_door(r, "example:sliding").unwrap();
                });
                assert!(is_sliding_door("example:sliding") && !is_sliding_door("example:plain"));
                let [shut, ajar] = [SHUT, AJAR].map(|n| super::super::car_id(s.state(n)));
                one_car_train(&mut world);
                with_test_world(world, || {
                    with_world(|w| w.railway.trains[0].cars[0].push(([0, 1, 0], ajar)));
                    tick(&mut s.level());
                    let car = with_world(|w| w.railway.trains[0].cars[0].clone()).unwrap();
                    assert_eq!(car.last(), Some(&([0, 1, 0], shut)));
                });
            },
        );
    }

    #[test]
    fn a_door_is_only_moved_as_its_answer_changes() {
        let (car, other) = ([i32::MIN, 3, 0], [i32::MIN, 3, 1]);
        let (a, b) = ([0, 1, 0], [2, 1, 0]);
        assert!(asked(car, a, false), "never asked");
        assert!(!asked(car, a, false));
        assert!(asked(car, a, true));
        assert!(asked(car, b, false) && asked(other, a, true));
        let saved = to_nbt(car).unwrap();
        forget(|k| k == car);
        assert_eq!(to_nbt(car), None);
        assert!(!asked(other, a, true), "another carriage's stay");
        from_nbt(car, Some(&saved));
        assert!(!asked(car, a, true) && !asked(car, b, false));
        assert_eq!(to_nbt(car), Some(saved));
        forget(|_| true);
    }
}
