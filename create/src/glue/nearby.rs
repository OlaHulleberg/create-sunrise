//! Who is told of a machine: the players who have its block entity's column in view, as the game
//! sends a block entity's update (`ChunkMap.getPlayers`). What changes goes to those watching now
//! ([`by_watchers`]). One who comes to see a column is told what stands there once the column was
//! sent to them (`Subsystem::show_columns`), between the two messages of `create:columns`: at the
//! first their client drops what it kept of those columns, and from the second on it knows them.
//! A client also drops a column's machines as the column leaves its view.

use super::net;
use super::server::ServerLevel;
use super::subsystem::Subsystem;
use crate::platform::PlayerRef;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

type Pos = [i32; 3];

/// Columns by chunk coordinates.
pub type Columns = HashSet<[i32; 2]>;

/// The server's message: whether the columns after it are told whole now, then each one.
pub const CHANNEL: &str = "create:columns";

pub fn column([x, _, z]: Pos) -> [i32; 2] {
    [x >> 4, z >> 4]
}

/// The positions of `all` in `columns`, sorted.
pub fn within<'a>(columns: &Columns, all: impl IntoIterator<Item = &'a Pos>) -> Vec<Pos> {
    let mut here: Vec<Pos> = (all.into_iter().copied())
        .filter(|&p| columns.contains(&column(p)))
        .collect();
    here.sort_unstable();
    here
}

thread_local! {
    /// Columns sent to a player since their level last ticked, by level and player.
    static SENT: RefCell<BTreeMap<(usize, u128), Columns>> = const { RefCell::new(BTreeMap::new()) };
    /// The columns this client was told whole.
    static KNOWN: RefCell<Columns> = RefCell::default();
}

/// `ChunkWatchEvent.Sent`.
pub(crate) fn chunk_sent(player: u128, dim: usize, chunk: [i32; 2]) {
    SENT.with_borrow_mut(|s| s.entry((dim, player)).or_default().insert(chunk));
}

/// The world closed.
pub(crate) fn forget() {
    SENT.take();
}

/// Tells each player what stands in the columns they were sent since the last tick, as this one
/// leaves it.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>, systems: &[&dyn Subsystem]) {
    let dim = lv.dim;
    let sent: Vec<_> = SENT.with_borrow_mut(|s| {
        let here = s.extract_if((dim, 0)..=(dim, u128::MAX), |_, _| true);
        here.map(|((_, player), columns)| (player, columns))
            .collect()
    });
    for (uuid, mut columns) in sent {
        let Some(player) = lv.players().into_iter().find(|p| p.uuid() == uuid) else {
            continue;
        };
        columns.retain(|&[x, z]| lv.watchers([x << 4, 0, z << 4]).contains(&player));
        if columns.is_empty() {
            continue;
        }
        net::send_to_player(&mut *lv.host, player, CHANNEL, &encode(false, &columns));
        for s in systems {
            s.show_columns(lv, player, &columns);
        }
        net::send_to_player(&mut *lv.host, player, CHANNEL, &encode(true, &columns));
    }
}

/// `changed` split by who watches: each group of players with the positions all of them see.
pub fn by_watchers(lv: &ServerLevel<'_>, changed: &[Pos]) -> Vec<(Vec<PlayerRef>, Vec<Pos>)> {
    let mut columns: BTreeMap<[i32; 2], Vec<Pos>> = BTreeMap::new();
    for &pos in changed {
        columns.entry(column(pos)).or_default().push(pos);
    }
    let mut seen: BTreeMap<u128, (PlayerRef, Vec<Pos>)> = BTreeMap::new();
    for here in columns.into_values() {
        for player in lv.watchers(here[0]) {
            let (_, all) = seen
                .entry(player.uuid())
                .or_insert_with(|| (player, Vec::new()));
            all.extend(&here);
        }
    }
    let mut groups: Vec<(Vec<PlayerRef>, Vec<Pos>)> = Vec::new();
    for (player, all) in seen.into_values() {
        match groups.iter_mut().find(|(_, other)| *other == all) {
            Some((players, _)) => players.push(player),
            None => groups.push((vec![player], all)),
        }
    }
    groups
}

fn encode(whole: bool, columns: &Columns) -> Vec<u8> {
    let mut out = vec![u8::from(whole)];
    out.extend(columns.iter().flatten().flat_map(|v| v.to_le_bytes()));
    out
}

fn decode(data: &[u8]) -> Option<(bool, Columns)> {
    let (&whole, rest) = data.split_first()?;
    let (columns, []) = rest.as_chunks::<8>() else {
        return None;
    };
    let int = |b: &[u8]| i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let columns = columns.iter().map(|c| [int(&c[..4]), int(&c[4..])]);
    Some((whole != 0, columns.collect()))
}

/// The server's word on the columns it tells of, on a client.
pub(super) fn server_message(systems: &[&dyn Subsystem], data: &[u8]) {
    match decode(data) {
        Some((true, columns)) => KNOWN.with_borrow_mut(|k| k.extend(columns)),
        Some((false, columns)) => client_forgets(systems, &columns),
        None => {}
    }
}

/// This client's `columns` left its view, or are told anew.
pub(crate) fn client_forgets(systems: &[&dyn Subsystem], columns: &Columns) {
    KNOWN.with_borrow_mut(|k| k.retain(|c| !columns.contains(c)));
    for s in systems {
        s.forget_columns(columns);
    }
}

/// Whether this client was told all of the column of `pos`: what it draws of a block there before
/// that may lack what the block holds.
pub(crate) fn known(pos: Pos) -> bool {
    KNOWN.with_borrow(|k| k.contains(&column(pos)))
}

/// Has this client know the column of `pos`, as if told by a server.
#[cfg(test)]
pub(crate) fn tell(pos: Pos) {
    KNOWN.with_borrow_mut(|k| k.insert(column(pos)));
}

/// The client left its level.
pub(super) fn client_reset() {
    KNOWN.take();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::SUBSYSTEMS;
    use crate::glue::processing::press as presses;
    use crate::glue::trains::test_server::TestServer;
    use crate::glue::world::{with_test_world, with_world};
    use create_engine::display::{self, Shown};
    use create_engine::press::{self, Mode, Press};

    const NEAR: u128 = 1;
    const FAR: u128 = 2;
    const HERE: Pos = [3, 64, 3];
    const THERE: Pos = [163, 64, 3];

    /// Two players, each with the column of one place in view.
    fn apart(run: impl FnOnce(&mut TestServer)) {
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            forget();
            for (player, at) in [(NEAR, HERE), (FAR, THERE)] {
                s.join(player);
                s.online.push(player);
                s.views.insert(player, vec![column(at)]);
            }
            run(&mut s);
        });
    }

    fn set_press(pos: Pos, running: bool) {
        with_world(|w| {
            let mut p = Press::default();
            if running {
                p.start(Mode::World);
            }
            w.dims[0].presses.insert(pos, p);
            w.dims[0].press_changes.push(pos);
        });
    }

    fn presses_told(s: &mut TestServer, player: u128) -> Vec<(Pos, bool)> {
        let sent = std::mem::take(&mut s.sent).into_iter();
        let (theirs, rest): (Vec<_>, Vec<_>) = sent.partition(|m| m.0 == player);
        s.sent = rest;
        let on = theirs.iter().filter(|m| m.1 == press::CHANNEL);
        on.flat_map(|m| press::decode(&m.2))
            .map(|(pos, p)| (pos, p.running))
            .collect()
    }

    #[test]
    fn a_change_goes_to_the_players_watching_its_column() {
        apart(|s| {
            set_press(HERE, true);
            set_press(THERE, true);
            presses::tick_presses(&mut s.level());
            assert_eq!(presses_told(s, NEAR), [(HERE, true)]);
            assert_eq!(presses_told(s, FAR), [(THERE, true)]);
            // Both in view of one, and the last word reaches everyone who sees it.
            s.views.insert(FAR, vec![column(HERE), column(THERE)]);
            set_press(HERE, false);
            set_press(THERE, false);
            presses::tick_presses(&mut s.level());
            assert_eq!(presses_told(s, NEAR), [(HERE, false)]);
            assert_eq!(presses_told(s, FAR), [(HERE, false), (THERE, false)]);
        });
    }

    #[test]
    fn a_running_press_is_told_again_as_its_speed_changes() {
        apart(|s| {
            set_press(HERE, true);
            presses::tick_presses(&mut s.level());
            assert_eq!(presses_told(s, NEAR), [(HERE, true)]);
            presses::tick_presses(&mut s.level());
            assert_eq!(presses_told(s, NEAR), []);
            for system in SUBSYSTEMS {
                system.speed_changed(&mut s.level(), HERE, 0.0);
            }
            presses::tick_presses(&mut s.level());
            assert_eq!(presses_told(s, NEAR), [(HERE, true)]);
        });
    }

    #[test]
    fn a_column_sent_to_a_player_is_told_whole_between_its_two_messages() {
        apart(|s| {
            set_press(HERE, true);
            set_press(THERE, true);
            presses::tick_presses(&mut s.level());
            s.sent.clear();
            let come = |s: &mut TestServer| {
                chunk_sent(FAR, 0, column(HERE));
                level_tick(&mut s.level(), SUBSYSTEMS);
            };
            // Left again before the tick.
            come(s);
            assert!(s.sent.is_empty());
            s.views.insert(FAR, vec![column(HERE)]);
            come(s);
            let marks: Vec<_> = (s.sent.iter())
                .filter(|m| m.1 == CHANNEL)
                .map(|m| decode(&m.2).unwrap())
                .collect();
            let here = Columns::from([column(HERE)]);
            assert_eq!(marks, [(false, here.clone()), (true, here)]);
            assert_eq!(s.sent.first().unwrap().1, CHANNEL);
            assert_eq!(s.sent.last().unwrap().1, CHANNEL);
            assert_eq!(presses_told(s, FAR), [(HERE, true)]);
            assert!(s.sent.is_empty(), "only who came is told");
            level_tick(&mut s.level(), SUBSYSTEMS);
            assert!(s.sent.is_empty(), "told once");
        });
    }

    #[test]
    fn a_client_knows_a_column_once_told_and_until_it_leaves() {
        client_reset();
        let here = Columns::from([column(HERE)]);
        assert!(!known(HERE));
        server_message(SUBSYSTEMS, &encode(false, &here));
        assert!(!known(HERE));
        server_message(SUBSYSTEMS, &encode(true, &here));
        assert!(known(HERE) && !known(THERE));
        client_forgets(SUBSYSTEMS, &here);
        assert!(!known(HERE));
        assert_eq!(decode(&[1, 0]), None);
        assert_eq!(decode(&[]), None);
    }

    #[test]
    fn every_player_sees_a_board_turn_whatever_else_they_see() {
        apart(|s| {
            s.views.insert(FAR, vec![column(HERE), column(THERE)]);
            with_world(|w| {
                let d = &mut w.dims[0].displays;
                for pos in [HERE, THERE] {
                    let mut board = display::Board {
                        controller: true,
                        x_size: 2,
                        y_size: 1,
                        ..Default::default()
                    };
                    for section in board.lines().iter_mut().flat_map(|l| &mut l.sections) {
                        section.transition = true;
                    }
                    d.boards.insert(pos, board);
                    d.shown.push(pos);
                }
            });
            crate::glue::display::send_changed(&mut s.level());
            let turning = |player: u128| -> Vec<Pos> {
                (s.sent.iter())
                    .filter(|m| m.0 == player && m.1 == display::CHANNEL)
                    .flat_map(|m| display::decode(&m.2))
                    .filter_map(|shown| match shown {
                        Shown::Board { pos, lines, .. } => {
                            let mut all = lines.iter().flat_map(|l| &l.sections);
                            all.any(|s| s.transition).then_some(pos)
                        }
                        _ => None,
                    })
                    .collect()
            };
            assert_eq!(turning(NEAR), [HERE]);
            assert_eq!(turning(FAR), [HERE, THERE]);
        });
    }
}
