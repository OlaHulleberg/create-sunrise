//! Funnels' and tunnels' flaps: the server notes each flap (`FunnelBlockEntity.flap`,
//! `BeltTunnelBlockEntity.flap`) and writes them to its block entity after the tick (as
//! `FunnelFlapPacket`, `TunnelFlapPacket` bring them); clients swing them back to rest
//! (`LerpedFloat` chasing 0) and draw them
//! (`FlapStuffs.renderFlaps`). A funnel facing up or down has no flap to swing: its sound is
//! played from here, as each change of its data would have clients draw it anew.

use super::super::server::ServerLevel;
use super::info_at;
use crate::platform::{Compound, Tag};
use create_engine::Block;
use create_engine::kinetics::Dir;
use std::cell::RefCell;

/// The block entity key holding a funnel's or tunnel's latest flaps, synced to its clients: the
/// game time they were at and the block that flapped, so that data copied elsewhere (`/clone`) or
/// put where another stood tells which flaps are its own; then each flap as its side times two,
/// plus one inward.
pub const KEY: &str = "Flaps";

/// The side a funnel's flap is noted on (a tunnel's are its sides, 0 to 5).
pub const FUNNEL: u8 = 6;

thread_local! {
    /// Flaps noted this tick: level, block, side and inward.
    #[allow(clippy::type_complexity)]
    static FLAPS: RefCell<Vec<(usize, [i32; 3], u8, bool)>> = const { RefCell::new(Vec::new()) };
}

/// `FunnelBlockEntity.flap`: the funnel at `pos` flaps in or out (`funnel::flaps`).
pub fn funnel(lv: &ServerLevel<'_>, pos: [i32; 3], inward: bool) {
    let Some((block, info)) = info_at(lv, pos) else {
        return;
    };
    if !create_engine::funnel::is_funnel(block)
        || !info
            .facing
            .is_some_and(|f| create_engine::funnel::flaps(f, inward))
    {
        return;
    }
    let dim = lv.dim;
    FLAPS.with_borrow_mut(|f| f.push((dim, pos, FUNNEL, inward)));
}

/// `BeltTunnelInteractionHandler.flapTunnel`: the tunnel over the belt segment `segment` flaps
/// on `side`, when one is there.
pub fn tunnel(lv: &ServerLevel<'_>, segment: [i32; 3], side: Dir, inward: bool) {
    let pos = [segment[0], segment[1] + 1, segment[2]];
    if !info_at(lv, pos)
        .is_some_and(|(b, _)| matches!(b, Block::AndesiteTunnel | Block::BrassTunnel))
    {
        return;
    }
    let dim = lv.dim;
    FLAPS.with_borrow_mut(|f| f.push((dim, pos, side as u8, inward)));
}

fn swings(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    info_at(lv, pos)
        .and_then(|(_, info)| info.facing)
        .is_some_and(create_engine::funnel::has_flap)
}

/// This tick's flaps of this level go to their block entities (`FunnelFlapPacket`,
/// `TunnelFlapPacket`), for their clients to swing them.
pub fn send(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut mine: Vec<([i32; 3], u8, bool)> = FLAPS.with_borrow_mut(|f| {
        if f.is_empty() {
            return Vec::new();
        }
        let mine = f
            .iter()
            .filter(|e| e.0 == dim)
            .map(|e| (e.1, e.2, e.3))
            .collect();
        f.retain(|e| e.0 != dim);
        mine
    });
    mine.sort_by_key(|e| (e.0, e.1));
    mine.dedup_by_key(|e| (e.0, e.1));
    let now = lv.game_time() as i32;
    for group in mine.chunk_by(|a, b| a.0 == b.0) {
        let pos = group[0].0;
        if group[0].1 == FUNNEL && !swings(lv, pos) {
            crate::glue::processing::play_sounds(
                lv,
                pos,
                crate::platform::SoundSource::Blocks,
                create_engine::funnel::flap_sound(false),
            );
            continue;
        }
        let Some(e) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let mut v = vec![now, pos[0], pos[1], pos[2]];
        v.extend(
            group
                .iter()
                .map(|(_, side, inward)| i32::from(*side) * 2 + i32::from(*inward)),
        );
        let _ = e.merge_data(
            &mut *lv.host,
            Compound::from([(KEY.into(), Tag::IntArray(v))]),
        );
    }
}

/// The flaps the data of the block entity at `pos` holds: their game time, and each one's side and
/// whether inward. None for those of a block elsewhere.
pub fn read(data: &Compound, pos: [i32; 3]) -> Option<(i32, Vec<(u8, bool)>)> {
    let Some(Tag::IntArray(v)) = data.get(&KEY.into()) else {
        return None;
    };
    let (&[at, x, y, z], flaps) = v.split_first_chunk()?;
    if [x, y, z] != pos {
        return None;
    }
    Some((
        at,
        flaps.iter().map(|f| ((f / 2) as u8, f % 2 == 1)).collect(),
    ))
}

/// `FlapStuffs.flapAngle`: segment `segment`'s swing at `flapness`.
pub fn flap_angle(flapness: f32, segment: usize) -> f32 {
    let intensity = if segment == 3 {
        1.5
    } else {
        segment as f32 + 1.0
    };
    let abs = flapness.abs();
    let mut angle = ((1.0 - abs) * std::f32::consts::PI * intensity).sin() * 30.0 * flapness;
    if flapness < 0.0 {
        angle *= 0.5;
    }
    angle
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flap is its own block's: a copy of a used funnel, or one put down elsewhere, has had none.
    #[test]
    fn a_flap_copied_to_another_block_is_not_its_own() {
        let data = Compound::from([(KEY.into(), Tag::IntArray(vec![900, 3, 64, -5, 13, 4]))]);
        assert_eq!(
            read(&data, [3, 64, -5]),
            Some((900, vec![(FUNNEL, true), (2, false)]))
        );
        assert_eq!(read(&data, [3, 65, -5]), None);
        let saved_by_0_2_3 = Compound::from([(KEY.into(), Tag::IntArray(vec![3, 12]))]);
        assert_eq!(read(&saved_by_0_2_3, [3, 64, -5]), None);
    }

    #[test]
    fn a_funnel_without_a_flap_is_heard_and_its_data_left_alone() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        const DOWN: &str =
            "create:andesite_funnel[extracting=true,facing=down,powered=false,waterlogged=false]";
        const SOUTH: &str =
            "create:andesite_funnel[extracting=true,facing=south,powered=false,waterlogged=false]";
        isolated_assembly(
            "glue::logistics::flaps::tests::a_funnel_without_a_flap_is_heard_and_its_data_left_alone",
            || {
                let (mut s, world) = TestServer::with_create(&[(DOWN, 0), (SOUTH, 1)], &[]);
                with_test_world(world, || {
                    for (x, state, sounds) in [(0, SOUTH, 0), (2, DOWN, 2)] {
                        let at = [x, 64, 0];
                        let id = crate::glue::contraptions::num(s.state(state));
                        s.container(at, state, 1);
                        s.entity_data.insert(at, Compound::default());
                        s.set_entity_kind(at, crate::glue::kinetics::kind().unwrap());
                        with_world(|w| w.apply_block_change(0, at, 0, id, false));
                        let mut lv = s.level();
                        funnel(&lv, at, false);
                        send(&mut lv);
                        let told = s.entity_data[&at].contains_key(&KEY.into());
                        assert_eq!(told, sounds == 0, "{state}");
                        assert_eq!(s.sounds.len(), sounds, "{state}");
                    }
                });
            },
        );
    }

    #[test]
    fn flaps_swing_both_ways() {
        assert_eq!(flap_angle(0.0, 0), 0.0);
        assert!(flap_angle(-0.5, 0) < 0.0);
    }
}
