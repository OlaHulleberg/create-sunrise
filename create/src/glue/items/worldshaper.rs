//! The handheld worldshaper: its use shapes the block it looks at within 128 blocks
//! (`ZapperItem.use` → `WorldshaperItem.activate`), its left click picks the block it paints
//! with (`ZapperInteractionHandler.trySelect`), its sneaking use opens its screen on the client
//! (`worldshaper_screen`, `openHandgunGUI`), whose settings come back in
//! `ConfigureWorldshaperPacket` and are kept in its custom data under Create's component names.
//! While held, the client outlines the blocks a use would reach (`WorldshaperRenderHandler`).
//!
//! Its faces are covered with `AllSpecialTextures.CHECKERED` through the glue's textured world
//! pipeline (`pipelines`).

use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::worldshaper_screen::{self as screen, Configure};
use super::{CustomData, Item, custom, held, is, set_custom, set_held, sneaking};
use crate::glue::block_in_tag;
use crate::glue::contraptions::own_item;
use crate::glue::decor::has_block_entity;
use crate::glue::names::Named as _;
use crate::glue::outline::{Lines, cluster_faces};
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::pipelines::Textured;
use crate::platform::{
    BlockFace, BlockState, ClientHost, ClipBlock, ClipFluid, ClipOutcome, CollisionContext,
    Compound, Hand, Host, HostBlockStates, HostSide, InteractionResult, ItemPart, ItemStack,
    LevelRef, PlayerRef, ServerHost, SoundSource, SubmitCustomGeometryEvent, SupportType, Tag,
    Text, UseItemEvent, UseOnEvent,
};
use create_engine::kinetics::Dir;
use create_engine::outline::{Cluster, cluster};
use create_engine::worldshaper as ws;
use std::collections::BTreeMap;

pub(super) struct Shaper;

#[crate::platform::sunrise_part]
impl ItemPart for Shaper {
    /// `ZapperItem.useOn`: sneaking opens the screen; otherwise the use goes on to `use`.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Client(host) if client_sneaking(&*host) => {
                screen::request(event.stack.clone(), event.hand);
                Some(InteractionResult::Consume)
            }
            HostSide::Server(host) if server_sneaking(&*host, event.player) => {
                if let Some(p) = crate::glue::player_of(&*host, event.player) {
                    p.set_item_cooldown(host, SHAPER, 10);
                }
                Some(InteractionResult::Success)
            }
            _ => None,
        }
    }

    /// `ZapperItem.use`: sneaking opens the screen on the client; otherwise it shapes.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => use_shaper(host, event),
            HostSide::Client(host) => {
                if client_sneaking(&*host) {
                    screen::request(event.stack.clone(), event.hand);
                    return Some(InteractionResult::Consume);
                }
                let two = host.player(event.player).is_some_and(|p| {
                    is(
                        held(&*host, p, other(event.hand)).as_ref(),
                        Item::Worldshaper,
                    )
                });
                if super::gadgets::client_swaps(event.stack, event.hand, two)
                    || refusal(event.stack).is_some()
                {
                    return Some(InteractionResult::Fail);
                }
                if host.raycast(ws::RANGE as f32).is_some() {
                    super::gadgets::used(&*host, event.stack, event.hand);
                }
                Some(InteractionResult::Consume)
            }
        }
    }

    /// `ZapperItem.shouldCauseReequipAnimation`.
    fn should_cause_reequip_animation(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::ShouldCauseReequipAnimationEvent<'_>,
    ) {
        let block = |s: &ItemStack| shaper(s).1;
        event.reequip = event.slot_changed
            || event.old.is_none_or(|old| old.item() != event.stack.item())
            || matches!(
                (event.old.and_then(block), block(event.stack)),
                (Some(old), Some(new)) if old != new
            );
    }
}

const SHAPER: &str = "create:handheld_worldshaper";

fn other(hand: Hand) -> Hand {
    match hand {
        Hand::Main => Hand::Off,
        _ => Hand::Main,
    }
}

fn client_sneaking(host: &dyn ClientHost) -> bool {
    host.local_player()
        .and_then(|p| p.entity().is_shift_key_down(host))
        == Some(true)
}

fn server_sneaking(host: &dyn ServerHost, uuid: u128) -> bool {
    crate::glue::player_of(host, uuid).is_some_and(|p| sneaking(host, p))
}

/// `validateUsage`: why it can't be used yet.
fn refusal(stack: &ItemStack) -> Option<&'static str> {
    let (settings, block) = shaper(stack);
    if settings.params.is_none() {
        Some("create.terrainzapper.shiftRightClickToSet")
    } else if settings.tool.requires_block() && block.is_none() {
        Some("create.terrainzapper.leftClickToSet")
    } else {
        None
    }
}

fn text(t: Option<&Tag>) -> Option<String> {
    match t {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// The worldshaper's settings and the block it uses (`SHAPER_BLOCK_USED` as a state's text).
pub(super) fn shaper(stack: &ItemStack) -> (ws::Settings, Option<String>) {
    let c = custom(stack);
    let name = |k: &str| text(c.get(&k.into())).unwrap_or_default();
    let settings = ws::Settings {
        brush: ws::Brush::parse(&name(ws::BRUSH_KEY)).unwrap_or_default(),
        params: match c.get(&ws::PARAMS_KEY.into()) {
            Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        },
        tool: ws::Tool::parse(&name(ws::TOOL_KEY)).unwrap_or_default(),
        placement: ws::Placement::parse(&name(ws::PLACEMENT_KEY)).unwrap_or_default(),
        pattern: ws::Pattern::parse(&name(ws::PATTERN_KEY)).unwrap_or_default(),
    };
    (settings, text(c.get(&ws::BLOCK_KEY.into())))
}

/// The block a worldshaper's icon shows (`ZapperItemRenderer.renderBlockUsed`), as its item.
pub(super) fn shown(
    host: &dyn Host,
    stack: &crate::platform::SpecialModelStack<'_>,
) -> Option<ItemStack> {
    let state = text(stack.get(&CustomData)?.get(&ws::BLOCK_KEY.into()))?;
    let block = host.block_key(states::split(&state).0)?;
    ItemStack::new(host.block_item(block)?, 1)
}

/// The data of the block it uses (`SHAPER_BLOCK_DATA`).
fn block_data(stack: &ItemStack) -> Option<Compound> {
    match custom(stack).get(&ws::DATA_KEY.into()) {
        Some(Tag::Compound(data)) => Some(data.clone()),
        _ => None,
    }
}

/// `WorldshaperItem.configureSettings` (and the block with its data, when given: `trySelect`).
fn set_shaper(stack: &mut ItemStack, s: &ws::Settings, block: Option<(&str, Option<Compound>)>) {
    let mut entries = vec![
        (ws::BRUSH_KEY, Some(Tag::String(s.brush.name().into()))),
        (ws::PARAMS_KEY, s.params.map(|p| Tag::IntArray(p.to_vec()))),
        (ws::TOOL_KEY, Some(Tag::String(s.tool.name().into()))),
        (
            ws::PLACEMENT_KEY,
            Some(Tag::String(s.placement.name().into())),
        ),
        (ws::PATTERN_KEY, Some(Tag::String(s.pattern.name().into()))),
    ];
    if let Some((block, data)) = block {
        entries.push((ws::BLOCK_KEY, Some(Tag::String(block.into()))));
        entries.push((ws::DATA_KEY, data.map(Tag::Compound)));
    }
    set_custom(stack, &entries);
}

/// `state`'s properties.
fn props_of(host: &dyn Host, state: BlockState) -> BTreeMap<String, String> {
    let text = host.block_state_string(state).unwrap_or_default();
    let (_, own) = states::split(&text);
    own.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// `state` with `props` set.
fn with_props(host: &dyn Host, state: BlockState, props: &BTreeMap<String, String>) -> BlockState {
    let facts = host.block_states();
    props
        .iter()
        .fold(state, |s, (k, v)| s.with(&facts, k, v).unwrap_or(s))
}

/// The state a pick takes (`trySelect`): a state that can be picked, its age set to 0 when
/// used; None when it can't (`selected_state`).
fn picked(host: &dyn Host, state: BlockState) -> Option<BlockState> {
    let picked = ws::selected_state(&props_of(host, state))?;
    Some(with_props(host, state, &picked))
}

fn dir_of(face: BlockFace) -> Option<Dir> {
    Some(match face {
        BlockFace::Down => Dir::Down,
        BlockFace::Up => Dir::Up,
        BlockFace::North => Dir::North,
        BlockFace::South => Dir::South,
        BlockFace::West => Dir::West,
        BlockFace::East => Dir::East,
        _ => return None,
    })
}

/// The block the player looks at within 128 blocks (`Level.clip` with `Block.OUTLINE`, no
/// fluids): its position, the face entered and where.
fn aimed(lv: &ServerLevel<'_>, player: PlayerRef) -> Option<([i32; 3], Dir, [f64; 3])> {
    let entity = player.entity();
    let eye = entity.eye_position(&*lv.host)?;
    let look = entity.view_vector(&*lv.host)?;
    let hit = clip_far(&*lv.host, lv.level, entity, eye, look)?;
    Some((hit.block, dir_of(hit.face)?, hit.location))
}

/// `Level.clip` from `eye` along `look` for `ws::RANGE` blocks (`Block.OUTLINE`, no fluids, the
/// player's collision context: `ZapperItem.use`, `ZapperInteractionHandler.trySelect`), in
/// steps: the API's clip answers `Unloaded` for a ray entering a column the level doesn't hold,
/// which vanilla's reads as air, so the ray stops there as a miss.
fn clip_far(
    host: &dyn Host,
    level: crate::platform::LevelRef,
    entity: crate::platform::EntityRef,
    eye: [f64; 3],
    look: [f64; 3],
) -> Option<crate::platform::ClipHit> {
    const STEP: f64 = 8.0;
    let mut from = 0.0;
    while from < ws::RANGE {
        let to = (from + STEP).min(ws::RANGE);
        let a = [0, 1, 2].map(|i| eye[i] + look[i] * from);
        let b = [0, 1, 2].map(|i| eye[i] + look[i] * to);
        match level.clip(
            host,
            a,
            b,
            ClipBlock::Outline,
            ClipFluid::None,
            CollisionContext::Entity(entity),
        ) {
            Ok(ClipOutcome::Hit(hit)) => return Some(hit),
            Ok(ClipOutcome::Miss) => {}
            _ => return None,
        }
        from = to;
    }
    None
}

/// Whether `state` is air (`BlockState.isAir`).
fn is_air(host: &dyn Host, state: BlockState) -> bool {
    crate::glue::is_air(state.block().name(host).as_str())
}

/// Whether `trySelect` takes `state` for what its block entity is: none, or one in
/// `create:safe_nbt`.
fn block_entity_allows(host: &dyn Host, state: BlockState) -> bool {
    !has_block_entity(host, state)
        || block_in_tag(host.tags(), state.block(), "create:safe_nbt") == Some(true)
}

/// What `trySelect` copies of the block entity at `pos`.
fn copied_data(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Compound> {
    let entity = lv.host.block_entity(lv.level, pos)?;
    let mut data = crate::glue::entity_data::saved(lv, pos, entity)?;
    for key in ["x", "y", "z", "id"] {
        data.remove(&key.into());
    }
    Some(data)
}

/// `ZapperInteractionHandler.leftClickingBlocksWithTheZapperSelectsTheBlock` → `trySelect`: the
/// worldshaper in the main hand (not sneaking) picks the block it looks at within 128 blocks,
/// unless it can't be picked (no item, its block entity) or it already uses that state; the click
/// then breaks nothing. Whether it picked.
pub(super) fn left_click(lv: &mut ServerLevel<'_>, player: PlayerRef) -> bool {
    select(lv, player).is_some()
}

fn select(lv: &mut ServerLevel<'_>, player: PlayerRef) -> Option<()> {
    let mut stack = held(&*lv.host, player, Hand::Main)?;
    if !is(Some(&stack), Item::Worldshaper) || sneaking(&*lv.host, player) {
        return None;
    }
    let (hit, ..) = aimed(lv, player)?;
    let state = lv.block_state(hit)?;
    if own_item(&*lv.host, state).is_none() || !block_entity_allows(&*lv.host, state) {
        return None;
    }
    let text = lv.host.block_state_string(picked(&*lv.host, state)?)?;
    let (settings, used) = shaper(&stack);
    let data = copied_data(lv, hit);
    if used.as_deref() == Some(text.as_str()) && data == block_data(&stack) {
        return None;
    }
    set_shaper(&mut stack, &settings, Some((&text, data)));
    if !set_held(lv.host, player, Hand::Main, Some(stack)) {
        return None;
    }
    if let Some(at) = player.entity().position(&*lv.host) {
        let at = at.map(|v| v.floor() + 0.5);
        let entry = &create_engine::sound::CONFIRM;
        crate::glue::processing::play_entry(
            &mut *lv.host,
            lv.level,
            at,
            SoundSource::Players,
            entry,
            1.0,
            1.0,
        );
    }
    Some(())
}

/// `ZapperItem.use` for the worldshaper: with one in each hand they take turns, one that can't be
/// used says why, else it shapes.
fn use_shaper(host: &mut dyn ServerHost, event: &UseItemEvent<'_>) -> Option<InteractionResult> {
    let player = crate::glue::player_of(&*host, event.player)?;
    if sneaking(&*host, player) {
        // The screen opens on the client, with a 10-tick cooldown.
        player.set_item_cooldown(host, SHAPER, 10);
        return Some(InteractionResult::Success);
    }
    let two = held(&*host, player, other(event.hand)).filter(|s| is(Some(s), Item::Worldshaper));
    if super::gadgets::swaps(host, player, event.stack, event.hand, two.as_ref()) {
        return Some(InteractionResult::Fail);
    }
    if let Some(key) = refusal(event.stack) {
        let dimension = player.dimension(&*host)?.to_string();
        super::filters::deny(&mut ServerLevel::new(host, &dimension)?, player);
        let mut red = crate::platform::text::TextStyle::default();
        red.color = Some("red".to_owned());
        let _ = player.action_bar(host, Text::translate(key, Vec::new()).with_style(red));
        return Some(InteractionResult::Fail);
    }
    shape(host, event, player, two.is_some());
    Some(InteractionResult::Success)
}

/// The block it looks at within 128 blocks is shaped by its brush and tool
/// (`WorldshaperItem.activate`).
fn shape(
    host: &mut dyn ServerHost,
    event: &UseItemEvent<'_>,
    player: PlayerRef,
    two: bool,
) -> Option<()> {
    let (settings, block) = shaper(event.stack);
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let aim = aimed(&lv, player);
    // `ShootableGadgetItemMethods.applyCooldown`: `getCooldownDelay` (2), two thirds of it with
    // another worldshaper in the other hand; after a miss too.
    player.set_item_cooldown(
        lv.host,
        "create:handheld_worldshaper",
        if two { 1 } else { 2 },
    );
    let (hit, face, spot) = aim?;
    if lv.block_state(hit).is_none_or(|s| is_air(&*lv.host, s)) {
        return None;
    }
    // `ZapperBeamPacket` → `ZapperRenderHandler.playSound`: `WORLDSHAPER_PLACE` at 0.1, pitched
    // 0.1 from the main hand and 0.9 from the off hand, for everyone near.
    if let Some(at) = player.entity().position(&*lv.host) {
        let pitch = if event.hand == Hand::Main { 0.1 } else { 0.9 };
        lv.level.play_sound(
            &mut *lv.host,
            "create:worldshaper_place",
            at,
            SoundSource::Players,
            0.1,
            pitch,
            None,
        );
    }
    let muzzle = lv.host.living(player.entity()).and_then(|_| {
        let e = player.entity();
        let [yaw, pitch] = e.rotation(&*lv.host)?;
        let right = super::potato::holds_right(player, event.hand);
        let eye = e.eye_position(&*lv.host)?;
        Some(create_engine::potato::barrel(
            eye,
            yaw,
            pitch,
            right,
            [0.35, -0.1, 1.0],
        ))
    });
    if let Some(muzzle) = muzzle {
        super::gadgets::shot(lv.host, player, event.hand, Some([muzzle, spot]));
    }
    let paint = match &block {
        Some(b) => lv.host.block_state_id(b)?,
        None => lv.host.block_state_id("minecraft:air")?,
    };
    // `BlockHelper.setZeroAge`.
    let paint = {
        let mut props = props_of(&*lv.host, paint);
        ws::zero_age(&mut props);
        with_props(&*lv.host, paint, &props)
    };
    let data = block_data(event.stack);
    let mut seed = (lv.game_time() as u64) ^ 0x2545_f491_4f6c_dd1d;
    let positions = ws::positions(
        &settings,
        hit,
        face,
        &mut Ground::new(&*lv.host, lv.level),
        || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed & 1 == 1
        },
    );
    let air = lv.host.block_state_id("minecraft:air");
    if settings.brush.redirect(settings.tool) == ws::Tool::Flatten {
        if let Some(air) = air {
            ws::flatten(&mut Flattening { lv: &mut lv, air }, &positions, face);
        }
        return Some(());
    }
    let writes = ws::run(settings.brush.redirect(settings.tool), &positions, |p| {
        let here = lv.block_state(p);
        ws::Seen {
            replaceable: here
                .and_then(|s| lv.host.block_states().replaceable(s))
                .unwrap_or(false),
            painted: here == Some(paint),
        }
    });
    for (p, w) in writes {
        let to = match w {
            ws::Write::Paint => paint,
            ws::Write::Air => match air {
                Some(a) => a,
                None => continue,
            },
        };
        lv.replace_state(p, to, update_all());
        if let Some(data) = data.as_ref().filter(|_| matches!(w, ws::Write::Paint)) {
            crate::glue::schematics::set_safe_data(&mut lv, p, paint, data);
        }
    }
    Some(())
}

/// The level as the flatten tool reads and writes it.
struct Flattening<'a, 'b> {
    lv: &'a mut ServerLevel<'b>,
    air: BlockState,
}

impl ws::FlattenWorld for Flattening<'_, '_> {
    type State = BlockState;
    fn state(&mut self, pos: [i32; 3]) -> BlockState {
        self.lv.block_state(pos).unwrap_or(self.air)
    }
    fn replaceable(&mut self, pos: [i32; 3]) -> bool {
        let s = self.state(pos);
        self.lv.host.block_states().replaceable(s).unwrap_or(false)
    }
    fn set(&mut self, pos: [i32; 3], state: BlockState) {
        self.lv.replace_state(pos, state, update_all());
    }
    /// `getFluidState().createLegacyBlock()`: a water or lava block keeps its level, a
    /// waterlogged block gives a source, anything dry air.
    fn fluid_block(&mut self, state: &BlockState) -> BlockState {
        let host = &*self.lv.host;
        let Some(f) = state
            .fluid_state(&host.block_states())
            .filter(|f| !f.is_empty())
        else {
            return self.air;
        };
        let id = f.fluid.name(host);
        let block = id.replace("flowing_", "");
        let level = if f.is_source() {
            0
        } else {
            8 - i32::from(f.amount.min(8)) + if f.falling { 8 } else { 0 }
        };
        host.block_state_id(&format!("{block}[level={level}]"))
            .or_else(|| host.block_state_id(&block))
            .unwrap_or(self.air)
    }
    fn liquid(&mut self, state: &BlockState) -> bool {
        let name = self.lv.host.block_state_string(*state).unwrap_or_default();
        let name = name.split('[').next().unwrap_or_default();
        matches!(name, "minecraft:water" | "minecraft:lava")
    }
}

/// `ConfigureWorldshaperPacket.handle`: the settings into the worldshaper still in that hand
/// (`configureSettings`), each parameter kept in its brush's range.
pub(super) fn configure(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(Configure { hand, mut settings }) = Configure::decode(data) else {
        return;
    };
    let Some(mut stack) = held(&*host, player, hand) else {
        return;
    };
    if !is(Some(&stack), Item::Worldshaper) {
        return;
    }
    if let Some(p) = settings.params.as_mut() {
        for (i, v) in p.iter_mut().enumerate() {
            let (lo, hi) = settings.brush.bounds(i);
            // The dynamic brushes' toggles are 0 or 1.
            *v = if i > 0 && settings.brush.has_connectivity() {
                (*v).clamp(0, 1)
            } else {
                (*v).clamp(lo, hi)
            };
        }
    }
    set_shaper(&mut stack, &settings, None);
    let _ = set_held(host, player, hand, Some(stack));
}

/// What the dynamic brushes read of a level, on either side.
struct Ground<'a> {
    host: &'a dyn Host,
    level: Option<LevelRef>,
}

impl<'a> Ground<'a> {
    fn new(host: &'a dyn Host, level: LevelRef) -> Ground<'a> {
        Ground {
            host,
            level: Some(level),
        }
    }

    fn state(&self, pos: [i32; 3]) -> Option<BlockState> {
        self.level?.block_state(self.host, pos)
    }
}

impl ws::Ground for Ground<'_> {
    type Block = Option<crate::platform::BlockKey>;

    fn block(&mut self, pos: [i32; 3]) -> Self::Block {
        self.state(pos).map(|s| s.block())
    }

    fn replaceable(&mut self, pos: [i32; 3]) -> bool {
        self.state(pos)
            .and_then(|s| self.host.block_states().replaceable(s))
            .unwrap_or(false)
    }

    fn unbreakable(&mut self, pos: [i32; 3]) -> bool {
        self.state(pos)
            .and_then(|s| self.host.block_states().destroy_speed(s))
            .is_some_and(|h| h < 0.0)
    }

    fn solid_side(&mut self, pos: [i32; 3], side: Dir) -> bool {
        let Some(state) = self.state(pos) else {
            return false;
        };
        if is_air(self.host, state) {
            return false;
        }
        let face = match side {
            Dir::Down => BlockFace::Down,
            Dir::Up => BlockFace::Up,
            Dir::North => BlockFace::North,
            Dir::South => BlockFace::South,
            Dir::West => BlockFace::West,
            Dir::East => BlockFace::East,
        };
        self.level
            .and_then(|l| l.block_face_sturdy(self.host, pos, face, SupportType::Full))
            .unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------------------------
// Client: the outline

thread_local! {
    /// `WorldshaperRenderHandler.renderedPositions`, gathered each client tick.
    static OUTLINED: std::cell::RefCell<Cluster> = std::cell::RefCell::default();
}

pub(super) fn reset() {
    OUTLINED.take();
}

/// `WorldshaperRenderHandler.gatherSelectedBlocks`: the worldshaper in the main hand, else the
/// off hand, outlines what its use would reach from the block looked at within 128 blocks.
pub(super) fn tick(host: &dyn ClientHost) {
    let found = outlined(host).unwrap_or_default();
    OUTLINED.set(cluster(found));
}

fn outlined(host: &dyn ClientHost) -> Option<Vec<[i32; 3]>> {
    let player = host.local_player()?;
    let living = host.living(player.entity())?;
    let stack = [Hand::Main, Hand::Off]
        .into_iter()
        .filter_map(|h| living.hand_item(host, h))
        .find(|s| is(Some(s), Item::Worldshaper))?;
    let (settings, _) = shaper(&stack);
    settings.params?;
    let level = host.level(host.dimension())?;
    // `RaycastHelper.rayTraceRange(.., 128)` from the camera.
    let hit = host.raycast(ws::RANGE as f32)?;
    let block = [hit.block_x, hit.block_y, hit.block_z];
    let face = super::super::schematics::face_of(block, [hit.x, hit.y, hit.z]);
    Some(ws::reached(
        &settings,
        block,
        face,
        &mut Ground::new(host, level),
    ))
}

/// `Outliner.showCluster(..).colored(0xbfbfbf).lineWidth(1 / 32f)`.
pub(super) fn prepare_render_buffers(event: &mut crate::platform::PrepareRenderBuffersEvent<'_>) {
    let mut lines = Lines::default();
    OUTLINED.with_borrow(|c| lines.cluster(c, 1.0 / 32.0, OUTLINE, 1.0));
    lines.prepare(event);
}

/// `withFaceTexture(AllSpecialTextures.CHECKERED)`.
pub(super) fn submit_custom_geometry(
    host: &dyn ClientHost,
    event: &mut SubmitCustomGeometryEvent<'_>,
) {
    OUTLINED.with_borrow(|c| cluster_faces(host, event, c, Textured::Checkered, OUTLINE, 1.0));
}

const OUTLINE: u32 = 0xBF_BFBF;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::prelude::*;
    use crate::platform::{Compound, SpecialModelStack};

    #[test]
    fn a_pick_refuses_create_s_block_entities_but_the_tagged_ones() {
        isolated_assembly(
            "glue::items::worldshaper::tests::a_pick_refuses_create_s_block_entities_but_the_tagged_ones",
            || {
                const SHAFT: &str = "create:shaft[axis=z,waterlogged=false]";
                const MOTOR: &str = "create:creative_motor[facing=north]";
                const CASING: &str = "create:andesite_casing";
                let states = [(SHAFT, 0), (MOTOR, 0), (CASING, 0)];
                let (mut s, _world) =
                    TestServer::with_extra_states_and_items(&states, &[CASING], |_| {});
                s.tag_block("create:safe_nbt", MOTOR);
                // The block its icon shows is drawn as its item.
                let item = s.item_key(&crate::platform::Identifier::parse(CASING).unwrap());
                let block = s.state(CASING).block();
                s.block_items.push((block, item.unwrap()));
                let icon = |used: &str| {
                    let tag = Tag::String(used.into());
                    let data = Compound::from([(ws::BLOCK_KEY.into(), tag)]);
                    let read = |_: &str| Some(Tag::Compound(data.clone()));
                    let one = std::num::NonZeroU32::MIN;
                    let stack = SpecialModelStack::new(item.unwrap(), one, &read);
                    shown(&s, &stack).map(|i| i.item())
                };
                assert_eq!(icon(CASING), item);
                assert_eq!(icon("gone:block"), None);
                for (state, picks) in [(SHAFT, false), (MOTOR, true), (CASING, true)] {
                    assert_eq!(block_entity_allows(&s, s.state(state)), picks, "{state}");
                }
            },
        );
    }

    /// What `trySelect` copies and `setBlockEntityData` loads: a tagged block's settings, the port's
    /// or Java's, but of no other block.
    #[test]
    fn a_picked_block_s_data_is_painted_with_it() {
        isolated_assembly(
            "glue::items::worldshaper::tests::a_picked_block_s_data_is_painted_with_it",
            || {
                const MOTOR: &str = "create:creative_motor[facing=north]";
                const DEPOT: &str = "create:depot";
                const KEY: &str = "ScrollValue";
                let states = [(MOTOR, 0), (DEPOT, 0)];
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &states,
                    &[SHAPER],
                    crate::glue::kinetics::register_kinetics,
                );
                s.tag_block("create:safe_nbt", MOTOR);
                let kind = crate::glue::kinetics::kind().unwrap();
                crate::glue::world::with_test_world(world, || {
                    let [from, to] = [[0, 64, 0], [4, 64, 0]];
                    let java = Compound::from([(KEY.into(), Tag::Int(48))]);
                    let at = Compound::from([("x".into(), Tag::Int(0))]);
                    s.with_entity(from, MOTOR, kind, at);
                    let mut copied = copied_data(&TestServer::level(&mut s), from).unwrap();
                    let marker = crate::glue::entity_data::MARKER.into();
                    assert_eq!(copied, Compound::from([(marker, Tag::Byte(1))]));
                    copied.extend(java.clone());
                    let mut stack = s.stack(SHAPER, 1);
                    let settings = ws::Settings::default();
                    set_shaper(&mut stack, &settings, Some((MOTOR, Some(copied.clone()))));
                    set_shaper(&mut stack, &settings, None);
                    assert_eq!(block_data(&stack), Some(copied.clone()));
                    for (block, data, loads) in [
                        (MOTOR, &copied, true),
                        (MOTOR, &java, true),
                        (DEPOT, &copied, false),
                    ] {
                        s.with_entity(to, block, kind, Compound::new());
                        let state = s.state(block);
                        crate::glue::schematics::set_safe_data(
                            &mut TestServer::level(&mut s),
                            to,
                            state,
                            data,
                        );
                        let speed = s.entity_data[&to].get(&KEY.into()).cloned();
                        assert_eq!(speed, loads.then_some(Tag::Int(48)), "{block}");
                    }
                    set_shaper(&mut stack, &settings, Some((DEPOT, None)));
                    assert_eq!(block_data(&stack), None);
                });
            },
        );
    }

    /// Whoever made the item, a painted sign goes through what a printed one does.
    #[test]
    fn a_painted_sign_has_no_operator_s_rights() {
        isolated_assembly(
            "glue::items::worldshaper::tests::a_painted_sign_has_no_operator_s_rights",
            || {
                const SIGN: &str = "minecraft:oak_sign";
                const RIGHTS: &str = "allow_op_features";
                let (mut s, world) = TestServer::with_extra_states(&[], &[(SIGN, 0)], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key(SIGN);
                });
                s.tag_block("create:safe_nbt", SIGN);
                s.tag_block("minecraft:all_signs", SIGN);
                let kind = crate::glue::kinetics::kind().unwrap();
                crate::glue::world::with_test_world(world, || {
                    let at = [0, 64, 0];
                    s.with_entity(at, SIGN, kind, Compound::new());
                    let state = s.state(SIGN);
                    let data = Compound::from([(RIGHTS.into(), Tag::Byte(1))]);
                    let mut lv = TestServer::level(&mut s);
                    crate::glue::schematics::set_safe_data(&mut lv, at, state, &data);
                    assert_eq!(s.entity_data[&at].get(&RIGHTS.into()), Some(&Tag::Byte(0)));
                });
            },
        );
    }

    /// `ShootableGadgetItemMethods.shouldSwap` and `ZapperItem.use`.
    #[test]
    fn two_worldshapers_take_turns_and_a_blank_one_says_why() {
        use crate::glue::deployer_clicks::{PLAYER, run};
        run(
            "glue::items::worldshaper::tests::two_worldshapers_take_turns_and_a_blank_one_says_why",
            &[],
            &[SHAPER],
            |s| {
                let mut set = s.stack(SHAPER, 1);
                let params = Tag::IntArray(vec![1, 1, 1]);
                set_custom(
                    &mut set,
                    &[
                        (ws::PARAMS_KEY, Some(params)),
                        (ws::BLOCK_KEY, Some(Tag::String("minecraft:stone".into()))),
                    ],
                );
                let blank = s.stack(SHAPER, 1);
                let holds = |s: &mut TestServer, main: &ItemStack, off: Option<&ItemStack>| {
                    s.act(PLAYER, Some(main));
                    let player = crate::glue::player_of(&*s, PLAYER).unwrap();
                    assert!(set_held(s, player, Hand::Off, off.cloned()));
                };
                // The game's: the off hand when the main hand's use fails.
                let used = |s: &mut TestServer| {
                    let player = crate::glue::player_of(&*s, PLAYER).unwrap();
                    [Hand::Main, Hand::Off].into_iter().find(|hand| {
                        let stack = held(&*s, player, *hand);
                        stack.is_some_and(|stack| {
                            let mut result = None;
                            crate::platform::dispatch_use_item(
                                HostSide::Server(s),
                                crate::platform::__private::UseItemCall {
                                    stack: &stack,
                                    hand: *hand,
                                    player: PLAYER,
                                    player_entity_id: 0,
                                    result: &mut result,
                                },
                            );
                            result == Some(InteractionResult::Success)
                        })
                    })
                };
                holds(s, &set, Some(&set));
                for hand in [Hand::Main, Hand::Off, Hand::Main, Hand::Off] {
                    assert_eq!(used(s), Some(hand));
                }
                holds(s, &set, None);
                assert_eq!([used(s), used(s)], [Some(Hand::Main); 2]);
                assert!(s.action_bars.is_empty() && s.sounds.is_empty());

                holds(s, &blank, None);
                assert_eq!(used(s), None);
                assert_eq!(s.sounds, ["create:deny"]);
                assert_eq!(s.sounds_volume, [(1.0, 0.5)]);
                let [(PLAYER, said)] = &s.action_bars[..] else {
                    panic!("{:?}", s.action_bars);
                };
                let said = format!("{said:?}");
                assert!(
                    said.contains("shiftRightClickToSet") && said.contains("red"),
                    "{said}"
                );
            },
        );
    }
}
