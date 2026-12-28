//! The brackets on a girder's ends (`ConnectedGirderModel`): on each side a girder or a girder
//! encased shaft is connected to (`GirderBlock.isConnected`), Create's bracket model is drawn as
//! part of the block's mesh.
//!
//! Create works the sides out as it meshes the block. Here the section mesher, which looks at
//! a section again whenever a block in or beside it changes, tells which girders it met, and the
//! client's next ticks give each its models.

use super::add;
use super::girders;
use crate::glue::states;
use crate::platform::{
    BlockShapeKind, ClientHost, LevelRef, ModelRef, SectionGeometry, SectionGeometryContext, Tag,
};
use create_engine::decor;
use create_engine::kinetics::{Axis, Dir};
use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

/// `AllPartialModels.METAL_GIRDER_BRACKETS`.
const MODELS: [(Dir, &str); 4] = [
    (Dir::North, "create:block/metal_girder/bracket_north"),
    (Dir::South, "create:block/metal_girder/bracket_south"),
    (Dir::West, "create:block/metal_girder/bracket_west"),
    (Dir::East, "create:block/metal_girder/bracket_east"),
];

/// How many girders are looked at in a tick, so that a large build coming into view takes some
/// ticks and not one long one.
const A_TICK: usize = 512;

/// The girders the mesher met since they were last looked at.
static MET: Mutex<Option<HashSet<[i32; 3]>>> = Mutex::new(None);

fn met<R>(f: impl FnOnce(&mut HashSet<[i32; 3]>) -> R) -> R {
    let mut met = MET.lock().unwrap_or_else(PoisonError::into_inner);
    f(met.get_or_insert_default())
}

pub(super) fn models(models: &mut Vec<String>) {
    models.extend(MODELS.iter().map(|(_, id)| (*id).to_owned()));
}

pub(super) fn client_forget() {
    met(HashSet::clear);
}

/// The bracket on the block at `pos` was told of anew (`BracketedBlockEntityBehaviour.read`'s
/// `Redraw`): no block changed, so the mesher does not look at the girders beside it.
pub(super) fn bracket_told(pos: [i32; 3]) {
    met(|m| m.extend(MODELS.iter().map(|(d, _)| add(pos, *d))));
}

/// Finds the girders of each section as it is meshed; it adds no geometry itself.
pub(crate) struct Finder;

impl SectionGeometry for Finder {
    fn add(&self, origin: [i32; 3], context: &mut dyn SectionGeometryContext) {
        let blocks = girders::blocks();
        let level = context.level();
        let mut found = Vec::new();
        for i in 0..4096 {
            let pos = [
                origin[0] + (i & 15),
                origin[1] + (i >> 8),
                origin[2] + (i >> 4 & 15),
            ];
            if blocks.contains(&level.block_state(pos).block()) {
                found.push(pos);
            }
        }
        if !found.is_empty() {
            met(|m| m.extend(found));
        }
    }
}

pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let batch: Vec<[i32; 3]> = met(|m| {
        let batch: Vec<_> = m.iter().take(A_TICK).copied().collect();
        for pos in &batch {
            m.remove(pos);
        }
        batch
    });
    if batch.is_empty() {
        return;
    }
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let models = MODELS.map(|(d, id)| {
        let id = crate::platform::Identifier::parse(id).ok();
        (d, id.and_then(|id| host.render_assets().model(&id).ok()))
    });
    for pos in batch {
        let Some(sides) = connected(&*host, level, pos) else {
            continue;
        };
        let shown: Vec<ModelRef> = (models.iter())
            .filter(|(d, _)| sides.contains(d))
            .filter_map(|(_, model)| *model)
            .collect();
        let _ = host.set_block_extra_models(pos, &shown);
    }
}

/// The level sides the girder at `pos` is connected on; None when there is no girder now.
fn connected(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<Vec<Dir>> {
    let state = level.block_state(host, pos)?;
    let girder = girders::sides_held(host, state)?;
    let sides = MODELS.iter().map(|(d, _)| *d);
    Some(
        sides
            .filter(|d| match d.axis() {
                Axis::X => girder.x,
                _ => girder.z,
            })
            .filter(|&d| {
                let bracket = bracket_facing(host, level, add(pos, d)) == Some(d);
                let side = girders::side_in(host, level, pos, d, BlockShapeKind::Outline, bracket);
                decor::is_connected(&girder, d, &side)
            })
            .collect(),
    )
}

/// The way the bracket on the block at `pos` faces, as its block entity shows it
/// (`isFacingBracket`).
fn bracket_facing(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<Dir> {
    let data = host.block_entity(level, pos)?.data(host)?;
    let Some(Tag::String(text)) = crate::glue::kinetics::synced(&data, super::BRACKET) else {
        return None;
    };
    let text = text.to_string_lossy();
    let (_, props) = states::split(&text);
    let facing = props.iter().find(|(k, _)| *k == "facing")?.1;
    super::dir_named(facing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_girders_beside_a_bracket_told_of_are_looked_at_again() {
        client_forget();
        bracket_told([5, 64, 5]);
        let around = [[4, 64, 5], [5, 64, 4], [5, 64, 6], [6, 64, 5]];
        assert_eq!(met(|m| m.clone()), HashSet::from(around));
        client_forget();
    }
}
