//! Addon processing types for encased fans (`FanProcessingType`).

use crate::glue::addon_calls::Role;
use crate::platform::{
    BlockState, EntityRef, FluidKey, Identifier, ItemStack, LevelRef, ServerHost,
};
use create_engine::fan::{self, Kind};
use std::sync::{Arc, LazyLock, RwLock};

/// A block in a current as it is rebuilt (`isValidAt`).
#[non_exhaustive]
pub struct Catalyst<'a> {
    pub host: &'a dyn ServerHost,
    pub level: LevelRef,
    pub pos: [i32; 3],
    pub state: BlockState,
    pub block: String,
    pub fluid: Option<&'a str>,
    pub(crate) fluid_key: Option<FluidKey>,
}

impl Catalyst<'_> {
    pub fn block_tagged(&self, tag: &str) -> bool {
        crate::glue::block_in_tag(self.host.tags(), self.state.block(), tag).unwrap_or(false)
    }

    pub fn fluid_tagged(&self, tag: &str) -> bool {
        let tags = self.host.tags();
        let Some(fluid) = self.fluid_key else {
            return false;
        };
        Identifier::parse(tag)
            .ok()
            .and_then(|id| tags.key(&id))
            .and_then(|key| tags.fluid_in_tag(fluid, key.typed()))
            .unwrap_or(false)
    }
}

/// One loose or transported stack. `process` receives the entire stack, not one item.
#[non_exhaustive]
pub struct FanItem<'a> {
    pub host: &'a dyn ServerHost,
    pub level: LevelRef,
    pub stack: &'a ItemStack,
    pub item: &'a str,
}

/// The server calls these methods except for `morph_air_flow`, which runs on the client.
pub trait FanProcessingType: Send + Sync {
    /// Whether the block is this type's catalyst. The handler decides: no tag is derived from the
    /// type id; it may test the block, or tags of names it chooses with
    /// [`Catalyst::block_tagged`] and [`Catalyst::fluid_tagged`].
    fn is_valid_at(&self, catalyst: &Catalyst<'_>) -> bool;
    fn can_process(&self, input: &FanItem<'_>) -> bool;
    /// `None` leaves the stack alone; an empty vector consumes it. Each stack must fit both its
    /// own limit and its item's default limit, or the whole conversion is refused. A refused
    /// conversion or a `None` is not tried again while the item stays in this type's air.
    fn process(&self, input: &FanItem<'_>) -> Option<Vec<ItemStack>>;
    fn affect_entity(&self, _host: &mut dyn ServerHost, _level: LevelRef, _entity: EntityRef) {}
    /// Once per affected current cell and fan tick, including the catalyst itself.
    fn affect_block(&self, _host: &mut dyn ServerHost, _level: LevelRef, _pos: [i32; 3]) {}
    fn spawn_processing_particles(
        &self,
        _host: &mut dyn ServerHost,
        _level: LevelRef,
        _at: [f64; 3],
    ) {
    }
    /// RGBA channels in 0..=1. `random` is a fresh sample in 0..1.
    fn morph_air_flow(&self, _random: f32) -> [f32; 4] {
        [0.93, 0.93, 0.93, 0.25]
    }
}

type Entry = (&'static str, i32, &'static dyn FanProcessingType);
static TYPES: LazyLock<RwLock<Arc<Vec<Entry>>>> = LazyLock::new(Default::default);

/// Why registration failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterFanError {
    InvalidId,
    ReservedNamespace,
}

impl std::fmt::Display for RegisterFanError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidId => "invalid fan processing type id",
            Self::ReservedNamespace => "reserved fan processing type namespace",
        })
    }
}

impl std::error::Error for RegisterFanError {}

/// Register on both sides at startup. Higher priorities win; ties keep registration order,
/// with Create first. Re-registering an existing id replaces its priority and handler.
/// The namespaced id is used in saved worlds and client updates.
pub fn register_fan_type(
    id: &'static str,
    priority: i32,
    processing: &'static dyn FanProcessingType,
) -> Result<(), RegisterFanError> {
    if !super::is_id(id) {
        return Err(RegisterFanError::InvalidId);
    }
    if id.starts_with("create:") || id.starts_with("minecraft:") {
        return Err(RegisterFanError::ReservedNamespace);
    }
    let mut types = TYPES.write().unwrap_or_else(|err| err.into_inner());
    let types = Arc::make_mut(&mut types);
    let key = match types.iter().position(|entry| entry.0 == id) {
        Some(pos) => types.remove(pos).0,
        None => id,
    };
    let index = types.partition_point(|entry| entry.1 >= priority);
    types.insert(index, (key, priority, processing));
    Role::FanType.registered(id);
    Ok(())
}

fn entry(id: &str) -> Option<Entry> {
    TYPES
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .find(|entry| entry.0 == id)
        .copied()
}

pub(crate) fn lookup(id: &str) -> Option<&'static dyn FanProcessingType> {
    entry(id).map(|entry| entry.2)
}

pub(crate) fn resolve(id: &str) -> Option<Kind> {
    [
        Kind::Splashing,
        Kind::Haunting,
        Kind::Smoking,
        Kind::Blasting,
    ]
    .into_iter()
    .find(|kind| kind.id() == id)
    .or_else(|| entry(id).map(|entry| Kind::Custom(entry.0)))
}

pub(crate) fn select<'a>(
    builtin: Option<Kind>,
    query: impl FnOnce() -> Option<Catalyst<'a>>,
) -> Option<Kind> {
    let types = TYPES.read().unwrap_or_else(|err| err.into_inner()).clone();
    let threshold = fan::threshold(builtin);
    if types
        .first()
        .is_none_or(|(_, priority, _)| i64::from(*priority) <= threshold)
    {
        return builtin;
    }
    let Some(query) = query() else {
        return builtin;
    };
    let candidates = types
        .iter()
        .map(|&(id, priority, handler)| (id, priority, (id, handler)));
    fan::select(builtin, candidates, |&(id, handler)| {
        Role::FanType.call(id, "is_valid_at", || handler.is_valid_at(&query)) == Some(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyFan;
    impl FanProcessingType for DummyFan {
        fn is_valid_at(&self, _: &Catalyst<'_>) -> bool {
            false
        }
        fn can_process(&self, _: &FanItem<'_>) -> bool {
            false
        }
        fn process(&self, _: &FanItem<'_>) -> Option<Vec<ItemStack>> {
            None
        }
    }

    #[test]
    fn reserved_and_malformed_ids_are_refused() {
        for bad in ["a:b:c", ":a", "a:", "", "Bad", "my mod:a"] {
            assert_eq!(
                register_fan_type(bad, 100, &DummyFan),
                Err(RegisterFanError::InvalidId),
                "{bad}"
            );
        }
        for reserved in [
            "minecraft:washing",
            "minecraft:test",
            "create:splashing",
            "create:test",
        ] {
            assert_eq!(
                register_fan_type(reserved, 100, &DummyFan),
                Err(RegisterFanError::ReservedNamespace),
                "{reserved}"
            );
        }
    }
}
