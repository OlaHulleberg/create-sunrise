//! What a structure's working blocks are in the middle of (`MovementContext.writeToNBT`), saved
//! beside the structure's blocks, from which the actors themselves are found again.

use crate::platform::{Compound, Tag};
use create_engine::actors::{Breaking, Carried, Context};

const ACTORS: &str = "Actors";
const AT: &str = "Pos";
const POSITION: &str = "Position";
const MOTION: &str = "Motion";
const RELATIVE: &str = "RelativeMotion";
const STALL: &str = "Stall";
const FIRST: &str = "FirstMovement";
const BREAKING: &str = "BreakingPos";
const PROGRESS: &str = "Progress";
const NEXT: &str = "TicksUntilNextProgress";
const WAITING: &str = "WaitingTicks";
const LAST: &str = "LastPos";
const REFERENCE: &str = "ReferencePos";
const WORKING: &str = "WorkingPos";
const TIMER: &str = "Timer";
const STATIONARY: &str = "StationaryTimer";
/// A basin has tipped out, a door has shut.
const DONE: &str = "Done";

/// The working blocks of `carried` as they are now, or as a save left them where they are not
/// found again yet, into its structure's saved compound.
pub(super) fn save(c: &mut Compound, carried: &Carried) {
    let now = carried.actors.iter().map(|a| (a.local, a.context()));
    let list: Vec<Tag> = now
        .chain(carried.contexts.iter().cloned())
        .filter(|(_, c)| *c != Context::default())
        .map(|(o, c)| to_nbt(o, c))
        .collect();
    let list = (!list.is_empty()).then_some(Tag::List(list));
    crate::glue::put_or_remove(c, ACTORS, list);
}

/// What [`save`] wrote, for the working blocks once they are found again (`Carried::contexts`).
pub(super) fn load(c: &Compound) -> Vec<([i32; 3], Context)> {
    let Some(Tag::List(list)) = c.get(&ACTORS.into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(t) = t else { return None };
            Some((cell(t, AT)?, from_nbt(t)))
        })
        .collect()
}

fn to_nbt(at: [i32; 3], now: Context) -> Tag {
    let mut c = Compound::new();
    let mut cell = |key: &str, p: Option<[i32; 3]>| {
        if let Some(p) = p {
            c.insert(key.into(), Tag::IntArray(p.to_vec()));
        }
    };
    cell(AT, Some(at));
    cell(BREAKING, now.breaking.map(|b| b.pos));
    cell(LAST, now.waiting.map(|w| w.1));
    cell(REFERENCE, now.reference);
    cell(WORKING, now.working);
    let vector = |v: [f64; 3]| Tag::List(v.map(|v| Tag::Double(v.to_bits())).to_vec());
    if let Some(p) = now.position {
        c.insert(POSITION.into(), vector(p));
    }
    c.insert(MOTION.into(), vector(now.motion));
    c.insert(RELATIVE.into(), vector(now.relative_motion));
    c.insert(STALL.into(), Tag::Byte(i8::from(now.stall)));
    c.insert(FIRST.into(), Tag::Byte(i8::from(now.first_movement)));
    if now.done {
        c.insert(DONE.into(), Tag::Byte(1));
    }
    let numbers = [
        (PROGRESS, now.breaking.map_or(0, |b| b.progress)),
        (NEXT, now.breaking.map_or(0, |b| b.ticks_until)),
        (WAITING, now.waiting.map_or(0, |w| w.0)),
        (TIMER, now.timer),
        (STATIONARY, now.stationary),
    ];
    for (key, n) in numbers {
        if n != 0 {
            c.insert(key.into(), Tag::Int(n));
        }
    }
    Tag::Compound(c)
}

fn from_nbt(c: &Compound) -> Context {
    let number = |key: &str| match c.get(&key.into()) {
        Some(Tag::Int(n)) => *n,
        _ => 0,
    };
    let set = |key: &str| matches!(c.get(&key.into()), Some(Tag::Byte(n)) if *n != 0);
    Context {
        position: vector(c, POSITION),
        motion: vector(c, MOTION).unwrap_or_default(),
        relative_motion: vector(c, RELATIVE).unwrap_or_default(),
        stall: set(STALL),
        first_movement: set(FIRST),
        breaking: cell(c, BREAKING).map(|pos| Breaking {
            pos,
            progress: number(PROGRESS),
            ticks_until: number(NEXT),
        }),
        waiting: cell(c, LAST).map(|p| (number(WAITING), p)),
        reference: cell(c, REFERENCE),
        working: cell(c, WORKING),
        timer: number(TIMER),
        stationary: number(STATIONARY),
        done: set(DONE),
    }
}

fn cell(c: &Compound, key: &str) -> Option<[i32; 3]> {
    match c.get(&key.into()) {
        Some(Tag::IntArray(v)) => v.as_slice().try_into().ok(),
        _ => None,
    }
}

fn vector(c: &Compound, key: &str) -> Option<[f64; 3]> {
    let Some(Tag::List(v)) = c.get(&key.into()) else {
        return None;
    };
    let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = v.as_slice() else {
        return None;
    };
    Some([x, y, z].map(|v| f64::from_bits(*v)))
}
