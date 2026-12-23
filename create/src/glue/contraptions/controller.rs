//! Create's linked controller and lectern controller; the rules are `create_engine::controller`'s.
//! The client half holds the controller's mode: while it is active the movement keys' mappings
//! (`ControlsUtil.getControls`: forward, back, left, right, jump, sneak) are kept from the game,
//! and the client's tick sends the buttons held, as Create's packets, on `create:controller`.
//! The server half resolves buttons to the frequencies on the held controller (in the player's
//! tick, where their hands are) or on the lectern used, and holds them down as transmitters with
//! no block in the level's redstone link networks until released or timed out. Lecterns holding
//! a controller are kept per level and saved with their block entities. Nothing
//! runs without an active controller, a held frequency, a lectern in use or a message waiting.
//!
//! The controller's frequencies are kept on the stack's custom data
//! (`create:linked_controller_items`), and set in its frequency
//! screen (`items::controller_screen`, a blockless menu), opened by a sneaking use.

use super::super::net;
use super::super::persist::mark_pos_unsaved;
use super::super::server::{ServerLevel, update_all};
use super::super::subsystem::Subsystem;
use super::super::world::{level_index, with_world};
use super::{center, create_info, in_click_level, name_props, prop};
use crate::glue::items;
use crate::glue::keys;
use crate::glue::names::Named as _;
use crate::glue::outline::Lines;
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::pipelines::Pose;
use crate::glue::subsystem::CommandCall;
use crate::platform::{
    BlockPart, BlockShapeKind, BlockState, ClientHost, Command, CommandArgumentValue,
    CommandSource, Compound, Flow, Hand, Host, HostSide, HudMode, InteractionKey,
    InteractionKeyMappingTriggeredEvent, InteractionResult, ItemPart, ItemStack, LivingRef,
    MovementInput, OnItemUseFirstEvent, PlayerRef, PlayerTickPostEvent, PrepareRenderBuffersEvent,
    Registrar, RegistrationContext, RenderGuiPostEvent, ServerHost, SoundPlay, SoundSource,
    SpecialModelBakeContext, SpecialModelCollector, SpecialModelContext, SpecialModelFactory,
    SpecialModelGeometry, SpecialModelRenderer, SpecialModelRenderers, SpecialModelStack,
    SpecialModelSubmitOptions, SpecialModelTints, Tag, Text, UseItemEvent, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::controller::{self as ct, Client, Lectern, ToClient, ToServer};
use create_engine::outline::{Corners, Outliner};
use std::cell::{Cell, RefCell};

pub const ITEM: &str = "create:linked_controller";

/// The linked controller's item, for drawing it on lecterns.
static CONTROLLER_KEY: std::sync::OnceLock<crate::platform::ItemKey> = std::sync::OnceLock::new();

/// The key of whether a lectern controller has a user (`hasUser`), in its block entity's data.
const LECTERN_USER: &str = "LecternUser";

/// `LinkedControllerItemRenderer`'s partials: the powered controller and a button.
const POWERED_MODEL: &str = "create:item/linked_controller/powered";
const BUTTON_MODEL: &str = "create:item/linked_controller/button";

/// `LecternControllerRenderer`: the linked controller lying on the lectern's top, turned to its
/// facing and tilted 22° (`renderInLectern`). While someone uses it, it is the powered model
/// with its six buttons; for the local player using it, each button sinks as its key is held
/// (`renderDepression`, `buttons` chasing 0 or 1 at 0.4 a tick).
struct LecternDraw;

#[crate::platform::sunrise_part]
impl BlockPart for LecternDraw {}

#[crate::platform::sunrise_part]
impl crate::platform::BlockEntityPart for LecternDraw {
    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl LecternDraw {
    fn submit(&self, host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
        let Some((Block::LecternController, info)) = super::super::client_state(host, event.state)
        else {
            return;
        };
        let Some(key) = CONTROLLER_KEY.get() else {
            return;
        };
        let facing = info.facing.unwrap_or(create_engine::kinetics::Dir::North);
        let yaw = create_engine::decor::horizontal_angle(facing) - 90.0;
        let active = matches!(
            event.entity.nbt().get(&LECTERN_USER.into()),
            Some(Tag::Byte(1))
        );
        let mine = ACTIVE.get() && CLIENT.with_borrow(|c| c.lectern == Some(event.pos));
        let draw = &mut *event.draw;
        let t = draw.partial();
        draw.push();
        draw.translate([0.5, 1.45, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.0; 3]);
        draw.translate([0.28, 0.0, 0.0]);
        draw.rotate_about([0.0, 0.0, 1.0], -22.0, [0.0; 3]);
        if !(active && draw_powered(draw, host, mine.then_some(t))) {
            draw.item(
                &ItemStack::of(*key),
                crate::platform::ItemDisplayContext::None,
                None,
                0,
            );
        }
        draw.pop();
        if !mine {
            draw.keep();
        }
    }
}

/// `LinkedControllerItemRenderer.render` for a lectern in use: the powered model and the six
/// buttons where Create puts them, each sunk by up to 3/4 px as it is pressed when `depression`
/// (the frame's partial tick) is given. False when the models are missing.
fn draw_powered(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    host: &dyn ClientHost,
    depression: Option<f32>,
) -> bool {
    let (Some(powered), Some(button)) = (model(host, POWERED_MODEL), model(host, BUTTON_MODEL))
    else {
        return false;
    };
    let options = crate::platform::TerrainModelOptions::default;
    // A model is drawn about its centre, as the item renderer does.
    draw.push();
    draw.translate([-0.5; 3]);
    let drawn = draw.terrain_model(powered, options()).is_ok();
    draw.pop();
    if !drawn {
        return false;
    }
    let look = LOOK.with_borrow(|l| *l);
    for (i, at) in ct::BUTTONS.iter().enumerate() {
        let sink = depression.map_or(0.0, |t| look.sink(i, t));
        draw.push();
        draw.translate([at[0] - 0.5, at[1] + sink - 0.5, at[2] - 0.5]);
        let _ = draw.terrain_model(button, options());
        draw.pop();
    }
    true
}

/// `LinkedControllerItemRenderer.render` for the controller as an item (`RenderType.NORMAL`):
/// in the first-person hand that holds it as in use (the main hand, or the off hand when the
/// main hand holds none), raised as the controller turns on and lowered as it goes idle, and
/// while on, the lit model with its buttons sunk as they are held and, while a button waits to
/// be bound, pulsing. Anywhere else (third person, other players' hands, frames, the ground, a
/// lectern) the plain model. In a screen it is lit in the selected hotbar slot while on (its item
/// definition's `selected`); the off hand's slot can't be told apart there (API_GAPS.md).
struct HeldModel {
    selected: bool,
    plain: SpecialModelGeometry,
    powered: SpecialModelGeometry,
    button: SpecialModelGeometry,
}

/// What one draw of the held controller shows: the hand's pose (about the model's corner), and
/// while lit, each button's sink and the buttons' light.
#[derive(Clone, Copy, Default)]
struct HeldDraw {
    pose: Option<[f32; 12]>,
    lit: Option<([f32; 6], Option<u32>)>,
}

fn register_held(renderers: &mut dyn SpecialModelRenderers) {
    let id = crate::platform::Identifier::parse(ITEM).expect("valid identifier");
    renderers.register(
        id,
        SpecialModelFactory::new(
            |config| config.decode::<crate::platform::serde_json::Value>(),
            |config, bake: &dyn SpecialModelBakeContext| {
                Ok(HeldModel {
                    selected: config["selected"].as_bool().unwrap_or(false),
                    plain: bake.bake_model("create:item/linked_controller")?,
                    powered: bake.bake_model(POWERED_MODEL)?,
                    button: bake.bake_model(BUTTON_MODEL)?,
                })
            },
        ),
    );
}

/// The hand a first-person draw is in, and the player's hands.
fn held_in(
    host: &dyn ClientHost,
    display: crate::platform::ItemDisplayContext,
) -> Option<ct::HeldIn> {
    use crate::platform::ItemDisplayContext as D;
    let left = match display {
        D::FirstPersonLeftHand => true,
        D::FirstPersonRightHand => false,
        _ => return None,
    };
    let player = host.local_player()?.entity();
    let left_handed = player.main_arm(host) == Some(crate::platform::MainHand::Left);
    let key = CONTROLLER_KEY.get()?;
    let controller_in_main = host
        .living(player)
        .and_then(|l| l.with_hand_item(host, Hand::Main, |s| s.item() == *key))
        .unwrap_or(false);
    Some(ct::HeldIn {
        left,
        left_handed,
        controller_in_main,
    })
}

impl SpecialModelRenderer for HeldModel {
    type Argument = HeldDraw;

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        _stack: &SpecialModelStack<'_>,
        context: &SpecialModelContext,
    ) -> HeldDraw {
        let t = context.partial_tick;
        let look = LOOK.with_borrow(|l| *l);
        let mode = CLIENT.with_borrow(|c| c.mode);
        let lit = (mode != ct::Mode::Idle).then(|| {
            let light = matches!(mode, ct::Mode::Bind(_)).then(|| ct::bind_light(look.ticks, t));
            (std::array::from_fn(|i| look.sink(i, t)), light)
        });
        if matches!(context.display, crate::platform::ItemDisplayContext::Gui) {
            return HeldDraw {
                pose: None,
                lit: lit.filter(|_| ct::lit_in_screen(self.selected, mode)),
            };
        }
        let Some(hand) = held_in(host, context.display).filter(|h| h.raised()) else {
            return HeldDraw::default();
        };
        let (moved, y, z) = hand.raise(look.equip.get(t));
        let pose = Pose::at([0.5; 3])
            .translate(moved.map(f64::from))
            .rotate([0.0, 1.0, 0.0], y.into(), [0.0; 3])
            .rotate([0.0, 0.0, 1.0], z.into(), [0.0; 3])
            .translate([-0.5; 3]);
        HeldDraw {
            pose: Some(pose.affine()),
            lit,
        }
    }

    fn submit(
        &self,
        draw: &HeldDraw,
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        let pose = draw.pose.unwrap_or(Pose::at([0.0; 3]).affine());
        collector.with_pose(pose, |c| {
            let Some((sinks, light)) = draw.lit else {
                return c.submit_model(
                    &self.plain,
                    SpecialModelTints::Untinted,
                    SpecialModelSubmitOptions::default(),
                );
            };
            c.submit_model(
                &self.powered,
                SpecialModelTints::Untinted,
                SpecialModelSubmitOptions::default(),
            )?;
            let options = light.map_or(SpecialModelSubmitOptions::default(), |l| {
                SpecialModelSubmitOptions::default().with_packed_light(l)
            });
            for (at, sink) in ct::BUTTONS.iter().zip(sinks) {
                let at = [at[0], at[1] + sink, at[2]].map(f64::from);
                c.with_pose(Pose::at(at).affine(), |c| {
                    c.submit_model(&self.button, SpecialModelTints::Untinted, options)
                })?;
            }
            Ok(())
        })
    }
}

/// The standalone model `id`, resolved once.
fn model(host: &dyn ClientHost, id: &'static str) -> Option<crate::platform::ModelRef> {
    if let Some(m) = MODELS.with_borrow(|m| m.get(id).copied()) {
        return Some(m);
    }
    let m = host
        .render_assets()
        .model(&crate::platform::Identifier::parse(id).ok()?)
        .ok()?;
    MODELS.with_borrow_mut(|c| c.insert(id, m));
    Some(m)
}
const KEY: &str = "create_controller";
const CUSTOM_DATA: &str = "minecraft:custom_data";

/// The movement keys' mappings the controller takes while active.
const MAPPINGS: [&str; 6] = [
    "key.forward",
    "key.back",
    "key.left",
    "key.right",
    "key.jump",
    "key.sneak",
];

/// A lectern controller placed or removed: its level, position, whether placed, old state, what
/// one removed was and whether its controller drops.
type Change = (usize, [i32; 3], bool, u32, Option<(Lectern, bool)>);

thread_local! {
    /// The client's controller (the window's thread) and whether it is active: the key hook's
    /// and the client tick's one test.
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// How the controller is drawn in hand and on a lectern in use (`LinkedControllerItemRenderer`).
    static LOOK: RefCell<ct::Look> = RefCell::new(ct::Look::default());
    /// The outline of the link a button is bound to (`Outliner`'s "controller").
    static OUTLINE: RefCell<Outliner<(), Corners>> = RefCell::new(Outliner::default());
    /// The lecterns' partial models, resolved.
    static MODELS: RefCell<std::collections::HashMap<&'static str, crate::platform::ModelRef>> =
        RefCell::new(std::collections::HashMap::new());
    /// What each lectern controller's block entity was last told of its user (none yet after
    /// it loads: told once).
    static SHOWN_USERS: RefCell<std::collections::HashMap<(usize, [i32; 3]), bool>> =
        RefCell::new(std::collections::HashMap::new());
    /// The server's: the hand packets waiting for their player's tick (player, packet, game
    /// time), and lecterns placed or removed (dimension, position, placed, old state).
    static INPUTS: RefCell<Vec<(u128, ToServer, i64)>> = const { RefCell::new(Vec::new()) };
    static CHANGES: RefCell<Vec<Change>> = const { RefCell::new(Vec::new()) };
    /// Whether the level's tick has anything to do: frequencies held, a lectern in use, changes.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

pub struct Controller;

impl Subsystem for Controller {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let item = r.item_key(ITEM);
        r.item_part(item, ControllerItem);
        super::super::states::block_part(r, Block::LecternController, LecternPart);
        let _ = CONTROLLER_KEY.set(item);
        if super::super::kinetics::kind().is_none() {
            crate::create_log!("[create] controller: no kinetic block entity type yet");
        }
        super::super::kinetics::on_kind(r, |r, kind| {
            if let Err(e) = r.block_entity_part(kind, LecternDraw) {
                crate::create_log!("[create] lectern controller drawing refused: {e:?}");
            }
        });
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[LECTERN_USER]
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend([POWERED_MODEL, BUTTON_MODEL].map(str::to_owned));
    }

    fn special_model_renderers(&self, renderers: &mut dyn SpecialModelRenderers) {
        register_held(renderers);
    }

    fn models_baked(&self, _host: &mut dyn ClientHost) {
        MODELS.with_borrow_mut(std::collections::HashMap::clear);
    }

    /// A lectern the local player uses is drawn each frame (its buttons move).
    fn animated(
        &self,
        block: Block,
        pos: [i32; 3],
        _entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        block == Block::LecternController
            && ACTIVE.get()
            && CLIENT.with_borrow(|c| c.lectern == Some(pos))
    }

    fn world_closed(&self) {
        SHOWN_USERS.with_borrow_mut(std::collections::HashMap::clear);
        INPUTS.with_borrow_mut(Vec::clear);
        CHANGES.with_borrow_mut(Vec::clear);
        BUSY.set(false);
    }

    fn client_reset(&self) {
        CLIENT.with_borrow_mut(|c| *c = Client::default());
        LOOK.with_borrow_mut(|l| *l = ct::Look::default());
        OUTLINE.with_borrow_mut(Outliner::clear);
        ACTIVE.set(false);
    }

    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) -> bool {
        if create_info(old).map(|(b, _)| b) == Some(Block::LecternController) {
            lectern_broken(lv, pos, old);
        }
        true
    }

    /// A committed change on the server: a lectern controller placed or removed.
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: crate::platform::BlockUpdateFlags,
    ) {
        let lectern = |s: u32| create_info(s).map(|(b, _)| b) == Some(Block::LecternController);
        let (was, is) = (lectern(old), lectern(new));
        if was != is {
            let gone = (was.then(|| with_world(|w| w.dims[dim].lecterns.remove(&pos))))
                .flatten()
                .flatten()
                // `/clone move`: the copy has it.
                .map(|l| {
                    (
                        l,
                        !crate::glue::empties(Block::LecternController, old, new, flags),
                    )
                });
            CHANGES.with_borrow_mut(|c| c.push((dim, pos, is, old, gone)));
            BUSY.set(true);
        }
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        chunk_load(lv.dim, data);
        // Its lecterns' block entities are told again that nobody uses them (`show_users`).
        if data.get(&KEY.into()).is_some() {
            BUSY.set(true);
        }
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        save_entities(lv.dim, chunk, out);
    }

    fn reads_gone(&self) -> bool {
        true
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        if block == Block::LecternController {
            load_entity(lv.dim, pos, tag);
        }
    }

    /// Its user is let go in the level's tick.
    fn forget_held(&self, dim: usize, pos: [i32; 3], block: Block) {
        if block == Block::LecternController
            && let Some(l) = with_world(|w| w.dims[dim].lecterns.remove(&pos)).flatten()
        {
            CHANGES.with_borrow_mut(|c| c.push((dim, pos, true, 0, Some((l, false)))));
            BUSY.set(true);
        }
    }

    /// Another lectern controller stands there by now.
    fn drop_unread(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        tag: &Compound,
        _cleared: bool,
    ) {
        if let (Block::LecternController, Some(data)) = (block, tag.get(&CONTROLLER_DATA.into())) {
            let facing = facing_of(lv, lv.block(pos));
            let lectern = Lectern {
                items: items_of(Some(data)),
                ..Lectern::default()
            };
            spawn_controller(lv, pos, &facing, &lectern);
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        if block == Block::LecternController {
            &[CONTROLLER_DATA]
        } else {
            &[]
        }
    }

    /// The lectern's controller rides with it (`ControllerData`); its user stops.
    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
        if block != Block::LecternController {
            return;
        }
        let Some((lectern, used)) = take_lectern(lv, pos) else {
            return;
        };
        out.insert(CONTROLLER_DATA.into(), items_to_tag(&lectern.items));
        // What its clients last heard of its user rides with the block entity's own data.
        if used && let Some(entity) = lv.host.block_entity(lv.level, pos) {
            let data = Compound::from([(LECTERN_USER.into(), Tag::Byte(0))]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        if block == Block::LecternController && data.contains_key(&CONTROLLER_DATA.into()) {
            load_entity(lv.dim, pos, data);
        }
    }

    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        data.get(&CONTROLLER_DATA.into())
            .and_then(|t| controller_stack(&*lv.host, &items_of(Some(t))))
            .into_iter()
            .collect()
    }

    /// `LecternControllerRenderer` in `renderBlockEntities`.
    fn draw_carried(
        &self,
        host: &dyn ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if block == Block::LecternController {
            LecternDraw.submit(host, event);
        }
        false
    }

    /// A column left a level: its lecterns are forgotten (kept in its save).
    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        SHOWN_USERS.with_borrow_mut(|s| {
            s.retain(|(d, p), _| *d != dim || (p[0] >> 4, p[2] >> 4) != (chunk[0], chunk[1]))
        });
        with_world(|w| {
            w.dims[dim]
                .lecterns
                .retain(|p, _| (p[0] >> 4, p[2] >> 4) != (chunk[0], chunk[1]))
        });
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        drop_gone(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        level_tick(lv);
    }

    fn idle_tick(&self, lv: &mut ServerLevel<'_>) {
        with_world(|w| w.tick_controllers(lv.dim));
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel != ct::CHANNEL {
            return false;
        }
        if let Some(packet) = ToServer::decode(data) {
            from_client(host, player, packet);
        }
        true
    }

    /// The server's word: the controller's use toggles it, a lectern started or stopped being
    /// used by this player.
    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != ct::CHANNEL {
            return false;
        }
        let Some(m) = ToClient::decode(data) else {
            return true;
        };
        apply(host, |c| match m {
            ToClient::Toggle => c.toggle(),
            ToClient::LecternOn(at) => {
                c.activate_in_lectern(at);
                Vec::new()
            }
            ToClient::LecternOff(_) => c.deactivate_in_lectern(),
        });
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        client_tick(host);
        OUTLINE.with_borrow_mut(Outliner::tick);
    }

    /// `InputEvents.onClickInput`: any use click leaves the lectern.
    fn interaction_key(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        if event.key == InteractionKey::Use && ACTIVE.get() {
            apply(host, Client::deactivate_in_lectern);
        }
        Flow::Continue
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        if ACTIVE.get() {
            prompt(host, event);
        }
    }

    fn prepare_render_buffers(
        &self,
        _host: &dyn ClientHost,
        event: &mut PrepareRenderBuffersEvent<'_>,
    ) {
        let mut lines = Lines::default();
        OUTLINE.with_borrow(|o| {
            for (bb, alpha) in o.drawn(event.view.partial_tick) {
                lines.boxed(
                    *bb,
                    event.view.camera.position,
                    1.0 / 16.0,
                    0xB7_3C2D,
                    alpha,
                );
            }
        });
        lines.prepare(event);
    }

    /// While the controller or a train's controls are held, the movement keys don't move the
    /// player, whatever the game sampled between two clears ([`sync_movement_capture`]).
    fn movement_input_update(&self, _host: &dyn ClientHost, input: &mut MovementInput) {
        if !movement_captured() {
            return;
        }
        input.move_vector = [0.0, 0.0];
        let keys = &mut input.key_presses;
        keys.jump = false;
        keys.sneak = false;
        keys.forward = false;
        keys.backward = false;
        keys.left = false;
        keys.right = false;
    }

    fn player_tick(&self, host: HostSide, event: &mut PlayerTickPostEvent) {
        if let HostSide::Server(host) = host {
            player_tick(host, event.player);
        }
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        commands.push(Command::op(
            "create_debug controller <button:integer> <items:text>",
            2,
        ));
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        run_command(host, event)
    }
}

// ---------------------------------------------------------------------------------------------
// The controller's frequencies on its stack

fn custom(stack: &ItemStack) -> Option<&Compound> {
    match stack.components()?.as_nbt().get(&CUSTOM_DATA.into()) {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    }
}

/// The controller's 12 frequency items (`LINKED_CONTROLLER_ITEMS`).
fn controller_items(stack: &ItemStack) -> Vec<String> {
    items_of(custom(stack).and_then(|c| c.get(&ct::ITEMS_KEY.into())))
}

fn items_of(tag: Option<&Tag>) -> Vec<String> {
    match tag {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| match t {
                Tag::String(s) => s.to_string_lossy(),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn items_to_tag(items: &[String]) -> Tag {
    Tag::List(
        items
            .iter()
            .map(|i| Tag::String(i.as_str().into()))
            .collect(),
    )
}

/// `set(LINKED_CONTROLLER_ITEMS)`: none when every slot is empty.
pub(crate) fn set_controller_items(stack: &mut ItemStack, items: &[String]) {
    let mut c = custom(stack).cloned().unwrap_or_default();
    if items.iter().any(|i| !i.is_empty()) {
        c.insert(ct::ITEMS_KEY.into(), items_to_tag(items));
    } else {
        c.remove(&ct::ITEMS_KEY.into());
    }
    let mut patch = stack
        .components()
        .map(|p| p.as_nbt().clone())
        .unwrap_or_default();
    if c.is_empty() {
        patch.remove(&CUSTOM_DATA.into());
    } else {
        patch.insert(CUSTOM_DATA.into(), Tag::Compound(c));
    }
    let _ = stack.set_components(patch);
}

fn is_controller(host: &dyn Host, s: Option<&ItemStack>) -> bool {
    s.is_some_and(|s| s.item().name(host) == ITEM)
}

/// A new controller holding `items`.
fn controller_stack(host: &dyn Host, items: &[String]) -> Option<ItemStack> {
    let key = host.item_key(&crate::platform::Identifier::parse(ITEM).ok()?)?;
    let mut stack = ItemStack::of(key);
    set_controller_items(&mut stack, items);
    Some(stack)
}

fn send_client(host: &mut dyn ServerHost, player: PlayerRef, m: ToClient) {
    net::send_to_player(host, player, ct::CHANNEL, &m.encode());
}

fn send_server(host: &mut dyn ClientHost, packets: Vec<ToServer>) {
    for p in packets {
        let _ = net::send_to_server(host, ct::CHANNEL, &p.encode());
    }
}

// ---------------------------------------------------------------------------------------------
// Client

/// `ControlsUtil.isActuallyPressed`: sample the player's bindings, not their logical held state.
pub(crate) fn movement_buttons(host: &dyn ClientHost) -> u8 {
    MAPPINGS
        .iter()
        .enumerate()
        .filter(|(_, mapping)| keys::physical_down(host, mapping))
        .fold(0, |buttons, (i, _)| buttons | 1 << i)
}

fn movement_captured() -> bool {
    ACTIVE.get() || crate::glue::trains::controls::is_driving()
}

/// Clear logical movement during capture (`ControlsHandler.tick`: the presses themselves reach the
/// game, which would otherwise not know the keys are held); on reset, hand the still-held keys back to the game.
pub(crate) fn sync_movement_capture(host: &mut dyn ClientHost) {
    set_movement(host, !movement_captured());
}

/// The movement mappings as their keys are held, or all up.
fn set_movement(host: &mut dyn ClientHost, as_held: bool) {
    for mapping in MAPPINGS {
        let down = as_held && keys::physical_down(&*host, mapping);
        if let Err(error) = keys::set_down(host, mapping, down)
            && error != crate::platform::MappingError::Unavailable
        {
            crate::create_log!("[create] could not set movement mapping {mapping}: {error:?}");
        }
    }
}

/// Changes the client's controller outside its tick, sends what comes of it, and takes the
/// movement keys from the game or hands them back.
fn apply(host: &mut dyn ClientHost, change: impl FnOnce(&mut Client) -> Vec<ToServer>) {
    let packets = CLIENT.with_borrow_mut(change);
    send_server(host, packets);
    let active = CLIENT.with_borrow(Client::active);
    if ACTIVE.replace(active) != active {
        if !active {
            reset_buttons();
        }
        sync_movement_capture(host);
    }
}

/// `LinkedControllerItemRenderer.resetButtons`.
fn reset_buttons() {
    LOOK.with_borrow_mut(ct::Look::reset_buttons);
}

/// Whether a button can be bound to the block at `pos`.
fn is_link(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    state_at(host, pos)
        .and_then(|state| crate::glue::client_state(host, state))
        .is_some_and(|(block, _)| block == Block::RedstoneLink)
        || crate::glue::redstone::addon_links::is_client_frequency_block(host, pos)
}

fn state_at(host: &dyn ClientHost, pos: [i32; 3]) -> Option<BlockState> {
    host.level(host.dimension())?.block_state(host, pos)
}

/// The outline of the link at `pos`: its shape's bounds, while it has one.
fn outline_link(host: &dyn ClientHost, pos: [i32; 3]) {
    let boxes = host.level(host.dimension()).and_then(|level| {
        let state = level.block_state(host, pos)?;
        crate::glue::block_shape(level, host, state, pos, BlockShapeKind::Outline)
    });
    let Some(bounds) = boxes.and_then(|b| ct::bounds(&b, pos)) else {
        return;
    };
    OUTLINE.with_borrow_mut(|o| o.show((), bounds, 1));
}

/// `LinkedControllerClientHandler.renderOverlay`: while a link waits for a button, a tooltip
/// over the hotbar's left names the keys.
fn prompt(host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
    if !CLIENT.with_borrow(|c| matches!(c.mode, ct::Mode::Bind(_)))
        || host.hud_mode() != HudMode::AllVisible
    {
        return;
    }
    let mut title = crate::platform::text::TextStyle::default();
    title.color = Some("gold".to_owned());
    let mut lines =
        vec![Text::translate("create.linked_controller.bind_mode", Vec::new()).with_style(title)];
    let labels = (0..MAPPINGS.len()).map(|b| key_label(host, b)).collect();
    let keys = Text::translate("create.linked_controller.press_keybind", labels);
    // `Palette.ALL_GRAY`.
    let cut = items::cut_colored(host, &host.text_string(&keys), 0, ["gray", "gray"]);
    lines.extend(cut.into_iter().map(|(line, _)| line));
    let draw = &mut *event.draw;
    let width = lines
        .iter()
        .map(|l| draw.text_width_styled(l).ceil())
        .fold(0.0f32, f32::max);
    let [x, y, height] = ct::prompt(draw.size(), width, lines.len());
    crate::glue::interaction::tooltip_box(draw, [x, y, width, height], 0xF010_0010, 1.0);
    let _ = draw.draw_gui(&mut |canvas| {
        for (i, line) in lines.iter().enumerate() {
            let gap = if i > 0 { 2.0 } else { 0.0 };
            canvas.text(line, [x, y + i as f32 * 10.0 + gap], 0xFFFF_FFFF, true)?;
        }
        Ok(())
    });
}

/// The key button `b` is bound to in the player's options.
fn key_label(host: &dyn ClientHost, b: usize) -> Text {
    keys::label(host, MAPPINGS[b]).unwrap_or_else(|| Text::translate(ct::KEYS[b], Vec::new()))
}

/// `LinkedControllerClientHandler.tick`: idle again when a screen opens, escape is down, the
/// player is a spectator or no longer holds a controller (in neither hand, not at a lectern);
/// else the held buttons go to the server. While idle, only the hand lowering runs.
fn client_tick(host: &mut dyn ClientHost) {
    let (mode, pressed) = CLIENT.with_borrow(|c| (c.mode, c.pressed));
    if !host.is_paused() && !LOOK.with_borrow(|l| l.at_rest(mode)) {
        LOOK.with_borrow_mut(|l| l.tick(mode, pressed));
    }
    if !ACTIVE.get() {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    let lectern = CLIENT.with_borrow(|c| c.lectern.is_some());
    let living = host.living(player.entity());
    let hand = |h: Hand| living.and_then(|l| l.hand_item(&*host, h));
    let holding = is_controller(&*host, hand(Hand::Main).as_ref())
        || is_controller(&*host, hand(Hand::Off).as_ref());
    let stop = host.observed_screen_id().is_some()
        || player.is_spectator(&*host).unwrap_or(false)
        || host.is_key_down("key.keyboard.escape")
        || !lectern && !holding;
    let held = if stop { 0 } else { movement_buttons(host) };
    let binding = CLIENT.with_borrow(|c| match c.mode {
        ct::Mode::Bind(link) if !stop => Some(link),
        _ => None,
    });
    let (mut packets, clicks) = CLIENT.with_borrow_mut(|c| {
        if stop {
            (c.stop(), Vec::new())
        } else {
            c.tick(held)
        }
    });
    if let Some(link) = binding {
        outline_link(host, link);
        if !is_link(host, link) {
            packets.retain(|p| !matches!(p, ToServer::Bind { .. }));
        }
    }
    for p in &packets {
        if let ToServer::Bind { button, .. } = p {
            let label = key_label(host, usize::from(*button));
            let line = Text::translate("create.linked_controller.key_bound", vec![label]);
            let _ = host.set_overlay_message(line, false);
        }
    }
    send_server(host, packets);
    // `AllSoundEvents.CONTROLLER_CLICK` (the item frame's, at .35), at the player's block.
    for pitch in clicks {
        let at = player.entity().position(&*host).unwrap_or_default();
        let mut sound = SoundPlay::at(
            "minecraft:entity.item_frame.add_item",
            SoundSource::Blocks,
            at.map(|v| v.floor() + 0.5),
        );
        sound.volume = 0.35;
        sound.pitch = pitch;
        let _ = host.play_local_sound(&sound, 0);
    }
    let active = CLIENT.with_borrow(Client::active);
    ACTIVE.set(active);
    if stop {
        reset_buttons();
    }
    if binding.is_some() && !active && !crate::glue::trains::controls::is_driving() {
        // The key that was bound does not move the player as well.
        set_movement(host, false);
    } else {
        sync_movement_capture(host);
    }
}

// ---------------------------------------------------------------------------------------------
// Server: the item

struct ControllerItem;

fn sneaking(host: &dyn Host, player: Option<PlayerRef>) -> bool {
    player
        .and_then(|p| p.entity().is_shift_key_down(host))
        .unwrap_or(false)
}

#[crate::platform::sunrise_part]
impl ItemPart for ControllerItem {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Client(host) => {
                let user = user(&*host, host.player(event.player)?, event.hand);
                Some(answer(ct::use_item(user)))
            }
            HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                let does = ct::use_item(user(&*host, player, event.hand));
                Some(own_use(host, player, event.stack, does))
            }
        }
    }

    /// The client answers as the server will: an answer of none has it use the item as well, and
    /// the server then switches off the mode the click started. Addon Redstone Link blocks with
    /// slots can be bound too, a port extension.
    fn on_item_use_first(
        &self,
        host: HostSide<'_>,
        event: &mut OnItemUseFirstEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        let (pos, hand) = (click.pos, click.hand);
        let host = match host {
            HostSide::Client(host) => {
                let user = user(&*host, host.player(click.player)?, hand);
                let state = state_at(&*host, pos)?;
                let block = crate::glue::client_state(&*host, state).map(|(b, _)| b);
                let target = target(&*host, is_link(&*host, pos), block, state);
                let does = ct::use_first(target, user);
                // At the click, not at an answer of the server's: the keys down now are held, and
                // the next one is the button.
                if does == ct::Use::Bind {
                    apply(host, |c| c.toggle_bind(pos));
                }
                return Some(answer(does));
            }
            HostSide::Server(host) => host,
        };
        let player = crate::glue::clicker(&*host, click)?;
        let user = user(&*host, player, hand);
        let stack = event.stack;
        in_click_level(host, click, |lv| {
            let state = lv.block_state(pos)?;
            let block = lv.create_block(pos);
            let link = block == Some(Block::RedstoneLink)
                || crate::glue::redstone::addon_links::has_slots_at(lv.dim, pos);
            let does = ct::use_first(target(&*lv.host, link, block, state), user);
            match does {
                ct::Use::Bind => {
                    player.set_item_cooldown(lv.host, ITEM, COOLDOWN);
                }
                ct::Use::PutOn => put_on(lv, player, pos, stack, hand),
                ct::Use::Swap => swap(lv, player, pos, stack, hand),
                does => return Some(own_use(lv.host, player, stack, does)),
            }
            Some(answer(does))
        })?
    }
}

/// `getCooldowns().addCooldown(this, 2)`: the item is not used again by the same click.
const COOLDOWN: i32 = 2;

fn user(host: &dyn Host, player: PlayerRef, hand: Hand) -> ct::User {
    ct::User {
        sneaking: sneaking(host, Some(player)),
        may_build: player.may_build(host).unwrap_or(false),
        main_hand: hand == Hand::Main,
    }
}

fn answer(does: ct::Use) -> InteractionResult {
    if does.success() {
        InteractionResult::Success
    } else {
        InteractionResult::Pass
    }
}

/// What a click on `state` is on: `link` whether it can be bound, `block` Create's block there.
fn target(host: &dyn Host, link: bool, block: Option<Block>, state: BlockState) -> ct::Target {
    if link {
        return ct::Target::Link;
    }
    if block == Some(Block::LecternController) {
        return ct::Target::LecternController;
    }
    let empty = super::state_name_props(host, state).is_some_and(|(name, props)| {
        name == "minecraft:lectern" && prop(&props, "has_book") == Some("false")
    });
    if empty {
        ct::Target::Lectern
    } else {
        ct::Target::Other
    }
}

/// `LinkedControllerItem.use` on the server: the frequency screen (`LinkedControllerMenu`), or
/// the controller toggles on its holder's client.
fn own_use(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    stack: &ItemStack,
    does: ct::Use,
) -> InteractionResult {
    match does {
        ct::Use::Menu if player.may_build(&*host).unwrap_or(false) => {
            items::controller_screen::open(host, player, &controller_items(stack));
        }
        ct::Use::Toggle => {
            send_client(host, player, ToClient::Toggle);
            player.set_item_cooldown(host, ITEM, COOLDOWN);
        }
        _ => {}
    }
    answer(does)
}

/// `LecternControllerBlock.replaceLectern`: the lectern at `pos` takes the controller in `hand`
/// (`stack.split(1)`; a creative player keeps theirs).
fn put_on(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    stack: &ItemStack,
    hand: Hand,
) {
    let Some((_, props)) = lv.name_props(pos) else {
        return;
    };
    let facing = prop(&props, "facing").unwrap_or("north").to_owned();
    let powered = prop(&props, "powered").unwrap_or("false").to_owned();
    let Some(new) = super::state_with(
        &*lv.host,
        "create:lectern_controller",
        &[
            ("facing", facing.as_str()),
            ("powered", powered.as_str()),
            ("has_book", "true"),
        ],
    ) else {
        return;
    };
    // The block first: a refused write leaves the controller in the hand and the lectern as it
    // was.
    if !lv.set_num(pos, new, update_all()) {
        return;
    }
    let items = controller_items(stack);
    let dim = lv.dim;
    with_world(|w| {
        w.dims[dim].lecterns.insert(
            pos,
            Lectern {
                items,
                ..Lectern::default()
            },
        )
    });
    if !items::use_one(&mut *lv.host, player, hand) {
        // The hand kept it: the lectern lets it go again, so there is only one.
        with_world(|w| {
            w.dims[dim].lecterns.remove(&pos);
        });
        if let Some(back) = super::state_with(
            &*lv.host,
            "minecraft:lectern",
            &[
                ("facing", facing.as_str()),
                ("powered", powered.as_str()),
                ("has_book", "false"),
            ],
        ) {
            lv.set_num(pos, back, update_all());
        }
        return;
    }
    mark_pos_unsaved(dim, pos);
    // `AllSoundEvents.CONTROLLER_PUT`: the book's.
    book_sound(lv, pos, "minecraft:item.book.put");
}

/// `LecternControllerBlockEntity.swapControllers`: the hand takes the lectern's, the lectern the
/// hand's.
fn swap(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3], stack: &ItemStack, hand: Hand) {
    let dim = lv.dim;
    let old = with_world(|w| w.dims[dim].lecterns.entry(pos).or_default().items.clone())
        .unwrap_or_default();
    let Some(taken) = controller_stack(&*lv.host, &old) else {
        return;
    };
    let new = controller_items(stack);
    if !items::set_held(lv.host, player, hand, Some(taken)) {
        return;
    }
    with_world(|w| w.dims[dim].lecterns.entry(pos).or_default().items = new);
    mark_pos_unsaved(dim, pos);
    book_sound(lv, pos, "minecraft:item.book.put");
}

fn book_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], sound: &str) {
    lv.level.play_sound(
        &mut *lv.host,
        sound,
        center(pos),
        SoundSource::Blocks,
        1.0,
        1.0,
        None,
    );
}

// ---------------------------------------------------------------------------------------------
// Server: commands and packets

/// An item id from a command word ("-" for none, `minecraft:` when it names none).
fn item_word(word: Option<&&str>) -> String {
    match word.copied() {
        None | Some("-") => String::new(),
        Some(w) if w.contains(':') => w.to_owned(),
        Some(w) => format!("minecraft:{w}"),
    }
}

/// `create_debug controller <button> <first|-> [second|-]`: the controller in the main hand
/// takes a button's frequency (its screen, `LinkedControllerMenu`, stands in).
fn run_command(host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
    let cmd = event.command;
    if cmd
        .literals
        .iter()
        .map(String::as_str)
        .ne(["create_debug", "controller"])
    {
        return Flow::Continue;
    }
    let button = match cmd.argument("button") {
        Some(CommandArgumentValue::Integer(b)) => Some(*b),
        _ => None,
    };
    let words = match cmd.argument("items") {
        Some(CommandArgumentValue::String(s)) => s.clone(),
        _ => String::new(),
    };
    let words: Vec<&str> = words.split_whitespace().collect();
    let player = match event.source {
        CommandSource::Player { player, .. } => Some(*player),
        _ => None,
    };
    let line = match button.and_then(|b| u8::try_from(b).ok()) {
        Some(b) if usize::from(b) < ct::KEYS.len() => {
            let key = (item_word(words.first()), item_word(words.get(1)));
            let holding = player.and_then(|p| Some((p, items::held(&*host, p, Hand::Main)?)));
            match holding {
                Some((p, mut stack)) if is_controller(&*host, Some(&stack)) => {
                    let mut items = controller_items(&stack);
                    ct::bind(&mut items, b, &key);
                    set_controller_items(&mut stack, &items);
                    if items::set_held(host, p, Hand::Main, Some(stack)) {
                        format!("controller button {b}: {} + {}", key.0, key.1)
                    } else {
                        "controller: the hand did not take the controller".to_owned()
                    }
                }
                _ => "controller: hold a linked controller".to_owned(),
            }
        }
        _ => "usage: create_debug controller <button 0-5> <item|-> [item|-]".to_owned(),
    };
    let _ = host.commands().feedback(Text::literal(line), false);
    Flow::Cancel
}

/// A player's packet (`LinkedControllerPacketBase.handle`): a lectern's at once, the hand's in
/// that player's next tick (where their hands are).
fn from_client(host: &mut dyn ServerHost, player: PlayerRef, packet: ToServer) {
    let Some(dimension) = player.dimension(&*host) else {
        return;
    };
    let Some(dim) = level_index(&dimension.to_string()) else {
        return;
    };
    let uuid = player.uuid();
    let at = player
        .entity()
        .position(&*host)
        .unwrap_or_default()
        .map(|v| v.floor() as i32);
    let spectator = player.is_spectator(&*host).unwrap_or(false);
    match packet {
        ToServer::Input {
            buttons,
            press,
            lectern: Some(lectern),
        } => {
            // `handleLectern`: only its user's buttons, from the lectern's controller.
            let keys = with_world(|w| {
                let l = w.dims[dim].lecterns.get(&lectern)?;
                (l.user == Some(uuid)).then(|| {
                    ct::buttons(buttons)
                        .map(|b| ct::frequency(&l.items, b))
                        .collect::<Vec<_>>()
                })
            })
            .flatten();
            // `handleItem`: a spectator presses nothing.
            if let Some(keys) = keys
                && !(press && spectator)
            {
                if with_world(|w| w.controller_input(dim, uuid, at, &keys, press)) == Some(true) {
                    crate::glue::advancements::award(host, player, "linked_controller");
                }
                BUSY.set(true);
            }
        }
        ToServer::StopLectern(lectern) => {
            let now = host
                .level(&dimension.to_string())
                .and_then(|l| l.game_time(&*host))
                .unwrap_or(0);
            let stopped = with_world(|w| {
                let l = w.dims[dim].lecterns.get_mut(&lectern)?;
                (l.user == Some(uuid)).then(|| l.stop(now))
            })
            .flatten();
            if stopped.is_some() {
                send_client(host, player, ToClient::LecternOff(lectern));
            }
        }
        packet => {
            let now = host
                .level(&dimension.to_string())
                .and_then(|l| l.game_time(&*host))
                .unwrap_or(0);
            INPUTS.with_borrow_mut(|i| i.push((uuid, packet, now)));
        }
    }
}

/// The end of a player's tick: their hand packets, with the controller in their main hand,
/// else the off hand (none: dropped, as Create's). Packets nobody's tick took for 40 ticks (a
/// player gone) are dropped. The miss is one test.
fn player_tick(host: &mut dyn ServerHost, me: PlayerRef) {
    if INPUTS.with_borrow(Vec::is_empty) {
        return;
    }
    let Some(dimension) = me.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let now = host
        .level(&dimension)
        .and_then(|l| l.game_time(&*host))
        .unwrap_or(0);
    let uuid = me.uuid();
    let mine: Vec<ToServer> = INPUTS.with_borrow_mut(|i| {
        let mine = i.iter().filter(|x| x.0 == uuid).map(|x| x.1).collect();
        i.retain(|x| x.0 != uuid && now - x.2 < 40);
        mine
    });
    let Some(dim) = level_index(&dimension) else {
        return;
    };
    let Some(living) = host.living(me.entity()) else {
        return;
    };
    let spectator = me.is_spectator(&*host).unwrap_or(false);
    for packet in mine {
        let Some((hand, mut stack)) = held_controller(host, living) else {
            continue;
        };
        match packet {
            ToServer::Input { buttons, press, .. } => {
                if spectator && press {
                    continue;
                }
                let items = controller_items(&stack);
                let keys: Vec<_> = ct::buttons(buttons)
                    .map(|b| ct::frequency(&items, b))
                    .collect();
                let at = me
                    .entity()
                    .position(&*host)
                    .unwrap_or_default()
                    .map(|v| v.floor() as i32);
                if with_world(|w| w.controller_input(dim, uuid, at, &keys, press)) == Some(true) {
                    crate::glue::advancements::award(host, me, "linked_controller");
                }
                BUSY.set(true);
            }
            // `LinkedControllerBindPacket.handleItem`: the link's frequency on the button.
            ToServer::Bind { button, link } => {
                if spectator {
                    continue;
                }
                let Some(key) =
                    with_world(|w| w.dims[dim].links.links.get(&link).map(|l| l.key.clone()))
                        .flatten()
                else {
                    continue;
                };
                let mut items = controller_items(&stack);
                ct::bind(&mut items, button, &key);
                set_controller_items(&mut stack, &items);
                let _ = items::set_held(host, me, hand, Some(stack));
            }
            ToServer::StopLectern(_) => {}
        }
    }
}

/// The hand holding a controller, and its stack: the main hand first.
fn held_controller(host: &dyn ServerHost, living: LivingRef) -> Option<(Hand, ItemStack)> {
    [Hand::Main, Hand::Off].into_iter().find_map(|h| {
        let s = living.hand_item(host, h)?;
        is_controller(host, Some(&s)).then_some((h, s))
    })
}

// ---------------------------------------------------------------------------------------------
// Server: lecterns

struct LecternPart;

#[crate::platform::sunrise_part]
impl BlockPart for LecternPart {
    /// `LecternControllerBlock.useItemOn`: sneaking takes the controller off
    /// (`replaceWithLectern`), else a player in range uses it. Out of range the lectern with a
    /// book answers (`LecternBlock.useWithoutItem`), which opens nothing here: the click is
    /// taken every time. A fake player's use ends at the block entity's next tick (`getEntity`
    /// finds no player of its UUID), so it never starts.
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        if let HostSide::Server(host) = host {
            let me = crate::glue::clicker(&*host, event.click)?;
            let back = sneaking(&*host, Some(me));
            let pos = event.click.pos;
            in_click_level(host, event.click, |lv| {
                if back {
                    replace_with_lectern(lv, pos);
                } else if !crate::glue::is_fake(&*lv.host, me) {
                    start_using(lv, me, pos);
                }
            })?;
        }
        Some(InteractionResult::Success)
    }
}

/// `LecternControllerBlockEntity.tryStartUsing`.
fn start_using(lv: &mut ServerLevel<'_>, me: PlayerRef, pos: [i32; 3]) {
    let dim = lv.dim;
    let now = lv.game_time();
    let near = in_lectern_reach(&*lv.host, me, pos);
    let uuid = me.uuid();
    let started = with_world(|w| {
        let busy = w.dims.iter().any(|d| {
            d.lecterns
                .iter()
                .any(|(p, l)| *p != pos && l.user == Some(uuid))
        });
        let l = w.dims[dim].lecterns.entry(pos).or_default();
        l.try_start(uuid, busy, near, now)
    })
    .unwrap_or(false);
    if started {
        BUSY.set(true);
        send_client(lv.host, me, ToClient::LecternOn(pos));
    }
}

/// `LecternControllerBlockEntity.playerInRange` for `me` and the lectern at `pos`.
fn in_lectern_reach(host: &dyn Host, me: PlayerRef, pos: [i32; 3]) -> bool {
    me.entity()
        .eye_position(host)
        .is_some_and(|eyes| ct::in_lectern_range(eyes, pos, interaction_range(host, me)))
}

/// `Attributes.BLOCK_INTERACTION_RANGE` of `player` (4.5, 5 in creative).
fn interaction_range(host: &dyn Host, player: PlayerRef) -> f64 {
    host.living(player.entity())
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5)
}

/// `replaceWithLectern`: back to a lectern (facing and power kept), the controller dropped
/// above it (`dropController`, its user stopped).
fn replace_with_lectern(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some((_, props)) = lv.name_props(pos) else {
        return;
    };
    let facing = prop(&props, "facing").unwrap_or("north").to_owned();
    let powered = prop(&props, "powered").unwrap_or("false").to_owned();
    let lectern = super::state_with(
        &*lv.host,
        "minecraft:lectern",
        &[
            ("facing", facing.as_str()),
            ("powered", powered.as_str()),
            ("has_book", "false"),
        ],
    );
    let Some(lectern) = lectern else {
        return;
    };
    // The block first: a refused write leaves the controller on the lectern.
    if !lv.set_num(pos, lectern, update_all()) {
        return;
    }
    drop_controller(lv, pos, &facing);
    book_sound(lv, pos, "minecraft:entity.item_frame.remove_item");
}

/// The lectern at `pos` is forgotten and its user stops: what it held, and whether it had a user.
fn take_lectern(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<(Lectern, bool)> {
    let mut l = with_world(|w| w.dims[lv.dim].lecterns.remove(&pos)).flatten()?;
    let used = stop_lectern(lv, pos, &mut l);
    Some((l, used))
}

/// The user of the lectern `l` gone from `pos` stops; whether it had one.
fn stop_lectern(lv: &mut ServerLevel<'_>, pos: [i32; 3], l: &mut Lectern) -> bool {
    let dim = lv.dim;
    let now = lv.game_time();
    SHOWN_USERS.with_borrow_mut(|s| s.remove(&(dim, pos)));
    let user = l.stop(now);
    if let Some(p) = user.and_then(|user| lv.host.player(user)) {
        send_client(lv.host, p, ToClient::LecternOff(pos));
    }
    user.is_some()
}

/// Broken (`onRemove`): the lectern drops by its loot table, the controller here.
fn lectern_broken(lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) {
    let facing = facing_of(lv, old);
    drop_controller(lv, pos, &facing);
}

fn facing_of(lv: &ServerLevel<'_>, state: u32) -> String {
    name_props(&*lv.host, state)
        .and_then(|(_, p)| prop(&p, "facing").map(str::to_owned))
        .unwrap_or_default()
}

/// `dropController`: the lectern's user stops, its controller drops a quarter block toward its
/// facing, one block up; the lectern is forgotten.
fn drop_controller(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: &str) {
    if let Some((l, _)) = take_lectern(lv, pos) {
        spawn_controller(lv, pos, facing, &l);
    }
}

fn spawn_controller(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: &str, l: &Lectern) {
    let step = match facing {
        "south" => [0.0, 0.25],
        "west" => [-0.25, 0.0],
        "east" => [0.25, 0.0],
        _ => [0.0, -0.25],
    };
    let at = [
        f64::from(pos[0]) + 0.5 + step[0],
        f64::from(pos[1]) + 1.0,
        f64::from(pos[2]) + 0.5 + step[1],
    ];
    if let Some(stack) = controller_stack(&*lv.host, &l.items) {
        lv.drop_stack(at, [0.0; 3], stack, 10);
    }
    mark_pos_unsaved(lv.dim, pos);
}

/// The users of lecterns that are gone stop, and their controllers drop.
fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let gone: Vec<_> = CHANGES.with_borrow_mut(|c| {
        let mine = c.iter_mut().filter(|x| x.0 == lv.dim);
        mine.filter_map(|(_, pos, _, old, l)| Some((*pos, *old, l.take()?)))
            .collect()
    });
    let any = !gone.is_empty();
    for (pos, old, (mut l, drops)) in gone {
        stop_lectern(lv, pos, &mut l);
        if drops {
            let facing = facing_of(lv, old);
            spawn_controller(lv, pos, &facing, &l);
        }
    }
    any
}

/// The level's tick: lecterns placed (by a command: an empty one) or removed (the controller
/// drops), lecterns' users out of range or gone stop (`LecternControllerBlockEntity.tick`),
/// held frequencies count down (`LinkedControllerServerHandler.tick`). Nothing runs with none
/// of these.
fn level_tick(lv: &mut ServerLevel<'_>) {
    if !BUSY.get() {
        return;
    }
    let dim = lv.dim;
    drop_gone(lv);
    let changes: Vec<Change> =
        CHANGES.with_borrow_mut(|c| c.extract_if(.., |x| x.0 == dim).collect());
    for (_, pos, placed, old, _) in changes {
        let here = lv.create_block(pos) == Some(Block::LecternController);
        if placed && here {
            with_world(|w| {
                w.dims[dim].lecterns.entry(pos).or_default();
            });
        } else if !placed && !here {
            lectern_broken(lv, pos, old);
        }
    }
    let users: Vec<([i32; 3], u128)> = with_world(|w| {
        w.dims[dim]
            .lecterns
            .iter()
            .filter_map(|(p, l)| Some((*p, l.user?)))
            .collect()
    })
    .unwrap_or_default();
    if !users.is_empty() {
        let now = lv.game_time();
        let here = lv.players();
        for (pos, user) in users {
            let player = here.iter().copied().find(|p| p.uuid() == user);
            let stays = player.is_some_and(|p| in_lectern_reach(&*lv.host, p, pos));
            if !stays {
                with_world(|w| w.dims[dim].lecterns.get_mut(&pos).map(|l| l.stop(now)));
                if let Some(p) = lv.host.player(user) {
                    send_client(lv.host, p, ToClient::LecternOff(pos));
                }
            }
        }
    }
    show_users(lv);
    with_world(|w| w.tick_controllers(dim));
    let busy = with_world(|w| {
        w.dims
            .iter()
            .any(|d| !d.controllers.is_empty() || d.lecterns.values().any(|l| l.user.is_some()))
    })
    .unwrap_or(false);
    BUSY.set(busy || CHANGES.with_borrow(|c| !c.is_empty()));
}

/// Each lectern controller's block entity told whether it has a user, when that changed (its
/// client draws the powered controller then).
fn show_users(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let used: Vec<([i32; 3], bool)> = with_world(|w| {
        w.dims[dim]
            .lecterns
            .iter()
            .map(|(p, l)| (*p, l.user.is_some()))
            .collect()
    })
    .unwrap_or_default();
    for (pos, user) in used {
        let shown = SHOWN_USERS.with_borrow(|s| s.get(&(dim, pos)).copied());
        if shown == Some(user) {
            continue;
        }
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let data = Compound::from([(LECTERN_USER.into(), Tag::Byte(i8::from(user)))]);
        if entity.merge_data(&mut *lv.host, data).is_ok() {
            SHOWN_USERS.with_borrow_mut(|s| s.insert((dim, pos), user));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Saved with the block entity

pub(crate) const CONTROLLER_DATA: &str = "ControllerData";

/// What a print keeps of a lectern's `ControllerData` (`LecternControllerBlockEntity.writeSafe`):
/// an item's name for each of the controller's slots.
pub(crate) fn printed_frequencies(saved: &Tag) -> Tag {
    let mut items = items_of(Some(saved));
    items.truncate(ct::SLOTS);
    items_to_tag(&items)
}

/// `LecternControllerBlockEntity.write` of column `chunk`'s lecterns: `ControllerData`; the user
/// is not kept, as Create's leaves it once its player is gone.
fn save_entities(dim: usize, chunk: [i32; 2], out: &mut crate::glue::entity_data::Entities) {
    let inside = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (chunk[0], chunk[1]);
    with_world(|w| {
        for (p, l) in w.dims[dim].lecterns.iter().filter(|(p, _)| inside(p)) {
            out.entry(*p)
                .or_default()
                .insert(CONTROLLER_DATA.into(), items_to_tag(&l.items));
        }
    });
}

/// `LecternControllerBlockEntity.read`.
fn load_entity(dim: usize, pos: [i32; 3], tag: &Compound) {
    let items = items_of(tag.get(&CONTROLLER_DATA.into()));
    with_world(|w| {
        let lectern = w.dims[dim].lecterns.entry(pos).or_default();
        lectern.items = items;
    });
    BUSY.set(true);
}

/// The `lecterns` an older version saved with the column, back (`read`).
fn chunk_load(dim: usize, data: &Compound) {
    let Some(Tag::Compound(data)) = data.get(&KEY.into()) else {
        return;
    };
    let Some(Tag::List(list)) = data.get(&"lecterns".into()) else {
        return;
    };
    for t in list {
        let Tag::Compound(c) = t else { continue };
        let Some(Tag::IntArray(p)) = c.get(&"Pos".into()) else {
            continue;
        };
        let Ok(pos) = <[i32; 3]>::try_from(p.as_slice()) else {
            continue;
        };
        let items = items_of(c.get(&"Items".into()));
        with_world(|w| {
            w.dims[dim].lecterns.insert(
                pos,
                Lectern {
                    items,
                    ..Lectern::default()
                },
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::interaction::TestClient;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::*;

    const LINK: &str = "create:redstone_link[facing=up,powered=false,receiver=false]";
    const LECTERN: &str = "minecraft:lectern[facing=south,has_book=false,powered=false]";
    const BOOKED: &str = "minecraft:lectern[facing=south,has_book=true,powered=false]";
    const HELD: &str = "create:lectern_controller[facing=south,has_book=true,powered=false]";
    /// The same states with the properties in the order `state_with` builds them.
    const LECTERN_WRITTEN: &str = "minecraft:lectern[facing=south,powered=false,has_book=false]";
    const HELD_WRITTEN: &str =
        "create:lectern_controller[facing=south,powered=false,has_book=true]";
    const STONE: &str = "minecraft:stone";

    /// A refused write of the lectern controller block leaves the controller in the hand
    /// (`replaceLectern` wrote the block before the hand gave the controller up).
    #[test]
    fn a_refused_block_write_leaves_the_controller_in_hand() {
        isolated_assembly(
            "glue::contraptions::controller::tests::a_refused_block_write_leaves_the_controller_in_hand",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[
                        (LECTERN, 0),
                        (LECTERN_WRITTEN, 1),
                        (HELD, 0),
                        (HELD_WRITTEN, 1),
                    ],
                    &[ITEM],
                );
                with_test_world(world, || {
                    let pos = [1, 64, 1];
                    let lectern = s.state(LECTERN);
                    assert!(TestServer::level(&mut s).set_state(pos, lectern, update_all()));
                    s.join(1);
                    s.set_game_mode(1, crate::platform::GameMode::Survival);
                    let stack = s.stack(ITEM, 1);
                    s.act(1, Some(&stack));
                    let player = s.player(1).unwrap();
                    s.refuse.insert(pos);
                    let writes = s.writes.len();
                    put_on(
                        &mut TestServer::level(&mut s),
                        player,
                        pos,
                        &stack,
                        Hand::Main,
                    );
                    assert_eq!(s.writes.len(), writes + 1, "the block write was tried");
                    assert_eq!(
                        items::held(&s, player, Hand::Main).map(|held| held.count()),
                        Some(1),
                        "the controller is still in the hand"
                    );
                    assert_eq!(
                        TestServer::level(&mut s).block_state(pos),
                        Some(lectern),
                        "the lectern is as it was"
                    );
                    assert!(
                        with_world(|w| !w.dims[0].lecterns.contains_key(&pos)).unwrap(),
                        "no lectern holds a controller"
                    );
                });
            },
        );
    }

    /// A refused write back to the lectern keeps the controller on it: nothing drops, and its
    /// data stays.
    #[test]
    fn a_refused_write_back_leaves_the_controller_on_the_lectern() {
        isolated_assembly(
            "glue::contraptions::controller::tests::a_refused_write_back_leaves_the_controller_on_the_lectern",
            || {
                let (mut s, world) = TestServer::with_create(
                    &[
                        (LECTERN, 0),
                        (LECTERN_WRITTEN, 1),
                        (HELD, 0),
                        (HELD_WRITTEN, 1),
                    ],
                    &[ITEM],
                );
                with_test_world(world, || {
                    let pos = [1, 64, 1];
                    let held = s.state(HELD);
                    assert!(TestServer::level(&mut s).set_state(pos, held, update_all()));
                    let items = vec!["minecraft:stone".to_owned()];
                    with_world(|w| {
                        w.dims[0].lecterns.insert(
                            pos,
                            Lectern {
                                items: items.clone(),
                                ..Lectern::default()
                            },
                        )
                    });
                    s.refuse.insert(pos);
                    let writes = s.writes.len();
                    replace_with_lectern(&mut TestServer::level(&mut s), pos);
                    assert_eq!(s.writes.len(), writes + 1, "the block write was tried");
                    assert_eq!(
                        TestServer::level(&mut s).block_state(pos),
                        Some(held),
                        "the lectern controller is still there"
                    );
                    assert_eq!(
                        with_world(|w| w.dims[0].lecterns.get(&pos).map(|l| l.items.clone()))
                            .unwrap(),
                        Some(items),
                        "its controller did not drop"
                    );
                    assert!(s.dropped.is_empty(), "nothing was dropped");
                });
            },
        );
    }

    /// The client's answer to a click on each block, standing and sneaking, with a hand.
    #[test]
    fn the_client_answers_a_click_as_the_server_will() {
        isolated_assembly(
            "glue::contraptions::controller::tests::the_client_answers_a_click_as_the_server_will",
            || {
                let (mut server, _) = TestServer::with_create(
                    &[(LINK, 0), (LECTERN, 0), (BOOKED, 1), (HELD, 0)],
                    &[ITEM],
                );
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let stack = server.stack_of(ITEM, 1);
                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: Some(stack.clone()),
                    target: None,
                };
                let pos = [1, 64, 1];
                let (taken, passed) = (InteractionResult::Success, InteractionResult::Pass);
                for (block, sneaking, hand, want) in [
                    (LINK, false, Hand::Main, taken),
                    (LINK, false, Hand::Off, taken),
                    (LECTERN, false, Hand::Main, taken),
                    (BOOKED, false, Hand::Main, passed),
                    (HELD, false, Hand::Main, passed),
                    (HELD, true, Hand::Main, taken),
                    (HELD, true, Hand::Off, taken),
                    (STONE, false, Hand::Main, passed),
                    (STONE, true, Hand::Main, taken),
                    (LINK, true, Hand::Off, passed),
                ] {
                    client.server.place(pos, block);
                    client.server.sneaking = sneaking;
                    let click = crate::platform::__private::parts_installation::block_click(
                        crate::platform::LogicalSide::Client,
                        crate::platform::LevelDimension::Overworld,
                        pos,
                        crate::platform::BlockHit::new([1.5, 64.2, 1.5], [0, 1, 0], false),
                        hand,
                        Some(&stack),
                        (1, 0),
                    );
                    let mut answer = None;
                    crate::platform::dispatch_on_item_use_first(
                        HostSide::Client(&mut client),
                        &stack,
                        &click,
                        &mut answer,
                    );
                    assert_eq!(answer, Some(want), "{block} sneaking {sneaking} {hand:?}");
                    let binds = block == LINK && !sneaking;
                    let mode = CLIENT.take().mode;
                    assert_eq!(mode == ct::Mode::Bind(pos), binds, "{block} {sneaking}");
                    ACTIVE.set(false);
                }
            },
        );
    }
}
