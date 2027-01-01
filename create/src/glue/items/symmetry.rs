//! The wand of symmetry: its click moves the mirror (`SymmetryWandItem.useOn`), its use in the
//! air turns it off (`use`), its sneaking use opens its screen on the client
//! (`symmetry_screen`, `openWandGUI`; the mirror comes back in `ConfigureSymmetryWandPacket`),
//! and every enabled wand in the hotbar copies a player's placements and breaks to their mirror
//! images (`SymmetryHandler`). The mirror is kept in the stack's custom data under Create's
//! component names (`SYMMETRY_WAND`, `SYMMETRY_WAND_ENABLE`).
//!
//! The client draws each enabled mirror of a wand in its hotbar (`SymmetryHandler.onRenderWorld`:
//! the mirror's model bobbing over its block, turned to its orientation) and sends up end rod
//! particles from it every ten ticks (`onClientTick`). A client reads no inventory slots of its
//! own player, so the server tells it the hotbar's mirrors (`MIRRORS`), every ten ticks when they
//! changed and at once when a click or the screen moves one. The model is drawn with the light
//! of the block the mirror stands in when the client can read it (`LevelRef::brightness`
//! answers on the logical server only), else as in open daylight.

use super::super::net;
use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::symmetry_screen::{self as screen, Configure};
use super::{
    Item, Slot, creative, custom, debit, held, is, refund, set_custom, set_held, sneaking,
};
use crate::glue::clients::PerClient;
use crate::glue::config;
use crate::glue::contraptions::own_item;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::processing::toolbelt::UUID_KEY;
use crate::glue::subsystem::Placed;
use crate::glue::world::level_index;
use crate::platform::{
    BlockFace, BlockState, BreakBlockEvent, ClientHost, Compound, Hand, Host, HostBlockStates,
    HostSide, Identifier, InteractionResult, ItemKey, ItemPart, ItemStack, LightCoords, LightLayer,
    ModelInstance, ModelRef, Overlay, ParticleKey, ParticleOptions, PlayerRef, ServerHost,
    SubmitCustomGeometryEvent, Tag, UseItemEvent, UseOnEvent,
};
use create_engine::cart::RailType;
use create_engine::processing::Rng;
use create_engine::symmetry::{self, ENABLE_KEY, Kind, MIRROR_KEY, Wand};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};

/// The wand's item (its cooldown group).
const WAND: &str = "create:wand_of_symmetry";

pub(super) struct WandPart;

#[crate::platform::sunrise_part]
impl ItemPart for WandPart {
    /// `SymmetryWandItem.useOn`: sneaking opens its screen on the client; otherwise (main hand)
    /// the mirror moves before the clicked face.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => {
                // `getCooldowns().addCooldown(this, 5)`.
                if let Some(player) = crate::glue::player_of(&*host, event.player) {
                    player.set_item_cooldown(host, WAND, symmetry::COOLDOWN as i32);
                }
                clicked(host, event);
            }
            HostSide::Client(host) => {
                if client_sneaking(&*host) {
                    screen::request(event.stack.clone(), event.hand);
                }
            }
        }
        Some(InteractionResult::Success)
    }

    /// `SymmetryWandItem.use`: sneaking opens its screen on the client; otherwise the mirror
    /// off.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => {
                // `getCooldowns().addCooldown(this, 5)`.
                if let Some(player) = crate::glue::player_of(&*host, event.player) {
                    player.set_item_cooldown(host, WAND, symmetry::COOLDOWN as i32);
                }
                if let Some(player) = crate::glue::player_of(&*host, event.player)
                    && !sneaking(&*host, player)
                {
                    let mut stack = event.stack.clone();
                    let mut w = wand(&stack);
                    w.used();
                    set_wand(&mut stack, &w);
                    if set_held(host, player, event.hand, Some(stack)) {
                        sync_player(host, player, true);
                    }
                }
            }
            HostSide::Client(host) => {
                if client_sneaking(&*host) {
                    screen::request(event.stack.clone(), event.hand);
                }
            }
        }
        Some(InteractionResult::Success)
    }
}

fn client_sneaking(host: &dyn ClientHost) -> bool {
    host.local_player()
        .and_then(|p| p.entity().is_shift_key_down(host))
        == Some(true)
}

fn clicked(host: &mut dyn ServerHost, event: &UseOnEvent<'_>) -> Option<()> {
    let player = crate::glue::player_of(&*host, event.player)?;
    if sneaking(&*host, player) || event.hand == Hand::Off {
        return None;
    }
    let entity = player.entity();
    let yaw = entity
        .head_yaw(&*host)
        .or_else(|| entity.rotation(&*host).map(|r| r[0]))?;
    let (p, f) = (event.pos, event.face);
    let at = [p[0] + f[0], p[1] + f[1], p[2] + f[2]];
    let mut stack = event.stack.clone();
    let mut w = wand(&stack);
    w.clicked(at, symmetry::faces_z(yaw), yaw);
    set_wand(&mut stack, &w);
    if !set_held(host, player, event.hand, Some(stack)) {
        return None;
    }
    sync_player(host, player, true);
    Some(())
}

fn flag(t: Option<&Tag>) -> bool {
    matches!(t, Some(Tag::Byte(b)) if *b != 0)
}

fn text(t: Option<&Tag>) -> Option<String> {
    match t {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// The wand's mirror and its `SYMMETRY_WAND_ENABLE` (`checkComponents`: an empty mirror at the
/// origin, disabled, when it has none).
pub(super) fn wand(stack: &ItemStack) -> Wand {
    let c = custom(stack);
    let Some(Tag::Compound(m)) = c.get(&MIRROR_KEY.into()) else {
        return Wand::blank();
    };
    let position = match m.get(&"position".into()) {
        Some(Tag::List(v)) if v.len() == 3 => {
            let f = |t: &Tag| match t {
                Tag::Double(b) => crate::glue::finite_f64(f64::from_bits(*b)),
                _ => 0.0,
            };
            [f(&v[0]), f(&v[1]), f(&v[2])]
        }
        _ => [0.0; 3],
    };
    let mut w = Wand {
        kind: Kind::parse(&text(m.get(&"type".into())).unwrap_or_default()),
        orientation: 0,
        position,
        mirror_enable: flag(m.get(&"enable".into())),
        enabled: flag(c.get(&ENABLE_KEY.into())),
    };
    let orientation = match m.get(&"orientation_index".into()) {
        Some(Tag::Int(i)) => (*i).max(0) as usize,
        _ => 0,
    };
    w.set_orientation(orientation);
    w
}

fn set_wand(stack: &mut ItemStack, w: &Wand) {
    let m = Compound::from([
        ("orientation_index".into(), Tag::Int(w.orientation as i32)),
        (
            "position".into(),
            Tag::List(
                w.position
                    .iter()
                    .map(|v| Tag::Double(v.to_bits()))
                    .collect(),
            ),
        ),
        ("type".into(), Tag::String(w.kind.name().into())),
        ("enable".into(), Tag::Byte(i8::from(w.mirror_enable))),
    ]);
    set_custom(
        stack,
        &[
            (MIRROR_KEY, Some(Tag::Compound(m))),
            (ENABLE_KEY, Some(Tag::Byte(i8::from(w.enabled)))),
        ],
    );
}

/// The wands in the hotbar (`SymmetryHandler`: every hotbar slot holding one).
fn hotbar_wands(host: &dyn Host, player: PlayerRef) -> Vec<Wand> {
    player
        .inventory_slots(host)
        .unwrap_or_default()
        .iter()
        .filter(|(slot, s)| *slot < 9 && is(Some(s), Item::WandOfSymmetry))
        .map(|(_, s)| wand(s))
        .collect()
}

/// `SymmetryWandItem.presentInHotbar`: a wand in the hotbar, turned on or not.
pub(in crate::glue) fn present_in_hotbar(host: &dyn Host, player: PlayerRef) -> bool {
    !hotbar_wands(host, player).is_empty()
}

/// `state` turned as a mirror turns it.
fn turned(host: &dyn Host, state: BlockState, turns: &[symmetry::Turn]) -> BlockState {
    let Some(text) = host.block_state_string(state) else {
        return state;
    };
    let (name, own) = states::split(&text);
    let before: BTreeMap<String, String> = own
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let mut props = before.clone();
    for t in turns {
        t.apply(name, &mut props);
    }
    let facts = host.block_states();
    let mut next = state;
    for (k, v) in &props {
        if before.get(k) != Some(v) {
            next = next.with(&facts, k, v).unwrap_or(next);
        }
    }
    next
}

/// `BlockHelper.getRequiredItem`: the item a block of `state` is paid with; none for a block
/// without one.
fn required(host: &dyn Host, state: BlockState) -> Option<ItemKey> {
    let own = own_item(host, state)?;
    match symmetry::required_item(&own.name(host)) {
        Some(id) => host.item_key(&Identifier::parse(id).ok()?),
        None => Some(own),
    }
}

/// `BlockHelper.findAndRemoveInInventory`: the items of a block of `state`, the selected slot's
/// first. None when the player can't pay; what was taken, to give it back.
fn pay(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    state: BlockState,
) -> Option<Vec<(Slot, ItemStack)>> {
    let item = required(&*host, state)?;
    let text = host.block_state_string(state)?;
    let (name, own) = states::split(&text);
    let props: BTreeMap<String, String> = own
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let mut left = symmetry::cost(name, &props);
    let selected = player
        .selected_slot(&*host)
        .and_then(|s| u32::try_from(s).ok());
    let mut stacks = player.inventory_slots(&*host).unwrap_or_default();
    stacks.retain(|(_, s)| s.item() == item && !holds_something(s));
    stacks.sort_by_key(|(i, _)| (Some(*i) != selected, *i));
    let mut plan = Vec::new();
    for (i, stack) in stacks {
        let take = stack.count().min(left);
        if take == 0 {
            break;
        }
        left -= take;
        plan.push((Slot::Inventory(i), stack, take));
    }
    if left > 0 {
        return None;
    }
    debit(host, player, plan)
}

/// Whether something in `stack` would be lost with it. A box that was placed and broken again
/// keeps an empty list, a toolbox its id: nothing is in those.
fn holds_something(stack: &ItemStack) -> bool {
    let id = UUID_KEY.into();
    stack.components().is_some_and(|c| {
        let kept = c.as_nbt();
        let mut found = symmetry::CONTENTS
            .iter()
            .filter_map(|k| kept.get(&(*k).into()));
        found.any(|tag| match tag {
            Tag::List(held) => !held.is_empty(),
            Tag::Compound(held) => held.keys().any(|k| *k != id),
            _ => true,
        })
    })
}

/// `CartAssemblerBlock.getRailBlock`: the rail a cart assembler of `state` stands for, turned as
/// it is; none for another block.
fn rail_of(host: &dyn Host, state: BlockState) -> Option<BlockState> {
    let text = host.block_state_string(state)?;
    let (name, props) = states::split(&text);
    if name != "create:cart_assembler" {
        return None;
    }
    let prop = |key: &str| props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let kind = RailType::read(prop("rail_type")?)?;
    let facts = host.block_states();
    let rail = host.block_state_id(kind.item())?;
    let rail = rail.with(&facts, "shape", prop("shape")?).ok()?;
    let backwards = rail.with(&facts, "backwards", prop("backwards")?);
    Some(backwards.unwrap_or(rail))
}

/// A mirrored block of `state` paid for: what stands there for it and what it took. A cart
/// assembler costs its rail too, and without an assembler the rail alone is placed.
fn buy(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    state: BlockState,
) -> Option<(BlockState, Vec<(Slot, ItemStack)>)> {
    let Some(rail) = rail_of(&*host, state) else {
        return Some((state, pay(host, player, state)?));
    };
    let mut paid = pay(host, player, rail)?;
    let state = match pay(host, player, state) {
        Some(more) => {
            paid.extend(more);
            state
        }
        None => rail,
    };
    Some((state, paid))
}

/// The player a placement or a break is by.
fn player_of(
    host: &mut dyn ServerHost,
    placer: Option<crate::platform::EntityRef>,
) -> Option<PlayerRef> {
    let uuid = placer?.uuid(host)?;
    host.player(uuid)
}

/// A block a player placed with enabled wands in the hotbar, whose mirror images wait for it.
struct Waiting {
    dim: usize,
    pos: [i32; 3],
    state: BlockState,
    player: u128,
    creative: bool,
    /// The enabled wands in the hotbar.
    wands: Vec<Wand>,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
    /// Whether the placement being told of is a mirror image.
    static IMAGE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the placement the game tells of now is a mirror image of one, asked about here.
pub(crate) fn placing_image() -> bool {
    IMAGE.get()
}

/// `SymmetryHandler.onBlockPlaced`. The game tells of a placement before it writes the block, and
/// drops the placement if a listener writes to the level: the mirror images wait for [`settle`].
pub(super) fn placed(host: &mut dyn ServerHost, event: &Placed) -> Option<()> {
    if event.cancelled {
        return None;
    }
    let player = player_of(host, event.placer)?;
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let mut wands = hotbar_wands(&*host, player);
    wands.retain(Wand::is_enabled);
    if wands.iter().all(|w| w.kind == Kind::Empty) {
        return None;
    }
    let waiting = Waiting {
        dim: level_index(&player.dimension(&*host)?.to_string())?,
        pos,
        state: event.state,
        player: player.uuid(),
        creative: creative(&*host, player),
        wands,
    };
    WAITING.with_borrow_mut(|w| w.push(waiting));
    Some(())
}

/// The level's tick: the blocks placed since the last one get their mirror images.
pub(super) fn settle(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<Waiting> =
        WAITING.with_borrow_mut(|w| w.extract_if(.., |p| p.dim == dim).collect());
    for p in mine {
        if lv.block_state(p.pos).map(|s| s.block()) == Some(p.state.block()) {
            mirror(lv, &p);
        }
    }
}

/// `SymmetryHandler.onBlockPlaced` once the placed block stands.
fn mirror(lv: &mut ServerLevel<'_>, placed: &Waiting) -> Option<()> {
    let player = lv.host.player(placed.player)?;
    apply(
        lv,
        player,
        placed,
        &mut Vec::new(),
        placed.pos,
        placed.state,
    )
}

/// `SymmetryWandItem.apply` of each wand not in `busy`: it copies the block put at `pos`,
/// turned, to its mirror images (creative: over anything; survival: only into replaceable,
/// breakable blocks, each paid for). In survival the game is told of each image, so the other
/// wands mirror it too (`SYMMETRY_WAND_SIMULATE` keeps a wand from its own images).
fn apply(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    placed: &Waiting,
    busy: &mut Vec<usize>,
    pos: [i32; 3],
    state: BlockState,
) -> Option<()> {
    // `BlockItem.BY_BLOCK`: the block has an item of its own.
    own_item(&*lv.host, state)?;
    let range = config::rules().max_symmetry_wand_range;
    for (i, w) in placed.wands.iter().enumerate() {
        if busy.contains(&i) || w.kind == Kind::Empty || !w.reaches(pos, range) {
            continue;
        }
        let mut targets = vec![pos];
        for copy in w.copies(pos, range) {
            let Some(image) = image(lv, player, placed.creative, state, &copy) else {
                continue;
            };
            targets.push(copy.pos);
            if !placed.creative {
                busy.push(i);
                let _ = apply(lv, player, placed, busy, copy.pos, image);
                busy.pop();
            }
        }
        send_effect(lv, w, &targets);
    }
    Some(())
}

/// One mirror image of a block of `state`, paid for and put down: its state, or None and nothing
/// taken.
fn image(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    creative: bool,
    state: BlockState,
    copy: &symmetry::Copy,
) -> Option<BlockState> {
    let pos = copy.pos;
    // `world.isUnobstructed(block, position, ..)`, of the block as it was placed.
    if obstructed(lv, state, pos) {
        return None;
    }
    let turned = turned(&*lv.host, state, &copy.turns);
    let fitted = lv.level.update_from_neighbour_shapes(lv.host, pos, turned);
    // What can't stand there became air: Create clears the place with it in creative.
    let to = fitted.ok().filter(|s| !is_air(&*lv.host, *s))?;
    if creative {
        return lv.replace_state(pos, to, update_all()).then_some(to);
    }
    let here = lv.block_state(pos)?;
    let facts = lv.host.block_states();
    let unbreakable = facts.destroy_speed(here).is_some_and(|h| h < 0.0);
    if facts.replaceable(here) != Some(true) || unbreakable {
        return None;
    }
    let (to, paid) = buy(lv.host, player, to)?;
    // `EventHooks.onBlockPlace`: a refusal keeps the items (Create takes them).
    if may_place(lv.host, player, pos, to) && lv.replace_state(pos, to, update_all()) {
        return Some(to);
    }
    refund(lv.host, player, paid);
    None
}

/// `EventHooks.onBlockPlace`, asked before `state` is there: whether every mod lets `player` place it
/// at `pos`. Create's blocks aren't told that a player placed them (`setPlacedBy`).
pub(crate) fn may_place(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    pos: [i32; 3],
    state: BlockState,
) -> bool {
    /// Ends with the asking, also when a mod's handler panics.
    struct Asking;
    impl Drop for Asking {
        fn drop(&mut self) {
            IMAGE.set(false);
        }
    }
    IMAGE.set(true);
    let _asking = Asking;
    player.place_canceled(host, pos, BlockFace::Up, state) == Some(false)
}

/// `Level.isUnobstructed` denied: an entity that blocks building meets the collision shape
/// `state` would have at `pos`.
pub(crate) fn obstructed(lv: &ServerLevel<'_>, state: BlockState, pos: [i32; 3]) -> bool {
    lv.level.is_unobstructed(&*lv.host, pos, state) == Ok(false)
}

/// `SymmetryEffectPacket`: the mirror's block and those placed or broken, to the players near
/// enough to heed it.
fn send_effect(lv: &mut ServerLevel<'_>, wand: &Wand, targets: &[[i32; 3]]) {
    let mirror = wand.position.map(|v| v.floor() as i32);
    let mut near = lv.players();
    near.retain(|p| {
        let at = p.entity().position(&*lv.host);
        at.is_some_and(|at| {
            let d = [0, 1, 2].map(|i| at[i] - f64::from(mirror[i]));
            d.iter().map(|v| v * v).sum::<f64>().sqrt() <= EFFECT_RANGE
        })
    });
    let data: Vec<u8> = std::iter::once(&mirror)
        .chain(targets)
        .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes()))
        .collect();
    net::send_to_players(lv.host, &near, EFFECT, &data);
}

/// Whether `state` is air (`BlockState.isAir`).
fn is_air(host: &dyn Host, state: BlockState) -> bool {
    crate::glue::is_air(state.block().name(host).as_str())
}

/// `SymmetryHandler.onBlockDestroyed` → `SymmetryWandItem.remove`: the mirror images of the
/// broken block break too (in survival only where the same block stands, its drops falling at
/// the broken block as Create drops them).
pub(super) fn broken(host: &mut dyn ServerHost, event: &BreakBlockEvent<'_>) -> Option<()> {
    let player = host.players().acting_player()?;
    let wands = hotbar_wands(&*host, player);
    if wands.is_empty() {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let creative = creative(&*host, player);
    let tool = held(&*host, player, Hand::Main);
    let mut lv = ServerLevel::new(host, &dimension)?;
    let og = event.state.block();
    let at = event.pos.map(|v| f64::from(v) + 0.5);
    let range = config::rules().max_symmetry_wand_range;
    for w in wands {
        if !w.is_enabled() || w.kind == Kind::Empty || !w.reaches(event.pos, range) {
            continue;
        }
        let mut targets = vec![event.pos];
        for copy in w.copies(event.pos, range) {
            let p = copy.pos;
            let Some(here) = lv.block_state(p) else {
                continue;
            };
            if (!creative && here.block() != og) || is_air(&*lv.host, here) {
                continue;
            }
            targets.push(p);
            let drops = lv
                .destroy_block_by(p, !creative, tool.as_ref(), Some(player.entity()), true)
                .unwrap_or_default();
            for d in drops {
                let _ = lv.level.spawn_item_with_motion(
                    &mut *lv.host,
                    at[0],
                    at[1],
                    at[2],
                    d,
                    [0.0; 3],
                    10,
                );
            }
        }
        send_effect(&mut lv, &w, &targets);
    }
    Some(())
}

/// `ConfigureSymmetryWandPacket.handle`: the screen's mirror into the wand still in that hand
/// (`configureSettings`), where the wand's mirror stands (the origin for an empty one).
pub(super) fn configure(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(Configure {
        hand,
        kind,
        orientation,
    }) = Configure::decode(data)
    else {
        return;
    };
    let Some(mut stack) = held(&*host, player, hand) else {
        return;
    };
    if !is(Some(&stack), Item::WandOfSymmetry) || kind == Kind::Empty {
        return;
    }
    let mut w = wand(&stack);
    w.kind = kind;
    w.set_orientation(orientation);
    set_wand(&mut stack, &w);
    if set_held(host, player, hand, Some(stack)) {
        sync_player(host, player, true);
    }
}

// ---------------------------------------------------------------------------------------------
// The mirrors a client draws

/// Server to client: a mirror's block, then the blocks placed or broken through it.
pub(super) const EFFECT: &str = "create:symmetry_effect";

/// How far from the mirror a client heeds [`EFFECT`].
const EFFECT_RANGE: f64 = 100.0;

/// Server to client: the enabled mirrors of the wands in the player's hotbar.
pub(super) const MIRRORS: &str = "create:symmetry_mirrors";

/// A mirror as drawn: its type, orientation and place.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    kind: Kind,
    orientation: usize,
    position: [f64; 3],
}

fn encode(mirrors: &[Shown]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + mirrors.len() * 26);
    out.push(mirrors.len().min(9) as u8);
    for m in mirrors.iter().take(9) {
        out.push(Kind::ALL.iter().position(|k| *k == m.kind).unwrap_or(0) as u8);
        out.push(m.orientation.min(255) as u8);
        for v in m.position {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

fn decode(data: &[u8]) -> Option<Vec<Shown>> {
    let (&n, mut rest) = data.split_first()?;
    let mut out = Vec::new();
    for _ in 0..n {
        let (head, tail) = rest.split_at_checked(26)?;
        let f = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&head[2 + 8 * i..10 + 8 * i]);
            crate::glue::finite_f64(f64::from_le_bytes(b))
        };
        out.push(Shown {
            kind: *Kind::ALL.get(usize::from(head[0]))?,
            orientation: usize::from(head[1]),
            position: [f(0), f(1), f(2)],
        });
        rest = tail;
    }
    rest.is_empty().then_some(out)
}

thread_local! {
    /// On the server: what each player's client was last sent.
    static SENT: PerClient<Vec<Shown>> = PerClient::default();
}

/// The enabled, non-empty mirrors of the wands in `player`'s hotbar.
fn shown(host: &dyn Host, player: PlayerRef) -> Vec<Shown> {
    hotbar_wands(host, player)
        .into_iter()
        .filter(|w| w.is_enabled() && w.kind != Kind::Empty)
        .map(|w| Shown {
            kind: w.kind,
            orientation: w.orientation,
            position: w.position,
        })
        .collect()
}

/// Sends `player`'s client its mirrors when they changed (or always, `force`).
fn sync_player(host: &mut dyn ServerHost, player: PlayerRef, force: bool) {
    let now = shown(&*host, player);
    tell(host, player, &now, force);
}

fn tell(host: &mut dyn ServerHost, player: PlayerRef, now: &Vec<Shown>, force: bool) {
    if SENT.with(|s| s.tell(player, now)) || force {
        net::send_latest_to_players(host, &[player], MIRRORS, &[], &encode(now));
    }
}

/// Every ten ticks, the mirrors of the level's players to their clients, when they changed.
pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    if lv.game_time() % 10 != 0 {
        return;
    }
    for player in lv.players() {
        sync_player(lv.host, player, false);
    }
}

pub(super) fn world_closed() {
    SENT.with(PerClient::clear);
    WAITING.with_borrow_mut(Vec::clear);
}

/// The mirrors' models (`AllPartialModels.SYMMETRY_*`), registered as standalone models.
pub(super) const MODELS: [&str; 3] = [
    "create:block/symmetry_effect/plane",
    "create:block/symmetry_effect/crossplane",
    "create:block/symmetry_effect/tripleplane",
];

/// The client's view of the mirrors.
#[derive(Default)]
struct Client {
    mirrors: Vec<Shown>,
    models: HashMap<&'static str, ModelRef>,
    ticks: u64,
    rng: Option<Rng>,
}

thread_local! {
    static CLIENT: RefCell<Client> = RefCell::new(Client::default());
}

static END_ROD: std::sync::OnceLock<ParticleKey> = std::sync::OnceLock::new();
static DUST: std::sync::OnceLock<ParticleKey> = std::sync::OnceLock::new();

pub(super) fn register(r: &mut dyn crate::platform::Registrar) {
    let _ = END_ROD.set(r.particle_key("minecraft:end_rod"));
    let _ = DUST.set(r.particle_key("minecraft:dust"));
}

/// `model_baking_completed`: the models looked up once, until the next bake.
pub(super) fn models_baked(host: &dyn ClientHost) {
    let mut found = HashMap::new();
    for id in MODELS {
        let model = Identifier::parse(id)
            .ok()
            .and_then(|i| host.render_assets().model(&i).ok());
        match model {
            Some(m) => {
                found.insert(id, m);
            }
            None => crate::create_log!("[create] the symmetry mirror's model {id} is missing"),
        }
    }
    CLIENT.with_borrow_mut(|c| c.models = found);
}

pub(super) fn reset() {
    CLIENT.with_borrow_mut(|c| {
        c.mirrors.clear();
        c.ticks = 0;
    });
}

/// `SymmetryEffectPacket.handle`: white dust from the mirror to each block placed or broken.
fn show_effect(host: &mut dyn ClientHost, data: &[u8]) {
    let mut places = data.as_chunks::<12>().0.iter().map(|p| {
        let v = |i: usize| i32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
        [v(0), v(4), v(8)]
    });
    let (Some(mirror), Some(&dust), Some(&end_rod)) = (places.next(), DUST.get(), END_ROD.get())
    else {
        return;
    };
    let white = ParticleOptions::dust(dust, [1.0; 3], 1.0);
    let rod = ParticleOptions::simple(end_rod);
    let fall = || CLIENT.with_borrow_mut(|c| f64::from(random(&mut c.rng).next_float()));
    for to in places {
        let (dusts, rods) = symmetry::effect(mirror, to);
        for at in dusts {
            host.add_particle(&white, at, [0.0, fall() * -40.0, 0.0]);
        }
        for at in rods {
            host.add_particle(&rod, at, [0.0, fall() / 32.0, 0.0]);
        }
    }
}

pub(super) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel == EFFECT {
        show_effect(host, data);
        return true;
    }
    if channel != MIRRORS {
        return false;
    }
    if let Some(m) = decode(data) {
        CLIENT.with_borrow_mut(|c| c.mirrors = m);
    }
    true
}

/// The particles' random numbers.
fn random(rng: &mut Option<Rng>) -> &mut Rng {
    rng.get_or_insert_with(|| Rng::new(0x5EED_5133))
}

/// `SymmetryHandler.onClientTick`: every ten ticks, an end rod particle rising from near the
/// middle of each mirror's block, a quarter up.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let Some(&end_rod) = END_ROD.get() else {
        return;
    };
    let puffs = CLIENT.with_borrow_mut(|c| {
        c.ticks += 1;
        if c.ticks % 10 != 0 || c.mirrors.is_empty() {
            return Vec::new();
        }
        let rng = random(&mut c.rng);
        c.mirrors
            .iter()
            .map(|m| {
                let ox = (f64::from(rng.next_float()) - 0.5) * 0.3;
                let oz = (f64::from(rng.next_float()) - 0.5) * 0.3;
                let up = f64::from(rng.next_float()) / 8.0;
                (
                    [
                        m.position[0] + 0.5 + ox,
                        m.position[1] + 0.25,
                        m.position[2] + 0.5 + oz,
                    ],
                    up,
                )
            })
            .collect()
    });
    for (at, up) in puffs {
        host.add_particle(&ParticleOptions::simple(end_rod), at, [0.0, up, 0.0]);
    }
}

/// `applyModelTransform`'s turn about the block's middle, as a row-major 3×4 transform.
fn model_turn(degrees: f32) -> [f32; 12] {
    let (s, c) = degrees.to_radians().sin_cos();
    [
        c,
        0.0,
        s,
        0.5 - 0.5 * c - 0.5 * s,
        0.0,
        1.0,
        0.0,
        0.0,
        -s,
        0.0,
        c,
        0.5 + 0.5 * s - 0.5 * c,
    ]
}

/// `SymmetryHandler.onRenderWorld`: each mirror's model over its block, `sin(t / 16) / 5`
/// plus 0.2 up, turned to its orientation.
pub(super) fn submit_custom_geometry(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
) {
    CLIENT.with_borrow(|c| {
        if c.mirrors.is_empty() {
            return;
        }
        let t = event.view.game_time as f64 + f64::from(event.view.partial_tick);
        let bob = (t / 16.0).sin() / 5.0;
        let level = host.level(host.dimension());
        for m in &c.mirrors {
            let Some((id, degrees)) = m.kind.model(m.orientation) else {
                continue;
            };
            let Some(&model) = c.models.get(id) else {
                continue;
            };
            let block = m.position.map(|v| v.floor() as i32);
            let light = level
                .and_then(|l| {
                    let b = l.brightness(host, LightLayer::Block, block)?;
                    let s = l.brightness(host, LightLayer::Sky, block)?;
                    LightCoords::new(b.clamp(0, 15) as u8, s.clamp(0, 15) as u8)
                })
                .unwrap_or(LightCoords::new(0, 15).unwrap_or(LightCoords::FULL_BRIGHT));
            let origin = [
                f64::from(block[0]),
                f64::from(block[1]) + bob + 0.2,
                f64::from(block[2]),
            ];
            let instance = ModelInstance::new(
                origin,
                model_turn(degrees),
                0xFFFF_FFFF,
                light,
                Overlay::NONE,
            );
            if let Err(e) = event.draw.draw_model_instances(model, &[instance]) {
                crate::create_log!("[create] the symmetry mirror could not be drawn: {e:?}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{
        AIR, ASSEMBLER_NORTH_SOUTH, GRASS, STONE, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;
    use crate::platform::{BlockPos, GameMode, prelude::PlayersHost as _};

    #[test]
    fn a_client_that_started_over_is_told_its_mirrors_again() {
        let now = vec![Shown {
            kind: Kind::Plane,
            orientation: 0,
            position: [0.0; 3],
        }];
        crate::glue::clients::tests::told_again(MIRRORS, |s, p| tell(s, p, &now, false));
    }

    #[test]
    fn mirrors_cross_the_wire() {
        let m = vec![
            Shown {
                kind: Kind::CrossPlane,
                orientation: 1,
                position: [1.0, -64.0, 30_000_000.0],
            },
            Shown {
                kind: Kind::Plane,
                orientation: 0,
                position: [0.0; 3],
            },
        ];
        assert_eq!(decode(&encode(&m)), Some(m));
        assert_eq!(decode(&[1, 0]), None);
        assert_eq!(decode(&encode(&[])), Some(Vec::new()));
    }

    #[test]
    fn a_quarter_turn_keeps_the_block_in_place() {
        let t = model_turn(90.0);
        // The corner (0, 0, 0) goes to (0, 0, 1), (1, 0, 0) to (0, 0, 0).
        let apply = |p: [f32; 3]| {
            [0, 1, 2]
                .map(|r| t[4 * r] * p[0] + t[4 * r + 1] * p[1] + t[4 * r + 2] * p[2] + t[4 * r + 3])
        };
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        assert!(near(apply([0.0, 0.0, 0.0]), [0.0, 0.0, 1.0]));
        assert!(near(apply([1.0, 0.0, 0.0]), [0.0, 0.0, 0.0]));
    }

    /// The player's own block is told of, then written, then its mirror images follow.
    #[test]
    fn a_placed_block_stays_and_its_mirror_image_is_paid_for_after_it() {
        isolated_assembly(
            "glue::items::symmetry::tests::a_placed_block_stays_and_its_mirror_image_is_paid_for_after_it",
            || {
                let (mut s, world) = TestServer::with_carts(&[], super::super::resolve_keys);
                with_test_world(world, || {
                    let stone = s.state(STONE);
                    let mut wand = s.stack(symmetry::WAND, 1);
                    set_wand(
                        &mut wand,
                        &Wand {
                            kind: Kind::Plane,
                            orientation: 0,
                            position: [50.0, 64.0, 50.0],
                            mirror_enable: true,
                            enabled: true,
                        },
                    );
                    let two = s.stack(STONE, 2);
                    s.block_items.push((stone.block(), two.item()));
                    s.join(PLAYER);
                    let set = |s: &mut TestServer, slot, stack: Option<ItemStack>| {
                        let player = s.player(PLAYER).unwrap();
                        player.set_inventory_slot(s, slot, stack).unwrap();
                    };
                    let held = |s: &TestServer| {
                        let slots = s.player(PLAYER).unwrap().inventory_slots(s).unwrap();
                        slots
                            .iter()
                            .find(|(i, _)| *i == 0)
                            .map_or(0, |(_, s)| s.count())
                    };
                    s.act(PLAYER, Some(&two));
                    set(&mut s, 1, Some(wand));
                    let place = |s: &mut TestServer, pos: [i32; 3], written: bool| {
                        let mut event = Placed {
                            placer: Some(s.player(PLAYER).unwrap().entity()),
                            pos: BlockPos {
                                x: pos[0],
                                y: pos[1],
                                z: pos[2],
                            },
                            state: stone,
                            cancelled: false,
                        };
                        let before = (s.writes.len(), held(s));
                        let _ = crate::glue::items::Items.entity_place(s, &mut event);
                        assert_eq!((s.writes.len(), held(s)), before, "nothing yet");
                        if written {
                            s.blocks.insert(pos, stone);
                        }
                    };
                    // Two in hand: one placed (the game's), one for the image.
                    place(&mut s, [50, 64, 52], true);
                    set(&mut s, 0, two.clone().shrink(1));
                    crate::glue::items::Items.level_tick(&mut s.level());
                    assert_eq!(s.blocks.get(&[50, 64, 48]), Some(&stone));
                    assert_eq!(held(&s), 0);
                    // The last one in hand is the player's own block: none left for the image.
                    set(&mut s, 0, two.clone().shrink(1));
                    place(&mut s, [50, 64, 53], true);
                    set(&mut s, 0, None);
                    crate::glue::items::Items.level_tick(&mut s.level());
                    assert_eq!(s.blocks.get(&[50, 64, 47]), None);
                    // A placement that did not happen has no image.
                    set(&mut s, 0, Some(two));
                    place(&mut s, [50, 64, 54], false);
                    crate::glue::items::Items.level_tick(&mut s.level());
                    assert_eq!(s.blocks.get(&[50, 64, 46]), None);
                    assert_eq!(held(&s), 2);
                    // An image that can't stand where it would be costs nothing, and what is
                    // there stays.
                    let (grass, air) = (s.state(GRASS), s.state(AIR));
                    s.blocks.insert([50, 64, 46], grass);
                    s.fitted.push((stone, air));
                    place(&mut s, [50, 64, 54], true);
                    crate::glue::items::Items.level_tick(&mut s.level());
                    assert_eq!(s.blocks.get(&[50, 64, 46]), Some(&grass));
                    assert_eq!(held(&s), 2);
                    s.fitted.clear();
                    // Creative pays nothing.
                    s.set_game_mode(PLAYER, GameMode::Creative);
                    place(&mut s, [50, 64, 55], true);
                    crate::glue::items::Items.level_tick(&mut s.level());
                    assert_eq!(s.blocks.get(&[50, 64, 45]), Some(&stone));
                    assert_eq!(held(&s), 2);
                });
            },
        );
    }

    const FARMLAND: &str = "minecraft:farmland[moisture=0]";
    const CANDLES: &str = "minecraft:candle[candles=3,lit=false,waterlogged=false]";
    const STAIRS: [&str; 2] = [
        "minecraft:oak_stairs[facing=south,half=bottom,shape=straight]",
        "minecraft:oak_stairs[facing=north,half=bottom,shape=straight]",
    ];
    const RAIL: &str = "minecraft:rail[shape=north_south,waterlogged=false]";
    const PLAYER: u128 = 7;
    /// Where the player places, and its images in the mirrors north and west of it.
    const AT: [i32; 3] = [52, 64, 52];
    const NORTH: [i32; 3] = [52, 64, 48];
    const WEST: [i32; 3] = [48, 64, 52];
    const BOTH: [i32; 3] = [48, 64, 48];

    fn mirror_at(host: &TestServer, orientation: usize) -> ItemStack {
        let mut stack = host.stack_of(symmetry::WAND, 1);
        let wand = Wand {
            kind: Kind::Plane,
            orientation,
            position: [50.0, 64.0, 50.0],
            mirror_enable: true,
            enabled: true,
        };
        set_wand(&mut stack, &wand);
        stack
    }

    fn wand_game(test: &str, run: impl FnOnce(&mut TestServer)) {
        isolated_assembly(&format!("glue::items::symmetry::tests::{test}"), || {
            let mut blocks = [FARMLAND, CANDLES, RAIL].map(|b| (b, 0)).to_vec();
            blocks.extend([(STAIRS[0], 0), (STAIRS[1], 1)]);
            let items = [
                symmetry::WAND,
                "minecraft:dirt",
                "minecraft:candle",
                "minecraft:rail",
                "minecraft:oak_stairs",
                "minecraft:farmland",
                "create:cart_assembler",
            ];
            let (mut s, world) = TestServer::with_extra_states_and_items(&blocks, &items, |r| {
                super::super::resolve_keys(r);
                for b in [FARMLAND, CANDLES, RAIL, STAIRS[0]] {
                    r.block_key(states::split(b).0);
                }
            });
            with_test_world(world, || {
                let placed = [FARMLAND, CANDLES, RAIL, STAIRS[0], ASSEMBLER_NORTH_SOUTH];
                for state in [&placed[..], &[STONE]].concat() {
                    let item = s.stack_of(states::split(state).0, 1).item();
                    let pair = (s.state(state).block(), item);
                    s.block_items.push(pair);
                }
                s.join(PLAYER);
                run(&mut s);
            });
        });
    }

    /// The blocks at the images and what is left of `pays` once `state` is placed at [`AT`].
    fn place(
        s: &mut TestServer,
        mirrors: usize,
        state: &str,
        pays: &[ItemStack],
    ) -> (Vec<Option<String>>, Vec<u32>) {
        s.empty(PLAYER);
        s.act(PLAYER, None);
        let player = s.player(PLAYER).unwrap();
        for (i, stack) in pays.iter().enumerate() {
            player
                .set_inventory_slot(s, i as u32, Some(stack.clone()))
                .unwrap();
        }
        for i in 0..mirrors {
            let wand = mirror_at(s, i);
            player
                .set_inventory_slot(s, 7 + i as u32, Some(wand))
                .unwrap();
        }
        let state = s.state(state);
        for pos in [AT, NORTH, WEST, BOTH] {
            s.blocks.remove(&pos);
        }
        let mut event = Placed {
            placer: Some(player.entity()),
            pos: BlockPos {
                x: AT[0],
                y: AT[1],
                z: AT[2],
            },
            state,
            cancelled: false,
        };
        let _ = crate::glue::items::Items.entity_place(s, &mut event);
        s.blocks.insert(AT, state);
        crate::glue::items::Items.level_tick(&mut s.level());
        let stands = [NORTH, WEST, BOTH].map(|p| {
            let state = s.blocks.get(&p)?;
            (&*s as &dyn Host).block_state_string(*state)
        });
        let slots = player.inventory_slots(s).unwrap();
        let left = (0..pays.len()).map(|i| {
            let mut found = slots.iter().filter(|(slot, _)| *slot == i as u32);
            found.next().map_or(0, |(_, s)| s.count())
        });
        (stands.to_vec(), left.collect())
    }

    /// `BlockHelper.getRequiredItem`: farmland is paid with dirt.
    #[test]
    fn a_mirrored_block_costs_the_item_create_takes_and_all_of_it() {
        wand_game(
            "a_mirrored_block_costs_the_item_create_takes_and_all_of_it",
            |s| {
                let dirt = s.stack_of("minecraft:dirt", 3);
                let (stands, left) = place(s, 1, FARMLAND, &[dirt]);
                assert_eq!(stands.iter().flatten().count(), 1);
                assert_eq!(left, [2]);
                // Three candles in one block: two pay for no part of them.
                for (count, placed, rest) in [(2, 0, 2), (3, 1, 0), (5, 1, 2)] {
                    let candles = s.stack_of("minecraft:candle", count);
                    let (stands, left) = place(s, 1, CANDLES, &[candles]);
                    assert_eq!(stands.iter().flatten().count(), placed, "{count}");
                    assert_eq!(left, [rest], "{count}");
                }
            },
        );
    }

    /// What is in a stack is not lost with it.
    #[test]
    fn a_stack_that_holds_something_pays_for_no_mirrored_block() {
        wand_game(
            "a_stack_that_holds_something_pays_for_no_mirrored_block",
            |s| {
                let mut full = s.stack_of(STONE, 1);
                set_custom(&mut full, &[("Kept", Some(Tag::Byte(1)))]);
                let (stands, left) = place(s, 1, STONE, std::slice::from_ref(&full));
                assert_eq!((stands.iter().flatten().count(), left), (0, vec![1]));
                let plain = s.stack_of(STONE, 1);
                let (stands, left) = place(s, 1, STONE, &[full, plain]);
                assert_eq!((stands.iter().flatten().count(), left), (1, vec![1, 0]));
                // Placed and broken again, with nothing in it.
                let mut toolbox = s.stack_of(STONE, 1);
                let id = Tag::IntArray(vec![1, 2, 3, 4]);
                set_custom(&mut toolbox, &[(UUID_KEY, Some(id))]);
                let mut emptied = s.stack_of(STONE, 1);
                let none = Compound::from([("minecraft:container".into(), Tag::List(Vec::new()))]);
                emptied.apply_components(&none).unwrap();
                for stack in [toolbox, emptied] {
                    let (stands, left) = place(s, 1, STONE, std::slice::from_ref(&stack));
                    let paid = (stands.iter().flatten().count(), left);
                    assert_eq!(paid, (1, vec![0]), "{stack:?}");
                }
            },
        );
    }

    /// `SymmetryHandler.onBlockPlaced` hears of each mirrored block too, so a second wand
    /// mirrors it; `SYMMETRY_WAND_SIMULATE` keeps a wand from its own.
    #[test]
    fn two_crossing_wands_fill_all_four_corners_and_each_is_paid_once() {
        wand_game(
            "two_crossing_wands_fill_all_four_corners_and_each_is_paid_once",
            |s| {
                for (count, placed, rest) in [(5, 3, 2), (3, 3, 0), (2, 2, 0), (0, 0, 0)] {
                    let stone = match count {
                        0 => vec![],
                        n => vec![s.stack_of(STONE, n)],
                    };
                    let (stands, left) = place(s, 2, STONE, &stone);
                    assert_eq!(stands.iter().flatten().count(), placed, "{count}");
                    assert_eq!(left.first().copied().unwrap_or(0), rest, "{count}");
                }
                // No event in creative, so no fourth.
                s.set_game_mode(PLAYER, GameMode::Creative);
                let (stands, _) = place(s, 2, STONE, &[]);
                let stone = Some(STONE.to_owned());
                assert_eq!(stands, [stone.clone(), stone, None]);
            },
        );
    }

    /// `world.isUnobstructed(block, position, ..)` asks about the block as it was placed; a
    /// protection's refusal keeps the items.
    #[test]
    fn an_image_in_the_way_or_refused_costs_nothing() {
        wand_game("an_image_in_the_way_or_refused_costs_nothing", |s| {
            let [south, north] = STAIRS.map(|b| s.state(b));
            let asked = [(NORTH, north)];
            for (what, in_the_way, refused, stands, asked) in [
                ("as placed", Some(south), false, false, &[][..]),
                ("as turned", Some(north), false, true, &asked),
                ("refused", None, true, false, &asked),
            ] {
                s.in_the_way_of = in_the_way.map(|b| (NORTH, b)).into_iter().collect();
                s.protected = refused.then_some(NORTH).into_iter().collect();
                s.asked_to_place.clear();
                let pays = s.stack_of("minecraft:oak_stairs", 5);
                let (put, left) = place(s, 1, STAIRS[0], &[pays]);
                let image = stands.then(|| STAIRS[1].to_owned());
                assert_eq!(
                    (put, left),
                    (vec![image, None, None], vec![5 - u32::from(stands)]),
                    "{what}"
                );
                assert_eq!(s.asked_to_place, asked, "{what}");
            }
            assert!(!placing_image());
        });
    }

    #[test]
    fn a_handler_that_panics_leaves_no_image_being_placed() {
        wand_game("a_handler_that_panics_leaves_no_image_being_placed", |s| {
            s.placing_panics = true;
            let player = s.player(PLAYER).unwrap();
            let stone = s.state(STONE);
            let asked = std::panic::AssertUnwindSafe(|| may_place(s, player, NORTH, stone));
            assert!(std::panic::catch_unwind(asked).is_err());
            assert!(!placing_image());
        });
    }

    /// `SymmetryWandItem.apply`: a cart assembler takes its rail too, and is only the rail
    /// without an assembler to pay with.
    #[test]
    fn a_mirrored_cart_assembler_costs_its_rail_too() {
        wand_game("a_mirrored_cart_assembler_costs_its_rail_too", |s| {
            for (rails, assemblers, stands, rest) in [
                (2, 2, Some("create:cart_assembler"), [1, 1]),
                (2, 0, Some("minecraft:rail"), [1, 0]),
                (0, 2, None, [0, 2]),
            ] {
                let pays = [
                    ("minecraft:rail", rails),
                    ("create:cart_assembler", assemblers),
                ];
                let pays =
                    pays.map(|(id, n)| s.stack_of(if n == 0 { STONE } else { id }, n.max(1)));
                let (put, left) = place(s, 1, ASSEMBLER_NORTH_SOUTH, &pays);
                let name = put.iter().flatten().next().map(|b| states::split(b).0);
                assert_eq!(name, stands, "{rails} {assemblers}");
                for (i, n) in [rails, assemblers].into_iter().enumerate() {
                    assert_eq!(
                        left[i],
                        if n == 0 { 1 } else { rest[i] },
                        "{rails} {assemblers}"
                    );
                }
            }
        });
    }
}
