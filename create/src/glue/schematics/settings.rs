//! The settings a schematic keeps, which Create's clients hold (`SmartBlockEntity.write` with
//! `clientPacket`) and the port's are not sent: the quill asks for them as it saves, so nobody
//! else pays for them. Only blocks in chunks the player's client was sent are answered, as only
//! those would have reached it in Create; one request a player each tick, in parts of about
//! [`PART`] bytes.

use super::{block_of, quill, saved_data};
use crate::glue::net;
use crate::glue::server::ServerLevel;
use crate::platform::{Compound, Tag};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The most blocks one request names.
pub(super) const ASKED: usize = 1024;
/// A part is sent once it holds this much.
const PART: usize = 64 * 1024;
/// The largest single block's settings sent, well inside a message.
const LARGEST: usize = 512 * 1024;

/// A save's serial and the blocks it asks for.
type Request = ([u8; 4], Vec<[i32; 3]>);

#[derive(Default)]
struct Server {
    /// The level and chunks each player's client holds.
    sent: HashMap<u128, (usize, HashSet<[i32; 2]>)>,
    asked: HashMap<u128, Request>,
}

thread_local! {
    static SERVER: RefCell<Server> = RefCell::default();
}

/// `ChunkWatchEvent.Sent`.
pub(crate) fn chunk_sent(player: u128, dim: usize, chunk: [i32; 2]) {
    SERVER.with_borrow_mut(|s| {
        let held = s.sent.entry(player).or_default();
        if held.0 != dim {
            *held = (dim, HashSet::new());
        }
        held.1.insert(chunk);
    });
}

/// `ChunkWatchEvent.UnWatch`.
pub(crate) fn chunk_unwatched(player: u128, dim: usize, chunk: [i32; 2]) {
    SERVER.with_borrow_mut(|s| {
        if let Some((_, chunks)) = s.sent.get_mut(&player).filter(|held| held.0 == dim) {
            chunks.remove(&chunk);
        }
    });
}

pub(crate) fn player_logged_out(player: u128) {
    SERVER.with_borrow_mut(|s| {
        s.sent.remove(&player);
        s.asked.remove(&player);
    });
}

pub(super) fn clear() {
    SERVER.with_borrow_mut(|s| *s = Server::default());
}

fn holds(player: u128, dim: usize, pos: [i32; 3]) -> bool {
    SERVER.with_borrow(|s| {
        s.sent
            .get(&player)
            .is_some_and(|(d, chunks)| *d == dim && chunks.contains(&[pos[0] >> 4, pos[2] >> 4]))
    })
}

/// A request: its serial and the blocks, three ints each.
pub(super) fn ask(player: u128, rest: &[u8]) {
    let Some((serial, rest)) = rest.split_first_chunk::<4>() else {
        return;
    };
    let blocks: Vec<[i32; 3]> = rest
        .as_chunks::<12>()
        .0
        .iter()
        .take(ASKED)
        .map(|b| std::array::from_fn(|i| i32::from_le_bytes(std::array::from_fn(|j| b[i * 4 + j]))))
        .collect();
    SERVER.with_borrow_mut(|s| s.asked.insert(player, (*serial, blocks)));
}

/// Answers the players of `lv` who asked: the serial, then a list with the settings of each
/// block asked for, in order, as far as the part goes.
pub(super) fn answer(lv: &mut ServerLevel<'_>) {
    if SERVER.with_borrow(|s| s.asked.is_empty()) {
        return;
    }
    for player in lv.players() {
        let id = player.uuid();
        let Some((serial, blocks)) = SERVER.with_borrow_mut(|s| s.asked.remove(&id)) else {
            continue;
        };
        let mut out = Vec::new();
        let mut size = 0usize;
        for pos in blocks {
            let data = holds(id, lv.dim, pos)
                .then(|| settings(lv, pos))
                .flatten()
                .unwrap_or_default();
            let tag = Tag::Compound(data);
            let n = tag.to_network_bytes().map_or(usize::MAX, |b| b.len());
            out.push(if n > LARGEST {
                Tag::Compound(Compound::new())
            } else {
                tag
            });
            size = n.saturating_add(size);
            if size >= PART {
                break;
            }
        }
        let Ok(list) = Tag::List(out).to_network_bytes() else {
            continue;
        };
        let message = [&serial[..], &list].concat();
        net::send_to_player(&mut *lv.host, player, quill::CHANNEL, &message);
    }
}

fn settings(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Compound> {
    let block = block_of(lv.block(pos)).filter(|b| saved_data::has_settings(*b))?;
    let data = lv.host.block_entity(lv.level, pos)?.data(&*lv.host)?;
    Some(saved_data::client_settings(block, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_holds_only_the_chunks_of_their_level_sent_and_not_taken_back() {
        clear();
        chunk_sent(1, 0, [0, 0]);
        chunk_sent(1, 0, [-1, 0]);
        assert!(holds(1, 0, [-1, 64, 15]));
        assert!(!holds(1, 0, [16, 64, 0]) && !holds(1, 1, [0, 64, 0]) && !holds(2, 0, [0, 64, 0]));
        chunk_unwatched(1, 0, [0, 0]);
        assert!(!holds(1, 0, [0, 64, 0]));
        chunk_sent(1, 1, [5, 5]);
        assert!(holds(1, 1, [80, 64, 80]) && !holds(1, 0, [-1, 64, 0]));
        player_logged_out(1);
        assert!(!holds(1, 1, [80, 64, 80]));
    }

    #[test]
    fn a_request_is_bounded_and_a_short_one_is_ignored() {
        clear();
        ask(1, &[1, 2, 3]);
        assert!(SERVER.with_borrow(|s| s.asked.is_empty()));
        let mut long = vec![9, 0, 0, 0];
        long.extend([255; 12].repeat(ASKED + 5));
        ask(1, &long);
        SERVER.with_borrow(|s| {
            let (serial, blocks) = &s.asked[&1];
            assert_eq!((*serial, blocks.len()), ([9, 0, 0, 0], ASKED));
            assert_eq!(blocks[0], [-1; 3]);
        });
        clear();
    }
}
