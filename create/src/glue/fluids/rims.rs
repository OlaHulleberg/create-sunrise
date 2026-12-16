//! The pieces drawn on pipes' sides (`PipeAttachmentModel`): connectors, rims and drains as
//! `create_engine::fluids::rim` gives them, and a junction's casing. The server works them out
//! when a block beside a pipe changes and keeps them in the pipe's block entity data (`RIMS`);
//! its clients draw them as parts.

use super::super::server::ServerLevel;
use super::super::states;
use super::info_at;
use super::pipes::pipe_sides_at;
use crate::platform::{Compound, Tag};
use create_engine::Block;
use create_engine::fluids::{self, Piped, Rim, RimPiece};
use create_engine::kinetics::Dir;
use create_engine::steam::Face;
use std::cell::RefCell;
use std::collections::HashSet;

/// The key of a pipe's pieces in its block entity data: an attachment (`Rim` ordinal) for each
/// side in `Dir::ALL` order, then 1 when its junction casing is drawn.
pub const RIMS: &str = "Rims";

thread_local! {
    /// Blocks whose pieces are worked out again, by level.
    static CHECKS: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// A block changed at `pos`: it and the blocks beside it look again.
pub(super) fn changed(dim: usize, pos: [i32; 3]) {
    CHECKS.with_borrow_mut(|c| {
        c.push((dim, pos));
        c.extend(Dir::ALL.map(|d| (dim, super::offset(pos, d))));
    });
}

pub(super) fn reset() {
    CHECKS.with_borrow_mut(Vec::clear);
}

/// What the block at `p` is to a pipe's pieces.
pub(super) fn piped(lv: &ServerLevel<'_>, p: [i32; 3], side: Option<Dir>) -> Piped {
    let other = |fluid, hose| Piped::Other { fluid, hose };
    let Some((block, info)) = info_at(lv, p) else {
        return other(false, false);
    };
    let axis = |a: Option<create_engine::kinetics::Axis>, f: fn(_) -> Piped| {
        a.map_or(other(false, false), f)
    };
    match block {
        Block::FluidPipe => Piped::Pipe(pipe_sides_at(lv, p)),
        Block::EncasedFluidPipe => Piped::Encased(pipe_sides_at(lv, p)),
        Block::GlassFluidPipe => axis(info.axis, Piped::Glass),
        Block::SmartFluidPipe => axis(
            info.facing
                .map(|f| fluids::smart_pipe_axis(info.face == Some(Face::Wall), f)),
            Piped::Smart,
        ),
        Block::FluidValve => axis(
            info.facing
                .map(|f| fluids::valve_pipe_axis(f, info.along_first)),
            Piped::Valve,
        ),
        Block::MechanicalPump => info.facing.map_or(other(false, false), Piped::Pump),
        Block::FluidTank
        | Block::CreativeFluidTank
        | Block::Spout
        | Block::ItemDrain
        | Block::Basin => other(
            create_engine::fluid_handler::answers(block, side, None),
            false,
        ),
        Block::PortableFluidInterface => other(true, false),
        Block::HosePulley => {
            let pipe = info.facing.map(create_engine::hose::pipe_side);
            let own = lv
                .block_state(p)
                .is_some_and(|state| state.block() == states::key(block));
            let fluid = create_engine::fluid_handler::answers(block, side, pipe);
            other(fluid, own)
        }
        _ => other(false, false),
    }
}

#[test]
fn only_creates_hose_pulley_has_the_special_rim_on_its_pipe_side() {
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    isolated_assembly(
        "glue::fluids::rims::only_creates_hose_pulley_has_the_special_rim_on_its_pipe_side",
        || {
            let names = ["create:hose_pulley", "addon:pulley"];
            let props: states::tests::Props = &[("facing", &["north", "south", "west", "east"])];
            let extra: Vec<_> = names
                .into_iter()
                .flat_map(|name| states::tests::every_state(name, props, &[]))
                .collect();
            let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                states::add_alias(registrar, "addon:pulley", Block::HosePulley).unwrap();
            });
            with_test_world(world, || {
                let pos = [0, 64, 0];
                for name in names {
                    server.place(pos, &format!("{name}[facing=north]"));
                    for side in Dir::ALL {
                        let neighbour = piped(&server.level(), pos, Some(side));
                        let pipe = Piped::Pipe(side.opposite().bit());
                        let drain = name == "addon:pulley" && side == Dir::West;
                        assert_eq!(
                            fluids::rim(pipe, side.opposite(), neighbour) == Rim::Drain,
                            drain
                        );
                    }
                }
            });
        },
    );
}

#[test]
fn a_pipe_cut_off_by_a_moving_structure_ends_in_a_rim() {
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    isolated_assembly(
        "glue::fluids::rims::a_pipe_cut_off_by_a_moving_structure_ends_in_a_rim",
        || {
            const BOOLS: &[&str] = &["false", "true"];
            const SIDES: states::tests::Props = &[
                ("down", BOOLS),
                ("east", BOOLS),
                ("north", BOOLS),
                ("south", BOOLS),
                ("up", BOOLS),
                ("west", BOOLS),
            ];
            let states = states::tests::every_state("create:fluid_pipe", SIDES, &[]);
            let (mut server, world) = TestServer::with_create(&states, &[]);
            let kind = crate::glue::kinetics::kind().unwrap();
            with_test_world(world, || {
                let name = "create:fluid_pipe[down=false,east=true,north=false,south=false,up=false,west=true]";
                let pipes = [0, 1, 2].map(|x| [x, 64, 0]);
                for pos in pipes {
                    server.with_entity(pos, name, kind, Compound::new());
                }
                let shown = |s: &TestServer| match s.entity_data[&pipes[1]].get(&RIMS.into()) {
                    Some(Tag::IntArray(v)) => (
                        Rim::ALL[v[Dir::West.index() as usize] as usize],
                        Rim::ALL[v[Dir::East.index() as usize] as usize],
                    ),
                    _ => panic!("no pieces"),
                };
                changed(0, pipes[1]);
                tick(&mut server.level());
                assert_eq!(shown(&server), (Rim::Connection, Rim::Connection));
                carry_begin(&mut server.level(), &[pipes[0], pipes[1]].into());
                assert_eq!(shown(&server), (Rim::Connection, Rim::Rim));
                tick(&mut server.level());
                assert_eq!(shown(&server), (Rim::Connection, Rim::Connection));
            });
        },
    );
}

/// The blocks that changed near pipes this tick show their pieces again.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut checks: Vec<[i32; 3]> = CHECKS.with_borrow_mut(|c| {
        let (mine, rest): (Vec<_>, Vec<_>) = c.drain(..).partition(|(d, _)| *d == dim);
        *c = rest;
        mine.into_iter().map(|(_, p)| p).collect()
    });
    if checks.is_empty() {
        return;
    }
    checks.sort();
    checks.dedup();
    for pos in checks {
        if !lv.is_loaded(pos) {
            continue;
        }
        let own = piped(lv, pos, None);
        if !own.draws_rims() {
            continue;
        }
        show(lv, pos, own, |_| true);
    }
}

/// A moving structure is about to take the pipes at `positions`: their pieces are those of its own
/// world, where a pipe cut off from a block left behind ends in a rim (`PipeAttachmentModel` given
/// `ClientContraption`'s level).
pub(super) fn carry_begin(lv: &mut ServerLevel<'_>, positions: &HashSet<[i32; 3]>) {
    for &pos in positions {
        let own = piped(lv, pos, None);
        if own.draws_rims() {
            show(lv, pos, own, |p| positions.contains(&p));
            // One that stays after all looks at its blocks again.
            CHECKS.with_borrow_mut(|c| c.push((lv.dim, pos)));
        }
    }
}

/// Puts the pieces of the pipe `own` at `pos` in its block entity data, beside the blocks `beside`
/// answers for.
fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3], own: Piped, beside: impl Fn([i32; 3]) -> bool) {
    let mut v: Vec<i32> = Dir::ALL
        .into_iter()
        .map(|d| {
            let p = super::offset(pos, d);
            let neighbour = if beside(p) {
                piped(lv, p, Some(d.opposite()))
            } else {
                Piped::Other {
                    fluid: false,
                    hose: false,
                }
            };
            let r = fluids::rim(own, d, neighbour);
            Rim::ALL.iter().position(|x| *x == r).unwrap_or(0) as i32
        })
        .collect();
    v.push(i32::from(
        matches!(own, Piped::Pipe(s) if fluids::draws_casing(s)),
    ));
    let Some(entity) = super::shown_entity(lv, pos) else {
        return;
    };
    let data = Compound::from([(RIMS.into(), Tag::IntArray(v))]);
    let _ = entity.merge_data(&mut *lv.host, data);
}

/// Draws the pieces a pipe's block entity data shows (`PipeAttachmentModel.addQuads`), kept
/// with the rest of the block entity's drawing as the kinetic renderer decides.
pub(super) fn draw(event: &mut crate::glue::Submit<'_>) {
    let Some(Tag::IntArray(v)) = event.entity.nbt().get(&RIMS.into()) else {
        return;
    };
    let v = v.clone();
    if v.len() != 7 {
        return;
    }
    let side = |d: Dir| match d {
        Dir::Down => "down",
        Dir::Up => "up",
        Dir::North => "north",
        Dir::South => "south",
        Dir::West => "west",
        Dir::East => "east",
    };
    for (i, d) in Dir::ALL.into_iter().enumerate() {
        let Some(rim) = Rim::ALL.get(v[i].clamp(0, 6) as usize) else {
            continue;
        };
        for piece in rim.pieces() {
            let kind = match piece {
                RimPiece::Connection => "connection",
                RimPiece::RimConnector => "rim_connector",
                RimPiece::Rim => "rim",
                RimPiece::Drain => "drain",
            };
            if let Some(part) = states::partial(&format!("part_pipe_{kind}_{}", side(d))) {
                crate::glue::states::draw_block(&mut *event.draw, part, &[("facing", "up")]);
            }
        }
    }
    if v[6] != 0
        && let Some(part) = states::partial("part_pipe_casing")
    {
        crate::glue::states::draw_block(&mut *event.draw, part, &[("facing", "up")]);
    }
}
