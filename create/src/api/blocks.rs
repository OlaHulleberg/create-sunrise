//! Other mods' blocks that act as one of Create's, as an addon's block class extending one of
//! Create's (`EncasedShaftBlock`, `CogWheelBlock`, `GearboxBlock`) with a block entity extending
//! `KineticBlockEntity` inherits all Create does with it.
//!
//! Each state of the block reads as Create's state with the same properties: it turns, takes
//! stress and is drawn turning as Create's block, and Create's rules for that block apply to it
//! (the wrench, redstone on a clutch or gearshift). Where Create writes a state of its block,
//! the block keeps its own state with the same properties: a clutch of another mod powered by
//! redstone stays that mod's block. A rule that makes a block another one does make it Create's
//! (a casing taken off an encased shaft by the wrench leaves Create's shaft), as upstream.
//!
//! The block declares its own look and its block entity type; [`acts_as`] gives that type what
//! Create gives its own kinetic one.

use crate::platform::{BlockEntityTypeKey, Registrar};
use create_engine::Block;

/// Create's blocks another mod's block may act as. The properties and exceptions for each
/// family are listed in `docs/addon-api.md`. Other blocks are refused by [`acts_as`].
const SUPPORTED: &[Block] = &[
    Block::Shaft,
    Block::Cogwheel,
    Block::LargeCogwheel,
    Block::AndesiteEncasedShaft,
    Block::BrassEncasedShaft,
    Block::AndesiteEncasedCogwheel,
    Block::BrassEncasedCogwheel,
    Block::AndesiteEncasedLargeCogwheel,
    Block::BrassEncasedLargeCogwheel,
    Block::Gearbox,
    Block::Clutch,
    Block::Gearshift,
    Block::MechanicalPress,
    Block::MechanicalMixer,
    Block::MechanicalDrill,
    Block::MechanicalHarvester,
    Block::MechanicalPlough,
    Block::FluidPipe,
    Block::EncasedFluidPipe,
    Block::GlassFluidPipe,
    Block::SmartFluidPipe,
    Block::MechanicalPump,
    Block::FluidValve,
    Block::Spout,
    Block::ItemDrain,
    Block::HosePulley,
    Block::Depot,
    Block::Belt,
    Block::Deployer,
    Block::MechanicalSaw,
    Block::MechanicalRoller,
    Block::EncasedFan,
    Block::CrushingWheel,
    Block::ChainConveyor,
    Block::DisplayBoard,
    Block::PortableFluidInterface,
    Block::PortableStorageInterface,
    Block::ItemVault,
    Block::FluidTank,
    Block::SteamEngine,
    Block::SteamWhistle,
    Block::BlazeBurner,
];

/// Why [`acts_as`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActsAsError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in
    /// its path), as `mymod:copper_shaft`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
    /// `create_block` names none of Create's blocks.
    UnknownCreateBlock { create_block: String },
    /// Create's block is not one another block may act as yet.
    Unsupported { create_block: String },
    /// The block already acts as one of Create's, or is a kinetic part of its own
    /// ([`register_part`](super::kinetics::register_part)), or its block entity type is a
    /// kinetic part's: a type has Create's kinetic parts one way only. Or it is a machine over a
    /// belt or depot of its own
    /// ([`register_belt_processing`](super::processing::register_belt_processing)).
    AlreadyRegistered { block: String },
    /// Create's blocks are not in this game.
    NoCreate,
    /// `options.replacement` was given for a Create block that never uncases or converts into
    /// another block with a wrench.
    UnsupportedReplacement { create_block: String },
}

impl std::fmt::Display for ActsAsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace whose blocks can't act as Create's"
            ),
            Self::UnknownCreateBlock { create_block } => {
                write!(f, "`{create_block}` is none of Create's blocks")
            }
            Self::Unsupported { create_block } => {
                write!(f, "no block can act as `{create_block}` yet")
            }
            Self::AlreadyRegistered { block } => write!(
                f,
                "`{block}` already acts as one of Create's blocks, is a kinetic part, a belt processing machine or a Redstone Link participant, or has one of their block entity types"
            ),
            Self::NoCreate => write!(f, "Create's blocks are not in this game"),
            Self::UnsupportedReplacement { create_block } => {
                write!(
                    f,
                    "`{create_block}` has no uncasing or wrench conversion to replace"
                )
            }
        }
    }
}

impl std::error::Error for ActsAsError {}

/// Options for [`acts_as_with`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AliasOptions {
    /// Keep the standing block's own block-entity renderer instead of Create's draws.
    /// Create still supplies render bounds, kinetic update tags, overstress effects and sound
    /// scapes, and draws its parts when the block rides a contraption or train.
    pub keep_own_renderer: bool,
    /// Block id to write instead of Create's default block when Create uncases or converts the
    /// block with a wrench (supported for encased shafts, encased cogwheels, encased large
    /// cogwheels, encased fluid pipes, glass fluid pipes and fluid pipes). If the replacement
    /// is absent when a world opens, Create logs a warning and uses its default block.
    pub replacement: Option<String>,
}

impl AliasOptions {
    /// Default options: Create draws its parts for the alias and writes Create's blocks on
    /// uncasing or wrench conversion.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep the standing block's own block-entity renderer instead of Create's draws.
    pub fn keep_own_renderer(mut self) -> Self {
        self.keep_own_renderer = true;
        self
    }

    /// Replace this alias with `block` when Create uncases or converts it with a wrench.
    pub fn with_replacement(mut self, block: impl Into<String>) -> Self {
        self.replacement = Some(block.into());
        self
    }
}

fn supports_replacement(block: Block) -> bool {
    matches!(
        block,
        Block::AndesiteEncasedShaft
            | Block::BrassEncasedShaft
            | Block::AndesiteEncasedCogwheel
            | Block::BrassEncasedCogwheel
            | Block::AndesiteEncasedLargeCogwheel
            | Block::BrassEncasedLargeCogwheel
            | Block::EncasedFluidPipe
            | Block::GlassFluidPipe
            | Block::FluidPipe
    )
}

/// Makes `block` (`mymod:copper_shaft`), whose block entity type is `kind`, act as Create's
/// `create_block` (`create:shaft`), as a block class extending Create's would. Call it at
/// registration, on both sides, after declaring the block and its block entity type.
///
/// Each of the block's states reads as Create's state with the same value of each of Create's
/// properties; the block may have more of its own. It must have all of Create's properties and
/// take each of their values, since Create writes them: the block is checked when a world opens,
/// and one that fails acts as nothing (the game's log warns why).
///
/// `kind` must list `block`; the registrar can't check this here. A block whose block entity is
/// of another type, or which has none, can still turn or carry fluids, but what
/// Create keeps in its block entity (its kinetic state, a pipe's flows) isn't saved or drawn,
/// and the game's log warns once for that block. A depot needs its block entity to hold items.
/// Without the specified type, breaking a deployer loses its held item, breaking a saw loses its
/// processing inventory, and a chain conveyor draws no chains and loses its connections on reload.
/// This call also registers depot and vault slots or a deployer's overflow; don't register a second container.
///
/// `kind` gets every part and capability Create gives its kinetic block entity type: the block
/// entity keeps its kinetic state, draws its turning parts, and the rest. The block gets the
/// parts Create gives `create_block`. Blocks sharing one type share them. The block keeps its own
/// look: its model, shape and sounds are its own (bare shafts, cogwheels and large cogwheels draw
/// their own block model turning; encased blocks, gearboxes, clutches and gearshifts draw Create's
/// turning shafts and cogs inside their casing; pipes, pumps and valves draw Create's rims where
/// they meet other blocks, and the flows, cog, pointer or filter Create draws for its own).
///
/// ```ignore
/// let kind = r.block_entity_type("mymod:copper_shaft").blocks(&["mymod:copper_shaft"]).build();
/// create::api::blocks::acts_as(r, "mymod:copper_shaft", &kind, "create:shaft")?;
/// ```
pub fn acts_as(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    create_block: &str,
) -> Result<(), ActsAsError> {
    acts_as_with(r, block, kind, create_block, AliasOptions::default())
}

/// Like [`acts_as`], with [`AliasOptions`] to keep the block's own renderer or choose the
/// replacement block written when Create uncases or converts it with a wrench.
pub fn acts_as_with(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    create_block: &str,
    options: AliasOptions,
) -> Result<(), ActsAsError> {
    use super::kinetics::RegisterPartError;
    super::kinetics::claimable(block).map_err(|e| match e {
        RegisterPartError::ReservedNamespace { block } => ActsAsError::ReservedNamespace { block },
        _ => ActsAsError::InvalidId {
            block: block.to_owned(),
        },
    })?;
    let create = create_block
        .strip_prefix("create:")
        .and_then(Block::from_name)
        .ok_or_else(|| ActsAsError::UnknownCreateBlock {
            create_block: create_block.to_owned(),
        })?;
    if !SUPPORTED.contains(&create) {
        return Err(ActsAsError::Unsupported {
            create_block: create_block.to_owned(),
        });
    }
    if let Some(rep) = &options.replacement {
        if !super::is_id(rep) {
            return Err(ActsAsError::InvalidId { block: rep.clone() });
        }
        if !supports_replacement(create) {
            return Err(ActsAsError::UnsupportedReplacement {
                create_block: create_block.to_owned(),
            });
        }
    }
    if crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
    {
        return Err(ActsAsError::AlreadyRegistered {
            block: block.to_owned(),
        });
    }
    let Some(own) = crate::glue::kinetics::kind() else {
        return Err(ActsAsError::NoCreate);
    };
    if *kind == own {
        return Err(ActsAsError::AlreadyRegistered {
            block: block.to_owned(),
        });
    }
    let config = crate::glue::states::AliasConfig {
        keep_own_renderer: options.keep_own_renderer,
        replacement: options.replacement,
    };
    crate::glue::states::add_alias_with_options(r, block, create, Some(*kind), config).map_err(
        |e| match e {
            crate::glue::states::AliasRefusal::NoCreate => ActsAsError::NoCreate,
            crate::glue::states::AliasRefusal::Already(_) => ActsAsError::AlreadyRegistered {
                block: block.to_owned(),
            },
        },
    )?;
    crate::glue::kinetics::attach_to_alias(r, kind);
    Ok(())
}
