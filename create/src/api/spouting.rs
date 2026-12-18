//! Filling blocks two below a spout (`com.simibubi.create.content.fluids.spout.BlockSpoutingBehaviour`).
//!
//! Register a block or block entity type with [`register_block`] or [`register_block_entity`]
//! from `Hooks::register` on both sides. While an idle `create:spout` holds fluid and a
//! registered target stands two blocks below, the spout calls [`Behaviour::fill`] with
//! `simulate = true`; any answer above `0` starts a cycle. Fifteen ticks later, at the
//! commit, the spout calls `fill` again with `simulate = false` and the fluid then in its tank,
//! draining what the callback answers (capped to what is in the tank).
//!
//! ```
//! use create::api::spouting::{Behaviour, register_block};
//!
//! register_block(
//!     "mymod:mould",
//!     Behaviour::new(|_host, fill, simulate| {
//!         let take = fill.available.min(250);
//!         if !simulate && take > 0 {
//!             // Fill the block at `fill.target` with `take` mB of `fill.fluid`.
//!         }
//!         take
//!     }),
//! )
//! .unwrap();
//! ```

use crate::platform::{BlockState, LevelRef, ServerHost};

/// What a spouting callback is given: the spout, the target two below it, and the fluid.
#[non_exhaustive]
pub struct Fill {
    /// The level the spout is in.
    pub level: LevelRef,
    /// The spout's position.
    pub spout: [i32; 3],
    /// The target's position, two blocks below the spout.
    pub target: [i32; 3],
    /// The target's block state when the callback runs.
    pub state: BlockState,
    /// The fluid's registry id (`minecraft:water`, `create:potion`).
    pub fluid: &'static str,
    /// The fluid saved whole, a potion as its filled bottle (`tank::Fluid::key`).
    pub fluid_key: String,
    /// The fluid in the spout's tank when the callback runs, in mB.
    pub available: u32,
}

/// An addon's spouting callback (`BlockSpoutingBehaviour`).
///
/// Called on the server thread with `simulate = true` when an idle spout holds fluid over the
/// target: any answer above `0` starts a cycle (while the answer is `0` the callback is asked
/// every tick, so the `simulate = true` path must be cheap and change nothing). Fifteen ticks
/// later, at the commit, it is called again with `simulate = false` and the fluid then in the
/// tank; the spout drains what the callback answers, capped to what is actually in the tank.
/// A target may therefore take only part of a fill.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct Behaviour {
    /// Fills the target (or simulates filling when `simulate` is `true`), returning how much
    /// fluid in mB it took or would take.
    pub fill: fn(&mut dyn ServerHost, &Fill, bool) -> u32,
}

impl Behaviour {
    /// Callback `fill`, as [`Self`] describes.
    pub fn new(fill: fn(&mut dyn ServerHost, &Fill, bool) -> u32) -> Self {
        Self { fill }
    }
}

/// Why [`register_block`] or [`register_block_entity`] refused a target id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterSpoutingError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:mould`.
    InvalidId { target: String },
    /// The id is in Create's namespace (`create:`).
    ReservedNamespace { target: String },
    /// The block acts as one of Create's (`create::api::blocks::acts_as`): an aliased depot or
    /// belt would have two paths driving one spout.
    ActsAsCreate { target: String },
    /// The block is already registered for another addon role (a rope or magnet of an addon rope
    /// pulley family, for instance).
    ConflictingRole { target: String },
}

impl std::fmt::Display for RegisterSpoutingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { target } => write!(formatter, "`{target}` is not a namespaced id"),
            Self::ReservedNamespace { target } => write!(
                formatter,
                "`{target}` is in a namespace another mod can't register spouting targets in"
            ),
            Self::ActsAsCreate { target } => {
                write!(formatter, "`{target}` acts as one of Create's blocks")
            }
            Self::ConflictingRole { target } => {
                write!(formatter, "`{target}` already has another addon role")
            }
        }
    }
}

impl std::error::Error for RegisterSpoutingError {}

/// Registers block `id` as a spouting target, replacing an earlier registration for it.
pub fn register_block(id: &str, behaviour: Behaviour) -> Result<(), RegisterSpoutingError> {
    register(id, false, behaviour)
}

/// Registers block entity type `id` as a spouting target (tried after the block's own
/// registration), replacing an earlier registration for it.
pub fn register_block_entity(id: &str, behaviour: Behaviour) -> Result<(), RegisterSpoutingError> {
    register(id, true, behaviour)
}

fn register(id: &str, entity: bool, behaviour: Behaviour) -> Result<(), RegisterSpoutingError> {
    if !super::is_id(id) {
        return Err(RegisterSpoutingError::InvalidId {
            target: id.to_owned(),
        });
    }
    if matches!(id.split_once(':'), Some(("create", _))) {
        return Err(RegisterSpoutingError::ReservedNamespace {
            target: id.to_owned(),
        });
    }
    if crate::glue::states::is_alias_name(id) {
        return Err(RegisterSpoutingError::ActsAsCreate {
            target: id.to_owned(),
        });
    }
    if crate::glue::contraptions::ropes::is_rope_part(id)
        || crate::glue::contraptions::poles::is_registered(id)
    {
        return Err(RegisterSpoutingError::ConflictingRole {
            target: id.to_owned(),
        });
    }
    crate::glue::fluids::spouting::register(id, entity, behaviour);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(_: &mut dyn ServerHost, fill: &Fill, _: bool) -> u32 {
        fill.available.min(100)
    }

    #[test]
    fn behaviour_new_builds_the_callback() {
        let b = Behaviour::new(fill);
        assert!(std::ptr::fn_addr_eq(b.fill, fill as fn(_, _, _) -> u32));
    }

    #[test]
    fn registration_validates_ids_and_namespaces() {
        for bad in ["mould", ":mould", "mymod:", "MyMod:mould", "a:b:c"] {
            assert_eq!(
                register_block(bad, Behaviour::new(fill)),
                Err(RegisterSpoutingError::InvalidId { target: bad.into() }),
                "{bad}"
            );
        }
        assert_eq!(
            register_block("create:spout", Behaviour::new(fill)),
            Err(RegisterSpoutingError::ReservedNamespace {
                target: "create:spout".into()
            })
        );
        assert_eq!(
            register_block_entity("create:spout", Behaviour::new(fill)),
            Err(RegisterSpoutingError::ReservedNamespace {
                target: "create:spout".into()
            })
        );
    }

    #[test]
    fn errors_display_the_refused_id() {
        for (error, text) in [
            (
                RegisterSpoutingError::InvalidId {
                    target: "mould".into(),
                },
                "`mould` is not a namespaced id",
            ),
            (
                RegisterSpoutingError::ReservedNamespace {
                    target: "create:spout".into(),
                },
                "`create:spout` is in a namespace another mod can't register spouting targets in",
            ),
            (
                RegisterSpoutingError::ActsAsCreate {
                    target: "mymod:alias".into(),
                },
                "`mymod:alias` acts as one of Create's blocks",
            ),
            (
                RegisterSpoutingError::ConflictingRole {
                    target: "mymod:rope".into(),
                },
                "`mymod:rope` already has another addon role",
            ),
        ] {
            assert_eq!(error.to_string(), text);
        }
    }
}
