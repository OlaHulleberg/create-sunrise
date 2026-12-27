//! What a client shows of super glue (`SuperGlueSelectionHandler.tick`): the areas near, the one
//! looked at lit, the selection from the first corner to the block looked at with what it would
//! hold together, the hint over the hotbar, and the slime.

use super::super::items::{held, sneaking};
use super::superglue::{CHANNEL, ITEM, Selection, bytes, words};
use super::{class_name, facts, is_passable_name, name_props, num, sail_facing};
use crate::glue::names::Named as _;
use crate::glue::outline::{Lines, argb, cluster_faces};
use crate::glue::pipelines::{self, Textured};
use crate::platform::{
    ClientHost, CrosshairTarget, Flow, Hand, Host, InteractionKey,
    InteractionKeyMappingTriggeredEvent, ItemKey, ItemStack, LevelRef, PrepareRenderBuffersEvent,
    Registrar, SubmitCustomGeometryEvent, Text, WorldDepth, WorldLine,
};
use create_engine::contraption::{Found, glueable_faces};
use create_engine::glue::{self, Glue, Sides};
use create_engine::kinetics::Dir;
use create_engine::movement_checks;
use create_engine::outline::{Cluster, Outliner, cluster};
use create_engine::processing::Rng;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::OnceLock;

type Pos = [i32; 3];

/// `SuperGlueSelectionHandler`'s colours: `PASSIVE`, `HIGHLIGHT`, `FAIL`, and what was just glued.
const PASSIVE: u32 = 0x4D_9162;
const HIGHLIGHT: u32 = 0x68_C586;
pub(super) const FAIL: u32 = 0xC5_B548;
const GLUED: u32 = 0xB5_F2C6;

/// `SuperGlueSelectionHandler.tick`'s scan (`inflate(32, 16, 32)`).
const SCAN: [f64; 3] = [32.0, 16.0, 32.0];
/// How far from the first corner the second must be under.
pub(super) const SELECTS: i64 = 24;
/// `clusterCooldown` of a selection just confirmed, and where its message goes.
const SHOWN: u32 = 40;
const SILENT: u32 = 25;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Area(Glue),
    Selection,
    Cluster,
}

enum Shape {
    Box(Glue),
    Cluster(Cluster),
}

struct Outline {
    shape: Shape,
    colour: u32,
    width: f64,
    textured: bool,
}

/// What the server told this client: its first corner and the areas it tracks.
struct Told {
    first: Option<Pos>,
    areas: Vec<Glue>,
}

#[derive(Default)]
struct Client {
    told: Option<Told>,
    /// The level the client last looked from, to forget `told` on a change.
    level: Option<String>,
    hovered: Option<Pos>,
    /// `currentCluster`.
    group: Option<HashSet<Pos>>,
    /// `clusterCooldown`.
    cooldown: u32,
    /// `selected`, and where the view meets it (`soundSourceForRemoval`).
    selected: Option<(Glue, Pos)>,
    outlines: Outliner<Key, Outline>,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::default();
    static RNG: RefCell<Rng> = RefCell::new(Rng::new(0x51_1E));
}

static SLIME_BALL: OnceLock<ItemKey> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = SLIME_BALL.set(r.item_key("minecraft:slime_ball"));
}

pub(super) fn client_reset() {
    CLIENT.take();
}

/// `create.super_glue.<key>`, in `colour`.
pub(super) fn line(key: &str, colour: Option<u32>) -> Text {
    let text = Text::translate(format!("create.super_glue.{key}"), Vec::new());
    let Some(rgb) = colour else {
        return text;
    };
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some(format!("#{rgb:06x}"));
    text.with_style(style)
}

/// What the server told this client (`CHANNEL`).
pub(super) fn from_server(data: &[u8]) {
    let w = words(data);
    let [selection, x, y, z, ref rest @ ..] = w[..] else {
        return;
    };
    let place = create_engine::sane::place;
    let first = (selection == Selection::First as i32 && place([x, y, z])).then_some([x, y, z]);
    let areas = rest
        .as_chunks::<6>()
        .0
        .iter()
        .map(|a| Glue {
            min: [a[0], a[1], a[2]],
            max: [a[3], a[4], a[5]],
        })
        .filter(|g| place(g.min) && place(g.max))
        .collect();
    CLIENT.with_borrow_mut(|c| {
        if selection == Selection::Confirmed as i32 {
            c.confirmed();
        }
        let before = c.told.as_ref().and_then(|t| t.first);
        if first != before {
            c.group = None;
            // Looked away before the server's answer came: what it holds is still to be found.
            if first != c.hovered {
                c.hovered = None;
            }
        }
        c.told = Some(Told { first, areas });
    });
}

/// `GlueEffectPacket.handle` → `SuperGlueItem.spawnParticles`.
pub(super) fn effect(host: &mut dyn ClientHost, data: &[u8]) -> Option<()> {
    let [x, y, z, face] = words(data)[..] else {
        return None;
    };
    let d = *Dir::ALL.get(usize::try_from(face).ok()?)?;
    let at = host.local_player()?.entity().position(&*host)?;
    let feet = at.map(|v| v.floor() as i32);
    if !glue::closer_than(feet, [x, y, z], 100) {
        return None;
    }
    let options = host.item_particle_options(&ItemStack::of(*SLIME_BALL.get()?))?;
    let balls = RNG.with_borrow_mut(|r| glue::face_particles([x, y, z], d, || r.next_float()));
    for (at, motion) in balls {
        host.add_particle(&options, at, motion);
    }
    Some(())
}

/// The glue areas this client was told of: the glue entities its level holds, which
/// `SuperGlueEntity.collectCropped` finds in the schematic and quill's area.
pub(crate) fn seen() -> Vec<Glue> {
    CLIENT.with_borrow(|c| c.told.as_ref().map(|t| t.areas.clone()).unwrap_or_default())
}

impl Client {
    /// `confirm`: what was just glued stays lit.
    fn confirmed(&mut self) {
        if let Some(group) = self.group.take() {
            let outline = Outline {
                shape: Shape::Cluster(cluster(group)),
                colour: GLUED,
                width: 1.0 / 24.0,
                textured: true,
            };
            self.outlines.show(Key::Cluster, outline, 1);
        }
        self.cooldown = SHOWN;
    }

    fn show(&mut self, key: Key, area: Glue, colour: u32, textured: bool) {
        let outline = Outline {
            shape: Shape::Box(area),
            colour,
            width: if textured { 1.0 / 16.0 } else { 1.0 / 64.0 },
            textured,
        };
        self.outlines.show(key, outline, 1);
    }

    /// `SuperGlueSelectionHandler.tick` with the glue in the main hand; the hint it shows.
    fn tick(&mut self, look: &Look, sides: impl Fn(Pos) -> Sides) -> Option<Text> {
        let mut hint = None;
        if self.cooldown > 0 {
            if self.cooldown == SILENT {
                hint = Some(Text::literal(""));
            }
            self.outlines.keep(&Key::Cluster);
            self.cooldown -= 1;
        }
        self.selected = None;
        let Some(told) = self.told.take() else {
            return hint;
        };
        if told.first.is_none() {
            let mut near = told.areas.clone();
            near.retain(|g| g.near(look.at, SCAN));
            let hit = look
                .ray
                .and_then(|(eye, end)| glue::looked_at(&near, eye, end));
            self.selected = hit.map(|(i, at)| (near[i], at.map(|v| v.floor() as i32)));
            for g in near {
                let lit = self.cooldown == 0 && self.selected.is_some_and(|(s, _)| s == g);
                let colour = if lit { HIGHLIGHT } else { PASSIVE };
                self.show(Key::Area(g), g, colour, lit);
            }
        }
        hint = self.select(&told, look, sides).or(hint);
        self.told = Some(told);
        hint
    }

    /// The selection from the first corner to the block looked at.
    fn select(&mut self, told: &Told, look: &Look, sides: impl Fn(Pos) -> Sides) -> Option<Text> {
        let Some(hovered) = look.hovered else {
            self.hovered = None;
            return None;
        };
        let Some(first) = told.first else {
            self.hovered = Some(hovered);
            self.group = None;
            return None;
        };
        if !glue::closer_than(first, hovered, SELECTS) {
            return Some(line("too_far", Some(FAIL)));
        }
        if self.hovered != Some(hovered) {
            self.hovered = Some(hovered);
            self.group = glue::search_group(first, hovered, Some(&told.areas), sides);
            return None;
        }
        let group = self.group.as_ref()?;
        let (colour, key) = if !group.contains(&hovered) {
            (FAIL, "cannot_reach")
        } else if look.sneaking {
            (FAIL, "click_to_discard")
        } else {
            (HIGHLIGHT, "click_to_confirm")
        };
        let held = Outline {
            shape: Shape::Cluster(cluster(group.iter().copied())),
            colour: PASSIVE,
            width: 1.0 / 64.0,
            textured: false,
        };
        self.outlines.show(Key::Cluster, held, 1);
        self.show(Key::Selection, Glue::span(first, hovered), colour, true);
        Some(line(key, Some(colour)))
    }
}

/// What the player looks at.
struct Look {
    at: [f64; 3],
    /// From the eye to a block past their reach.
    ray: Option<([f64; 3], [f64; 3])>,
    hovered: Option<Pos>,
    sneaking: bool,
}

/// What the server told this client is of the level it told it in, for as long as the main hand
/// holds the glue or the quill (the server sends only then): forgotten on a change of level and
/// when the hand holds neither, so a save never crops with another level's glue or a stale list.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let hint = CLIENT.with_borrow_mut(|c| {
        let hint = tick(&*host, c);
        c.outlines.tick();
        hint
    });
    if let Some(hint) = hint {
        let _ = host.set_overlay_message(hint, false);
    }
}

fn tick(host: &dyn ClientHost, c: &mut Client) -> Option<Text> {
    let dimension = host.dimension();
    if c.level.as_deref() != Some(dimension) {
        if c.level.replace(dimension.to_string()).is_some() {
            c.told = None;
        }
        c.outlines.clear();
    }
    let player = host.local_player()?;
    let main = held(host, player, Hand::Main);
    let name = main.map(|s| s.item().name(host));
    if name.as_deref() != Some(ITEM) {
        if name.as_deref() != Some(crate::glue::schematics::QUILL) {
            c.told = None;
        }
        (c.hovered, c.group, c.selected, c.cooldown) = (None, None, None, 0);
        return None;
    }
    let entity = player.entity();
    let reach = host
        .living(entity)
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"));
    let look = Look {
        at: entity.position(host)?,
        ray: (|| {
            // A client has no view vector.
            let [yaw, pitch] = entity.rotation(host)?;
            let look = create_engine::place::look_angle(yaw, pitch);
            let eye = entity.eye_position(host)?;
            let far = reach? + 1.0;
            Some((eye, std::array::from_fn(|i| eye[i] + look[i] * far)))
        })(),
        hovered: match host.crosshair_target() {
            Some(CrosshairTarget::Block { pos, .. }) => Some([pos.x, pos.y, pos.z]),
            _ => None,
        },
        sneaking: sneaking(host, player),
    };
    let level = host.level(host.dimension())?;
    c.tick(&look, |p| sides(host, level, p))
}

/// What the glue selection reads of the block at `p`, as this client has it.
fn sides(host: &dyn Host, level: LevelRef, p: Pos) -> Sides {
    let Some(state) = level.block_state(host, p) else {
        return Sides::default();
    };
    let Some((name, props)) = name_props(host, num(state)) else {
        return Sides::default();
    };
    if is_passable_name(Some(&name)) {
        return Sides::default();
    }
    let facts = facts(host, level, p, state, None);
    let class = class_name(state, &name);
    let found = Found {
        necessary: movement_checks::necessary(&name, &props, &facts),
        attached: movement_checks::attached(class, &props) | super::addon::attached(&name, &props),
        unsupportive: super::unsupportive(state, &name, &props, || facts.tags.brittle),
        sail_facing: sail_facing(&name, &props),
        ..Found::default()
    };
    Sides {
        necessary: found.necessary,
        glueable: glueable_faces(&found),
        sticky: super::sticky_sides(&name, &props),
    }
}

/// `SuperGlueSelectionHandler.onMouseInput(true)`: a hit with the glue in the main hand takes off
/// the area looked at, a block's or not.
pub(super) fn attack_key(
    host: &mut dyn ClientHost,
    event: &InteractionKeyMappingTriggeredEvent,
) -> Flow {
    if event.key != InteractionKey::Attack || event.cancelled {
        return Flow::Continue;
    }
    let Some((g, at)) = CLIENT.with_borrow(|c| c.selected) else {
        return Flow::Continue;
    };
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    if player.may_build(&*host) != Some(true)
        || held(&*host, player, Hand::Main).is_none_or(|s| s.item().name(&*host) != ITEM)
    {
        return Flow::Continue;
    }
    let data: Vec<i32> = [g.min, g.max, at].concat();
    crate::glue::net::send_to_server(host, CHANNEL, &bytes(&data));
    CLIENT.with_borrow_mut(|c| {
        c.selected = None;
        c.cooldown = 0;
        if let Some(told) = &mut c.told {
            told.areas.retain(|a| *a != g);
        }
    });
    Flow::Cancel
}

/// The outlines' faces, textured.
pub(super) fn render(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let camera = host.camera().map(|c| c.position);
    let mut faces = Vec::new();
    CLIENT.with_borrow(|c| {
        for (o, alpha) in c.outlines.drawn(event.view.partial_tick) {
            match &o.shape {
                _ if !o.textured => {}
                Shape::Box(area) => box_faces(&mut faces, area, o.colour, alpha, camera),
                Shape::Cluster(c) => {
                    cluster_faces(host, event, c, Textured::Glue, o.colour, alpha);
                }
            }
        }
    });
    if !faces.is_empty()
        && let Some(glue) = pipelines::resolve(host, Textured::Glue)
    {
        let _ = event.draw.pipeline_quads(glue, &faces);
    }
}

/// The outlines' edges.
pub(super) fn prepare_render_buffers(
    host: &dyn ClientHost,
    event: &mut PrepareRenderBuffersEvent<'_>,
) {
    let Some(camera) = host.camera().map(|c| c.position) else {
        return;
    };
    let mut lines = Lines::default();
    let mut thin = Vec::new();
    CLIENT.with_borrow(|c| {
        for (o, alpha) in c.outlines.drawn(event.view.partial_tick) {
            match &o.shape {
                Shape::Box(g) if !o.textured => box_lines(&mut thin, g, argb(o.colour, alpha)),
                Shape::Box(g) => {
                    let bb = (g.min.map(f64::from), g.max.map(|v| f64::from(v) + 1.0));
                    lines.boxed(bb, camera, o.width, o.colour, alpha);
                }
                Shape::Cluster(c) => lines.cluster(c, o.width, o.colour, alpha),
            }
        }
    });
    lines.prepare(event);
    crate::glue::subsystem::prepare_lines(event, &thin);
}

/// The twelve edges of `area` as plain lines: a glued build can have hundreds of areas near, and
/// `Lines::boxed` draws 72 quads for each.
fn box_lines(lines: &mut Vec<WorldLine>, area: &Glue, colour: u32) {
    let lo = area.min.map(|v| f64::from(v) - 0.005);
    let hi = area.max.map(|v| f64::from(v) + 1.005);
    for axis in 0..3 {
        for corner in 0..4 {
            let mut a = lo;
            a[(axis + 1) % 3] = if corner & 1 == 0 { lo } else { hi }[(axis + 1) % 3];
            a[(axis + 2) % 3] = if corner & 2 == 0 { lo } else { hi }[(axis + 2) % 3];
            let mut b = a;
            b[axis] = hi[axis];
            lines.push(WorldLine::new(a, b, colour, 1.5, WorldDepth::Tested));
        }
    }
}

/// `AABBOutline.renderBoxFaces` with no highlighted face: the six faces of `area`, 1/128 out (in,
/// with the camera inside), the texture once a block, at half its alpha.
pub(in crate::glue) fn box_faces(
    faces: &mut Vec<crate::platform::PipelineQuad>,
    area: &Glue,
    rgb: u32,
    alpha: f32,
    camera: Option<[f64; 3]>,
) {
    let mut lo = area.min.map(f64::from);
    let mut hi = area.max.map(|v| f64::from(v) + 1.0);
    let inside = camera.is_some_and(|c| (0..3).all(|i| lo[i] <= c[i] && c[i] <= hi[i]));
    let inflate = if inside { -1.0 / 128.0 } else { 1.0 / 128.0 };
    for i in 0..3 {
        lo[i] -= inflate;
        hi[i] += inflate;
    }
    let colour = (((alpha * 127.0) as u32) << 24) | rgb;
    let (sx, sy, sz) = (
        (hi[0] - lo[0]) as f32,
        (hi[1] - lo[1]) as f32,
        (hi[2] - lo[2]) as f32,
    );
    let [x0, y0, z0] = lo;
    let [x1, y1, z1] = hi;
    for (corners, u, v) in [
        (
            [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
            sx,
            sz,
        ),
        (
            [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
            sx,
            sz,
        ),
        (
            [[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]],
            sx,
            sy,
        ),
        (
            [[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]],
            sx,
            sy,
        ),
        (
            [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
            sz,
            sy,
        ),
        (
            [[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]],
            sz,
            sy,
        ),
    ] {
        faces.push(crate::platform::PipelineQuad::new(
            corners,
            [[0.0, 0.0], [0.0, v], [u, v], [u, 0.0]],
            colour,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glue_outside_the_world_is_not_kept() {
        let far = i32::MAX;
        from_server(&bytes(&[
            1, far, 64, 0, 0, 64, 0, 2, 65, 1, 0, 64, 0, far, 65, 1,
        ]));
        let told = CLIENT.take().told.unwrap();
        assert_eq!(told.first, None);
        assert_eq!(told.areas, [Glue::span([0, 64, 0], [2, 65, 1])]);
    }

    fn stone(p: Pos) -> Sides {
        let there = p[1] == 0 && p[2] == 0 && (0..=30).contains(&p[0]) && p[0] != 6;
        Sides {
            necessary: there,
            glueable: if there { 0x3F } else { 0 },
            sticky: 0,
        }
    }

    fn look(hovered: Pos, sneaking: bool) -> Look {
        Look {
            at: [0.5, 1.0, 0.5],
            ray: Some(([0.5, 2.5, 0.5], [0.5, -2.5, 0.5])),
            hovered: Some(hovered),
            sneaking,
        }
    }

    fn told(first: Option<Pos>, areas: &[Glue]) -> Option<Told> {
        Some(Told {
            first,
            areas: areas.to_vec(),
        })
    }

    #[test]
    fn the_hint_says_what_a_click_would_do() {
        let mut c = Client {
            told: told(Some([0, 0, 0]), &[]),
            ..Client::default()
        };
        let mut hint = |at: Pos, sneaking| {
            c.tick(&look(at, sneaking), stone);
            c.tick(&look(at, sneaking), stone)
        };
        let shown = |key, colour| Some(line(key, Some(colour)));
        assert_eq!(hint([3, 0, 0], false), shown("click_to_confirm", HIGHLIGHT));
        assert_eq!(hint([3, 0, 0], true), shown("click_to_discard", FAIL));
        assert_eq!(hint([7, 0, 0], false), shown("cannot_reach", FAIL));
        assert_eq!(hint([24, 0, 0], false), shown("too_far", FAIL));
        // The first corner alone is nothing to glue.
        assert_eq!(hint([0, 0, 0], false), None);
    }

    #[test]
    fn what_was_glued_stays_lit_and_its_message_goes() {
        let mut c = Client {
            told: told(Some([0, 0, 0]), &[]),
            ..Client::default()
        };
        for _ in 0..2 {
            c.tick(&look([3, 0, 0], false), stone);
            c.outlines.tick();
        }
        c.confirmed();
        c.told = told(None, &[Glue::span([0, 0, 0], [3, 0, 0])]);
        let glued = |c: &Client| {
            let mut all = c.outlines.drawn(1.0);
            all.any(|(o, a)| a == 1.0 && o.colour == GLUED && o.textured)
        };
        let mut silent = Vec::new();
        for n in 0..SHOWN {
            assert!(glued(&c), "{n}");
            if c.tick(&look([3, 0, 0], false), stone) == Some(Text::literal("")) {
                silent.push(n);
            }
            c.outlines.tick();
        }
        assert_eq!(silent, [SHOWN - SILENT]);
        c.outlines.tick();
        assert!(!glued(&c));
    }

    #[test]
    fn the_area_looked_at_is_the_one_a_hit_takes_off() {
        let (near, far) = (
            Glue::span([0, 0, 0], [1, 0, 0]),
            Glue::span([0, -2, 0], [1, -1, 0]),
        );
        let mut c = Client {
            told: told(None, &[far, near]),
            ..Client::default()
        };
        c.tick(&look([0, 0, 0], false), stone);
        assert_eq!(c.selected, Some((near, [0, 1, 0])));
        // Not while a corner is picked.
        c.told = told(Some([0, 0, 0]), &[far, near]);
        c.tick(&look([0, 0, 0], false), stone);
        assert_eq!(c.selected, None);
    }

    /// The ray comes from the player's rotation: a client has no view vector.
    #[test]
    fn a_player_picks_out_the_area_in_front_of_them() {
        use crate::glue::interaction::TestClient;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::prelude::PlayersHost as _;
        const PLAYER: u128 = 0xA11CE;
        isolated_assembly(
            "glue::contraptions::glue_client::tests::a_player_picks_out_the_area_in_front_of_them",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[ITEM]);
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    s.act(PLAYER, None);
                    s.standing.iter_mut().find(|p| p.0 == PLAYER).unwrap().1 = [0.5, 64.0, 0.5];
                    let player = s.player(PLAYER).unwrap();
                    let glue = s.stack(ITEM, 1);
                    let mut client = TestClient {
                        server: s,
                        player,
                        head: None,
                        main_hand: Some(glue),
                        target: None,
                    };
                    let area = Glue::span([0, 64, 3], [0, 65, 3]);
                    let picked = |client: &TestClient| {
                        let mut c = Client {
                            told: told(None, &[area]),
                            ..Client::default()
                        };
                        tick(client, &mut c);
                        c.selected
                    };
                    client.server.rotations = vec![(player.entity(), [0.0, 0.0])];
                    assert_eq!(picked(&client), Some((area, [0, 65, 3])));
                    client.server.rotations = vec![(player.entity(), [90.0, 0.0])];
                    assert_eq!(picked(&client), None);
                });
            },
        );
    }
}
