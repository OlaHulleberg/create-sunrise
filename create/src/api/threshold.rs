//! What a threshold switch reads of an addon's block (`ThresholdSwitchObservable`), as the charge
//! of a battery.
//!
//! A threshold switch reads the items and fluids any block shows. [`register_observable`] is for a
//! block that has a value of its own to compare instead, as Create's rope pulley has its height.

use crate::platform::{BlockState, Compound, LevelRef, ServerHost, Text};

/// The values of a block a threshold switch looks at (`getMinValue`, `getCurrentValue`,
/// `getMaxValue`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Reading {
    pub min: i32,
    /// Counted as `min` or `max` outside them.
    pub current: i32,
    pub max: i32,
}

impl Reading {
    /// `current` of `max`, from 0 up.
    pub fn new(current: i32, max: i32) -> Self {
        Self {
            min: 0,
            current,
            max,
        }
    }

    /// The same from `min` up, as a rope pulley's height is from the bottom of the world.
    pub fn with_min(mut self, min: i32) -> Self {
        self.min = min;
        self
    }
}

/// The block a threshold switch looks at.
#[non_exhaustive]
pub struct ObservableQuery<'a> {
    host: &'a dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    pub state: BlockState,
    /// Its block entity's data.
    pub data: &'a Compound,
}

impl<'a> ObservableQuery<'a> {
    pub(crate) fn new(
        host: &'a dyn ServerHost,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
        data: &'a Compound,
    ) -> Self {
        Self {
            host,
            level,
            pos,
            state,
            data,
        }
    }

    /// The server, read-only.
    pub fn host(&self) -> &'a dyn ServerHost {
        self.host
    }

    /// The level the block is in.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }
}

/// Reads the block, or `None` to leave it to the items and fluids it shows.
pub type ReadFn = fn(&ObservableQuery<'_>) -> Option<Reading>;

/// How the switch's screen writes a value (`ThresholdSwitchObservable.format`), unit and all.
/// Asked on the client, in whose language a [`Text::translate`] is shown.
pub type FormatFn = fn(i32) -> Text;

/// Why [`register_observable`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in
    /// its path), as `mymod:battery`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace whose blocks another mod can't register"
            ),
        }
    }
}

impl std::error::Error for RegisterError {}

/// Makes `block`, which must have a block entity, a `ThresholdSwitchObservable`: a threshold
/// switch that looks at it takes `read`'s values, every ten ticks, and shows them with `format`.
///
/// Call it from `Hooks::register` on both sides. Registering `block` again replaces both. If one
/// panics, the registration is dropped ([`crate::api`]).
pub fn register_observable(
    block: &str,
    read: ReadFn,
    format: FormatFn,
) -> Result<(), RegisterError> {
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId {
            block: block.to_owned(),
        });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(RegisterError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    crate::glue::redstone::observables::register(block, read, format);
    Ok(())
}
