//! Portal tracks: a straight track placed beside a nether portal is joined to a portal track
//! beside the portal's twin in the other level (`TrackBlock.connectToPortal`,
//! `AllPortalTracks.fromPortal`), and the two stand or fall together (`TrackBlockEntity.remove`).
//!
//! Java lays both ends in one call. Here the exit lookup cannot be made from a level's tick (the
//! host refuses it inside the transaction a tick runs in) and a level is written only while it
//! ticks. So the first track only records that it found a portal; the server tick's end
//! ([`resolve`]) finds the exit and asks the far level; that level's own tick lays its end and
//! answers; and the first track's level lays its own on its next tick. A link takes a few ticks
//! more than Create's; a forced chunk keeps the far level ticking meanwhile, let go of when the end is
//! laid or the server stops ([`release`]).
//! The rules are the engine's (`create_engine::portal`).

use super::super::server::{ServerLevel, is_water_source, update_all, with_waterlogged};
use super::super::world::{level_index, with_world};
use super::tracks::shape_of;
use super::{property, with_props};
use crate::platform::text::TextStyle;
use crate::platform::{BlockState, HostBlockStates, LevelRef, ServerHost, Text};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::network::Place;
use create_engine::portal::{self, Attempt, Finish, Outcome};
use create_engine::track::TrackShape;
use std::cell::RefCell;

/// `PortalTrackProvider.isSupportedPortal`: Create's default, the Nether's portal.
const PORTAL: &str = "minecraft:nether_portal";

/// `SuperGlueEntity`'s size, the entity `fromPortal` asks the portal about.
const PROBE: [f64; 2] = [0.6, 1.8];

/// `Level.getNearestPlayer(.., 10, ..)` in `connectToPortal`.
const MESSAGE_RANGE: f64 = 10.0;

/// One track's try at `connectToPortal`, kept while the other level answers.
struct Job {
    dim: usize,
    pos: [i32; 3],
    /// `state` as the method read it: the far end copies it.
    state: BlockState,
    /// What the block must still be when an answer comes: a track was written over it since.
    held: BlockState,
    /// The sides not yet tried.
    sides: &'static [Dir],
    attempt: Attempt,
}

/// A track that found a portal on one of its sides and waits for [`resolve`].
struct Pending {
    job: Job,
    side: Dir,
    at: [i32; 3],
}

/// The far level is asked to lay its end beside the portal at `portal`, for the track whose
/// portal is on `side`: it can only be written while that level ticks.
struct Ask {
    to: usize,
    job: Job,
    side: Dir,
    portal: [i32; 3],
    /// This ask forced the exit's chunk, to be let go of once it is laid.
    held: bool,
}

/// What came of a pending track's side, for the level of the job. `far` is the track laid, or the
/// block in the way.
struct Answer {
    job: Job,
    side: Dir,
    outcome: Outcome,
    far: Place,
}

thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
    static ASKS: RefCell<Vec<Ask>> = const { RefCell::new(Vec::new()) };
    static ANSWERS: RefCell<Vec<Answer>> = const { RefCell::new(Vec::new()) };
}

/// The server is stopping: the chunks held for pending asks are let go, as `/forceload` state is
/// saved with the level and would otherwise outlive the ask.
pub fn release(host: &mut dyn ServerHost) {
    let held: Vec<_> = ASKS.with_borrow(|a| {
        a.iter()
            .filter(|a| a.held)
            .map(|a| (a.to, a.portal))
            .collect()
    });
    for (to, portal) in held {
        if let Some(level) = crate::glue::world::level_id(to).and_then(|id| host.level(&id)) {
            unforce(host, level, portal);
        }
    }
}

/// Lets go of the exit's chunk an ask forced.
fn unforce(host: &mut dyn ServerHost, level: LevelRef, portal: [i32; 3]) {
    if let Some(chunk) = level.chunk_ref(&*host, [portal[0] >> 4, portal[2] >> 4]) {
        chunk.set_forced(host, false);
    }
}

/// The world closed.
pub fn forget() {
    PENDING.with_borrow_mut(Vec::clear);
    ASKS.with_borrow_mut(Vec::clear);
    ANSWERS.with_borrow_mut(Vec::clear);
}

/// The sides the level ticks found a portal on (`AllPortalTracks.fromPortal`): each one's exit
/// is found, built when there is none (`getPortalDestination`), here outside any transaction,
/// and the far level is asked to lay its end.
pub fn resolve(host: &mut dyn ServerHost) {
    for Pending { job, side, at } in PENDING.with_borrow_mut(std::mem::take) {
        let exit = crate::glue::world::level_id(job.dim)
            .and_then(|dimension| exit_portal(&mut ServerLevel::new(host, &dimension)?, at));
        match exit {
            Some((to, portal, held)) => ASKS.with_borrow_mut(|a| {
                a.push(Ask {
                    to,
                    job,
                    side,
                    portal,
                    held,
                })
            }),
            None => ANSWERS.with_borrow_mut(|a| {
                let far = Place {
                    dim: job.dim,
                    pos: at,
                };
                a.push(Answer {
                    job,
                    side,
                    outcome: Outcome::Missing,
                    far,
                })
            }),
        }
    }
}

/// What the items of `all` that `wanted` says are for this level, taken out of it.
fn take_for<T>(all: &mut Vec<T>, wanted: impl Fn(&T) -> bool) -> Vec<T> {
    if !all.iter().any(&wanted) {
        return Vec::new();
    }
    let (mine, rest) = std::mem::take(all).into_iter().partition(|t| wanted(t));
    *all = rest;
    mine
}

/// A level's tick: tracks whose partner went, the answers to its tracks' sides, and the
/// straight tracks placed since (`TrackBlock.tick`).
pub fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let quiet =
        with_world(|w| w.railway.partners_gone.is_empty() && w.dims[dim].portal_checks.is_empty())
            .unwrap_or(true);
    if quiet && ASKS.with_borrow(Vec::is_empty) && ANSWERS.with_borrow(Vec::is_empty) {
        return;
    }
    let gone = with_world(|w| take_for(&mut w.railway.partners_gone, |p| p.dim == dim));
    for place in gone.unwrap_or_default() {
        partner_gone(lv, place.pos);
    }
    for Ask {
        job,
        side,
        portal,
        held,
        ..
    } in ASKS.with_borrow_mut(|a| take_for(a, |a| a.to == dim))
    {
        let Some((outcome, at)) = lay(lv, &job, side, portal) else {
            // The write was refused for now: ask again on this level's next tick.
            ASKS.with_borrow_mut(|a| {
                a.push(Ask {
                    to: dim,
                    job,
                    side,
                    portal,
                    held,
                })
            });
            continue;
        };
        if held {
            unforce(&mut *lv.host, lv.level, portal);
        }
        let far = Place { dim, pos: at };
        ANSWERS.with_borrow_mut(|a| {
            a.push(Answer {
                job,
                side,
                outcome,
                far,
            })
        });
    }
    for Answer {
        job,
        side,
        outcome,
        far,
    } in ANSWERS.with_borrow_mut(|a| take_for(a, |a| a.job.dim == dim))
    {
        answered(lv, job, side, outcome, far);
    }
    let placed = with_world(|w| std::mem::take(&mut w.dims[dim].portal_checks));
    for pos in placed.unwrap_or_default() {
        connect(lv, pos);
    }
}

/// `TrackBlockEntity.remove`: the track the removed one was bound to, if it is a track, is
/// destroyed without drops.
fn partner_gone(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let _ = lv
        .level
        .load_chunk(&mut *lv.host, [pos[0] >> 4, pos[2] >> 4]);
    let state = lv.block(pos);
    if with_world(|w| w.table.get(state).is_some_and(|(b, _)| b == Block::Track)) == Some(true) {
        lv.destroy_block(pos, false);
    }
}

/// `TrackBlock.connectToPortal`: a straight track looks for a portal on each side it runs to.
fn connect(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let Some(shape) = shape_of(&*lv.host, state) else {
        return;
    };
    let sides = portal::sides(shape);
    if sides.is_empty() {
        return;
    }
    let job = Job {
        dim: lv.dim,
        pos,
        state,
        held: state,
        sides,
        attempt: Attempt::default(),
    };
    next_side(lv, job);
}

/// Tries the sides of the job's track one after another, a side that asks the other level
/// suspending it until the answer.
fn next_side(lv: &mut ServerLevel<'_>, mut job: Job) {
    while let Some((&side, rest)) = job.sides.split_first() {
        job.sides = rest;
        let o = side.offset();
        let at = [job.pos[0] + o[0], job.pos[1] + o[1], job.pos[2] + o[2]];
        if lv.block_name(at).as_deref() != Some(PORTAL) {
            continue;
        }
        PENDING.with_borrow_mut(|p| p.push(Pending { job, side, at }));
        return;
    }
    finish(lv, job);
}

/// `AllPortalTracks.fromPortal`: the level the portal at `at` leads to and where it arrives
/// there, the exit portal built when there is none (`getPortalDestination`).
fn exit_portal(lv: &mut ServerLevel<'_>, at: [i32; 3]) -> Option<(usize, [i32; 3], bool)> {
    let target = portal::destination(lv.dimension);
    let to = level_index(target)?;
    let level = lv.host.level(target)?;
    for chunk in portal::exit_chunks(lv.dimension, at) {
        level.load_chunk(&mut *lv.host, chunk).ok()?;
    }
    let exit = lv
        .level
        .find_or_create_portal_exit(&mut *lv.host, at, PROBE)
        .ok()?;
    let at_exit = portal::containing(exit.pos);
    // Vanilla's portal ticket (`TicketType.PORTAL`) keeps the exit's chunk ticking, so the far
    // level's tick lays its end with nobody there. The mod API's ticket for that is a forced
    // chunk; `lay` lets it go, and a chunk `/forceload` already holds is left as it is.
    let held = level
        .chunk_ref(&*lv.host, [at_exit[0] >> 4, at_exit[2] >> 4])
        .filter(|chunk| chunk.forced(&*lv.host) == Some(false))
        .is_some_and(|chunk| chunk.set_forced(&mut *lv.host, true));
    Some((to, at_exit, held))
}

/// The far level's half: the track beside the portal at `portal`, bound to the first track.
/// The position is the track laid, or what stood in the way.
fn lay(
    lv: &mut ServerLevel<'_>,
    job: &Job,
    side: Dir,
    portal: [i32; 3],
) -> Option<(Outcome, [i32; 3])> {
    let dim = lv.dim;
    let _ = lv
        .level
        .load_chunk(&mut *lv.host, [portal[0] >> 4, portal[2] >> 4]);
    if lv.block_name(portal).as_deref() != Some(PORTAL) {
        return Some((Outcome::Missing, portal));
    }
    let axis = lv
        .block_state(portal)
        .and_then(|s| property(&*lv.host, s, "axis"));
    let axis = match axis.as_deref() {
        Some("x") => Axis::X,
        Some("z") => Axis::Z,
        _ => return Some((Outcome::Missing, portal)),
    };
    let exit = portal::exit_track(side, portal, axis);
    let _ = lv
        .level
        .load_chunk(&mut *lv.host, [exit.pos[0] >> 4, exit.pos[2] >> 4]);
    let existing = lv
        .block_state(exit.pos)
        .filter(|s| lv.host.block_states().replaceable(*s) == Some(true));
    let Some(existing) = existing else {
        return Some((Outcome::Blocked(exit.pos), exit.pos));
    };
    let shape = TrackShape::as_portal(exit.facing).name();
    let Some(state) = with_props(&*lv.host, job.state, &[("shape", shape), ("turn", "true")])
    else {
        crate::create_log!("[create] a track state has no portal shape {shape}");
        return Some((Outcome::Missing, portal));
    };
    let water = is_water_source(&*lv.host, existing);
    let state = with_waterlogged(&*lv.host, state, water);
    // A write that fails lays nothing, binds nothing and reports nothing: it is asked again.
    lv.level
        .set_block(&mut *lv.host, exit.pos, state, update_all())
        .ok()?;
    with_world(|w| {
        let first = Place {
            dim: job.dim,
            pos: job.pos,
        };
        w.railway
            .set_portal(Place { dim, pos: exit.pos }, Some(first));
        w.mark_unsaved(dim, exit.pos);
    });
    Some((Outcome::Linked, exit.pos))
}

/// The far level answered: lay this end when it laid its own, then the next side.
fn answered(lv: &mut ServerLevel<'_>, mut job: Job, side: Dir, outcome: Outcome, far: Place) {
    if lv.block_state(job.pos) != Some(job.held) {
        // Broken or changed meanwhile: the far end has nothing to be bound to.
        if outcome == Outcome::Linked {
            with_world(|w| w.railway.partners_gone.push(far));
        }
        return;
    }
    job.attempt.tried(outcome);
    if outcome == Outcome::Linked {
        let shape = TrackShape::as_portal(side).name();
        if let Some(state) = with_props(&*lv.host, job.state, &[("shape", shape), ("turn", "true")])
        {
            lv.set_state(job.pos, state, update_all());
            job.held = state;
            let dim = lv.dim;
            with_world(|w| {
                w.railway.set_portal(Place { dim, pos: job.pos }, Some(far));
                w.mark_unsaved(dim, job.pos);
            });
        }
    }
    next_side(lv, job);
}

/// Every side was tried: a track that found a portal and no way through is destroyed with its
/// drops, and the nearest player is told why.
fn finish(lv: &mut ServerLevel<'_>, job: Job) {
    let Finish::Destroy(failure) = job.attempt.finish() else {
        return;
    };
    lv.destroy_block(job.pos, true);
    let Some(failure) = failure else {
        return;
    };
    let players: Vec<_> = lv
        .players()
        .into_iter()
        .filter_map(|p| Some((p, p.entity().position(&*lv.host)?)))
        .collect();
    let at = job.pos.map(f64::from);
    let positions: Vec<_> = players.iter().map(|(_, at)| *at).collect();
    let Some(i) = portal::nearest(&positions, at, MESSAGE_RANGE) else {
        return;
    };
    let coloured = |text: Text, color: &str| {
        let mut style = TextStyle::default();
        style.color = Some(color.to_owned());
        text.with_style(style)
    };
    let player = players[i].0;
    let args = failure
        .at
        .map(|p| Vec::from(p.map(|c| Text::literal(c.to_string()))))
        .unwrap_or_default();
    let reason = Text::translate(
        format!("create.portal_track.{}", failure.reason.key()),
        args,
    );
    let failed = coloured(
        Text::literal("<!> ").append(Text::translate("create.portal_track.failed", Vec::new())),
        "gold",
    );
    let why = coloured(
        Text::literal(" - ").append(coloured(reason, "#FFD3B4")),
        "gray",
    );
    let _ = player.tell(&mut *lv.host, failed);
    let _ = player.tell(&mut *lv.host, why);
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{
        AIR, PORTAL_X, PORTAL_Z, STONE, TRACK_TE_TURN, TRACK_TN_TURN, TRACK_TW_TURN, TRACK_XO,
        TestServer, isolated_assembly,
    };
    use super::*;
    use crate::glue::entity_data::Entities;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::world::with_test_world;
    use crate::platform::{Compound, Tag};
    use create_engine::Block;

    const NETHER: &str = "minecraft:the_nether";
    /// The track in the Nether (level 1), its portal beside it, and the exit portal in the
    /// Overworld (level 0) with the track that goes beside it: the one fake level holds both,
    /// so their positions differ.
    const FIRST: [i32; 3] = [10, 64, 10];
    const EXIT_PORTAL: [i32; 3] = [100, 64, 100];
    const FAR: [i32; 3] = [101, 64, 100];

    fn at(dim: usize, pos: [i32; 3]) -> Place {
        Place { dim, pos }
    }

    /// The first track's job as `connectToPortal` suspends it with its only side tried.
    fn job(s: &TestServer) -> Job {
        let state = s.state(TRACK_XO);
        Job {
            dim: 1,
            pos: FIRST,
            state,
            held: state,
            sides: &[],
            attempt: Attempt::default(),
        }
    }

    /// What [`resolve`] does once the exit is found: the Overworld lays the far end and records
    /// the answer for the Nether's tracks.
    fn ask(s: &mut TestServer) {
        let job = job(s);
        let (outcome, pos) = lay(&mut s.level(), &job, Dir::East, EXIT_PORTAL).unwrap();
        ANSWERS.with_borrow_mut(|a| {
            a.push(Answer {
                job,
                side: Dir::East,
                outcome,
                far: at(0, pos),
            })
        });
    }

    /// Both levels tick: the Nether's reads the answer.
    fn tick_both(s: &mut TestServer) {
        tick(&mut s.level());
        tick(&mut s.level_as(1, NETHER));
    }

    /// A world with the first track placed in the Nether and the exit portal in the Overworld.
    fn fixture(exit_portal: &str, far: &str) -> (TestServer, create_engine::world::CreateWorld) {
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        s.place(FIRST, TRACK_XO);
        s.place(EXIT_PORTAL, exit_portal);
        s.place(FAR, far);
        (s, world)
    }

    fn linked(s: &mut TestServer) {
        ask(s);
        tick_both(s);
    }

    #[test]
    fn a_portal_track_is_laid_beside_the_far_portal_and_bound_to_the_first() {
        isolated_assembly(
            "glue::trains::portal::tests::a_portal_track_is_laid_beside_the_far_portal_and_bound_to_the_first",
            || {
                let (mut s, world) = fixture(PORTAL_Z, AIR);
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    linked(&mut s);
                    // The far portal is across the way in, so the track sits straight beside it,
                    // its portal on the west.
                    assert_eq!(s.blocks[&FAR], s.state(TRACK_TW_TURN));
                    assert_eq!(s.blocks[&FIRST], s.state(TRACK_TE_TURN));
                    let ends = with_world(|w| {
                        (
                            w.railway.portals.get(&at(1, FIRST)).copied(),
                            w.railway.portals.get(&at(0, FAR)).copied(),
                        )
                    });
                    assert_eq!(ends, Some((Some(at(0, FAR)), Some(at(1, FIRST)))));
                    assert!(s.destroyed.is_empty());
                    assert!(ANSWERS.with_borrow(Vec::is_empty));
                });
            },
        );
    }

    #[test]
    fn a_refused_far_write_lays_nothing_and_is_asked_again() {
        isolated_assembly(
            "glue::trains::portal::tests::a_refused_far_write_lays_nothing_and_is_asked_again",
            || {
                let (mut s, world) = fixture(PORTAL_Z, AIR);
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    s.unavailable.insert(FAR);
                    let job = job(&s);
                    ASKS.with_borrow_mut(|a| {
                        a.push(Ask {
                            to: 0,
                            job,
                            side: Dir::East,
                            portal: EXIT_PORTAL,
                            held: false,
                        })
                    });
                    tick_both(&mut s);
                    assert_eq!(s.blocks[&FAR], s.state(AIR));
                    assert_eq!(s.blocks[&FIRST], s.state(TRACK_XO));
                    assert!(ANSWERS.with_borrow(Vec::is_empty));
                    assert_eq!(ASKS.with_borrow(Vec::len), 1);
                    assert!(s.destroyed.is_empty());
                    // The level can be written again: the same ask now links both ends.
                    s.unavailable.clear();
                    tick_both(&mut s);
                    tick_both(&mut s);
                    assert_eq!(s.blocks[&FAR], s.state(TRACK_TW_TURN));
                    assert_eq!(s.blocks[&FIRST], s.state(TRACK_TE_TURN));
                    assert!(ASKS.with_borrow(Vec::is_empty));
                });
            },
        );
    }

    #[test]
    fn a_portal_in_the_way_in_turns_the_far_track_a_quarter() {
        isolated_assembly(
            "glue::trains::portal::tests::a_portal_in_the_way_in_turns_the_far_track_a_quarter",
            || {
                let (mut s, world) = fixture(PORTAL_X, AIR);
                let turned = [100, 64, 101];
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    linked(&mut s);
                    // The way in runs along the exit portal, so the track sits to its south with
                    // its portal on the north.
                    assert_eq!(s.blocks[&turned], s.state(TRACK_TN_TURN));
                    assert_eq!(s.blocks[&FIRST], s.state(TRACK_TE_TURN));
                    assert_eq!(s.blocks[&FAR], s.state(AIR));
                    assert_eq!(
                        with_world(|w| w.railway.portals.get(&at(0, turned)).copied()),
                        Some(Some(at(1, FIRST)))
                    );
                });
            },
        );
    }

    #[test]
    fn a_far_block_that_cannot_be_replaced_destroys_the_first_track_with_its_drops() {
        isolated_assembly(
            "glue::trains::portal::tests::a_far_block_that_cannot_be_replaced_destroys_the_first_track_with_its_drops",
            || {
                let (mut s, world) = fixture(PORTAL_Z, STONE);
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    linked(&mut s);
                    assert_eq!(s.destroyed, [(FIRST, true)]);
                    assert_eq!(s.blocks[&FAR], s.state(STONE));
                    assert_eq!(with_world(|w| w.railway.portals.is_empty()), Some(true));
                });
            },
        );
    }

    #[test]
    fn no_portal_at_the_exit_destroys_the_first_track_with_its_drops() {
        isolated_assembly(
            "glue::trains::portal::tests::no_portal_at_the_exit_destroys_the_first_track_with_its_drops",
            || {
                let (mut s, world) = fixture(AIR, AIR);
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    linked(&mut s);
                    assert_eq!(s.destroyed, [(FIRST, true)]);
                });
            },
        );
    }

    #[test]
    fn a_first_track_changed_before_the_answer_takes_the_far_one_with_it() {
        isolated_assembly(
            "glue::trains::portal::tests::a_first_track_changed_before_the_answer_takes_the_far_one_with_it",
            || {
                let (mut s, world) = fixture(PORTAL_Z, AIR);
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    ask(&mut s);
                    tick(&mut s.level());
                    s.place(FIRST, AIR);
                    tick(&mut s.level_as(1, NETHER));
                    assert_eq!(s.blocks[&FIRST], s.state(AIR));
                    assert_eq!(
                        with_world(|w| w.railway.portals.contains_key(&at(1, FIRST))),
                        Some(false)
                    );
                    // The far track leaves on the Overworld's next tick, with no drops.
                    tick(&mut s.level());
                    assert_eq!(s.destroyed, [(FAR, false)]);
                });
            },
        );
    }

    #[test]
    fn removing_one_end_destroys_the_other_without_drops() {
        isolated_assembly(
            "glue::trains::portal::tests::removing_one_end_destroys_the_other_without_drops",
            || {
                let (mut s, world) = fixture(PORTAL_Z, AIR);
                with_test_world(world, || {
                    with_world(|w| w.ensure_dimension(1));
                    linked(&mut s);
                    assert!(s.level_as(1, NETHER).destroy_block(FIRST, true));
                    tick(&mut s.level());
                    assert_eq!(s.destroyed, [(FIRST, true), (FAR, false)]);
                    assert_eq!(with_world(|w| w.railway.portals.is_empty()), Some(true));
                    // The far end's own removal names the first, which is air now: nothing more.
                    tick(&mut s.level_as(1, NETHER));
                    assert_eq!(s.destroyed.len(), 2);
                });
            },
        );
    }

    #[test]
    fn a_placed_track_with_no_portal_beside_it_is_left_alone() {
        isolated_assembly(
            "glue::trains::portal::tests::a_placed_track_with_no_portal_beside_it_is_left_alone",
            || {
                let (mut s, world) = fixture(AIR, AIR);
                with_test_world(world, || {
                    with_world(|w| {
                        w.ensure_dimension(1);
                        w.dims[1].portal_checks.push(FIRST);
                    });
                    tick(&mut s.level_as(1, NETHER));
                    assert!(s.writes.is_empty() && s.destroyed.is_empty());
                    assert_eq!(
                        with_world(|w| w.dims[1].portal_checks.is_empty()),
                        Some(true)
                    );
                });
            },
        );
    }

    #[test]
    fn a_portal_track_is_saved_with_its_binding_and_read_back() {
        isolated_assembly(
            "glue::trains::portal::tests::a_portal_track_is_saved_with_its_binding_and_read_back",
            || {
                let (mut s, world) = fixture(PORTAL_Z, AIR);
                with_test_world(world, || {
                    with_world(|w| {
                        w.ensure_dimension(1);
                        w.railway.set_portal(at(1, FIRST), Some(at(0, FAR)));
                    });
                    let mut saved = Entities::new();
                    super::super::Trains.save_entities(&s.level_as(1, NETHER), [0, 0], &mut saved);
                    let tag = &saved[&FIRST];
                    assert_eq!(
                        tag.get(&"BoundLocation".into()),
                        Some(&Tag::IntArray(FAR.to_vec()))
                    );
                    assert_eq!(
                        tag.get(&"BoundDimension".into()),
                        Some(&Tag::String("minecraft:overworld".into()))
                    );
                    // Nothing is saved for a column it is not in.
                    let mut other = Entities::new();
                    super::super::Trains.save_entities(&s.level_as(1, NETHER), [5, 5], &mut other);
                    assert!(other.is_empty());

                    with_world(|w| w.railway.set_portal(at(1, FIRST), None));
                    let tag: Compound = tag.clone();
                    super::super::Trains.load_entity(
                        &mut s.level_as(1, NETHER),
                        FIRST,
                        Block::Track,
                        &tag,
                    );
                    assert_eq!(
                        with_world(|w| w.railway.portals.get(&at(1, FIRST)).copied()),
                        Some(Some(at(0, FAR)))
                    );
                });
            },
        );
    }
}
