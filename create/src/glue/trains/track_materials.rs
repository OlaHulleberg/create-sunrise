//! Other mods' track materials (`create::api::trains::track`): each a material id naming a block
//! acting as Create's `create:track`, the item that lays and refunds it and, optionally, the
//! blocks drawn for its curves' tie and rails. A curve adopts the material of the stack that laid
//! it, at both ends and in every save and drop. A curve whose material is unknown or inactive
//! keeps its id in saves and works as Create's own track (`TrackMaterial.deserialize` falls back
//! to andesite): crossed, drawn with Create's pieces and paid, dropped and refunded in
//! `create:track`.
//!
//! Registration checks the ids, namespaces and duplicate roles synchronously. Whether the block,
//! item, state mapping and curve model blocks exist is known only when a world opens (`check`): a
//! material that fails is inactive there, with a diagnostic logged once, so its block is not a
//! track and its item places nothing; a curve model block that is not there draws Create's own
//! piece.

use super::tracks;
use crate::api::trains::track::{Material, RegisterError};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{
    BlockEntityTypeKey, BlockKey, BlockState, Host, Identifier, ItemKey, LevelRef, Registrar,
    ServerHost,
};
use create_engine::Block;
use create_engine::network::Place;
use create_engine::track::STOCK_MATERIAL;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// A registered addon track material.
#[derive(Clone, Debug)]
struct Registered {
    /// The material id saved on curves and returned by [`material_at`].
    id: String,
    block: String,
    item: String,
    block_key: BlockKey,
    item_key: ItemKey,
    kind: BlockEntityTypeKey,
    /// The curve model block ids named for the tie, left rail and right rail ([`PIECES`]).
    models: [Option<String>; 3],
    /// Their default states as the last check found them: `None` draws Create's own piece.
    drawn: [Option<BlockState>; 3],
    /// The id of its track type.
    track_type: String,
    /// Whether the block, item and state mapping checked out at world open.
    active: bool,
}

/// A curve's pieces in [`Registered::models`] order (`TrackModelHolder`'s tie, segment_left and
/// segment_right), as diagnostics name them.
const PIECES: [&str; 3] = ["tie", "left rail", "right rail"];

/// Blocks a curve model can't be drawn with: they have no model.
const AIR: [&str; 3] = ["minecraft:air", "minecraft:cave_air", "minecraft:void_air"];

/// Create's track item id, which a curve of stock or of an unknown or inactive material pays,
/// drops and refunds.
const STOCK_ITEM_ID: &str = "create:track";

/// Each registered material, in order of registration.
static MATERIALS: RwLock<Vec<Registered>> = RwLock::new(Vec::new());
/// Whether any material is registered.
static ANY: AtomicBool = AtomicBool::new(false);
/// Create's track item key, requested when `tracks::register` runs.
static STOCK_ITEM: Mutex<Option<ItemKey>> = Mutex::new(None);
/// The material block entity types Create's parts were attached to.
static ATTACHED_KINDS: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());
/// The diagnostics logged, each once.
static WARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn reserved(id: &str) -> bool {
    matches!(id.split_once(':'), Some(("create" | "minecraft", _)))
}

/// Whether `id` can be a track type: Create's own, or one of another mod's.
pub(super) fn valid_track_type(id: &str) -> Result<(), RegisterError> {
    if id == create_engine::track::STANDARD_TRACK_TYPE {
        return Ok(());
    }
    validate(id)
}

fn validate(id: &str) -> Result<(), RegisterError> {
    if !crate::api::is_id(id) {
        return Err(RegisterError::InvalidId { id: id.to_owned() });
    }
    if reserved(id) {
        return Err(RegisterError::ReservedNamespace { id: id.to_owned() });
    }
    Ok(())
}

/// `tracks::register`'s request of `create:track`'s item.
pub(super) fn set_stock_item(item: ItemKey) {
    *STOCK_ITEM.lock().unwrap_or_else(|e| e.into_inner()) = Some(item);
}

fn stock_item() -> Option<ItemKey> {
    *STOCK_ITEM.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether `block`, or its block entity type `kind`, acts as one of Create's blocks or has
/// another addon role already.
fn has_other_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    crate::glue::states::is_alias_name(block)
        || crate::glue::kinetics::is_kind(Some(*kind))
        || crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::hinge::has_type(kind)
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::fluids::spouting::is_registered_id(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::ropes::is_pulley_kind(kind)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::decor::is_registered_bracket(block)
        || super::points::is_registered_id(block)
        || super::points::has_type(kind)
        || super::bogeys::is_registered_id(block)
        || super::bogeys::has_type(kind)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_settings::has_type(kind)
        || crate::glue::interaction::addon_filters::has_type(kind)
}

/// `create::api::trains::track::register_material`.
pub(crate) fn register(
    r: &mut dyn Registrar,
    id: &str,
    kind: &BlockEntityTypeKey,
    material: Material,
) -> Result<(), RegisterError> {
    validate(id)?;
    // A curve keeps no longer id: one would read back as Create's track.
    if !create_engine::track::is_material_id(id) {
        return Err(RegisterError::InvalidId { id: id.to_owned() });
    }
    validate(&material.block)?;
    validate(&material.item)?;
    valid_track_type(&material.track_type)?;
    let models = [material.tie, material.left_rail, material.right_rail];
    // A curve model may be any block, Create's or the game's included; its id must be one.
    if let Some(bad) = models.iter().flatten().find(|m| !crate::api::is_id(m)) {
        return Err(RegisterError::InvalidId { id: bad.clone() });
    }
    {
        let list = MATERIALS.read().unwrap_or_else(|e| e.into_inner());
        if list.iter().any(|m| m.id == id) {
            return Err(RegisterError::Duplicate { id: id.to_owned() });
        }
        if list.iter().any(|m| m.block == material.block) {
            return Err(RegisterError::Duplicate {
                id: material.block.clone(),
            });
        }
        if list.iter().any(|m| m.item == material.item) {
            return Err(RegisterError::Duplicate {
                id: material.item.clone(),
            });
        }
    }
    if has_other_role(&material.block, kind) {
        // Another role owns the block or its block entity type; the enum has no separate
        // conflict variant, and the id is already taken for another purpose.
        return Err(RegisterError::Duplicate {
            id: material.block.clone(),
        });
    }
    let block_key = r.block_key(&material.block);
    let item_key = r.item_key(&material.item);
    // Curve model blocks are looked up when a world opens, not requested here: naming a block
    // the game lacks (another mod's, or one gone with it) must fall back, not fail startup.
    match crate::glue::states::add_alias_with_options(
        r,
        &material.block,
        create_engine::Block::Track,
        Some(*kind),
        crate::glue::states::AliasConfig::default(),
    ) {
        Ok(()) => {}
        Err(crate::glue::states::AliasRefusal::Already(_)) => {
            return Err(RegisterError::Duplicate {
                id: material.block.clone(),
            });
        }
        Err(crate::glue::states::AliasRefusal::NoCreate) => {
            return Err(RegisterError::IncompatibleState {
                id: material.block.clone(),
            });
        }
    }
    r.item_part(item_key, tracks::TrackItem);
    {
        let mut kinds = ATTACHED_KINDS.lock().unwrap_or_else(|e| e.into_inner());
        if !kinds.contains(kind) {
            if let Err(e) = r.block_entity_part(kind, tracks::TrackEntity) {
                crate::create_log!("[create] the track block entity's part was refused: {e:?}");
            }
            crate::glue::entity_data::attach(r, kind);
            kinds.push(*kind);
        }
    }
    MATERIALS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(Registered {
            id: id.to_owned(),
            block: material.block,
            item: material.item,
            block_key,
            item_key,
            kind: *kind,
            models,
            drawn: [None; 3],
            track_type: material.track_type,
            active: true,
        });
    ANY.store(true, Ordering::Release);
    Ok(())
}

/// The id of the material whose track block is `block`, in this game or not.
pub(crate) fn id_of_block(block: &str) -> Option<String> {
    (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.block == block)
        .map(|m| m.id.clone())
}

/// Tells the railway the materials the last [`check`] found in this game, with their track types.
pub(super) fn tell_railway() {
    let active = (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .filter(|m| m.active)
        .map(|m| {
            let kind = create_engine::track::track_type(&m.track_type);
            (m.id.as_str().into(), kind)
        })
        .collect();
    with_world(|w| w.railway.set_materials(active));
}

/// Tells the railway what its track in the loaded column `chunk` is laid from. A railway saved
/// before it kept materials lacks it, and straight track has no block entity to tell it.
pub(super) fn column_loaded(lv: &ServerLevel<'_>, chunk: [i32; 2]) {
    if !any() {
        return;
    }
    let host = &*lv.host;
    let Some(column) = lv.level.chunk_ref(host, chunk) else {
        return;
    };
    let here: Vec<(BlockKey, Arc<str>)> = (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .filter(|m| {
            let sections = column.sections_with_block(host, m.block_key);
            sections.is_some_and(|s| !s.is_empty())
        })
        .map(|m| (m.block_key, m.id.as_str().into()))
        .collect();
    if here.is_empty() {
        return;
    }
    let tracks: Vec<Place> = with_world(|w| {
        let at = |p: &&Place| p.dim == lv.dim && [p.pos[0] >> 4, p.pos[2] >> 4] == chunk;
        w.railway.tracks.keys().filter(at).copied().collect()
    })
    .unwrap_or_default();
    for place in tracks {
        let block = lv.block_state(place.pos).map(|s| s.block());
        if let Some((_, id)) = here.iter().find(|(key, _)| Some(*key) == block) {
            with_world(|w| w.railway.found_material(place, id));
        }
    }
}

/// Whether any addon track material is registered.
pub(crate) fn any() -> bool {
    ANY.load(Ordering::Acquire)
}

/// Whether block id `block` is a registered material block.
pub(crate) fn is_registered_id(block: &str) -> bool {
    any()
        && (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .any(|m| m.block == block)
}

/// Whether block entity type `kind` belongs to a registered material block.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    any()
        && (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .any(|m| m.kind == *kind)
}

/// Logs that `material` is inactive because of `why`, once.
fn warn_once(material: &str, why: &RegisterError) {
    log_once(format!("track material `{material}` is inactive: {why}"));
}

/// Logs `line` once.
fn log_once(line: String) {
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if !warned.contains(&line) {
        crate::create_log!("[create] {line}");
        warned.push(line);
    }
}

/// The diagnostics logged so far, for tests.
#[cfg(test)]
pub(crate) fn warned() -> Vec<String> {
    WARNED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The default state of curve model block `id`, if it is in the game and is not air (`isAir`: air,
/// cave air, void air). Whether its model draws anything the mod API does not say.
fn model_state(host: &dyn Host, id: &str) -> Option<BlockState> {
    if AIR.contains(&id) {
        return None;
    }
    host.block_state_default(host.block_key(id)?)
}

/// Checks every registered material as a world opens (and as a client's level loads) and marks
/// it active or inactive: its block and item must be in the game, its item must place its block,
/// and its block's states must act as Create's track. An active material's curve model blocks
/// are looked up too; one that is not there or is air draws Create's own piece, logged once.
/// Returns the active addon material ids.
pub(crate) fn check(host: &dyn Host) -> Vec<String> {
    let mut list = MATERIALS.write().unwrap_or_else(|e| e.into_inner());
    let mut active = Vec::new();
    for m in list.iter_mut() {
        let block_key = host.block_key(&m.block);
        let item_key = Identifier::parse(&m.item)
            .ok()
            .and_then(|id| host.item_key(&id));
        let why = match (block_key, item_key) {
            (None, _) => Some(RegisterError::UnknownBlock {
                id: m.block.clone(),
            }),
            (_, None) => Some(RegisterError::UnknownItem { id: m.item.clone() }),
            (Some(_), Some(item)) if host.item_block(item) != block_key => {
                Some(RegisterError::IncompatibleState {
                    id: m.block.clone(),
                })
            }
            (Some(_), Some(_))
                if crate::glue::states::aliased_key(m.block_key)
                    != Some(create_engine::Block::Track) =>
            {
                Some(RegisterError::IncompatibleState {
                    id: m.block.clone(),
                })
            }
            _ => None,
        };
        m.active = why.is_none();
        m.drawn = [None; 3];
        if let Some(why) = why {
            warn_once(&m.id, &why);
            continue;
        }
        active.push(m.id.clone());
        for (i, named) in m.models.iter().enumerate() {
            let Some(named) = named else {
                continue;
            };
            m.drawn[i] = model_state(host, named);
            if m.drawn[i].is_none() {
                log_once(format!(
                    "track material `{}`'s {} block `{named}` is not in this game or is air: Create's own {} is drawn",
                    m.id, PIECES[i], PIECES[i]
                ));
            }
        }
    }
    active
}

/// `create::api::trains::track::material_at`: the material id of the loaded block at `pos`.
pub(crate) fn material_at(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<String> {
    let state = level.block_state(host, pos)?;
    material_of_state(host, state)
}

/// The material id of a loaded block state: stock `create:andesite` for Create's track, or the
/// registered active addon material whose block it is.
pub(crate) fn material_of_state(_host: &dyn Host, state: BlockState) -> Option<String> {
    if state.block() == crate::glue::states::key(Block::Track) {
        return Some(STOCK_MATERIAL.to_owned());
    }
    (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.active && m.block_key == state.block())
        .map(|m| m.id.clone())
}

/// Whether `state` is a track of stock or an active addon material.
pub(crate) fn is_track_state(_host: &dyn Host, state: BlockState) -> bool {
    let block = state.block();
    block == crate::glue::states::key(Block::Track)
        || any()
            && (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
                .iter()
                .any(|m| m.active && m.block_key == block)
}

/// Whether `state` is the block of a registered material that is inactive in this game.
pub(crate) fn is_inactive_block(state: BlockState) -> bool {
    let block = state.block();
    any()
        && (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .any(|m| !m.active && m.block_key == block)
}

/// The material id of a placing/refund item: stock for `create:track`, or a registered
/// material's item. Unknown track-tagged items fall back to stock as Java's `fromItem` does.
pub(crate) fn material_of_item(_host: &dyn Host, item: ItemKey) -> Option<String> {
    if stock_item() == Some(item) {
        return Some(STOCK_MATERIAL.to_owned());
    }
    (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.item_key == item)
        .map(|m| m.id.clone())
}

/// The default state of `material`'s block, or `None` for an unknown or inactive material (so a
/// missing material block is never substituted with stock).
pub(crate) fn block_default(host: &dyn Host, material: &str) -> Option<BlockState> {
    if material == STOCK_MATERIAL {
        return host.block_state_default(crate::glue::states::key(Block::Track));
    }
    let key = (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.id == material)
        .filter(|m| m.active)
        .map(|m| m.block_key)?;
    host.block_state_default(key)
}

/// The active addon material `material`, if it is one.
fn active_material<T>(material: &str, f: impl FnOnce(&Registered) -> T) -> Option<T> {
    if material == STOCK_MATERIAL || !any() {
        return None;
    }
    (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.active && m.id == material)
        .map(f)
}

/// The item id that pays for, drops and refunds a curve of `material`: an active addon
/// material's item, else `create:track` (stock, or an unknown or inactive id, as
/// `TrackMaterial.deserialize` falls back to andesite; the curve keeps its id).
pub(crate) fn item_id_for_material(material: &str) -> String {
    active_material(material, |m| m.item.clone()).unwrap_or_else(|| STOCK_ITEM_ID.to_owned())
}

/// What a curve of `material` draws for its tie, left rail and right rail (`TrackModelHolder`):
/// each curve model block of an active addon material the last check found, else the piece of
/// `create` (Create's own partials) in its place for one that is not in the game or is air. A block
/// whose model is empty (a barrier) draws nothing: the mod API does not say when a model is empty.
/// Stock and unknown or inactive materials draw `create` whole.
pub(crate) fn curve_blocks(
    material: &str,
    create: [Option<BlockState>; 3],
) -> [Option<BlockState>; 3] {
    let own = active_material(material, |m| m.drawn).unwrap_or([None; 3]);
    std::array::from_fn(|i| own[i].or(create[i]))
}

#[cfg(test)]
mod tests {
    use super::super::tracks;
    use super::*;
    use crate::api::trains::track::{Material, RegisterError, register_material};
    use crate::api::trains::{bogeys, points};
    use crate::glue::deployer_clicks::{PLAYER, place};
    use crate::glue::trains::saved;
    use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::prelude::*;
    use crate::platform::{Hooks, ModEntry, Registrar, RegistrationContext, Tag};
    use create_engine::track::{End, Failure, STOCK_MATERIAL, TrackShape};
    use create_engine::track_curves::Saved;
    use create_engine::world::CreateWorld;
    use std::sync::OnceLock;

    const COPPER: &str = "mymod:copper";
    const COPPER_BLOCK: &str = "mymod:copper_track";
    const OAK: &str = "mymod:oak";
    const OAK_BLOCK: &str = "mymod:oak_track";
    const BIRCH: &str = "mymod:birch";
    const BIRCH_BLOCK: &str = "mymod:birch_track";
    const TIE: &str = "mymod:copper_tie";
    const LEFT: &str = "mymod:copper_rail_left";
    const RIGHT: &str = "mymod:copper_rail_right";
    const MISSING_RAIL: &str = "mymod:no_such_rail";
    /// Create's own curve pieces, facing south as the track renderer draws them.
    const CREATE_PIECES: [&str; 3] = [
        "create:part_track_tie[facing=south]",
        "create:part_track_segment_left[facing=south]",
        "create:part_track_segment_right[facing=south]",
    ];
    const MISSING_TRACK: &str = "mymod:missing_track";
    const MISSING_ITEM: &str = "mymod:missing_item";
    const MISSING_BLOCK: &str = "mymod:no_such_track";
    const MISSING_BLOCK_ITEM: &str = "mymod:no_such_item";
    const UNMAPPED_TRACK: &str = "mymod:unmapped_track";
    const BAD_TRACK: &str = "mymod:bad_state_track";
    const POINT_BLOCK: &str = "mymod:point_block";
    const BOGEY_BLOCK: &str = "mymod:bogey_block";

    static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    static REGISTERED: Mutex<Vec<(&'static str, Result<(), RegisterError>)>> =
        Mutex::new(Vec::new());
    static OTHERS: Mutex<Vec<(&'static str, bool)>> = Mutex::new(Vec::new());

    fn point(_: &points::PointQuery<'_>) -> Option<points::PointSpec> {
        None
    }

    fn process(
        _: &mut crate::api::processing::ProcessingQuery<'_>,
    ) -> crate::api::processing::Process {
        crate::api::processing::Process::Pass
    }

    fn none_link(
        _: &crate::api::links::LinkQuery<'_>,
    ) -> Option<crate::api::links::LinkParticipant> {
        None
    }

    fn state_name(block: &str, shape: &str, turn: bool) -> String {
        format!("{block}[shape={shape},turn={turn},waterlogged=false]")
    }

    fn wet_name(block: &str) -> String {
        format!("{block}[shape=xo,turn=false,waterlogged=true]")
    }

    fn stock(shape: &str, turn: bool) -> String {
        state_name("create:track", shape, turn)
    }

    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    fn mirrored(block: &str) -> Vec<(&'static str, u16)> {
        let mut out = Vec::new();
        let mut ordinal = 0u16;
        for shape in ["xo", "zo", "te", "tn", "ts", "tw"] {
            for turn in ["false", "true"] {
                out.push((
                    leak(format!(
                        "{block}[shape={shape},turn={turn},waterlogged=false]"
                    )),
                    ordinal,
                ));
                ordinal += 1;
            }
        }
        out.push((leak(wet_name(block)), ordinal));
        out.extend(slanted(block));
        out
    }

    fn slanted(block: &str) -> Vec<(&'static str, u16)> {
        let shapes = [("pd", false), ("pd", true), ("nd", false), ("nd", true)];
        (shapes.iter().zip(13..))
            .map(|(&(shape, turn), at)| (leak(state_name(block, shape, turn)), at))
            .collect()
    }

    fn extra_states() -> &'static [(&'static str, u16)] {
        let mut states = vec![(leak(wet_name("create:track")), 12u16)];
        states.extend(slanted("create:track"));
        for block in [
            COPPER_BLOCK,
            OAK_BLOCK,
            BIRCH_BLOCK,
            MISSING_TRACK,
            UNMAPPED_TRACK,
        ] {
            states.extend(mirrored(block));
        }
        states.push((leak(BAD_TRACK.to_owned()), 0));
        for block in [TIE, LEFT, RIGHT] {
            states.push((block, 0));
        }
        for piece in CREATE_PIECES {
            states.push((piece, 0));
        }
        Box::leak(states.into_boxed_slice())
    }

    struct Addon(fn(&mut dyn Registrar));

    #[crate::platform::__subscriptions]
    impl Hooks for Addon {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            (self.0)(r);
        }
    }

    fn setup(r: &mut dyn Registrar) {
        for block in [
            COPPER_BLOCK,
            OAK_BLOCK,
            BIRCH_BLOCK,
            MISSING_TRACK,
            UNMAPPED_TRACK,
            BAD_TRACK,
            POINT_BLOCK,
            BOGEY_BLOCK,
            TIE,
            LEFT,
            RIGHT,
        ] {
            r.block_key(block);
        }
        let kind = r
            .block_entity_type("mymod:track_kind")
            .blocks(&[
                COPPER_BLOCK,
                OAK_BLOCK,
                BIRCH_BLOCK,
                MISSING_TRACK,
                UNMAPPED_TRACK,
                BAD_TRACK,
            ])
            .build();
        let _ = KIND.set(kind);
        let point_kind = r
            .block_entity_type("mymod:point_kind")
            .blocks(&[POINT_BLOCK])
            .build();
        let bogey_kind = r
            .block_entity_type("mymod:bogey_kind")
            .blocks(&[BOGEY_BLOCK])
            .build();
        assert_eq!(
            points::register_point(r, POINT_BLOCK, &point_kind, point),
            Ok(())
        );
        assert_eq!(
            bogeys::register_bogey(
                r,
                BOGEY_BLOCK,
                &bogey_kind,
                bogeys::Geometry::new(0.5, 2.0, "mymod:style")
            ),
            Ok(())
        );
        let mut results: Vec<(&'static str, Result<(), RegisterError>)> = Vec::new();
        let mut ok = |name, result| results.push((name, result));
        ok(
            "copper",
            register_material(
                r,
                COPPER,
                &kind,
                Material::new(COPPER_BLOCK, COPPER_BLOCK)
                    .with_curve_models(TIE, LEFT, RIGHT)
                    .with_track_type("mymod:narrow"),
            ),
        );
        for (name, bad) in [("bad type", "narrow"), ("reserved type", "create:wide")] {
            let material = Material::new("mymod:free", "mymod:free").with_track_type(bad);
            ok(name, register_material(r, "mymod:typed", &kind, material));
        }
        ok(
            "oak",
            register_material(r, OAK, &kind, Material::new(OAK_BLOCK, OAK_BLOCK)),
        );
        // Air and a block not in the game draw Create's own tie and left rail; the right
        // rail is drawn with the block named for it, whichever that is.
        ok(
            "birch",
            register_material(
                r,
                BIRCH,
                &kind,
                Material::new(BIRCH_BLOCK, BIRCH_BLOCK).with_curve_models(
                    "minecraft:air",
                    MISSING_RAIL,
                    LEFT,
                ),
            ),
        );
        let mut half = Material::new("mymod:half_block", "mymod:half_item");
        half.left_rail = Some("Left Rail".to_owned());
        ok(
            "bad model id",
            register_material(r, "mymod:half", &kind, half),
        );
        ok(
            "bad id",
            register_material(r, "copper", &kind, Material::new("mymod:a", "mymod:a")),
        );
        ok(
            "too long id",
            register_material(
                r,
                &too_long_id(),
                &kind,
                Material::new("mymod:a", "mymod:a"),
            ),
        );
        ok(
            "reserved id create",
            register_material(
                r,
                "create:copper",
                &kind,
                Material::new("mymod:a", "mymod:a"),
            ),
        );
        ok(
            "reserved id minecraft",
            register_material(
                r,
                "minecraft:copper",
                &kind,
                Material::new("mymod:a", "mymod:a"),
            ),
        );
        ok(
            "bad block id",
            register_material(r, "mymod:a", &kind, Material::new("Copper", "mymod:a")),
        );
        ok(
            "reserved block create",
            register_material(
                r,
                "mymod:a",
                &kind,
                Material::new("create:track", "mymod:a"),
            ),
        );
        ok(
            "reserved block minecraft",
            register_material(
                r,
                "mymod:a",
                &kind,
                Material::new("minecraft:stone", "mymod:a"),
            ),
        );
        ok(
            "bad item id",
            register_material(r, "mymod:a", &kind, Material::new("mymod:a", "Copper")),
        );
        ok(
            "reserved item create",
            register_material(
                r,
                "mymod:a",
                &kind,
                Material::new("mymod:a", "create:track"),
            ),
        );
        ok(
            "reserved item minecraft",
            register_material(
                r,
                "mymod:a",
                &kind,
                Material::new("mymod:a", "minecraft:stick"),
            ),
        );
        ok(
            "duplicate id",
            register_material(
                r,
                COPPER,
                &kind,
                Material::new("mymod:fresh_block", "mymod:fresh_item"),
            ),
        );
        ok(
            "duplicate block",
            register_material(
                r,
                "mymod:duplicate_block",
                &kind,
                Material::new(COPPER_BLOCK, "mymod:fresh_item"),
            ),
        );
        ok(
            "duplicate item",
            register_material(
                r,
                "mymod:duplicate_item",
                &kind,
                Material::new("mymod:fresh_block", COPPER_BLOCK),
            ),
        );
        ok(
            "point block",
            register_material(
                r,
                "mymod:on_point",
                &point_kind,
                Material::new(POINT_BLOCK, "mymod:on_point_item"),
            ),
        );
        ok(
            "point kind",
            register_material(
                r,
                "mymod:on_point_kind",
                &point_kind,
                Material::new("mymod:fresh_track", "mymod:on_point_kind_item"),
            ),
        );
        ok(
            "bogey block",
            register_material(
                r,
                "mymod:on_bogey",
                &bogey_kind,
                Material::new(BOGEY_BLOCK, "mymod:on_bogey_item"),
            ),
        );
        ok(
            "missing item",
            register_material(
                r,
                "mymod:missing_item",
                &kind,
                Material::new(MISSING_TRACK, MISSING_ITEM).with_curve_models(TIE, LEFT, RIGHT),
            ),
        );
        ok(
            "missing block",
            register_material(
                r,
                "mymod:missing_block",
                &kind,
                Material::new(MISSING_BLOCK, MISSING_BLOCK_ITEM),
            ),
        );
        ok(
            "unmapped",
            register_material(
                r,
                "mymod:unmapped",
                &kind,
                Material::new(UNMAPPED_TRACK, UNMAPPED_TRACK),
            ),
        );
        ok(
            "bad state",
            register_material(
                r,
                "mymod:bad_state",
                &kind,
                Material::new(BAD_TRACK, BAD_TRACK),
            ),
        );
        REGISTERED.lock().unwrap().extend(results);
        let others = [
            (
                "point",
                points::register_point(r, COPPER_BLOCK, &kind, point).is_err(),
            ),
            (
                "bogey",
                bogeys::register_bogey(
                    r,
                    COPPER_BLOCK,
                    &kind,
                    bogeys::Geometry::new(0.5, 2.0, "mymod:style"),
                )
                .is_err(),
            ),
            (
                "kinetic part",
                crate::api::kinetics::register_part(r, COPPER_BLOCK, &kind, |_| None).is_err(),
            ),
            (
                "forwarder",
                crate::api::kinetics::register_forwarder(r, COPPER_BLOCK, |_| [false; 3]).is_err(),
            ),
            (
                "processing",
                crate::api::processing::register_belt_processing(COPPER_BLOCK, process).is_err(),
            ),
            (
                "spouting",
                crate::api::spouting::register_block(
                    COPPER_BLOCK,
                    crate::api::spouting::Behaviour::new(|_, _, _| 0),
                )
                .is_err(),
            ),
            (
                "link",
                crate::api::links::register_link(r, COPPER_BLOCK, &kind, none_link).is_err(),
            ),
            (
                "bracket",
                crate::api::blocks::register_bracket(r, COPPER_BLOCK).is_err(),
            ),
            (
                "pole",
                crate::api::blocks::register_encased_pole(r, COPPER_BLOCK).is_err(),
            ),
            (
                "rope",
                crate::api::blocks::register_rope_pulley(
                    r,
                    COPPER_BLOCK,
                    &kind,
                    crate::api::blocks::RopeParts {
                        rope: "mymod:fresh_rope",
                        magnet: "mymod:fresh_magnet",
                    },
                )
                .is_err(),
            ),
            (
                "acts_as",
                crate::api::blocks::acts_as(r, COPPER_BLOCK, &kind, "create:shaft").is_err(),
            ),
        ];
        OTHERS.lock().unwrap().extend(others);
    }

    /// A material id one byte longer than a curve keeps.
    fn too_long_id() -> String {
        let max = create_engine::track::MATERIAL_MAX;
        format!("mymod:{}", "a".repeat(max + 1 - "mymod:".len()))
    }

    fn material_server() -> (TestServer, CreateWorld) {
        let (mut s, world) = TestServer::with_create_and_addon(
            extra_states(),
            &[],
            Some(ModEntry::new("mymod", Box::new(Addon(setup)))),
        );
        for (state, item) in [
            (state_name(COPPER_BLOCK, "xo", false), COPPER_BLOCK),
            (state_name(OAK_BLOCK, "xo", false), OAK_BLOCK),
            (state_name(BIRCH_BLOCK, "xo", false), BIRCH_BLOCK),
            (state_name(MISSING_TRACK, "xo", false), MISSING_ITEM),
            (BAD_TRACK.to_owned(), BAD_TRACK),
        ] {
            let block = s.state(&state).block();
            let item = s.stack(item, 1).item();
            s.block_items.push((block, item));
        }
        s.missing_items.insert(MISSING_ITEM.to_owned());
        (s, world)
    }

    /// The materials that check out in the test game.
    fn active_ids() -> Vec<String> {
        [COPPER, OAK, BIRCH].map(str::to_owned).to_vec()
    }

    fn activate(s: &TestServer) -> Vec<String> {
        check(s)
    }

    /// Runs `f` in a world of the test materials, opened as the game opens one
    /// (`Trains::world_opened`).
    fn material_world(test: &str, f: impl FnOnce(&mut TestServer)) {
        unopened_material_world(test, |s| {
            open_world(s);
            let active: Vec<String> = (MATERIALS.read().unwrap().iter())
                .filter(|m| m.active)
                .map(|m| m.id.clone())
                .collect();
            assert_eq!(active, active_ids());
            f(s);
        });
    }

    /// The game's `world_opened` of the trains subsystem, which checks the materials.
    fn open_world(s: &mut TestServer) {
        use crate::glue::subsystem::Subsystem as _;
        super::super::railway::Trains.world_opened(s);
    }

    /// [`material_world`] before the world-open check ran.
    fn unopened_material_world(test: &str, f: impl FnOnce(&mut TestServer)) {
        isolated_assembly(test, || {
            let (mut s, world) = material_server();
            with_test_world(world, || {
                s.join(PLAYER);
                f(&mut s);
            });
        });
    }

    fn count(s: &TestServer, id: &str) -> u32 {
        s.carried(PLAYER)
            .into_iter()
            .filter(|(name, _)| name == id)
            .map(|(_, n)| n)
            .sum()
    }

    fn layer_kind() -> BlockEntityTypeKey {
        *KIND.get().unwrap()
    }

    /// A curved track fixture between two ends, for drops and refunds.
    fn curve(material: &str, girder: bool) -> Saved {
        Saved {
            from: [0, 64, 0],
            to: [8, 64, 8],
            starts: [[1.0, 64.0, 0.5], [8.5, 64.0, 8.0]],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            normals: [[0.0, 1.0, 0.0]; 2],
            girder,
            material: material.to_owned(),
        }
    }

    #[test]
    fn registration_refusals_role_conflicts_and_world_open_diagnostics() {
        material_world(
            "glue::trains::track_materials::tests::registration_refusals_role_conflicts_and_world_open_diagnostics",
            |s| {
                // A curve model block that isn't in the game must not be requested at
                // registration: the real game refuses to start for an unknown requested block.
                let requested = crate::platform::__private::resolve_block_keys(
                    std::iter::empty(),
                    |_| unreachable!(),
                )
                .unwrap_err();
                let requested_key = |id: &str| {
                    requested
                        .iter()
                        .any(|error| error.split_whitespace().last() == Some(id))
                };
                assert!(requested_key(COPPER_BLOCK));
                assert!(!requested_key(MISSING_RAIL), "{requested:?}");
                let results = REGISTERED.lock().unwrap().clone();
                let answer = |name: &str| {
                    results
                        .iter()
                        .find(|(n, _)| *n == name)
                        .unwrap_or_else(|| panic!("no `{name}`"))
                        .1
                        .clone()
                };
                assert_eq!(answer("copper"), Ok(()));
                assert_eq!(answer("oak"), Ok(()));
                assert_eq!(answer("birch"), Ok(()));
                let id = "narrow".to_owned();
                assert_eq!(answer("bad type"), Err(RegisterError::InvalidId { id }));
                let id = "create:wide".to_owned();
                assert_eq!(
                    answer("reserved type"),
                    Err(RegisterError::ReservedNamespace { id })
                );
                // A curve model id is checked as registered; the material is refused whole.
                assert_eq!(
                    answer("bad model id"),
                    Err(RegisterError::InvalidId {
                        id: "Left Rail".into()
                    })
                );
                assert!(!is_registered_id("mymod:half_block"));
                // Its curves would read back as Create's track.
                let id = too_long_id();
                assert_eq!(answer("too long id"), Err(RegisterError::InvalidId { id }));
                for (name, id) in [
                    ("bad id", "copper"),
                    ("reserved id create", "create:copper"),
                    ("reserved id minecraft", "minecraft:copper"),
                    ("bad block id", "Copper"),
                    ("reserved block create", "create:track"),
                    ("reserved block minecraft", "minecraft:stone"),
                    ("bad item id", "Copper"),
                    ("reserved item create", "create:track"),
                    ("reserved item minecraft", "minecraft:stick"),
                ] {
                    let expected = match name {
                        n if n.starts_with("bad") => RegisterError::InvalidId { id: id.into() },
                        _ => RegisterError::ReservedNamespace { id: id.into() },
                    };
                    assert_eq!(answer(name), Err(expected), "{name}");
                }
                for (name, id) in [
                    ("duplicate id", COPPER),
                    ("duplicate block", COPPER_BLOCK),
                    ("duplicate item", COPPER_BLOCK),
                    ("point block", POINT_BLOCK),
                    ("bogey block", BOGEY_BLOCK),
                ] {
                    assert_eq!(
                        answer(name),
                        Err(RegisterError::Duplicate { id: id.into() }),
                        "{name}"
                    );
                }
                // A conflicting block entity type is refused too.
                assert_eq!(
                    answer("point kind"),
                    Err(RegisterError::Duplicate {
                        id: "mymod:fresh_track".into()
                    })
                );
                // The deferred checks run at world open.
                for name in ["missing block", "missing item", "unmapped", "bad state"] {
                    assert_eq!(answer(name), Ok(()), "{name}");
                }
                let others = OTHERS.lock().unwrap().clone();
                for (name, refused) in others {
                    assert!(refused, "{name}");
                }
                let lines = warned();
                for (material, why) in [
                    ("mymod:missing_item", "not in this game"),
                    ("mymod:missing_block", "not in this game"),
                    ("mymod:unmapped", "cannot act as create:track"),
                    ("mymod:bad_state", "cannot act as create:track"),
                ] {
                    assert_eq!(
                        lines
                            .iter()
                            .filter(|l| l.contains(material) && l.contains(why))
                            .count(),
                        1,
                        "{material}: {lines:?}"
                    );
                }
                // A curve model block that is air or not in the game is logged once each and
                // draws Create's own piece; an inactive material's models are not looked up.
                for (piece, block) in [("tie", "minecraft:air"), ("left rail", MISSING_RAIL)] {
                    assert_eq!(
                        lines
                            .iter()
                            .filter(
                                |l| l.contains(&format!("`{BIRCH}`'s {piece} block `{block}`"))
                                    && l.contains(&format!(
                                        "is not in this game or is air: Create's own {piece} is drawn"
                                    ))
                            )
                            .count(),
                        1,
                        "{piece}: {lines:?}"
                    );
                }
                assert!(
                    !lines.iter().any(|l| l.contains(&format!("`{COPPER}`"))
                        || l.contains("`mymod:missing_item`'s")),
                    "{lines:?}"
                );
                // A second world-open check changes nothing and logs nothing new.
                let before = warned();
                assert_eq!(activate(s), active_ids());
                assert_eq!(warned(), before);

                // material_at reads the loaded block, not every curve through the cell.
                place(s, [0, 64, 0], &stock("xo", false));
                place(s, [2, 64, 0], &state_name(COPPER_BLOCK, "xo", false));
                place(s, [4, 64, 0], &state_name(UNMAPPED_TRACK, "xo", false));
                place(s, [6, 64, 0], BAD_TRACK);
                let level = {
                    let lv = s.level();
                    lv.level
                };
                let host: &dyn ServerHost = &*s;
                assert_eq!(
                    material_at(host, level, [0, 64, 0]).as_deref(),
                    Some(STOCK_MATERIAL)
                );
                assert_eq!(
                    material_at(host, level, [2, 64, 0]).as_deref(),
                    Some(COPPER)
                );
                assert_eq!(material_at(host, level, [4, 64, 0]), None);
                assert_eq!(material_at(host, level, [6, 64, 0]), None);
                assert_eq!(material_at(host, level, [100, 64, 100]), None);

                let stock_state = s.state(&stock("xo", false));
                let copper_state = s.state(&state_name(COPPER_BLOCK, "xo", false));
                let unmapped_state = s.state(&state_name(UNMAPPED_TRACK, "xo", false));
                let host: &dyn Host = &*s;
                assert!(tracks::is_track_state(host, stock_state));
                assert!(tracks::is_track_state(host, copper_state));
                assert!(!tracks::is_track_state(host, unmapped_state));
            },
        );
    }

    #[test]
    fn placed_at_and_join_refuse_unknown_or_inactive_materials_without_stock_fallback() {
        material_world(
            "glue::trains::track_materials::tests::placed_at_and_join_refuse_unknown_or_inactive_materials_without_stock_fallback",
            |s| {
                let player = s.player(PLAYER).unwrap();
                let level = {
                    let lv = s.level();
                    lv.level
                };
                let host: &dyn Host = &*s;
                for material in ["mymod:missing_item", "mymod:unknown", STOCK_MATERIAL] {
                    let placed = tracks::placed_at(
                        host,
                        level,
                        player,
                        [1.0, 0.0, 0.0],
                        [4, 64, 0],
                        material,
                    );
                    if material == STOCK_MATERIAL {
                        assert_eq!(placed, Some(s.state(&stock("xo", false))));
                    } else {
                        assert_eq!(placed, None, "{material}");
                    }
                }
                // A registered active material's new state uses its own block, not stock.
                assert_eq!(
                    tracks::placed_at(host, level, player, [1.0, 0.0, 0.0], [4, 64, 0], COPPER),
                    Some(s.state(&state_name(COPPER_BLOCK, "xo", false)))
                );
                // Nothing goes where an entity stands; a client can't tell.
                s.in_the_way.insert([4, 64, 0]);
                let ahead = [1.0, 0.0, 0.0];
                let placed = |s: &TestServer| {
                    tracks::placed_at(s, level, player, ahead, [4, 64, 0], STOCK_MATERIAL)
                };
                assert_eq!(placed(s), None);
                s.me = Some(PLAYER);
                assert_eq!(placed(s), Some(s.state(&stock("xo", false))));
                s.me = None;
                s.in_the_way.clear();
                // Joining with an inactive material's state is refused without spending or
                // laying stock track.
                place(s, [0, 64, 0], &stock("xo", false));
                let held = s.stack(COPPER_BLOCK, 64);
                s.act(PLAYER, Some(&held));
                let state = s.state(&state_name(MISSING_TRACK, "xo", false));
                let player = s.player(PLAYER).unwrap();
                let look = [1.0, 0.0, 0.0];
                let second = tracks::Second {
                    pos: [4, 64, 0],
                    state,
                    look,
                    player,
                    item: held.item(),
                    material: "mymod:missing_item".to_owned(),
                    extended: false,
                    preview: false,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                {
                    let lv = s.level();
                    assert!(tracks::join(&*lv.host, lv.level, from, &second, 32).is_none());
                }
                assert_eq!(count(s, COPPER_BLOCK), 64);
                assert_eq!(count(s, "create:track"), 0);
            },
        );
    }

    #[test]
    fn a_held_material_lays_copper_straights_and_curves_at_both_ends_and_saves_it() {
        material_world(
            "glue::trains::track_materials::tests::a_held_material_lays_copper_straights_and_curves_at_both_ends_and_saves_it",
            |s| {
                let kind = layer_kind();
                s.entity_block(&stock("xo", false), kind);
                s.entity_block(&stock("zo", false), kind);
                s.entity_block(&state_name(COPPER_BLOCK, "xo", false), kind);
                s.entity_block(&state_name(COPPER_BLOCK, "zo", false), kind);

                // A straight run from a wet stock track: new blocks take the held copper
                // block, the stock end stays stock, and the run copies the shared properties
                // before setting water by the cell (dry here).
                place(s, [0, 64, 0], &wet_name("create:track"));
                let held = s.stack(COPPER_BLOCK, 64);
                s.act(PLAYER, Some(&held));
                let look = [1.0, 0.0, 0.0];
                let player = s.player(PLAYER).unwrap();
                let to_state = s.state(&state_name(COPPER_BLOCK, "xo", false));
                let second = tracks::Second {
                    pos: [4, 64, 0],
                    state: to_state,
                    look,
                    player,
                    item: held.item(),
                    material: COPPER.to_owned(),
                    extended: false,
                    preview: false,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                let asked = {
                    let lv = s.level();
                    tracks::join(&*lv.host, lv.level, from, &second, 32).unwrap()
                };
                assert!(asked.info.valid, "{:?}", asked.info.message);
                assert_eq!(
                    asked.tracks, 4,
                    "four new straight cells from the existing track"
                );
                let before = count(s, COPPER_BLOCK);
                {
                    let mut lv = s.level();
                    assert_eq!(tracks::lay_track(&mut lv, from, &second), Ok(None));
                }
                assert_eq!(before - count(s, COPPER_BLOCK), asked.tracks as u32);
                assert_eq!(count(s, "create:track"), 0);
                assert_eq!(s.blocks[&[0, 64, 0]], s.state(&wet_name("create:track")));
                for x in 1..=4 {
                    assert_eq!(
                        s.blocks[&[x, 64, 0]],
                        s.state(&state_name(COPPER_BLOCK, "xo", false)),
                        "cell {x}"
                    );
                }

                // A curve from a stock track to an existing copper track: both ends stay the
                // blocks they were, marked turn; the curve belongs to the held copper material.
                place(s, [20, 64, 0], &stock("xo", false));
                place(s, [28, 64, 8], &state_name(COPPER_BLOCK, "zo", false));
                let player = s.player(PLAYER).unwrap();
                let look = [0.7, 0.0, 0.7];
                let to_state = s.state(&state_name(COPPER_BLOCK, "zo", false));
                let second = tracks::Second {
                    pos: [28, 64, 8],
                    state: to_state,
                    look,
                    player,
                    item: held.item(),
                    material: COPPER.to_owned(),
                    extended: false,
                    preview: false,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let from = End::select([20, 64, 0], TrackShape::Xo, look);
                {
                    let mut lv = s.level();
                    assert_eq!(tracks::lay_track(&mut lv, from, &second), Ok(None));
                }
                assert_eq!(s.blocks[&[20, 64, 0]], s.state(&stock("xo", true)));
                assert_eq!(
                    s.blocks[&[28, 64, 8]],
                    s.state(&state_name(COPPER_BLOCK, "zo", true))
                );
                let (primary, reverse) = with_world(|w| {
                    let c = &w.dims[0].track_curves;
                    (
                        c.drawn_from([20, 64, 0]),
                        c.at[&[28, 64, 8]][0].material.clone(),
                    )
                })
                .unwrap();
                assert_eq!(primary.len(), 1);
                assert_eq!(primary[0].from, [20, 64, 0]);
                assert_eq!(primary[0].to, [28, 64, 8]);
                assert_eq!(primary[0].material, COPPER);
                assert_eq!(reverse, COPPER);

                // The saved copy at the other end carries the material too.
                let saved = saved::curves_to_nbt(&primary);
                let Tag::List(list) = saved else {
                    panic!("curves list")
                };
                let Some(Tag::Compound(first)) = list.first() else {
                    panic!("curve compound")
                };
                assert_eq!(
                    first.get(&"Material".into()),
                    Some(&Tag::String(COPPER.into()))
                );
                let secondary = saved::secondary_to_nbt(&primary[0]);
                let Tag::Compound(second_tag) = secondary else {
                    panic!("secondary compound")
                };
                assert_eq!(
                    second_tag.get(&"Material".into()),
                    Some(&Tag::String(COPPER.into()))
                );

                // The track block entity gets the curve when synced.
                {
                    let mut lv = s.level();
                    tracks::sync(&mut lv);
                }
                let data = &s.entity_data[&[20, 64, 0]];
                let curves = saved::curves_of(data.get(&tracks::CURVES.into()));
                assert_eq!(curves.len(), 1);
                assert_eq!(curves[0].material, COPPER);
            },
        );
    }

    #[test]
    fn payment_and_preview_cost_use_the_material_item_not_stock() {
        material_world(
            "glue::trains::track_materials::tests::payment_and_preview_cost_use_the_material_item_not_stock",
            |s| {
                place(s, [0, 64, 0], &stock("xo", false));
                // Give the player stock track only: a copper join cannot spend it.
                let stock_stack = s.stack("create:track", 64);
                let copper_stack = s.stack(COPPER_BLOCK, 1);
                let slots = &mut s.fake.players.get_mut(PLAYER).unwrap().slots;
                slots.insert(-106, stock_stack);
                s.act(PLAYER, Some(&copper_stack));
                let look = [0.7, 0.0, 0.7];
                let player = s.player(PLAYER).unwrap();
                let to_state = s.state(&state_name(OAK_BLOCK, "zo", false));
                let second = tracks::Second {
                    pos: [8, 64, 8],
                    state: to_state,
                    look,
                    player,
                    item: copper_stack.item(),
                    material: COPPER.to_owned(),
                    extended: false,
                    preview: true,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                {
                    let lv = s.level();
                    let asked = tracks::join(&*lv.host, lv.level, from, &second, 32).unwrap();
                    assert!(!asked.has_tracks);
                    assert!(!asked.info.valid);
                    assert_eq!(asked.info.message, Some(Failure::NotEnoughTracks));
                }
                // With enough copper, the preview is valid and paying takes copper only.
                let copper_stack = s.stack(COPPER_BLOCK, 64);
                s.act(PLAYER, Some(&copper_stack));
                let player = s.player(PLAYER).unwrap();
                let second = tracks::Second {
                    pos: [8, 64, 8],
                    state: to_state,
                    look,
                    player,
                    item: copper_stack.item(),
                    material: COPPER.to_owned(),
                    extended: false,
                    preview: false,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let asked = {
                    let lv = s.level();
                    tracks::join(&*lv.host, lv.level, from, &second, 32).unwrap()
                };
                assert!(asked.info.valid);
                assert!(asked.has_tracks);
                let before_copper = count(s, COPPER_BLOCK);
                let before_stock = count(s, "create:track");
                {
                    let mut lv = s.level();
                    assert_eq!(tracks::lay_track(&mut lv, from, &second), Ok(None));
                }
                assert_eq!(before_copper - count(s, COPPER_BLOCK), asked.tracks as u32);
                assert_eq!(count(s, "create:track"), before_stock);
            },
        );
    }

    #[test]
    fn a_track_taken_up_with_the_wrench_gives_its_curves_instead_of_dropping_them() {
        material_world(
            "glue::trains::track_materials::tests::a_track_taken_up_with_the_wrench_gives_its_curves_instead_of_dropping_them",
            |s| {
                let copper = curve(COPPER, false);
                let other = Saved {
                    from: [20, 64, 0],
                    to: [28, 64, 8],
                    ..curve(STOCK_MATERIAL, false)
                };
                let tracks = |c: &Saved| (c.curve().segments as u32).div_ceil(2);
                with_world(|w| {
                    let c = &mut w.dims[0].track_curves;
                    c.add(copper.clone());
                    c.add(other.clone());
                    c.remove_at(copper.to);
                    c.remove_at(other.from);
                });
                let player = s.player(PLAYER).unwrap();
                tracks::give_curves_of(&mut s.level(), player, copper.to);
                assert_eq!(count(s, COPPER_BLOCK), tracks(&copper));
                assert_eq!(count(s, "create:track"), 0);
                // Only the one broken elsewhere drops.
                s.dropped.clear();
                tracks::drop_curves(&mut s.level());
                assert_eq!(s.dropped.len() as u32, tracks(&other));
            },
        );
    }

    /// Issue #1571: many curves taken up in one tick drop all they cost, but few items apart.
    #[test]
    fn many_curves_at_once_drop_whole_stacks() {
        material_world(
            "glue::trains::track_materials::tests::many_curves_at_once_drop_whole_stacks",
            |s| {
                let many = 200;
                with_world(|w| {
                    let c = &mut w.dims[0].track_curves;
                    for i in 0..many {
                        let along = |mut p: [i32; 3]| {
                            p[1] += i;
                            p
                        };
                        let mut next = curve(STOCK_MATERIAL, true);
                        (next.from, next.to) = (along(next.from), along(next.to));
                        next.starts = next.starts.map(|p| [p[0], p[1] + f64::from(i), p[2]]);
                        c.add(next.clone());
                        c.remove_at(next.from);
                    }
                });
                tracks::drop_curves(&mut s.level());
                let each = (curve(STOCK_MATERIAL, true).curve().segments as u32).div_ceil(2);
                let of = |id: &str| -> u32 {
                    let drops = s.dropped.iter().zip(&s.dropped_items);
                    drops.filter(|(_, (_, i))| i == id).map(|(d, _)| d.1).sum()
                };
                assert_eq!(of("create:track"), each * many as u32);
                assert_eq!(of("create:metal_girder"), 2 * each * many as u32);
                let apart = s.dropped.iter().filter(|d| d.1 == 1).count();
                assert!((900..=1024).contains(&apart), "{apart} apart");
                assert!(s.dropped.len() < 1024 + 2 * many as usize);
            },
        );
    }

    #[test]
    fn refunds_and_drops_follow_the_curve_material_and_fall_back_to_stock() {
        material_world(
            "glue::trains::track_materials::tests::refunds_and_drops_follow_the_curve_material_and_fall_back_to_stock",
            |s| {
                let copper = curve(COPPER, true);
                let tracks_wanted = (copper.curve().segments as u32).div_ceil(2);
                let girders = tracks_wanted * 2;
                let player = s.player(PLAYER).unwrap();
                // Primary end and reversed copy refund the same copper item.
                for save in [copper.clone(), copper.clone().secondary()] {
                    let mut lv = s.level();
                    tracks::give_curve_items(&mut lv, player, &save);
                }
                assert_eq!(count(s, COPPER_BLOCK), tracks_wanted * 2);
                assert_eq!(count(s, "create:track"), 0);
                assert_eq!(count(s, "create:metal_girder"), girders * 2);
                // A material that is unknown (its mod removed) or inactive here refunds
                // Create's track, as Create reads it as andesite; girders refund as ever.
                for (n, material) in ["mymod:removed", "mymod:missing_item"]
                    .into_iter()
                    .enumerate()
                {
                    {
                        let mut lv = s.level();
                        tracks::give_curve_items(&mut lv, player, &curve(material, true));
                    }
                    let n = n as u32 + 1;
                    assert_eq!(count(s, "create:track"), tracks_wanted * n, "{material}");
                    assert_eq!(count(s, COPPER_BLOCK), tracks_wanted * 2, "{material}");
                    assert_eq!(count(s, MISSING_ITEM), 0, "{material}");
                    assert_eq!(
                        count(s, "create:metal_girder"),
                        girders * (2 + n),
                        "{material}"
                    );
                }

                // Drops: copper tracks at each even sleeper segment, never stock.
                s.dropped_items.clear();
                {
                    let mut lv = s.level();
                    tracks::spawn_curve_items(&mut lv, &copper);
                }
                let dropped: Vec<_> = s.dropped_items.iter().map(|(_, id)| id.as_str()).collect();
                assert_eq!(
                    dropped.iter().filter(|id| **id == COPPER_BLOCK).count() as u32,
                    tracks_wanted
                );
                assert_eq!(
                    dropped
                        .iter()
                        .filter(|id| **id == "create:metal_girder")
                        .count() as u32,
                    girders
                );
                assert!(!dropped.contains(&"create:track"));
                // An unknown or inactive material drops Create's track and the girders.
                for material in ["mymod:removed", "mymod:missing_item"] {
                    s.dropped_items.clear();
                    {
                        let mut lv = s.level();
                        tracks::spawn_curve_items(&mut lv, &curve(material, true));
                    }
                    let dropped: Vec<_> =
                        s.dropped_items.iter().map(|(_, id)| id.as_str()).collect();
                    let of = |id: &str| dropped.iter().filter(|d| **d == id).count() as u32;
                    assert_eq!(of("create:track"), tracks_wanted, "{material}");
                    assert_eq!(of("create:metal_girder"), girders, "{material}");
                    assert_eq!(dropped.len() as u32, tracks_wanted + girders, "{material}");
                }
            },
        );
    }

    /// A curve whose material is unknown, or registered but inactive in this game, keeps its id
    /// through saves and works as Create's own track: Create's pieces draw it and it pays in
    /// Create's track. A material that becomes active again takes its curves back.
    #[test]
    fn unknown_and_inactive_curves_work_as_stock_and_keep_their_ids() {
        material_world(
            "glue::trains::track_materials::tests::unknown_and_inactive_curves_work_as_stock_and_keep_their_ids",
            |s| {
                let create = CREATE_PIECES.map(|p| Some(s.state(p)));
                let own = [TIE, LEFT, RIGHT].map(|b| Some(s.state(b)));
                for material in [STOCK_MATERIAL, OAK, "mymod:removed", "mymod:missing_item"] {
                    assert_eq!(curve_blocks(material, create), create, "{material}");
                }
                assert_eq!(curve_blocks(COPPER, create), own);
                // Each piece falls back on its own: air and a missing block draw Create's.
                assert_eq!(
                    curve_blocks(BIRCH, create),
                    [create[0], create[1], Some(s.state(LEFT))]
                );
                // Without Create's partials either, a piece is left out rather than guessed.
                assert_eq!(curve_blocks("mymod:removed", [None; 3]), [None; 3]);
                assert_eq!(curve_blocks(COPPER, [None; 3]), own);

                assert_eq!(item_id_for_material(STOCK_MATERIAL), "create:track");
                assert_eq!(item_id_for_material(COPPER), COPPER_BLOCK);
                assert_eq!(item_id_for_material("mymod:removed"), "create:track");
                assert_eq!(item_id_for_material("mymod:missing_item"), "create:track");

                // The ids survive a save and load at both ends.
                for material in ["mymod:removed", "mymod:missing_item"] {
                    let gone = curve(material, false);
                    let Tag::List(mut list) = saved::curves_to_nbt(std::slice::from_ref(&gone))
                    else {
                        panic!("curves list")
                    };
                    list.push(saved::secondary_to_nbt(&gone));
                    let tag = Tag::List(list);
                    assert_eq!(saved::curves_of(Some(&tag)), vec![gone.clone()]);
                    assert_eq!(
                        saved::secondaries_of(Some(&tag)),
                        vec![gone.clone().secondary()]
                    );
                }

                // The inactive material's item comes back: its curves are its own again.
                s.missing_items.remove(MISSING_ITEM);
                let active = check(s);
                assert!(
                    active.contains(&"mymod:missing_item".to_owned()),
                    "{active:?}"
                );
                assert_eq!(item_id_for_material("mymod:missing_item"), MISSING_ITEM);
                assert_eq!(curve_blocks("mymod:missing_item", create), own);
                // And gone again, it falls back again.
                s.missing_items.insert(MISSING_ITEM.to_owned());
                assert_eq!(check(s), active_ids());
                assert_eq!(item_id_for_material("mymod:missing_item"), "create:track");
                assert_eq!(curve_blocks("mymod:missing_item", create), create);
            },
        );
    }

    /// Records the block states a draw draws.
    #[derive(Default)]
    struct Blocks(Vec<BlockState>);

    impl crate::platform::BlockEntityDrawContext for Blocks {
        fn push(&mut self) {}
        fn pop(&mut self) {}
        fn translate(&mut self, _: [f32; 3]) {}
        fn rotate_about(&mut self, _: [f32; 3], _: f32, _: [f32; 3]) {}
        fn scale(&mut self, _: [f32; 3]) {}
        fn keep(&mut self) {}
        fn partial(&self) -> f32 {
            0.0
        }
        fn game_time(&self) -> i64 {
            0
        }
        fn animation_time(&self) -> f64 {
            0.0
        }
        fn light(&self) -> u32 {
            0
        }
        fn set_light(&mut self, _: u32) {}
        fn level_light(&mut self) {}
        fn unlit(&mut self, _: bool) {}
        fn quad(&mut self, _: &str, _: [[f32; 3]; 4], _: [f32; 4], _: u32) -> bool {
            true
        }
        fn textured_quad(
            &mut self,
            _: crate::platform::RenderTypeRef,
            _: [[f32; 3]; 4],
            _: [[f32; 2]; 4],
            _: u32,
        ) -> bool {
            true
        }
        fn cube(
            &mut self,
            _: [f32; 3],
            _: [f32; 3],
            _: [Option<crate::platform::CubeFace<'_>>; 6],
            _: u32,
        ) -> bool {
            true
        }
        fn block(&mut self, state: BlockState) -> bool {
            self.0.push(state);
            true
        }
        fn item(
            &mut self,
            _: &crate::platform::ItemStack,
            _: crate::platform::ItemDisplayContext,
            _: Option<f32>,
            _: i32,
        ) -> bool {
            true
        }
        fn spin(&mut self, _: [f32; 3], _: [f32; 3], _: f32, _: f32) {}
        fn still(&mut self) {}
        fn model(
            &mut self,
            _: crate::platform::ModelRef,
            _: u32,
        ) -> Result<(), crate::platform::ModelError> {
            Ok(())
        }
        fn terrain_model(
            &mut self,
            _: crate::platform::ModelRef,
            _: crate::platform::TerrainModelOptions<'_>,
        ) -> Result<(), crate::platform::ModelError> {
            Ok(())
        }
        fn text(
            &mut self,
            _: &crate::platform::Text,
            _: [f32; 2],
            _: u32,
            _: bool,
            _: Option<u32>,
        ) -> Result<f32, crate::platform::TextFormError> {
            Ok(0.0)
        }
        fn text_width(&self, _: &crate::platform::Text) -> f32 {
            0.0
        }
        fn model_part(&mut self, _: &crate::platform::ModelPart, _: &str, _: u32) -> bool {
            true
        }
        fn fluid_box(
            &mut self,
            _: &crate::platform::FluidStack,
            _: [f32; 6],
            _: crate::platform::FluidBoxOptions,
        ) {
        }
    }

    /// The curve draw loop draws each curve's material blocks in place of Create's pieces, a
    /// tie and both rails for every segment, on turned and mirrored curves alike; Create's own
    /// for stock, other materials without models and unknown ids; and a girder curve's beams
    /// under either.
    #[test]
    fn a_curve_draws_its_material_tie_and_rails_else_create_pieces() {
        material_world(
            "glue::trains::track_materials::tests::a_curve_draws_its_material_tie_and_rails_else_create_pieces",
            |s| {
                let create = CREATE_PIECES.map(|p| Some(s.state(p)));
                let girders = [Some(s.state(AIR)); 3];
                let [tie, left, right] = [TIE, LEFT, RIGHT].map(|b| s.state(b));
                let [create_tie, create_left, create_right] = create.map(Option::unwrap);
                let drawn = |curves: &[Saved]| {
                    let mut blocks = Blocks::default();
                    tracks::draw_curves(&mut blocks, [0, 64, 0], curves, create, girders);
                    blocks.0
                };
                let of = |drawn: &[BlockState], state: BlockState| {
                    drawn.iter().filter(|b| **b == state).count()
                };
                let base = curve(COPPER, false);
                let segments = base.curve().segments;
                for mirror in create_engine::schematic::Mirror::ALL {
                    for rotation in create_engine::schematic::Rotation::ALL {
                        let case = format!("{mirror:?} {rotation:?}");
                        let copper = base.clone().transformed(mirror, rotation);
                        let blocks = drawn(std::slice::from_ref(&copper));
                        for piece in [tie, left, right] {
                            assert_eq!(of(&blocks, piece), segments, "{case}");
                        }
                        assert_eq!(blocks.len(), 3 * segments, "{case}");
                        for piece in [create_tie, create_left, create_right] {
                            assert_eq!(of(&blocks, piece), 0, "{case}");
                        }
                    }
                }
                for material in [STOCK_MATERIAL, OAK, "mymod:removed", "mymod:missing_item"] {
                    let blocks = drawn(&[curve(material, false)]);
                    for piece in [create_tie, create_left, create_right] {
                        assert_eq!(of(&blocks, piece), segments, "{material}");
                    }
                    assert_eq!(blocks.len(), 3 * segments, "{material}");
                }
                // Birch: Create's tie and left rail, its right rail drawn with the left block.
                let blocks = drawn(&[curve(BIRCH, false)]);
                assert_eq!(of(&blocks, create_tie), segments);
                assert_eq!(of(&blocks, create_left), segments);
                assert_eq!(of(&blocks, left), segments);
                assert_eq!(of(&blocks, create_right), 0);
                // A girder curve adds its beams to the material's pieces.
                let girder = drawn(&[curve(COPPER, true)]);
                assert_eq!(of(&girder, tie), segments);
                assert!(of(&girder, girders[0].unwrap()) > 0);
            },
        );
    }

    /// The game's `world_opened` checks the registered materials: until it runs a material is
    /// taken at its word; after it, one that fails is no track, and the curve model blocks are
    /// looked up.
    #[test]
    fn world_opened_checks_the_materials_and_their_curve_models() {
        unopened_material_world(
            "glue::trains::track_materials::tests::world_opened_checks_the_materials_and_their_curve_models",
            |s| {
                let missing = s.state(&state_name(MISSING_TRACK, "xo", false));
                let create = CREATE_PIECES.map(|p| Some(s.state(p)));
                let own = [TIE, LEFT, RIGHT].map(|b| Some(s.state(b)));
                assert!(is_track_state(&*s, missing));
                assert_eq!(curve_blocks(COPPER, create), create);
                assert!(warned().is_empty(), "{:?}", warned());
                open_world(s);
                assert!(!is_track_state(&*s, missing));
                assert!(is_track_state(
                    &*s,
                    s.state(&state_name(COPPER_BLOCK, "xo", false))
                ));
                assert_eq!(curve_blocks(COPPER, create), own);
                assert_eq!(item_id_for_material("mymod:missing_item"), "create:track");
                assert!(
                    warned().iter().any(|l| l.contains("mymod:missing_item")),
                    "{:?}",
                    warned()
                );
            },
        );
    }

    /// A client that joins a server runs no `world_opened`: Create's own `client_level_load`
    /// checks the materials there, so one that fails is no track on that client and its curves
    /// draw the curve model blocks.
    #[test]
    fn a_client_s_level_load_checks_the_materials_and_their_curve_models() {
        unopened_material_world(
            "glue::trains::track_materials::tests::a_client_s_level_load_checks_the_materials_and_their_curve_models",
            |s| {
                let missing = s.state(&state_name(MISSING_TRACK, "xo", false));
                let create = CREATE_PIECES.map(|p| Some(s.state(p)));
                let own = [TIE, LEFT, RIGHT].map(|b| Some(s.state(b)));
                assert!(is_track_state(&*s, missing));
                assert_eq!(curve_blocks(COPPER, create), create);
                assert!(warned().is_empty(), "{:?}", warned());
                // The game's dispatch, to the `Create` hooks the test game installed.
                crate::platform::dispatch_client_level_load(s, "minecraft:overworld");
                assert!(!is_track_state(&*s, missing));
                assert!(is_track_state(
                    &*s,
                    s.state(&state_name(COPPER_BLOCK, "xo", false))
                ));
                assert_eq!(curve_blocks(COPPER, create), own);
                assert!(
                    warned().iter().any(|l| l.contains("mymod:missing_item")),
                    "{:?}",
                    warned()
                );
            },
        );
    }

    #[test]
    fn an_interrupted_material_curve_is_not_added_and_a_missing_material_lays_nothing() {
        material_world(
            "glue::trains::track_materials::tests::an_interrupted_material_curve_is_not_added_and_a_missing_material_lays_nothing",
            |s| {
                place(s, [0, 64, 0], &stock("xo", false));
                let held = s.stack(COPPER_BLOCK, 64);
                s.act(PLAYER, Some(&held));
                let look = [0.7, 0.0, 0.7];
                let player = s.player(PLAYER).unwrap();
                let to_state = s.state(&state_name(COPPER_BLOCK, "zo", false));
                let second = tracks::Second {
                    pos: [8, 64, 8],
                    state: to_state,
                    look,
                    player,
                    item: held.item(),
                    material: COPPER.to_owned(),
                    extended: false,
                    preview: false,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                // The far end refuses its write: no curve joins the two ends.
                s.refuse.insert([8, 64, 8]);
                {
                    let mut lv = s.level();
                    let _ = tracks::lay_track(&mut lv, from, &second);
                }
                assert!(
                    with_world(|w| {
                        w.dims[0].track_curves.drawn_from([0, 64, 0]).is_empty()
                            && !w.dims[0].track_curves.connected([0, 64, 0], [8, 64, 8])
                    })
                    .unwrap()
                );
                // No copper block replaced the refused cell, and no stock block took its place.
                assert_ne!(
                    s.blocks.get(&[8, 64, 8]).map(|b| b.block()),
                    Some(s.state(&state_name(COPPER_BLOCK, "zo", false)).block())
                );
                assert_ne!(
                    s.blocks.get(&[8, 64, 8]).map(|b| b.block()),
                    Some(s.state(&stock("zo", false)).block())
                );
                // A curve whose material is inactive is never laid as stock either.
                let missing_state = s.state(&state_name(MISSING_TRACK, "zo", false));
                let held = s.stack(COPPER_BLOCK, 64);
                s.act(PLAYER, Some(&held));
                let player = s.player(PLAYER).unwrap();
                let second = tracks::Second {
                    pos: [8, 64, 12],
                    state: missing_state,
                    look,
                    player,
                    item: held.item(),
                    material: "mymod:missing_item".to_owned(),
                    extended: false,
                    preview: false,
                    tilted: false,
                    joined: &|_, _| false,
                };
                let refused = {
                    let lv = s.level();
                    tracks::join(&*lv.host, lv.level, from, &second, 32).is_none()
                };
                assert!(refused);
                let before = count(s, COPPER_BLOCK);
                {
                    let mut lv = s.level();
                    assert_eq!(tracks::lay_track(&mut lv, from, &second), Err(None));
                }
                assert_eq!(count(s, COPPER_BLOCK), before);
                assert_ne!(
                    s.blocks.get(&[8, 64, 12]).map(|b| b.block()),
                    Some(s.state(&stock("zo", false)).block())
                );
            },
        );
    }

    /// A curve laid from a track that came in with its column is saved, and one taken off is not:
    /// the engine never has a state for an addon's track.
    #[test]
    fn a_loaded_track_saves_the_curves_it_has() {
        use crate::glue::entity_data::{note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        const C: [i32; 3] = [8, 64, -8];
        material_world(
            "glue::trains::track_materials::tests::a_loaded_track_saves_the_curves_it_has",
            |s| {
                for (block, kind) in [
                    ("create:track", "create:kinetic"),
                    (COPPER_BLOCK, "mymod:track_kind"),
                ] {
                    resolve_block_entity_types([kind], |_| Some(())).unwrap();
                    let id = block_entity_type_key(kind).unwrap();
                    s.place(A, &state_name(block, "xo", true));
                    s.place(B, &state_name(block, "zo", true));
                    s.place(C, &state_name(block, "zo", true));
                    with_world(|w| w.dims[0] = Default::default());
                    s.set_entity_kind(A, id);
                    let first = curve(COPPER, false);
                    let second = Saved {
                        to: C,
                        ..first.clone()
                    };
                    let data = Compound::from([
                        ("Connections".into(), saved::curves_to_nbt(&[first])),
                        ("create:fields".into(), Tag::Byte(1)),
                    ]);
                    s.entity_data.insert(A, data.clone());
                    let level = s.level().level;
                    note_loaded(level, A, create_engine::Block::Track, data);
                    crate::glue::load_entities(&mut s.level());
                    crate::glue::told::tests::tell(s, A, id);
                    let mut saved_curves = || {
                        persist::mark_unsaved(0, [0, 0]);
                        persist::publish(&mut s.level());
                        let track = create_engine::Block::Track;
                        let tag = read_keys(level, A, track, &["Connections"], 1 << 20).unwrap();
                        let curves = saved::curves_of(tag.get(&"Connections".into()));
                        let mut ends: Vec<_> = curves.iter().map(|c| c.to).collect();
                        ends.sort_unstable();
                        ends
                    };
                    assert_eq!(saved_curves(), [B], "{block}");
                    with_world(|w| w.dims[0].track_curves.add(second));
                    assert_eq!(saved_curves(), [C, B], "{block}");
                    with_world(|w| w.dims[0].track_curves.remove_curve(A, B));
                    assert_eq!(saved_curves(), [C], "{block}");
                }
            },
        );
    }

    /// #1305: a track read from its save draws the curves its data lists, whether the railway's
    /// copy was put back before or after: a curve the railway still had and the track no longer
    /// lists doesn't come back.
    #[test]
    fn a_track_read_from_its_save_wins_over_the_railway_s_older_curves() {
        use super::super::railway::Trains;
        use super::super::railway_data;
        use crate::glue::entity_data::note_loaded;
        use crate::glue::subsystem::Subsystem as _;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        const C: [i32; 3] = [8, 64, -8];
        material_world(
            "glue::trains::track_materials::tests::a_track_read_from_its_save_wins_over_the_railway_s_older_curves",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                s.place(A, &stock("xo", true));
                s.place(B, &stock("zo", true));
                s.place(C, &stock("zo", true));
                s.set_entity_kind(A, id);
                crate::glue::world::note_level(s.level().level, 0);
                let kept = curve(STOCK_MATERIAL, false);
                let stale = Saved {
                    to: C,
                    ..kept.clone()
                };
                with_world(|w| {
                    w.dims[0] = Default::default();
                    w.dims[0].track_curves.add(kept.clone());
                    w.dims[0].track_curves.add(stale);
                });
                Trains.world_save_start(&mut s.level());
                let data = Compound::from([
                    (
                        "Connections".into(),
                        saved::curves_to_nbt(std::slice::from_ref(&kept)),
                    ),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                s.entity_data.insert(A, data.clone());
                for railway_first in [true, false] {
                    with_world(|w| {
                        w.railway = Default::default();
                        w.dims[0].track_curves = Default::default();
                    });
                    railway_data::forget();
                    crate::glue::entity_data::clear();
                    if railway_first {
                        Trains.world_save_start(&mut s.level());
                    }
                    let level = s.level().level;
                    note_loaded(level, A, create_engine::Block::Track, data.clone());
                    crate::glue::load_entities(&mut s.level());
                    if !railway_first {
                        Trains.world_save_start(&mut s.level());
                    }
                    with_world(|w| {
                        let c = &w.dims[0].track_curves;
                        assert_eq!(c.drawn_from(A), vec![kept.clone()], "{railway_first}");
                        assert!(!c.connected(C, A), "{railway_first}");
                    });
                }
            },
        );
    }

    /// #1316: a curve goes with its far end while the track that draws it is in a chunk that isn't
    /// loaded: that chunk is loaded for it, and its data doesn't bring the curve back to a track
    /// that stands at the far end by then. One laid again meanwhile stays.
    #[test]
    fn a_curve_taken_up_from_its_far_end_is_gone_from_the_track_that_draws_it() {
        use crate::glue::entity_data::{note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [8, 64, 0];
        const B: [i32; 3] = [16, 64, 8];
        material_world(
            "glue::trains::track_materials::tests::a_curve_taken_up_from_its_far_end_is_gone_from_the_track_that_draws_it",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                s.place(A, &stock("xo", true));
                s.place(B, &stock("zo", true));
                s.set_entity_kind(A, id);
                let laid = curve(STOCK_MATERIAL, false).read_at(A);
                assert_eq!(laid.to, B);
                let data = Compound::from([
                    (
                        "Connections".into(),
                        saved::curves_to_nbt(std::slice::from_ref(&laid)),
                    ),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                s.entity_data.insert(A, data.clone());
                let level = s.level().level;
                for again in [false, true] {
                    with_world(|w| w.dims[0] = Default::default());
                    crate::glue::forget_columns();
                    s.dropped.clear();
                    s.unloaded.insert([0, 0]);
                    with_world(|w| {
                        let c = &mut w.dims[0].track_curves;
                        c.add(laid.clone());
                        c.remove_at(B);
                        if again {
                            c.add(laid.clone());
                        }
                    });
                    // What the chunk brings once it is loaded.
                    note_loaded(level, A, create_engine::Block::Track, data.clone());
                    tracks::drop_curves(&mut s.level());
                    assert_eq!(s.unloaded.is_empty(), !again, "again: {again}");
                    let dropped = s.dropped.len() as u32;
                    assert_eq!(dropped, (laid.curve().segments as u32).div_ceil(2));
                    crate::glue::load_entities(&mut s.level());
                    let connected = with_world(|w| w.dims[0].track_curves.connected(A, B));
                    assert_eq!(connected, Some(again), "again: {again}");
                    persist::mark_unsaved(0, [0, 0]);
                    persist::publish(&mut s.level());
                    let track = create_engine::Block::Track;
                    let tag = read_keys(level, A, track, &["Connections"], 1 << 20);
                    let kept = tag
                        .map_or_else(Vec::new, |t| saved::curves_of(t.get(&"Connections".into())));
                    assert_eq!(kept.len(), usize::from(again), "again: {again}");
                }
            },
        );
    }

    /// #1305: a track whose block entity the game has not told of yet saves the curves it has
    /// now, not those it loaded: one taken off since doesn't come back with the next load.
    #[test]
    fn a_track_not_told_of_yet_saves_the_curves_it_has_now() {
        use crate::glue::entity_data::{note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        const C: [i32; 3] = [8, 64, -8];
        material_world(
            "glue::trains::track_materials::tests::a_track_not_told_of_yet_saves_the_curves_it_has_now",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                s.place(A, &stock("xo", true));
                s.place(B, &stock("zo", true));
                s.place(C, &stock("zo", true));
                with_world(|w| w.dims[0] = Default::default());
                s.set_entity_kind(A, id);
                let first = curve(STOCK_MATERIAL, false);
                let second = Saved {
                    to: C,
                    ..first.clone()
                };
                let data = Compound::from([
                    ("Connections".into(), saved::curves_to_nbt(&[first, second])),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                s.entity_data.insert(A, data.clone());
                let level = s.level().level;
                note_loaded(level, A, create_engine::Block::Track, data);
                crate::glue::load_entities(&mut s.level());
                let mut saved_curves = || {
                    persist::mark_unsaved(0, [0, 0]);
                    persist::publish(&mut s.level());
                    let track = create_engine::Block::Track;
                    let tag = read_keys(level, A, track, &["Connections"], 1 << 20).unwrap();
                    let curves = saved::curves_of(tag.get(&"Connections".into()));
                    let mut ends: Vec<_> = curves.iter().map(|c| c.to).collect();
                    ends.sort_unstable();
                    ends
                };
                assert_eq!(saved_curves(), [C, B]);
                with_world(|w| w.dims[0].track_curves.remove_curve(A, C));
                assert_eq!(saved_curves(), [B]);
            },
        );
    }

    /// #1305: as a column comes in, a curve goes without drops when an end has no track holding
    /// curves: its drawing track lost its block entity, or its far end is gone. A track's data
    /// that lists a curve to a loaded place without track doesn't bring it back.
    #[test]
    fn a_curve_without_tracks_holding_it_goes_as_its_column_loads() {
        use super::super::railway::Trains;
        use crate::glue::entity_data::note_loaded;
        use crate::glue::subsystem::Subsystem as _;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        const D: [i32; 3] = [0, 64, 4];
        const E: [i32; 3] = [8, 64, 12];
        material_world(
            "glue::trains::track_materials::tests::a_curve_without_tracks_holding_it_goes_as_its_column_loads",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                s.place(A, &stock("xo", false));
                s.place(B, &stock("zo", true));
                s.place(D, &stock("xo", true));
                s.place(E, &stock("zo", true));
                crate::glue::world::note_level(s.level().level, 0);
                let stale = curve(STOCK_MATERIAL, false);
                let kept = stale.clone().read_at(D);
                with_world(|w| {
                    w.dims[0] = Default::default();
                    w.dims[0].track_curves.restore(stale.clone());
                    w.dims[0].track_curves.restore(kept.clone());
                });
                crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                with_world(|w| {
                    let c = &w.dims[0].track_curves;
                    assert!(!c.connected(A, B) && !c.connected(B, A));
                    assert_eq!(c.drawn_from(D), vec![kept.clone()]);
                    assert!(c.dropped.is_empty());
                });
                // The far end gone while this track's column was away.
                s.place(A, &stock("xo", true));
                s.place(B, AIR);
                s.set_entity_kind(A, id);
                let data = Compound::from([
                    (
                        "Connections".into(),
                        saved::curves_to_nbt(std::slice::from_ref(&stale)),
                    ),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                s.entity_data.insert(A, data.clone());
                note_loaded(s.level().level, A, create_engine::Block::Track, data);
                crate::glue::load_entities(&mut s.level());
                with_world(|w| assert!(w.dims[0].track_curves.drawn_from(A).is_empty()));
                // The column came in before the railway's saved curves did.
                s.place(B, &stock("zo", true));
                with_world(|w| w.dims[0].track_curves.add(stale.clone()));
                super::super::railway_data::forget();
                Trains.world_save_start(&mut s.level());
                with_world(|w| w.dims[0].track_curves = Default::default());
                s.place(A, &stock("xo", false));
                s.place(B, AIR);
                crate::glue::entity_data::clear();
                super::super::railway_data::forget();
                Trains.world_save_start(&mut s.level());
                with_world(|w| assert!(!w.dims[0].track_curves.connected(A, B)));
            },
        );
    }

    /// #1305: a curve read from a save is kept by both its ends or by neither, whichever of the
    /// track's data, its far end and the railway's copy comes in first; one dropped at a load is
    /// written out of the track's data, and that data read again changes nothing.
    #[test]
    fn a_curve_s_ends_keep_it_whichever_comes_in_first() {
        use crate::glue::entity_data::{note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const FAR: [i32; 3] = [24, 64, 8];
        const FAR_COLUMN: [i32; 2] = [1, 0];
        material_world(
            "glue::trains::track_materials::tests::a_curve_s_ends_keep_it_whichever_comes_in_first",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                crate::glue::world::note_level(level, 0);
                let track = create_engine::Block::Track;
                let laid = Saved {
                    to: FAR,
                    ..curve(STOCK_MATERIAL, false)
                };
                let listing = |curves: &[Saved]| {
                    Compound::from([
                        ("Connections".into(), saved::curves_to_nbt(curves)),
                        ("create:fields".into(), Tag::Byte(1)),
                    ])
                };
                let saved_ends = || {
                    let tag = read_keys(level, A, track, &["Connections"], 1 << 20).unwrap();
                    let curves = saved::curves_of(tag.get(&"Connections".into()));
                    curves.iter().map(|c| c.to).collect::<Vec<_>>()
                };
                let fresh = |s: &mut TestServer| {
                    with_world(|w| {
                        w.railway = Default::default();
                        w.dims[0] = Default::default();
                    });
                    super::super::railway_data::forget();
                    crate::glue::entity_data::clear();
                    crate::glue::forget_columns();
                    persist::clear();
                    s.unloaded.clear();
                };
                let ends = [
                    ("nothing", Some(AIR.to_owned()), false),
                    ("a plain track across it", Some(stock("xo", false)), false),
                    ("a plain track along it", Some(stock("zo", false)), true),
                    ("a track holding curves", Some(stock("zo", true)), true),
                    (
                        "an inactive material's plain track",
                        Some(state_name(MISSING_TRACK, "zo", false)),
                        true,
                    ),
                    ("an unloaded place", None, true),
                ];
                for (end, state, kept) in ends {
                    // The railway's copy, then the far end, then the track; the track, then the far
                    // end; the far end, then the track, the railway without it.
                    for order in ["railway first", "track first", "far end first"] {
                        let when = format!("{end}, {order}");
                        fresh(s);
                        s.place(A, &stock("xo", true));
                        s.set_entity_kind(A, id);
                        s.place(FAR, &state.clone().unwrap_or_else(|| stock("zo", true)));
                        if state.is_none() {
                            s.unloaded.insert(FAR_COLUMN);
                        }
                        let far_comes_in = |s: &mut TestServer| {
                            if state.is_some() {
                                crate::glue::ensure_column_in(&mut s.level(), FAR_COLUMN);
                            }
                        };
                        s.entity_data
                            .insert(A, listing(std::slice::from_ref(&laid)));
                        if order == "railway first" {
                            with_world(|w| w.dims[0].track_curves.restore(laid.clone()));
                        }
                        if order != "track first" {
                            far_comes_in(s);
                        }
                        note_loaded(level, A, track, listing(std::slice::from_ref(&laid)));
                        crate::glue::load_entities(&mut s.level());
                        if order == "track first" {
                            far_comes_in(s);
                        }
                        let have = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                        assert_eq!(have, Some(kept), "{when}");
                        persist::publish(&mut s.level());
                        let want = if kept { vec![FAR] } else { Vec::new() };
                        assert_eq!(saved_ends(), want, "{when}: saved");
                        if kept {
                            continue;
                        }
                        // The data as written, read again: nothing to write.
                        let data = read_keys(level, A, track, &["Connections"], 1 << 20).unwrap();
                        fresh(s);
                        note_loaded(level, A, track, data);
                        crate::glue::load_entities(&mut s.level());
                        far_comes_in(s);
                        let marks = with_world(|w| w.take_unsaved(0)).unwrap();
                        assert!(marks.is_empty(), "{when}: read again marks {marks:?}");
                    }
                }
            },
        );
    }

    /// #1305: a track placed with data (a print, a structure template) takes a curve to a
    /// plain track along the curve's end axis and makes it hold the curve (`setPlacedBy` →
    /// `validateConnections`), so the same data read again as its column loads keeps it.
    #[test]
    fn a_placed_track_makes_a_plain_far_end_along_its_axis_hold_the_curve() {
        use crate::glue::entity_data::{merged, note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const FAR: [i32; 3] = [24, 64, 8];
        const FAR_COLUMN: [i32; 2] = [1, 0];
        material_world(
            "glue::trains::track_materials::tests::a_placed_track_makes_a_plain_far_end_along_its_axis_hold_the_curve",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                let track = create_engine::Block::Track;
                let laid = Saved {
                    to: FAR,
                    ..curve(STOCK_MATERIAL, false)
                };
                let listing = |laid: &Saved| {
                    Compound::from([
                        (
                            "Connections".into(),
                            saved::curves_to_nbt(std::slice::from_ref(laid)),
                        ),
                        ("create:fields".into(), Tag::Byte(1)),
                    ])
                };
                let mut slanted = laid.clone();
                slanted.axes[1] = [0.5_f64.sqrt(), 0.0, 0.5_f64.sqrt()];
                let (laid, slanted) = (listing(&laid), listing(&slanted));
                let fresh = || {
                    with_world(|w| {
                        w.railway = Default::default();
                        w.dims[0] = Default::default();
                    });
                    super::super::railway_data::forget();
                    crate::glue::entity_data::clear();
                    crate::glue::forget_columns();
                    persist::clear();
                };
                let turned = |s: &mut TestServer| {
                    let lv = s.level();
                    let state = lv.block_state(FAR).unwrap();
                    super::super::property(&*lv.host, state, "turn").as_deref() == Some("true")
                };
                // The curve's far end axis is north-south, or for the diagonal along it with length
                // 1, where the track's is longer: Create compares them as they are.
                let ends = [
                    ("a plain track along it", stock("zo", false), true),
                    ("a plain track across it", stock("xo", false), false),
                    ("a track holding curves across it", stock("xo", true), true),
                    ("a plain diagonal along it", stock("pd", false), false),
                    ("nothing", AIR.to_owned(), false),
                ];
                for (end, state, kept) in ends {
                    let listing = if end.contains("diagonal") {
                        &slanted
                    } else {
                        &laid
                    };
                    fresh();
                    s.place(A, &stock("xo", true));
                    s.set_entity_kind(A, id);
                    s.place(FAR, &state);
                    crate::glue::ensure_column_in(&mut s.level(), FAR_COLUMN);
                    merged(&s.level(), A, track, listing);
                    crate::glue::load_entities(&mut s.level());
                    let have = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                    assert_eq!(have, Some(kept), "{end}");
                    if !kept {
                        continue;
                    }
                    assert!(turned(s), "{end}: the far end holds it");
                    // The world reopened: the same data read as its column loads keeps it.
                    fresh();
                    crate::glue::ensure_column_in(&mut s.level(), FAR_COLUMN);
                    note_loaded(level, A, track, listing.clone());
                    crate::glue::load_entities(&mut s.level());
                    let have = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                    assert_eq!(have, Some(true), "{end}: reopened");
                    let marks = with_world(|w| w.take_unsaved(0)).unwrap();
                    assert!(marks.is_empty(), "{end}: reopened marks {marks:?}");
                    persist::publish(&mut s.level());
                    let tag = read_keys(level, A, track, &["Connections"], 1 << 20).unwrap();
                    let ends: Vec<_> = saved::curves_of(tag.get(&"Connections".into()))
                        .iter()
                        .map(|c| c.to)
                        .collect();
                    assert_eq!(ends, vec![FAR], "{end}: saved");
                }
            },
        );
    }

    /// #1323: a curve the track that draws it lists is kept between a track holding curves and a
    /// plain one along it, which is made to hold it, in whatever order the two columns and the
    /// railway's file come in. One only the file has goes (#1305).
    #[test]
    fn a_listed_curve_to_a_plain_track_is_kept_and_one_only_the_railway_has_is_not() {
        use super::super::tracks::validate_loaded;
        use crate::glue::entity_data::{known, note_loaded};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const FAR: [i32; 3] = [24, 64, 8];
        const TRACK: create_engine::Block = create_engine::Block::Track;
        material_world(
            "glue::trains::track_materials::tests::a_listed_curve_to_a_plain_track_is_kept_and_one_only_the_railway_has_is_not",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                crate::glue::world::note_level(level, 0);
                let laid = Saved {
                    to: FAR,
                    ..curve(STOCK_MATERIAL, false)
                };
                let listing = |curves: &[Saved]| {
                    Compound::from([
                        ("Connections".into(), saved::curves_to_nbt(curves)),
                        ("create:fields".into(), Tag::Byte(1)),
                    ])
                };
                let lists = Some(listing(std::slice::from_ref(&laid)));
                let lists_none = Some(listing(&[]));
                let (on, off) = (stock("xo", true), stock("xo", false));
                let (far_on, far_off) = (stock("zo", true), stock("zo", false));
                let (slanted, across) = (stock("pd", false), stock("nd", false));
                let cases = [
                    ("listed, far end plain", &on, &far_off, &lists, true),
                    ("listed by the plain end", &off, &far_on, &lists, true),
                    ("listed, both plain", &off, &far_off, &lists, true),
                    ("not listed, both plain", &off, &far_off, &lists_none, false),
                    ("listed, far end a diagonal", &on, &slanted, &lists, true),
                    ("listed, a diagonal across", &on, &across, &lists, false),
                    ("listed, far end across", &on, &off, &lists, false),
                    ("not listed", &on, &far_off, &lists_none, false),
                    ("no data read", &on, &far_off, &None, false),
                    ("no data read, near plain", &off, &far_on, &None, false),
                ];
                let orders = ["raf", "rfa", "arf", "afr", "fra", "far"];
                for (case, near, far, data, kept) in cases {
                    let mut laid = laid.clone();
                    if case.contains("diagonal") {
                        laid.axes[1] = [0.5_f64.sqrt(), 0.0, 0.5_f64.sqrt()];
                    }
                    let data = if data == &lists {
                        &Some(listing(std::slice::from_ref(&laid)))
                    } else {
                        data
                    };
                    for order in orders {
                        let when = format!("{case}, {order}");
                        with_world(|w| {
                            w.railway = Default::default();
                            w.dims[0] = Default::default();
                        });
                        crate::glue::entity_data::clear();
                        crate::glue::forget_columns();
                        persist::clear();
                        s.place(A, near);
                        s.place(FAR, far);
                        s.set_entity_kind(A, id);
                        for comes in order.chars() {
                            match comes {
                                'r' => {
                                    if !known(0, A, TRACK) {
                                        with_world(|w| {
                                            w.dims[0].track_curves.restore(laid.clone());
                                        });
                                    }
                                    validate_loaded(&mut s.level());
                                }
                                'a' => match data {
                                    Some(data) => {
                                        note_loaded(level, A, TRACK, data.clone());
                                        crate::glue::load_entities(&mut s.level());
                                    }
                                    None => {
                                        crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                                    }
                                },
                                _ => crate::glue::ensure_column_in(&mut s.level(), [1, 0]),
                            }
                            if case == "listed, far end plain" && order.starts_with('r') {
                                let c = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                                assert_eq!(c, Some(true), "{when}: there all along");
                            }
                        }
                        let have = with_world(|w| {
                            let c = &w.dims[0].track_curves;
                            assert!(c.dropped.is_empty(), "{when}");
                            c.connected(A, FAR)
                        });
                        assert_eq!(have, Some(kept), "{when}");
                        let lv = s.level();
                        let turned = |p, was: &str| {
                            let state = lv.block_state(p).unwrap();
                            let turn = super::super::property(&*lv.host, state, "turn");
                            let turn = turn.as_deref() == Some("true");
                            assert_eq!(turn, kept || was.contains("turn=true"), "{when}: {p:?}");
                        };
                        turned(A, near);
                        turned(FAR, far);
                    }
                }
            },
        );
    }

    /// #1315: `/data` gives a track that stands there the curves it names and no others, a plain
    /// far end along one made to hold it.
    #[test]
    fn data_merged_into_a_track_is_kept_as_for_a_placed_one() {
        use crate::glue::entity_data::note_loaded;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        const C: [i32; 3] = [8, 64, -8];
        const ACROSS: [i32; 3] = [8, 64, 12];
        material_world(
            "glue::trains::track_materials::tests::data_merged_into_a_track_is_kept_as_for_a_placed_one",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                s.place(A, &stock("xo", true));
                s.place(B, &stock("zo", true));
                s.place(C, &stock("zo", false));
                s.place(ACROSS, &stock("xo", false));
                s.set_entity_kind(A, id);
                let to = |to| Saved {
                    to,
                    ..curve(STOCK_MATERIAL, false)
                };
                with_world(|w| w.dims[0] = Default::default());
                crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                crate::glue::ensure_column_in(&mut s.level(), [0, -1]);
                with_world(|w| w.dims[0].track_curves.add(to(B)));
                let data = Compound::from([
                    (
                        "Connections".into(),
                        saved::curves_to_nbt(&[to(C), to(ACROSS)]),
                    ),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                let level = s.level().level;
                note_loaded(level, A, create_engine::Block::Track, data);
                crate::glue::load_entities(&mut s.level());
                with_world(|w| {
                    let c = &w.dims[0].track_curves;
                    assert_eq!(c.drawn_from(A), vec![to(C)]);
                    assert!(c.dropped.is_empty());
                });
                let lv = s.level();
                let state = lv.block_state(C).unwrap();
                let turn = super::super::property(&*lv.host, state, "turn");
                assert_eq!(turn.as_deref(), Some("true"));
            },
        );
    }

    /// #1323: a curve whose other end is printed later, in another column, is written into the data
    /// of the track that draws it. Saved without that by an older version, it is still among those
    /// the track drew: kept where both its ends hold curves, and not where one is plain.
    #[test]
    fn a_curve_joined_by_a_later_print_is_in_its_track_s_data() {
        use crate::glue::entity_data::{merged, note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        const FAR: [i32; 3] = [24, 64, 8];
        const TRACK: create_engine::Block = create_engine::Block::Track;
        material_world(
            "glue::trains::track_materials::tests::a_curve_joined_by_a_later_print_is_in_its_track_s_data",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                crate::glue::world::note_level(level, 0);
                let near = curve(STOCK_MATERIAL, false);
                let late = Saved {
                    to: FAR,
                    ..near.clone()
                };
                let both = [near.clone(), late.clone()];
                let list = |list: Tag| {
                    Compound::from([
                        ("Connections".into(), list),
                        ("create:fields".into(), Tag::Byte(1)),
                    ])
                };
                let ends = |data: &Compound| {
                    let curves = saved::curves_of(data.get(&"Connections".into()));
                    curves.iter().map(|c| c.to).collect::<Vec<_>>()
                };
                let fresh = || {
                    with_world(|w| w.dims[0] = Default::default());
                    crate::glue::entity_data::clear();
                    crate::glue::forget_columns();
                    persist::clear();
                };
                fresh();
                s.place(A, &stock("xo", true));
                s.place(B, &stock("zo", true));
                s.set_entity_kind(A, id);
                for column in [[0, 0], [1, 0]] {
                    crate::glue::ensure_column_in(&mut s.level(), column);
                }
                merged(&s.level(), A, TRACK, &list(saved::curves_to_nbt(&both)));
                crate::glue::load_entities(&mut s.level());
                persist::publish(&mut s.level());
                let saved = |s: &mut TestServer| {
                    persist::publish(&mut s.level());
                    read_keys(level, A, TRACK, &["Connections"], 1 << 20).unwrap()
                };
                assert_eq!(ends(&saved(s)), [B]);
                s.place(FAR, &stock("zo", true));
                s.set_entity_kind(FAR, id);
                let copy = list(Tag::List(vec![saved::secondary_to_nbt(&late)]));
                merged(&s.level(), FAR, TRACK, &copy);
                crate::glue::load_entities(&mut s.level());
                assert_eq!(ends(&saved(s)), [B, FAR]);

                let cases = [
                    ("true", true),
                    ("true", false),
                    ("false", true),
                    ("false", false),
                ];
                for (far, far_first) in cases {
                    let kept = if far == "true" { vec![B, FAR] } else { vec![B] };
                    fresh();
                    s.place(FAR, &stock("zo", far == "true"));
                    if far_first {
                        crate::glue::ensure_column_in(&mut s.level(), [1, 0]);
                    }
                    let data = list(saved::curves_to_nbt(std::slice::from_ref(&near)));
                    let mut old = data.clone();
                    old.insert(
                        super::super::tracks::CURVES.into(),
                        saved::curves_to_nbt(&both),
                    );
                    s.entity_data.insert(A, old);
                    note_loaded(level, A, TRACK, data.clone());
                    crate::glue::load_entities(&mut s.level());
                    if !far_first {
                        with_world(|w| w.mark_unsaved(0, A));
                        let there = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                        assert_eq!((there, ends(&saved(s))), (Some(true), vec![B]));
                        crate::glue::ensure_column_in(&mut s.level(), [1, 0]);
                    }
                    let have = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                    assert_eq!(have, Some(far == "true"), "far end {far}");
                    assert_eq!(ends(&saved(s)), kept, "far end {far}");
                    // `/data` then takes it off.
                    note_loaded(level, A, TRACK, data);
                    crate::glue::load_entities(&mut s.level());
                    let have = with_world(|w| w.dims[0].track_curves.connected(A, FAR));
                    assert_eq!(have, Some(false), "far end {far}, changed since");
                }
            },
        );
    }

    /// The engine is told of the block at `pos`, as its chunk brings it.
    fn see(s: &mut TestServer, pos: [i32; 3]) {
        let state = s.level().block(pos);
        with_world(|w| w.block_loaded(0, pos, state));
    }

    /// #1330: a plain track put over a curve's end, whose data was read or not, ends the curve
    /// without drops; the track that draws it is loaded for that, and its data lists it no more.
    #[test]
    fn a_plain_track_over_an_end_ends_the_curve_in_both_tracks_data() {
        use crate::glue::entity_data::{known, note_loaded, read_keys};
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [8, 64, 0];
        const B: [i32; 3] = [16, 64, 8];
        const TRACK: create_engine::Block = create_engine::Block::Track;
        material_world(
            "glue::trains::track_materials::tests::a_plain_track_over_an_end_ends_the_curve_in_both_tracks_data",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                crate::glue::world::note_level(level, 0);
                let laid = curve(STOCK_MATERIAL, false).read_at(A);
                let data = Compound::from([
                    (
                        "Connections".into(),
                        saved::curves_to_nbt(std::slice::from_ref(&laid)),
                    ),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                let shapes = [(A, "xo"), (B, "zo")];
                for (end, away, unread) in [
                    (A, false, false),
                    (A, false, true),
                    (B, false, false),
                    (B, true, false),
                ] {
                    let case = format!("over {end:?}, away: {away}, unread: {unread}");
                    with_world(|w| w.dims[0] = Default::default());
                    crate::glue::entity_data::clear();
                    crate::glue::forget_columns();
                    persist::clear();
                    s.dropped.clear();
                    for (pos, shape) in shapes {
                        s.place(pos, &stock(shape, true));
                        s.set_entity_kind(pos, id);
                    }
                    s.entity_data.insert(A, data.clone());
                    if away {
                        s.unloaded.insert([0, 0]);
                        with_world(|w| w.dims[0].track_curves.restore(laid.clone()));
                    }
                    let columns = if away {
                        vec![[1, 0]]
                    } else {
                        vec![[0, 0], [1, 0]]
                    };
                    for column in columns {
                        crate::glue::ensure_column_in(&mut s.level(), column);
                    }
                    for (pos, _) in shapes {
                        if !(away && pos == A) {
                            see(s, pos);
                        }
                    }
                    note_loaded(level, A, TRACK, data.clone());
                    if !unread && !away {
                        crate::glue::load_entities(&mut s.level());
                    }
                    let shape = shapes.iter().find(|(p, _)| *p == end).unwrap().1;
                    let old = s.level().block(end);
                    s.place(end, &stock(shape, false));
                    let new = s.level().block(end);
                    let flags = crate::glue::server::update_all();
                    crate::glue::block_changed(0, end, old, new, flags);
                    let last = |s: &mut TestServer| {
                        tracks::drop_curves(&mut s.level());
                        crate::glue::load_entities(&mut s.level());
                        tracks::sync(&mut s.level());
                    };
                    last(s);
                    assert!(s.dropped.is_empty(), "{case}");
                    assert!(s.unloaded.is_empty(), "{case}");
                    let held = |a, b| with_world(|w| w.dims[0].track_curves.connected(a, b));
                    assert_eq!(
                        (held(A, B), held(B, A)),
                        (Some(false), Some(false)),
                        "{case}"
                    );
                    persist::mark_unsaved(0, [0, 0]);
                    persist::publish(&mut s.level());
                    let tag = read_keys(level, A, TRACK, &["Connections"], 1 << 20).unwrap();
                    let left = saved::curves_of(tag.get(&"Connections".into()));
                    assert!(left.is_empty(), "{case}");
                    for (pos, _) in shapes {
                        let lv = s.level();
                        let state = lv.block_state(pos).unwrap();
                        let turn = super::super::property(&*lv.host, state, "turn");
                        assert_eq!(turn.as_deref(), Some("false"), "{case}: {pos:?}");
                    }
                }
                assert!(!known(0, B, TRACK));
                // Both ends lost their last curve and are given one again before the next tick.
                s.place(A, &stock("xo", true));
                s.set_entity_kind(A, id);
                see(s, A);
                note_loaded(level, A, TRACK, data);
                with_world(|w| w.dims[0].track_curves.changed.push(A));
                tracks::sync(&mut s.level());
                let turned = stock("xo", true);
                let lv = s.level();
                let now = lv.block_state(A).unwrap();
                assert_eq!(lv.host.block_state_string(now), Some(turned), "unread");
                crate::glue::load_entities(&mut s.level());
                tracks::sync(&mut s.level());
                let held = with_world(|w| w.dims[0].track_curves.connected(A, B));
                assert_eq!(held, Some(true));
                for (pos, _) in shapes {
                    let lv = s.level();
                    let state = lv.block_state(pos).unwrap();
                    let turn = super::super::property(&*lv.host, state, "turn");
                    assert_eq!(turn.as_deref(), Some("true"), "{pos:?}");
                }
            },
        );
    }

    /// #1354: a track that goes before its data is read drops the curves it lists that would have
    /// stayed, and none to a track across the curve.
    #[test]
    fn an_unread_track_drops_no_curve_to_a_track_across_it() {
        use crate::glue::entity_data::note_loaded;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const FAR: [i32; 3] = [24, 64, 8];
        material_world(
            "glue::trains::track_materials::tests::an_unread_track_drops_no_curve_to_a_track_across_it",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                crate::glue::world::note_level(level, 0);
                let laid = Saved {
                    to: FAR,
                    ..curve(STOCK_MATERIAL, false)
                };
                let data = Compound::from([
                    ("Connections".into(), saved::curves_to_nbt(&[laid])),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                for (far, told, drops) in [
                    (stock("zo", true), true, 1),
                    (stock("zo", false), true, 1),
                    (stock("xo", true), true, 1),
                    (stock("xo", false), true, 0),
                    (AIR.to_owned(), true, 0),
                    (stock("xo", false), false, 1),
                ] {
                    with_world(|w| w.dims[0] = Default::default());
                    crate::glue::entity_data::clear();
                    crate::glue::forget_columns();
                    s.place(A, &stock("xo", true));
                    s.set_entity_kind(A, id);
                    s.place(FAR, &far);
                    crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                    if told {
                        crate::glue::ensure_column_in(&mut s.level(), [1, 0]);
                        see(s, FAR);
                    }
                    see(s, A);
                    note_loaded(level, A, create_engine::Block::Track, data.clone());
                    let old = s.level().block(A);
                    s.place(A, AIR);
                    let flags = crate::glue::server::update_all();
                    crate::glue::block_changed(0, A, old, 0, flags);
                    let dropped = with_world(|w| w.dims[0].track_curves.dropped.len());
                    assert_eq!(dropped, Some(drops), "{far}, told: {told}");
                }
            },
        );
    }

    /// #1354: a curve printed in two halves by an older version, the only one of the track that
    /// draws it and lists none, is taken from what the track drew.
    #[test]
    fn a_track_s_only_curve_that_an_old_version_never_listed_is_kept() {
        use crate::glue::entity_data::read_keys;
        use crate::glue::persist;
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        use crate::platform::Compound;
        const A: [i32; 3] = [0, 64, 0];
        const FAR: [i32; 3] = [24, 64, 8];
        const TRACK: create_engine::Block = create_engine::Block::Track;
        material_world(
            "glue::trains::track_materials::tests::a_track_s_only_curve_that_an_old_version_never_listed_is_kept",
            |s| {
                resolve_block_entity_types(["create:kinetic"], |_| Some(())).unwrap();
                let id = block_entity_type_key("create:kinetic").unwrap();
                let level = s.level().level;
                crate::glue::world::note_level(level, 0);
                let laid = Saved {
                    to: FAR,
                    ..curve(STOCK_MATERIAL, false)
                };
                let drew = Compound::from([
                    (
                        super::super::tracks::CURVES.into(),
                        saved::curves_to_nbt(std::slice::from_ref(&laid)),
                    ),
                    ("create:fields".into(), Tag::Byte(1)),
                ]);
                for (far, far_first, kept) in [
                    (stock("zo", true), true, true),
                    (stock("zo", true), false, true),
                    (stock("zo", false), true, false),
                    (stock("zo", false), false, false),
                    (AIR.to_owned(), true, false),
                ] {
                    let case = format!("{far}, far end first: {far_first}");
                    with_world(|w| w.dims[0] = Default::default());
                    crate::glue::entity_data::clear();
                    crate::glue::forget_columns();
                    persist::clear();
                    s.place(A, &stock("xo", true));
                    s.set_entity_kind(A, id);
                    s.place(FAR, &far);
                    s.entity_data.insert(A, drew.clone());
                    let [first, then] = if far_first {
                        [[1, 0], [0, 0]]
                    } else {
                        [[0, 0], [1, 0]]
                    };
                    for column in [first, then] {
                        crate::glue::ensure_column_in(&mut s.level(), column);
                        if column == [0, 0] {
                            super::super::tracks::note_loaded(0, A);
                        }
                        crate::glue::load_entities(&mut s.level());
                        tracks::sync(&mut s.level());
                    }
                    let have = with_world(|w| {
                        let c = &w.dims[0].track_curves;
                        assert!(c.dropped.is_empty() && c.taken.is_empty(), "{case}");
                        c.connected(A, FAR) && c.connected(FAR, A)
                    });
                    assert_eq!(have, Some(kept), "{case}");
                    persist::publish(&mut s.level());
                    let tag = read_keys(level, A, TRACK, &["Connections"], 1 << 20).unwrap();
                    let list = saved::curves_of(tag.get(&"Connections".into()));
                    assert_eq!(list.len(), usize::from(kept), "{case}");
                }
            },
        );
    }

    /// #1330, for tracks of a material: a plain one of the same block takes the curve without
    /// drops, one of another block breaks it.
    #[test]
    fn a_plain_track_of_a_material_ends_the_curve_of_the_one_it_replaces() {
        const A: [i32; 3] = [0, 64, 0];
        const B: [i32; 3] = [8, 64, 8];
        material_world(
            "glue::trains::track_materials::tests::a_plain_track_of_a_material_ends_the_curve_of_the_one_it_replaces",
            |s| {
                let of = |state: String| state.replace("create:track", COPPER_BLOCK);
                for (was, now, taken) in [
                    (of(stock("zo", true)), of(stock("zo", false)), true),
                    (stock("zo", true), of(stock("zo", false)), false),
                ] {
                    with_world(|w| w.dims[0] = Default::default());
                    s.place(A, &of(stock("xo", true)));
                    s.place(B, &was);
                    see(s, A);
                    see(s, B);
                    with_world(|w| w.dims[0].track_curves.add(curve(COPPER, false)));
                    let old = s.level().block(B);
                    s.place(B, &now);
                    let new = s.level().block(B);
                    let flags = crate::glue::server::update_all();
                    crate::glue::block_changed(0, B, old, new, flags);
                    with_world(|w| {
                        let c = &w.dims[0].track_curves;
                        assert!(!c.connected(A, B));
                        let went = [c.taken.len(), c.dropped.len()];
                        assert_eq!(
                            went,
                            [usize::from(taken), usize::from(!taken)],
                            "{was} {now}"
                        );
                    });
                }
            },
        );
    }

    /// #1275: a track, of Create's or a material's, is drawn as far as Create draws it.
    #[test]
    fn tracks_are_drawn_192_blocks_away() {
        material_world(
            "glue::trains::track_materials::tests::tracks_are_drawn_192_blocks_away",
            |_| {
                for (block, given, drawn) in [
                    ("create:track", 64.0, 192.0),
                    (COPPER_BLOCK, 64.0, 192.0),
                    ("create:track", 256.0, 256.0),
                    ("create:track_signal", 64.0, 64.0),
                ] {
                    assert_eq!(tracks::view_distance(block, given), drawn, "{block}");
                }
            },
        );
    }

    /// A track block of another material parts the graph and gives it its type, in a railway read
    /// back from its save too, before any of its blocks loads.
    #[test]
    fn a_material_s_track_type_is_the_graph_s_and_is_saved_with_it() {
        material_world(
            "glue::trains::track_materials::tests::a_material_s_track_type_is_the_graph_s_and_is_saved_with_it",
            |s| {
                for x in 1..=9 {
                    let of = match x {
                        4..=6 => COPPER_BLOCK,
                        7 => OAK_BLOCK,
                        8 => MISSING_TRACK,
                        _ => "create:track",
                    };
                    let state = s.state(&state_name(of, "xo", false));
                    let id = crate::glue::states::id(state).expect("a track of Create's");
                    with_world(|w| w.block_loaded(0, [x, 64, 0], id));
                }
                let types = || {
                    with_world(|w| {
                        w.ensure_railway();
                        let net = &w.railway.net;
                        let on = |x: i32| {
                            let pos = [x, 64, 0];
                            net.blocks[&create_engine::network::Place { dim: 0, pos }].edge
                        };
                        let kinds = (1..=9).map(|x| net.graph.edges[on(x)].track.clone());
                        (kinds.collect::<Vec<_>>(), net.keys.len())
                    })
                    .unwrap()
                };
                let narrow = create_engine::track::track_type("mymod:narrow");
                let mut wanted = vec![None; 9];
                wanted[3..6].fill(narrow);
                // Nodes at both ends and where stock, copper, oak and stock meet: a material that
                // isn't in this game is Create's own.
                assert_eq!(types(), (wanted.clone(), 5));

                let data = with_world(|w| saved::structure_to_nbt(w)).unwrap();
                let levels = saved::structure_levels(&data);
                with_world(|w| {
                    w.railway = Default::default();
                    saved::structure_from_nbt(w, &levels, &data);
                });
                tell_railway();
                assert_eq!(types(), (wanted, 5));
                let again = with_world(|w| saved::structure_to_nbt(w)).unwrap();
                for key in ["TrackMaterials", "TracksLaid"] {
                    assert!(data.get(&key.into()).is_some(), "{key}");
                    assert_eq!(again.get(&key.into()), data.get(&key.into()), "{key}");
                }
                // The missing material's id is kept in the save.
                let names = [COPPER, OAK, "mymod:missing_item"].map(|m| Tag::String(m.into()));
                assert_eq!(
                    again.get(&"TrackMaterials".into()),
                    Some(&Tag::List(names.to_vec()))
                );
            },
        );
    }

    /// So are those whose columns were in before the railway could be read.
    #[test]
    fn an_older_railway_is_told_of_the_columns_loaded_before_it_opened() {
        use super::super::railway_data;
        unopened_material_world(
            "glue::trains::track_materials::tests::an_older_railway_is_told_of_the_columns_loaded_before_it_opened",
            |s| {
                crate::glue::world::note_level(s.level().level, 0);
                open_world(s);
                railway_data::open(&mut s.level());
                let laid = [[1, 64, 0], [2, 64, 0], [20, 64, 0]];
                with_world(|w| {
                    for pos in laid {
                        let at = create_engine::network::Place { dim: 0, pos };
                        w.railway
                            .set_track(at, create_engine::track::TrackShape::Xo);
                    }
                });
                railway_data::mark_unsaved();
                assert!(railway_data::flush(&mut s.level()));
                with_world(|w| w.railway = Default::default());
                railway_data::forget();
                for pos in laid {
                    s.place(pos, &state_name(COPPER_BLOCK, "xo", false));
                }
                crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                let told = || with_world(|w| w.railway.track_materials().len()).unwrap();
                assert_eq!(told(), 0);
                assert!(railway_data::open(&mut s.level()));
                assert_eq!(with_world(|w| w.railway.tracks.len()), Some(3));
                // The one in the next column is told of as that comes in.
                assert_eq!(told(), 2);
                crate::glue::ensure_column_in(&mut s.level(), [1, 0]);
                assert_eq!(told(), 3);
            },
        );
    }

    /// A railway saved before it kept materials has them once the columns of its track are in.
    #[test]
    fn an_older_railway_is_told_its_track_s_materials_as_the_columns_load() {
        use super::super::railway::Trains;
        use crate::glue::subsystem::Subsystem as _;
        material_world(
            "glue::trains::track_materials::tests::an_older_railway_is_told_its_track_s_materials_as_the_columns_load",
            |s| {
                crate::glue::world::note_level(s.level().level, 0);
                let state = s.state(&state_name(COPPER_BLOCK, "xo", false));
                for x in 1..=4 {
                    s.place([x, 64, 0], &state_name(COPPER_BLOCK, "xo", false));
                }
                let id = crate::glue::states::id(state).expect("a track of Create's");
                with_world(|w| {
                    w.railway = Default::default();
                    for x in 1..=4 {
                        w.block_loaded(0, [x, 64, 0], id);
                    }
                });
                let mut data = with_world(|w| saved::structure_to_nbt(w)).unwrap();
                assert!(data.remove(&"TracksLaid".into()).is_some());
                assert!(data.remove(&"TrackMaterials".into()).is_some());
                let levels = saved::structure_levels(&data);
                let told = || with_world(|w| w.railway.track_materials().len()).unwrap();
                with_world(|w| {
                    w.railway = Default::default();
                    saved::structure_from_nbt(w, &levels, &data);
                });
                assert_eq!(told(), 0);
                Trains.chunk_load(&mut s.level(), [0, 0], &crate::platform::Compound::new());
                assert_eq!(told(), 4);
            },
        );
    }
}
