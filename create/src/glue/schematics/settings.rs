//! The settings a schematic keeps, which Create's clients hold (`SmartBlockEntity.write` with
//! `clientPacket`) and the port's are not sent: the quill asks for them as it saves, so nobody
//! else pays for them. Only blocks in chunks the player's client was sent are answered, as only
//! those would have reached it in Create. The server answers one request a tick, the players
//! taking turns, in parts of about [`PART`] bytes, and rests after a larger one.

use super::{block_of, quill, saved_data};
use crate::glue::names::Named as _;
use crate::glue::net;
use crate::glue::server::ServerLevel;
use crate::platform::{Compound, Tag};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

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
    /// The level and chunks the client of each player online holds.
    sent: HashMap<u128, (usize, HashSet<[i32; 2]>)>,
    /// The last request of each player waiting, the longest wait first.
    asked: VecDeque<(u128, Request)>,
    /// The one to answer this tick.
    turn: Option<(u128, Request)>,
    /// Ticks without a turn left.
    rest: usize,
}

thread_local! {
    static SERVER: RefCell<Server> = RefCell::default();
}

pub(crate) fn player_logged_in(player: u128) {
    SERVER.with_borrow_mut(|s| s.sent.insert(player, Default::default()));
}

/// `ChunkWatchEvent.Sent`, which may come after its player left.
pub(crate) fn chunk_sent(player: u128, dim: usize, chunk: [i32; 2]) {
    SERVER.with_borrow_mut(|s| {
        let Some(held) = s.sent.get_mut(&player) else {
            return;
        };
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
        s.asked.retain(|(p, _)| *p != player);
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
    let request = (*serial, blocks);
    SERVER.with_borrow_mut(|s| match s.asked.iter_mut().find(|(p, _)| *p == player) {
        Some((_, waiting)) => *waiting = request,
        None => s.asked.push_back((player, request)),
    });
}

/// Answers the player whose turn it is, once their level ticks: the serial, then a list with
/// the settings of each block asked for, in order, as far as the part goes.
pub(super) fn answer(lv: &mut ServerLevel<'_>) {
    let turn = SERVER.with_borrow_mut(|s| {
        if lv.dim == 0 {
            s.turn = if s.rest == 0 {
                s.asked.pop_front()
            } else {
                s.rest -= 1;
                None
            };
        }
        s.turn.as_ref().map(|(player, _)| *player)
    });
    let Some(id) = turn else { return };
    let Some(player) = lv.players().into_iter().find(|p| p.uuid() == id) else {
        return;
    };
    let Some((_, (serial, blocks))) = SERVER.with_borrow_mut(|s| s.turn.take()) else {
        return;
    };
    let (settings, size) = part(lv, id, &blocks);
    SERVER.with_borrow_mut(|s| s.rest = size.saturating_sub(PART) / PART);
    let Ok(list) = Tag::List(settings).to_network_bytes() else {
        return;
    };
    let message = [&serial[..], &list].concat();
    net::send_to_player(&mut *lv.host, player, quill::CHANNEL, &message);
}

fn part(lv: &ServerLevel<'_>, player: u128, blocks: &[[i32; 3]]) -> (Vec<Tag>, usize) {
    let mut out = Vec::new();
    let mut size = 0usize;
    for &pos in blocks {
        let data = if holds(player, lv.dim, pos) {
            settings(lv, pos)
        } else {
            Some(Compound::new())
        };
        let sent = data.map(Tag::Compound).and_then(|tag| {
            let n = tag.to_network_bytes().ok()?.len();
            (n <= LARGEST).then_some((tag, n))
        });
        let (tag, n) = sent.unwrap_or((Tag::Compound(Compound::new()), LARGEST));
        out.push(tag);
        size += n;
        if size >= PART {
            break;
        }
    }
    (out, size)
}

/// The settings of the block at `pos`, if any; None when they are over [`LARGEST`].
fn settings(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Compound> {
    if lv.host.block_entity(lv.level, pos).is_none() {
        return Some(Compound::new());
    }
    match block_of(lv.block(pos)) {
        Some(block) if saved_data::has_settings(block) => {
            saved_data::client_settings(lv, pos, block, LARGEST)
        }
        Some(_) => Some(Compound::new()),
        None => {
            let state = lv.level.block_state(&*lv.host, pos)?;
            let name = state.block().name(&*lv.host);
            saved_data::addon_client_settings(lv, pos, &name, LARGEST)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_holds_only_the_chunks_of_their_level_sent_and_not_taken_back() {
        clear();
        player_logged_in(1);
        chunk_sent(1, 0, [0, 0]);
        chunk_sent(1, 0, [-1, 0]);
        assert!(holds(1, 0, [-1, 64, 15]));
        assert!(!holds(1, 0, [16, 64, 0]) && !holds(1, 1, [0, 64, 0]) && !holds(2, 0, [0, 64, 0]));
        chunk_unwatched(1, 0, [0, 0]);
        assert!(!holds(1, 0, [0, 64, 0]));
        chunk_sent(1, 1, [5, 5]);
        assert!(holds(1, 1, [80, 64, 80]) && !holds(1, 0, [-1, 64, 0]));
        player_logged_out(1);
        chunk_sent(1, 1, [5, 5]);
        assert!(SERVER.with_borrow(|s| s.sent.is_empty()));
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
            let (_, (serial, blocks)) = &s.asked[0];
            assert_eq!((*serial, blocks.len()), ([9, 0, 0, 0], ASKED));
            assert_eq!(blocks[0], [-1; 3]);
        });
        clear();
    }

    #[test]
    fn one_request_is_answered_a_tick_and_players_take_turns() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::schematics::settings::tests::one_request_is_answered_a_tick_and_players_take_turns",
            || {
                let (mut s, _) = TestServer::with_extra_states(
                    &[],
                    &[],
                    crate::glue::kinetics::register_kinetics,
                );
                let request = [0; 4 + 12];
                for player in 1..=3 {
                    ask(player, &request);
                }
                let mut turns = Vec::new();
                for _ in 0..6 {
                    // Player 1 floods.
                    for _ in 0..5 {
                        ask(1, &request);
                    }
                    let waiting = SERVER.with_borrow(|s| s.asked.len());
                    answer(&mut s.level());
                    SERVER.with_borrow(|s| {
                        assert_eq!(s.asked.len(), waiting - 1);
                        turns.push(s.turn.as_ref().unwrap().0);
                    });
                }
                assert_eq!(turns, [1, 2, 3, 1, 1, 1]);
                ask(2, &request);
                SERVER.with_borrow_mut(|s| s.rest = 2);
                let turn = [(); 3].map(|()| {
                    answer(&mut s.level());
                    SERVER.with_borrow(|s| s.turn.is_some())
                });
                assert_eq!(turn, [false, false, true]);
            },
        );
    }

    /// The fake block entity has no data to give, so the answer is the record's alone.
    #[test]
    fn repeated_positions_read_only_settings_and_end_with_the_part() {
        use crate::glue::entity_data;
        use crate::glue::trains::test_server::{BEARING_UP, TestServer, isolated_assembly};
        use create_engine::Block;
        isolated_assembly(
            "glue::schematics::settings::tests::repeated_positions_read_only_settings_and_end_with_the_part",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[],
                    crate::glue::kinetics::register_kinetics,
                );
                let pos = [1, 64, 0];
                s.place(pos, BEARING_UP);
                s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
                player_logged_in(1);
                chunk_sent(1, 0, [0, 0]);
                let asked = [pos; ASKED];
                crate::glue::world::with_test_world(world, || {
                    let lv = s.level();
                    let with = |key: &str, bytes: usize| {
                        let fields = [
                            ("ScrollOption".into(), Tag::Int(2)),
                            (key.into(), Tag::ByteArray(vec![0; bytes])),
                        ];
                        let block = Block::MechanicalBearing;
                        entity_data::record(lv.level, pos, block, fields.into());
                        part(&lv, 1, &asked).0
                    };
                    let option = Tag::compound([("ScrollOption", Tag::Int(2))]);
                    assert_eq!(with("Bearing", 4 * LARGEST), vec![option; ASKED]);
                    assert_eq!(with("Owner", PART / 2).len(), 2);
                    let none = Tag::Compound(Compound::new());
                    assert_eq!(with("Owner", LARGEST), [none]);
                });
            },
        );
    }
}
