//! The palettes' connected pillars (`ConnectedPillarBlock`): each column of the same pillar
//! publishes one connection group from where it starts and ends (`create_engine::pillar`), so
//! the pillars' connected-texture rules join a column's sides only to a column level with it,
//! as Create's `north`/`south`/`east`/`west` states do. Groups are never saved: a column loaded
//! from disk is found again in its chunk's sections, and a pillar placed or broken publishes the
//! columns it touches again, on the next level tick.

use super::{block_of, states, with};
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
        for pos in found(lv, chunk) {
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

/// The pillars standing in a loaded chunk, read from the sections whose palette holds one.
fn found(lv: &ServerLevel<'_>, chunk: [i32; 2]) -> Vec<[i32; 3]> {
    let host = &*lv.host;
    let Some(c) = lv.level.chunk_ref(host, chunk) else {
        return Vec::new();
    };
    let mut snapshot = None;
    let mut out = Vec::new();
    for b in PILLARS {
        let key = states::key(b);
        let Some(sections) = c.sections_with_block(host, key) else {
            continue;
        };
        if sections.is_empty() {
            continue;
        }
        let Some(snap) = snapshot.get_or_insert_with(|| c.snapshot(host)).as_ref() else {
            return out;
        };
        let bottom = snap.min_y() >> 4;
        for y in sections {
            let Some(section) = usize::try_from(y - bottom)
                .ok()
                .and_then(|i| snap.section(i))
            else {
                continue;
            };
            for ly in 0..16u8 {
                for lz in 0..16u8 {
                    for lx in 0..16u8 {
                        if section
                            .block_state(lx, ly, lz)
                            .is_some_and(|s| s.block() == key)
                        {
                            out.push([
                                chunk[0] * 16 + i32::from(lx),
                                y * 16 + i32::from(ly),
                                chunk[1] * 16 + i32::from(lz),
                            ]);
                        }
                    }
                }
            }
        }
    }
    out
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
