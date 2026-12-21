//! What another mod's block does to the item on a belt segment or depot
//! (`BeltProcessingBehaviour`, `BeltProcessingCallbacks`, `BeltProcessingBehaviour.ProcessingResult`).
//!
//! Create's own machines over a belt or depot (the press, the deployer, the spout) are its
//! subsystems'. This registers another mod's block as one more. Its answer is Create's
//! `ProcessingResult` (the item passes, is held, or is removed), or a conversion, which stands for
//! what Create's machines do when they finish: `handleProcessingOnItem` with a
//! `TransportedResult`, then HOLD.

use crate::platform::{ItemStack, LevelRef, ServerHost};

/// What a machine does with an item on a belt or depot
/// (`BeltProcessingBehaviour.ProcessingResult`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Process {
    /// It leaves the item as it is.
    Pass,
    /// It holds the item where it is while it works.
    Hold,
    /// It takes the item away.
    Remove,
    /// It turns the item into these, then holds what is left (`handleProcessingOnItem`, then
    /// HOLD), with the stacks copied as Create's press copies them (`BeltPressingCallbacks`):
    ///
    /// - On a belt, `held` is put back at the segment's centre, unlocked, so it is offered again
    ///   as it arrives; `outputs` take the item's place, locked, so they are offered as held
    ///   items next. An arriving item is converted only within half a block of the segment's
    ///   centre (`applyToEachWithin`'s reach); farther out, it is only held.
    /// - On a depot, `held` (else the first of `outputs`) becomes the depot's held stack,
    ///   locked; the other outputs go into its output slots, and what doesn't fit drops above
    ///   it (`DepotBehaviour.applyToAllItems`).
    ///
    /// A stack too big for one place is split, not cut: on a belt into stacks of 255, the most
    /// one belt item holds, each piece of `held` put back as `held` is and asked again; on a
    /// depot into stacks of the item's stack size, the most its slots hold, and the pieces of
    /// `held` past the first go with the outputs.
    ///
    /// Built with [`Process::convert`]. `convert(None, vec![])` removes the item; one output
    /// equal to the item with no `held` changes nothing and holds it
    /// (`TransportedResult.didntChangeFrom`).
    #[non_exhaustive]
    Convert {
        held: Option<ItemStack>,
        outputs: Vec<ItemStack>,
    },
}

impl Process {
    /// [`Process::Convert`]: the item becomes `outputs`, and `held` stays where it was
    /// (`TransportedResult.convertToAndLeaveHeld`; `convertTo` with no `held`).
    pub fn convert(held: Option<ItemStack>, outputs: Vec<ItemStack>) -> Self {
        Self::Convert { held, outputs }
    }
}

/// What a processing block is asked: the item on the belt segment or depot it serves.
#[non_exhaustive]
pub struct ProcessingQuery<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    block_pos: [i32; 3],
    item: ItemStack,
    locked: bool,
}

impl<'a> ProcessingQuery<'a> {
    pub(crate) fn new(
        host: &'a mut dyn ServerHost,
        level: LevelRef,
        pos: [i32; 3],
        block_pos: [i32; 3],
        item: ItemStack,
        locked: bool,
    ) -> Self {
        Self {
            host,
            level,
            pos,
            block_pos,
            item,
            locked,
        }
    }

    /// The server, for the other `create::api` calls.
    pub fn host(&self) -> &dyn ServerHost {
        self.host
    }

    /// The server, to change the machine's own state as Create's callbacks do (the press's
    /// `start`, a deployer's or spout's state): its block entity at [`block_pos`](Self::block_pos),
    /// say. What it changes is in place before the answer is applied; an answer for a depot that
    /// no longer holds the item it was asked about is not applied. A stack it puts on the belt it
    /// is asked about through `ITEMS` goes on as `insertItem` puts it, from the belt's next tick;
    /// that belt's own stacks are out of the world while it is asked, so `ITEMS` finds none. If
    /// the function panics, what it changed here is undone.
    pub fn host_mut(&mut self) -> &mut dyn ServerHost {
        self.host
    }

    /// The level.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The belt segment or depot the item lies on.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The registered block two above or one below the item.
    pub fn block_pos(&self) -> [i32; 3] {
        self.block_pos
    }

    /// The item on the belt or depot, as the game holds it.
    pub fn item(&self) -> &ItemStack {
        &self.item
    }

    /// Whether the item is held there, being worked (`handleHeldItem`), rather than arriving
    /// (`handleReceivedItem`).
    pub fn locked(&self) -> bool {
        self.locked
    }
}

/// What a processing block does with an item.
pub type ProcessFn = fn(&mut ProcessingQuery<'_>) -> Process;

/// Why [`register_belt_processing`] or [`register_belt_processing_below`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterProcessingError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:energiser`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
    /// The block acts as one of Create's ([`acts_as`](super::blocks::acts_as)), whose own
    /// processing (a press's) is the one it has.
    ActsAsCreate { block: String },
    /// The block is already registered for another addon role (a railway track material, as a
    /// Redstone Link participant
    /// or a rope or magnet of an addon rope pulley family, for instance).
    ConflictingRole { block: String },
}

impl std::fmt::Display for RegisterProcessingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => {
                write!(
                    f,
                    "`{block}` is in a namespace another mod can't register processing in"
                )
            }
            Self::ActsAsCreate { block } => {
                write!(f, "`{block}` acts as one of Create's blocks")
            }
            Self::ConflictingRole { block } => {
                write!(f, "`{block}` already has another addon role")
            }
        }
    }
}

impl std::error::Error for RegisterProcessingError {}

/// Makes `block` a machine two above a belt segment or depot: when an item arrives at the
/// space two below it, or is held there, `process` is asked, after Create's own machines have had
/// their turn (taking priority over [`register_belt_processing_below`]). Its state changes need no
/// call; registering the same block again replaces both its side (above/below) and callback. A
/// block that acts as one of Create's is refused, and so is `acts_as` for a block registered here.
///
/// Register on the server, where items move. A block registered on a client too is asked the
/// same way there, but the client's belt never processes.
pub fn register_belt_processing(
    block: &str,
    process: ProcessFn,
) -> Result<(), RegisterProcessingError> {
    register(block, create_engine::belt::ProcessorSide::Above, process)
}

/// Registers a machine directly below a belt or depot. An upper machine takes priority,
/// even when it passes. A belt asks it only where the belt is horizontal, as Create's belt asks
/// its machines, so one below a sloped belt is never asked. Re-registering the block replaces both
/// its position and callback.
pub fn register_belt_processing_below(
    block: &str,
    process: ProcessFn,
) -> Result<(), RegisterProcessingError> {
    register(block, create_engine::belt::ProcessorSide::Below, process)
}

fn register(
    block: &str,
    side: create_engine::belt::ProcessorSide,
    process: ProcessFn,
) -> Result<(), RegisterProcessingError> {
    use super::kinetics::RegisterPartError;
    super::kinetics::claimable(block).map_err(|e| match e {
        RegisterPartError::ReservedNamespace { block } => {
            RegisterProcessingError::ReservedNamespace { block }
        }
        _ => RegisterProcessingError::InvalidId {
            block: block.to_owned(),
        },
    })?;
    if crate::glue::states::is_alias_name(block) {
        return Err(RegisterProcessingError::ActsAsCreate {
            block: block.to_owned(),
        });
    }
    if crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
    {
        return Err(RegisterProcessingError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    crate::glue::processing::addon::register(block, side, process);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::processing::addon::process_fn;

    fn give_pass(_: &mut ProcessingQuery<'_>) -> Process {
        Process::Pass
    }
    fn give_hold(_: &mut ProcessingQuery<'_>) -> Process {
        Process::Hold
    }

    #[test]
    fn a_registered_block_is_found_and_a_second_registration_replaces_it() {
        register_belt_processing("mymod:processing_a", give_pass).unwrap();
        assert!(std::ptr::fn_addr_eq(
            process_fn("mymod:processing_a").unwrap(),
            give_pass as ProcessFn
        ));
        register_belt_processing("mymod:processing_a", give_hold).unwrap();
        assert!(std::ptr::fn_addr_eq(
            process_fn("mymod:processing_a").unwrap(),
            give_hold as ProcessFn
        ));
        assert!(process_fn("mymod:other").is_none());
    }

    #[test]
    fn convert_builds_a_conversion() {
        assert_eq!(
            Process::convert(None, Vec::new()),
            Process::Convert {
                held: None,
                outputs: Vec::new()
            }
        );
    }

    #[test]
    fn only_a_namespaced_block_outside_create_and_minecraft_can_be_registered() {
        for ok in ["mymod:energiser", "my_mod-2:blocks/printer.v2", "a:b"] {
            assert_eq!(register_belt_processing(ok, give_pass), Ok(()), "{ok}");
        }
        for invalid in ["energiser", ":energiser", "mymod:", "MyMod:e", "my mod:e"] {
            assert_eq!(
                register_belt_processing(invalid, give_pass),
                Err(RegisterProcessingError::InvalidId {
                    block: invalid.into()
                }),
                "{invalid}"
            );
        }
        for reserved in ["create:mechanical_press", "minecraft:hopper"] {
            assert_eq!(
                register_belt_processing(reserved, give_pass),
                Err(RegisterProcessingError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
        }
    }

    #[test]
    fn below_registration_validates_ids_and_reserved_namespaces() {
        assert_eq!(
            register_belt_processing_below("mymod:below_energiser", give_pass),
            Ok(())
        );
        for invalid in [
            "energiser",
            ":energiser",
            "mymod:",
            "MyMod:e",
            "my mod:e",
            "a:b:c",
        ] {
            assert_eq!(
                register_belt_processing_below(invalid, give_pass),
                Err(RegisterProcessingError::InvalidId {
                    block: invalid.into()
                }),
                "{invalid}"
            );
        }
        for reserved in ["create:mechanical_press", "minecraft:hopper"] {
            assert_eq!(
                register_belt_processing_below(reserved, give_pass),
                Err(RegisterProcessingError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
        }
    }
}
