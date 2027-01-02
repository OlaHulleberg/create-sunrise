//! Moving a train with the wrench (`TrainRelocator`): a wrench's click on a standing carriage
//! picks its train, the next click on a track or a curve within 24 blocks of where it was picked
//! puts the train there, facing the way the player looks; a click while sneaking or from too far,
//! also in the air, or letting go of the wrench gives up. Create picks and previews on the client;
//! here the server keeps the pick, the action bar says what a click does, and while a picking
//! player looks at track the server sends them where the wheels would go (`preview`,
//! `TrainRelocator.relocateClient(.., simulate)`), which their client draws as Create's green line,
//! its last piece red where the train won't fit.
//!
//! The client says what its crosshair is on (`H`) and, with a train picked, what a use click met
//! (`U`). Both sides leave bytes they don't know of at a message's end, and kinds they don't know,
//! aside, so that one may say more without the other.

use super::super::server::ServerLevel;
use super::super::subsystem;
use super::super::world::with_world;
use super::railway::{railway_ready, send_trains};
use crate::glue::clients::PerClient;
use crate::platform::wire::{Reader, Writer};
use crate::platform::{PlayerRef, ServerHost, Text};
use create_engine::network::{Bezier, Location, Target};
use std::cell::{Cell, RefCell};

/// A player's pick: the train, where the carriage was clicked, and where the train stood then.
#[derive(Clone, Copy)]
struct Pick {
    train: u32,
    origin: [f64; 3],
    stood: [f64; 3],
}

/// What a player looks at: no track, track no train can start on, or where one would.
type Looked = Option<Option<Location>>;

thread_local! {
    static PICKS: PerClient<Pick> = PerClient::default();
    /// What each picking player was last sent the preview of; none while too far.
    static SENT: PerClient<Option<Looked>> = PerClient::default();
    /// The track each player's crosshair is on, as their client says (`H`).
    static HOVERS: PerClient<Target> = PerClient::default();
    /// What each picking player's action bar last said, and the ticks until it is said again.
    static SAID: PerClient<(Line, u8)> = PerClient::default();
    /// The client's: the track it last told of.
    static TOLD: Cell<Option<Target>> = const { Cell::new(None) };
    /// The client's: whether its player has a train picked.
    static PICKED: Cell<bool> = const { Cell::new(false) };
    /// The client's preview: the wheels' places, the rear one first, and whether the train fits.
    static PREVIEW: RefCell<Option<(Vec<[f64; 3]>, bool)>> = const { RefCell::new(None) };
}

/// The channel both ways. The preview, server to client: nothing (no train picked), [`NOWHERE`], or
/// whether the train fits (1 or 0) and the points.
pub const CHANNEL: &str = "create:train_relocation";

/// A train is picked and nothing is to be drawn.
const NOWHERE: u8 = 2;

pub fn client_reset() {
    PREVIEW.set(None);
    TOLD.set(None);
    PICKED.set(false);
}

/// A track as the client says it: its block, and for a curve the other end, the segment and
/// whether the look runs against it.
fn put_track(w: &mut Writer, t: &Target) {
    w.put(&t.track);
    if let Some(b) = t.bezier {
        w.put(&b.key);
        w.put(&b.segment);
        w.put(&t.front);
    }
}

fn take_track(r: &mut Reader<'_>) -> Option<Target> {
    let track = r.take().ok()?;
    let mut target = Target {
        track,
        front: false,
        bezier: None,
    };
    if !r.rest().is_empty() {
        target.bezier = Some(Bezier {
            key: r.take().ok()?,
            segment: r.take().ok()?,
        });
        target.front = r.take().ok()?;
    }
    Some(target)
}

/// A client tick: with a wrench in hand, the track under the crosshair, a curve's before a block,
/// is told to the server when it changes (`relocateClient` reads `TrackBlockOutline.result` and
/// `mc.hitResult`; the server keeps the pick).
pub fn client_tick(host: &mut dyn crate::platform::ClientHost) {
    let wrench = host
        .local_player()
        .and_then(|p| crate::glue::items::held(&*host, p, crate::platform::Hand::Main))
        .is_some_and(|s| crate::glue::items::is_wrench_stack(&*host, Some(&s)));
    let track = wrench
        .then(|| super::curve_pick::curve_looked_at(&*host).or_else(|| block_looked_at(&*host)))
        .flatten();
    if TOLD.get() == track {
        return;
    }
    TOLD.set(track);
    let mut w = Writer::new();
    w.put(&b'H');
    if let Some(t) = track {
        put_track(&mut w, &t);
    }
    crate::glue::net::send_to_server(host, CHANNEL, &w.into_bytes());
}

fn block_looked_at(host: &dyn crate::platform::ClientHost) -> Option<Target> {
    let Some(crate::platform::CrosshairTarget::Block { pos, state, .. }) = host.crosshair_target()
    else {
        return None;
    };
    let (block, _) = super::super::client_state(host, state)?;
    (block == create_engine::Block::Track).then_some(Target {
        track: [pos.x, pos.y, pos.z],
        front: false,
        bezier: None,
    })
}

/// `TrainRelocator.onClicked`: with a train picked, each use click is told to the server, and the
/// curve it met. Whether it is the relocator's: on a curve, and not one that gives up.
pub(super) fn use_click(
    host: &mut dyn crate::platform::ClientHost,
    sneaking: bool,
    curve: Option<Target>,
) -> bool {
    if !PICKED.get() {
        return false;
    }
    let mut w = Writer::new();
    w.put(&b'U');
    w.put(&sneaking);
    if let Some(t) = curve {
        put_track(&mut w, &t);
    }
    crate::glue::net::send_to_server(host, CHANNEL, &w.into_bytes());
    curve.is_some() && !sneaking
}

/// A client's word: the track its crosshair is on (`H`), or none; a use click (`U`).
pub fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let mut r = Reader::new(data);
    match r.take::<u8>() {
        Ok(b'H') => HOVERS.with(|h| match take_track(&mut r) {
            Some(t) => h.set(player, t),
            None => drop(h.remove(player.uuid())),
        }),
        Ok(b'U') => {
            if let Ok(sneaking) = r.take() {
                used(host, player, sneaking, take_track(&mut r));
            }
        }
        _ => {}
    }
}

/// A use click anywhere, with a train picked: sneaking or too far from the pick it gives up, on a
/// curve (`on`) the train goes there. One on a track block is the block's ([`track_clicked`]).
fn used(host: &mut dyn ServerHost, player: PlayerRef, sneaking: bool, on: Option<Target>) {
    let Some(pick) = PICKS.with(|p| p.get(player)) else {
        return;
    };
    if player.is_spectator(&*host) != Some(false) {
        return;
    }
    if sneaking || !in_reach(&*host, player, &pick) {
        give_up(host, player);
        return;
    }
    let Some(target) = on.filter(|t| t.bezier.is_some()) else {
        return;
    };
    // `TrainRelocationPacket.handle`: twice the longest track, from the track's block.
    let reach = f64::from(crate::glue::config::rules().max_track_placement_length * 2);
    let Some(dimension) = crate::glue::net::reaches(&*host, player, target.track, reach) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    if put_down(&mut lv, player, &pick, target)
        && let Some(living) = lv.host.living(player.entity())
    {
        let _ = living.swing(&mut *lv.host, crate::platform::Hand::Main, false);
    }
}

fn give_up(host: &mut dyn ServerHost, player: PlayerRef) {
    PICKS.with(|p| p.remove(player.uuid()));
    say(
        host,
        player,
        "create.train.relocate.abort",
        Vec::new(),
        Some("red"),
    );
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
/// gone, moves or was put elsewhere, or the wrench left the hand; else the track they look at (as
/// their client says) and where the picked train's wheels would go on it, sent when where it would
/// start changes, and the action bar says whether it fits. A pick given up stops the preview.
pub fn preview(lv: &mut ServerLevel<'_>) {
    for player in lv.players() {
        let Some(pick) = PICKS.with(|p| p.get(player)) else {
            if SENT.with(|s| s.remove(player.uuid())).is_some() {
                crate::glue::net::send_to_player(lv.host, player, CHANNEL, &[]);
            }
            continue;
        };
        let host = &*lv.host;
        if player.entity().is_passenger(host) == Some(true) {
            continue;
        }
        let Some(now) = standing(pick.train) else {
            PICKS.with(|p| p.remove(player.uuid()));
            continue;
        };
        // `ce.getPosition(0).subtract(ce.getPosition(1)).lengthSqr() > 1 / 1024d`.
        let gone: f64 = (0..3).map(|i| (now.at[i] - pick.stood[i]).powi(2)).sum();
        if now.moving || gone > 1.0 / 1024.0 {
            PICKS.with(|p| p.remove(player.uuid()));
            say(
                lv.host,
                player,
                "create.train.cannot_relocate_moving",
                Vec::new(),
                Some("red"),
            );
            continue;
        }
        if !holds_wrench(host, player) {
            give_up(lv.host, player);
            continue;
        }
        if !in_reach(host, player, &pick) {
            // Back in reach, what they look at is told and said anew.
            if SENT.with(|s| s.tell(player, &None)) {
                crate::glue::net::send_to_player(lv.host, player, CHANNEL, &[NOWHERE]);
            }
            say_while_picked(lv, player, Some(Line::TooFar), &now.name);
            continue;
        }
        let looked: Looked = HOVERS
            .with(|h| h.get(player))
            .map(|target| start(lv, player, &target));
        if !SENT.with(|s| s.tell(player, &Some(looked))) {
            say_while_picked(lv, player, None, &now.name);
            continue;
        }
        let shown = looked
            .flatten()
            .and_then(|at| with_world(|w| w.railway.relocation(pick.train, at)).flatten());
        let line = match (&looked, &shown) {
            (None, _) => Line::Picked,
            (_, Some((_, true))) => Line::Valid,
            _ => Line::Invalid,
        };
        say_while_picked(lv, player, Some(line), &now.name);
        let mut w = Writer::new();
        match shown {
            Some((points, ok)) => {
                w.put(&u8::from(ok));
                for p in points {
                    w.put(&p);
                }
            }
            None => w.put(&NOWHERE),
        }
        crate::glue::net::send_to_player(lv.host, player, CHANNEL, &w.into_bytes());
    }
}

/// Where a train put on `target` by `player` starts.
fn start(lv: &ServerLevel<'_>, player: PlayerRef, target: &Target) -> Option<Location> {
    let look = player.entity().view_vector(&*lv.host)?;
    railway_ready();
    let dim = lv.dim;
    with_world(|w| {
        let r = &w.railway;
        r.net.relocation_start(&r.tracks, dim, target, look)
    })
    .flatten()
}

/// A train as it stands.
struct Standing {
    /// A derailed one stands where it is, whatever speed its crash left it.
    moving: bool,
    at: [f64; 3],
    name: String,
}

/// Train `train` as it stands; none when it is gone.
fn standing(train: u32) -> Option<Standing> {
    with_world(|w| {
        let r = &w.railway;
        let t = r.trains.iter().find(|t| t.id == train)?;
        Some(Standing {
            moving: t.train.running_speed() != 0.0,
            at: t.train.points.first()?.at(&r.net.graph),
            name: t.name.clone(),
        })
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
    PICKED.set(!data.is_empty());
    let Some((&ok @ (0 | 1), rest)) = data.split_first() else {
        PREVIEW.set(None);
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
    PREVIEW.set(Some((points, ok != 0)));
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
    let Some(now) = standing(train) else {
        return;
    };
    if now.moving {
        say(
            host,
            player,
            "create.train.cannot_relocate_moving",
            Vec::new(),
            Some("red"),
        );
        return;
    }
    let stood = now.at;
    PICKS.with(|p| {
        p.set(
            player,
            Pick {
                train,
                origin,
                stood,
            },
        );
    });
    SAID.with(|s| s.set(player, (Line::Picked, SAID_EVERY)));
    let name = super::status::train_name(&now.name);
    say(host, player, "create.train.relocate", vec![name], None);
}

/// Whether `player` has a train picked.
pub fn picking(player: PlayerRef) -> bool {
    PICKS.with(|p| p.get(player)).is_some()
}

/// The wrench's click on the track block `pos` with a train picked (`onClicked`,
/// `TrainRelocationPacket`): sneaking or too far from the pick gives up; else the train goes there
/// if it fits. True when the click was the relocator's.
pub fn track_clicked(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    let Some(pick) = PICKS.with(|p| p.get(player)) else {
        return false;
    };
    let host = &mut *lv.host;
    if crate::glue::items::sneaking(&*host, player)
        || !holds_wrench(&*host, player)
        || !in_reach(&*host, player, &pick)
    {
        give_up(host, player);
        return true;
    }
    let target = Target {
        track: pos,
        front: false,
        bezier: None,
    };
    put_down(lv, player, &pick, target)
}

/// `TrainRelocator.relocate` of a player's pick onto `target`. False for a passenger, who can't.
fn put_down(lv: &mut ServerLevel<'_>, player: PlayerRef, pick: &Pick, target: Target) -> bool {
    if player.entity().is_passenger(&*lv.host) == Some(true) || !holds_wrench(&*lv.host, player) {
        return false;
    }
    let start = start(lv, player, &target);
    let moved = with_world(|w| {
        let r = &mut w.railway;
        r.trains
            .iter()
            .any(|t| t.id == pick.train)
            .then(|| start.is_some_and(|at| r.relocate(pick.train, at)))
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

    fn block(track: [i32; 3]) -> Target {
        Target {
            track,
            front: false,
            bezier: None,
        }
    }

    /// [`one_car_train`]'s track from x = 0 to 4, a quarter turn from its end to the south and ten
    /// blocks more; the turn's segment `segment`.
    ///
    /// [`one_car_train`]: crate::glue::trains::riding::tests::one_car_train
    fn with_a_curve(w: &mut create_engine::world::CreateWorld) {
        use create_engine::network::Place;
        use create_engine::track::{STOCK_MATERIAL, TrackShape};
        for z in 8..18 {
            let pos = [12, 64, z];
            w.railway.set_track(Place { dim: 0, pos }, TrackShape::Zo);
        }
        w.dims[0]
            .track_curves
            .add(create_engine::track_curves::Saved {
                from: [4, 64, 0],
                to: [12, 64, 8],
                starts: [[5.0, 64.0, 0.5], [12.5, 64.0, 8.0]],
                axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
                normals: [[0.0, 1.0, 0.0]; 2],
                girder: false,
                material: STOCK_MATERIAL.to_owned(),
            });
        w.ensure_railway();
    }

    fn on_curve(segment: i32) -> Target {
        Target {
            bezier: Some(Bezier {
                key: [12, 64, 8],
                segment,
            }),
            ..block([4, 64, 0])
        }
    }

    fn message(kind: &[u8], on: Option<Target>) -> Vec<u8> {
        let mut w = Writer::new();
        w.put_bytes(kind);
        if let Some(t) = on {
            put_track(&mut w, &t);
        }
        w.into_bytes()
    }

    /// What one side doesn't know yet at a message's end, or as its kind, is left aside.
    #[test]
    fn a_track_is_read_with_or_without_a_curve_and_whatever_follows() {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        s.join(1);
        crate::joined(&mut s, 1);
        let player = s.player(1).unwrap();
        let mut hears = |data: &[u8]| {
            client_message(&mut s, player, data);
            HOVERS.with(|h| h.get(player))
        };
        let curve = Target {
            front: true,
            ..on_curve(7)
        };
        let mut told = message(b"H", Some(curve));
        assert_eq!(hears(&told), Some(curve));
        told.extend([9; 5]);
        assert_eq!(hears(&told), Some(curve));
        assert_eq!(hears(&[b'?', 1, 2]), Some(curve));
        assert_eq!(hears(&told[..20]), None);
        assert_eq!(
            hears(&message(b"H", Some(block([1, 2, 3])))),
            Some(block([1, 2, 3]))
        );
        assert_eq!(hears(b"H"), None);

        server_message(&[NOWHERE]);
        assert!(PICKED.get() && PREVIEW.with_borrow(Option::is_none));
        server_message(&message(&[1], None));
        assert!(PICKED.get() && PREVIEW.with_borrow(Option::is_some));
        server_message(&[]);
        assert!(!PICKED.get() && PREVIEW.with_borrow(Option::is_none));
    }

    /// `TrainRelocator.onClicked`, with a curve under the crosshair or nothing at all, and
    /// `TrainRelocationPacket.handle`'s checks.
    #[test]
    fn a_picked_train_goes_onto_a_curve_and_a_sneaking_click_in_the_air_gives_it_up() {
        use crate::glue::deployer_clicks::{PLAYER, run};
        run(
            "glue::trains::relocate::tests::a_picked_train_goes_onto_a_curve_and_a_sneaking_click_in_the_air_gives_it_up",
            &[],
            &["create:wrench"],
            |s| {
                let id = with_world(crate::glue::trains::riding::tests::one_car_train).unwrap();
                with_world(with_a_curve);
                let wrench = s.stack("create:wrench", 1);
                s.act(PLAYER, Some(&wrench));
                s.online = vec![PLAYER];
                s.standing = vec![(PLAYER, [6.5, 65.0, 2.5])];
                let player = s.player(PLAYER).unwrap();
                let origin = [2.5, 65.5, 0.5];
                let front = || standing(id).unwrap().at;
                let before = front();
                let used = |s: &mut TestServer, sneaking: u8, on| {
                    s.action_bars.clear();
                    client_message(s, player, &message(&[b'U', sneaking], on));
                    format!("{:?}", s.action_bars)
                };
                let on = Some(on_curve(7));

                assert_eq!(used(s, 1, None), "[]", "nothing picked");
                wrenched(s, player, id, origin);
                assert_eq!(used(s, 0, None), "[]", "a click in the air");
                assert!(picking(player));
                assert!(used(s, 1, None).contains("relocate.abort"));
                assert!(!picking(player));
                assert_eq!(used(s, 0, on), "[]", "given up");
                assert_eq!(front(), before);

                wrenched(s, player, id, origin);
                client_message(s, player, &message(b"H", on));
                preview(&mut s.level());
                let (_, _, told) = s.sent.iter().rfind(|m| m.1 == CHANNEL).unwrap();
                assert_eq!((told[0], told.len()), (1, 1 + 2 * 24));
                let gone = |s: &mut TestServer, far: Target| {
                    used(s, 0, Some(far));
                    assert!(picking(player));
                    assert_eq!(front(), before);
                };
                // No such segment, no such curve, and one too far from the player.
                gone(s, on_curve(900));
                gone(s, on_curve(-9));
                gone(
                    s,
                    Target {
                        track: [12, 64, 8],
                        ..on_curve(7)
                    },
                );
                let away = [100.0, 65.0, 0.5];
                s.standing = vec![(PLAYER, away)];
                wrenched(s, player, id, away);
                gone(s, on_curve(7));
                s.standing = vec![(PLAYER, [6.5, 65.0, 2.5])];
                wrenched(s, player, id, origin);
                s.spectators = vec![player.entity()];
                gone(s, on_curve(7));
                s.spectators.clear();
                s.act(PLAYER, None);
                gone(s, on_curve(7));
                s.act(PLAYER, Some(&wrench));
                assert!(used(s, 0, on).contains("relocate.success"));
                assert!(!picking(player));
                let now = front();
                assert!(now[0] > 7.0 && now[2] > 1.0, "{now:?}");

                // Away from the pick, a click anywhere gives it up.
                wrenched(s, player, id, [60.0, 65.0, 0.0]);
                assert!(used(s, 0, on).contains("relocate.abort"));
                assert!(!picking(player));
            },
        );
    }

    /// The train another player put elsewhere has moved (`getPosition(0)` and `(1)` apart).
    #[test]
    fn a_pick_goes_when_another_player_puts_the_train_elsewhere() {
        use crate::glue::deployer_clicks::{PLAYER, run};
        run(
            "glue::trains::relocate::tests::a_pick_goes_when_another_player_puts_the_train_elsewhere",
            &[],
            &["create:wrench"],
            |s| {
                let id = with_world(crate::glue::trains::riding::tests::one_car_train).unwrap();
                with_world(with_a_curve);
                let wrench = s.stack("create:wrench", 1);
                const OTHER: u128 = 0xB0B;
                s.join(OTHER);
                let [one, other] = [PLAYER, OTHER].map(|p| {
                    s.standing.push((p, [6.5, 65.0, 2.5]));
                    s.act(p, Some(&wrench));
                    s.player(p).unwrap()
                });
                s.online = vec![PLAYER, OTHER];
                let origin = [2.5, 65.5, 0.5];
                wrenched(s, one, id, origin);
                wrenched(s, other, id, origin);
                preview(&mut s.level());
                assert!(picking(one) && picking(other));
                client_message(s, one, &message(&[b'U', 0], Some(on_curve(7))));
                s.action_bars.clear();
                preview(&mut s.level());
                assert!(!picking(one) && !picking(other));
                let said = format!("{:?}", s.action_bars);
                assert!(said.contains("cannot_relocate_moving"), "{said}");
                assert_eq!(s.action_bars.len(), 1);
                assert_eq!(s.action_bars[0].0, OTHER);
            },
        );
    }

    #[test]
    fn a_client_that_started_over_looks_at_no_track_yet() {
        let mut s = TestServer::with_states(&[("minecraft:air", 0)]);
        s.join(1);
        crate::joined(&mut s, 1);
        let player = s.player(1).unwrap();
        let message: Vec<u8> = std::iter::once(b'H')
            .chain([1i32, 2, 3].into_iter().flat_map(i32::to_le_bytes))
            .collect();
        client_message(&mut s, player, &message);
        assert_eq!(HOVERS.with(|h| h.get(player)), Some(block([1, 2, 3])));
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
