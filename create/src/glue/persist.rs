//! What Create keeps for each column of a level that belongs to no block entity (superglue...): one chunk attachment holding a compound, with a key per subsystem. Block entity
//! fields are the entities' own (`entity_data`).
//!
//! The game saves a chunk's attachments with it, and saves the chunk before it unloads. There
//! is no moment just before a chunk is saved to write an attachment in, so a column whose state
//! changed is written into its attachment, and its block entities' fields published, at the end
//! of the level tick that changed it and when an interaction is accepted. A column that did not
//! change is not written. A block entity's own save (`block_entity_save_additional`) refreshes
//! the fields that are numbers from the engine as it is then (`Subsystem::live_fields`); fields
//! that need the item registry stay as last published.

use super::nested;
use super::server::ServerLevel;
use super::subsystem::Subsystem;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentKey, Compound, Holder, Registrar,
};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::RwLock;

/// The column's data. Saved under `create:column`; the key is issued when the mod registers.
static COLUMN: RwLock<Option<AttachmentKey<Compound>>> = RwLock::new(None);

/// Declares the column attachment (`Hooks::register`) and keeps its key.
pub fn register(r: &mut dyn Registrar) {
    let descriptor =
        AttachmentDescriptor::new("create:column", Compound::new).serialize(AttachmentCodec {
            encode: |data, _| {
                Ok(Some(nested::packed(
                    data.clone(),
                    nested::ATTACHED,
                    "a chunk",
                )))
            },
            decode: |data, _| Ok(nested::unpacked(data)),
        });
    match r.register_attachment_type(descriptor) {
        Ok(key) => {
            if let Ok(mut slot) = COLUMN.write() {
                *slot = Some(key);
            }
        }
        Err(e) => crate::create_log!("[create] the column attachment was refused: {e:?}"),
    }
}

/// The issued column key, once the mod has registered.
pub(in crate::glue) fn column_key() -> Option<AttachmentKey<Compound>> {
    COLUMN.read().ok().and_then(|slot| slot.clone())
}

thread_local! {
    /// Columns whose data changed since they were last written, by level index.
    static UNSAVED: RefCell<BTreeSet<(usize, [i32; 2])>> = const { RefCell::new(BTreeSet::new()) };
}

/// Marks column `chunk` of level `dim` to be written at the end of this tick.
pub fn mark_unsaved(dim: usize, chunk: [i32; 2]) {
    UNSAVED.with_borrow_mut(|u| {
        u.insert((dim, chunk));
    });
}

/// Marks the column holding `pos`.
pub fn mark_pos_unsaved(dim: usize, pos: [i32; 3]) {
    if create_engine::cabin::is_key(pos) {
        super::contraptions::cabins::unsaved(dim, pos);
        return;
    }
    mark_unsaved(dim, [pos[0] >> 4, pos[2] >> 4]);
}

/// Whether the column holding `pos` is marked.
#[cfg(test)]
pub fn marked(dim: usize, pos: [i32; 3]) -> bool {
    UNSAVED.with_borrow(|u| u.contains(&(dim, [pos[0] >> 4, pos[2] >> 4])))
}

/// Forgets every mark (the world closed).
pub fn clear() {
    UNSAVED.with_borrow_mut(BTreeSet::clear);
}

/// The saved data of column `chunk` of `lv`, read when it loads. Empty for a column Create
/// never wrote.
pub fn read(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Compound {
    let Some(key) = column_key() else {
        return Compound::new();
    };
    match key.get_existing(&mut *lv.host, Holder::Chunk(chunk), |data| data.cloned()) {
        Ok(Some(data)) => data,
        Ok(None) => Compound::new(),
        Err(e) => {
            crate::create_log!("[create] column {chunk:?} of {}: {e:?}", lv.dimension);
            Compound::new()
        }
    }
}

/// Column keys of data the block entities now keep: read once from an older save, which is then
/// written again without them.
pub const LEGACY_KEYS: &[&str] = &[
    "motors",
    "create_equipment",
    "create_owners",
    "links",
    "diodes",
    "create_redstone",
    "arms",
    "ejectors",
    "vaults",
    "chute_filters",
    "tunnel_filters",
    "filter_amounts",
    "belts",
    "brass",
    "chutes",
    "funnels",
    "tank_entities",
    "tank_multis",
    "tanks",
    "boilers",
    "create_fluids",
    "create_machines",
    "Connections",
    "open_ends",
    "deployers",
    "crushers",
    "burners",
    "basins",
    "crafter_inputs",
    "crafter_covers",
    "create_controller",
    "create_display",
    "create_decor",
    "create_copycat",
    "track_curves",
    "create_packages",
    "create_stock",
    "create_table_cloths",
    "create_schematics",
    "windmills",
    "pistons",
    "modes",
    "chassis",
    "create_lifts",
    "create_contacts",
    "trains",
    "station_names",
];

/// Whether column data `data` holds what an older version kept there for block entities.
pub fn holds_legacy(data: &Compound) -> bool {
    LEGACY_KEYS.iter().any(|k| data.contains_key(&(*k).into()))
}

/// What an older version kept in column `chunk` for its block entities stays in `data` until the
/// engine has them all: only then do they save it themselves.
fn keep_legacy(lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
    let mut saved = read(lv, chunk);
    if !holds_legacy(&saved) || !super::entity_data::awaits(lv, chunk) {
        return;
    }
    for key in LEGACY_KEYS {
        if let Some(tag) = saved.remove(&(*key).into()) {
            data.entry((*key).into()).or_insert(tag);
        }
    }
    mark_unsaved(lv.dim, chunk);
}

/// The game writes column `chunk` of level `dim`, whose saved data is `saved`: what it holds only
/// on disk goes in (`contraptions::kept`).
pub fn written(dim: usize, chunk: [i32; 2], saved: &mut crate::platform::ChunkDiskData) {
    let kept = super::contraptions::kept::written(dim, chunk);
    let log = super::contraptions::log::written(dim, chunk);
    let gantries = super::contraptions::bearings::gantries_written(dim, chunk);
    if kept.is_none() && log.is_none() && gantries.is_none() {
        return;
    }
    let Some(key) = column_key() else {
        return;
    };
    let result = saved.get(&key).and_then(|mut data| {
        if let Some(change) = kept {
            change(&mut data);
        }
        if let Some(change) = log {
            change(&mut data);
        }
        if let Some(change) = gantries {
            change(&mut data);
        }
        if data.is_empty() {
            saved.remove(&key).map(|_| ())
        } else {
            saved.set(&key, data)
        }
    });
    if let Err(e) = result {
        crate::create_log!("[create] writing column {chunk:?} of level {dim}: {e:?}");
    }
}

/// Has the game write column `chunk` again though nothing in it changed.
pub fn rewrite(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    mark_unsaved(lv.dim, chunk);
    let loaded = lv.level.chunk_ref(&*lv.host, chunk);
    if !loaded.is_some_and(|c| c.loaded(&*lv.host)) {
        return;
    }
    let data = read(lv, chunk);
    if let Some(key) = column_key()
        && let Err(e) = key.set(&mut *lv.host, Holder::Chunk(chunk), data)
    {
        crate::create_log!("[create] column {chunk:?} of {}: {e:?}", lv.dimension);
    }
}

/// Writes every marked column of `lv` that is still loaded, asking each subsystem for its part.
pub fn flush(lv: &mut ServerLevel<'_>, systems: &[&dyn Subsystem]) {
    let dim = lv.dim;
    let columns: Vec<[i32; 2]> = UNSAVED.with_borrow_mut(|u| {
        let mine: Vec<_> = u.iter().filter(|(d, _)| *d == dim).copied().collect();
        for key in &mine {
            u.remove(key);
        }
        mine.into_iter().map(|(_, c)| c).collect()
    });
    let Some(key) = column_key() else {
        return;
    };
    for chunk in columns {
        let loaded = lv
            .level
            .chunk_ref(&*lv.host, chunk)
            .is_some_and(|c| c.loaded(&*lv.host));
        if !loaded {
            continue;
        }
        super::entity_data::save(lv, chunk);
        let mut data = Compound::new();
        for s in systems {
            s.chunk_data_save(lv, chunk, &mut data);
        }
        keep_legacy(lv, chunk, &mut data);
        let result = if data.is_empty() {
            key.remove(&mut *lv.host, Holder::Chunk(chunk)).map(|_| ())
        } else {
            key.set(&mut *lv.host, Holder::Chunk(chunk), data)
        };
        if let Err(e) = result {
            crate::create_log!(
                "[create] writing column {chunk:?} of {}: {e:?}",
                lv.dimension
            );
        }
    }
}

/// Complete Create's synchronous destroyBlock effects, then publish live records
/// and flush columns. Shared by accepted interactions and completed level ticks;
/// no entity tick or kinetic solve runs here.
pub(crate) fn publish(lv: &mut ServerLevel<'_>) {
    super::kinetics::drain_effects(lv);
    super::entity_data::note_clock(lv);
    for (cx, cz) in super::world::with_world(|w| w.take_unsaved(lv.dim)).unwrap_or_default() {
        mark_unsaved(lv.dim, [cx, cz]);
    }
    for s in super::SUBSYSTEMS {
        s.write_entities(lv);
    }
    super::contraptions::cabins::publish(lv);
    flush(lv, super::SUBSYSTEMS);
}

/// The game's own write of a column, for tests.
#[cfg(test)]
pub(in crate::glue) mod test_disk {
    use crate::glue::trains::test_server::TestServer;
    use crate::platform::__private::{WorldgenReader, shared_codec_context};
    use crate::platform::{
        Attachments, ChunkDiskContext, ChunkDiskJob, ChunkDiskKind, ChunkDiskPhase, Compound,
        Identifier, OwningWorldgen, Tag,
    };

    struct Nothing;

    impl WorldgenReader for Nothing {
        fn registry(&self, _: &str) -> Option<&[String]> {
            None
        }
        fn setting(&self, _: &str, _: &str) -> Option<&str> {
            None
        }
    }

    /// What is on disk once the game writes column `chunk` of the overworld, whose saved data is
    /// `live`.
    pub(in crate::glue) fn written(
        s: &mut TestServer,
        chunk: [i32; 2],
        live: &Compound,
    ) -> Compound {
        let in_one = |key: &str, t| Compound::from([(key.into(), Tag::Compound(t))]);
        let mut store = Compound::new();
        if !live.is_empty() {
            store = in_one("create", in_one("column", in_one("value", live.clone())));
        }
        let context = ChunkDiskContext::new(
            s.level().level.epoch(),
            Identifier::parse("minecraft:overworld").unwrap(),
            chunk,
            ChunkDiskKind::Full,
            ChunkDiskPhase::Save,
        );
        let store = Attachments::from_nbt(store);
        let job = ChunkDiskJob::capture(&context, &store, shared_codec_context(None)).unwrap();
        let resources = OwningWorldgen::new(&Nothing, &|_, _, _| None, &|_, _| None);
        let mut saved = job.run(&resources, |_, _, nbt| Ok(nbt)).clone();
        for key in ["create", "column", "value"] {
            match saved.remove(&key.into()) {
                Some(Tag::Compound(c)) => saved = c,
                _ => return Compound::new(),
            }
        }
        saved
    }
}
