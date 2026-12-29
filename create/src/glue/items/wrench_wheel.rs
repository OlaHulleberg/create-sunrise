//! The wrench's rotation wheel (`RadialWrenchHandler`, `RadialWrenchMenu`; the rules are
//! `create_engine::radial_wrench`'s): its key, unbound at first, opens it on the block a held
//! wrench is aimed at, and letting go or a left click turns the block to the state picked.

use super::gadget_gui::ICONS;
use super::wrench::{rotate_sound, switch_state, turn_refused};
use super::{held, is_wrench_stack};
use crate::glue::names::Named as _;
use crate::glue::net;
use crate::glue::server::ServerLevel;
use crate::glue::settings_screen::streak;
use crate::glue::states;
use crate::glue::world::with_world;
use crate::glue::{contraptions, keys};
use crate::platform::client::hud_layout::PoseOp;
use crate::platform::{
    BlockState, ClientHost, CrosshairTarget, DrawContext, Flow, GameMode, GuiVertex, Hand, Host,
    HostBlockStates, Identifier, KeyRegistration, PlayerRef, Registrar, Scene, SceneBlock,
    SceneBlockEntity, SceneView, ScreenKeyReleasedPreEvent, ScreenMouseButtonPressedPreEvent,
    ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, ScreenView, ServerHost,
};
use create_engine::Block;
use create_engine::radial_wrench::{INNER, OUTER, Turn, sector, turns};
use std::cell::{Cell, RefCell};

/// Client to server: the state picked (`RadialWrenchMenuSubmitPacket`).
pub(super) const CHANNEL: &str = "create:radial_wrench";
const MOD: &str = "create";
const KEY: &str = "rotate_menu";

const TEXT: u32 = 0xFFEE_EEEE;
const I_SCROLL: [f32; 2] = [224.0, 32.0];
const I_UP: [f32; 2] = [96.0, 0.0];
const I_DOWN: [f32; 2] = [80.0, 0.0];

struct Wheel {
    pos: [i32; 3],
    state: BlockState,
    block: String,
    turns: Vec<&'static Turn>,
    turn: usize,
    /// The block turned to each value.
    states: Vec<BlockState>,
    picked: usize,
    ticks: u32,
    /// What the player looks along: the blocks are shown as they are seen.
    look: [f32; 2],
}

thread_local! {
    static WHEEL: RefCell<Option<Wheel>> = const { RefCell::new(None) };
    static COOLDOWN: Cell<u32> = const { Cell::new(0) };
    static SEND: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    static CLOSE: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn register(r: &mut dyn Registrar) {
    let key = KeyRegistration::new(KEY, "key.keyboard.unknown").label("create.keyinfo.rotate_menu");
    r.register_key_mapping(key);
}

pub(super) fn reset() {
    WHEEL.take();
    SEND.take();
    CLOSE.set(false);
    COOLDOWN.set(0);
}

/// The block of `state`, which is or acts as Create's `acts`, and what the wheel turns of it.
fn turns_of(
    host: &dyn Host,
    state: BlockState,
    acts: Option<Block>,
) -> Option<(String, Vec<&'static Turn>)> {
    let block = state.block().name(host).as_str().to_owned();
    let as_create = acts.map(|b| format!("create:{}", b.name()));
    let (facts, text) = (host.block_states(), host.block_state_string(state)?);
    let turns = turns(
        as_create.as_deref().unwrap_or(&block),
        &states::split(&text).1,
        |k, v| state.with(&facts, k, v).is_ok(),
    );
    (!turns.is_empty()).then_some((block, turns))
}

impl Wheel {
    /// `initForSelectedProperty`.
    fn show(&mut self, host: &dyn Host, turn: usize) {
        self.turn = turn;
        let (property, facts) = (self.turns[turn], host.block_states());
        self.states = property
            .values
            .iter()
            .filter_map(|v| self.state.with(&facts, property.property, v).ok())
            .collect();
        let now = self.states.iter().position(|s| *s == self.state);
        self.picked = now.unwrap_or(0);
    }

    /// `submitChange`.
    fn submit(&self) {
        if self
            .states
            .get(self.picked)
            .is_none_or(|s| *s == self.state)
        {
            return;
        }
        let turn = self.turns[self.turn];
        let (property, value) = (turn.property, turn.values[self.picked]);
        SEND.set(Some(encode(self.pos, &self.block, property, value)));
    }
}

fn encode(pos: [i32; 3], block: &str, property: &str, value: &str) -> Vec<u8> {
    let mut data: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
    data.extend(format!("{block} {property} {value}").into_bytes());
    data
}

fn decode(data: &[u8]) -> Option<([i32; 3], [&str; 3])> {
    let (pos, text) = data.split_first_chunk::<12>()?;
    let at = |i: usize| i32::from_le_bytes([pos[i], pos[i + 1], pos[i + 2], pos[i + 3]]);
    let mut words = std::str::from_utf8(text).ok()?.split(' ');
    let picked = [words.next()?, words.next()?, words.next()?];
    words
        .next()
        .is_none()
        .then_some(([at(0), at(4), at(8)], picked))
}

/// `RadialWrenchMenuSubmitPacket.handle`. Create lets any player set any state of any loaded
/// block; here the message only turns what a wheel offers, for a player who could have opened it.
pub(super) fn configure(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some((pos, [block, property, value])) = decode(data) else {
        return;
    };
    let Some(dimension) = net::configurable(&*host, player, pos, 1.0) else {
        return;
    };
    let wrench = held(&*host, player, Hand::Main);
    if !is_wrench_stack(&*host, wrench.as_ref()) {
        return;
    }
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let _ = turn(&mut lv, player, pos, block, property, value);
}

fn turn(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    block: &str,
    property: &str,
    value: &str,
) -> Option<()> {
    let state = lv.block_state(pos)?;
    let acts = with_world(|w| w.table.get(states::id(state)?).map(|(b, _)| b)).flatten();
    let (there, turns) = turns_of(&*lv.host, state, acts)?;
    let offered = |t: &&Turn| t.property == property && t.values.contains(&value);
    if there != block || !turns.iter().any(offered) || contraptions::holds(lv, pos) {
        return None;
    }
    // No event tells of the turn, so another mod is asked as for a wrench's removal.
    if turn_refused(lv, player, pos) {
        return None;
    }
    let next = state.with(&lv.host.block_states(), property, value).ok()?;
    let next = lv
        .level
        .update_from_neighbour_shapes(&mut *lv.host, pos, next)
        .ok()?;
    // Without what it hangs on there it would be gone, and all it holds.
    if next == state || next.block() != state.block() || !fits(lv, pos, next) {
        return None;
    }
    if !switch_state(lv, pos, next) {
        return None;
    }
    rotate_sound(lv, pos);
    Some(())
}

/// `canSurvive`, which `IWrenchable.onWrenched` asks and Create's wheel doesn't.
fn fits(lv: &ServerLevel<'_>, pos: [i32; 3], next: BlockState) -> bool {
    let cog = with_world(|w| {
        let (block, info) = w.table.get(states::id(next)?)?;
        if !create_engine::parts::needs_cog_room(block) {
            return None;
        }
        let (large, axis) = create_engine::parts::cog(block, info)?;
        Some(w.valid_cog_position(lv.dim, pos, large, axis))
    });
    cog.flatten() != Some(false) && lv.level.can_survive(&*lv.host, pos, next) != Ok(false)
}

/// `RadialWrenchHandler.onKeyInput` and `clientTick`, and the wheel's own tick.
pub(super) fn tick(host: &mut dyn ClientHost) {
    if COOLDOWN.get() > 0 && !keys::mod_down(&*host, MOD, KEY) {
        COOLDOWN.set(COOLDOWN.get() - 1);
    }
    if let Some(data) = SEND.take() {
        net::send_to_server(host, CHANNEL, &data);
    }
    let gone = WHEEL.with_borrow_mut(|w| {
        w.as_mut().map(|w| {
            w.ticks += 1;
            host.level(host.dimension())
                .and_then(|l| l.block_state(&*host, w.pos))
                .is_none_or(|s| s.block() != w.state.block())
        })
    });
    if gone == Some(true) {
        close();
    }
    if CLOSE.replace(false) && host.mod_screen() == Some(MOD) {
        host.mod_screen_close(MOD);
    }
    if host.mod_screen() != Some(MOD) {
        WHEEL.take();
    }
    if keys::mod_consume_click(host, MOD, KEY) && COOLDOWN.get() == 0 {
        open(host);
    }
}

fn open(host: &mut dyn ClientHost) -> Option<()> {
    let player = host.local_player()?;
    if !host.playing() || player.game_mode(&*host) == Some(GameMode::Spectator) {
        return None;
    }
    let wrench = held(&*host, player, Hand::Main);
    if !is_wrench_stack(&*host, wrench.as_ref()) {
        return None;
    }
    let CrosshairTarget::Block { pos, .. } = host.crosshair_target()? else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let state = host.level(host.dimension())?.block_state(&*host, pos)?;
    let acts = crate::glue::client_state(&*host, state).map(|(b, _)| b);
    let (block, turns) = turns_of(&*host, state, acts)?;
    let mut wheel = Wheel {
        pos,
        state,
        block,
        turns,
        turn: 0,
        states: Vec::new(),
        picked: 0,
        ticks: 0,
        look: player.entity().rotation(&*host)?,
    };
    wheel.show(&*host, 0);
    WHEEL.set(Some(wheel));
    if !host.mod_screen_open(MOD) {
        WHEEL.take();
    }
    Some(())
}

/// `onClose`, then `removed`.
fn close() {
    if WHEEL.take().is_some() {
        CLOSE.set(true);
        COOLDOWN.set(2);
    }
}

fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD) && WHEEL.with_borrow(Option::is_some)
}

pub(super) fn screen_key_released(
    host: &dyn ClientHost,
    event: &mut ScreenKeyReleasedPreEvent<'_>,
) -> Flow {
    if !ours(host) || keys::mod_binding(host, MOD, KEY).as_deref() != Some(event.key) {
        return Flow::Continue;
    }
    WHEEL.with_borrow(|w| w.as_ref().map(Wheel::submit));
    close();
    Flow::Cancel
}

pub(super) fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    match event.button {
        0 => {
            WHEEL.with_borrow(|w| w.as_ref().map(Wheel::submit));
            close();
        }
        1 => close(),
        _ => {}
    }
    Flow::Cancel
}

pub(super) fn screen_mouse_scrolled(
    host: &dyn ClientHost,
    event: &mut ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if !ours(host) {
        return Flow::Continue;
    }
    WHEEL.with_borrow_mut(|w| {
        let Some(w) = w else { return };
        let next = match event.scroll[1] {
            s if s > 0.0 => w.turn.checked_sub(1),
            s if s < 0.0 => Some(w.turn + 1),
            _ => None,
        };
        if let Some(next) = next.filter(|n| *n < w.turns.len()) {
            w.show(host, next);
        }
    });
    Flow::Cancel
}

/// Closed some other way (Escape): nothing turns.
pub(super) fn screen_closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if screen.id == "mod" && host.mod_screen().is_none_or(|m| m == MOD) && WHEEL.take().is_some() {
        COOLDOWN.set(2);
    }
}

pub(super) fn screen_render_post(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !ours(host) {
        return;
    }
    let mouse = event.screen.mouse;
    WHEEL.with_borrow_mut(|w| {
        if let Some(w) = w {
            render(host, event.draw, w, mouse);
        }
    });
}

/// `renderWindow`.
fn render(host: &dyn ClientHost, draw: &mut dyn DrawContext, w: &mut Wheel, mouse: [f32; 2]) {
    let size = draw.size();
    let alpha = (0x50 as f32 * (w.ticks as f32 / 20.0).min(1.0)) as u32;
    draw.fill([0.0, 0.0, size[0], size[1]], alpha << 24 | 0x10_1010);
    let [x, y] = size.map(|v| (v / 2.0).floor());
    let d = [mouse[0] - x, mouse[1] - y];
    if let Some(at) = sector(d, w.states.len()) {
        w.picked = at;
        pointer(draw, [x, y], d);
    }
    if w.states.len() > 1 {
        sectors(host, draw, w, [x, y]);
    }
    for length in [65.0, -65.0] {
        streak(draw, x, y, 32.0, length, 0xCC00_0000);
    }
    let icon = |draw: &mut dyn DrawContext, [u, v]: [f32; 2], at: [f32; 2]| {
        let to = [x + at[0], y + at[1], 16.0, 16.0];
        draw.sprite(ICONS, [u, v, 16.0, 16.0], to, None);
    };
    let label = |t: Option<&&'static Turn>| t.map(|t| t.label);
    if let Some(before) = label(w.turn.checked_sub(1).and_then(|i| w.turns.get(i))) {
        icon(draw, I_SCROLL, [-14.0, -46.0]);
        icon(draw, I_UP, [-1.0, -46.0]);
        centred(draw, before, [x, y - 30.0]);
    }
    if let Some(after) = label(w.turns.get(w.turn + 1)) {
        icon(draw, I_SCROLL, [-14.0, 30.0]);
        icon(draw, I_DOWN, [-1.0, 30.0]);
        centred(draw, after, [x, y + 22.0]);
    }
    let now = ["Currently", "Changing:", w.turns[w.turn].label];
    for (line, at) in now.into_iter().zip([-13.0, -3.0, 7.0]) {
        centred(draw, line, [x, y + at]);
    }
}

fn centred(draw: &mut dyn DrawContext, text: &str, [x, y]: [f32; 2]) {
    let half = (draw.text_width(text) / 2.0).floor();
    draw.text(text, [x - half, y], TEXT, true);
}

/// `renderDirectionIndicator`.
fn pointer(draw: &mut dyn DrawContext, at: [f32; 2], d: [f32; 2]) {
    let grey = |pos: [f32; 2], alpha: u32| GuiVertex {
        pos,
        argb: alpha << 24 | 0xCC_CCCC,
    };
    let tip = grey([0.0; 2], 0xBF);
    let back = [
        [5.0, -5.0],
        [3.0, -4.5],
        [0.0, -4.2],
        [-3.0, -4.5],
        [-5.0, -5.0],
    ];
    let fan: Vec<[GuiVertex; 3]> = back
        .windows(2)
        .map(|p| [tip, grey(p[0], 0x66), grey(p[1], 0x66)])
        .collect();
    let pose = [
        PoseOp::Translate(at[0], at[1]),
        PoseOp::Rotate(-d[0].atan2(d[1])),
        PoseOp::Translate(0.0, INNER + 3.0),
    ];
    let _ = draw.draw_gui(&mut |canvas| canvas.scope(&pose, None, &mut |c| c.triangles(&fan)));
}

/// `UIRenderHelper.drawRadialSector` about `at`, `middle` degrees by the clock from the top.
fn ring(
    out: &mut Vec<[GuiVertex; 3]>,
    at: [f32; 2],
    [inner, outer]: [f32; 2],
    middle: f32,
    arc: f32,
    [near, far]: [u32; 2],
) {
    let count = if arc <= 90.0 { 15 } else { 31 };
    let vertex = |radius: f32, i: usize, argb: u32| {
        let turn = (middle - 90.0 - arc / 2.0 + arc * i as f32 / count as f32).to_radians();
        GuiVertex {
            pos: [at[0] + radius * turn.cos(), at[1] + radius * turn.sin()],
            argb,
        }
    };
    for i in 0..count {
        let [a, b] = [i, i + 1].map(|i| vertex(outer, i, far));
        let [c, d] = [i, i + 1].map(|i| vertex(inner, i, near));
        out.extend([[a, c, b], [b, c, d]]);
    }
}

/// `renderRadialSectors`.
fn sectors(host: &dyn ClientHost, draw: &mut dyn DrawContext, w: &Wheel, at: [f32; 2]) {
    const PLAIN: [u32; 2] = [0x0DFF_FFFF, 0x4DFF_FFFF];
    /// Half way to `(0.8, 0.8, 0.2)`.
    const PICKED: [u32; 2] = [0x20E6_E699, 0x73E6_E699];
    let arc = 360.0 / w.states.len() as f32;
    let mut shapes = Vec::new();
    for i in 0..w.states.len() {
        let middle = i as f32 * arc;
        let colours = if i == w.picked { PICKED } else { PLAIN };
        if i == w.picked {
            let edge = [OUTER + 2.0, OUTER + 3.0];
            ring(&mut shapes, at, edge, middle, arc, [colours[1]; 2]);
        }
        ring(&mut shapes, at, [INNER, OUTER], middle, arc, colours);
        let line = [0x8000_0000 | (colours[0] & 0xFF_FFFF); 2];
        ring(
            &mut shapes,
            at,
            [INNER - 3.0, INNER - 2.0],
            middle,
            arc,
            line,
        );
        let (sin, cos) = (middle + arc / 2.0).to_radians().sin_cos();
        let point = |along: f32, side: f32, argb: u32| GuiVertex {
            pos: [
                at[0] + sin * along + cos * side,
                at[1] - cos * along + sin * side,
            ],
            argb,
        };
        for (to, side) in [(INNER + 70.0, 0.25), (INNER - 5.0, 0.25)] {
            let from = INNER + 20.0;
            let [a, b] = [-side, side].map(|s| point(from, s, 0x80FF_FFFF));
            let [c, d] = [-side, side].map(|s| point(to, s, 0x26FF_FFFF));
            shapes.extend([[a, c, b], [b, c, d]]);
        }
    }
    let _ = draw.draw_gui(&mut |canvas| canvas.triangles(&shapes));
    let entity = shown_entity(host, w);
    for (i, state) in w.states.iter().enumerate() {
        let (sin, cos) = (i as f32 * arc).to_radians().sin_cos();
        let middle = (INNER + OUTER) / 2.0;
        let c = [at[0] + sin * middle, at[1] - cos * middle];
        let block = SceneBlock::new([0; 3], *state, entity(*state));
        let _ = draw.draw_scene(
            [c[0] - 24.0, c[1] - 24.0, c[0] + 24.0, c[1] + 24.0],
            &Scene::new(vec![block]),
            SceneView::new([0.5; 3], w.look[0], w.look[1], 24.0),
        );
        if i == w.picked {
            let value = w.turns[w.turn].values[i];
            centred(draw, value, [c[0].floor(), c[1].floor() + 15.0]);
        }
    }
}

/// The block's own entity, for what it draws besides the block's model.
fn shown_entity(
    host: &dyn ClientHost,
    w: &Wheel,
) -> impl Fn(BlockState) -> Option<SceneBlockEntity> {
    let ours = crate::glue::client_state(host, w.state).is_some();
    let there = host
        .level(host.dimension())
        .and_then(|l| host.block_entity(l, w.pos))
        .filter(|_| ours)
        .and_then(|e| {
            let id = Identifier::parse(crate::glue::kinetics::TYPE).ok()?;
            Some((id, e.data(host).unwrap_or_default()))
        });
    move |state| {
        let (id, nbt) = there.clone()?;
        let fields = crate::platform::item::containers::ModBlockEntityFields {
            nbt,
            ..Default::default()
        };
        Some(SceneBlockEntity::new(id, state, fields))
    }
}
