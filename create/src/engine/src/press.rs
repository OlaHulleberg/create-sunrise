//! Create's mechanical press (`PressingBehaviour`, `BeltPressingCallbacks`,
//! `MechanicalPressBlockEntity`): a 240-tick cycle whose middle presses what lies on the depot
//! two blocks below. A press runs only while it presses, at its own turn in the level's
//! block-entity order; a depot under it asks it at the depot's turn each tick its stack has
//! arrived.

use crate::depot::Held;
use crate::sound::{self, Played};

/// `PressingBehaviour.CYCLE`.
pub const CYCLE: i32 = 240;

/// `AllSoundEvents.MECHANICAL_PRESS_ACTIVATION`'s events, at their relative volumes and pitches.
pub const ACTIVATION: [(&str, f32, f32); 2] = [
    ("create:mechanical_press_activation", 0.125, 1.0),
    ("create:mechanical_press_activation_compounded_1", 0.5, 1.0),
];
/// `AllSoundEvents.MECHANICAL_PRESS_ACTIVATION_ON_BELT`'s events.
pub const ACTIVATION_ON_BELT: [(&str, f32, f32); 2] = [
    ("create:mechanical_press_activation_belt", 0.75, 1.0),
    (
        "create:mechanical_press_activation_belt_compounded_1",
        0.15,
        0.75,
    ),
];

/// `PressingBehaviour.tick` at the head's lowest point: the clang at `.5` volume and pitch
/// `.75 + |speed| / 1024`, or the bonk over a wool-sounding block (a belt) at `1, 1`.
pub fn activation(speed: f32, over_wool: bool) -> Vec<Played> {
    if over_wool {
        sound::entry(&ACTIVATION_ON_BELT, 1.0, 1.0)
    } else {
        sound::entry(&ACTIVATION, 0.5, 0.75 + speed.abs() / 1024.0)
    }
}

/// `PressingBehaviour.Mode`: where it presses, and how far its head goes down (blocks).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    World,
    Belt,
    Basin,
}

impl Mode {
    pub fn head_offset(self) -> f32 {
        match self {
            Mode::World => 1.0,
            Mode::Belt => 19.0 / 16.0,
            Mode::Basin => 22.0 / 16.0,
        }
    }
    pub fn index(self) -> u8 {
        self as u8
    }
    pub fn from_index(i: u8) -> Mode {
        match i {
            1 => Mode::Belt,
            2 => Mode::Basin,
            _ => Mode::World,
        }
    }
}

/// A mechanical press's block entity (`MechanicalPressBlockEntity`): the basin operator it is,
/// and its `PressingBehaviour`'s `running`, `runningTicks`, `mode` and `finished`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Press {
    pub operator: crate::basin_operator::Operator,
    pub running: bool,
    pub ticks: i32,
    pub mode: Mode,
    /// `PressingBehaviour.finished`: the last cycle ran to its end; saved, not sent to clients.
    pub finished: bool,
}

/// What a tick of a running press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Nothing to tell.
    Moving,
    /// The head is down (`runningTicks == CYCLE / 2`): what lies below is pressed now.
    Down,
    /// The cycle ended (`onPressingCompleted`).
    Done,
}

/// `PressingBehaviour.getRunningTickSpeed`: 1 to 60 cycle ticks a game tick, by speed.
pub fn tick_speed(speed: f32) -> i32 {
    if speed == 0.0 {
        return 0;
    }
    let t = (speed.abs() / 512.0).clamp(0.0, 1.0);
    (1.0 + t * 59.0) as i32
}

/// `PressingBehaviour.getRenderedHeadOffset` as a fraction of the mode's depth.
pub fn head_offset(ticks: f32) -> f32 {
    let ticks = ticks.abs();
    if ticks < (CYCLE * 2 / 3) as f32 {
        return ((ticks / CYCLE as f32 * 2.0).powi(3)).clamp(0.0, 1.0);
    }
    ((CYCLE as f32 - ticks) / CYCLE as f32 * 3.0).clamp(0.0, 1.0)
}

impl Press {
    /// `PressingBehaviour.start`.
    pub fn start(&mut self, mode: Mode) {
        self.running = true;
        self.ticks = 0;
        self.mode = mode;
        self.finished = false;
    }

    /// `BasinOperatingBlockEntity.updateBasin`'s `currentRecipe = recipes.get(0)`, then
    /// `MechanicalPressBlockEntity.startProcessingBasin`.
    pub fn start_in_basin(&mut self, recipe: usize) {
        self.operator.recipe = Some(recipe);
        self.start(Mode::Basin);
    }

    /// `BasinOperatingBlockEntity.basinRemoved = true` set by a basin-like block
    /// (`SqueezeBasinBlockEntity.onEmptied`): at its next turn the press finds it and clears
    /// its basin link (`onBasinRemoved`), stopping the cycle and telling clients.
    pub fn clear_basin_link(&mut self) {
        self.operator.removed = true;
    }

    /// `MechanicalPressBlockEntity.onPressingCompleted`, after the tick that ended the cycle:
    /// `fits` says whether the recipe it pressed (`currentRecipe`) still fits its basin with
    /// nothing waiting at the spout; it is asked only over a basin.
    pub fn on_completed(&mut self, fits: impl FnOnce() -> bool) -> After {
        if self.mode == Mode::Basin && fits() {
            self.start(Mode::Basin);
            After::Restarted
        } else {
            After::Look
        }
    }

    /// `PressingBehaviour.tick` on the server for a running press turning at `speed`.
    pub fn tick(&mut self, speed: f32) -> Tick {
        if !self.running {
            return Tick::Moving;
        }
        let down = self.ticks == CYCLE / 2 && speed != 0.0;
        if self.ticks > CYCLE {
            self.finished = true;
            self.running = false;
            return Tick::Done;
        }
        let before = self.ticks;
        self.ticks += tick_speed(speed);
        if before < CYCLE / 2 && self.ticks >= CYCLE / 2 {
            self.ticks = CYCLE / 2;
        }
        if down { Tick::Down } else { Tick::Moving }
    }
}

/// What a press does once its cycle ended (`MechanicalPressBlockEntity.onPressingCompleted`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// Over a basin whose recipe still fits it starts the next cycle at once
    /// (`startProcessingBasin`), in the same turn.
    Restarted,
    /// Else it looks at its basin at its next turn (`basinChecker.scheduleUpdate`).
    Look,
}

/// What a depot does with its held stack under a press this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing this tick (`PASS`, or `HOLD` while the press runs); the stack's lock is set.
    Wait,
    /// The press starts its cycle on it (`start(Mode.BELT)`).
    Start,
    /// Press it now (`whenItemHeld` at the head's lowest point).
    Process,
}

/// `DepotBehaviour.tick` after the stack arrived, with `BeltPressingCallbacks`:
/// `onItemReceived` for an unlocked stack, `whenItemHeld` for a locked one (the depot asked
/// `BeltProcessingBehaviour.isBlocked` before, at its turn); `fits` says whether a pressing
/// recipe takes the stack.
pub fn depot_step(held: &mut Held, press: &Press, speed: f32, fits: bool) -> Step {
    if held.locked {
        if speed == 0.0 {
            held.locked = false;
            return Step::Wait;
        }
        if !press.running {
            // PASS: unlocked; next tick it is received again (and may start another cycle).
            held.locked = false;
            return Step::Wait;
        }
        if press.ticks != CYCLE / 2 {
            return Step::Wait;
        }
        if !fits {
            held.locked = false;
            return Step::Wait;
        }
        return Step::Process;
    }
    if speed == 0.0 {
        return Step::Wait;
    }
    if press.running {
        held.locked = true;
        return Step::Wait;
    }
    if !fits {
        return Step::Wait;
    }
    held.locked = true;
    Step::Start
}

/// The mod-message channel that brings presses' cycles to clients.
pub const CHANNEL: &str = "create:press";

const RECORD: usize = 12 + 1 + 4 + 1;

/// Presses' cycles as records of 18 bytes: position, running, cycle ticks, mode; at most
/// 30,000 bytes a message.
pub fn encode(all: &[([i32; 3], Press)]) -> Vec<Vec<u8>> {
    all.chunks(30_000 / RECORD)
        .map(|chunk| {
            let mut out = Vec::with_capacity(chunk.len() * RECORD);
            for (pos, p) in chunk {
                for v in pos {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.push(u8::from(p.running));
                out.extend_from_slice(&p.ticks.to_le_bytes());
                out.push(p.mode.index());
            }
            out
        })
        .collect()
}

pub fn decode(data: &[u8]) -> Vec<([i32; 3], Press)> {
    let i = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap());
    data.as_chunks::<RECORD>()
        .0
        .iter()
        .map(|r| {
            (
                [i(&r[0..4]), i(&r[4..8]), i(&r[8..12])],
                Press {
                    running: r[12] != 0,
                    ticks: i(&r[13..17]),
                    mode: Mode::from_index(r[17]),
                    finished: false,
                    ..Press::default()
                },
            )
        })
        .filter(|(pos, _)| crate::sane::place(*pos))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_speed_follows_create_s_lerp() {
        assert_eq!(
            [0.0, 1.0, 16.0, 32.0, 256.0, 512.0, -64.0].map(tick_speed),
            [0, 1, 2, 4, 30, 60, 8]
        );
    }

    #[test]
    fn the_head_goes_down_cubically_and_back_linearly() {
        assert_eq!(head_offset(0.0), 0.0);
        assert_eq!(head_offset(60.0), 0.125);
        assert_eq!(head_offset(120.0), 1.0);
        assert_eq!(head_offset(159.0), 1.0);
        assert_eq!(head_offset(200.0), 0.5);
        assert_eq!(head_offset(240.0), 0.0);
    }

    /// A depot holding two iron ingots under a press at 32 rpm (4 cycle ticks a tick): the
    /// stack is held, pressed once at the head's lowest point, then the rest starts again.
    #[test]
    fn a_depot_stack_is_pressed_one_at_a_time() {
        let mut held = Held::new(0, false);
        let mut press = Press::default();
        let speed = 32.0;
        assert_eq!(depot_step(&mut held, &press, speed, true), Step::Start);
        press.start(Mode::Belt);
        assert!(held.locked);
        let mut pressed_at = None;
        for tick in 1..200 {
            if depot_step(&mut held, &press, speed, true) == Step::Process {
                pressed_at.get_or_insert(tick);
            }
            if press.tick(speed) == Tick::Done {
                // 0 → 120 in 30 ticks, the 120 tick, 124 → 244 in 31 more, then done.
                assert_eq!((pressed_at, tick), (Some(31), 62));
                break;
            }
        }
        // The cycle ended: the locked stack is let go, then received again, and starts again.
        assert_eq!(depot_step(&mut held, &press, speed, true), Step::Wait);
        assert!(!held.locked);
        assert_eq!(depot_step(&mut held, &press, speed, true), Step::Start);
        // Nothing to press, or no speed: nothing happens.
        let mut other = Held::new(0, false);
        assert_eq!(
            depot_step(&mut other, &Press::default(), speed, false),
            Step::Wait
        );
        assert_eq!(
            depot_step(&mut other, &Press::default(), 0.0, true),
            Step::Wait
        );
    }

    /// `whenItemHeld`: a held stack no recipe takes, at the head's lowest point, is let go.
    #[test]
    fn a_held_stack_without_a_recipe_is_let_go_at_the_bottom() {
        let mut held = Held {
            locked: true,
            ..Held::new(0, false)
        };
        let press = Press {
            running: true,
            ticks: CYCLE / 2 - 4,
            mode: Mode::Belt,
            ..Press::default()
        };
        assert_eq!(depot_step(&mut held, &press, 32.0, false), Step::Wait);
        assert!(held.locked);
        let press = Press {
            ticks: CYCLE / 2,
            ..press
        };
        assert_eq!(depot_step(&mut held, &press, 32.0, false), Step::Wait);
        assert!(!held.locked);
    }

    #[test]
    fn finished_is_set_when_the_cycle_ends_and_cleared_on_start() {
        let mut press = Press::default();
        press.start(Mode::Belt);
        assert!(!press.finished);
        let mut last = Tick::Moving;
        while press.running {
            last = press.tick(512.0);
        }
        assert_eq!(last, Tick::Done);
        assert!(press.finished);
        press.start(Mode::World);
        assert!(!press.finished);
    }

    /// Ticks a press over a basin at 512 rpm until its cycle ends.
    fn run_to_the_end(press: &mut Press) {
        while press.tick(512.0) != Tick::Done {}
    }

    #[test]
    fn a_basin_press_whose_recipe_still_fits_restarts_at_once() {
        let mut press = Press::default();
        press.start(Mode::Basin);
        run_to_the_end(&mut press);
        assert!(!press.running);
        assert_eq!(press.on_completed(|| true), After::Restarted);
        // Running again from the start of the cycle, in the turn it ended.
        assert!(press.running);
        assert_eq!(
            (press.ticks, press.mode, press.finished),
            (0, Mode::Basin, false)
        );
    }

    #[test]
    fn a_basin_press_whose_recipe_no_longer_fits_looks_again() {
        let mut press = Press::default();
        press.start(Mode::Basin);
        run_to_the_end(&mut press);
        assert_eq!(press.on_completed(|| false), After::Look);
        assert!(!press.running);
        assert!(press.finished);
    }

    /// Over the ground or a belt the recipe is never asked about: the press only looks again.
    #[test]
    fn a_press_over_no_basin_never_asks_whether_a_recipe_fits() {
        for mode in [Mode::World, Mode::Belt] {
            let mut press = Press::default();
            press.start(mode);
            run_to_the_end(&mut press);
            assert_eq!(
                press.on_completed(|| panic!("no basin to match")),
                After::Look
            );
            assert!(!press.running);
        }
    }

    /// `PressingBehaviour.start` leaves `BasinOperatingBlockEntity`'s fields alone.
    #[test]
    fn starting_a_cycle_keeps_the_operator_s_state() {
        let mut press = Press::default();
        press.operator.checker.schedule();
        press.operator.removed = true;
        press.start(Mode::Belt);
        assert!((press.operator.checker.pending(), press.operator.removed) == (true, true));
    }

    /// `MechanicalPressBlockEntity.startProcessingBasin` with `updateBasin`'s `currentRecipe`.
    #[test]
    fn a_press_started_over_a_basin_keeps_the_recipe_it_looked_at() {
        let mut press = Press::default();
        press.start_in_basin(3);
        assert_eq!(press.operator.recipe, Some(3));
        assert_eq!((press.running, press.mode), (true, Mode::Basin));
        assert_eq!(Press::default().operator.recipe, None);
    }

    /// A basin-like addon block setting `basinRemoved`: the press keeps going until its next
    /// turn takes the flag (`BasinOperatingBlockEntity.tick`).
    #[test]
    fn clearing_the_basin_link_waits_for_the_next_turn() {
        let mut press = Press::default();
        press.start(Mode::Basin);
        press.clear_basin_link();
        assert!(press.operator.removed);
        assert!(press.running);
        assert!(press.operator.take_removed());
        assert!(!press.operator.removed);
    }

    /// `PressingBehaviour.tick`: the clang at the head's lowest point, its pitch rising with
    /// the speed, and the bonk over a belt at volume and pitch 1.
    #[test]
    fn a_press_clangs_at_the_bottom_and_bonks_on_a_belt() {
        assert_eq!(
            activation(0.0, false),
            vec![
                ("create:mechanical_press_activation", 0.0625, 0.75),
                (
                    "create:mechanical_press_activation_compounded_1",
                    0.25,
                    0.75
                ),
            ]
        );
        assert_eq!(
            activation(256.0, false),
            vec![
                ("create:mechanical_press_activation", 0.0625, 1.0),
                ("create:mechanical_press_activation_compounded_1", 0.25, 1.0),
            ]
        );
        assert_eq!(activation(-128.0, false)[0].2, 0.75 + 128.0 / 1024.0);
        assert_eq!(
            activation(512.0, true),
            vec![
                ("create:mechanical_press_activation_belt", 0.75, 1.0),
                (
                    "create:mechanical_press_activation_belt_compounded_1",
                    0.15,
                    0.75
                ),
            ]
        );
    }

    /// The head is down for one tick (`Tick::Down`) in the middle of the cycle, after which the
    /// clang plays, and the cycle ends 120 ticks later.
    #[test]
    fn the_head_is_down_once_in_the_middle_of_a_cycle() {
        let mut press = Press::default();
        press.start(Mode::World);
        let mut downs = 0;
        let mut ticks = 0;
        loop {
            ticks += 1;
            match press.tick(32.0) {
                Tick::Down => downs += 1,
                Tick::Done => break,
                Tick::Moving => {}
            }
            assert!(ticks < 1000, "the cycle ends");
        }
        assert_eq!(downs, 1);
        assert!(ticks < 100, "the cycle ran {ticks} ticks");
    }

    #[test]
    fn cycles_round_trip() {
        let all = vec![(
            [-3, 64, 9],
            Press {
                running: true,
                ticks: 120,
                mode: Mode::Belt,
                ..Press::default()
            },
        )];
        assert_eq!(decode(&encode(&all)[0]), all);
    }
}
