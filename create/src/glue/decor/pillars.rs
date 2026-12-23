//! The palettes' connected pillars (`ConnectedPillarBlock`): each column of the same pillar
//! publishes one connection group from where it starts and ends (`create_engine::pillar`), so
//! the pillars' connected-texture rules join a column's sides only to a column level with it,
//! as Create's `north`/`south`/`east`/`west` states do. Groups are never saved: a column loaded
//! from disk is found again in its chunk's sections, and a pillar placed or broken publishes the
//! columns it touches again, on the next level tick.

use super::{block_of, with};
use crate::glue::server::ServerLevel;
use create_engine::kinetics::Axis;
use create_engine::pillar::{PILLARS, column, group, is_pillar, positions};
use std::collections::HashSet;

/// A pillar was placed or broken at `pos` in level `dim`, or replaced.
pub(super) fn changed(dim: usize, pos: [i32; 3]) {
    with(dim, |d| d.pillar_checks.push(pos));
}

/// A column came in: its pillars are found on the next tick.
pub(super) fn chunk_loaded(dim: usize, chunk: [i32; 2]) {
    with(dim, |d| d.pillar_chunks.push(chunk));
}

pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    let (chunks, checks) = with(lv.dim, |d| {
        (
            std::mem::take(&mut d.pillar_chunks),
            std::mem::take(&mut d.pillar_checks),
        )
    });
    if chunks.is_empty() && checks.is_empty() {
        return;
    }
    let mut done = HashSet::new();
    for chunk in chunks {
        for (pos, _) in lv.standing(chunk, &PILLARS) {
            publish(lv, pos, &mut done);
        }
    }
    for pos in checks {
        publish(lv, pos, &mut done);
        // The columns it ended or joined: the pillars beside it along their own axis.
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for d in [-1, 1] {
                let mut p = pos;
                p[axis as usize] = p[axis as usize].saturating_add(d);
                if pillar_at(lv, p).is_some_and(|(_, a)| a == axis) {
                    publish(lv, p, &mut done);
                }
            }
        }
    }
}

fn pillar_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(create_engine::Block, Axis)> {
    let (b, info) = block_of(lv.block(pos))?;
    is_pillar(b).then_some((b, info.axis?))
}

/// `updateColumn`: the column through the pillar at `pos` gets its group, each of its blocks
/// once a tick.
fn publish(lv: &mut ServerLevel<'_>, pos: [i32; 3], done: &mut HashSet<[i32; 3]>) {
    if done.contains(&pos) {
        return;
    }
    let Some((b, axis)) = pillar_at(lv, pos) else {
        return;
    };
    let ends = column(pos, axis, |p| {
        lv.is_loaded(p).then(|| pillar_at(lv, p) == Some((b, axis)))
    });
    let g = group(b, axis, ends);
    for p in positions(pos, axis, ends) {
        done.insert(p);
        let _ = lv.level.set_connection_group(&mut *lv.host, p, Some(g));
    }
}
