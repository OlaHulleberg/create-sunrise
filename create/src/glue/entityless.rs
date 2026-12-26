//! Blocks of 6.0.11-0.2.0 that had no block entity then and have one now. The game keeps such a
//! block as it was saved, without one, so nothing reaches what it is. Each is written again as its
//! column comes in, which gives it a new block entity. The game tells of a change once the level
//! has it, and nothing changed: neither the mod nor a neighbour hears of it.

use super::server::ServerLevel;
use super::world::with_world;
use crate::platform::{BlockUpdateFlags, ChunkRefusal};
use create_engine::Block;
use std::cell::RefCell;
use std::collections::BTreeSet;

const BLOCKS: [Block; 7] = [
    Block::StockLink,
    Block::RedstoneRequester,
    Block::LinearChassis,
    Block::SecondaryLinearChassis,
    Block::RadialChassis,
    Block::SmallBogey,
    Block::LargeBogey,
];

thread_local! {
    /// Columns that came in and weren't looked at.
    static CAME: RefCell<BTreeSet<(usize, [i32; 2])>> = const { RefCell::new(BTreeSet::new()) };
}

pub(crate) fn column_came(dim: usize, chunk: [i32; 2]) {
    CAME.with_borrow_mut(|c| c.insert((dim, chunk)));
}

pub(crate) fn column_left(dim: usize, chunk: [i32; 2]) {
    CAME.with_borrow_mut(|c| c.remove(&(dim, chunk)));
}

pub(super) fn forget() {
    CAME.take();
}

/// Gives the blocks in the columns of `lv` that came in the block entity they lack.
pub(crate) fn give_entities(lv: &mut ServerLevel<'_>) {
    let came: Vec<[i32; 2]> = CAME.with_borrow_mut(|c| {
        // The mod is told of these later, and writes to them itself.
        let ready = |(dim, chunk): &(usize, [i32; 2])| {
            *dim == lv.dim && !super::contraptions::log::awaited(*dim, *chunk)
        };
        c.extract_if(.., ready).map(|(_, chunk)| chunk).collect()
    });
    for chunk in came {
        let blocks = lv.standing(chunk, &BLOCKS);
        give_missing(lv, chunk, blocks);
    }
}

/// Gives those of `blocks`, in column `chunk`, a block entity that have none.
fn give_missing(lv: &mut ServerLevel<'_>, chunk: [i32; 2], blocks: Vec<([i32; 3], Block)>) {
    let mut given = 0;
    for (pos, block) in blocks {
        if lv.host.block_entity(lv.level, pos).is_none() && give(lv, pos, block) {
            given += 1;
        }
    }
    if given == 0 {
        return;
    }
    crate::create_log!(
        "[create] {given} blocks of an older version in column {chunk:?} of {} got their block \
         entity",
        lv.dimension
    );
    let sent = lv
        .level
        .chunk_ref(&*lv.host, chunk)
        .map_or(Err(ChunkRefusal::NotLoaded), |c| c.resend(&mut *lv.host));
    if let Err(e) = sent {
        crate::create_log!("[create] column {chunk:?} could not be sent again: {e:?}");
    }
}

/// Writes the `block` at `pos` again. Whether it has a block entity now.
pub(super) fn give(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block) -> bool {
    let (Some(state), Some(air)) = (lv.block_state(pos), lv.host.block_state_id("minecraft:air"))
    else {
        return false;
    };
    let flags = BlockUpdateFlags::KNOWN_SHAPE
        | BlockUpdateFlags::MOVE_BY_PISTON
        | BlockUpdateFlags::SUPPRESS_DROPS
        | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS
        | BlockUpdateFlags::SKIP_ON_PLACE;
    for state in [air, state] {
        let written = lv.level.set_block(&mut *lv.host, pos, state, flags);
        if !matches!(written, Ok(true)) {
            crate::create_log!("[create] {pos:?} could not be written again: {written:?}");
            return false;
        }
    }
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return false;
    };
    // The game may unload the column before it saves it for the write alone.
    let _ = entity.set_changed(&mut *lv.host);
    super::stock::has_entity(lv.dim, pos, block);
    with_world(|w| w.mark_unsaved(lv.dim, pos));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics::{kind, register_kinetics};
    use crate::glue::stock;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const LINK: &str = "create:stock_link[face=floor,facing=north,powered=false,waterlogged=true]";
    const REQUESTER: &str = "create:redstone_requester[axis=x,powered=false]";
    const CHASSIS: &str = "create:linear_chassis[axis=x,sticky_bottom=false,sticky_top=false]";

    #[test]
    fn blocks_saved_without_a_block_entity_get_one_once() {
        let test = "glue::entityless::tests::blocks_saved_without_a_block_entity_get_one_once";
        isolated_assembly(test, || {
            let extra = [(LINK, 0), (REQUESTER, 0), (CHASSIS, 0)];
            let (mut s, world) = TestServer::with_extra_states(&[], &extra, register_kinetics);
            with_test_world(world, || {
                let (link, requester, whole) = ([4, 64, 4], [5, 80, 4], [6, 64, 4]);
                for (pos, name) in [(link, LINK), (requester, REQUESTER), (whole, CHASSIS)] {
                    s.place(pos, name);
                    let block = s.state(name).block();
                    s.entity_blocks.insert(block, kind().unwrap());
                }
                s.set_entity_kind(whole, kind().unwrap());
                with_world(|w| w.dims[0].chassis_range.insert(whole, 3));
                s.writes.clear();
                let blocks = vec![
                    (link, Block::StockLink),
                    (requester, Block::RedstoneRequester),
                    (whole, Block::LinearChassis),
                ];
                give_missing(&mut s.level(), [0, 0], blocks.clone());
                let written: Vec<_> = s
                    .writes
                    .iter()
                    .map(|(pos, state, _)| (*pos, *state))
                    .collect();
                let air = s.state("minecraft:air");
                let want = [
                    (link, air),
                    (link, s.state(LINK)),
                    (requester, air),
                    (requester, s.state(REQUESTER)),
                ];
                assert_eq!(written, want);
                assert_eq!(s.set_changed, [link, requester]);
                for pos in [link, requester] {
                    let lv = s.level();
                    assert!(lv.host.block_entity(lv.level, pos).is_some());
                    assert!(stock::keeps(0, pos), "{pos:?}");
                }
                assert_eq!(with_world(|w| w.dims[0].chassis_range[&whole]), Some(3));

                give_missing(&mut s.level(), [0, 0], blocks);
                assert_eq!((s.writes.len(), s.resent.len()), (want.len(), 1));
            });
        });
    }
}
