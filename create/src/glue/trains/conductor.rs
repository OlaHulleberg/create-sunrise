//! Who runs a train's schedule: a conductor, a mob sitting on a carriage seat behind train
//! controls (`CarriageContraption.conductorSeats`), handed a schedule by a click
//! (`ScheduleItem.handScheduleTo`, `ScheduleItemEntityInteraction`); or a station holding a
//! schedule (`StationBlockEntity.applyAutoSchedule`): one dropped on it, given to each train
//! that arrives there, taken back by a click. A blaze burner holding a blaze beside controls
//! conducts too (`CarriageContraption.blockConductors`), and takes and gives the schedule by a click
//! of its own (`ConductorBlockInteractionBehavior`). Addon blocks registered through
//! `create::api::trains::conductors` conduct the same way, by their validity predicate and with
//! an optional schedule-update callback.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::schedule_screen::{schedule_of, with_schedule};
use crate::api::trains::conductors::{
    ConductorCheckFn, RegisterError, ScheduleUpdate, ScheduleUpdateFn,
};
use crate::glue::addon_calls::Role;
use crate::glue::items;
use crate::glue::logistics::items as station_items;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockState, EntityInteractEvent, EntityRef, Hand, Host, InteractionResult, ItemStack,
    PlayerRef, ServerHost, SoundSource, Text,
};
use create_engine::network::Place;
use create_engine::schedule::{Runtime, Schedule};
use create_engine::train_controls::Target;
use create_engine::trains::{ConductorClick, InHand, OnTrain, TrainOnTrack, conductor_click};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// A sound at the player (`AllSoundEvents.CONFIRM` / `DENY`, `playOnServer`).
fn sound_at(host: &mut dyn ServerHost, player: PlayerRef, id: &str, volume: f32, pitch: f32) {
    let Some(level) = player.level(&*host) else {
        return;
    };
    if let Some(at) = player.entity().position(&*host) {
        level.play_sound(host, id, at, SoundSource::Players, volume, pitch, None);
    }
}

/// `SoundEntry.playOnServer` of `entry` at the player's block.
fn entry_at(host: &mut dyn ServerHost, player: PlayerRef, entry: &[create_engine::sound::Played]) {
    if let (Some(level), Some(at)) = (player.level(&*host), player.entity().position(&*host)) {
        let at = at.map(|v| v.floor() + 0.5);
        crate::glue::processing::play_entry(host, level, at, SoundSource::Players, entry, 1.0, 1.0);
    }
}

fn say(host: &mut dyn ServerHost, player: PlayerRef, key: &str) {
    super::action_bar(host, player, Text::translate(key, Vec::new()));
}

fn deny(host: &mut dyn ServerHost, player: PlayerRef, key: &str) {
    entry_at(host, player, &create_engine::sound::DENY);
    say(host, player, key);
}

/// Whether `t`'s current schedule entry has an unavailable part and cannot run.
fn blocked_entry(t: &TrainOnTrack) -> bool {
    t.schedule.as_ref().is_some_and(|s| {
        s.entries
            .get(t.runtime.current)
            .is_some_and(|e| !e.runnable_with(crate::api::trains::schedule::KNOWN))
    })
}

/// `ScheduleRuntime.setSchedule`: the train runs `schedule` from its saved progress; a station's
/// is an auto-schedule.
pub fn set_schedule(train: u32, schedule: Schedule, auto: bool) -> bool {
    with_world(|w| {
        let r = &mut w.railway;
        let t = r.trains.iter_mut().find(|t| t.id == train)?;
        t.set_schedule(schedule, auto);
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
        t.cancel_navigation();
        t.runtime = Runtime::new();
        t.runtime.paused = true;
        super::railway_data::mark_unsaved();
        Some((!auto).then_some(s))
    })
    .flatten()
}

/// [`take_schedule`] by `player`, who gets it.
fn take_back(player: PlayerRef, train: u32) -> Option<Option<Schedule>> {
    let taken = take_schedule(train)?;
    if let Some(s) = &taken {
        super::trades::schedule(player, train, s, false);
    }
    Some(taken)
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

/// Whether the seat `at` is a conductor's, and whether its train runs a schedule.
pub(super) fn on_seat(host: &dyn ServerHost, at: Target) -> (bool, bool) {
    with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        let blocks = t.cars.get(usize::from(at.car))?;
        let sides = conductor_sides(host, blocks, t.heading, at.local);
        Some((sides != [false; 2], t.schedule.is_some()))
    })
    .flatten()
    .unwrap_or_default()
}

/// One registered addon conductor block: its validity predicate and optional schedule update.
#[derive(Clone, Copy)]
struct AddonConductor {
    is_valid: ConductorCheckFn,
    on_schedule_update: Option<ScheduleUpdateFn>,
}

/// Each registered addon conductor, in order of registration.
static ADDON_CONDUCTORS: RwLock<Vec<(String, AddonConductor)>> = RwLock::new(Vec::new());
/// Whether any addon conductor is registered: a game without one reads no registry.
static ANY_ADDON_CONDUCTOR: AtomicBool = AtomicBool::new(false);

/// `create::api::trains::conductors::register_conductor`.
pub(crate) fn register_addon_conductor(
    block: &str,
    is_valid: ConductorCheckFn,
    on_schedule_update: Option<ScheduleUpdateFn>,
) -> Result<(), RegisterError> {
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId {
            block: block.to_owned(),
        });
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    let mut list = ADDON_CONDUCTORS.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((
        block.to_owned(),
        AddonConductor {
            is_valid,
            on_schedule_update,
        },
    ));
    Role::Conductor.registered(block);
    ANY_ADDON_CONDUCTOR.store(true, Ordering::Release);
    Ok(())
}

fn addon_conductor(block: &str) -> Option<AddonConductor> {
    if !ANY_ADDON_CONDUCTOR.load(Ordering::Acquire) || Role::Conductor.dropped(block) {
        return None;
    }
    ADDON_CONDUCTORS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == block)
        .map(|(_, entry)| *entry)
}

/// Whether `state` is a registered addon conductor whose predicate accepts it.
fn addon_conducts(host: &dyn Host, state: BlockState) -> bool {
    if !ANY_ADDON_CONDUCTOR.load(Ordering::Acquire) {
        return false;
    }
    let Some(id) = state.block().id(host) else {
        return false;
    };
    let Some(entry) = addon_conductor(id) else {
        return false;
    };
    Role::Conductor
        .call(id, "valid", || (entry.is_valid)(host, state))
        .unwrap_or(false)
}

/// `ConductorBlockInteractionBehavior.BlazeBurner.isValidConductor`: a burner holding a blaze,
/// or a registered addon conductor block whose predicate accepts its state.
fn conducts(host: &dyn Host, state: BlockState) -> bool {
    if super::super::states::key_of(create_engine::Block::BlazeBurner)
        .is_some_and(|burner| state.block() == burner)
    {
        return super::property(host, state, "blaze").as_deref() != Some("none");
    }
    addon_conducts(host, state)
}

/// The addon conductor block id of `state`, when any addon conductor is registered.
fn addon_block(host: &dyn Host, state: BlockState) -> Option<String> {
    if !ANY_ADDON_CONDUCTOR.load(Ordering::Acquire) {
        return None;
    }
    state.block().id(host).map(str::to_owned)
}

/// Tells the addon conductor `block` at `at` that its train's schedule was handed over or taken
/// back, and sets on the carriage the state its callback returns when it is of the same block
/// (`ConductorBlockInteractionBehavior.onScheduleUpdate` and its `blockStateSetter`).
fn update_conductor_state(
    host: &mut dyn ServerHost,
    at: Target,
    block: Option<&str>,
    has_schedule: bool,
    state: BlockState,
) {
    let Some(block) = block else {
        return;
    };
    let Some(callback) = addon_conductor(block).and_then(|entry| entry.on_schedule_update) else {
        return;
    };
    let query = ScheduleUpdate::new(host, has_schedule, state);
    let Some(next) = Role::Conductor
        .call(block, "schedule update", || callback(&query))
        .flatten()
    else {
        return;
    };
    if next.block() != state.block() || next == state {
        return;
    }
    let new_id = super::car_id(next);
    let changed = with_world(|w| {
        let t = w.railway.trains.iter_mut().find(|t| t.id == at.train)?;
        let entry = t
            .cars
            .get_mut(usize::from(at.car))?
            .iter_mut()
            .find(|(p, _)| *p == at.local)?;
        if entry.1 == new_id {
            return None;
        }
        entry.1 = new_id;
        // `ContraptionBlockChangedPacket`: its clients click on it as it is now.
        t.fresh = true;
        Some(())
    })
    .flatten()
    .is_some();
    if changed {
        super::railway_data::mark_unsaved();
    }
}

/// The conductors a carriage's blocks give, per carriage: a blaze burner with a blaze beside
/// controls, on the side the controls face (`CarriageContraption.assemble` counts them once).
pub(super) fn block_conductors(
    host: &dyn crate::platform::Host,
    cars: &[Vec<([i32; 3], u32)>],
    heading: [i32; 2],
) -> Vec<[bool; 2]> {
    cars.iter()
        .map(|car| {
            let mut flags = [false, false];
            for (at, state) in car {
                if super::car_state(*state).is_some_and(|st| conducts(host, st)) {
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
/// conductors counted at assembly, and non-player riders in conductor seats. Carriages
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
            .map(|t| {
                (
                    t.schedule.is_some(),
                    t.runtime.paused,
                    t.runtime.completed,
                    blocked_entry(t),
                )
            })
    })
    .flatten()?;
    if let Some(stack) = holding {
        let schedule = schedule_of(&stack)?;
        if !conductor {
            deny(host, player, "create.schedule.non_controlling_seat");
            return Some(InteractionResult::SuccessServer);
        }
        if has_schedule.0 {
            deny(host, player, "create.schedule.remove_with_empty_hand");
            return Some(InteractionResult::SuccessServer);
        }
        if schedule.entries.is_empty() {
            deny(host, player, "create.schedule.no_stops");
            return Some(InteractionResult::SuccessServer);
        }
        if !items::shrink_held(host, player, event.hand, 1) {
            return Some(InteractionResult::SuccessServer);
        }
        hand_over(host, player, seat.train, schedule);
        return Some(InteractionResult::SuccessServer);
    }
    if event.hand == Hand::Off || !has_schedule.0 || !conductor {
        return None;
    }
    let (_, paused, completed, blocked) = has_schedule;
    if paused && !completed {
        if blocked {
            deny(host, player, cannot_run_message(seat.train));
            give_back_schedule(host, player, seat.train);
        } else {
            run_on(host, player, seat.train);
        }
        return Some(InteractionResult::SuccessServer);
    }
    if event.stack.is_some_and(|s| s.count() > 0) {
        deny(host, player, "create.schedule.remove_with_empty_hand");
        return Some(InteractionResult::SuccessServer);
    }
    let removed = removed_message(seat.train);
    give_back_schedule(host, player, seat.train);
    say(host, player, removed);
    Some(InteractionResult::SuccessServer)
}

/// The player hands `schedule` to the train.
fn hand_over(host: &mut dyn ServerHost, player: PlayerRef, train: u32, schedule: Schedule) {
    super::trades::schedule(player, train, &schedule, true);
    set_schedule(train, schedule, false);
    crate::glue::advancements::award(host, player, "conductor");
    entry_at(host, player, &create_engine::sound::CONFIRM);
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some("green".to_owned());
    super::action_bar(
        host,
        player,
        Text::translate("create.schedule.applied_to_train", Vec::new()).with_style(style),
    );
}

/// A train its driver paused goes on with its schedule.
fn run_on(host: &mut dyn ServerHost, player: PlayerRef, train: u32) {
    with_world(|w| {
        if let Some(t) = w.railway.trains.iter_mut().find(|t| t.id == train) {
            t.runtime.paused = false;
        }
    });
    entry_at(host, player, &create_engine::sound::CONFIRM);
    say(host, player, "create.schedule.continued");
}

/// The train's schedule is a station's, which keeps it.
fn auto_schedule(train: u32) -> bool {
    with_world(|w| {
        let mut trains = w.railway.trains.iter();
        trains.any(|t| t.id == train && t.runtime.auto)
    })
    .unwrap_or(false)
}

/// What a player is told who is handed the schedule that can't run.
fn cannot_run_message(train: u32) -> &'static str {
    if auto_schedule(train) {
        crate::glue::lang::SCHEDULE_CANNOT_RUN_AUTO
    } else {
        crate::glue::lang::SCHEDULE_CANNOT_RUN
    }
}

/// What a player is told who takes the schedule the train has now.
fn removed_message(train: u32) -> &'static str {
    if auto_schedule(train) {
        "create.schedule.auto_removed_from_train"
    } else {
        "create.schedule.removed_from_train"
    }
}

/// `ConductorBlockInteractionBehavior.handlePlayerInteraction`: a click with the main hand on
/// the carriage block `at` of state `state`. None when the block conducts no train, else
/// whether the click was taken.
pub(super) fn click_block(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    at: Target,
    state: BlockState,
) -> Option<bool> {
    if !conducts(&*host, state) {
        return None;
    }
    let block = addon_block(&*host, state);
    let in_control = conductor_seat(at.train, usize::from(at.car), at.local, &*host);
    let on_train = with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        Some(t.schedule.is_some().then_some(OnTrain {
            paused: t.runtime.paused,
            completed: t.runtime.completed,
            blocked: blocked_entry(t),
        }))
    })
    .flatten()?;
    let held = items::held(&*host, player, Hand::Main).filter(|s| s.count() > 0);
    let is_schedule = held
        .as_ref()
        .is_some_and(|s| s.item().name(&*host) == "create:schedule");
    let schedule = held.as_ref().filter(|_| is_schedule).and_then(schedule_of);
    let hand = match &held {
        None => InHand::Nothing,
        Some(_) if is_schedule => InHand::Schedule(schedule.as_ref().map(|s| s.entries.len())),
        Some(_) => InHand::Other,
    };
    match conductor_click(in_control, on_train, hand) {
        ConductorClick::NotInControl => {
            deny(host, player, "create.schedule.non_controlling_seat");
        }
        ConductorClick::Continue => run_on(host, player, at.train),
        ConductorClick::Unrunnable => {
            deny(host, player, cannot_run_message(at.train));
            give_back_schedule(host, player, at.train);
            update_conductor_state(host, at, block.as_deref(), false, state);
        }
        ConductorClick::RemoveWithEmptyHand => {
            deny(host, player, "create.schedule.remove_with_empty_hand");
        }
        ConductorClick::TakeBack => {
            say(host, player, removed_message(at.train));
            let taken = take_back(player, at.train);
            let had = taken.is_some();
            let stack = taken.flatten().and_then(|s| schedule_stack(&*host, &s));
            if let Some(stack) = stack
                && !items::set_held(host, player, Hand::Main, Some(stack.clone()))
            {
                items::give_back(host, player, stack);
            }
            pickup_sound(host, player);
            if had {
                update_conductor_state(host, at, block.as_deref(), false, state);
            }
        }
        ConductorClick::NoStops => deny(host, player, "create.schedule.no_stops"),
        ConductorClick::HandOver => {
            if let Some(schedule) = schedule
                && items::shrink_held(host, player, Hand::Main, 1)
            {
                update_conductor_state(host, at, block.as_deref(), true, state);
                hand_over(host, player, at.train, schedule);
            }
        }
        ConductorClick::Nothing => {}
        ConductorClick::Pass => return Some(false),
    }
    Some(true)
}

/// A schedule item holding `s`.
pub(super) fn schedule_stack(
    host: &dyn crate::platform::Host,
    s: &Schedule,
) -> Option<crate::platform::ItemStack> {
    let key = crate::platform::Identifier::parse("create:schedule")
        .ok()
        .and_then(|i| host.item_key(&i))?;
    Some(with_schedule(&crate::platform::ItemStack::of(key), s))
}

/// `AllSoundEvents.playItemPickup`.
fn pickup_sound(host: &mut dyn ServerHost, player: PlayerRef) {
    sound_at(host, player, "minecraft:entity.item.pickup", 0.2, 1.5);
}

/// `stack` into `player`'s inventory (`placeItemBackInInventory`), with `playItemPickup`'s sound.
pub fn give_back(host: &mut dyn ServerHost, player: PlayerRef, stack: crate::platform::ItemStack) {
    items::give_back(host, player, stack);
    pickup_sound(host, player);
}

/// A schedule item holding `s` given back to `player`.
pub fn give_schedule(host: &mut dyn ServerHost, player: PlayerRef, s: &Schedule) {
    match schedule_stack(&*host, s) {
        Some(stack) => give_back(host, player, stack),
        None => pickup_sound(host, player),
    }
}

static HAPPY_VILLAGER: std::sync::OnceLock<crate::platform::ParticleKey> =
    std::sync::OnceLock::new();
static END_ROD: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

pub fn register(r: &mut dyn crate::platform::Registrar) {
    let _ = HAPPY_VILLAGER.set(r.particle_key("minecraft:happy_villager"));
    let _ = END_ROD.set(r.particle_key("minecraft:end_rod"));
}

type Stations<T> = RefCell<HashMap<usize, HashMap<[i32; 3], T>>>;

thread_local! {
    /// The loaded stations a train stood at as of the last tick, by level (`trainPresent`).
    static PRESENT: Stations<()> = RefCell::default();
    /// What each loaded station's slot held when last looked at, by its name (`key_of`)
    /// and count.
    static HELD: Stations<(String, u32)> = RefCell::default();
    /// The schedule each station's slot was given since the last tick (`onHeldInserted`), which a
    /// hopper may have taken out again.
    static GIVEN: Stations<ItemStack> = RefCell::default();
}

pub fn forget() {
    PRESENT.with_borrow_mut(HashMap::clear);
    HELD.with_borrow_mut(HashMap::clear);
    GIVEN.with_borrow_mut(HashMap::clear);
}

fn name(lv: &ServerLevel<'_>, stack: &ItemStack) -> (String, u32) {
    (station_items::key_of(&*lv.host, stack), stack.count())
}

/// The station at `pos` made way for another block without `Containers.dropContents`
/// (`StationBlock.onRemove` drops them all the same): the game took its slots away before it told
/// of the change, so what they last held drops.
pub(in crate::glue) fn slot_cleared(dim: usize, pos: [i32; 3]) {
    let held = HELD.with_borrow_mut(|h| h.get_mut(&dim)?.remove(&pos));
    if let Some((item, count)) = held {
        let count = u8::try_from(count).unwrap_or(u8::MAX);
        with_world(|w| w.dims[dim].depot_drops.push((pos, item, count)));
    }
}

/// The slot of the station at `pos` changed: another schedule in it goes to the train standing
/// there.
pub(in crate::glue) fn slot_changed(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let held = station_items::slot(lv, pos, 0);
    let new = HELD.with_borrow_mut(|h| {
        let h = h.entry(lv.dim).or_default();
        match held.as_ref().map(|stack| name(lv, stack)) {
            Some(now) => {
                let key = now.0.clone();
                h.insert(pos, now).is_none_or(|(was, _)| was != key)
            }
            None => {
                h.remove(&pos);
                false
            }
        }
    });
    if let Some(stack) = held.filter(|_| new) {
        GIVEN.with_borrow_mut(|g| g.entry(lv.dim).or_default().insert(pos, stack));
    }
}

/// `applyAutoSchedule`: the train standing at station `pos` runs the schedule on `stack`, with
/// its sound and particles. Create loses the item of a schedule the train was given by hand; here
/// it drops at the station.
fn apply_auto(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &ItemStack) {
    let dim = lv.dim;
    let Some(s) = super::schedule_screen::schedule_of(stack).filter(|s| !s.entries.is_empty())
    else {
        return;
    };
    let present = with_world(|w| Some(w.railway.present_train(Place { dim, pos })?.id)).flatten();
    let Some(train) = present else {
        return;
    };
    let by_hand = take_schedule(train).flatten();
    set_schedule(train, s, true);
    if let Some(s) = by_hand {
        drop_schedule(lv, [pos[0], pos[1] + 1, pos[2]], &s);
    }
    crate::glue::advancements::award_later(dim, pos, "conductor");
    let at = [
        f64::from(pos[0]) + 0.5,
        f64::from(pos[1]) + 1.0,
        f64::from(pos[2]) + 0.5,
    ];
    let centre = pos.map(|v| f64::from(v) + 0.5);
    let entry = &create_engine::sound::CONFIRM;
    crate::glue::processing::play_entry(
        &mut *lv.host,
        lv.level,
        centre,
        SoundSource::Players,
        entry,
        1.0,
        1.0,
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
            let _ =
                lv.level
                    .send_particles(&mut *lv.host, &options, None, at, spread, speed, count);
        }
    }
}

/// The schedules older versions kept in the railway's file go into their stations' slots, as those
/// load.
fn move_old_schedules(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let old: Vec<_> = with_world(|w| {
        let r = &w.railway;
        r.auto_schedules
            .iter()
            .filter(|(p, _)| p.dim == dim && r.schedule_waits(**p))
            .filter(|(p, _)| w.dims[dim].depots.contains_key(&p.pos))
            .map(|(p, s)| (*p, s.clone()))
            .collect()
    })
    .unwrap_or_default();
    for (place, s) in old {
        let pos = place.pos;
        if station_items::entity(lv, pos).is_none() {
            continue;
        }
        if !super::assembly::station_takes(lv, pos, &s) {
            drop_schedule(lv, pos, &s);
        }
        with_world(|w| w.railway.schedule_moved(place));
        crate::glue::persist::mark_pos_unsaved(dim, pos);
    }
}

/// `StationBlockEntity.tick`: a train newly standing at a station, or at one whose slot was just
/// given a schedule, takes that. A station that isn't loaded has no train standing there for it.
pub fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    move_old_schedules(lv);
    let now: HashMap<[i32; 3], ()> = with_world(|w| {
        let (r, d) = (&w.railway, &w.dims[dim]);
        r.trains
            .iter()
            .filter_map(|t| t.train.current_station().filter(|p| p.dim == dim))
            .filter(|p| d.depots.contains_key(&p.pos) && r.present_train(*p).is_some())
            .map(|p| (p.pos, ()))
            .collect()
    })
    .unwrap_or_default();
    let mut due = GIVEN.with_borrow_mut(|g| g.remove(&dim).unwrap_or_default());
    PRESENT.with_borrow_mut(|p| {
        let before = p.entry(dim).or_default();
        for pos in now.keys().filter(|p| !before.contains_key(*p)) {
            if let Some(stack) = station_items::slot(lv, *pos, 0) {
                due.insert(*pos, stack);
            }
        }
        *before = now;
    });
    HELD.with_borrow_mut(|h| {
        if let Some(h) = h.get_mut(&dim) {
            with_world(|w| h.retain(|p, _| w.dims[dim].depots.contains_key(p)));
        }
    });
    for (pos, stack) in due {
        apply_auto(lv, pos, &stack);
    }
    drop_schedules(lv);
}

/// `dropped_schedules` drop at their stations.
pub(super) fn drop_schedules(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let dropped: Vec<_> = with_world(|w| {
        let all = &mut w.railway.dropped_schedules;
        all.extract_if(.., |(place, _)| place.dim == dim).collect()
    })
    .unwrap_or_default();
    let any = !dropped.is_empty();
    for (place, s) in dropped {
        drop_schedule(lv, place.pos, &s);
    }
    any
}

/// A schedule item holding `s` dropped at block `pos` (`Containers.dropItemStack`): its UUID.
pub fn drop_schedule(lv: &mut ServerLevel<'_>, pos: [i32; 3], s: &Schedule) -> Option<u128> {
    let stack = schedule_stack(&*lv.host, s)?;
    let p = pos.map(|v| f64::from(v) + 0.5);
    let item = lv
        .level
        .spawn_item(&mut *lv.host, p[0], p[1], p[2], stack, 10);
    item.ok().flatten()?.uuid(&mut *lv.host)
}

/// The train's schedule into `player`'s inventory (`placeItemBackInInventory`), with
/// `playItemPickup`'s sound; an auto-schedule is just dropped.
pub fn give_back_schedule(host: &mut dyn ServerHost, player: PlayerRef, train: u32) {
    let Some(taken) = take_back(player, train) else {
        return;
    };
    match taken {
        Some(s) => give_schedule(host, player, &s),
        None => pickup_sound(host, player),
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
            let at = (!t.train.presence.is_empty()).then(|| t.position(&r.net));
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
    use crate::platform::{Compound, Tag};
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

    const LIT: &str = "create:blaze_burner[blaze=kindled,facing=north]";
    const OUT: &str = "create:blaze_burner[blaze=none,facing=north]";
    const CONTROLS: [&str; 4] = [
        "create:controls[facing=west,open=false,virtual=false,waterlogged=false]",
        "create:controls[facing=east,open=false,virtual=false,waterlogged=false]",
        "create:controls[facing=north,open=false,virtual=false,waterlogged=false]",
        "create:controls[facing=south,open=false,virtual=false,waterlogged=false]",
    ];

    fn server() -> (TestServer, create_engine::world::CreateWorld) {
        TestServer::with_create(
            &[
                (CONTROLS[0], 0),
                (CONTROLS[1], 1),
                (CONTROLS[2], 2),
                (CONTROLS[3], 3),
                (LIT, 0),
                (OUT, 1),
            ],
            &["create:schedule", "create:wrench"],
        )
    }

    fn burner_train(
        s: &TestServer,
        world: &mut create_engine::world::CreateWorld,
        car: &[([i32; 3], &str)],
    ) {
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
        train.heading = [1, 0];
        train.cars = vec![
            car.iter()
                .map(|(at, text)| (*at, super::super::car_id(s.state(text))))
                .collect(),
        ];
        world.railway.trains.push(train);
    }

    fn two_stops() -> Schedule {
        use create_engine::schedule::{Entry, Instruction};
        let stop = |name: &str| Entry {
            instruction: Instruction::Destination(name.to_owned()),
            conditions: Vec::new(),
        };
        Schedule {
            entries: vec![stop("Alpha"), stop("Omega")],
            ..Schedule::default()
        }
    }

    #[test]
    fn a_burner_beside_one_controls_drives_the_way_they_face() {
        isolated_assembly(
            "glue::trains::conductor::tests::a_burner_beside_one_controls_drives_the_way_they_face",
            || {
                let (s, world) = server();
                let id = |text: &str| super::super::car_id(s.state(text));
                with_test_world(world, || {
                    // Where the controls stand, what they face, and the heading they are in
                    // front for: `direction != assemblyDirection`, the heading's opposite.
                    for (off, facing, front) in [
                        ([1, 0, 0], CONTROLS[0], [1, 0]),
                        ([-1, 0, 0], CONTROLS[1], [-1, 0]),
                        ([0, 0, 1], CONTROLS[2], [0, 1]),
                        ([0, 0, -1], CONTROLS[3], [0, -1]),
                    ] {
                        let car = vec![([0, 0, 0], id(LIT)), (off, id(facing))];
                        let counted =
                            |heading| block_conductors(&s, std::slice::from_ref(&car), heading);
                        assert_eq!(counted(front), [[true, false]], "{facing} {front:?}");
                        let back = front.map(|v: i32| -v);
                        assert_eq!(counted(back), [[false, true]], "{facing} {back:?}");
                        let unlit = vec![([0, 0, 0], id(OUT)), (off, id(facing))];
                        assert_eq!(block_conductors(&s, &[unlit], front), [[false, false]]);
                    }
                });
            },
        );
    }

    #[test]
    fn a_click_on_a_trains_burner_hands_it_the_schedule_and_takes_it_back() {
        use create_engine::schedule::{Entry, Instruction};
        isolated_assembly(
            "glue::trains::conductor::tests::a_click_on_a_trains_burner_hands_it_the_schedule_and_takes_it_back",
            || {
                let (mut s, mut world) = server();
                // One burner beside controls, one away from them, one gone out beside them.
                burner_train(
                    &s,
                    &mut world,
                    &[
                        ([0, 0, 0], LIT),
                        ([1, 0, 0], CONTROLS[0]),
                        ([0, 1, 0], LIT),
                        ([0, 2, 0], OUT),
                        ([1, 2, 0], CONTROLS[0]),
                    ],
                );
                s.join(7);
                s.standing.push((7, [1.0, 64.0, 2.0]));
                let blank = s.stack_of("create:schedule", 1);
                let full = with_schedule(&s.stack_of("create:schedule", 2), &two_stops());
                let empty = with_schedule(&blank, &Schedule::default());
                let shaft = s.stack_of("create:shaft", 1);
                let wrench = s.stack_of("create:wrench", 1);
                with_test_world(world, || {
                    // What the player was told, the last sound, and what is in hand after.
                    let mut click = |local, stack: Option<&crate::platform::ItemStack>| {
                        s.act(7, stack);
                        s.action_bars.clear();
                        s.sounds.clear();
                        let at = Target {
                            train: 3,
                            car: 0,
                            local,
                        };
                        {
                            let player = s.level().host.player(7).unwrap();
                            super::super::controls::click(&mut s.level(), player, at, false);
                        }
                        let player = s.fake.players.get(7).unwrap();
                        let said = format!("{:?}", s.action_bars);
                        let key = said
                            .split("create.schedule.")
                            .nth(1)
                            .map_or("", |k| k.split('"').next().unwrap())
                            .to_owned();
                        let sound = s.sounds.last().cloned();
                        let hand = player.slots.get(&(player.selected_slot as i32));
                        (key, sound.unwrap_or_default(), hand.cloned())
                    };
                    let train = || {
                        with_world(|w| {
                            let t = &w.railway.trains[0];
                            (t.schedule.clone(), t.runtime.paused, t.runtime.current)
                        })
                        .unwrap()
                    };
                    let set = |f: &dyn Fn(&mut Runtime)| {
                        with_world(|w| f(&mut w.railway.trains[0].runtime));
                    };
                    let told =
                        |key: &str, sound: &str, hand: Option<&crate::platform::ItemStack>| {
                            (key.to_owned(), sound.to_owned(), hand.cloned())
                        };
                    let deny = "create:deny";
                    let confirm = "create:confirm";
                    let b = [0, 0, 0];
                    assert_eq!(
                        click([0, 1, 0], Some(&full)),
                        told("non_controlling_seat", deny, Some(&full))
                    );
                    assert_eq!(click([0, 2, 0], Some(&full)), told("", "", Some(&full)));
                    assert_eq!(click(b, None), told("", "", None));
                    assert_eq!(click(b, Some(&shaft)), told("", "", Some(&shaft)));
                    assert_eq!(click(b, Some(&blank)), told("", "", Some(&blank)));
                    assert_eq!(click(b, Some(&empty)), told("no_stops", deny, Some(&empty)));
                    assert_eq!(train().0, None);

                    let one = full.clone().shrink(1);
                    assert_eq!(
                        click(b, Some(&full)),
                        told("applied_to_train", confirm, one.as_ref())
                    );
                    assert_eq!(train(), (Some(two_stops()), false, 0));
                    for held in [&shaft, &full, &wrench] {
                        assert_eq!(
                            click(b, Some(held)),
                            told("remove_with_empty_hand", deny, Some(held))
                        );
                    }
                    // Paused by a driver at its second stop: on it goes, whatever is in hand.
                    set(&|r| (r.paused, r.current) = (true, 1));
                    assert_eq!(
                        click(b, Some(&shaft)),
                        told("continued", confirm, Some(&shaft))
                    );
                    assert_eq!(train(), (Some(two_stops()), false, 1));

                    let mut second = two_stops();
                    second.saved_progress = 1;
                    let (key, sound, hand) = click(b, None);
                    assert_eq!(key, "removed_from_train");
                    assert_eq!(sound, "minecraft:entity.item.pickup");
                    let hand = hand.expect("the schedule is in the hand");
                    assert_eq!(schedule_of(&hand), Some(second.clone()));
                    assert_eq!(train().0, None);
                    // Handed over again, it goes on from that stop.
                    assert_eq!(
                        click(b, Some(&hand)),
                        told("applied_to_train", confirm, None)
                    );
                    assert_eq!(train(), (Some(second), false, 1));

                    set(&|r| r.auto = true);
                    assert_eq!(
                        click(b, None),
                        told(
                            "auto_removed_from_train",
                            "minecraft:entity.item.pickup",
                            None
                        )
                    );
                    assert_eq!(train().0, None);

                    // Paused on an entry that cannot run: say why and hand the schedule back
                    // instead of claiming it resumed.
                    let blocked = Schedule {
                        entries: vec![Entry {
                            instruction: Instruction::Addon(create_engine::schedule::Part::new(
                                "railways:waypoint",
                                Vec::new(),
                            )),
                            conditions: Vec::new(),
                        }],
                        cyclic: true,
                        saved_progress: 0,
                    };
                    assert_eq!(
                        click(b, Some(&with_schedule(&blank, &blocked))),
                        told("applied_to_train", confirm, None)
                    );
                    set(&|r| r.paused = true);
                    let (key, sound, hand) = click(b, None);
                    assert_eq!(key, "cannot_run");
                    assert_eq!(sound, "minecraft:entity.item.pickup");
                    let hand = hand.expect("the schedule is handed back");
                    assert_eq!(schedule_of(&hand), Some(blocked));
                    assert_eq!(train().0, None);

                    // A registered addon condition can run: a train its driver paused on an
                    // entry holding one goes on with its schedule instead of handing it back.
                    use crate::api::trains::schedule::{
                        ConditionContext, Wait, register_condition,
                    };
                    fn wait(_: &ConditionContext<'_>, _: &crate::platform::Compound) -> Wait {
                        Wait::Pending
                    }
                    register_condition("conductor_test:wait", wait).unwrap();
                    let waits = Schedule {
                        entries: vec![Entry::station(
                            "Alpha",
                            vec![vec![create_engine::schedule::Condition::Addon(
                                create_engine::schedule::Part::new(
                                    "conductor_test:wait",
                                    Vec::new(),
                                ),
                            )]],
                        )],
                        cyclic: true,
                        saved_progress: 0,
                    };
                    assert_eq!(
                        click(b, Some(&with_schedule(&blank, &waits))),
                        told("applied_to_train", confirm, None)
                    );
                    set(&|r| r.paused = true);
                    assert_eq!(click(b, None), told("continued", confirm, None));
                    assert_eq!(train(), (Some(waits), false, 0));
                });
            },
        );
    }

    #[test]
    fn a_blocked_schedule_is_thrown_at_a_creative_player_with_a_full_inventory() {
        use create_engine::schedule::{Entry, Instruction};
        isolated_assembly(
            "glue::trains::conductor::tests::a_blocked_schedule_is_thrown_at_a_creative_player_with_a_full_inventory",
            || {
                let (mut s, mut world) = server();
                burner_train(
                    &s,
                    &mut world,
                    &[([0, 0, 0], LIT), ([1, 0, 0], CONTROLS[0])],
                );
                s.join(7);
                s.standing.push((7, [1.0, 64.0, 2.0]));
                let blocked = Schedule {
                    entries: vec![Entry {
                        instruction: Instruction::Addon(create_engine::schedule::Part::new(
                            "railways:waypoint",
                            Vec::new(),
                        )),
                        conditions: Vec::new(),
                    }],
                    cyclic: true,
                    saved_progress: 0,
                };
                with_test_world(world, || {
                    assert!(set_schedule(3, blocked, false));
                    with_world(|w| w.railway.trains[0].runtime.paused = true);
                    let diamond = s.stack_of("minecraft:diamond", 64);
                    s.set_game_mode(7, crate::platform::GameMode::Creative);
                    let slots = &mut s.fake.players.get_mut(7).unwrap().slots;
                    *slots = (0..36).map(|i| (i, diamond.clone())).collect();
                    s.dropped.clear();
                    let result = {
                        let mut click = |local, stack: Option<&crate::platform::ItemStack>| {
                            s.act(7, stack);
                            s.action_bars.clear();
                            s.sounds.clear();
                            let at = Target {
                                train: 3,
                                car: 0,
                                local,
                            };
                            {
                                let player = s.level().host.player(7).unwrap();
                                super::super::controls::click(&mut s.level(), player, at, false);
                            }
                            let player = s.fake.players.get(7).unwrap();
                            let said = format!("{:?}", s.action_bars);
                            let key = said
                                .split("create.schedule.")
                                .nth(1)
                                .map_or("", |k| k.split('"').next().unwrap())
                                .to_owned();
                            let sound = s.sounds.last().cloned();
                            let hand = player.slots.get(&(player.selected_slot as i32));
                            (key, sound.unwrap_or_default(), hand.cloned())
                        };
                        click([0, 0, 0], Some(&diamond))
                    };
                    let (key, sound, hand) = result;
                    assert_eq!(key, "cannot_run");
                    assert_eq!(sound, "minecraft:entity.item.pickup");
                    assert_eq!(hand, Some(diamond));
                    assert_eq!(s.dropped, [([0.0, 0.0, 0.0], 1)]);
                    assert_eq!(
                        with_world(|w| w.railway.trains[0].schedule.clone()),
                        Some(None)
                    );
                });
            },
        );
    }

    #[test]
    fn a_train_conducted_by_a_burner_is_read_back_conducted_and_on_its_way() {
        isolated_assembly(
            "glue::trains::conductor::tests::a_train_conducted_by_a_burner_is_read_back_conducted_and_on_its_way",
            || {
                let (s, mut world) = server();
                burner_train(
                    &s,
                    &mut world,
                    &[([0, 0, 0], LIT), ([1, 0, 0], CONTROLS[0])],
                );
                with_test_world(world, || {
                    assert!(set_schedule(3, two_stops(), false));
                    refresh(&s);
                    let saved = with_world(|w| {
                        let t = &mut w.railway.trains[0];
                        t.runtime.current = 1;
                        super::super::saved::trains_to_nbt(
                            &s,
                            std::slice::from_ref(t),
                            &mut |_| Vec::new(),
                            &|_| None,
                        )
                    })
                    .unwrap();
                    let saved = Compound::from([("trains".into(), saved)]);
                    let (mut read, _, _) =
                        super::super::saved::trains_from_nbt(&s, 0, &saved).remove(0);
                    read.id = 4;
                    with_world(|w| w.railway.trains = vec![read]);
                    for _ in 0..2 {
                        with_world(|w| {
                            let t = &w.railway.trains[0];
                            assert_eq!(t.conductors, [[true, false]]);
                            assert_eq!(t.schedule, Some(two_stops()));
                            assert_eq!((t.runtime.paused, t.runtime.current), (false, 1));
                        });
                        refresh(&s);
                    }
                });
            },
        );
    }

    const CAP: &str = "condtest:cap";
    const CAP_OFF: &str = "condtest:cap[active=false,occupied=false]";
    const CAP_ON: &str = "condtest:cap[active=true,occupied=false]";
    const CAP_SET: &str = "condtest:cap[active=true,occupied=true]";
    const PANIC_VALID: &str = "condtest:panic_valid[active=true]";
    const PANIC_UPDATE: &str = "condtest:panic_update[active=true]";

    thread_local! {
        static UPDATES: std::cell::RefCell<Vec<(bool, Option<bool>, String)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    fn never_valid(_: &dyn Host, _: BlockState) -> bool {
        false
    }

    fn always_valid(_: &dyn Host, _: BlockState) -> bool {
        true
    }

    fn cap_active(host: &dyn Host, state: BlockState) -> bool {
        use crate::platform::HostBlockStates;
        state
            .property(&host.block_states(), "active")
            .ok()
            .flatten()
            == Some("true")
    }

    fn panic_valid(_: &dyn Host, _: BlockState) -> bool {
        panic!("valid boom")
    }

    fn cap_schedule(update: &ScheduleUpdate<'_>) -> Option<BlockState> {
        let now = crate::glue::world::try_with_world(|w| {
            w.railway
                .trains
                .first()
                .is_some_and(|t| t.schedule.is_some())
        });
        let state = update
            .host()
            .block_state_string(update.state)
            .unwrap_or_default();
        UPDATES.with_borrow_mut(|u| u.push((update.has_schedule, now, state)));
        update.with_property(
            "occupied",
            if update.has_schedule { "true" } else { "false" },
        )
    }

    fn panic_update(_: &ScheduleUpdate<'_>) -> Option<BlockState> {
        panic!("update boom")
    }

    struct ConductorAddon;

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for ConductorAddon {
        fn register(
            &self,
            r: &mut dyn crate::platform::Registrar,
            _: &crate::platform::RegistrationContext,
        ) {
            use crate::api::trains::conductors::{self, RegisterError};
            for block in [CAP, "condtest:panic_valid", "condtest:panic_update"] {
                r.block_key(block);
            }
            assert_eq!(
                conductors::register_conductor(r, "bad", never_valid, None),
                Err(RegisterError::InvalidId {
                    block: "bad".into()
                })
            );
            for block in ["create:blaze_burner", "minecraft:stone"] {
                assert_eq!(
                    conductors::register_conductor(r, block, never_valid, None),
                    Err(RegisterError::ReservedNamespace {
                        block: block.into()
                    })
                );
            }
            // A second registration replaces the callbacks of the first.
            conductors::register_conductor(r, CAP, never_valid, None).unwrap();
            conductors::register_conductor(r, CAP, cap_active, Some(cap_schedule)).unwrap();
            conductors::register_conductor(r, "condtest:panic_valid", panic_valid, None).unwrap();
            conductors::register_conductor(
                r,
                "condtest:panic_update",
                always_valid,
                Some(panic_update),
            )
            .unwrap();
            assert!(!Role::Conductor.dropped(CAP));
        }
    }

    fn addon_server() -> (TestServer, create_engine::world::CreateWorld) {
        TestServer::with_create_and_addon(
            &[
                (CONTROLS[0], 0),
                (CONTROLS[1], 1),
                (CONTROLS[2], 2),
                (CONTROLS[3], 3),
                (CAP_OFF, 0),
                (CAP_ON, 1),
                (CAP_SET, 2),
                (PANIC_VALID, 0),
                (PANIC_UPDATE, 0),
            ],
            &["create:schedule", "create:wrench"],
            Some(crate::platform::ModEntry::new(
                "condtest",
                Box::new(ConductorAddon),
            )),
        )
    }

    #[test]
    fn an_addon_conductor_counts_for_carriages_handles_clicks_and_updates_its_state() {
        isolated_assembly(
            "glue::trains::conductor::tests::an_addon_conductor_counts_for_carriages_handles_clicks_and_updates_its_state",
            || {
                use create_engine::schedule::{Entry, Instruction};
                let (mut s, mut world) = addon_server();
                // A click on a valid conductor hands the schedule over, updates its state on
                // the carriage, continues a paused train and takes the schedule back.
                burner_train(
                    &s,
                    &mut world,
                    &[
                        ([0, 0, 0], CAP_ON),
                        ([1, 0, 0], CONTROLS[0]),
                        ([0, 1, 0], CAP_OFF),
                        ([1, 1, 0], CONTROLS[0]),
                    ],
                );
                s.join(7);
                s.standing.push((7, [1.0, 64.0, 2.0]));
                let blank = s.stack_of("create:schedule", 1);
                let full = with_schedule(&s.stack_of("create:schedule", 2), &two_stops());
                let shaft = s.stack_of("create:shaft", 1);
                let cap_on = super::super::car_id(s.state(CAP_ON));
                let cap_set = super::super::car_id(s.state(CAP_SET));
                with_test_world(world, || {
                    // It counts on the side of the controls it stands beside, and only in a
                    // state its predicate accepts.
                    let addon = super::super::car_id(s.state(CAP_ON));
                    let controls = super::super::car_id(s.state(CONTROLS[0]));
                    let off = super::super::car_id(s.state(CAP_OFF));
                    let car = vec![([0, 0, 0], addon), ([1, 0, 0], controls)];
                    let off_car = vec![([0, 0, 0], off), ([1, 0, 0], controls)];
                    assert_eq!(
                        block_conductors(&s, std::slice::from_ref(&car), [1, 0]),
                        [[true, false]]
                    );
                    assert_eq!(block_conductors(&s, &[off_car], [1, 0]), [[false, false]]);
                    refresh(&s);
                    with_world(|w| {
                        assert_eq!(w.railway.trains[0].conductors, [[true, false]]);
                        w.railway.trains[0].fresh = false;
                    });
                    let mut click = |local, stack: Option<&crate::platform::ItemStack>| {
                        s.act(7, stack);
                        s.action_bars.clear();
                        s.sounds.clear();
                        let at = Target {
                            train: 3,
                            car: 0,
                            local,
                        };
                        {
                            let player = s.level().host.player(7).unwrap();
                            super::super::controls::click(&mut s.level(), player, at, false);
                        }
                        let player = s.fake.players.get(7).unwrap();
                        let said = format!("{:?}", s.action_bars);
                        let key = said
                            .split("create.schedule.")
                            .nth(1)
                            .map_or("", |k| k.split('"').next().unwrap())
                            .to_owned();
                        let sound = s.sounds.last().cloned().unwrap_or_default();
                        let hand = player.slots.get(&(player.selected_slot as i32)).cloned();
                        (key, sound, hand)
                    };
                    let schedule = || with_world(|w| w.railway.trains[0].schedule.clone()).unwrap();
                    let state_at = |local: [i32; 3]| {
                        with_world(|w| {
                            w.railway.trains[0].cars[0]
                                .iter()
                                .find(|(p, _)| *p == local)
                                .map(|(_, id)| *id)
                        })
                        .flatten()
                    };
                    UPDATES.with_borrow_mut(Vec::clear);
                    // An invalid state does not conduct: its click does nothing.
                    assert_eq!(
                        click([0, 1, 0], Some(&full)),
                        (String::new(), String::new(), Some(full.clone()))
                    );
                    assert_eq!(schedule(), None);
                    assert_eq!(state_at([0, 0, 0]), Some(cap_on));
                    // The schedule is handed over, and the callback sees no schedule yet.
                    let one = full.clone().shrink(1);
                    assert_eq!(
                        click([0, 0, 0], Some(&full)),
                        (
                            "applied_to_train".into(),
                            "create:confirm".into(),
                            one.clone()
                        )
                    );
                    assert_eq!(schedule(), Some(two_stops()));
                    assert_eq!(state_at([0, 0, 0]), Some(cap_set));
                    let told = with_world(|w| std::mem::take(&mut w.railway.trains[0].fresh));
                    assert_eq!(told, Some(true), "its clients are sent the new state");
                    assert_eq!(
                        UPDATES.with_borrow(|u| u.clone()),
                        vec![(
                            true,
                            Some(false),
                            "condtest:cap[active=true,occupied=false]".into()
                        )]
                    );
                    for held in [&shaft, &full] {
                        assert_eq!(
                            click([0, 0, 0], Some(held)),
                            (
                                "remove_with_empty_hand".into(),
                                "create:deny".into(),
                                Some(held.clone())
                            )
                        );
                    }
                    assert_eq!(UPDATES.with_borrow(|u| u.len()), 1);
                    // Paused by a driver: it goes on, without a schedule update.
                    with_world(|w| {
                        let r = &mut w.railway.trains[0].runtime;
                        (r.paused, r.current) = (true, 1);
                    });
                    assert_eq!(
                        click([0, 0, 0], Some(&shaft)),
                        (
                            "continued".into(),
                            "create:confirm".into(),
                            Some(shaft.clone())
                        )
                    );
                    assert_eq!(UPDATES.with_borrow(|u| u.len()), 1);
                    // Empty hand: the schedule comes back, callback first sees it gone.
                    let (key, sound, hand) = click([0, 0, 0], None);
                    assert_eq!(key, "removed_from_train");
                    assert_eq!(sound, "minecraft:entity.item.pickup");
                    let hand = hand.expect("the schedule is in the hand");
                    let mut resumed = two_stops();
                    resumed.saved_progress = 1;
                    assert_eq!(schedule_of(&hand), Some(resumed));
                    assert_eq!(schedule(), None);
                    assert_eq!(state_at([0, 0, 0]), Some(cap_on));
                    assert_eq!(
                        UPDATES.with_borrow(|u| u.clone()),
                        vec![
                            (
                                true,
                                Some(false),
                                "condtest:cap[active=true,occupied=false]".into()
                            ),
                            (
                                false,
                                Some(false),
                                "condtest:cap[active=true,occupied=true]".into()
                            ),
                        ]
                    );
                    // Handed back: starts again, state set again.
                    assert_eq!(
                        click([0, 0, 0], Some(&hand)),
                        ("applied_to_train".into(), "create:confirm".into(), None)
                    );
                    assert_eq!(state_at([0, 0, 0]), Some(cap_set));
                    // Empty the train again before handing over a blocked schedule.
                    let _ = click([0, 0, 0], None);
                    // A blocked schedule taken back while paused announces why and updates.
                    let blocked = Schedule {
                        entries: vec![Entry {
                            instruction: Instruction::Addon(create_engine::schedule::Part::new(
                                "railways:waypoint",
                                Vec::new(),
                            )),
                            conditions: Vec::new(),
                        }],
                        cyclic: true,
                        saved_progress: 0,
                    };
                    assert_eq!(
                        click([0, 0, 0], Some(&with_schedule(&blank, &blocked))),
                        ("applied_to_train".into(), "create:confirm".into(), None)
                    );
                    with_world(|w| w.railway.trains[0].runtime.paused = true);
                    UPDATES.with_borrow_mut(Vec::clear);
                    let (key, sound, hand) = click([0, 0, 0], None);
                    assert_eq!(key, "cannot_run");
                    assert_eq!(sound, "minecraft:entity.item.pickup");
                    assert_eq!(schedule_of(&hand.unwrap()), Some(blocked));
                    assert_eq!(schedule(), None);
                    assert_eq!(state_at([0, 0, 0]), Some(cap_on));
                    assert_eq!(
                        UPDATES.with_borrow(|u| u.clone()),
                        vec![(
                            false,
                            Some(false),
                            "condtest:cap[active=true,occupied=true]".into()
                        )]
                    );
                    // A saved train keeps the count of its block conductors.
                    refresh(&s);
                    let saved = with_world(|w| {
                        let t = &w.railway.trains[0];
                        super::super::saved::trains_to_nbt(
                            &s,
                            std::slice::from_ref(t),
                            &mut |_| Vec::new(),
                            &|_| None,
                        )
                    })
                    .unwrap();
                    let saved = Compound::from([("trains".into(), saved)]);
                    let (mut read, _, _) =
                        super::super::saved::trains_from_nbt(&s, 0, &saved).remove(0);
                    read.id = 4;
                    assert_eq!(read.block_conductors, vec![[true, false]]);
                    // It stays counted in a state its predicate refuses, unless the save is older.
                    let cap_off = super::super::car_id(s.state(CAP_OFF));
                    let counts = |keep: bool| {
                        let saved = with_world(|w| {
                            let t = &mut w.railway.trains[0];
                            t.cars[0][0].1 = cap_off;
                            super::super::saved::trains_to_nbt(
                                &s,
                                std::slice::from_ref(t),
                                &mut |_| Vec::new(),
                                &|_| None,
                            )
                        });
                        let Some(Tag::List(mut list)) = saved else {
                            panic!("no trains");
                        };
                        if let Tag::Compound(c) = &mut list[0]
                            && !keep
                        {
                            c.remove(&"block_conductors".into());
                        }
                        let saved = Compound::from([("trains".into(), Tag::List(list))]);
                        let mut read = super::super::saved::trains_from_nbt(&s, 0, &saved);
                        read.remove(0).0.block_conductors
                    };
                    assert_eq!(counts(true), [[true, false]]);
                    assert_eq!(counts(false), [[false, false]]);
                });
            },
        );
    }

    #[test]
    fn a_panicking_addon_conductor_is_dropped_and_re_registering_restores_it() {
        isolated_assembly(
            "glue::trains::conductor::tests::a_panicking_addon_conductor_is_dropped_and_re_registering_restores_it",
            || {
                let (mut s, mut world) = addon_server();
                burner_train(
                    &s,
                    &mut world,
                    &[([0, 0, 0], PANIC_UPDATE), ([1, 0, 0], CONTROLS[0])],
                );
                s.join(7);
                s.standing.push((7, [1.0, 64.0, 2.0]));
                let full = with_schedule(&s.stack_of("create:schedule", 2), &two_stops());
                let update_state = super::super::car_id(s.state(PANIC_UPDATE));
                with_test_world(world, || {
                    let bad_valid = super::super::car_id(s.state(PANIC_VALID));
                    let controls = super::super::car_id(s.state(CONTROLS[0]));
                    assert_eq!(
                        block_conductors(
                            &s,
                            &[vec![([0, 0, 0], bad_valid), ([1, 0, 0], controls)]],
                            [1, 0]
                        ),
                        [[false, false]]
                    );
                    assert!(Role::Conductor.dropped("condtest:panic_valid"));
                    register_addon_conductor("condtest:panic_valid", always_valid, None).unwrap();
                    assert!(!Role::Conductor.dropped("condtest:panic_valid"));
                    assert_eq!(
                        block_conductors(
                            &s,
                            &[vec![([0, 0, 0], bad_valid), ([1, 0, 0], controls)]],
                            [1, 0]
                        ),
                        [[true, false]]
                    );
                    refresh(&s);
                    s.act(7, Some(&full));
                    let at = Target {
                        train: 3,
                        car: 0,
                        local: [0, 0, 0],
                    };
                    {
                        let player = s.level().host.player(7).unwrap();
                        super::super::controls::click(&mut s.level(), player, at, false);
                    }
                    assert_eq!(
                        with_world(|w| w.railway.trains[0].schedule.clone()).unwrap(),
                        Some(two_stops()),
                        "the schedule still applies after the callback panics"
                    );
                    assert_eq!(
                        with_world(|w| w.railway.trains[0].cars[0][0].1).unwrap(),
                        update_state,
                        "the panicking callback sets no state"
                    );
                    assert!(Role::Conductor.dropped("condtest:panic_update"));
                    // Dropped: a click no longer takes the schedule back.
                    s.act(7, None);
                    s.action_bars.clear();
                    {
                        let player = s.level().host.player(7).unwrap();
                        super::super::controls::click(&mut s.level(), player, at, false);
                    }
                    assert!(s.action_bars.is_empty());
                    assert_eq!(
                        with_world(|w| w.railway.trains[0].schedule.clone()).unwrap(),
                        Some(two_stops())
                    );
                    // Registering again brings it back.
                    register_addon_conductor("condtest:panic_update", always_valid, None).unwrap();
                    s.action_bars.clear();
                    {
                        let player = s.level().host.player(7).unwrap();
                        super::super::controls::click(&mut s.level(), player, at, false);
                    }
                    assert!(
                        format!("{:?}", s.action_bars)
                            .contains("create.schedule.removed_from_train")
                    );
                    assert_eq!(
                        with_world(|w| w.railway.trains[0].schedule.clone()).unwrap(),
                        None
                    );
                });
            },
        );
    }
}
