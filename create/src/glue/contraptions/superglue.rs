//! The super glue item (`SuperGlueSelectionHandler`, `SuperGlueSelectionPacket`,
//! `SuperGlueRemovalPacket`): a right click on a block picks the first corner, a second click
//! glues the area between them when the blocks there hold together (one charge of the glue
//! outside creative), sneaking or putting the glue away forgets the first corner, and a left
//! click takes off the area looked at. In the off hand it glues each block put down to the one
//! it is placed on (`SuperGlueHandler`). The areas are kept and saved as `actors` keeps them.
//!
//! Create picks the corners on its client; here the server does, and tells a player holding the
//! glue of their first corner and of the areas within the range Create's clients track them.
//! `glue_client` draws them.

use super::super::items::{creative, held, sneaking};
use super::super::persist::mark_unsaved;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::{center, found, glue_client, name_props, num, prop};
use crate::glue::clients::PerClient;
use crate::glue::names::Named as _;
use crate::glue::subsystem::Placed;
use crate::platform::{
    BlockShapeKind, BlockState, EquipmentSlot, Flow, Hand, Host, HostSide, InteractionResult,
    ItemPart, ParticleKey, ParticleOptions, PlayerRef, Registrar, RightClickBlockEvent, ServerHost,
    SoundSource, TriState, UseOnEvent,
};
use create_engine::Block;
use create_engine::contraption::glueable_faces;
use create_engine::glue::{self, Glue, OffHand, Sides};
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::sync::OnceLock;

pub const ITEM: &str = "create:super_glue";

/// The glue a player holding super glue or the schematic and quill sees: their first corner and
/// the areas within the range their client tracks. From a client, the area it takes off.
pub(super) const CHANNEL: &str = "create:glue";
/// `GlueEffectPacket`: the block and the face slime flies from.
pub(super) const EFFECT: &str = "create:glue_effect";

/// How far a client sees glue: the entity's tracking range, 10 chunks around the player
/// (`AllEntityTypes.SUPER_GLUE`, `AllEntityTypes.java:62`), whatever the height.
const TRACKING: [f64; 3] = [160.0, f64::INFINITY, 160.0];

/// `SuperGlueRemovalPacket.handle`'s range.
const REMOVES: f64 = 32.0;

/// A block put down where glue may have to do with it (`SuperGlueHandler`), waiting for the
/// level's tick: the game tells of a placement before it writes the block.
struct Waiting {
    dim: usize,
    pos: [i32; 3],
    state: BlockState,
    /// The face it is glued to, and the player whose off hand holds the glue.
    join: Option<([i32; 3], Dir, u128)>,
}

/// What a player's client is told of their selection.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub(super) enum Selection {
    None = 0,
    First = 1,
    /// The second corner was just taken.
    Confirmed = 2,
}

thread_local! {
    /// Each player's first corner (`firstPos`).
    static FIRST: PerClient<[i32; 3]> = PerClient::default();
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

static SLIME: OnceLock<ParticleKey> = OnceLock::new();

pub(super) fn forget() {
    WAITING.with_borrow_mut(Vec::clear);
}

/// Each player of the level holding the glue or the schematic and quill is told of their first
/// corner and the areas their client tracks, every half second (and at once when they change,
/// `send_glue`).
pub(in crate::glue) fn tick(lv: &mut ServerLevel<'_>) {
    settle(lv);
    forget_put_away(lv);
    if lv.game_time() % 10 != 0 {
        return;
    }
    for player in lv.players() {
        if sees_glue(&*lv.host, player) {
            send_glue(lv, player);
        }
    }
}

/// `SuperGlueSelectionHandler.tick` with something else in the main hand: `discard`.
fn forget_put_away(lv: &mut ServerLevel<'_>) {
    for player in lv.players() {
        if first_corner(player).is_some() && !is_glue(&*lv.host, player) {
            FIRST.with(|f| f.remove(player.uuid()));
            status(lv.host, player, "abort", None);
        }
    }
}

/// `player`'s first corner.
fn first_corner(player: PlayerRef) -> Option<[i32; 3]> {
    FIRST.with(|f| f.get(player))
}

/// `sendStatus` of `create.super_glue.<key>`.
fn status(host: &mut dyn ServerHost, player: PlayerRef, key: &str, colour: Option<u32>) {
    let _ = player.action_bar(host, glue_client::line(key, colour));
}

/// Tells `player` their first corner and the glue areas they track.
fn send_glue(lv: &mut ServerLevel<'_>, player: PlayerRef) {
    let first = first_corner(player);
    let selection = first.map_or(Selection::None, |_| Selection::First);
    send_selection(lv, player, selection, first);
}

fn send_selection(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    selection: Selection,
    corner: Option<[i32; 3]>,
) {
    let Some(at) = player.entity().position(&*lv.host) else {
        return;
    };
    let dim = lv.dim;
    let areas: Vec<Glue> = with_world(|w| {
        w.dims[dim]
            .glue
            .iter()
            .filter(|g| g.near(at, TRACKING))
            .copied()
            .collect()
    })
    .unwrap_or_default();
    let mut words = vec![selection as i32];
    words.extend(corner.unwrap_or_default());
    for g in &areas {
        words.extend(g.min);
        words.extend(g.max);
    }
    super::super::net::send_to_player(lv.host, player, CHANNEL, &bytes(&words));
}

pub(super) fn bytes(words: &[i32]) -> Vec<u8> {
    words.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub(super) fn words(data: &[u8]) -> Vec<i32> {
    let words = data.as_chunks::<4>().0.iter();
    words.map(|b| i32::from_le_bytes(*b)).collect()
}

/// `GlueEffectPacket` to `players`.
fn send_effect(lv: &mut ServerLevel<'_>, players: &[PlayerRef], pos: [i32; 3], d: Dir) {
    let face = Dir::ALL.iter().position(|x| *x == d).unwrap_or_default();
    let data = bytes(&[pos[0], pos[1], pos[2], face as i32]);
    super::super::net::send_to_players(lv.host, players, EFFECT, &data);
}

pub(super) fn register(r: &mut dyn Registrar) {
    let item = r.item_key(ITEM);
    r.item_part(item, GlueItem);
    let _ = SLIME.set(r.particle_key("minecraft:item_slime"));
    glue_client::register(r);
}

// ---------------------------------------------------------------------------------------------
// The off hand

/// `SuperGlueHandler.glueListensForBlockPlacement`. A write here would drop the placement, so
/// what it does waits for [`settle`].
pub(super) fn entity_place(host: &mut dyn ServerHost, event: &mut Placed) -> Flow {
    if event.cancelled {
        return Flow::Continue;
    }
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let Some(level) = event.placer.and_then(|e| e.level(&*host)) else {
        return Flow::Continue;
    };
    let dimension = level.dimension().id(&*host).map(str::to_owned);
    let Some(dim) = dimension.and_then(|d| crate::glue::world::level_index(&d)) else {
        return Flow::Continue;
    };
    let uuid = event.placer.and_then(|e| e.uuid(host));
    let player = uuid.and_then(|id| host.player(id));
    let join = match player.map(|p| (p, off_hand(&*host, level, p, pos, event.state))) {
        Some((p, OffHand::Join(on, face))) => Some((on, face, p.uuid())),
        _ => None,
    };
    let inside = with_world(|w| w.dims[dim].glue.iter().any(|g| g.contains(pos)));
    if join.is_some() || inside == Some(true) {
        WAITING.with_borrow_mut(|w| {
            w.push(Waiting {
                dim,
                pos,
                state: event.state,
                join,
            });
        });
    }
    Flow::Continue
}

/// `glueInOffHandAppliesOnBlockPlace` up to what it changes.
fn off_hand(
    host: &dyn ServerHost,
    level: crate::platform::LevelRef,
    player: PlayerRef,
    pos: [i32; 3],
    state: BlockState,
) -> OffHand {
    if !holds_glue(host, player, Hand::Off)
        || held(host, player, Hand::Main).is_some_and(|s| s.item().name(host) == "create:wrench")
    {
        return OffHand::Nothing;
    }
    // `getPlacedAgainst() == IPlacementHelper.ID`; and blocks the port puts down itself, which the
    // level holds already.
    if crate::glue::interaction::helpers::placing() || level.block_state(host, pos) == Some(state) {
        return OffHand::Nothing;
    }
    let entity = player.entity();
    let reach = host
        .living(entity)
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"));
    let (Some(eye), Some(look), Some(reach)) =
        (entity.eye_position(host), entity.view_vector(host), reach)
    else {
        return OffHand::Nothing;
    };
    let end = std::array::from_fn(|i| eye[i] + look[i] * reach);
    glue::off_hand(eye, end, pos, |p| {
        let mut boxes = Vec::new();
        if let Some(there) = level.block_state(host, p) {
            let _ = level.visit_block_shape(host, there, p, BlockShapeKind::Outline, &mut |b| {
                boxes.push(b);
                std::ops::ControlFlow::Continue(())
            });
        }
        boxes
    })
}

/// The blocks put down since the last tick that still stand: slime where glue already held them,
/// and the glue of the off hand.
fn settle(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<Waiting> =
        WAITING.with_borrow_mut(|w| w.extract_if(.., |p| p.dim == dim).collect());
    for p in mine {
        if lv.block_state(p.pos).map(|s| s.block()) != Some(p.state.block()) {
            continue;
        }
        let faces = with_world(|w| glue::glued_faces(&w.dims[dim].glue, p.pos)).unwrap_or(0);
        for d in Dir::ALL.into_iter().filter(|d| faces & d.bit() != 0) {
            let beside = create_engine::pos::saturating_add(p.pos, d.offset());
            if found(lv, beside).is_some_and(|f| f.necessary) {
                splash(lv, p.pos, d);
            }
        }
        if let Some((on, face, player)) = p.join {
            join(lv, on, face, player);
        }
    }
}

/// `GlueEffectPacket` to the players near enough to heed it.
fn splash(lv: &mut ServerLevel<'_>, pos: [i32; 3], d: Dir) {
    let mut near = lv.players();
    near.retain(|p| {
        let at = p.entity().position(&*lv.host);
        at.is_some_and(|at| (0..3).all(|i| (at[i] - f64::from(pos[i])).abs() < 101.0))
    });
    send_effect(lv, &near, pos, d);
}

/// The end of `glueInOffHandAppliesOnBlockPlace`: the block at `on` and the one put down on its
/// `face` are glued, for a charge of the glue `player` still has in the off hand.
fn join(lv: &mut ServerLevel<'_>, on: [i32; 3], face: Dir, player: u128) -> Option<()> {
    let player = lv.host.player(player)?;
    if !holds_glue(&*lv.host, player, Hand::Off) {
        return None;
    }
    let dim = lv.dim;
    if with_world(|w| glue::is_glued(&w.dims[dim].glue, on, face))?
        || sides(lv, on).glueable & face.bit() == 0
    {
        return None;
    }
    let to = create_engine::pos::saturating_add(on, face.offset());
    add(lv, Glue::span(on, to));
    wear(lv, player, EquipmentSlot::OffHand);
    splash(lv, on, face);
    if sees_glue(&*lv.host, player) {
        send_glue(lv, player);
    }
    Some(())
}

/// A new area in the level.
pub(super) fn add(lv: &mut ServerLevel<'_>, g: Glue) {
    let dim = lv.dim;
    with_world(|w| w.dims[dim].glue.push(g));
    let (cx, cz) = g.column();
    mark_unsaved(dim, [cx, cz]);
}

/// `/create glue` (`GlueCommand`), with `playPlaceSound`.
pub(in crate::glue) fn command_glue(lv: &mut ServerLevel<'_>, g: Glue) {
    add(lv, g);
    let at = [0, 1, 2].map(|i| {
        if i == 1 {
            g.min[1]
        } else {
            (g.min[i] + g.max[i] + 1).div_euclid(2)
        }
    });
    lv.level.play_sound(
        &mut *lv.host,
        "create:slime_added",
        center(at),
        SoundSource::Blocks,
        0.5,
        0.75,
        None,
    );
}

/// `CloneCommand.cloneGlue`: the glue in `area` again, `by` further on; how many.
pub(in crate::glue) fn clone_glue(lv: &mut ServerLevel<'_>, area: &Glue, by: [i32; 3]) -> i32 {
    let dim = lv.dim;
    let parts: Vec<Glue> = with_world(|w| {
        let all = w.dims[dim].glue.iter();
        all.filter_map(|g| g.cropped(area.min, area.max)).collect()
    })
    .unwrap_or_default();
    for g in &parts {
        add(lv, g.moved(by));
    }
    parts.len() as i32
}

/// One charge of the glue in `slot`, outside creative.
fn wear(lv: &mut ServerLevel<'_>, player: PlayerRef, slot: EquipmentSlot) {
    if !creative(&*lv.host, player)
        && let Some(living) = lv.host.living(player.entity())
    {
        living.hurt_and_break(lv.host, slot, 1);
    }
}

/// What the glue selection reads of the block at `p`.
fn sides(lv: &ServerLevel<'_>, p: [i32; 3]) -> Sides {
    let Some(f) = found(lv, p) else {
        return Sides::default();
    };
    let named = lv
        .block_state(p)
        .and_then(|s| name_props(&*lv.host, num(s)));
    Sides {
        necessary: f.necessary,
        glueable: glueable_faces(&f),
        sticky: named.map_or(0, |(name, props)| super::sticky_sides(&name, &props)),
    }
}

/// `SuperGlueSelectionPacket.handle` between two corners, the player aside.
pub(super) fn between(
    lv: &ServerLevel<'_>,
    from: [i32; 3],
    to: [i32; 3],
) -> Result<Glue, glue::Refused> {
    glue::place(from, to, |p| sides(lv, p))
}

// ---------------------------------------------------------------------------------------------
// The selection

struct GlueItem;

#[crate::platform::sunrise_part]
impl ItemPart for GlueItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        // `onMouseInput` reads the main hand only.
        if event.hand != Hand::Main {
            return None;
        }
        match host {
            HostSide::Server(host) => {
                click_at(host, event.player, event.pos, Dir::from_offset(event.face))
            }
            HostSide::Client(_) => Some(InteractionResult::Success),
        }
    }
}

/// `SuperGlueSelectionHandler.onMouseInput` takes a right click with the glue in the main hand
/// before the block hit is used (a deployer would take the glue, a depot would hold it), unless
/// it is a chassis' glueable side (which takes the glue as a slime ball) or the player
/// sneaks (which only forgets the first corner).
pub(super) fn right_click_block(host: &mut HostSide, event: &mut RightClickBlockEvent<'_>) -> Flow {
    let click = event.click;
    let Some(stack) = click.stack else {
        return Flow::Continue;
    };
    if click.hand != Hand::Main {
        return Flow::Continue;
    }
    let (id, state, player) = match host {
        HostSide::Server(h) => (
            stack.item().name(&**h),
            h.level(click.dimension.key().id())
                .and_then(|l| l.block_state(&**h, click.pos)),
            h.player(click.player)
                .map(|p| (p.may_build(&**h) == Some(true), sneaking(&**h, p))),
        ),
        HostSide::Client(h) => (
            stack.item().name(&**h),
            h.level(h.dimension())
                .and_then(|l| l.block_state(&**h, click.pos)),
            h.local_player()
                .map(|p| (p.may_build(&**h) == Some(true), sneaking(&**h, p))),
        ),
    };
    if id != ITEM || player != Some((true, false)) {
        return Flow::Continue;
    }
    let face = Dir::from_offset(click.hit.face);
    let chassis = state.is_some_and(|s| match host {
        HostSide::Server(h) => takes_glue(&**h, s, face),
        HostSide::Client(h) => takes_glue(&**h, s, face),
    });
    if chassis {
        return Flow::Continue;
    }
    *event.use_block = TriState::False;
    // The server takes the click here, ahead of the block's value boxes and filter slots.
    let HostSide::Server(h) = host else {
        return Flow::Continue;
    };
    match click_at(&mut **h, click.player, click.pos, face) {
        Some(answer) => {
            *event.cancellation_result = answer;
            Flow::Cancel
        }
        None => Flow::Continue,
    }
}

/// Whether `state` is a chassis with a glueable side at `face` (`getGlueableSide`).
fn takes_glue(host: &dyn Host, state: BlockState, face: Option<Dir>) -> bool {
    let radial = state.block() == crate::glue::states::key(Block::RadialChassis);
    let linear = [Block::LinearChassis, Block::SecondaryLinearChassis]
        .iter()
        .any(|b| state.block() == crate::glue::states::key(*b));
    if !radial && !linear {
        return false;
    }
    let along = name_props(host, num(state))
        .map(|(_, props)| super::axis_of(prop(&props, "axis")))
        .zip(face)
        .is_some_and(|(axis, face)| axis == face.axis());
    along == linear
}

fn holds_glue(host: &dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    held(host, player, hand).is_some_and(|s| s.item().name(host) == ITEM)
}

fn is_glue(host: &dyn ServerHost, player: PlayerRef) -> bool {
    holds_glue(host, player, Hand::Main)
}

/// Whether the main hand holds what makes a client look at glue: the glue or the quill.
fn sees_glue(host: &dyn ServerHost, player: PlayerRef) -> bool {
    is_glue(host, player)
        || held(host, player, Hand::Main)
            .is_some_and(|s| s.item().name(host) == crate::glue::schematics::QUILL)
}

fn click_at(
    host: &mut dyn ServerHost,
    id: u128,
    pos: [i32; 3],
    face: Option<Dir>,
) -> Option<InteractionResult> {
    let player = host.player(id)?;
    if player.may_build(&*host) != Some(true) {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let first = first_corner(player);
    if sneaking(&*lv.host, player) {
        // `discard`: sneaking forgets the first corner.
        first?;
        FIRST.with(|f| f.remove(id));
        status(lv.host, player, "abort", None);
        send_glue(&mut lv, player);
        return Some(InteractionResult::Success);
    }
    // One block alone is no group (`searchGlueGroup`): it is picked again.
    let Some(from) = first.filter(|f| *f != pos) else {
        FIRST.with(|f| f.set(player, pos));
        status(lv.host, player, "first_pos", None);
        slime_sound(&mut lv, pos, 0.85);
        if let Some(face) = face {
            send_effect(&mut lv, &[player], pos, face);
        }
        send_glue(&mut lv, player);
        return Some(InteractionResult::Success);
    };
    // `confirm`, then `SuperGlueSelectionPacket.handle`: the corners must hold together, and the
    // client lets no second corner be picked 24 blocks away.
    let placed = if glue::closer_than(from, pos, glue_client::SELECTS) {
        between(&lv, from, pos)
    } else {
        Err(glue::Refused::TooFar)
    };
    let g = match placed {
        Ok(g) => g,
        Err(refused) => {
            let key = match refused {
                glue::Refused::TooFar => "too_far",
                glue::Refused::NotConnected => "cannot_reach",
            };
            status(lv.host, player, key, Some(glue_client::FAIL));
            return Some(InteractionResult::Success);
        }
    };
    add(&mut lv, g);
    wear(&mut lv, player, EquipmentSlot::MainHand);
    slime_edges(&mut lv, &g);
    FIRST.with(|f| f.remove(id));
    crate::glue::advancements::award(lv.host, player, "super_glue");
    status(lv.host, player, "success", None);
    slime_sound(&mut lv, pos, 0.95);
    send_selection(&mut lv, player, Selection::Confirmed, None);
    Some(InteractionResult::Success)
}

/// `SuperGlueEntity.spawnParticles`.
fn slime_edges(lv: &mut ServerLevel<'_>, g: &Glue) {
    if let Some(key) = SLIME.get() {
        let options = ParticleOptions::simple(*key);
        let at = glue::edge_particles(g);
        lv.level
            .send_particles_batch(lv.host, &options, None, &at, [0.0; 3], 0.0, 1);
    }
}

/// `AllSoundEvents.SLIME_ADDED` and the item frame's click, as the selection plays them.
fn slime_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], pitch: f32) {
    for (sound, volume, pitch) in [
        ("create:slime_added", 0.5, pitch),
        ("minecraft:entity.item_frame.add_item", 0.75, 1.0),
    ] {
        lv.level.play_sound(
            &mut *lv.host,
            sound,
            center(pos),
            SoundSource::Blocks,
            volume,
            pitch,
            None,
        );
    }
}

/// `SuperGlueRemovalPacket`: the area a client looked at as it hit, and where.
pub(super) fn removed(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) -> Option<()> {
    let w: [i32; 9] = words(data).try_into().ok()?;
    let g = Glue {
        min: [w[0], w[1], w[2]],
        max: [w[3], w[4], w[5]],
    };
    let sound = [w[6], w[7], w[8]];
    let place = create_engine::sane::place;
    if !place(g.min) || !place(g.max) || !place(sound) {
        return None;
    }
    if !is_glue(&*host, player) || player.may_build(&*host) != Some(true) {
        return None;
    }
    let at = player.entity().position(&*host)?;
    let far: f64 = [(0, 0.5), (1, 0.0), (2, 0.5)]
        .map(|(i, part)| {
            let size = f64::from(g.max[i] - g.min[i] + 1);
            (at[i] - f64::from(g.min[i]) - size * part).powi(2)
        })
        .iter()
        .sum();
    if far > REMOVES * REMOVES {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let dim = lv.dim;
    with_world(|w| {
        let areas = &mut w.dims[dim].glue;
        let i = areas.iter().position(|a| *a == g)?;
        Some(areas.remove(i))
    })??;
    let (cx, cz) = g.column();
    mark_unsaved(dim, [cx, cz]);
    lv.level.play_sound(
        &mut *lv.host,
        "create:slime_added",
        center(sound),
        SoundSource::Blocks,
        0.5,
        0.5,
        None,
    );
    slime_edges(&mut lv, &g);
    send_glue(&mut lv, player);
    Some(())
}
