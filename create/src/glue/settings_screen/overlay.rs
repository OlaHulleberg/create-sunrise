//! `/create overlay` and its screen (`GoggleConfigScreen`), which moves the goggles' overlay. Create's command calls the
//! client's code where it runs, on a server, so there it works in single player only; here the server tells the client.

use super::{MOD, Shown, config, with};
use crate::glue::interaction::overlay_box;
use crate::glue::items::{self, Item};
use crate::glue::lang::translated;
use crate::platform::{ClientHost, DrawContext};
use create_engine::config::{Change, Client, toml::Datum};

/// Server to client: a player's command, an [`Order`].
pub(in crate::glue) const CHANNEL: &str = "create:overlay";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::glue) enum Order {
    Open = 0,
    Reset = 1,
}

/// The sample overlay and where it is, from the middle of the screen.
#[derive(Default)]
pub(super) struct Mover {
    at: [i32; 2],
    /// How wide the sample's text is, once it was drawn.
    width: f32,
    pub(super) held: bool,
}

const GRAY: u32 = 0xFFAA_AAAA;
const WHITE: u32 = 0xFFFF_FFFF;
/// `create.gui.config.overlay1` to `8` with the empty lines between them, by number; 0 is an empty one.
const LINES: [(u8, u32); 11] = [
    (1, WHITE),
    (2, GRAY),
    (0, WHITE),
    (3, WHITE),
    (4, WHITE),
    (0, WHITE),
    (5, GRAY),
    (6, GRAY),
    (0, WHITE),
    (7, WHITE),
    (8, WHITE),
];
const HEIGHT: f32 = 8.0 + 10.0 * (LINES.len() - 1) as f32 + 2.0;

pub(super) fn received(host: &mut dyn ClientHost, data: &[u8]) {
    match data {
        [0] => {
            let choices = config::client();
            with(|s| {
                s.close();
                s.mover = Mover {
                    at: [choices.overlay_offset_x, choices.overlay_offset_y],
                    ..Mover::default()
                };
            });
            // Another of the mod's own: it goes first, and what it showed with it.
            if host.mod_screen() == Some(MOD) {
                host.mod_screen_close(MOD);
                with(|s| s.overlay_in = 2);
            } else {
                open(host);
            }
        }
        [1] => {
            let of = Client::default();
            save([of.overlay_offset_x, of.overlay_offset_y]);
        }
        _ => {}
    }
}

fn open(host: &mut dyn ClientHost) {
    with(|s| s.shown = Some(Shown::Overlay));
    if !host.mod_screen_open(MOD) {
        with(|s| s.shown = None);
    }
}

/// A client tick: the overlay's screen opens once the one that was open is closed, and every part of the mod
/// has seen it so for a tick and let go of what it showed.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let now = with(|s| {
        let waits = s.overlay_in > 0;
        s.overlay_in = s.overlay_in.saturating_sub(1);
        waits && s.overlay_in == 0
    });
    if now {
        open(host);
    }
}

fn save(at: [i32; 2]) {
    let choices = config::client();
    if at == [choices.overlay_offset_x, choices.overlay_offset_y] {
        return;
    }
    let change = |name: &str, v: i32| Change {
        section: "client.goggleOverlay".into(),
        name: name.into(),
        value: Datum::Int(v.into()),
    };
    // What can't be saved is in the log.
    let _ = config::save_client(&[
        change("overlayOffsetX", at[0]),
        change("overlayOffsetY", at[1]),
    ]);
}

impl Mover {
    /// `GoggleConfigScreen.removed`.
    pub(super) fn save(&mut self) {
        self.held = false;
        save(self.at);
    }

    /// `updateOffset`.
    pub(super) fn follow(&mut self, [w, h]: [f32; 2], mouse: [f32; 2]) {
        let [x, y] = [(w / 2.0).floor(), (h / 2.0).floor()];
        let at = [mouse[0] - x, mouse[1] - y];
        let clamp = |v: f32, min: f32, max: f32| v.trunc().min(max).max(min) as i32;
        self.at = [
            clamp(at[0], -x - 5.0, x - self.width - 20.0),
            clamp(at[1], -y + 17.0, y - HEIGHT + 5.0),
        ];
    }
}

/// `renderWindow`, and a held button takes the sample along.
pub(super) fn draw(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    mover: &mut Mover,
    mouse: [f32; 2],
) {
    let lines = LINES.map(|(n, colour)| {
        let text = match n {
            0 => String::new(),
            n => {
                let key = format!("create.gui.config.overlay{n}");
                format!("    {}", translated(host, &key))
            }
        };
        (text, colour)
    });
    let width = lines.iter().map(|(t, _)| draw.text_width(t));
    mover.width = width.fold(0.0, f32::max).ceil();
    if mover.held {
        mover.follow(draw.size(), mouse);
    }
    let width = mover.width;
    let [x, y] = overlay_box(draw, mover.at.map(|v| v as f32), [width, HEIGHT], 1.0);
    for (i, (text, colour)) in lines.iter().enumerate() {
        let gap = if i > 0 { 2.0 } else { 0.0 };
        draw.text(text, [x, y + 10.0 * i as f32 + gap], *colour, true);
    }
    if let Some(goggles) = items::key(Item::Goggles) {
        draw.item(goggles, [x - 2.0, y - 4.0], 16.0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::SettingsScreen;
    use super::*;
    use crate::glue::sequencer;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    /// `ScreenOpener.open` closes the screen that is there, whichever of the two parts ticks first.
    #[test]
    fn a_gearshift_s_screen_goes_before_the_overlay_s_opens() {
        isolated_assembly(
            "glue::settings_screen::overlay::tests::a_gearshift_s_screen_goes_before_the_overlay_s_opens",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                let shown = |s: &TestServer| (sequencer::ours(s), with(|s| s.shown).is_some());
                for gearshift_first in [true, false] {
                    sequencer::server_message(&mut s, "create:sequencer", &[0; 16]);
                    assert_eq!(shown(&s), (true, false));
                    received(&mut s, &[Order::Open as u8]);
                    for _ in 0..2 {
                        if gearshift_first {
                            sequencer::client_tick(&mut s);
                        }
                        SettingsScreen.client_tick(&mut s);
                        sequencer::client_tick(&mut s);
                        assert_ne!(shown(&s), (true, true));
                    }
                    assert_eq!(shown(&s), (false, true));
                    // Over none of its own it opens at once.
                    s.own_screen = false;
                    SettingsScreen.client_tick(&mut s);
                    received(&mut s, &[Order::Open as u8]);
                    assert_eq!(shown(&s), (false, true));
                    s.own_screen = false;
                    SettingsScreen.client_tick(&mut s);
                }
            },
        );
    }

    #[test]
    fn the_sample_stays_on_the_screen() {
        let mut mover = Mover {
            width: 190.0,
            ..Mover::default()
        };
        let mut at = |mouse| {
            mover.follow([640.0, 360.0], mouse);
            mover.at
        };
        assert_eq!(at([340.4, 170.0]), [20, -10]);
        assert_eq!(at([0.0, 0.0]), [-320, -163]);
        assert_eq!(at([639.0, 359.0]), [110, 75]);
    }
}
