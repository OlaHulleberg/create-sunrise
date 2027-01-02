//! Moving a train with the wrench (`TrainRelocator`): a wrench's click on a standing carriage
//! picks its train, the next click on a track within 24 blocks of where it was picked puts the
//! train there, facing the way the player looks; sneaking or letting go of the wrench gives
//! up. Create picks and previews on the client; here the server keeps the pick, the action bar
//! says what a click does, and while a picking player looks at track the server sends them where
//! the wheels would go (`preview`, `TrainRelocator.relocateClient(.., simulate)`), which their
//! client draws as Create's green line, its last piece red where the train won't fit.

use super::super::server::ServerLevel;
use super::super::subsystem;
use super::super::world::with_world;
use super::railway::{railway_ready, send_trains};
use crate::glue::clients::PerClient;
use crate::platform::{PlayerRef, ServerHost, Text};
use create_engine::network::Place;
use std::cell::RefCell;

/// A player's pick: the train, and where the carriage was clicked.
#[derive(Clone, Copy)]
struct Pick {
    train: u32,
    origin: [f64; 3],
}

/// A track block looked at, and the way (the signs of x and z from the eye to it).
type Looked = ([i32; 3], [i32; 2]);

thread_local! {
    static PICKS: PerClient<Pick> = PerClient::default();
    /// What each picking player was last sent: the track looked at (and the way), or none.
    static SENT: PerClient<Option<Looked>> = PerClient::default();
    /// The track block each player's crosshair is on, as their client says (`H`).
    static HOVERS: PerClient<[i32; 3]> = PerClient::default();
    /// What each picking player's action bar last said, and the ticks until it is said again.
    static SAID: PerClient<(Line, u8)> = PerClient::default();
    /// The client's: the track block it last told of.
    static TOLD: std::cell::Cell<Option<[i32; 3]>> = const { std::cell::Cell::new(None) };
    /// The client's preview: the wheels' places, the rear one first, and whether the train fits.
    static PREVIEW: RefCell<Option<(Vec<[f64; 3]>, bool)>> = const { RefCell::new(None) };
}

/// The preview's channel, server to client: none (empty), or whether it fits and the points.
pub const CHANNEL: &str = "create:train_relocation";

pub fn client_reset() {
    PREVIEW.with_borrow_mut(|p| *p = None);
    TOLD.set(None);
}

/// A client tick: with a wrench in hand, the track block under the crosshair is told to the
/// server when it changes (`relocateClient` reads `mc.hitResult`; the server keeps the pick).
pub fn client_tick(host: &mut dyn crate::platform::ClientHost) {
    let wrench = host
        .local_player()
        .and_then(|p| crate::glue::items::held(&*host, p, crate::platform::Hand::Main))
        .is_some_and(|s| crate::glue::items::is_wrench_stack(&*host, Some(&s)));
    let track = match host.crosshair_target() {
        Some(crate::platform::CrosshairTarget::Block { pos, state, .. }) if wrench => {
            let is_track = super::super::client_state(&*host, state)
                .is_some_and(|(b, _)| b == create_engine::Block::Track);
            is_track.then_some([pos.x, pos.y, pos.z])
        }
        _ => None,
    };
    if TOLD.get() == track {
        return;
    }
    TOLD.set(track);
    let mut m = vec![b'H'];
    if let Some(p) = track {
        for v in p {
            m.extend(v.to_le_bytes());
        }
    }
    crate::glue::net::send_to_server(host, CHANNEL, &m);
}

/// A client's word: the track block its crosshair is on (`H`), or none.
pub fn client_message(player: PlayerRef, data: &[u8]) {
    let Some((b'H', rest)) = data.split_first().map(|(k, r)| (*k, r)) else {
        return;
    };
    let ints: Vec<i32> = rest
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c))
        .collect();
    HOVERS.with(|h| match ints[..] {
        [x, y, z] => h.set(player, [x, y, z]),
        _ => drop(h.remove(player.uuid())),
    });
}

/// What the action bar says while a train is picked (`TrainRelocator.clientTick`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    /// No track looked at: the train's name.
    Picked,
    Valid,
    Invalid,
    TooFar,
}

/// The ticks before the action bar's line is said again: it fades after sixty.
const SAID_EVERY: u8 = 20;

/// `TrainRelocator.clientTick` for each picking player of `lv`: the pick goes when its train is
/// gone or moves, or the wrench left the hand; else the track they look at (as their client says)
/// and where the picked train's wheels would go on it, sent when what they look at changes, and
/// the action bar says whether it fits. A pick given up stops the preview.
pub fn preview(lv: &mut ServerLevel<'_>) {
    for player in lv.players() {
        let Some(pick) = PICKS.with(|p| p.get(player)) else {
            if SENT.with(|s| s.remove(player.uuid())).is_some() {
                crate::glue::net::send_to_player(lv.host, player, CHANNEL, &[]);
            }
            continue;
        };
        let host = &*lv.host;
        let entity = player.entity();
        if entity.is_passenger(host) == Some(true) {
            continue;
        }
        let Some((moving, name)) = standing(pick.train) else {
            PICKS.with(|p| p.remove(player.uuid()));
            continue;
        };
        let given_up = if moving {
            Some("create.train.cannot_relocate_moving")
        } else {
            (!holds_wrench(host, player)).then_some("create.train.relocate.abort")
        };
        if let Some(key) = given_up {
            PICKS.with(|p| p.remove(player.uuid()));
            say(lv.host, player, key, Vec::new(), Some("red"));
            continue;
        }
        if !in_reach(host, player, &pick) {
            // Back in reach, what they look at is told and said anew.
            if SENT.with(|s| s.remove(player.uuid())).is_some() {
                crate::glue::net::send_to_player(lv.host, player, CHANNEL, &[]);
            }
            say_while_picked(lv, player, Some(Line::TooFar), &name);
            continue;
        }
        let aimed = HOVERS.with(|h| h.get(player)).and_then(|block| {
            let eye = entity.eye_position(host)?;
            // The way `track_clicked` takes: from the eye to the block, flat.
            let way = [
                f64::from(block[0]) + 0.5 - eye[0],
                f64::from(block[2]) + 0.5 - eye[2],
            ];
            Some((block, way))
        });
        let key = aimed.map(|(b, w)| (b, w.map(|v| v.signum() as i32)));
        if !SENT.with(|s| s.tell(player, &key)) {
            say_while_picked(lv, player, None, &name);
            continue;
        }
        let dim = lv.dim;
        railway_ready();
        let shown = aimed.and_then(|(block, way)| {
            with_world(|w| {
                w.railway
                    .relocation(pick.train, Place { dim, pos: block }, [way[0], 0.0, way[1]])
            })
            .flatten()
        });
        let line = match (&aimed, &shown) {
            (None, _) => Line::Picked,
            (_, Some((_, true))) => Line::Valid,
            _ => Line::Invalid,
        };
        say_while_picked(lv, player, Some(line), &name);
        let mut m = Vec::new();
        if let Some((points, ok)) = shown {
            m.push(u8::from(ok));
            for p in points {
                for v in p {
                    m.extend(v.to_le_bytes());
                }
            }
        }
        crate::glue::net::send_to_player(lv.host, player, CHANNEL, &m);
    }
}

/// Whether train `train` moves, and its name; none when it is gone. A derailed one stands where
/// it is, whatever speed its crash left it.
fn standing(train: u32) -> Option<(bool, String)> {
    with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == train)?;
        Some((t.train.running_speed() != 0.0, t.name.clone()))
    })
    .flatten()
}

fn holds_wrench(host: &dyn ServerHost, player: PlayerRef) -> bool {
    crate::glue::items::held(host, player, crate::platform::Hand::Main)
        .is_some_and(|s| crate::glue::items::is_wrench_stack(host, Some(&s)))
}

/// `canInteractWithBlock(relocatingOrigin, 24)`.
fn in_reach(host: &dyn ServerHost, player: PlayerRef, pick: &Pick) -> bool {
    let origin = pick.origin.map(|v| v.floor() as i32);
    crate::glue::net::reaches(host, player, origin, 24.0).is_some()
}

/// Says `line`, or the one said last, when it is another or about to fade.
fn say_while_picked(lv: &mut ServerLevel<'_>, player: PlayerRef, line: Option<Line>, name: &str) {
    let said = SAID.with(|s| s.get(player));
    let Some(line) = line.or(said.map(|(line, _)| line)) else {
        return;
    };
    if let Some((before, left @ 1..)) = said
        && before == line
    {
        SAID.with(|s| s.set(player, (line, left - 1)));
        return;
    }
    SAID.with(|s| s.set(player, (line, SAID_EVERY)));
    let (key, args, colour) = match line {
        Line::Picked => {
            let name = super::status::train_name(name);
            ("create.train.relocate", vec![name], None)
        }
        Line::Valid => ("create.train.relocate.valid", Vec::new(), Some("green")),
        Line::Invalid => ("create.train.relocate.invalid", Vec::new(), Some("red")),
        Line::TooFar => ("create.train.relocate.too_far", Vec::new(), Some("red")),
    };
    say(lv.host, player, key, args, colour);
}

/// The server's preview, for the client.
pub fn server_message(data: &[u8]) {
    let Some((&ok, rest)) = data.split_first() else {
        PREVIEW.with_borrow_mut(|p| *p = None);
        return;
    };
    let points: Vec<[f64; 3]> = rest
        .as_chunks::<24>()
        .0
        .iter()
        .map(|c| {
            let v = |i: usize| {
                crate::glue::finite_f64(f64::from_le_bytes(
                    c[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]),
                ))
            };
            [v(0), v(1), v(2)]
        })
        .collect();
    PREVIEW.with_borrow_mut(|p| *p = Some((points, ok != 0)));
}

/// `relocateClient`'s lines (`Outliner.showLine`): boxes between each wheel's place and the
/// next, 0.925 below them, a quarter block thick for a bogey's own pair and a sixth across the
/// gap to the next, green (`0x95CD41`), the last red (`0xEA5C2B`) where the train won't fit. Each
/// is drawn as its box's top face and its centre line.
pub fn prepare_render_buffers(event: &mut crate::platform::PrepareRenderBuffersEvent<'_>) {
    let (quads, lines) = PREVIEW.with_borrow(|p| {
        let mut quads = Vec::new();
        let mut lines = Vec::new();
        let Some((points, ok)) = p else {
            return (quads, lines);
        };
        let n = points.len();
        for i in 0..n.saturating_sub(1) {
            let down = |v: [f64; 3]| [v[0], v[1] - f64::from(0.925f32), v[2]];
            let (a, b) = (down(points[i]), down(points[i + 1]));
            let colour = if *ok || i != n - 2 {
                0xFF95_CD41
            } else {
                0xFFEA_5C2B
            };
            let w = if i % 2 == 1 { 1.0 / 6.0 } else { 1.0 / 4.0 };
            let d = [b[0] - a[0], b[2] - a[2]];
            let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
            if l > 1e-6 {
                let side = [-d[1] / l * w / 2.0, d[0] / l * w / 2.0];
                let top = w / 2.0;
                let c = |p: [f64; 3], s: f64| [p[0] + side[0] * s, p[1] + top, p[2] + side[1] * s];
                // Both windings: seen from above and below.
                for corners in [
                    [c(a, -1.0), c(a, 1.0), c(b, 1.0), c(b, -1.0)],
                    [c(b, -1.0), c(b, 1.0), c(a, 1.0), c(a, -1.0)],
                ] {
                    quads.push(crate::platform::WorldQuad::new(
                        corners,
                        colour,
                        crate::platform::WorldDepth::Tested,
                    ));
                }
            }
            lines.push(crate::platform::WorldLine::new(
                a,
                b,
                colour,
                2.0,
                crate::platform::WorldDepth::Tested,
            ));
        }
        (quads, lines)
    });
    subsystem::prepare_quads(event, &quads);
    subsystem::prepare_lines(event, &lines);
}

fn say(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    key: &str,
    args: Vec<Text>,
    colour: Option<&str>,
) {
    let mut text = Text::translate(key, args);
    if let Some(c) = colour {
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some(c.to_owned());
        text = text.with_style(style);
    }
    super::action_bar(host, player, text);
}

/// `carriageWrenched`: the wrench's click on train `train` at `origin`. A moving train can't be
/// picked (`train.cannot_relocate_moving`).
pub fn wrenched(host: &mut dyn ServerHost, player: PlayerRef, train: u32, origin: [f64; 3]) {
    let Some((moving, name)) = standing(train) else {
        return;
    };
    if moving {
        say(
            host,
            player,
            "create.train.cannot_relocate_moving",
            Vec::new(),
            Some("red"),
        );
        return;
    }
    PICKS.with(|p| p.set(player, Pick { train, origin }));
    SAID.with(|s| s.set(player, (Line::Picked, SAID_EVERY)));
    let name = super::status::train_name(&name);
    say(host, player, "create.train.relocate", vec![name], None);
}

/// Whether `player` has a train picked.
pub fn picking(player: PlayerRef) -> bool {
    PICKS.with(|p| p.get(player)).is_some()
}

/// The wrench's click on track `pos` with a train picked (`onClicked`, `TrainRelocationPacket`):
/// sneaking or too far from the pick gives up; else the train goes there if it fits.
/// True when the click was the relocator's.
pub fn track_clicked(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    let Some(pick) = PICKS.with(|p| p.get(player)) else {
        return false;
    };
    let host = &mut *lv.host;
    if crate::glue::items::sneaking(&*host, player)
        || !holds_wrench(&*host, player)
        || !in_reach(&*host, player, &pick)
    {
        PICKS.with(|p| p.remove(player.uuid()));
        say(
            host,
            player,
            "create.train.relocate.abort",
            Vec::new(),
            Some("red"),
        );
        return true;
    }
    // The way the player looks at the clicked track (`lookAngle`): from their eye to it.
    let look = player
        .entity()
        .position(&*host)
        .map_or([0.0, 0.0, 1.0], |p| {
            [
                f64::from(pos[0]) + 0.5 - p[0],
                0.0,
                f64::from(pos[2]) + 0.5 - p[2],
            ]
        });
    let dim = lv.dim;
    railway_ready();
    let moved = with_world(|w| {
        let r = &mut w.railway;
        r.trains
            .iter()
            .any(|t| t.id == pick.train)
            .then(|| r.relocate(pick.train, Place { dim, pos }, look))
    })
    .flatten();
    match moved {
        Some(true) => {
            PICKS.with(|p| p.remove(player.uuid()));
            super::actors::relocated(pick.train);
            super::railway_data::mark_unsaved();
            say(
                lv.host,
                player,
                "create.train.relocate.success",
                Vec::new(),
                Some("green"),
            );
            send_trains(lv, &[pick.train], true);
        }
        Some(false) => {
            say(
                lv.host,
                player,
                "create.train.relocate.invalid",
                Vec::new(),
                Some("red"),
            );
        }
        None => {
            PICKS.with(|p| p.remove(player.uuid()));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::test_server::TestServer;
    use super::*;
    use crate::platform::prelude::*;

    #[test]
    fn a_client_that_started_over_looks_at_no_track_yet() {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        s.join(1);
        crate::joined(&mut s, 1);
        let player = s.player(1).unwrap();
        let message: Vec<u8> = std::iter::once(b'H')
            .chain([1i32, 2, 3].into_iter().flat_map(i32::to_le_bytes))
            .collect();
        client_message(player, &message);
        assert_eq!(HOVERS.with(|h| h.get(player)), Some([1, 2, 3]));
        crate::joined(&mut s, 1);
        assert_eq!(HOVERS.with(|h| h.get(player)), None);
    }

    /// `TrainRelocator.clientTick`: the action bar says it as long as the train is picked, and the
    /// pick goes with the wrench, with the way the train drives off, and not with the distance.
    #[test]
    fn a_picked_train_is_told_of_until_the_wrench_is_put_away_or_it_drives_off() {
        use crate::glue::deployer_clicks::{PLAYER, run};
        run(
            "glue::trains::relocate::tests::a_picked_train_is_told_of_until_the_wrench_is_put_away_or_it_drives_off",
            &[],
            &["create:wrench"],
            |s| {
                let id = with_world(crate::glue::trains::riding::tests::one_car_train).unwrap();
                let wrench = s.stack("create:wrench", 1);
                s.act(PLAYER, Some(&wrench));
                s.online = vec![PLAYER];
                let player = s.player(PLAYER).unwrap();
                let said = |s: &mut TestServer, ticks: usize| {
                    s.action_bars.clear();
                    for _ in 0..ticks {
                        preview(&mut s.level());
                    }
                    let said = s.action_bars.iter().map(|(_, t)| format!("{t:?}"));
                    said.collect::<Vec<_>>()
                };
                let near = [0.0; 3];
                wrenched(s, player, id, near);
                let previews = |s: &TestServer| s.sent.iter().filter(|m| m.1 == CHANNEL).count();
                said(s, 2);
                assert_eq!(previews(s), 1, "told once");
                crate::joined(s, PLAYER);
                assert!(!picking(player));
                wrenched(s, player, id, near);
                said(s, 2);
                assert_eq!(previews(s), 2, "a client that started over is told again");

                wrenched(s, player, id, near);
                let lines = said(s, 60);
                assert!((2..=3).contains(&lines.len()), "{lines:?}");
                assert!(lines.iter().all(|t| t.contains("create.train.relocate\"")));

                wrenched(s, player, id, [40.0, 0.0, 0.0]);
                let lines = said(s, 1);
                assert!(lines[0].contains("relocate.too_far"), "{lines:?}");
                assert!(picking(player));

                wrenched(s, player, id, near);
                said(s, 2);
                let move_pick = |origin| {
                    let pick = PICKS.with(|p| p.get(player)).unwrap();
                    PICKS.with(|p| p.set(player, Pick { origin, ..pick }));
                };
                move_pick([40.0, 0.0, 0.0]);
                let lines = said(s, 1);
                assert!(lines[0].contains("relocate.too_far"), "{lines:?}");
                move_pick(near);
                let lines = said(s, 1);
                assert!(lines[0].contains("create.train.relocate\""), "{lines:?}");

                wrenched(s, player, id, near);
                s.act(PLAYER, None);
                let lines = said(s, 2);
                assert_eq!(lines.len(), 1, "{lines:?}");
                assert!(lines[0].contains("relocate.abort"), "{lines:?}");
                assert!(!picking(player));

                s.act(PLAYER, Some(&wrench));
                wrenched(s, player, id, near);
                with_world(|w| w.railway.trains[0].train.speed = 0.5);
                let lines = said(s, 2);
                assert_eq!(lines.len(), 1, "{lines:?}");
                assert!(lines[0].contains("cannot_relocate_moving"), "{lines:?}");
                assert!(!picking(player));
            },
        );
    }
}
