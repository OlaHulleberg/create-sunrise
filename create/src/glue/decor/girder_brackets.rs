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
    BlockShapeKind, BlockState, ClientHost, Compound, LevelRef, ModelRef, SectionGeometry,
    SectionGeometryContext, Tag,
};
use create_engine::decor;
use create_engine::kinetics::Dir;
use std::cell::OnceCell;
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
    let models = Models::of(host);
    for pos in batch {
        let host_ = &*host;
        let Some(state) = level.block_state(host_, pos) else {
            continue;
        };
        let Some(girder) = girders::sides_held(host_, state) else {
            continue;
        };
        let sides = connected(&girder, |d| {
            let beside = add(pos, d);
            let data = host_
                .block_entity(level, beside)
                .and_then(|e| e.data(host_));
            let told = data
                .as_ref()
                .and_then(|c| crate::glue::kinetics::synced(c, super::BRACKET));
            let bracket = told.and_then(bracket_facing) == Some(d);
            girders::side_in(host_, level, pos, d, BlockShapeKind::Outline, bracket)
        });
        let _ = host.set_block_extra_models(pos, &models.on(&sides));
    }
}

/// The bracket model of each side, as the client's resources have them.
struct Models([(Dir, Option<ModelRef>); 4]);

impl Models {
    fn of(host: &dyn ClientHost) -> Self {
        Models(MODELS.map(|(d, id)| {
            let id = crate::platform::Identifier::parse(id).ok();
            (d, id.and_then(|id| host.render_assets().model(&id).ok()))
        }))
    }

    fn on(&self, sides: &[Dir]) -> Vec<ModelRef> {
        (self.0.iter())
            .filter(|(d, _)| sides.contains(d))
            .filter_map(|(_, model)| *model)
            .collect()
    }
}

/// The level sides `girder` is connected on, `side` telling what is beside it.
fn connected(girder: &decor::Girder, side: impl Fn(Dir) -> decor::Side) -> Vec<Dir> {
    let sides = MODELS.iter().map(|(d, _)| *d);
    sides
        .filter(|&d| girder.get(d) && decor::is_connected(girder, d, &side(d)))
        .collect()
}

/// The way a bracket faces, by the text its block entity shows it with (`isFacingBracket`).
fn bracket_facing(told: &Tag) -> Option<Dir> {
    let Tag::String(text) = told else {
        return None;
    };
    let text = text.to_string_lossy();
    let (_, props) = states::split(&text);
    let facing = props.iter().find(|(k, _)| *k == "facing")?.1;
    super::dir_named(facing)
}

/// The brackets of the girders of a moving structure or a ghost, by the blocks that are with them.
pub(crate) struct Riding<'a> {
    host: &'a dyn ClientHost,
    level: LevelRef,
    models: OnceCell<Models>,
}

impl<'a> Riding<'a> {
    pub(crate) fn of(host: &'a dyn ClientHost) -> Option<Self> {
        Some(Riding {
            host,
            level: host.level(host.dimension())?,
            models: OnceCell::new(),
        })
    }

    /// Those on `state`; `beside`: the block on a side and what its block entity shows.
    pub(crate) fn on<'b>(
        &self,
        state: BlockState,
        beside: impl Fn(Dir) -> Option<(BlockState, Option<&'b Compound>)>,
    ) -> Vec<ModelRef> {
        let sides = self.sides(state, beside);
        if sides.is_empty() {
            return Vec::new();
        }
        self.models.get_or_init(|| Models::of(self.host)).on(&sides)
    }

    fn sides<'b>(
        &self,
        state: BlockState,
        beside: impl Fn(Dir) -> Option<(BlockState, Option<&'b Compound>)>,
    ) -> Vec<Dir> {
        let Some(girder) = girders::sides_held(self.host, state) else {
            return Vec::new();
        };
        connected(&girder, |d| {
            let Some((state, entity)) = beside(d) else {
                return decor::Side {
                    air: true,
                    ..decor::Side::default()
                };
            };
            let told = entity.and_then(|e| e.get(&super::BRACKET.into()));
            let bracket = told.and_then(bracket_facing) == Some(d);
            girders::side_riding(self.host, self.level, state, d, bracket)
        })
    }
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

    /// Issue #1561: `GirderBlock.isConnected` among the blocks of a moving structure or a ghost.
    #[test]
    fn a_riding_girder_has_its_brackets_from_the_blocks_with_it() {
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        const GIRDER: &str = "create:metal_girder[axis=y,bottom=false,top=false,x=true,z=false]";
        const ENCASED: &str = "create:metal_girder_encased_shaft[axis=x,bottom=false,top=false]";
        const PLACARD: &str = "create:placard[face=wall,facing=east]";
        const SOLID: &str = "minecraft:stone";
        const HALF: &str = "create:brass_casing";
        isolated_assembly(
            "glue::decor::girder_brackets::tests::a_riding_girder_has_its_brackets_from_the_blocks_with_it",
            || {
                let extra = [
                    (GIRDER, 0),
                    (ENCASED, 0),
                    (PLACARD, 0),
                    (SOLID, 0),
                    (HALF, 0),
                ];
                let (mut s, world) = TestServer::with_create(&extra, &[]);
                let hollow = [SHAFT_X, PLACARD].map(|name| s.state(name));
                s.hollow.extend(hollow);
                let half = s.state(HALF);
                s.outlines.insert(half, [0.5, 0.0, 0.0, 1.0, 1.0, 1.0]);
                crate::glue::world::with_test_world(world, || {
                    let bracket = |facing: &str| {
                        let text = format!(
                            "create:metal_bracket[axis_along_first=false,facing={facing},type=shaft]"
                        );
                        Compound::from([(
                            super::super::BRACKET.into(),
                            Tag::String(text.as_str().into()),
                        )])
                    };
                    let (east, west) = (bracket("east"), bracket("west"));
                    let riding = Riding::of(&s).unwrap();
                    let sides = |of: &str, there: &[(Dir, &str, Option<&Compound>)]| {
                        riding.sides(s.state(of), |d| {
                            let (_, name, entity) = there.iter().find(|t| t.0 == d)?;
                            Some((s.state(name), *entity))
                        })
                    };
                    let all = MODELS.map(|(d, _)| (d, SOLID, None));
                    assert_eq!(sides(GIRDER, &all), [Dir::West, Dir::East]);
                    assert_eq!(sides(ENCASED, &all), [Dir::North, Dir::South]);
                    assert_eq!(sides(SOLID, &all), []);
                    assert_eq!(sides(GIRDER, &[]), []);
                    // The face toward the girder counts.
                    let half = MODELS.map(|(d, _)| (d, HALF, None));
                    assert_eq!(sides(GIRDER, &half), [Dir::West]);
                    let to = |d, entity| sides(GIRDER, &[(d, SHAFT_X, entity)]);
                    assert_eq!(to(Dir::East, None), []);
                    assert_eq!(to(Dir::East, Some(&east)), [Dir::East]);
                    assert_eq!(to(Dir::East, Some(&west)), []);
                    assert_eq!(to(Dir::West, Some(&west)), [Dir::West]);
                    let placard = |d| sides(GIRDER, &[(d, PLACARD, None)]);
                    assert_eq!(
                        (placard(Dir::East), placard(Dir::West)),
                        (vec![Dir::East], vec![])
                    );
                });
            },
        );
    }
}
