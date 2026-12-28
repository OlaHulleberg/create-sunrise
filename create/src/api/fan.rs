//! Addon processing types for encased fans (`FanProcessingType`), and other mods' blocks that
//! blow or pull an air current of their own (`IAirCurrentSource`).

use crate::glue::addon_calls::Role;
use crate::platform::{
    BlockState, Compound, Direction, EntityRef, FluidKey, Identifier, ItemStack, LevelRef,
    ParticleOptions, ServerHost,
};
use create_engine::fan::{self, Kind};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// The way the air flows through this block: the source's facing while it pushes, the
    /// opposite while it pulls. Every current Create rebuilds gives one; `None` is for a block
    /// asked outside a current.
    pub direction: Option<Direction>,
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

/// A particle a fan type lets out of its air ([`FanProcessingType::extra_particles`]).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ExtraParticle {
    pub options: ParticleOptions,
    /// How fast it goes along: a share of the air flow particle's speed of the tick before
    /// (`speedMultiplier`). One that isn't finite lets nothing out.
    pub speed: f32,
}

impl ExtraParticle {
    pub const fn new(options: ParticleOptions, speed: f32) -> Self {
        Self { options, speed }
    }
}

/// The server calls these methods except for `morph_air_flow` and `extra_particles`, which run on
/// the client.
pub trait FanProcessingType: Send + Sync {
    /// Whether the block is this type's catalyst. The handler decides: no tag is derived from the
    /// type id; it may test the block, or tags of names it chooses with
    /// [`Catalyst::block_tagged`] and [`Catalyst::fluid_tagged`].
    fn is_valid_at(&self, catalyst: &Catalyst<'_>) -> bool;
    fn can_process(&self, input: &FanItem<'_>) -> bool;
    /// `None` leaves the stack alone; an empty vector consumes it. Each stack must fit its
    /// own limit (its `max_stack_size`, else its item's), or the whole conversion is refused. A
    /// refused conversion or a `None` is not tried again while the item stays in this type's air.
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
    /// The particles an air flow particle in this type's air lets out this tick
    /// (`AirFlowParticleAccess.spawnExtraParticle`, which Create calls in `morphAirFlow`). Each call
    /// of `random` is a fresh sample in 0..1. Asked for every such particle every tick, up to 40
    /// times in its life: let one out now and then, as Create's blasting does a flame one time in 32.
    fn extra_particles(&self, _random: &mut dyn FnMut() -> f32) -> Vec<ExtraParticle> {
        Vec::new()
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

/// The air current of another mod's block as its callback answers now (`IAirCurrentSource`:
/// `getAirflowOriginSide`, `getSpeed`, `getAirFlowDirection`, `getMaxDistance`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct AirCurrentSource {
    /// The face the current leaves from (`getAirflowOriginSide`).
    pub facing: Direction,
    /// The speed in RPM the current is as strong as; only its size counts. Zero, or not a finite
    /// number, blows no current.
    pub speed: f32,
    /// Whether the air blows out through `facing` (`true`) or is pulled in through it (`false`).
    pub pushing: bool,
    /// How far the current reaches in blocks, from 0 to [`MAX_AIR_DISTANCE`] (a value outside is
    /// clamped, one not finite reaches nowhere). `None` reaches as far as an encased fan of
    /// `speed` (`IAirCurrentSource.getMaxDistance`'s default).
    pub max_distance: Option<f32>,
}

/// The farthest an [`AirCurrentSource`] may reach.
pub const MAX_AIR_DISTANCE: f32 = fan::MAX_CUSTOM_DISTANCE;

impl AirCurrentSource {
    /// A current blowing out through `facing` as strong as `speed` RPM, as far as an encased fan
    /// of that speed reaches.
    pub const fn new(facing: Direction, speed: f32) -> Self {
        Self {
            facing,
            speed,
            pushing: true,
            max_distance: None,
        }
    }

    /// The same current pulling air in through `facing` instead.
    pub const fn pulling(self) -> Self {
        Self {
            pushing: false,
            ..self
        }
    }

    /// The same current reaching `blocks` far (clamped to 0..=[`MAX_AIR_DISTANCE`]).
    pub const fn with_max_distance(self, blocks: f32) -> Self {
        Self {
            max_distance: Some(blocks),
            ..self
        }
    }
}

/// What an air source's callback is asked from: its block, where it stands, its state and its
/// block entity's data.
#[non_exhaustive]
pub struct AirSourceQuery<'a> {
    /// The server, to read the block entity or ask the other `create::api` calls. Nothing may be
    /// written from the callback.
    pub host: &'a dyn ServerHost,
    pub level: LevelRef,
    pub pos: [i32; 3],
    pub state: BlockState,
    /// The state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's saved data, empty for a block without one.
    pub data: &'a Compound,
}

impl<'a> AirSourceQuery<'a> {
    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// The block's current now, or `None` while it blows none.
pub type AirSourceFn = fn(&AirSourceQuery<'_>) -> Option<AirCurrentSource>;

/// Why [`register_air_source`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterAirSourceError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:electric_fan`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
}

impl std::fmt::Display for RegisterAirSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace another mod can't register air sources in"
            ),
        }
    }
}

impl std::error::Error for RegisterAirSourceError {}

/// Each registered block (`mymod:electric_fan`) and its callback.
static SOURCES: RwLock<Vec<(&'static str, AirSourceFn)>> = RwLock::new(Vec::new());
/// Whether any block is registered: the block changes and chunk loads of a game without one
/// cost nothing.
static ANY_SOURCE: AtomicBool = AtomicBool::new(false);

/// Makes `block`, a block of another mod, blow or pull an air current of its own, as Create's
/// `IAirCurrentSource` block entities do: it processes items and pushes entities as an encased
/// fan's does, and its clients draw it. Register on the server side at startup (both sides is
/// fine). Registering a block again replaces its callback.
///
/// `source` is asked when the block is placed or its state changes, when its block entity's
/// column loads, on [`refresh_air_source`], when a nozzle is used on it or on a block in front of
/// it, when one in front of it is checked before it has been asked, and each time the current is looked at again (every
/// `fanBlockCheckRate`, 31 ticks while it blows). A block that acts as one of Create's blocks is
/// that block, not an air source.
pub fn register_air_source(
    block: &'static str,
    source: AirSourceFn,
) -> Result<(), RegisterAirSourceError> {
    if !super::is_id(block) {
        return Err(RegisterAirSourceError::InvalidId {
            block: block.to_owned(),
        });
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterAirSourceError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    let mut sources = SOURCES.write().unwrap_or_else(|err| err.into_inner());
    sources.retain(|(id, _)| *id != block);
    sources.push((block, source));
    Role::AirSource.registered(block);
    ANY_SOURCE.store(true, Ordering::Release);
    Ok(())
}

/// Asks the registered block at `pos` of `level` for its current again before that level's next
/// tick, after something other than its state changed it (its power or speed in its block
/// entity), or for a block without a block entity whose column loaded. Nothing happens for a
/// block that isn't a registered air source. A state change needs no call.
pub fn refresh_air_source(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    crate::glue::processing::refresh_air_source(host, level, pos);
}

pub(crate) fn has_air_sources() -> bool {
    ANY_SOURCE.load(Ordering::Acquire)
}

pub(crate) fn air_source_of(block: &str) -> Option<AirSourceFn> {
    if !has_air_sources() {
        return None;
    }
    SOURCES
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .iter()
        .find(|(id, _)| *id == block)
        .map(|(_, f)| *f)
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

    #[test]
    fn air_sources_refuse_reserved_and_malformed_ids() {
        for bad in ["a:b:c", ":a", "a:", "", "Bad", "my mod:a"] {
            assert_eq!(
                register_air_source(bad, |_| None),
                Err(RegisterAirSourceError::InvalidId {
                    block: bad.to_owned()
                }),
            );
        }
        for reserved in ["minecraft:fan", "create:encased_fan"] {
            assert_eq!(
                register_air_source(reserved, |_| None),
                Err(RegisterAirSourceError::ReservedNamespace {
                    block: reserved.to_owned()
                }),
            );
        }
        assert!(air_source_of("minecraft:fan").is_none());
        let source = AirCurrentSource::new(Direction::East, 64.0)
            .pulling()
            .with_max_distance(12.0);
        assert_eq!(source.facing, Direction::East);
        assert_eq!(source.speed, 64.0);
        assert!(!source.pushing);
        assert_eq!(source.max_distance, Some(12.0));
        assert!(AirCurrentSource::new(Direction::Up, 8.0).pushing);
    }
}
