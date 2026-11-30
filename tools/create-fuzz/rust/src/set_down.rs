//! Belt segments set down directly (`Level.setBlock`, as a schematic, a command or a landing
//! does), beside standing belts: each runs `BeltBlock.initBelt` at its first tick, joining a
//! belt it leads into, forming a chain of its own, or breaking with its drops, and
//! `BeltBlock.onRemove` takes down what it was part of.
use crate::{
    actions::Action,
    generate::Rng,
    scenario::{Change, Placed, Pos, Scenario},
    transport::{Input, Stack},
};

const PARTS: [&str; 4] = ["start", "middle", "end", "pulley"];
const FACINGS: [&str; 4] = ["north", "south", "west", "east"];

fn segment(facing: &str, part: &str) -> String {
    format!(
        "create:belt[casing=false,facing={facing},part={part},slope=horizontal,waterlogged=false]"
    )
}

fn state(tick: u32, pos: Pos, s: String) -> Change {
    Change {
        tick,
        pos,
        action: None,
        state: Some(s),
        motor: None,
        turn: None,
    }
}

fn drop_on(tick: u32, pos: Pos, item: &str, count: u8) -> Change {
    Change {
        tick,
        pos,
        action: Some(Action::Item {
            input: Input::DropOn {
                stack: Stack {
                    item: item.into(),
                    count,
                },
            },
        }),
        state: None,
        motor: None,
        turn: None,
    }
}

/// One step along `facing`.
fn step(facing: &str) -> Pos {
    match facing {
        "north" => [0, 0, -1],
        "south" => [0, 0, 1],
        "west" => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

fn at(from: Pos, along: Pos, k: i32) -> Pos {
    [0, 1, 2].map(|i| from[i] + along[i] * k)
}

pub fn generate(seed: u64) -> Scenario {
    let mut r = Rng::new(seed);
    let mut sc = Scenario {
        version: 3,
        seed,
        ticks: 0,
        day_time: 0,
        checkpoints: vec![],
        blocks: vec![],
        events: vec![],
    };
    // A standing belt along z from the origin, its segments set down together so it forms at
    // their first tick, a motor on its START turning it or not, holding a few stacks.
    let length = 2 + r.below(3) as i32;
    let facing = *r.pick(&["south", "north"]);
    let along = step(facing);
    let start: Pos = [0, 8, if facing == "south" { 0 } else { length - 1 }];
    let cells: Vec<Pos> = (0..length).map(|k| at(start, along, k)).collect();
    sc.blocks.push(Placed {
        pos: [start[0] - 1, start[1], start[2]],
        state: "create:creative_motor[facing=east]".into(),
        motor: Some(*r.pick(&[16, -16, 0])),
    });
    for (k, p) in cells.iter().enumerate() {
        let part = match k {
            0 => "start",
            k if k as i32 == length - 1 => "end",
            _ => "middle",
        };
        sc.events.push(state(4, *p, segment(facing, part)));
    }
    let items = ["minecraft:iron_ingot", "minecraft:diamond"];
    for k in 0..r.below(3) {
        let p = cells[r.below(length as u32) as usize];
        sc.events
            .push(drop_on(8 + 2 * k, p, r.pick(&items), 1 + r.below(8) as u8));
    }
    // Segments set down in a run of one to three, in front of the belt, behind it, beside it
    // or on their own, each part and facing picked.
    let mut tick = 20;
    for _ in 0..1 + r.below(2) {
        let n = 1 + r.below(3) as i32;
        let run_facing = *r.pick(&FACINGS);
        let run = step(run_facing);
        let first = match r.below(4) {
            0 => at(cells[0], along, -n),
            1 => at(cells[length as usize - 1], along, 1),
            2 => [1, 8, cells[r.below(length as u32) as usize][2]],
            _ => [4, 8, 4],
        };
        let parts: Vec<&str> = if r.chance(0.5) {
            (0..n)
                .map(|k| match k {
                    0 => "start",
                    k if k == n - 1 => "end",
                    _ => "middle",
                })
                .collect()
        } else {
            (0..n).map(|_| *r.pick(&PARTS)).collect()
        };
        // The run is set down along its own facing from `first`.
        for (k, part) in parts.iter().enumerate() {
            let p = at(first, run, k as i32);
            if cells.contains(&p) {
                continue;
            }
            sc.events.push(state(tick, p, segment(run_facing, part)));
        }
        sc.checkpoints.extend([tick + 1, tick + 2]);
        tick += 20;
    }
    sc.ticks = tick + crate::generate::SETTLE;
    sc.events.sort_by_key(|e| e.tick);
    sc.checkpoints.sort_unstable();
    sc.checkpoints.dedup();
    sc
}
