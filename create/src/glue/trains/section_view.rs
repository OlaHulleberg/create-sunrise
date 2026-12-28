//! The coloured signal sections a player with a signal in hand sees along the track near them
//! (`TrackTargetingClient.clientTick`, `TrackGraphVisualizer.visualiseSignalEdgeGroups`). Create's
//! clients hold the track graph; here the server sends who holds a signal the stretches
//! (`create_engine::section_view`) whenever they change, and the client draws them while it does.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::clients::PerClient;
use crate::glue::outline::{Shown, Thick, thick_lines};
use crate::platform::wire::{Reader, Writer};
use crate::platform::{ClientHost, Hand, Host, PlayerRef, SubmitCustomGeometryEvent};
use create_engine::network::PointKind;
use create_engine::section_view::{COLORS, Stretch, WIDTH};
use create_engine::track_preview::Line;
use std::cell::RefCell;

/// Server to client: the stretches near the player.
pub const CHANNEL: &str = "create:signal_sections";

/// How often a holder's stretches are looked at again, in ticks.
const EVERY: i64 = 4;

thread_local! {
    /// What each holder's client was last sent.
    static SENT: PerClient<Vec<Stretch>> = PerClient::default();
    /// The client's lines, a set for each colour.
    static LINES: RefCell<Vec<(Vec<Line>, u32)>> = const { RefCell::new(Vec::new()) };
    static SHOWN: RefCell<Vec<Thick>> = const { RefCell::new(Vec::new()) };
}

pub fn client_reset() {
    LINES.with_borrow_mut(Vec::clear);
    SHOWN.with_borrow_mut(Vec::clear);
}

fn holds_signal(host: &dyn Host, player: PlayerRef) -> bool {
    crate::glue::items::held(host, player, Hand::Main)
        .and_then(|s| super::tracks::targeting_kind(host, s.item()))
        == Some(PointKind::Signal)
}

/// Sends each player with a signal in hand the sections near them: at once when they take it,
/// then as the track or they move.
pub fn refresh(lv: &mut ServerLevel<'_>) {
    let due = lv.game_time() % EVERY == 0;
    for player in lv.players() {
        if !holds_signal(&*lv.host, player) {
            SENT.with(|s| s.remove(player.uuid()));
            continue;
        }
        let known = SENT.with(|s| s.with(player.uuid(), |_| ())).is_some();
        if known && !due {
            continue;
        }
        let Some(eye) = player.entity().eye_position(&*lv.host) else {
            continue;
        };
        super::railway::railway_ready();
        let dim = lv.dim;
        let view = with_world(|w| w.railway.net.section_view(dim, eye)).unwrap_or_default();
        if SENT.with(|s| s.tell(player, &view)) {
            let data = encode(eye.map(|v| v.floor() as i32), &view);
            crate::glue::net::send_latest_to_players(lv.host, &[player], CHANNEL, &[], &data);
        }
    }
}

/// The points as they lie from `base`, near enough for single precision.
fn encode(base: [i32; 3], view: &[Stretch]) -> Vec<u8> {
    let mut w = Writer::new();
    w.put(&base);
    w.put_len(view.len());
    for stretch in view {
        w.put(&stretch.color);
        let from_base = |p: &[f64; 3]| [0, 1, 2].map(|i| (p[i] - f64::from(base[i])) as f32);
        w.put(&stretch.points.iter().map(from_base).collect::<Vec<_>>());
    }
    w.into_bytes()
}

fn decode(data: &[u8]) -> Option<Vec<Stretch>> {
    let mut r = Reader::new(data);
    let base: [i32; 3] = r.take().ok()?;
    let count = r.take_len(2).ok()?;
    let mut view = Vec::with_capacity(count);
    for _ in 0..count {
        let color = r.take().ok()?;
        let points: Vec<[f32; 3]> = r.take().ok()?;
        let in_world = |p: [f32; 3]| [0, 1, 2].map(|i| f64::from(base[i]) + f64::from(p[i]));
        let points = points.into_iter().map(in_world).collect();
        view.push(Stretch { color, points });
    }
    r.rest().is_empty().then_some(view)
}

pub fn from_server(data: &[u8]) {
    let Some(view) = decode(data) else {
        return;
    };
    let mut lines: Vec<(Vec<Line>, u32)> = COLORS.map(|c| (Vec::new(), c)).into();
    for stretch in view {
        let Some((of_color, _)) = lines.get_mut(usize::from(stretch.color)) else {
            continue;
        };
        of_color.extend(stretch.points.windows(2).map(|p| Line {
            from: p[0],
            to: p[1],
            width: WIDTH,
        }));
    }
    lines.retain(|(of_color, _)| !of_color.is_empty());
    LINES.with_borrow_mut(|l| *l = lines);
}

/// `TrackGraphVisualizer`'s lines are shown again each tick a signal is in hand, and fade after.
pub fn client_tick(host: &dyn ClientHost) {
    show(host.local_player().is_some_and(|p| holds_signal(host, p)));
}

/// The lines stay known while the signal is away: a server that lags may miss that it was, and
/// then does not send them again.
fn show(holds: bool) {
    LINES.with_borrow(|lines| {
        SHOWN.with_borrow_mut(|shown| {
            if !holds || lines.is_empty() {
                shown.iter_mut().for_each(Shown::tick);
                shown.retain(Option::is_some);
            } else {
                *shown = lines.iter().cloned().map(Shown::new).collect();
            }
        });
    });
}

pub fn submit_custom_geometry(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    SHOWN.with_borrow(|shown| {
        if !shown.is_empty() {
            thick_lines(host, event, shown.iter());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_reaches_the_client_as_it_was_far_from_the_middle_of_the_world() {
        let far = 29_999_000.0;
        let view = vec![Stretch {
            color: 3,
            points: vec![
                [far + 0.5, 64.078_125, -far],
                [far + 8.4375, 64.078_125, -far],
            ],
        }];
        let data = encode([far as i32, 70, -far as i32], &view);
        assert_eq!(decode(&data), Some(view));
        assert_eq!(decode(&data[..data.len() - 1]), None);
    }

    #[test]
    fn a_signal_taken_back_shows_its_sections_without_another_message() {
        client_reset();
        let view = [Stretch {
            color: 1,
            points: vec![[0.5, 64.0, 0.5], [8.5, 64.0, 0.5]],
        }];
        from_server(&encode([0, 64, 0], &view));
        let shown = || SHOWN.with_borrow(Vec::len);
        show(true);
        assert_eq!(shown(), 1);
        for _ in 0..200 {
            show(false);
        }
        assert_eq!(shown(), 0);
        show(true);
        assert_eq!(shown(), 1);
        client_reset();
        show(true);
        assert_eq!(shown(), 0);
    }
}
