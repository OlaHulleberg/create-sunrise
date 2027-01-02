//! Driving Create's trains: the rules are `create_engine::train_controls`'s and the railway's
//! (`Railway::control`). The client half sees a use click aimed at a carriage it knows
//! (`ContraptionHandlerClient`) and sends it; while its player controls a train it captures the
//! movement bindings and sends their physical state as Create's
//! `ControlsHandler` does, and draws Create's `TrainHUD` (speed, throttle set by the wheel, the
//! prompt box, the direction arrow). The server half gives players a carriage's controls
//! (`ControlsInteractionBehaviour`), keeps their keys alive (`ControlsServerHandler`) and
//! drives the train by them. Nothing runs without a controlling player's word or a click
//! waiting: each hook's miss is one emptiness check. Carriage seats are `riding`'s.

use super::super::contraptions::controller::{movement_buttons, sync_movement_capture};
use super::super::net;
use super::super::server::ServerLevel;
use super::super::states;
use super::super::subsystem::Subsystem;
use super::super::world::with_world;
use super::client;
use crate::platform::text::TextStyle;
use crate::platform::{
    BlockState, ClientHost, Flow, Hand, Host, InteractionKey, InteractionKeyMappingTriggeredEvent,
    MouseScrollingEvent, PlayerRef, RenderGuiPostEvent, ServerHost, Text,
};
use create_engine::Block;
use create_engine::train_controls::{
    self as tc, Driver, Driving, Frame, Inputs, Prompt, Target, ToClient, ToServer,
};
use create_engine::train_hud::{self as th, Hud};
use std::cell::{Cell, RefCell};

pub struct TrainControls;

pub(crate) fn is_driving() -> bool {
    DRIVING.get()
}

/// A carriage's controls held (`AbstractContraptionEntity.controllingPlayer`): by whom, whether
/// they face the train's back, what `control` keeps between ticks, and the ticks to the
/// holder's next HUD word (`hudPacketCooldown`).
#[derive(Clone, Copy, Debug)]
struct Controlling {
    dim: usize,
    at: Target,
    player: u128,
    inverted: bool,
    driving: Driving,
    hud: u8,
}

thread_local! {
    /// The client's hold on a carriage's controls, and whether it has one (the key hooks', the
    /// client tick's, the HUD's and the wheel's one test); its HUD (`TrainHUD`) and the HUD's
    /// prompt (`currentPrompt`, with `currentPromptShadow`).
    static DRIVER: RefCell<Driver> = RefCell::new(Driver::default());
    static DRIVING: Cell<bool> = const { Cell::new(false) };
    static HUD: RefCell<Hud> = RefCell::new(Hud::default());
    static PROMPT: RefCell<Option<(Text, bool)>> = const { RefCell::new(None) };
    /// The server's: every player's keys by level, and the controls held.
    static INPUTS: RefCell<Vec<(usize, Inputs)>> = const { RefCell::new(Vec::new()) };
    static CONTROLLING: RefCell<Vec<Controlling>> = const { RefCell::new(Vec::new()) };
}

/// The players holding train `train`'s controls, in whichever level (`getControllingPlayer`).
pub(crate) fn drivers(train: u32) -> Vec<u128> {
    CONTROLLING.with_borrow(|c| {
        c.iter()
            .filter(|c| c.at.train == train)
            .map(|c| c.player)
            .collect()
    })
}

/// The player holding the controls of carriage `car` of `train` (`getControllingPlayer`).
pub(super) fn driver_of(train: u32, car: usize) -> Option<u128> {
    CONTROLLING.with_borrow(|c| {
        c.iter()
            .find(|c| c.at.train == train && usize::from(c.at.car) == car)
            .map(|c| c.player)
    })
}

impl Subsystem for TrainControls {
    fn world_closed(&self) {
        INPUTS.with_borrow_mut(Vec::clear);
        CONTROLLING.with_borrow_mut(Vec::clear);
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == super::horn::CHANNEL {
            super::horn::from_client(host, player, data);
            return true;
        }
        if channel != tc::CHANNEL {
            return false;
        }
        net_from_client(host, player, data);
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel == super::horn::CHANNEL {
            super::horn::from_server(data);
            return true;
        }
        if channel != tc::CHANNEL {
            return false;
        }
        net_from_server(host, data);
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        client_tick(host);
        super::horn::client_tick(host);
    }

    fn client_reset(&self) {
        DRIVER.with_borrow_mut(|d| *d = Driver::default());
        DRIVING.set(false);
        HUD.with_borrow_mut(|h| *h = Hud::default());
        PROMPT.with_borrow_mut(|p| *p = None);
        super::horn::reset();
    }

    fn interaction_key(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        interaction(host, event)
    }

    fn mouse_scrolling(&self, _host: &mut dyn ClientHost, event: &mut MouseScrollingEvent) -> Flow {
        // `TrainHUD.onScroll`: while controlling, the wheel sets the train's throttle (a notch
        // is 1/18) and nothing else hears it.
        let steps = event.scroll[1] as f32;
        if !DRIVING.get() || steps == 0.0 {
            return Flow::Continue;
        }
        HUD.with_borrow_mut(|h| h.scroll(steps));
        Flow::Cancel
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        hud(host, event);
    }
}

// ---------------------------------------------------------------------------------------------
// Client

/// A component in colour `rgb`.
fn colored(text: impl Into<String>, rgb: u32) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(format!("#{:06X}", rgb & 0xFF_FF_FF));
    Text::literal(text).with_style(style)
}

/// `ContraptionHandlerClient.rightClickingOnContraptionsGetsHandledLocally`: a use click by a
/// player who isn't a spectator, along their look as far as their reach or the block the
/// crosshair is on, that hits a carriage's block is the carriage's, as `contraptions::draw`
/// handles one on any moving structure. Nothing is looked at without trains known.
fn interaction(host: &mut dyn ClientHost, event: &mut InteractionKeyMappingTriggeredEvent) -> Flow {
    if event.key != InteractionKey::Use
        || event.hand != Hand::Main
        || event.cancelled
        || !client::knows_trains()
    {
        return Flow::Continue;
    }
    let Some((_, eye, target)) = crate::glue::contraptions::draw::ray_inputs(&*host) else {
        return Flow::Continue;
    };
    // The eye is the last frame's, as what the player aimed at.
    let partial = host.camera().map_or(1.0, |c| c.partial_tick);
    let Some((at, _)) = client::carriage_hit(&*host, eye, target, partial) else {
        return Flow::Continue;
    };
    let blocks = client::carriage_states(at.train, usize::from(at.car));
    crate::glue::contraptions::draw::use_carriage(host, event, at, blocks)
}

/// A click on a carriage's block goes to the server.
pub(crate) fn send_click(host: &mut dyn ClientHost, target: Target, unheard: bool) {
    send_server(host, vec![ToServer::Click { target, unheard }]);
}

fn send_server(host: &mut dyn ClientHost, packets: Vec<ToServer>) {
    for p in packets {
        net::send_to_server(host, tc::CHANNEL, &p.encode());
    }
}

/// The server's word: this player controls a carriage's controls now, or no more
/// (`ControlsStopControllingPacket`: the keys held are released to the server).
fn net_from_server(host: &mut dyn ClientHost, data: &[u8]) {
    let message = ToClient::decode(data);
    if matches!(message, Some(ToClient::Start(_) | ToClient::Stop)) {
        HUD.with_borrow_mut(|h| *h = Hud::default());
        PROMPT.with_borrow_mut(|p| *p = None);
    }
    let line = match &message {
        Some(ToClient::Prompt(p)) => prompt_text(&*host, p),
        _ => None,
    };
    if let Some(line) = line {
        PROMPT.with_borrow_mut(|c| *c = Some(line));
        HUD.with_borrow_mut(Hud::prompted);
    }
    let packets = DRIVER.with_borrow_mut(|d| match message {
        Some(ToClient::Start(at)) => {
            d.start(at);
            Vec::new()
        }
        Some(ToClient::Stop) => d.stop(),
        Some(ToClient::Hud { speed, throttle }) => {
            HUD.with_borrow_mut(|h| {
                h.speed = speed;
                h.throttle = throttle;
            });
            Vec::new()
        }
        Some(ToClient::Prompt(_)) | None => Vec::new(),
    });
    send_server(host, packets);
    let driving = DRIVER.with_borrow(|d| d.controls.is_some());
    if DRIVING.replace(driving) != driving {
        sync_movement_capture(host);
    }
}

/// A prompt as the HUD shows it (`TrainPromptPacket`'s component), with whether it has a
/// shadow (an approach's progress).
fn prompt_text(host: &dyn ClientHost, p: &Prompt) -> Option<(Text, bool)> {
    let station = |key: &str, name: &str| Text::translate(key, vec![colored(name, 0x70_46_30)]);
    Some(match p {
        Prompt::None | Prompt::Clear => return None,
        Prompt::Arrived(name) => (station("create.train.arrived_at", name), false),
        Prompt::Departing(name) => (station("create.train.departing_from", name), false),
        Prompt::Approach(name) => {
            // `Component.keybind("key.jump")`: the key the player bound.
            let key = crate::glue::keys::label(host, "key.jump")
                .unwrap_or_else(|| Text::translate("key.keyboard.space", Vec::new()));
            let line = Text::translate(
                "create.contraption.controls.approach_station",
                vec![key, Text::literal(name.as_str())],
            );
            (line, false)
        }
        Prompt::Progress(progress) => {
            let (mixed, rest) = tc::progress_colors(*progress);
            let gone = "|".repeat(usize::from(30 - (*progress).min(30)));
            let to_go = "|".repeat(usize::from((*progress).min(30)));
            (colored(gone, mixed).append(colored(to_go, rest)), true)
        }
    })
}

/// `ControlsHandler.tick`: the six keys held on the keyboard itself and escape, sent as Create
/// sends them. Nothing runs while not controlling.
fn client_tick(host: &mut dyn ClientHost) {
    if !DRIVING.get() {
        return;
    }
    if host.local_player().is_none() {
        DRIVER.with_borrow_mut(|d| *d = Driver::default());
        DRIVING.set(false);
        return;
    }
    let held = DRIVER.with_borrow(|d| d.controls);
    if !host.playing()
        // `entity.isRemoved()`: this client no longer has the carriage.
        || held.is_some_and(|at| client::carriage_view(at).is_none())
        || host.is_key_down("key.keyboard.escape")
    {
        // With the world still open, release held train keys and stop on the server
        // before handing movement back to the game.
        let packets = DRIVER.with_borrow_mut(|d| d.tick(0, true));
        send_server(host, packets);
        DRIVING.set(false);
        sync_movement_capture(host);
        return;
    }
    let down = movement_buttons(host);
    let mut packets = DRIVER.with_borrow_mut(|d| d.tick(down, false));
    // `TrainHUD.tick`: the bars chase the train, the prompt lives 30 ticks, and a throttle set
    // by the wheel goes to the server until it agrees.
    let width = PROMPT.with_borrow(|p| {
        p.as_ref()
            .map(|(t, _)| host.text_width(t))
            .map(|w| w as f32)
    });
    let throttle = HUD.with_borrow_mut(|h| {
        let send = h.tick(width);
        if !h.prompt_alive() {
            PROMPT.with_borrow_mut(|p| *p = None);
        }
        send
    });
    if let (Some(throttle), Some(target)) = (throttle, DRIVER.with_borrow(|d| d.controls)) {
        packets.push(ToServer::Throttle { target, throttle });
    }
    let controls = DRIVER.with_borrow(|d| d.controls);
    if let Some(target) = controls {
        super::horn::driving_tick(host, target.train);
    }
    send_server(host, packets);
    DRIVING.set(controls.is_some());
    sync_movement_capture(host);
}

/// `TrainHUD.renderOverlay`, only while controlling: the speed and throttle bars over the
/// hotbar and the prompt box above them, from Create's `widgets` texture, at the latest tick's
/// values (no partial tick here), and the direction arrow over its plate.
fn hud(host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
    if !DRIVING.get() || crate::glue::overlay::hud_hidden_or_spectating(host) {
        return;
    }
    let draw = &mut *event.draw;
    let size = draw.size();
    let prompt = PROMPT.with_borrow(Clone::clone);
    let width = prompt
        .as_ref()
        .map(|(t, _)| host.text_width(t))
        .map(|w| w as f32);
    let drawn = HUD.with_borrow(|h| th::layout(h, size, 1.0, width));
    for (src, dst) in &drawn.parts {
        if !draw.sprite(th::TEXTURE, *src, *dst, None) {
            return;
        }
    }
    let driving = DRIVER.with_borrow(|d| d.controls.map(|at| (at, d.pressed)));
    if let Some((at, pressed)) = driving
        && let Some((yaw, heading, state)) = client::carriage_view(at)
        && let Some([player_yaw, _]) = host.local_player().and_then(|p| p.entity().rotation(host))
    {
        let angle = th::arrow_angle(player_yaw, yaw, inverted(host, state, heading), pressed);
        let (src, dst) = th::arrow(size, angle);
        draw.sprite(th::ARROW_TEXTURE, src, dst, None);
    }
    if let (Some([x, y]), Some((text, shadow))) = (drawn.text, prompt) {
        let _ = draw.draw_gui(&mut |canvas| {
            canvas.text(
                &text,
                [x as i32 as f32, y as i32 as f32],
                0xFF00_0000 | th::PROMPT_TEXT,
                shadow,
            )?;
            Ok(())
        });
    }
}

/// Whether the controls' block faces away from the way the train was assembled toward
/// (`control`'s `inverted`: its facing isn't the carriage's `getInitialOrientation`
/// counterclockwise, the assembly direction, which is opposite the train's heading).
fn inverted(host: &dyn Host, state: BlockState, heading: [i32; 2]) -> bool {
    let assembly = match [-heading[0], -heading[1]] {
        [1, _] => "east",
        [-1, _] => "west",
        [_, 1] => "south",
        _ => "north",
    };
    super::property(host, state, "facing").is_none_or(|f| f != assembly)
}

// ---------------------------------------------------------------------------------------------
// Server

/// A carriage's pose in level `dim` (`Carriage`'s entity there): its frame, none
/// while it is not in `dim`.
pub(super) fn frame(dim: usize, train: u32, car: u16) -> Option<Frame> {
    with_world(|w| {
        let r = &w.railway;
        let t = r.trains.iter().find(|t| t.id == train)?;
        let (pivot, front) = t
            .train
            .level_pose(&r.net.graph, usize::from(car), dim, t.heading)?;
        Some(Frame::new(pivot, front, t.heading))
    })
    .flatten()
}

/// The state of a carriage's block.
fn carriage_block(at: Target) -> Option<BlockState> {
    let car = super::carriage_blocks(at.train, usize::from(at.car))?;
    super::car_state(car.iter().find(|(o, _)| *o == at.local)?.1)
}

/// The widest side of the carriage of `at` (`getBoundingBox`'s, for the click's reach).
fn carriage_size(at: Target) -> Option<f64> {
    let car = super::carriage_blocks(at.train, usize::from(at.car))?;
    let side = |k: usize| {
        let of = || car.iter().map(|(o, _)| o[k]);
        Some(f64::from(of().max()? - of().min()? + 1))
    };
    Some(side(0)?.max(side(1)?).max(side(2)?))
}

/// A server player: their level's index, where they stand, and whether they are a spectator
/// or in creative.
fn server_player(host: &dyn ServerHost, uuid: u128) -> Option<(usize, [f64; 3], bool, bool)> {
    let p = host.player(uuid)?;
    let dimension = p.level(host)?.dimension().id(host).map(str::to_owned)?;
    let dim = super::super::world::level_index(&dimension)?;
    let at = p.entity().position(host)?;
    let (spectator, creative) = super::player_mode(host, p);
    Some((dim, at, spectator, creative))
}

/// Their eyes (`getEyePosition`) and reach (`blockInteractionRange`).
fn eye_and_reach(at: [f64; 3], creative: bool) -> ([f64; 3], f64) {
    (
        [at[0], at[1] + 1.62, at[2]],
        if creative { 5.0 } else { 4.5 },
    )
}

/// A player's message: a click on a carriage is handled at once, as Create's packet is; keys go
/// to the player's controls (`ControlsInputPacket.handle`: a spectator presses nothing; the
/// controls within 16 past their reach), or let them go.
fn net_from_client(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(message) = ToServer::decode(data) else {
        return;
    };
    let uuid = player.uuid();
    let Some((dim, at, spectator, creative)) = server_player(&*host, uuid) else {
        return;
    };
    match message {
        ToServer::Click { target, unheard } => {
            let level = player
                .level(&*host)
                .and_then(|l| l.dimension().id(&*host).map(str::to_owned));
            if let Some(mut lv) = level.as_deref().and_then(|id| ServerLevel::new(host, id)) {
                click(&mut lv, player, target, unheard);
            }
        }
        ToServer::Input { target, stop, .. } if stop => stop_controlling(host, target),
        // `TrainHUDUpdatePacket.Serverbound.handle`: the train's throttle.
        ToServer::Throttle { target, throttle } => {
            with_world(|w| {
                let r = &mut w.railway;
                if let Some(t) = r.trains.iter_mut().find(|t| t.id == target.train) {
                    t.train.throttle = f64::from(throttle);
                }
            });
        }
        ToServer::Input {
            target,
            keys,
            press,
            ..
        } => {
            if spectator && press {
                return;
            }
            let (eye, reach) = eye_and_reach(at, creative);
            if !frame(dim, target.train, target.car)
                .is_some_and(|f| f.within(target.local, eye, reach, tc::INPUT_RANGE))
            {
                return;
            }
            INPUTS.with_borrow_mut(|all| {
                let i = match all.iter().position(|(d, _)| *d == dim) {
                    Some(i) => i,
                    None => {
                        all.push((dim, Inputs::default()));
                        all.len() - 1
                    }
                };
                all[i].1.receive(uuid, target, keys, press);
            });
        }
    }
}

fn send_client(host: &mut dyn ServerHost, player: u128, m: ToClient) {
    if let Some(p) = host.player(player) {
        net::send_to_player(host, p, tc::CHANNEL, &m.encode());
    }
}

/// `AbstractContraptionEntity.stopControlling`: the carriage's controlling player is told
/// (`ControlsStopControllingPacket`) and it has none.
fn stop_controlling(host: &mut dyn ServerHost, at: Target) {
    let gone = CONTROLLING.with_borrow_mut(|c| {
        let i = c
            .iter()
            .position(|c| c.at.train == at.train && c.at.car == at.car)?;
        Some(c.remove(i).player)
    });
    if let Some(player) = gone {
        send_client(host, player, ToClient::Stop);
        if let Some(p) = host.player(player) {
            let line = Text::translate("create.contraption.controls.stop_controlling", Vec::new());
            super::action_bar(host, p, line);
        }
    }
}

/// `ControlsInteractionBehaviour.handlePlayerInteraction`: not with a wrench; whoever holds
/// the carriage's controls lets go (a second click of the same player only does that); else
/// the player takes them (`startControlling`: the train on the graph) and is
/// told.
fn use_controls(
    host: &mut dyn ServerHost,
    dim: usize,
    player: u128,
    at: Target,
    state: BlockState,
) {
    let holder = CONTROLLING.with_borrow(|c| {
        c.iter()
            .find(|c| c.at.train == at.train && c.at.car == at.car)
            .map(|c| c.player)
    });
    if let Some(holder) = holder {
        stop_controlling(host, at);
        if holder == player {
            return;
        }
    }
    let Some((heading, name)) = with_world(|w| {
        let r = &mut w.railway;
        let t = r.trains.iter().find(|t| t.id == at.train)?;
        let found = (t.heading, t.name.clone());
        r.start_controlling(at.train).then_some(found)
    })
    .flatten() else {
        return;
    };
    let inverted = inverted(&*host, state, heading);
    CONTROLLING.with_borrow_mut(|c| {
        c.push(Controlling {
            dim,
            at,
            player,
            inverted,
            driving: Driving::default(),
            hud: 0,
        })
    });
    send_client(host, player, ToClient::Start(at));
    if let Some(p) = host.player(player) {
        let name = super::status::train_name(&name);
        let line = Text::translate("create.contraption.controls.start_controlling", vec![name]);
        super::action_bar(host, p, line);
    }
}

/// `ContraptionInteractionPacket.handle` for a carriage's block: the click any moving structure's
/// block takes (`contraptions::actors::click_moving`), with what only a carriage has in
/// [`click_carriage`] and [`wrench_carriage`].
pub(super) fn click(lv: &mut ServerLevel<'_>, player: PlayerRef, at: Target, unheard: bool) {
    use crate::glue::contraptions::{actors, draw};
    let key = super::cargo_key(at.train, usize::from(at.car));
    let press = draw::Press {
        hand: Hand::Main,
        unheard,
    };
    let carriage = actors::Clicked::Carriage { key };
    actors::click_moving(lv, player, press, carriage, at.local, None);
}

/// The block at offset `local` of the carriage kept under `key`.
fn target(key: [i32; 3], local: [i32; 3]) -> Option<Target> {
    let (train, car) = super::carriage_of(key)?;
    let car = u16::try_from(car).ok()?;
    Some(Target { train, car, local })
}

/// `ContraptionInteractionPacket.handle`'s reach for the carriage kept under `key`: the player's,
/// 10 and the carriage's widest side (Create takes 3 off without a line of sight; not here).
pub(crate) fn in_carriage_reach(lv: &ServerLevel<'_>, player: PlayerRef, key: [i32; 3]) -> bool {
    let Some(at) = target(key, [0; 3]) else {
        return false;
    };
    let (Some((_, pos, _, creative)), Some(size), Some(f)) = (
        server_player(&*lv.host, player.uuid()),
        carriage_size(at),
        frame(lv.dim, at.train, at.car),
    ) else {
        return false;
    };
    let reach = eye_and_reach(pos, creative).1 + 10.0 + size;
    let d2: f64 = (0..3).map(|i| (f.pivot[i] - pos[i]).powi(2)).sum();
    d2 <= reach * reach
}

/// A click on the block `state` at `local` of the carriage kept under `key`, where only a train has
/// an answer: a burner that conducts (a wrench is an item in hand like any other), its controls
/// (not with a wrench) or a seat to sit on (nor there). None for any other block, else whether
/// the player swings.
pub(crate) fn click_carriage(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    key: [i32; 3],
    local: [i32; 3],
    state: BlockState,
    wrench: bool,
) -> Option<bool> {
    let at = target(key, local)?;
    let dim = lv.dim;
    let host = &mut *lv.host;
    if let Some(taken) = super::conductor::click_block(host, player, at, state) {
        return Some(taken);
    }
    if wrench {
        return None;
    }
    if state.block() == states::key(Block::Controls) {
        use_controls(host, dim, player.uuid(), at, state);
        return Some(false);
    }
    if super::riding::is_seat(&*host, state) {
        return Some(super::riding::click(lv, player, at));
    }
    None
}

/// `handleSpecialInteractions`: a wrench on a block of the carriage kept under `key` that has no use
/// for it picks the train to move (`carriageWrenched`), from that block (`relocatingOrigin`).
pub(crate) fn wrench_carriage(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    key: [i32; 3],
    local: [i32; 3],
) {
    let Some(at) = target(key, local) else {
        return;
    };
    let Some(f) = frame(lv.dim, at.train, at.car) else {
        return;
    };
    let middle = local.map(|v| f64::from(v) + 0.5);
    let origin = f.to_world(middle).map(|v| v.floor() + 0.5);
    super::relocate::wrenched(&mut *lv.host, player, at.train, origin);
}

/// What the train tells its driver: the HUD's prompt (`TrainPromptPacket`), or the approach
/// prompt taken away from the action bar (`cleanUpApproachStationMessage`).
fn prompt(host: &mut dyn ServerHost, player: u128, p: Prompt) {
    match p {
        Prompt::None => {}
        Prompt::Clear => {
            if let Some(pl) = host.player(player) {
                super::action_bar(host, pl, Text::literal(""));
            }
        }
        p => send_client(host, player, ToClient::Prompt(p)),
    }
}

/// `CarriageContraptionEntity.control`'s `TrainHUDUpdatePacket.Clientbound`: every 5 ticks,
/// each player holding a carriage's controls is told its train's speed (as a share of the top
/// speed by hand) and throttle. Create sends it while keys are held, its clients running the
/// trains between; here it goes while the controls are held. Nothing without controls held.
pub fn after_trains(lv: &mut ServerLevel<'_>) {
    if CONTROLLING.with_borrow(Vec::is_empty) {
        return;
    }
    let dim = lv.dim;
    let due: Vec<(u128, u32)> = CONTROLLING.with_borrow_mut(|c| {
        c.iter_mut()
            .filter(|c| c.dim == dim)
            .filter_map(|c| {
                if c.hud > 0 {
                    c.hud -= 1;
                    return None;
                }
                c.hud = th::PACKET_COOLDOWN;
                Some((c.player, c.at.train))
            })
            .collect()
    });
    for (player, train) in due {
        let Some((speed, throttle)) = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            let pace = t.train.pace();
            let top = pace.top * pace.manual;
            let speed = (t.train.speed.abs() / top) as f32;
            Some((speed, t.train.throttle as f32))
        })
        .flatten() else {
            continue;
        };
        send_client(lv.host, player, ToClient::Hud { speed, throttle });
    }
}

/// Controls whose holder can no longer use them are let go: the player left the game or the level,
/// is out of reach, or the carriage is gone. Create asks this of every keep-alive
/// (`CarriageContraptionEntity.control`), but its server hears none from more than 16 blocks past
/// the player's reach, and its client lets go once the entity is removed (`ControlsHandler.tick`).
/// Asked in the overworld's turn, for every level.
fn let_go_gone(lv: &mut ServerLevel<'_>) {
    if lv.dimension != "minecraft:overworld" || CONTROLLING.with_borrow(Vec::is_empty) {
        return;
    }
    let held = CONTROLLING.with_borrow(Clone::clone);
    for c in held {
        let near = server_player(&*lv.host, c.player).is_some_and(|(dim, pos, _, creative)| {
            let (eye, reach) = eye_and_reach(pos, creative);
            dim == c.dim
                && frame(dim, c.at.train, c.at.car)
                    .is_some_and(|f| f.within(c.at.local, eye, reach, tc::CONTROL_RANGE))
        });
        if !near {
            stop_controlling(lv.host, c.at);
        }
    }
}

/// Before the trains move in a server level's tick, `ControlsServerHandler.tick`: each player's
/// keys count down; a player gone lets go; else the train is driven by the keys still held
/// (`control`), and the controls are let go when it says so (a spectator, out of reach (8 past
/// theirs), sneak held, the train gone); keys all released end the word, and the train runs on
/// by itself. Nothing without keys.
pub fn before_trains(lv: &mut ServerLevel<'_>) {
    let_go_gone(lv);
    let dim = lv.dim;
    let Some(mut inputs) = INPUTS.with_borrow_mut(|all| {
        let i = all.iter().position(|(d, _)| *d == dim)?;
        Some(all.swap_remove(i).1)
    }) else {
        return;
    };
    inputs.count_down();
    let mut let_go = Vec::new();
    for (player, ctx) in &inputs.players {
        let at = ctx.controls;
        let Some((_, pos, spectator, creative)) =
            server_player(&*lv.host, *player).filter(|p| p.0 == dim)
        else {
            stop_controlling(lv.host, at);
            let_go.push(*player);
            continue;
        };
        let held = ctx.held();
        let (eye, reach) = eye_and_reach(pos, creative);
        let in_reach = frame(dim, at.train, at.car)
            .is_some_and(|f| f.within(at.local, eye, reach, tc::CONTROL_RANGE));
        // Its facing and what `control` kept: the holder's, else read again (Create drives by
        // keys that outlive the hold, from the block's state each tick).
        let kept = CONTROLLING.with_borrow(|c| {
            c.iter()
                .find(|c| c.at == at)
                .map(|c| (c.inverted, c.driving))
        });
        let (inverted, mut driving) = match kept {
            Some(k) => k,
            None => {
                let heading = with_world(|w| {
                    let r = &w.railway;
                    r.trains
                        .iter()
                        .find(|t| t.id == at.train)
                        .map(|t| t.heading)
                })
                .flatten();
                let facing = carriage_block(at)
                    .zip(heading)
                    .is_some_and(|(s, h)| inverted(&*lv.host, s, h));
                (facing, Driving::default())
            }
        };
        let result = if spectator || !in_reach || held & (1 << tc::SNEAK) != 0 {
            None
        } else {
            with_world(|w| {
                w.railway
                    .control(at.train, usize::from(at.car), held, inverted, &mut driving)
            })
            .flatten()
        };
        CONTROLLING.with_borrow_mut(|c| {
            if let Some(c) = c.iter_mut().find(|c| c.at == at) {
                c.driving = driving;
            }
        });
        match result {
            Some(p) => prompt(lv.host, *player, p),
            None => stop_controlling(lv.host, at),
        }
    }
    let before: Vec<u32> = inputs
        .players
        .iter()
        .map(|(_, c)| c.controls.train)
        .collect();
    inputs.players.retain(|(p, _)| !let_go.contains(p));
    inputs.drop_released();
    for train in before {
        if !inputs
            .players
            .iter()
            .any(|(_, c)| c.controls.train == train)
        {
            with_world(|w| w.railway.release(train));
        }
    }
    if !inputs.is_empty() {
        INPUTS.with_borrow_mut(|all| all.push((dim, inputs)));
    }
}

/// The controls this client holds on carriage `car` of train `train`
/// (`ControlsHandler.getControlsPos`): their block in the carriage and the keys held
/// (`currentlyPressed`, a bit per control).
pub fn driving(train: u32, car: usize) -> Option<([i32; 3], u8)> {
    DRIVER.with_borrow(|d| {
        let t = d
            .controls
            .filter(|t| t.train == train && usize::from(t.car) == car)?;
        Some((t.local, d.pressed))
    })
}

/// `ControlsMovementBehaviour.stopMoving`: train `train` was taken apart; its controls are let
/// go.
pub fn disassembled(lv: &mut ServerLevel<'_>, train: u32) {
    let held: Vec<Target> = CONTROLLING.with_borrow(|c| {
        c.iter()
            .filter(|c| c.at.train == train)
            .map(|c| c.at)
            .collect()
    });
    for at in held {
        stop_controlling(lv.host, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::__private::game::{BackendRefOf, ClientBackendMutRefOf};
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::wire::Reader;

    /// `Carriage`'s collision asks the carriage that hits who drives it (`getControllingPlayer`).
    #[test]
    fn a_carriage_s_driver_holds_its_own_controls() {
        let held = |car, player| Controlling {
            dim: 0,
            at: Target {
                train: 7,
                car,
                local: [0; 3],
            },
            player,
            inverted: false,
            driving: Driving::default(),
            hud: 0,
        };
        CONTROLLING.with_borrow_mut(|c| *c = vec![held(0, 1), held(2, 2)]);
        assert_eq!(
            [0, 1, 2].map(|car| driver_of(7, car)),
            [Some(1), None, Some(2)]
        );
        assert_eq!(driver_of(8, 0), None);
        CONTROLLING.with_borrow_mut(Vec::clear);
    }
    use crate::platform::{
        BackendRef, ClientBackendMutRef, ClientModifiers, MappingError, ModKeyMappingRef,
        ModKeyRefusal, PayloadAccepted, PayloadBytes, PayloadId, PayloadSendError, Text,
        VanillaKeyMappingRef,
    };
    use create_engine::trains::Manual;

    const NAMES: [&str; 6] = [
        "key.forward",
        "key.back",
        "key.left",
        "key.right",
        "key.jump",
        "key.sneak",
    ];

    fn name(mapping: VanillaKeyMappingRef) -> &'static str {
        NAMES[crate::platform::__private::vanilla_key_mapping_parts(mapping).1]
    }

    const TARGET: Target = Target {
        train: 1,
        car: 2,
        local: [0, 1, 0],
    };

    #[derive(Debug, PartialEq)]
    enum Effect {
        Packet(ToServer),
        Mapping(String, bool),
    }

    #[derive(Default)]
    struct Client {
        player: Option<PlayerRef>,
        playing: bool,
        effects: Vec<Effect>,
    }

    crate::platform::__mod_api_impl_host_areas!(Client);
    crate::platform::__mod_api_impl_client_host_areas!(
        Client,
        except(client_input, menus, payloads)
    );
    crate::platform::__mod_api_impl_backend_areas!(Client, except(client_input));
    crate::platform::__mod_api_impl_client_backend_mut_areas!(Client, except(client_input));
    impl Host for Client {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl ClientHost for Client {
        fn client_backend_mut(&mut self) -> Option<ClientBackendMutRef<'_>> {
            Some(ClientBackendMutRef::of(self))
        }
    }
    impl crate::platform::Backend for Client {}
    impl crate::platform::ClientBackendMut for Client {}
    impl ClientInputClientBackend for Client {
        fn vanilla_key_mapping_binding(
            &self,
            _: VanillaKeyMappingRef,
        ) -> Result<&str, MappingError> {
            Err(MappingError::Unavailable)
        }
        fn vanilla_key_mapping_is_down(
            &self,
            _: VanillaKeyMappingRef,
        ) -> Result<bool, MappingError> {
            Err(MappingError::Unavailable)
        }
        fn vanilla_key_mapping_physical_down(
            &self,
            mapping: VanillaKeyMappingRef,
        ) -> Result<bool, MappingError> {
            Ok(matches!(name(mapping), "key.forward" | "key.sneak"))
        }
        fn vanilla_key_mapping_translated_key_message(
            &self,
            _: VanillaKeyMappingRef,
        ) -> Result<Text, MappingError> {
            Err(MappingError::Unavailable)
        }
        fn mod_key_mapping_binding(
            &self,
            _: ModKeyMappingRef,
        ) -> Result<(&str, ClientModifiers), ModKeyRefusal> {
            Err(ModKeyRefusal::Unavailable)
        }
        fn mod_key_mapping_is_down(&self, _: ModKeyMappingRef) -> Result<bool, ModKeyRefusal> {
            Err(ModKeyRefusal::Unavailable)
        }
        fn mod_key_mapping_translated_key_message(
            &self,
            _: ModKeyMappingRef,
        ) -> Result<Text, MappingError> {
            Err(MappingError::Unavailable)
        }
    }
    impl ClientInputClientBackendMut for Client {
        fn vanilla_key_mapping_set_down(
            &mut self,
            mapping: VanillaKeyMappingRef,
            down: bool,
        ) -> Result<(), MappingError> {
            self.effects
                .push(Effect::Mapping(name(mapping).to_owned(), down));
            Ok(())
        }
        fn vanilla_key_mapping_click(
            &mut self,
            _: VanillaKeyMappingRef,
        ) -> Result<(), MappingError> {
            Err(MappingError::Unavailable)
        }
    }
    impl MenusClientHost for Client {
        fn local_player(&self) -> Option<PlayerRef> {
            self.player
        }
    }
    impl ClientInputClientHost for Client {
        fn playing(&self) -> bool {
            self.playing
        }
        fn vanilla_key_mapping(&self, key: &str) -> Result<VanillaKeyMappingRef, MappingError> {
            let slot = NAMES
                .iter()
                .position(|n| *n == key)
                .ok_or(MappingError::Unknown {
                    key: key.to_owned(),
                })?;
            Ok(crate::platform::__private::vanilla_key_mapping_ref(
                std::num::NonZeroU64::MIN,
                slot,
            ))
        }
    }
    impl PayloadsClientHost for Client {
        fn send_payload_to_server(
            &mut self,
            id: &PayloadId,
            bytes: PayloadBytes,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            assert_eq!(id.0, net::PAYLOAD);
            let mut reader = Reader::new(&bytes.0);
            assert_eq!(reader.take::<String>().unwrap(), tc::CHANNEL);
            let len = reader.take_len(1).unwrap();
            let packet = ToServer::decode(reader.take_bytes(len).unwrap()).unwrap();
            assert!(reader.rest().is_empty());
            self.effects.push(Effect::Packet(packet));
            Ok(PayloadAccepted::Queued)
        }
    }

    /// Issue #853: the game forgets a held key when its press is cancelled, so no press may be
    /// kept from it; the driver stays put by the sampled input instead.
    #[test]
    fn held_movement_keys_reach_the_game_but_do_not_move_the_driver() {
        assert!(!include_str!("../../lib.rs").contains("fn key_mapping_pre"));
        let mut host = Client::default();
        let sampled = |host: &Client| {
            let mut input = crate::platform::MovementInput {
                move_vector: [1.0, 1.0],
                ..Default::default()
            };
            input.key_presses.forward = true;
            input.key_presses.jump = true;
            input.key_presses.sneak = true;
            for s in crate::glue::SUBSYSTEMS {
                s.movement_input_update(host, &mut input);
            }
            input
        };
        assert_eq!(sampled(&host).move_vector, [1.0, 1.0]);
        net_from_server(&mut host, &ToClient::Start(TARGET).encode());
        assert_eq!(sampled(&host), crate::platform::MovementInput::default());
        TrainControls.client_reset();
        assert_eq!(sampled(&host).move_vector, [1.0, 1.0]);
    }

    /// Issue #956: a click is done when its message is, as Create's packet does it.
    #[test]
    fn a_click_on_a_carriage_does_not_wait_for_a_tick() {
        use crate::glue::trains::{riding::tests::one_car_train, test_server};
        use crate::glue::world::with_test_world;
        test_server::isolated_assembly(
            "glue::trains::controls::tests::a_click_on_a_carriage_does_not_wait_for_a_tick",
            || {
                const CONTROLS: &str =
                    "create:controls[facing=east,open=false,virtual=false,waterlogged=false]";
                let (mut s, mut world) =
                    test_server::TestServer::with_extra_states(&[], &[(CONTROLS, 0)], |_| {});
                s.join(7);
                s.standing.push((7, [2.5, 65.0, 1.5]));
                let train = one_car_train(&mut world);
                with_test_world(world, || {
                    let controls = super::super::car_of_text(&s, CONTROLS).unwrap();
                    with_world(|w| {
                        w.railway.trains[0].cars[0].push(([0, 1, 0], controls));
                    });
                    let target = Target {
                        train,
                        car: 0,
                        local: [0, 1, 0],
                    };
                    let click = ToServer::Click {
                        target,
                        unheard: false,
                    };
                    let player = s.player(7).unwrap();
                    net_from_client(&mut s, player, &click.encode());
                    let held = CONTROLLING.with_borrow(|c| c.iter().any(|c| c.at == target));
                    assert!(held);
                });
            },
        );
    }

    #[test]
    fn an_item_used_on_a_carriage_sets_its_deployers_and_may_take_the_train() {
        use crate::api::contraptions as api;
        use crate::glue::contraptions::actors;
        use crate::glue::trains::riding::tests::one_car_train;
        use crate::glue::trains::test_server::{DEPLOYER, TestServer, isolated_assembly};
        use crate::glue::trains::{cargo_key, take_railway_unsaved};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        const ITEM: &str = "example:pattern";
        const CONTROLS: &str =
            "create:controls[facing=east,open=false,virtual=false,waterlogged=false]";
        const PANEL: &str = "example:panel";
        const AT: [i32; 3] = [0, 1, 0];
        thread_local! {
            static ANSWER: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
            static PRESSED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
            static SEEN: RefCell<Vec<Option<usize>>> = const { RefCell::new(Vec::new()) };
        }
        fn used(host: &mut dyn ServerHost, q: &api::ContraptionUse<'_>) -> bool {
            let listed = api::actors(host, q.contraption).unwrap();
            assert_eq!(listed.iter().map(|a| a.local).collect::<Vec<_>>(), [AT]);
            if !ANSWER.get() {
                with_world(|w| w.railway.trains.clear());
                assert!(api::actors(host, q.contraption).is_none());
            }
            let set = api::set_deployer_filters(host, q.contraption, &[AT], Some(q.stack));
            SEEN.with_borrow_mut(|s| s.push(set));
            ANSWER.get()
        }
        isolated_assembly(
            "glue::trains::controls::tests::an_item_used_on_a_carriage_sets_its_deployers_and_may_take_the_train",
            || {
                let (mut s, mut world) = TestServer::with_extra_states_and_items(
                    &[(CONTROLS, 0), (PANEL, 0)],
                    &[ITEM],
                    |r| {
                        r.block_key(PANEL);
                        api::register_moving_interaction(r, PANEL, |_, _| {
                            PRESSED.set(PRESSED.get() + 1);
                            true
                        })
                        .unwrap();
                        api::register_contraption_use(r, ITEM, used).unwrap();
                    },
                );
                s.join(7);
                s.standing.push((7, [2.5, 65.0, 1.5]));
                let item = s.stack(ITEM, 1);
                s.act(7, Some(&item));
                let train = one_car_train(&mut world);
                let key = cargo_key(train, 0);
                with_test_world(world, || {
                    crate::glue::world::note_level(TestServer::level(&mut s).level, 0);
                    let states = [(AT, DEPLOYER), ([0, 1, 1], CONTROLS), ([0, 1, 2], PANEL)]
                        .map(|(at, name)| (at, super::super::car_of_text(&s, name).unwrap()));
                    with_world(|w| w.railway.trains[0].cars[0].extend(states));
                    let held = Compound::from([("block".into(), Tag::String("deployer".into()))]);
                    let record = Compound::from([
                        ("pos".into(), Tag::IntArray(AT.to_vec())),
                        ("size".into(), Tag::Int(0)),
                        ("items".into(), Tag::List(Vec::new())),
                        ("held".into(), Tag::Compound(held)),
                    ]);
                    let saved = Tag::List(vec![Tag::Compound(record)]);
                    actors::storage_from_nbt(&TestServer::level(&mut s), key, Some(&saved));
                    let player = s.player(7).unwrap();
                    let click = |s: &mut TestServer, local| {
                        let target = Target {
                            train,
                            car: 0,
                            local,
                        };
                        let click = ToServer::Click {
                            target,
                            unheard: false,
                        };
                        net_from_client(s, player, &click.encode());
                        CONTROLLING.with_borrow(|c| c.iter().any(|c| c.at == target))
                    };
                    take_railway_unsaved();
                    let told = actors::dirty_serial(0, key);
                    // The controls stay untouched when the item takes the click.
                    assert!(!click(&mut s, [0, 1, 1]));
                    assert_eq!(SEEN.take(), [Some(1)]);
                    assert!(take_railway_unsaved(), "saved with the train");
                    assert!(actors::dirty_serial(0, key) > told, "clients are told");
                    let shown = actors::shown_entities(&TestServer::level(&mut s), key);
                    assert_eq!(
                        shown[&AT].get(&crate::glue::logistics::FILTER_SHOWN.into()),
                        Some(&Tag::String(ITEM.into()))
                    );

                    ANSWER.set(false);
                    click(&mut s, [0, 1, 2]);
                    assert_eq!(SEEN.take(), [None]);
                    assert_eq!(PRESSED.get(), 0, "the train is gone");
                });
            },
        );
    }

    /// Issue #975: the blocks a player uses on a carriage answer as on any moving structure, and
    /// what they are now is saved and told to the players.
    #[test]
    fn a_carriage_s_blocks_answer_a_click() {
        use crate::glue::contraptions::actors;
        use crate::glue::processing::stacks;
        use crate::glue::trains::riding::tests::one_car_train;
        use crate::glue::trains::test_server::{DEPLOYER, TestServer, isolated_assembly};
        use crate::glue::trains::{cargo_key, railway, take_railway_unsaved};
        use crate::glue::world::with_test_world;
        use crate::platform::{Compound, Tag};

        const LEVER: [&str; 2] = [
            "minecraft:lever[powered=false]",
            "minecraft:lever[powered=true]",
        ];
        const TRAPDOOR: [&str; 2] = [
            "minecraft:oak_trapdoor[open=false]",
            "minecraft:oak_trapdoor[open=true]",
        ];
        // As a station opened it.
        const DOOR: [[&str; 2]; 2] = [
            [
                "create:train_door[facing=north,half=lower,hinge=left,open=true,powered=false,visible=false]",
                "create:train_door[facing=north,half=upper,hinge=left,open=true,powered=false,visible=false]",
            ],
            [
                "create:train_door[facing=north,half=lower,hinge=left,open=false,powered=false,visible=true]",
                "create:train_door[facing=north,half=upper,hinge=left,open=false,powered=false,visible=true]",
            ],
        ];
        // What a door is between the two properties a click sets.
        const HIDDEN: [&str; 4] = [
            "create:train_door[facing=north,half=lower,hinge=left,open=false,powered=false,visible=false]",
            "create:train_door[facing=north,half=upper,hinge=left,open=false,powered=false,visible=false]",
            "create:train_door[facing=north,half=lower,hinge=left,open=true,powered=false,visible=true]",
            "create:train_door[facing=north,half=upper,hinge=left,open=true,powered=false,visible=true]",
        ];
        const STICK: &str = "minecraft:stick";
        struct Plain;

        #[crate::platform::__subscriptions]
        impl crate::platform::Hooks for Plain {
            fn register(
                &self,
                r: &mut dyn crate::platform::Registrar,
                _: &crate::platform::RegistrationContext,
            ) {
                r.block_key("minecraft:lever");
                r.block_key("minecraft:oak_trapdoor");
            }
        }
        isolated_assembly(
            "glue::trains::controls::tests::a_carriage_s_blocks_answer_a_click",
            || {
                let (mut s, mut world) = TestServer::with_create_and_addon(
                    &[
                        (LEVER[0], 0),
                        (LEVER[1], 1),
                        (TRAPDOOR[0], 0),
                        (TRAPDOOR[1], 1),
                        (DOOR[0][0], 0),
                        (DOOR[0][1], 1),
                        (DOOR[1][0], 2),
                        (DOOR[1][1], 3),
                        (HIDDEN[0], 4),
                        (HIDDEN[1], 5),
                        (HIDDEN[2], 6),
                        (HIDDEN[3], 7),
                    ],
                    &[STICK],
                    Some(crate::platform::ModEntry::new("plain", Box::new(Plain))),
                );
                s.tag_block("minecraft:wooden_trapdoors", "minecraft:oak_trapdoor");
                s.tag_block("minecraft:wooden_doors", "create:train_door");
                s.join(7);
                s.online = vec![7];
                s.standing.push((7, [2.5, 65.0, 1.5]));
                let train = one_car_train(&mut world);
                let key = cargo_key(train, 0);
                with_test_world(world, || {
                    crate::glue::world::note_level(TestServer::level(&mut s).level, 0);
                    let at = |z| [0, 1, z];
                    let upper = [0, 2, 3];
                    let blocks = [
                        (at(0), LEVER[0]),
                        (at(1), TRAPDOOR[0]),
                        (at(2), DEPLOYER),
                        (at(3), DOOR[0][0]),
                        (upper, DOOR[0][1]),
                    ]
                    .map(|(at, name)| (at, super::super::car_of_text(&s, name).unwrap()));
                    with_world(|w| {
                        let r = &mut w.railway;
                        r.trains[0].cars[0].extend(blocks);
                        r.trains[0].train.manage(&r.net.graph);
                    });
                    let player = s.player(7).unwrap();
                    let use_on = |s: &mut TestServer, local| {
                        s.sent.clear();
                        take_railway_unsaved();
                        let target = Target {
                            train,
                            car: 0,
                            local,
                        };
                        let unheard = true;
                        net_from_client(s, player, &ToServer::Click { target, unheard }.encode());
                    };
                    let now = |local: [i32; 3]| {
                        let blocks = super::super::carriage_blocks(train, 0).unwrap();
                        blocks.iter().find(|b| b.0 == local).unwrap().1
                    };
                    for (local, [off, on]) in [(at(0), LEVER), (at(1), TRAPDOOR)] {
                        for want in [on, off] {
                            let want = super::super::car_of_text(&s, want).unwrap();
                            use_on(&mut s, local);
                            assert_eq!(now(local), want);
                            assert!(take_railway_unsaved(), "saved with the train");
                            let told = |(to, channel, d): &(u128, String, Vec<u8>)| {
                                *to == 7
                                    && channel == railway::BLOCKS_CHANNEL
                                    && railway::Changed::decode(d).unwrap().blocks
                                        == [(local, want)]
                            };
                            assert!(s.sent.iter().any(told), "the players are told");
                        }
                    }

                    // One that is closed but not visible lets players through.
                    for want in [DOOR[1], DOOR[0]] {
                        use_on(&mut s, at(3));
                        for (local, want) in [(at(3), want[0]), (upper, want[1])] {
                            assert_eq!(now(local), super::super::car_of_text(&s, want).unwrap());
                        }
                    }

                    // A deployer swaps with the hand, and shows it.
                    let deployer = (at(2), create_engine::deployer::Deployer::default());
                    let held = Compound::from([
                        ("block".into(), Tag::String("deployer".into())),
                        (
                            "deployer".into(),
                            crate::glue::processing::deployers_to_nbt(&[deployer]),
                        ),
                    ]);
                    let record = Compound::from([
                        ("pos".into(), Tag::IntArray(at(2).to_vec())),
                        ("size".into(), Tag::Int(0)),
                        ("items".into(), Tag::List(Vec::new())),
                        ("held".into(), Tag::Compound(held)),
                    ]);
                    let saved = Tag::List(vec![Tag::Compound(record)]);
                    actors::storage_from_nbt(&TestServer::level(&mut s), key, Some(&saved));
                    let stick = s.stack(STICK, 5);
                    s.act(7, Some(&stick));
                    let hand = |s: &TestServer| {
                        crate::glue::items::held(s, player, Hand::Main)
                            .map(|i| (stacks::id(s, &i), i.count()))
                    };
                    let shown = actors::dirty_serial(0, key);
                    use_on(&mut s, at(2));
                    assert_eq!(hand(&s), None);
                    assert!(take_railway_unsaved(), "saved with the train");
                    assert!(actors::dirty_serial(0, key) > shown, "clients are told");
                    use_on(&mut s, at(2));
                    assert_eq!(hand(&s), Some((STICK.into(), 5)));

                    s.spectators.push(player.entity());
                    let before = now(at(0));
                    use_on(&mut s, at(0));
                    assert_eq!(now(at(0)), before, "a spectator changes nothing");
                });
            },
        );
    }

    /// Issue #975: contraption controls on a carriage turn off what it carries, a door's kind on
    /// every carriage (`ContraptionControlsMovingInteraction`).
    #[test]
    fn contraption_controls_switch_their_carriage_and_doors_the_whole_train() {
        use crate::glue::trains::riding::tests::one_car_train;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::trains::{cargo, cargo_key, take_railway_unsaved};
        use crate::glue::world::with_test_world;
        use create_engine::actors::{Carried, Controls};
        use create_engine::filter::Filter;

        const CONTROLS: &str =
            "create:contraption_controls[facing=north,open=false,virtual=false,waterlogged=false]";
        const DOOR: &str = "create:train_door";
        const DRILL: &str = "create:mechanical_drill[facing=north,waterlogged=false]";
        isolated_assembly(
            "glue::trains::controls::tests::contraption_controls_switch_their_carriage_and_doors_the_whole_train",
            || {
                let (mut s, mut world) = TestServer::with_create(
                    &[(CONTROLS, 0), (DRILL, 0)],
                    &[DOOR, "create:mechanical_drill"],
                );
                s.tag_item("minecraft:doors", DOOR);
                s.join(7);
                s.standing.push((7, [2.5, 65.0, 1.5]));
                let train = one_car_train(&mut world);
                with_test_world(world, || {
                    crate::glue::world::note_level(TestServer::level(&mut s).level, 0);
                    let at = |z| [0, 1, z];
                    let blocks = [(at(0), CONTROLS), (at(1), CONTROLS), (at(2), DRILL)]
                        .map(|(at, name)| (at, super::super::car_of_text(&s, name).unwrap()));
                    with_world(|w| {
                        let cars = &mut w.railway.trains[0].cars;
                        cars[0].extend(blocks);
                        cars.push(vec![blocks[2]]);
                    });
                    let filter = |item: &str| Some(Filter::item(item));
                    let set = |item: &str| Controls {
                        filter: filter(item),
                        disabled: false,
                        powered: false,
                    };
                    let of = |car| cargo_key(train, car);
                    cargo::keep_extras(
                        of(0),
                        Carried {
                            controls: vec![
                                (at(0), set("create:mechanical_drill")),
                                (at(1), set(DOOR)),
                            ],
                            ..Carried::default()
                        },
                    );
                    let player = s.player(7).unwrap();
                    let mut press = |local| {
                        take_railway_unsaved();
                        let target = Target {
                            train,
                            car: 0,
                            local,
                        };
                        let unheard = true;
                        let click = ToServer::Click { target, unheard };
                        net_from_client(&mut s, player, &click.encode());
                        assert!(take_railway_unsaved(), "saved with the train");
                        [0, 1].map(|car| cargo::disabled(of(car)))
                    };
                    let drill = filter("create:mechanical_drill");
                    let door = filter(DOOR);
                    assert_eq!(press(at(0)), [vec![drill.clone()], vec![]]);
                    assert_eq!(
                        press(at(1)),
                        [vec![drill, door.clone()], vec![door.clone()]]
                    );
                    assert!(cargo::is_disabled(of(1), DOOR));
                    assert_eq!(press(at(0)), [vec![door.clone()], vec![door]]);
                    assert_eq!(press(at(1)), [vec![], vec![]]);
                });
            },
        );
    }

    #[test]
    fn opening_a_screen_releases_then_stops_before_restoring_input_but_logout_is_silent() {
        let mut fixture = FakeHost::new();
        fixture.join(1, 1);
        let player = fixture.player(1).unwrap();
        // The last one plays on, its client without the carriage.
        for (keep_player, playing) in [(true, false), (false, false), (true, true)] {
            let mut host = Client {
                player: keep_player.then_some(player),
                playing,
                ..Client::default()
            };
            net_from_server(&mut host, &ToClient::Start(TARGET).encode());
            DRIVER.with_borrow_mut(|d| d.pressed = 1);
            host.effects.clear();
            client_tick(&mut host);
            assert!(!is_driving());
            assert!(DRIVER.with_borrow(|d| d.controls.is_none()));
            if keep_player {
                let (packets, restored) = host.effects.split_at(2);
                assert_eq!(
                    packets,
                    [
                        Effect::Packet(ToServer::Input {
                            target: TARGET,
                            keys: 1,
                            press: false,
                            stop: false
                        }),
                        Effect::Packet(ToServer::Input {
                            target: TARGET,
                            keys: 0,
                            press: false,
                            stop: true
                        }),
                    ]
                );
                let expected = [
                    ("key.forward", true),
                    ("key.back", false),
                    ("key.left", false),
                    ("key.right", false),
                    ("key.jump", false),
                    ("key.sneak", true),
                ];
                assert_eq!(restored.len(), expected.len());
                for (key, down) in expected {
                    assert!(
                        restored.contains(&Effect::Mapping(key.into(), down)),
                        "expected {key}={down} in {restored:?}",
                    );
                }
            } else {
                assert!(host.effects.is_empty());
            }
        }
    }

    /// `ControlsServerHandler.tick`, `player == null`: a train whose driver left the game with a
    /// key held slows down.
    #[test]
    fn a_train_slows_once_its_driver_left_the_game() {
        use super::super::railway_data::tests::straight;
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        isolated_assembly(
            "glue::trains::controls::tests::a_train_slows_once_its_driver_left_the_game",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let train = straight(0.5);
                    let manual = Manual {
                        throttle: 1.0,
                        ..Default::default()
                    };
                    with_world(|w| w.railway.drive(train, manual)).unwrap();
                    let mut inputs = Inputs::default();
                    inputs.receive(7, Target { train, ..TARGET }, 1 << tc::FORWARD, true);
                    INPUTS.with_borrow_mut(|all| all.push((0, inputs)));
                    before_trains(&mut TestServer::level(&mut s));
                    let held = with_world(|w| w.railway.trains[0].train.manual).unwrap();
                    assert_eq!(held, None);
                });
            },
        );
    }

    /// Issue #944: who can no longer use the controls is told so, without a key held.
    #[test]
    fn controls_are_let_go_by_a_holder_who_left() {
        use super::super::riding::tests::one_car_train;
        use super::super::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        isolated_assembly(
            "glue::trains::controls::tests::controls_are_let_go_by_a_holder_who_left",
            || {
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                s.join(7);
                s.standing.push((7, [2.5, 65.0, 1.5]));
                let train = one_car_train(&mut world);
                let at = Target {
                    train,
                    car: 0,
                    local: [0, 1, 1],
                };
                with_test_world(world, || {
                    crate::glue::world::note_level(TestServer::level(&mut s).level, 0);
                    let mut keeps = |change: &mut dyn FnMut(&mut TestServer)| {
                        CONTROLLING.with_borrow_mut(|c| {
                            *c = vec![Controlling {
                                dim: 0,
                                at,
                                player: 7,
                                inverted: false,
                                driving: Driving::default(),
                                hud: 0,
                            }];
                        });
                        s.sent.clear();
                        change(&mut s);
                        before_trains(&mut TestServer::level(&mut s));
                        let kept = CONTROLLING.with_borrow(|c| !c.is_empty());
                        let told = (s.sent.iter()).any(|(p, _, d)| {
                            *p == 7 && ToClient::decode(d) == Some(ToClient::Stop)
                        });
                        (kept, told)
                    };
                    assert_eq!(keeps(&mut |_| {}), (true, false));
                    assert_eq!(keeps(&mut |s| s.standing[0].1[0] = 12.0), (true, false));
                    for x in [20.0, 60.0, 500.0] {
                        assert_eq!(keeps(&mut |s| s.standing[0].1[0] = x), (false, true));
                    }
                    let gone = &mut |s: &mut TestServer| {
                        s.standing[0].1[0] = 2.5;
                        with_world(|w| w.railway.trains.clear());
                    };
                    assert_eq!(keeps(gone), (false, true));
                    assert_eq!(keeps(&mut |s| s.everyone_leaves()), (false, false));
                });
            },
        );
    }
}
