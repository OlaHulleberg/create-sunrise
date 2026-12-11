//! Who runs a train's schedule: a conductor, a mob sitting on a carriage seat behind train
//! controls (`CarriageContraption.conductorSeats`), handed a schedule by a click
//! (`ScheduleItem.handScheduleTo`, `ScheduleItemEntityInteraction`); or a station holding a
//! schedule (`StationBlockEntity.applyAutoSchedule`): one dropped on it, given to each train
//! that arrives there, taken back by a click. A blaze burner holding a blaze beside controls
//! conducts too (`CarriageContraption.blockConductors`). Create's train status messages
//! (`TrainStatus.missingConductor`) are not shown: the port keeps no train owner to send them
//! to.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::schedule_screen::{schedule_of, with_schedule};
use crate::glue::items;
use crate::glue::names::Named as _;
use crate::platform::{
    EntityInteractEvent, EntityRef, Hand, InteractionResult, PlayerRef, ServerHost, SoundSource,
    Text,
};
use create_engine::network::Place;
use create_engine::schedule::{Runtime, Schedule};
use create_engine::trains::TrainOnTrack;

/// A sound at the player (`AllSoundEvents.CONFIRM` / `DENY`, `playOnServer`).
fn sound_at(host: &mut dyn ServerHost, player: PlayerRef, id: &str, volume: f32, pitch: f32) {
    let Some(level) = player.level(&*host) else {
        return;
    };
    if let Some(at) = player.entity().position(&*host) {
        level.play_sound(host, id, at, SoundSource::Players, volume, pitch, None);
    }
}

fn say(host: &mut dyn ServerHost, player: PlayerRef, key: &str) {
    super::action_bar(host, player, Text::translate(key, Vec::new()));
}

/// `ScheduleRuntime.setSchedule`: the train runs `schedule` from its saved progress; a station's
/// is an auto-schedule.
pub fn set_schedule(train: u32, schedule: Schedule, auto: bool) -> bool {
    with_world(|w| {
        let r = &mut w.railway;
        let t = r.trains.iter_mut().find(|t| t.id == train)?;
        t.runtime = Runtime::for_schedule(&schedule, auto);
        t.train.nav = None;
        t.schedule = Some(schedule);
        Some(())
    })
    .flatten()
    .map(|()| super::railway_data::mark_unsaved())
    .is_some()
}

/// `ScheduleRuntime.returnSchedule`: the train's schedule taken off it (`discardSchedule`),
/// with its progress; None for an auto-schedule, which is not given back.
pub fn take_schedule(train: u32) -> Option<Option<Schedule>> {
    with_world(|w| {
        let r = &mut w.railway;
        let t = r.trains.iter_mut().find(|t| t.id == train)?;
        let mut s = t.schedule.take()?;
        s.saved_progress = t.runtime.current;
        let auto = t.runtime.auto;
        t.runtime = Runtime::new();
        t.runtime.paused = true;
        t.train.nav = None;
        super::railway_data::mark_unsaved();
        Some((!auto).then_some(s))
    })
    .flatten()
}

/// The ways a seat or block conductor at `local` can drive: train controls next to it along
/// the train, facing it (`CarriageContraption.inControl`). Index 0 is the train's front.
fn conductor_sides(
    host: &dyn crate::platform::Host,
    blocks: &[([i32; 3], u32)],
    heading: [i32; 2],
    local: [i32; 3],
) -> [bool; 2] {
    let controls = super::super::states::key(create_engine::Block::Controls);
    let axis = if heading[0] != 0 { 0 } else { 2 };
    let mut out = [false, false];
    for s in [1, -1] {
        let mut d = [0, 0, 0];
        d[axis] = s;
        let at = [local[0] + d[0], local[1], local[2] + d[2]];
        // The way back toward the seat (`direction.getOpposite()`), by its name.
        let back = match (axis, -s) {
            (0, 1) => "east",
            (0, _) => "west",
            (_, 1) => "south",
            _ => "north",
        };
        let in_control = blocks.iter().any(|(o, id)| {
            *o == at
                && super::car_state(*id).is_some_and(|st| {
                    st.block() == controls
                        && super::property(host, st, "facing").as_deref() == Some(back)
                })
        });
        if in_control {
            let h = if axis == 0 { heading[0] } else { heading[1] };
            out[usize::from(h * s < 0)] = true;
        }
    }
    out
}

/// `CarriageContraption.inControl` for the carriage seat at `local` of carriage `car`: train
/// controls next to it along the train, facing it.
fn conductor_seat(train: u32, car: usize, local: [i32; 3], host: &dyn ServerHost) -> bool {
    let found = with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == train)?;
        let blocks = t.cars.get(car)?.clone();
        Some((blocks, t.heading))
    })
    .flatten();
    let Some((blocks, heading)) = found else {
        return false;
    };
    conductor_sides(host, &blocks, heading, local)
        .into_iter()
        .any(|c| c)
}

/// The conductors a carriage's blocks give, per carriage: a blaze burner with a blaze beside
/// controls, on the side the controls face (`CarriageContraption.assemble` counts them once).
pub(super) fn block_conductors(
    host: &dyn crate::platform::Host,
    cars: &[Vec<([i32; 3], u32)>],
    heading: [i32; 2],
) -> Vec<[bool; 2]> {
    let Some(burner) = super::super::states::key_of(create_engine::Block::BlazeBurner) else {
        return vec![[false, false]; cars.len()];
    };
    cars.iter()
        .map(|car| {
            let mut flags = [false, false];
            for (at, state) in car {
                let lit = super::car_state(*state).is_some_and(|st| {
                    st.block() == burner
                        && super::property(host, st, "blaze").as_deref() != Some("none")
                });
                if lit {
                    let sides = conductor_sides(host, car, heading, *at);
                    flags[0] |= sides[0];
                    flags[1] |= sides[1];
                }
            }
            flags
        })
        .collect()
}

/// `Carriage.updateConductors` / `CarriageContraptionEntity.checkConductors`: the block
/// conductors counted at assembly or load, and non-player riders in conductor seats. Carriages
/// with passengers still to load keep the conductors saved with them.
pub fn refresh(host: &dyn ServerHost) {
    with_world(|w| {
        for t in &mut w.railway.trains {
            let TrainOnTrack {
                id,
                train,
                cars,
                heading,
                conductors,
                block_conductors: block,
                ..
            } = t;
            conductors.resize(cars.len(), [false, false]);
            // Trains made by tests or commands have none yet.
            if block.len() != cars.len() {
                *block = block_conductors(host, cars, *heading);
            }
            // A carriage whose saved passengers are still loading, or that is in two
            // levels, keeps what it saved (`updateConductors` returns early).
            let mut waiting = 0u64;
            super::riding::for_each_seat(*id, host, |car, _, _, waits| {
                if waits && usize::from(car) < 64 {
                    waiting |= 1 << car;
                }
            });
            for car in 0..cars.len() {
                let across = train.presence.get(car).is_some_and(|l| l.len() > 1);
                if across || waiting & (1 << car) != 0 {
                    continue;
                }
                conductors[car] = block[car];
            }
            super::riding::for_each_seat(*id, host, |car, local, mob, waits| {
                let car = usize::from(car);
                if !mob || waits {
                    return;
                }
                let Some(flags) = conductors.get_mut(car) else {
                    return;
                };
                let sides = conductor_sides(host, &cars[car], *heading, local);
                flags[0] |= sides[0];
                flags[1] |= sides[1];
            });
        }
    });
}

/// `ScheduleItemEntityInteraction`: a click on a mob sitting on a carriage seat. With a
/// schedule, it is handed to the train if the mob is its conductor (`handScheduleTo`); with an
/// empty hand, a train paused by its driver runs on, else its schedule comes back.
pub fn interact(
    host: &mut dyn ServerHost,
    event: &mut EntityInteractEvent<'_>,
) -> Option<InteractionResult> {
    let player = host.players().acting_player()?;
    let target: EntityRef = host.entity(event.entity as u32)?;
    let seat = super::riding::seat_of(&*host, target)?;
    let holding = event
        .stack
        .filter(|s| s.item().name(&*host) == "create:schedule")
        .cloned();
    let conductor = conductor_seat(seat.train, usize::from(seat.car), seat.local, &*host);
    let has_schedule = with_world(|w| {
        w.railway
            .trains
            .iter()
            .find(|t| t.id == seat.train)
            .map(|t| (t.schedule.is_some(), t.runtime.paused, t.runtime.completed))
    })
    .flatten()?;
    if let Some(stack) = holding {
        let schedule = schedule_of(&stack)?;
        if !conductor {
            say(host, player, "create.schedule.non_controlling_seat");
            sound_at(host, player, "create:deny", 1.0, 1.0);
            return Some(InteractionResult::SuccessServer);
        }
        if has_schedule.0 {
            sound_at(host, player, "create:deny", 1.0, 1.0);
            say(host, player, "create.schedule.remove_with_empty_hand");
            return Some(InteractionResult::SuccessServer);
        }
        if schedule.entries.is_empty() {
            sound_at(host, player, "create:deny", 1.0, 1.0);
            say(host, player, "create.schedule.no_stops");
            return Some(InteractionResult::SuccessServer);
        }
        if !items::shrink_held(host, player, event.hand, 1) {
            return Some(InteractionResult::SuccessServer);
        }
        set_schedule(seat.train, schedule, false);
        crate::glue::advancements::award(host, player, "conductor");
        sound_at(host, player, "create:confirm", 1.0, 1.0);
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some("green".to_owned());
        super::action_bar(
            host,
            player,
            Text::translate("create.schedule.applied_to_train", Vec::new()).with_style(style),
        );
        return Some(InteractionResult::SuccessServer);
    }
    if event.hand == Hand::Off || !has_schedule.0 || !conductor {
        return None;
    }
    let (_, paused, completed) = has_schedule;
    if paused && !completed {
        with_world(|w| {
            if let Some(t) = w.railway.trains.iter_mut().find(|t| t.id == seat.train) {
                t.runtime.paused = false;
            }
        });
        sound_at(host, player, "create:confirm", 1.0, 1.0);
        say(host, player, "create.schedule.continued");
        return Some(InteractionResult::SuccessServer);
    }
    if event.stack.is_some_and(|s| s.count() > 0) {
        sound_at(host, player, "create:deny", 1.0, 1.0);
        say(host, player, "create.schedule.remove_with_empty_hand");
        return Some(InteractionResult::SuccessServer);
    }
    let auto = with_world(|w| {
        w.railway
            .trains
            .iter()
            .find(|t| t.id == seat.train)
            .is_some_and(|t| t.runtime.auto)
    })
    .unwrap_or(false);
    give_back_schedule(host, player, seat.train);
    say(
        host,
        player,
        if auto {
            "create.schedule.auto_removed_from_train"
        } else {
            "create.schedule.removed_from_train"
        },
    );
    Some(InteractionResult::SuccessServer)
}

/// A schedule item holding `s` into `player`'s inventory (`placeItemBackInInventory`), with
/// `playItemPickup`'s sound.
pub fn give_schedule(host: &mut dyn ServerHost, player: PlayerRef, s: &Schedule) {
    if let Some(key) = crate::platform::Identifier::parse("create:schedule")
        .ok()
        .and_then(|i| host.item_key(&i))
    {
        let stack = with_schedule(&crate::platform::ItemStack::of(key), s);
        items::give_back(host, player, stack);
    }
    sound_at(host, player, "minecraft:entity.item.pickup", 0.2, 1.5);
}

static HAPPY_VILLAGER: std::sync::OnceLock<crate::platform::ParticleKey> =
    std::sync::OnceLock::new();
static END_ROD: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

pub fn register(r: &mut dyn crate::platform::Registrar) {
    let _ = HAPPY_VILLAGER.set(r.particle_key("minecraft:happy_villager"));
    let _ = END_ROD.set(r.particle_key("minecraft:end_rod"));
}

thread_local! {
    /// The stations a train stood at as of the last tick, by level (`trainPresent`).
    static PRESENT: std::cell::RefCell<std::collections::HashMap<usize, std::collections::HashSet<[i32; 3]>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

pub fn forget() {
    PRESENT.with_borrow_mut(std::collections::HashMap::clear);
}

/// `applyAutoSchedule`: the train standing at station `pos` runs the schedule it holds. With
/// `now`, whatever stood there; else only when it newly arrived (the level's tick).
pub fn apply_auto(dim: usize, pos: [i32; 3], now: bool) -> bool {
    let _ = now;
    let applied = with_world(|w| {
        let r = &mut w.railway;
        let place = Place { dim, pos };
        let s = r.auto_schedules.get(&place)?.clone();
        if s.entries.is_empty() {
            return None;
        }
        let id = r.present_train(place)?.id;
        let t = r.trains.iter_mut().find(|t| t.id == id)?;
        t.runtime = Runtime::for_schedule(&s, true);
        t.train.nav = None;
        t.schedule = Some(s);
        Some(())
    })
    .flatten();
    if applied.is_some() {
        super::railway_data::mark_unsaved();
        crate::glue::advancements::award_later(dim, pos, "conductor");
    }
    applied.is_some()
}

/// Each tick: a train newly standing at a station holding a schedule takes it (`newlyArrived`
/// in `StationBlockEntity.tick`), with its sound and particles.
pub fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let now: std::collections::HashSet<[i32; 3]> = with_world(|w| {
        let r = &w.railway;
        r.trains
            .iter()
            .filter_map(|t| t.train.current_station().filter(|p| p.dim == dim))
            .filter(|p| r.present_train(*p).is_some())
            .map(|p| p.pos)
            .collect()
    })
    .unwrap_or_default();
    let newly: Vec<[i32; 3]> = PRESENT.with_borrow_mut(|p| {
        let before = p.entry(dim).or_default();
        let newly = now.difference(before).copied().collect();
        *before = now;
        newly
    });
    for pos in newly {
        if !apply_auto(dim, pos, false) {
            continue;
        }
        let at = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + 1.0,
            f64::from(pos[2]) + 0.5,
        ];
        lv.level.play_sound(
            &mut *lv.host,
            "create:confirm",
            at,
            SoundSource::Blocks,
            1.0,
            1.0,
            None,
        );
        for (key, at, spread, speed, count) in [
            (&HAPPY_VILLAGER, at, [0.35, 0.05, 0.35], 1.0, 8),
            (
                &END_ROD,
                [at[0], at[1] + 0.25, at[2]],
                [0.05, 1.0, 0.05],
                0.005,
                10,
            ),
        ] {
            if let Some(&k) = key.get() {
                let options = crate::platform::ParticleOptions::simple(k);
                let _ = lv.level.send_particles(
                    &mut *lv.host,
                    &options,
                    None,
                    at,
                    spread,
                    speed,
                    count,
                );
            }
        }
    }
    // The schedules of stations taken away drop where they stood.
    let dropped =
        with_world(|w| std::mem::take(&mut w.railway.dropped_schedules)).unwrap_or_default();
    for (place, s) in dropped {
        drop_schedule(lv, place.pos, &s);
    }
}

/// A schedule item holding `s` dropped at block `pos` (`Containers.dropItemStack`).
pub fn drop_schedule(lv: &mut ServerLevel<'_>, pos: [i32; 3], s: &Schedule) {
    let Some(key) = crate::platform::Identifier::parse("create:schedule")
        .ok()
        .and_then(|i| lv.host.item_key(&i))
    else {
        return;
    };
    let stack = with_schedule(&crate::platform::ItemStack::of(key), s);
    let p = pos.map(|v| f64::from(v) + 0.5);
    let _ = lv
        .level
        .spawn_item(&mut *lv.host, p[0], p[1], p[2], stack, 10);
}

/// The train's schedule into `player`'s inventory (`placeItemBackInInventory`), with
/// `playItemPickup`'s sound; an auto-schedule is just dropped.
pub fn give_back_schedule(host: &mut dyn ServerHost, player: PlayerRef, train: u32) {
    let Some(taken) = take_schedule(train) else {
        return;
    };
    match taken {
        Some(s) => give_schedule(host, player, &s),
        None => sound_at(host, player, "minecraft:entity.item.pickup", 0.2, 1.5),
    }
}

/// `/create_debug railway`, for tests: the railway's stations and trains as they stand, with
/// each train's position, speed, conductors, schedule place and destination.
pub fn debug_command(
    host: &mut dyn ServerHost,
    event: &mut crate::glue::subsystem::CommandCall<'_>,
) -> crate::platform::Flow {
    let cmd = event.command;
    if cmd
        .literals
        .iter()
        .map(String::as_str)
        .ne(["create_debug", "railway"])
    {
        return crate::platform::Flow::Continue;
    }
    let mut lines = Vec::new();
    with_world(|w| {
        let r = &w.railway;
        let mut stations: Vec<_> = r.stations.iter().collect();
        stations.sort_by_key(|(p, _)| **p);
        for (p, name) in stations {
            lines.push(format!(
                "station {} {:?} \"{name}\" bound={}",
                p.dim,
                p.pos,
                r.net.bound.contains_key(p)
            ));
        }
        for t in &r.trains {
            let at = t.train.points.first().map(|p| p.at(&r.net.graph));
            let nav = t
                .train
                .nav
                .as_ref()
                .map(|n| (n.station.dim, n.station.pos, n.behind, n.distance));
            lines.push(format!(
                "train {} at {at:?} speed {:.3} conductors {:?} schedule {} paused {} current {} state {:?} station {:?} nav {nav:?}",
                t.id,
                t.train.speed,
                t.conductors,
                t.schedule.is_some(),
                t.runtime.paused,
                t.runtime.current,
                t.runtime.state,
                t.train.at_station.map(|p| (p.dim, p.pos)),
            ));
        }
    });
    if lines.is_empty() {
        lines.push("no railway".to_owned());
    }
    for line in lines {
        let _ = host
            .commands()
            .feedback(crate::platform::Text::literal(line), false);
    }
    crate::platform::Flow::Cancel
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::network::Place;
    use create_engine::track::TrackShape;
    use create_engine::trains::{Train, TrainOnTrack};

    #[test]
    fn a_burner_between_controls_drives_both_sides_on_an_x_or_z_track() {
        isolated_assembly(
            "glue::trains::conductor::tests::a_burner_between_controls_drives_both_sides_on_an_x_or_z_track",
            || {
                let (s, world) = TestServer::with_extra_states(
                    &[],
                    &[
                        (
                            "create:controls[facing=west,open=false,virtual=false,waterlogged=false]",
                            0,
                        ),
                        (
                            "create:controls[facing=east,open=false,virtual=false,waterlogged=false]",
                            1,
                        ),
                        (
                            "create:controls[facing=north,open=false,virtual=false,waterlogged=false]",
                            2,
                        ),
                        (
                            "create:controls[facing=south,open=false,virtual=false,waterlogged=false]",
                            3,
                        ),
                        ("create:blaze_burner[blaze=kindled,facing=north]", 0),
                    ],
                    |_| {},
                );
                let id = |text: &str| super::super::car_id(s.state(text));
                let burner = id("create:blaze_burner[blaze=kindled,facing=north]");
                let west =
                    id("create:controls[facing=west,open=false,virtual=false,waterlogged=false]");
                let east =
                    id("create:controls[facing=east,open=false,virtual=false,waterlogged=false]");
                let north =
                    id("create:controls[facing=north,open=false,virtual=false,waterlogged=false]");
                let south =
                    id("create:controls[facing=south,open=false,virtual=false,waterlogged=false]");
                with_test_world(world, || {
                    let x = vec![([0, 2, 0], burner), ([1, 2, 0], west), ([-1, 2, 0], east)];
                    for heading in [[1, 0], [-1, 0]] {
                        assert_eq!(
                            block_conductors(&s, std::slice::from_ref(&x), heading),
                            [[true, true]],
                            "{heading:?}"
                        );
                    }
                    let z = vec![([0, 2, 0], burner), ([0, 2, 1], north), ([0, 2, -1], south)];
                    for heading in [[0, 1], [0, -1]] {
                        assert_eq!(
                            block_conductors(&s, std::slice::from_ref(&z), heading),
                            [[true, true]],
                            "{heading:?}"
                        );
                    }
                    // Controls facing away from the burner (as a carriage has them): the
                    // burner in front of each conducts.
                    let outward = vec![
                        ([-2, 2, 0], burner),
                        ([2, 2, 0], burner),
                        ([1, 2, 0], east),
                        ([-1, 2, 0], west),
                    ];
                    assert_eq!(block_conductors(&s, &[outward], [-1, 0]), [[true, true]]);
                    let z_outward = vec![
                        ([0, 2, -2], burner),
                        ([0, 2, 2], burner),
                        ([0, 2, 1], south),
                        ([0, 2, -1], north),
                    ];
                    assert_eq!(
                        block_conductors(&s, &[z_outward], [0, 1]),
                        [[true, true]],
                        "north-south track reads heading[1], never past its two"
                    );
                });
            },
        );
    }

    #[test]
    fn a_lit_blaze_burner_beside_controls_drives_both_ways_once_counted() {
        isolated_assembly(
            "glue::trains::conductor::tests::a_lit_blaze_burner_beside_controls_drives_both_ways_once_counted",
            || {
                let (mut s, mut world) = TestServer::with_extra_states(
                    &[],
                    &[
                        (
                            "create:controls[facing=west,open=false,virtual=false,waterlogged=false]",
                            0,
                        ),
                        (
                            "create:controls[facing=east,open=false,virtual=false,waterlogged=false]",
                            1,
                        ),
                        (
                            "create:controls[facing=north,open=false,virtual=false,waterlogged=false]",
                            2,
                        ),
                        (
                            "create:controls[facing=south,open=false,virtual=false,waterlogged=false]",
                            3,
                        ),
                        ("create:blaze_burner[blaze=kindled,facing=north]", 0),
                        ("create:blaze_burner[blaze=none,facing=north]", 1),
                    ],
                    |_| {},
                );
                let id = |text: &str| super::super::car_id(s.state(text));
                let west =
                    id("create:controls[facing=west,open=false,virtual=false,waterlogged=false]");
                let east =
                    id("create:controls[facing=east,open=false,virtual=false,waterlogged=false]");
                let north =
                    id("create:controls[facing=north,open=false,virtual=false,waterlogged=false]");
                let south =
                    id("create:controls[facing=south,open=false,virtual=false,waterlogged=false]");
                let lit = id("create:blaze_burner[blaze=kindled,facing=north]");
                let out = id("create:blaze_burner[blaze=none,facing=north]");
                for x in 0..3 {
                    world.railway.set_track(
                        Place {
                            dim: 0,
                            pos: [x, 64, 0],
                        },
                        TrackShape::Xo,
                    );
                }
                world.ensure_railway();
                let train = Train::on_bogeys(
                    &world.railway.net,
                    &[Place {
                        dim: 0,
                        pos: [1, 64, 0],
                    }],
                    [1.0, 0.0, 0.0],
                )
                .unwrap();
                let mut train = TrainOnTrack::new(3, train);
                train.cars = vec![
                    vec![([0, 0, 0], lit), ([1, 0, 0], west), ([-1, 0, 0], east)],
                    vec![([0, 0, 0], out), ([1, 0, 0], west), ([-1, 0, 0], east)],
                    vec![([1, 0, 0], west)],
                    vec![([-1, 0, 0], east)],
                    vec![],
                ];
                // Saved values a pending passenger keeps.
                train.conductors = vec![[false, false]; 4];
                train.conductors.push([false, true]);
                world.railway.trains.push(train);
                s.join(7);
                super::super::riding::seat_for_test(3, 2, [0, 0, 0], 100, false);
                super::super::riding::seat_for_test(3, 3, [0, 0, 0], 7, false);
                super::super::riding::seat_for_test(3, 4, [0, 0, 0], 101, true);
                with_test_world(world, || {
                    refresh(&s);
                    with_world(|w| {
                        assert_eq!(
                            w.railway.trains[0].conductors,
                            [
                                [true, true],
                                [false, false],
                                [true, false],
                                [false, false],
                                [false, true],
                            ]
                        );
                        // North-south track: the axis is z, and the sides follow the heading.
                        let t = &mut w.railway.trains[0];
                        t.heading = [0, 1];
                        t.cars = vec![vec![
                            ([0, 0, 0], lit),
                            ([0, 0, 1], north),
                            ([0, 0, -1], south),
                        ]];
                        t.conductors = vec![[false, false]];
                    });
                    refresh(&s);
                    with_world(|w| {
                        assert_eq!(w.railway.trains[0].conductors, [[true, true]]);
                    });
                });
            },
        );
    }
}
