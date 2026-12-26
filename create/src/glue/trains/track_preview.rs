//! The join a picked track would make, shown while its player looks for the second end
//! (`TrackPlacement.clientTick`): lines along both straight runs and the curve, red until they can
//! be laid; why not, on the action bar; which ground around would do; what it costs outside
//! creative (`BlueprintOverlayRenderer.displayTrackRequirements`); and the tip that sprinting lays
//! a wider turn (`TrackPlacementOverlay`). It is worked out as the click is (`tracks::join`).

use super::curve_pick::look;
use super::tracks::{self, Join, Second};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::outline::{self, Shown, cluster_faces};
use crate::glue::pipelines::Textured;
use crate::glue::stock::shop;
use crate::glue::{items, keys, packages};
use crate::platform::{
    BlockState, ClientHost, CrosshairTarget, DrawContext, Hand, HostBlockStates as _, ItemKey,
    ItemStack, LevelRef, PlayerRef, SubmitCustomGeometryEvent, Tag, Text, text::TextStyle,
};
use create_engine::outline::cluster;
use create_engine::pos::{checked_add, checked_sub};
use create_engine::track::{End, Failure};
use create_engine::track_preview::{self as rules, Line};
use std::cell::RefCell;

/// `hintPos`, `hintAngle` and the pick the hints were worked out for, and the ground that would
/// do and that wouldn't.
struct Hints {
    key: ([i32; 3], i32, End),
    valid: Vec<[i32; 3]>,
    invalid: Vec<[i32; 3]>,
}

#[derive(Default)]
struct Preview {
    /// `animation`.
    animation: f32,
    /// The straight runs' lines and the curve's, and their colour.
    runs: Option<Shown<(Vec<Line>, u32)>>,
    curve: Option<Shown<(Vec<Line>, u32)>>,
    hints: Option<Shown<Hints>>,
    /// `BlueprintOverlayRenderer`'s ingredients: each stack and whether the player has it.
    cost: Vec<(ItemStack, bool)>,
    /// `extraTipWarmup`, and whether the last join was one to lay with a curve.
    warmup: u32,
    curved: bool,
    /// The held item and the ticks its name is still over the hotbar (`Gui.toolHighlightTimer`).
    held: Option<ItemKey>,
    highlight: u32,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::new(Preview::default());
}

/// The world closed.
pub fn reset() {
    PREVIEW.take();
}

/// What the player points a picked track at.
struct Aim {
    player: PlayerRef,
    level: LevelRef,
    stack: ItemStack,
    material: String,
    from: End,
    look: [f64; 3],
    pos: [i32; 3],
    state: BlockState,
    face: [i32; 3],
}

/// `clientTick` up to its `tryConnect`; none when there is nothing to show.
fn aim(host: &dyn ClientHost) -> Option<Aim> {
    let player = host.local_player()?;
    let stack = [Hand::Main, Hand::Off]
        .into_iter()
        .filter_map(|hand| items::held(host, player, hand))
        .find(|s| tracks::is_track_item(host, s))?;
    let from = tracks::selection(&stack)?;
    let material = tracks::material_of_stack(host, &stack);
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    let level = host.level(host.dimension())?;
    let look = look(host, player.entity())?;
    let pos = [pos.x, pos.y, pos.z];
    let here = level.block_state(host, pos)?;
    let (pos, state) = if tracks::is_track_state(host, here) {
        (pos, here)
    } else if host.block_states().replaceable(here) == Some(true) {
        // `clientTick` asks for a track's state only beside a block that can't be replaced.
        return None;
    } else {
        let pos = checked_add(pos, hit.face)?;
        (
            pos,
            tracks::placed_at(host, level, player, look, pos, &material)?,
        )
    };
    Some(Aim {
        player,
        level,
        stack,
        material,
        from,
        look,
        pos,
        state,
        face: hit.face,
    })
}

/// `tryConnect` with its second end at `pos`, as the click there would work it out.
fn join(host: &dyn ClientHost, aim: &Aim, pos: [i32; 3], extended: bool) -> Option<Join> {
    tracks::join(
        host,
        aim.level,
        aim.from,
        &Second {
            pos,
            state: aim.state,
            look: aim.look,
            player: aim.player,
            tilted: host
                .block_entity(aim.level, pos)
                .and_then(|e| e.data(host))
                .is_some_and(|d| {
                    crate::glue::kinetics::synced(&d, tracks::TILTED) == Some(&Tag::Byte(1))
                }),
            item: aim.stack.item(),
            material: aim.material.clone(),
            extended,
            preview: true,
            joined: &|a, b| {
                host.block_entity(aim.level, a)
                    .and_then(|e| e.data(host))
                    .is_some_and(|d| tracks::connected_of(&d).contains(&b))
            },
        },
        config::told().max_track_placement_length,
    )
}

/// `TrackPlacement.clientTick`.
pub fn tick(host: &mut dyn ClientHost) {
    PREVIEW.with_borrow_mut(|p| {
        Shown::tick(&mut p.runs);
        Shown::tick(&mut p.curve);
        Shown::tick(&mut p.hints);
        p.cost.clear();
        highlight(&*host, p);
    });
    let extended = keys::down(&*host, "key.sprint");
    let shown = aim(&*host).and_then(|aim| {
        let join = join(&*host, &aim, aim.pos, extended)?;
        Some((aim, join))
    });
    let Some((aim, join)) = shown else {
        PREVIEW.with_borrow_mut(|p| p.warmup = 0);
        return;
    };
    let creative = aim.player.is_creative(&*host) == Some(true);
    let cost = if creative {
        Vec::new()
    } else {
        cost(&*host, &aim, &join)
    };
    let hints = (aim.face == [0, 1, 0])
        .then(|| hints(&*host, &aim, extended))
        .flatten();
    let message = match join.info.message {
        _ if join.info.valid => Some(("track.valid_connection".to_owned(), "green")),
        Some(m @ Failure::SecondPoint) => Some((format!("track.{}", m.key()), "white")),
        Some(m) => Some((format!("track.{}", m.key()), "red")),
        None => None,
    };
    if let Some((key, color)) = message {
        let line = Text::translate(format!("create.{key}"), Vec::new()).with_style(colored(color));
        let _ = host.set_overlay_message(line, false);
    }
    PREVIEW.with_borrow_mut(|p| {
        let info = &join.info;
        p.cost = cost;
        p.warmup = if info.valid && (extended || info.extents.iter().all(|e| *e != 0)) {
            (p.warmup + 1).min(20)
        } else {
            0
        };
        p.curved = info.valid && info.curve.is_some();
        if hints.is_some() {
            p.hints = hints;
        }
        let target = if info.valid { 1.0 } else { 0.0 };
        p.animation += (target - p.animation) * rules::CHASE;
        let color = rules::color(p.animation);
        let mut runs = rules::lines(info, p.animation);
        let curve = runs.split_off(4);
        p.runs = Shown::new((runs, color));
        if !curve.is_empty() {
            p.curve = Shown::new((curve, color));
        }
    });
}

/// `Gui.tick`: how long the held item's name still shows.
fn highlight(host: &dyn ClientHost, p: &mut Preview) {
    let held = host
        .local_player()
        .and_then(|player| items::held(host, player, Hand::Main))
        .map(|s| s.item());
    p.highlight = match held {
        None => 0,
        Some(_) if held == p.held => p.highlight.saturating_sub(1),
        Some(_) => (40.0 * host.gui_options().notification_display_time) as u32,
    };
    p.held = held;
}

fn colored(color: &str) -> TextStyle {
    let mut style = TextStyle::default();
    style.color = Some(color.to_owned());
    style
}

/// `displayTrackRequirements`, for a join that can be laid or that the player can't pay for.
fn cost(host: &dyn ClientHost, aim: &Aim, join: &Join) -> Vec<(ItemStack, bool)> {
    let id = aim.stack.item().name(host);
    let track = packages::body::new_stack(host, &id, 1);
    let mut out = track.map_or_else(Vec::new, |t| {
        shop::required(&t, join.tracks, join.has_tracks)
    });
    if let Some(p) = items::held(host, aim.player, Hand::Off) {
        out.extend(shop::required(&p, join.pavement, join.has_pavement));
    }
    out
}

/// The ground within two blocks of the aim that a second end could go on and that it couldn't;
/// none when all of it is the same.
fn hints(host: &dyn ClientHost, aim: &Aim, extended: bool) -> Option<Shown<Hints>> {
    let key = (aim.pos, rules::look_angle(aim.look), aim.from);
    let last = PREVIEW.with_borrow_mut(|p| p.hints.take_if(|h| h.what.key == key));
    let hints = last.map_or_else(
        || {
            let (valid, invalid) = rules::hinted(aim.pos)
                .filter_map(|p| {
                    let valid = join(host, aim, p, extended).is_some_and(|j| j.info.valid);
                    Some((checked_sub(p, [0, 1, 0])?, valid))
                })
                .partition::<Vec<_>, _>(|(_, valid)| *valid);
            let cells = |l: Vec<([i32; 3], bool)>| l.into_iter().map(|(p, _)| p).collect();
            Hints {
                key,
                valid: cells(valid),
                invalid: cells(invalid),
            }
        },
        |h| h.what,
    );
    Shown::new(hints)
}

/// What the outliner draws, paler as it fades: the hinted ground, then the lines over it.
pub fn submit_custom_geometry(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let partial = event.view.partial_tick;
    PREVIEW.with_borrow(|p| {
        draw_hints(host, event, p, partial);
        outline::thick_lines(host, event, [&p.runs, &p.curve]);
    });
}

/// `Outliner.showCluster` with `THIN_CHECKERED` faces and no edges.
fn draw_hints(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
    p: &Preview,
    partial: f32,
) {
    let Some((hints, alpha)) = p
        .hints
        .as_ref()
        .and_then(|h| Some((&h.what, h.alpha(partial)?)))
    else {
        return;
    };
    if hints.valid.is_empty() || hints.invalid.is_empty() {
        return;
    }
    for (cells, color) in [
        (&hints.valid, rules::VALID),
        (&hints.invalid, rules::INVALID),
    ] {
        let cells = cluster(cells.iter().copied());
        cluster_faces(host, event, &cells, Textured::ThinCheckered, color, alpha);
    }
}

/// `BlueprintOverlayRenderer.renderOverlay` of the join's cost, and `TrackPlacementOverlay`.
pub fn render_gui_post(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    if host.mod_screen().is_some() || host.screen_title().is_some() {
        return;
    }
    let size = draw.size();
    PREVIEW.with_borrow(|p| shop::requirements(draw, &p.cost));
    let alpha = PREVIEW.with_borrow(|p| {
        (p.curved && p.highlight == 0)
            .then(|| rules::tip_alpha(p.warmup))
            .flatten()
    });
    let Some(alpha) = alpha else {
        return;
    };
    let Some(key) = keys::label(host, "key.sprint") else {
        return;
    };
    let color = if keys::down(host, "key.sprint") {
        "white"
    } else {
        "gray"
    };
    let tip = Text::translate(
        "create.track.hold_for_smooth_curve",
        vec![key.with_style(colored(color))],
    );
    let x = ((size[0] - draw.text_width_styled(&tip)) / 2.0).floor();
    let _ = draw.draw_gui(&mut |canvas| {
        canvas.text(
            &tip,
            [x, size[1] - 61.0],
            outline::argb(0x4A_DB4A, alpha),
            false,
        )?;
        Ok(())
    });
}
