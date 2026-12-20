//! Other mods' track materials (`create::api::trains::track`): each a material id naming a block
//! acting as Create's `create:track` and the item that lays and refunds it. A curve adopts the
//! material of the stack that laid it, at both ends and in every save and drop; unknown ids are
//! kept in saves but neither drawn as stock nor traversed.
//!
//! Registration checks the ids, namespaces and duplicate roles synchronously. Whether the block,
//! item and state mapping exist is known only when a world opens (`check`): a material that fails
//! is inactive there, with a diagnostic logged once, so its block is not a track, its curves are
//! not traversed and its item places nothing.

use super::tracks;
use crate::api::trains::track::{Material, RegisterError};
use crate::platform::{
    BlockEntityTypeKey, BlockKey, BlockState, Host, Identifier, ItemKey, LevelRef, Registrar,
    ServerHost,
};
use create_engine::track::STOCK_MATERIAL;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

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
    /// Whether the block, item and state mapping checked out at world open.
    active: bool,
}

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
}

/// `create::api::trains::track::register_material`.
pub(crate) fn register(
    r: &mut dyn Registrar,
    id: &str,
    kind: &BlockEntityTypeKey,
    material: Material,
) -> Result<(), RegisterError> {
    validate(id)?;
    validate(&material.block)?;
    validate(&material.item)?;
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
            active: true,
        });
    ANY.store(true, Ordering::Release);
    Ok(())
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

/// Logs `why` once.
fn warn_once(material: &str, why: &RegisterError) {
    let line = format!("track material `{material}` is inactive: {why}");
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

/// Checks every registered material as a world opens and marks it active or inactive: its
/// block and item must be in the game, its item must place its block, and its block's states
/// must act as Create's track. Returns the active addon material ids for the track graph (stock
/// is always traversable, not listed).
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
        if let Some(why) = why {
            warn_once(&m.id, &why);
        } else {
            active.push(m.id.clone());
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
    if state.block() == crate::glue::states::key(create_engine::Block::Track) {
        return Some(STOCK_MATERIAL.to_owned());
    }
    (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.active && m.block_key == state.block())
        .map(|m| m.id.clone())
}

/// Whether `state` is a track of stock or an active addon material.
pub(crate) fn is_track_state(host: &dyn Host, state: BlockState) -> bool {
    material_of_state(host, state).is_some()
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
        return host.block_state_default(crate::glue::states::key(create_engine::Block::Track));
    }
    let key = (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.id == material)
        .filter(|m| m.active)
        .map(|m| m.block_key)?;
    host.block_state_default(key)
}

/// The item id that pays for, drops and refunds a curve of `material`: `create:track` for stock,
/// the registered item for a known material, `None` for an unknown id (never substituted).
pub(crate) fn item_id_for_material(material: &str) -> Option<String> {
    if material == STOCK_MATERIAL {
        return Some("create:track".to_owned());
    }
    (MATERIALS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|m| m.id == material)
        .map(|m| m.item.clone())
}

#[cfg(test)]
mod tests {
    use super::super::tracks;
    use super::*;
    use crate::api::trains::track::{Material, RegisterError, register_material};
    use crate::api::trains::{bogeys, points};
    use crate::glue::deployer_clicks::{PLAYER, place};
    use crate::glue::trains::saved;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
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
        out
    }

    fn extra_states() -> &'static [(&'static str, u16)] {
        let mut states = vec![(leak(wet_name("create:track")), 12u16)];
        for block in [COPPER_BLOCK, OAK_BLOCK, MISSING_TRACK, UNMAPPED_TRACK] {
            states.extend(mirrored(block));
        }
        states.push((leak(BAD_TRACK.to_owned()), 0));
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
            MISSING_TRACK,
            UNMAPPED_TRACK,
            BAD_TRACK,
            POINT_BLOCK,
            BOGEY_BLOCK,
        ] {
            r.block_key(block);
        }
        let kind = r
            .block_entity_type("mymod:track_kind")
            .blocks(&[
                COPPER_BLOCK,
                OAK_BLOCK,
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
            register_material(r, COPPER, &kind, Material::new(COPPER_BLOCK, COPPER_BLOCK)),
        );
        ok(
            "oak",
            register_material(r, OAK, &kind, Material::new(OAK_BLOCK, OAK_BLOCK)),
        );
        ok(
            "bad id",
            register_material(r, "copper", &kind, Material::new("mymod:a", "mymod:a")),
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
                Material::new(MISSING_TRACK, MISSING_ITEM),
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

    fn material_server() -> (TestServer, CreateWorld) {
        let (mut s, world) = TestServer::with_create_and_addon(
            extra_states(),
            &[],
            Some(ModEntry::new("mymod", Box::new(Addon(setup)))),
        );
        for (state, item) in [
            (state_name(COPPER_BLOCK, "xo", false), COPPER_BLOCK),
            (state_name(OAK_BLOCK, "xo", false), OAK_BLOCK),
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

    fn activate(s: &TestServer) -> Vec<String> {
        let active = check(s);
        with_world(|w| w.railway.set_known_materials(active.clone()));
        active
    }

    fn material_world(test: &str, f: impl FnOnce(&mut TestServer)) {
        isolated_assembly(test, || {
            let (mut s, world) = material_server();
            with_test_world(world, || {
                s.join(PLAYER);
                let active = activate(&s);
                assert_eq!(active, [COPPER.to_owned(), OAK.to_owned()]);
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
                // A second world-open check changes nothing and logs nothing new.
                let before = warned();
                assert_eq!(activate(s), vec![COPPER.to_owned(), OAK.to_owned()]);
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
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                {
                    let lv = s.level();
                    assert!(tracks::join(&*lv.host, lv.level, from, &second).is_none());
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
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                let asked = {
                    let lv = s.level();
                    tracks::join(&*lv.host, lv.level, from, &second).unwrap()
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
                    joined: &|_, _| false,
                };
                let from = End::select([0, 64, 0], TrackShape::Xo, look);
                {
                    let lv = s.level();
                    let asked = tracks::join(&*lv.host, lv.level, from, &second).unwrap();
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
                    joined: &|_, _| false,
                };
                let asked = {
                    let lv = s.level();
                    tracks::join(&*lv.host, lv.level, from, &second).unwrap()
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
    fn refunds_and_drops_follow_the_curve_material_from_either_end() {
        material_world(
            "glue::trains::track_materials::tests::refunds_and_drops_follow_the_curve_material_from_either_end",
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
                // Unknown material: no track refunded (neither stock nor another); girders are.
                let missing = curve("mymod:unknown", true);
                {
                    let mut lv = s.level();
                    tracks::give_curve_items(&mut lv, player, &missing);
                }
                assert_eq!(count(s, COPPER_BLOCK), tracks_wanted * 2);
                assert_eq!(count(s, "create:track"), 0);
                assert_eq!(count(s, "create:metal_girder"), girders * 3);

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
                // Unknown material drops only the girders a girder curve gave.
                s.dropped_items.clear();
                {
                    let mut lv = s.level();
                    tracks::spawn_curve_items(&mut lv, &missing);
                }
                assert!(
                    s.dropped_items
                        .iter()
                        .all(|(_, id)| id == "create:metal_girder")
                );
                assert_eq!(s.dropped_items.len() as u32, girders);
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
                    joined: &|_, _| false,
                };
                let refused = {
                    let lv = s.level();
                    tracks::join(&*lv.host, lv.level, from, &second).is_none()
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
}
