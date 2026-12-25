//! Create's gantry (`GantryShaftBlock`, `GantryShaftBlockEntity`, `GantryCarriageBlockEntity`,
//! `GantryContraptionEntity`): a carriage on a line of gantry shafts carries the block in front
//! of it (and what holds on to that) along the shafts at their turning speed, and puts it all
//! back at the end of the line or when the shafts stop.

use crate::kinetics::Dir;

/// `GantryShaftBlock.neighborChanged` and `shouldBePowered`: the shafts of the line through
/// `start`, all facing the same way along their axis, and whether the line is powered — a shaft
/// of it has a redstone signal, and only then. A position with no shaft of that facing (`shaft`)
/// ends the line, as Java's `isLoaded` stop and its checks do.
pub fn line_power(
    start: [i32; 3],
    facing: Dir,
    shaft: impl Fn([i32; 3]) -> Option<(Dir, bool)>,
    signal: impl Fn([i32; 3]) -> bool,
) -> (Vec<[i32; 3]>, bool) {
    let mut line = vec![start];
    for d in [facing, facing.opposite()] {
        let o = d.offset();
        let mut at = start;
        loop {
            at = [at[0] + o[0], at[1] + o[1], at[2] + o[2]];
            match shaft(at) {
                Some((f, _)) if f == facing => line.push(at),
                _ => break,
            }
        }
    }
    let powered = line.iter().any(|p| signal(*p));
    (line, powered)
}

/// `GantryShaftBlock.Part`: where a shaft is in its line, along its facing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Start,
    Middle,
    End,
    Single,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Part::Start => "start",
            Part::Middle => "middle",
            Part::End => "end",
            Part::Single => "single",
        }
    }

    pub fn read(name: &str) -> Option<Part> {
        [Part::Start, Part::Middle, Part::End, Part::Single]
            .into_iter()
            .find(|p| p.name() == name)
    }

    /// Whether the line goes on ahead (along the facing) and behind.
    pub fn sides(self) -> (bool, bool) {
        (
            matches!(self, Part::Start | Part::Middle),
            matches!(self, Part::End | Part::Middle),
        )
    }

    /// `updateShape` settled: a shaft of the same facing ahead (along the facing) and behind.
    pub fn of(ahead: bool, behind: bool) -> Part {
        match (ahead, behind) {
            (true, true) => Part::Middle,
            (true, false) => Part::Start,
            (false, true) => Part::End,
            (false, false) => Part::Single,
        }
    }
}

/// `getPinionMovementSpeed`: blocks a tick along the shaft's facing, `convertToLinear(-speed)`
/// held to ±0.49.
pub fn pinion_speed(rpm: f32) -> f32 {
    (-rpm / 512.0).clamp(-0.49, 0.49)
}

/// `canAssembleOn`: a carriage may start or go on from this shaft.
pub fn can_assemble_on(part: Part, powered: bool, speed: f32) -> bool {
    if powered {
        return false;
    }
    match part {
        Part::End => speed < 0.0,
        Part::Middle => speed != 0.0,
        Part::Start => speed > 0.0,
        Part::Single => false,
    }
}

/// `GantryCarriageBlock.canSurvive`: the block behind the carriage is a gantry shaft, of which
/// `shaft` is the facing, not along the carriage's own axis.
pub fn carriage_survives(facing: Dir, shaft: Option<Dir>) -> bool {
    shaft.is_some_and(|s| s.axis() != facing.axis())
}

/// `GantryCarriageBlock.cycleAxisIfNecessary`: a carriage's `AXIS_ALONG_FIRST_COORDINATE`, from
/// `along`, turned when its pinion does not mesh with the gantry shaft behind it, of which
/// `shaft` is the facing.
pub fn carriage_along_first(facing: Dir, along: bool, shaft: Option<Dir>) -> bool {
    let turns = shaft.is_some_and(|s| {
        s.axis() != facing.axis() && s.axis() == crate::parts::directional_axis(facing, along)
    });
    along != turns
}

/// `GantryShaftBlock.shouldBePowered`: by a signal, or by a powered shaft ahead or behind facing
/// the same way. `shaft` gives the facing and power of a gantry shaft beside it.
pub fn shaft_powered(
    facing: Dir,
    signal: bool,
    shaft: impl Fn(Dir) -> Option<(Dir, bool)>,
) -> bool {
    signal
        || [facing, facing.opposite()]
            .into_iter()
            .any(|d| shaft(d) == Some((facing, true)))
}

/// A moving gantry: where its carriage started, the shaft line's facing, how far along it has
/// gone and how fast, and its blocks (offsets from the start, states).
#[derive(Clone, Debug, PartialEq)]
pub struct Moving {
    pub start: [i32; 3],
    /// Which of those that started there it is, from 1: with `start`, its [`Moving::key`].
    pub nth: i32,
    pub carriage_facing: Dir,
    pub shaft_facing: Dir,
    pub offset: f32,
    /// None until its clients were told of it, as after a load.
    pub per_tick: Option<f32>,
    /// `axisMotion`: the speed its shaft last gave it, held or not; 0 after a load.
    pub axis_motion: f32,
    pub blocks: Vec<([i32; 3], u32)>,
    /// Its actors, glue and turned-off actor kinds.
    pub carried: crate::actors::Carried,
    /// `sequencedOffsetLimit`: how far the turn by distance its shaft had when it started still
    /// lets it go (`limitMovement`), none for no limit; saved with it.
    pub limit: Option<f32>,
}

/// Above any level: how far apart the keys of gantries that started at one block are.
const KEY_STEP: i32 = 1 << 12;

/// What the `nth` gantry from `start` is known by (its contraption's entity in Create): in the
/// same column, so that it is saved with it, and never where a block is.
pub fn key(start: [i32; 3], nth: i32) -> [i32; 3] {
    [start[0], start[1] + nth * KEY_STEP, start[2]]
}

/// The start and the number [`key`] made `key` of; 0 for a block's position.
pub fn started(key: [i32; 3]) -> ([i32; 3], i32) {
    let nth = (key[1] + KEY_STEP / 2).div_euclid(KEY_STEP);
    ([key[0], key[1] - nth * KEY_STEP, key[2]], nth)
}

/// The longest way a gantry's clients are told of at once.
const LONGEST: i32 = 1024;

/// The shaft under a moving carriage, as `checkPinionShaft` reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shaft {
    pub facing: Dir,
    pub part: Part,
    pub powered: bool,
    pub speed: f32,
}

/// What a tick of a moving gantry does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Moves on at this many blocks a tick along the shaft facing.
    Move(f32),
    /// Stops and goes back into the world (`disassemble`).
    Stop,
}

impl Moving {
    /// What it carries, its collider, its clients' drawing and their clicks go by.
    pub fn key(&self) -> [i32; 3] {
        key(self.start, self.nth)
    }

    /// The shaft it started on, whose block entity its clients are told through.
    pub fn start_shaft(&self) -> [i32; 3] {
        let b = self.carriage_facing.opposite().offset();
        [0, 1, 2].map(|i| self.start[i] + b[i])
    }

    /// The carriage's block now (`BlockPos.containing(anchor + .5)`).
    pub fn carriage(&self) -> [i32; 3] {
        let o = self.shaft_facing.offset();
        let d = self.offset.round() as i32;
        [
            self.start[0] + o[0] * d,
            self.start[1] + o[1] * d,
            self.start[2] + o[2] * d,
        ]
    }

    /// The shaft it rides on now.
    pub fn shaft_pos(&self) -> [i32; 3] {
        let c = self.carriage();
        let b = self.carriage_facing.opposite().offset();
        [c[0] + b[0], c[1] + b[1], c[2] + b[2]]
    }

    /// `checkPinionShaft`: no shaft, a powered or still one stops it; past the middle of a
    /// shaft it can't go on from, it stops there; else it moves at that shaft's speed.
    pub fn step(&self, shaft: Option<Shaft>) -> Step {
        let Some(s) = shaft else {
            return Step::Stop;
        };
        let v = pinion_speed(s.speed);
        if s.powered || v == 0.0 {
            return Step::Stop;
        }
        // Along the line's facing, in blocks from the start's centre.
        let sign = if s.facing == self.shaft_facing {
            1.0
        } else {
            -1.0
        };
        let v = v * sign;
        let current = self.offset + 0.5;
        let next = current + v;
        let crossing = (current.floor() + 0.5 < next) != (v < 0.0);
        if crossing && !can_assemble_on(s.part, s.powered, pinion_speed(s.speed)) {
            return Step::Stop;
        }
        Step::Move(match self.limit {
            Some(l) => v.clamp(-l, l),
            None => v,
        })
    }

    /// The offsets it can get to on its way: the last shaft of its line that `shaft` knows, by
    /// facing and part, and its limit. A client's `checkPinionShaft` stops it there before the
    /// server's does. Where `known` isn't, the line may go on.
    pub fn reach(
        &self,
        shaft: impl Fn([i32; 3]) -> Option<(Dir, Part)>,
        known: impl Fn([i32; 3]) -> bool,
    ) -> (f32, f32) {
        let v = self.per_tick.unwrap_or(0.0);
        let way = if v < 0.0 { -1 } else { 1 };
        let at = self.offset.round() as i32;
        let [from, o] = [self.shaft_pos(), self.shaft_facing.offset()];
        let end = (0..LONGEST).find_map(|n| {
            let p = [0, 1, 2].map(|i| from[i] + o[i] * way * n);
            if !known(p) {
                return Some(None);
            }
            let ends = shaft(p).is_none_or(|(facing, part)| {
                let v = if facing == self.shaft_facing { v } else { -v };
                !can_assemble_on(part, false, v)
            });
            ends.then_some(Some((at + way * n) as f32))
        });
        let end = end
            .flatten()
            .map_or(LONGEST as f32, |e| (e - self.offset).abs());
        let most = self.limit.map_or(end, |l| l.min(end));
        if way < 0 {
            (self.offset - most, self.offset)
        } else {
            (self.offset, self.offset + most)
        }
    }

    /// Its shaft gives it `v` now. Whether that turns it round, or stops it, so that its actors
    /// stop (`GantryContraptionEntity.tickContraption`).
    pub fn driven(&mut self, v: f32) -> bool {
        let sign = |v: f32| (v > 0.0) as i32 - (v < 0.0) as i32;
        let before = std::mem::replace(&mut self.axis_motion, v);
        before != 0.0 && sign(before) != sign(v)
    }

    /// Moved `v` this tick: the limit is used up as it goes.
    pub fn moved(&mut self, v: f32) {
        self.offset += v;
        if let Some(l) = self.limit.filter(|l| *l > 0.0) {
            self.limit = Some((l - v.abs()).max(0.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_powers_the_whole_line_and_only_a_signal_keeps_it_powered() {
        // Six shafts along east at x 0..=5, the far one facing the other way on the same axis.
        let facing = |x: i32| match x {
            6 => Some((Dir::West, false)),
            0..=5 => Some((Dir::East, false)),
            _ => None,
        };
        let signal = |x: i32| x == 0;
        let (line, powered) = line_power([0, 0, 0], Dir::East, |p| facing(p[0]), |p| signal(p[0]));
        assert_eq!(line, (0..=5).map(|x| [x, 0, 0]).collect::<Vec<_>>());
        assert!(powered, "the lever at one end powers every shaft");
        // Lifting the lever leaves the line unpowered, the second shaft's own signal aside.
        let (line, powered) = line_power([0, 0, 0], Dir::East, |p| facing(p[0]), |p| p[0] == 5);
        assert_eq!(line.len(), 6);
        assert!(powered, "a signal anywhere in the line keeps it powered");
        let (_, powered) = line_power([3, 0, 0], Dir::East, |p| facing(p[0]), |_| false);
        assert!(!powered);
        // A shaft facing the other way ends the line.
        let (line, _) = line_power([6, 0, 0], Dir::West, |p| facing(p[0]), |_| false);
        assert_eq!(line, [[6, 0, 0]]);
        // So does a gap: nothing of the line past it hears of the change.
        let (line, _) = line_power(
            [0, 0, 0],
            Dir::East,
            |p| facing(p[0]).filter(|_| p[0] != 2),
            |_| false,
        );
        assert_eq!(line, [[0, 0, 0], [1, 0, 0]]);
    }

    #[test]
    fn a_carriage_turns_its_pinion_to_the_shaft_and_a_shaft_takes_its_lines_power() {
        for facing in Dir::ALL {
            for shaft in Dir::ALL.into_iter().filter(|s| s.axis() != facing.axis()) {
                for along in [true, false] {
                    let a = carriage_along_first(facing, along, Some(shaft));
                    let pinion = crate::parts::directional_axis(facing, a);
                    assert!(pinion != shaft.axis() && pinion != facing.axis());
                }
            }
            assert!(carriage_along_first(facing, true, None));
            assert!(!carriage_along_first(facing, false, Some(facing)));
        }
        let ahead = |d: Dir| (d == Dir::East).then_some((Dir::East, true));
        assert!(shaft_powered(Dir::East, false, ahead));
        assert!(shaft_powered(Dir::North, true, |_| None));
        assert!(!shaft_powered(Dir::North, false, ahead));
        assert!(!shaft_powered(Dir::East, false, |_| Some((
            Dir::West,
            true
        ))));
    }

    #[test]
    fn gantries_from_one_block_have_keys_of_their_own_where_no_block_is() {
        for y in [-2032, -1, 0, 64, 2031] {
            let start = [-7, y, 9];
            assert_eq!(started(start), (start, 0));
            let keys = [1, 2, 300].map(|n| key(start, n));
            for (k, n) in keys.into_iter().zip([1, 2, 300]) {
                assert_eq!(started(k), (start, n));
                assert_eq!((k[0], k[2]), (-7, 9), "saved with the column it started in");
                assert!(k[1] > 2031);
            }
        }
    }

    #[test]
    fn a_carriage_survives_only_on_a_shaft_across_its_facing() {
        assert!(carriage_survives(Dir::Up, Some(Dir::East)));
        assert!(carriage_survives(Dir::North, Some(Dir::Up)));
        assert!(!carriage_survives(Dir::Up, Some(Dir::Down)));
        assert!(!carriage_survives(Dir::East, Some(Dir::West)));
        assert!(!carriage_survives(Dir::Up, None));
    }

    #[test]
    fn a_carriage_runs_the_line_and_stops_on_its_last_shaft() {
        assert_eq!(Part::of(true, false), Part::Start);
        assert_eq!(Part::of(false, true), Part::End);
        // -64 rpm: 0.125 blocks a tick toward the shafts' facing.
        assert_eq!(pinion_speed(-64.0), 0.125);
        assert!(can_assemble_on(Part::Start, false, 0.125));
        assert!(!can_assemble_on(Part::End, false, 0.125));
        assert!(!can_assemble_on(Part::Middle, true, 0.125));
        // Shafts at offsets 0..=4 along east: start, three middles, end.
        let mut g = Moving {
            start: [0, 0, 0],
            nth: 1,
            carriage_facing: Dir::Up,
            shaft_facing: Dir::East,
            offset: 0.0,
            per_tick: None,
            axis_motion: 0.0,
            blocks: vec![],
            carried: Default::default(),
            limit: None,
        };
        let shaft_at = |i: i32| Shaft {
            facing: Dir::East,
            part: match i {
                0 => Part::Start,
                4 => Part::End,
                _ => Part::Middle,
            },
            powered: false,
            speed: -64.0,
        };
        let mut ticks = 0;
        loop {
            let i = g.carriage()[0];
            match g.step((0..=4).contains(&i).then(|| shaft_at(i))) {
                Step::Move(v) => g.offset += v,
                Step::Stop => break,
            }
            ticks += 1;
            assert!(ticks < 100);
        }
        // It ends on the last shaft, at its middle.
        assert_eq!(g.carriage(), [4, 0, 0]);
        assert!((g.offset - 4.0).abs() < 0.13, "{}", g.offset);
        assert_eq!(g.shaft_pos(), [4, -1, 0]);
    }

    #[test]
    fn a_gantry_s_client_stops_it_at_the_end_of_its_line() {
        let goes = |offset, v, limit| Moving {
            start: [0, 0, 0],
            nth: 1,
            carriage_facing: Dir::Up,
            shaft_facing: Dir::East,
            offset,
            per_tick: Some(v),
            axis_motion: 0.0,
            blocks: vec![],
            carried: Default::default(),
            limit,
        };
        let line = |facing: Dir| {
            move |p: [i32; 3]| {
                let part = match p[0] {
                    0 => Part::of(facing == Dir::East, facing == Dir::West),
                    1..=3 => Part::Middle,
                    4 => Part::of(facing == Dir::West, facing == Dir::East),
                    _ => return None,
                };
                (p[1] == -1).then_some((facing, part))
            }
        };
        for facing in [Dir::East, Dir::West] {
            let reach = |g: &Moving| g.reach(line(facing), |_| true);
            assert_eq!(reach(&goes(1.25, 0.5, None)), (1.25, 4.0), "{facing:?}");
            assert_eq!(reach(&goes(3.25, -0.5, None)), (0.0, 3.25), "{facing:?}");
            assert_eq!(reach(&goes(1.25, 0.5, Some(2.0))), (1.25, 3.25));
            assert_eq!(reach(&goes(1.25, 0.5, Some(8.0))), (1.25, 4.0));
            // The rest of the line isn't loaded.
            let (_, far) = goes(1.25, 0.5, None).reach(line(facing), |p| p[0] < 3);
            assert!(far > 1000.0);
        }
    }
}
