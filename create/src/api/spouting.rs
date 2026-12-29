//! Filling blocks two below a spout (`com.simibubi.create.content.fluids.spout.BlockSpoutingBehaviour`)
//! and items on belts and depots whose filling depends on stack components and fluid contents
//! (`GenericItemFilling`).
//!
//! Register a block or block entity type with [`register_block`] or [`register_block_entity`]
//! from `Hooks::register` on both sides. While an idle `create:spout` holds fluid and a
//! registered target stands two blocks below, the spout calls [`Behaviour::fill`] with
//! `simulate = true`; any answer above `0` starts a cycle. Fifteen ticks later, at the
//! commit, the spout calls `fill` again with `simulate = false` and the fluid then in its tank,
//! draining what the callback answers (capped to what is in the tank).
//!
//! Register a dynamic item-filling callback with [`register_item_filling`] on the server (or
//! both sides). After Create's `create:filling` and sequenced assembly recipes decline an item
//! on a belt or depot under a spout holding fluid, callbacks are asked in registration order with
//! [`ItemFill`] and `simulate = true`; the first well-formed [`ItemFillResult`] holds the item
//! and, once it is locked, the spout idle and the tank holding its `drain`, starts the 20-tick
//! cycle. At the commit tick the callbacks are asked in order again, and the first to answer is
//! asked with `simulate = false` for the replacement item and fluid to drain.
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

use crate::platform::{BlockState, ItemStack, LevelRef, ServerHost};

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

/// Why a spouting registration was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterSpoutingError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:mould`.
    InvalidId { target: String },
    /// The id is in Create's namespace (`create:`), which every spouting registration refuses,
    /// or, for [`register_basin_behaviour`] and [`register_item_filling`], in the game's
    /// (`minecraft:`). [`register_block`] and [`register_block_entity`] accept `minecraft:` ids.
    ReservedNamespace { target: String },
    /// The block acts as one of Create's (`create::api::blocks::acts_as`): an aliased depot or
    /// belt would have two paths driving one spout.
    ActsAsCreate { target: String },
    /// The block is already registered for another addon role (a railway track material, a rope or
    /// magnet of an addon rope
    /// pulley family, for instance).
    ConflictingRole { target: String },
}

impl std::fmt::Display for RegisterSpoutingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { target } => write!(formatter, "`{target}` is not a namespaced id"),
            // Only the registrations by an id of the addon's own refuse `minecraft:` ids.
            Self::ReservedNamespace { target } if target.starts_with("minecraft:") => write!(
                formatter,
                "`{target}` is in a namespace another mod can't register spouting behaviours in"
            ),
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

/// Context passed to a dynamic item-filling callback registered with
/// [`register_item_filling`] (`GenericItemFilling.getRequiredAmountForItem`, `fillItem`).
#[non_exhaustive]
pub struct ItemFill<'a> {
    /// The server, for the other `create::api` reads.
    pub host: &'a dyn ServerHost,
    /// The level the spout, belt or depot is in.
    pub level: LevelRef,
    /// The spout's position, two blocks above the belt or depot.
    pub spout: [i32; 3],
    /// The stack on the belt or depot, its components kept as the game holds them.
    pub stack: &'a ItemStack,
    /// The fluid's registry id (`minecraft:water`, `create:potion`, ...).
    pub fluid: &'static str,
    /// The fluid saved whole, a potion as its filled bottle (`tank::Fluid::key`).
    pub fluid_key: String,
    /// Fluid in the spout's tank, in mB.
    pub available: u32,
}

/// Result of a dynamic item-filling callback (`GenericItemFilling.fillItem`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ItemFillResult {
    /// How much fluid in mB to drain from the spout at the commit. Must be above `0`, or the
    /// answer is ignored. More than the tank holds keeps the item under the spout until it
    /// holds enough.
    pub drain: u32,
    /// Replacement stack for the single filled item. It must hold one item (not air); its
    /// components are kept.
    pub output: ItemStack,
}

impl ItemFillResult {
    /// A fill consuming `drain` mB and yielding the single-item `output`.
    pub fn new(drain: u32, output: ItemStack) -> Self {
        Self { drain, output }
    }
}

/// Dynamic item-filling callback (`GenericItemFilling`), asked for a stack on a belt or depot
/// under a spout when Create's own filling doesn't take it.
///
/// With `simulate = true` the callback checks whether it can fill the stack; returning `Some`
/// holds the item and, once it is locked, the spout idle and the tank holding `drain`, starts the
/// spout's 20-tick cycle. At the commit, fifteen ticks later, the callbacks are asked in order
/// again, and the first to answer is asked with `simulate = false` for the replacement item and
/// the fluid to drain. Returning `None` lets the item pass, but at the commit an item on a depot
/// stays and the next cycle starts, as long as `simulate = true` is answered. A panic counts as
/// `None` and drops the registration. The callback runs on the server thread and must change nothing; it
/// can read tags, components, recipes and other `create::api` reads through `ItemFill::host`.
pub type ItemFillFn = fn(&ItemFill<'_>, bool) -> Option<ItemFillResult>;

/// Registers dynamic item-filling callback `callback` under the namespaced `id` (`mymod:sandwich`).
///
/// Call it from `Hooks::register` on the server (or on both sides; clients never ask). The id
/// must be outside `create:` and `minecraft:` and valid as a namespaced id; malformed or reserved
/// ids are refused. Registering the same `id` again replaces its callback where it stands; a
/// cycle already running commits through the replacement. Callbacks are asked in registration
/// order, after Create's `create:filling` and sequenced assembly recipes decline an item.
///
/// An empty spout lets the items pass, unless [`register_fillable_item`] says they can be filled.
pub fn register_item_filling(id: &str, callback: ItemFillFn) -> Result<(), RegisterSpoutingError> {
    item_filling_id(id)?;
    crate::glue::fluids::spouting::register_item_filler(id, callback);
    Ok(())
}

/// Context passed to a callback registered with [`register_fillable_item`]
/// (`FillingBySpout.canItemBeFilled`): there is no fluid to tell of.
#[non_exhaustive]
pub struct Fillable<'a> {
    /// The server, for the other `create::api` reads.
    pub host: &'a dyn ServerHost,
    /// The level the spout, belt or depot is in.
    pub level: LevelRef,
    /// The spout's position, two blocks above the belt or depot.
    pub spout: [i32; 3],
    /// The stack on the belt or depot, its components kept as the game holds them.
    pub stack: &'a ItemStack,
}

/// Whether a stack can be filled at all (`FillingBySpout.canItemBeFilled`), whatever with. It
/// runs on the server thread, often (each tick an item waits), and must change nothing.
pub type FillableFn = fn(&Fillable<'_>) -> bool;

/// Registers `callback` under the namespaced `id`: an empty spout holds the items it answers
/// `true` for on the belt or depot below, as Create's holds a bucket or an item with a filling
/// recipe, until it has fluid. Then the item is the [`register_item_filling`] callbacks' to fill
/// or let pass. Asked only for an item Create's own filling passes, only with the tank empty.
///
/// The id is checked as [`register_item_filling`]'s, and may be the same one; registering it
/// again replaces its callback. A panic counts as `false` and drops the registration.
pub fn register_fillable_item(id: &str, callback: FillableFn) -> Result<(), RegisterSpoutingError> {
    item_filling_id(id)?;
    crate::glue::fluids::spouting::register_fillable(id, callback);
    Ok(())
}

/// Refuses a registration id that isn't a namespaced one of the addon's own.
fn item_filling_id(id: &str) -> Result<(), RegisterSpoutingError> {
    if !super::is_id(id) {
        return Err(RegisterSpoutingError::InvalidId {
            target: id.to_owned(),
        });
    }
    if matches!(id.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterSpoutingError::ReservedNamespace {
            target: id.to_owned(),
        });
    }
    Ok(())
}

/// Registers an addon spouting behaviour for Create's own `create:basin`
/// (`BlockSpoutingBehaviour` targeting `AllBlocks.BASIN`, such as casting into a basin).
///
/// `id` names the registration, not a block: a namespaced addon identifier (for example
/// `"mymod:basin_casting"`), so several addons can share `create:basin`. Unlike
/// [`register_block`] and [`register_block_entity`], it refuses `minecraft:` ids as well as
/// `create:` ones ([`RegisterSpoutingError::ReservedNamespace`]).
///
/// When an idle spout holds fluid two blocks above a `create:basin`, the basin behaviours are
/// asked with `simulate = true` in the order they were registered until one answers above `0`;
/// 15 ticks later only that registration is asked to commit. Nothing orders addons that don't
/// depend on each other, so a callback must answer `0` for any fluid or basin that isn't its
/// own. Registering the same `id` again replaces its behaviour where it stands in that order and
/// invalidates any cycle the earlier registration started.
pub fn register_basin_behaviour(
    id: &str,
    behaviour: Behaviour,
) -> Result<(), RegisterSpoutingError> {
    if !super::is_id(id) {
        return Err(RegisterSpoutingError::InvalidId {
            target: id.to_owned(),
        });
    }
    if matches!(id.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterSpoutingError::ReservedNamespace {
            target: id.to_owned(),
        });
    }
    crate::glue::fluids::spouting::register_basin(id, behaviour);
    Ok(())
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
        || crate::glue::trains::bogeys::is_registered_id(id)
        || crate::glue::trains::track_materials::is_registered_id(id)
        || crate::glue::interaction::addon_settings::is_registered_id(id)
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
    fn item_filling_registration_validates_ids_and_namespaces() {
        fn none(_: &ItemFill<'_>, _: bool) -> Option<ItemFillResult> {
            None
        }
        assert_eq!(
            register_item_filling("bad", none),
            Err(RegisterSpoutingError::InvalidId {
                target: "bad".into()
            })
        );
        for reserved in ["create:filling", "minecraft:filling"] {
            assert_eq!(
                register_item_filling(reserved, none),
                Err(RegisterSpoutingError::ReservedNamespace {
                    target: reserved.into()
                }),
                "{reserved}"
            );
        }
        assert_eq!(register_item_filling("mymod:sandwich_fill", none), Ok(()));
        assert_eq!(register_item_filling("mymod:sandwich_fill", none), Ok(()));
        assert!(crate::glue::fluids::spouting::has_item_fillers());
    }

    #[test]
    fn registration_validates_ids_and_namespaces() {
        for bad in ["mould", ":mould", "mymod:", "MyMod:mould", "a:b:c"] {
            assert_eq!(
                register_block(bad, Behaviour::new(fill)),
                Err(RegisterSpoutingError::InvalidId { target: bad.into() }),
                "{bad}"
            );
            assert_eq!(
                register_basin_behaviour(bad, Behaviour::new(fill)),
                Err(RegisterSpoutingError::InvalidId { target: bad.into() }),
                "{bad}"
            );
        }
        for reserved in ["create:casting", "minecraft:casting"] {
            assert_eq!(
                register_basin_behaviour(reserved, Behaviour::new(fill)),
                Err(RegisterSpoutingError::ReservedNamespace {
                    target: reserved.into()
                }),
                "{reserved}"
            );
        }
        assert_eq!(
            register_basin_behaviour("mymod:basin_casting", Behaviour::new(fill)),
            Ok(())
        );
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
                RegisterSpoutingError::ReservedNamespace {
                    target: "minecraft:casting".into(),
                },
                "`minecraft:casting` is in a namespace another mod can't register spouting \
                 behaviours in",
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
