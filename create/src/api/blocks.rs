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
    /// The block already acts as one of Create's, is a kinetic part, a belt processing machine, a
    /// Redstone Link participant, a spouting target, a railway edge point, a railway track
    /// material or a bogey, or has a setting (but a pump that turns by itself may, under a key
    /// Create's pump doesn't use), or its block entity type belongs to one.
    AlreadyRegistered { block: String },
    /// Create's blocks are not in this game.
    NoCreate,
    /// `options.replacement` was given for a Create block that never uncases or converts into
    /// another block with a wrench.
    UnsupportedReplacement { create_block: String },
    /// `options.own_speed` was given for a Create block other than the mechanical pump.
    UnsupportedOwnSpeed { create_block: String },
}

/// The speed of a pump that turns by itself, in RPM, from its state and its block entity's data.
pub type OwnSpeedFn = fn(&super::kinetics::PartQuery<'_>) -> f32;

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
                "`{block}` already acts as one of Create's blocks, is a kinetic part, a belt processing machine, a Redstone Link participant or a spouting target, or has one of their block entity types"
            ),
            Self::NoCreate => write!(f, "Create's blocks are not in this game"),
            Self::UnsupportedReplacement { create_block } => {
                write!(
                    f,
                    "`{create_block}` has no uncasing or wrench conversion to replace"
                )
            }
            Self::UnsupportedOwnSpeed { create_block } => {
                write!(f, "no block acting as `{create_block}` can turn by itself")
            }
        }
    }
}

impl std::error::Error for ActsAsError {}

/// Options for [`acts_as_with`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct AliasOptions {
    /// Keep the block's own block-entity renderer instead of Create's draws, standing and on a
    /// moving structure. Create still supplies render bounds, kinetic update tags, overstress
    /// effects and sound scapes, and still draws a block whose movement draws it in Create (a
    /// drill, a saw) as it moves.
    pub keep_own_renderer: bool,
    /// Block id to write instead of Create's default block when Create uncases or converts the
    /// block with a wrench (supported for encased shafts, encased cogwheels, encased large
    /// cogwheels, encased fluid pipes, glass fluid pipes and fluid pipes). If the replacement
    /// is absent when a world opens, Create logs a warning and uses its default block.
    pub replacement: Option<String>,
    /// The block turns by itself at this speed and joins no kinetic network (mechanical pumps
    /// only).
    pub own_speed: Option<OwnSpeedFn>,
}

impl PartialEq for AliasOptions {
    fn eq(&self, other: &Self) -> bool {
        let speeds = match (self.own_speed, other.own_speed) {
            (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        speeds
            && self.keep_own_renderer == other.keep_own_renderer
            && self.replacement == other.replacement
    }
}

impl Eq for AliasOptions {}

impl AliasOptions {
    /// Default options: Create draws its parts for the alias and writes Create's blocks on
    /// uncasing or wrench conversion.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep the block's own block-entity renderer instead of Create's draws, standing and on a
    /// moving structure.
    pub fn keep_own_renderer(mut self) -> Self {
        self.keep_own_renderer = true;
        self
    }

    /// Replace this alias with `block` when Create uncases or converts it with a wrench.
    pub fn with_replacement(mut self, block: impl Into<String>) -> Self {
        self.replacement = Some(block.into());
        self
    }

    /// Has a block acting as `create:mechanical_pump` turn by itself at what `speed` says, in RPM:
    /// an electric pump (in Java a `PumpBlockEntity` that sets its own `speed` and leaves
    /// `attachKinetics` and `setSource` empty). Its pressure goes by that speed, whichever its
    /// sign. It has no cog that others mesh with, and neither takes stress nor gives any.
    ///
    /// `speed` is asked as the block's state changes, as its block entity loads, and on
    /// [`kinetics::refresh`](super::kinetics::refresh), which the block calls when its data
    /// changes it (its energy runs out).
    pub fn with_own_speed(mut self, speed: OwnSpeedFn) -> Self {
        self.own_speed = Some(speed);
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
    if options.own_speed.is_some() && create != Block::MechanicalPump {
        return Err(ActsAsError::UnsupportedOwnSpeed {
            create_block: create_block.to_owned(),
        });
    }
    // A pump that turns by itself may have its speed as a setting, and others under keys Create's
    // pump doesn't use.
    let set = if options.own_speed.is_some() {
        crate::glue::interaction::addon_settings::has_pump_key(block)
    } else {
        crate::glue::interaction::addon_settings::is_registered_id(block)
            || crate::glue::interaction::addon_settings::has_type(kind)
    };
    if set
        || crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::hinge::has_type(kind)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::fluids::spouting::is_registered_id(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::ropes::is_pulley_kind(kind)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::points::has_type(kind)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::bogeys::has_type(kind)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::trains::track_materials::has_type(kind)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_filters::has_type(kind)
        || crate::glue::logistics::belt_inputs::is_registered_id(block)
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
    if let Some(speed) = options.own_speed {
        crate::glue::own_speed::register(block, speed);
    }
    crate::glue::kinetics::attach_to_alias(r, kind);
    Ok(())
}

/// Why [`register_belt_casing`] refused a casing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BeltCasingError {
    /// An id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its path),
    /// as `mymod:steel_casing`.
    InvalidId { id: String },
    /// A block or item id is in `create:` or `minecraft:`. This is a limit of this API, which
    /// takes only an addon's own casing block and item; Create and the game do nothing with
    /// other casings on a belt.
    ReservedNamespace { id: String },
    /// Another registered casing has this block or item already.
    Duplicate { id: String },
}

impl std::fmt::Display for BeltCasingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { id } => {
                write!(f, "`{id}`: this API refuses `create:` and `minecraft:` ids")
            }
            Self::Duplicate { id } => write!(f, "`{id}` is registered already"),
        }
    }
}

impl std::error::Error for BeltCasingError {}

/// What a belt cased in an addon's casing is cased with, beside Create's andesite and brass
/// (`BeltBlockEntity.CasingType`): ids, never asset bytes. Built with [`BeltCasing::new`].
///
/// - `item`: the item that cases a belt when used on it, as Create's casing blocks' items do.
/// - `sprite`: the block-atlas sprite drawn where Create's casing models have
///   `create:block/belt/brass_belt_casing`, as the andesite casing swaps it (`BeltModel`).
///   Naming it under a model's `textures` isn't enough: a face of one of your own block models
///   must use it, through its texture key, so the block atlas holds it. Your casing block's
///   model can do it:
///
///   ```json
///   {"parent":"minecraft:block/cube_all","textures":{"all":"mymod:block/steel_belt_casing"}}
///   ```
///
///   `cube_all`'s faces all use the key `#all`, so each face draws the sprite.
/// - `cover_x`, `cover_z`: the model files of the cover over a cased horizontal belt with a
///   block on it, for a belt along x and along z (as `create:block/belt_cover/brass_belt_cover_x`
///   and `_z`). Create loads them as standalone models on the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BeltCasing {
    pub item: &'static str,
    pub sprite: &'static str,
    pub cover_x: &'static str,
    pub cover_z: &'static str,
}

impl BeltCasing {
    /// A casing put on by `item`, drawn with `sprite`, and covered by `cover_x` and `cover_z`.
    pub const fn new(
        item: &'static str,
        sprite: &'static str,
        cover_x: &'static str,
        cover_z: &'static str,
    ) -> Self {
        Self {
            item,
            sprite,
            cover_x,
            cover_z,
        }
    }
}

/// Lets Create's belts be cased in `block` (`mymod:steel_casing`), the casing block of an addon,
/// beside andesite and brass. Call it at registration, on both sides; `r` is the registration
/// the call belongs to, since the client loads the covers at the next resource load.
///
/// Using `casing.item` on a belt cases the clicked segment as Create's casings do
/// (`BeltBlock.useItemOn`): nothing is used up, the block's place sound plays, and a casing the
/// segment had breaks with its block's particles. The wrench takes it off again, giving nothing
/// back, as Create's. The segment's block entity keeps `block`'s id (Create's own keep `andesite`
/// and `brass`) and its clients draw Create's casing models with `casing.sprite`, and the
/// cover over a horizontal segment with a block on it, which stays Create's `Covered` rule.
///
/// The block and the item are checked when a world opens: where the game hasn't one of them,
/// a warning in the game's log says so and nothing is cased in it. A belt saved with a casing no
/// registration names (its mod is gone) keeps that id and is drawn as Create's brass casing
/// model without a cover, as a cased belt with no casing name is (as Java's `BeltModel` draws
/// both). It takes another casing or the wrench as usual, and comes back cased in its own once
/// the casing is registered again.
///
/// ```ignore
/// use create::api::blocks::{BeltCasing, register_belt_casing};
/// register_belt_casing(r, "mymod:steel_casing", BeltCasing::new(
///     "mymod:steel_casing",
///     "mymod:block/steel_belt_casing",
///     "mymod:block/belt_cover/steel_belt_cover_x",
///     "mymod:block/belt_cover/steel_belt_cover_z",
/// ))?;
/// ```
pub fn register_belt_casing(
    r: &mut dyn Registrar,
    block: &str,
    casing: BeltCasing,
) -> Result<(), BeltCasingError> {
    let _ = r;
    let owned = |id: &str| {
        if !super::is_id(id) {
            Err(BeltCasingError::InvalidId { id: id.to_owned() })
        } else if id.starts_with("create:") || id.starts_with("minecraft:") {
            Err(BeltCasingError::ReservedNamespace { id: id.to_owned() })
        } else {
            Ok(())
        }
    };
    owned(block)?;
    owned(casing.item)?;
    for id in [casing.sprite, casing.cover_x, casing.cover_z] {
        if !super::is_id(id) {
            return Err(BeltCasingError::InvalidId { id: id.to_owned() });
        }
    }
    crate::glue::logistics::add_casing(
        block,
        casing.item,
        casing.sprite,
        [casing.cover_x, casing.cover_z],
    )
    .map_err(|crate::glue::logistics::CasingTaken(id)| BeltCasingError::Duplicate { id })
}

/// Why a family registration ([`register_girder`], [`register_bracket`],
/// [`register_rope_pulley`]) was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FamilyError {
    /// An id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its path),
    /// as `mymod:weathered_girder`.
    InvalidId { id: String },
    /// A block or item id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { id: String },
    /// A bracket, encased pole or rope pulley block is registered already, or one call names one
    /// block as both a girder and its encased shaft.
    Duplicate { id: String },
    /// The block already has another role: it acts as one of Create's blocks
    /// ([`acts_as`]), is a kinetic part of its own or a forwarder
    /// ([`register_part`](super::kinetics::register_part)), a belt processing machine
    /// ([`register_belt_processing`](super::processing::register_belt_processing)), an addon
    /// redstone link or spout target, a railway track material, or a girder family, bracket, rope
    /// pulley family or encased
    /// pole of another registration; two roles of one rope pulley registration name the same
    /// block; or the block entity type is Create's own, a kinetic part's, a redstone link's or a
    /// rope pulley family's (for a girder), or one a block acting as one of Create's already uses
    /// (for a rope pulley).
    ConflictingRole { id: String },
    /// Create's blocks are not in this game.
    NoCreate,
}

impl std::fmt::Display for FamilyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { id } => {
                write!(f, "`{id}` is in a namespace Create or the game decides")
            }
            Self::Duplicate { id } => write!(f, "`{id}` is registered already"),
            Self::ConflictingRole { id } => write!(
                f,
                "`{id}` already acts as one of Create's blocks, is a kinetic part, a forwarder, a belt processing machine, an addon redstone link or spout target, a railway track material, or a girder family, bracket, rope pulley family or encased pole, or its block entity type is Create's, a kinetic part's, a redstone link's, a rope pulley family's (for a girder), a track material's (for a girder), or one a block acting as one of Create's already uses (for a rope pulley)"
            ),
            Self::NoCreate => write!(f, "Create's blocks are not in this game"),
        }
    }
}

impl std::error::Error for FamilyError {}

/// A namespaced id outside `create:` and `minecraft:`.
fn owned(id: &str) -> Result<(), FamilyError> {
    if !super::is_id(id) {
        Err(FamilyError::InvalidId { id: id.to_owned() })
    } else if id.starts_with("create:") || id.starts_with("minecraft:") {
        Err(FamilyError::ReservedNamespace { id: id.to_owned() })
    } else {
        Ok(())
    }
}

/// Whether `block` has a role in Create already, by another registration.
fn has_role(block: &str) -> bool {
    crate::glue::states::is_alias_name(block)
        || crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::fluids::spouting::is_registered_id(block)
        || crate::glue::decor::is_registered_bracket(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::logistics::belt_inputs::is_registered_id(block)
}

/// Makes another mod's girder `plain` (`mymod:weathered_girder`) and its girder encased shaft
/// `encased` (`mymod:weathered_girder_encased_shaft`), whose block entity type is `shaft`, a
/// girder family beside Create's metal girder, as blocks subclassing `GirderBlock` and
/// `GirderEncasedShaftBlock` are. Call it at registration, on both sides, after declaring both
/// blocks and `shaft`.
///
/// The girder acts as `create:metal_girder` and the encased shaft as
/// `create:metal_girder_encased_shaft` ([`acts_as`]'s rules: each must have all of Create's
/// properties and take each of their values, checked when a world opens; one that fails acts as
/// nothing and the game's log says why). If either half fails, the whole family is off in that
/// world: no shaft goes into or out of it, no placement helper extends it and the wrench pairs
/// nothing with it. `shaft` gets the parts Create gives its kinetic block entity type, so the
/// encased shaft turns and keeps its kinetic state as Create's.
///
/// Girders of every family join each other under Create's rules: beams, tops and bottoms, a
/// bracket or placard beside them, and support lost (`GirderBlock.updateShape`). What makes one
/// block another stays in the family: Create's shaft used on the girder makes it `encased`, and
/// the wrench on `encased` gives `plain` back and the shaft to the player; the wrench pairs the
/// girder's top or bottom only with a girder of its own family beyond; the girder's item (it has
/// `plain`'s id) placed on the girder extends the line with `plain`. In Java these family rules
/// are the addon's own `GirderPlacementHelper` and wrench behaviour (as Bits n' Bobs brings);
/// Create's own helper and wrench know only `metal_girder` and its encased shaft. The blocks drop
/// what their own loot tables say. Create's metal girder item on a shaft still makes Create's
/// encased shaft (`ShaftBlock.useItemOn`).
///
/// ```ignore
/// let shaft = r
///     .block_entity_type("mymod:weathered_girder_encased_shaft")
///     .blocks(&["mymod:weathered_girder_encased_shaft"])
///     .build();
/// create::api::blocks::register_girder(
///     r,
///     "mymod:weathered_girder",
///     "mymod:weathered_girder_encased_shaft",
///     &shaft,
/// )?;
/// ```
pub fn register_girder(
    r: &mut dyn Registrar,
    plain: &str,
    encased: &str,
    shaft: &BlockEntityTypeKey,
) -> Result<(), FamilyError> {
    owned(plain)?;
    owned(encased)?;
    if plain == encased {
        return Err(FamilyError::Duplicate {
            id: encased.to_owned(),
        });
    }
    for id in [plain, encased] {
        if has_role(id) {
            return Err(FamilyError::ConflictingRole { id: id.to_owned() });
        }
    }
    let Some(own) = crate::glue::kinetics::kind() else {
        return Err(FamilyError::NoCreate);
    };
    if *shaft == own
        || crate::glue::contraptions::ropes::is_pulley_kind(shaft)
        || crate::glue::addon_parts::has_type(shaft)
        || crate::glue::redstone::addon_links::has_type(shaft)
        || crate::glue::trains::bogeys::has_type(shaft)
        || crate::glue::trains::track_materials::has_type(shaft)
        || crate::glue::interaction::addon_settings::has_type(shaft)
        || crate::glue::interaction::addon_filters::has_type(shaft)
    {
        return Err(FamilyError::ConflictingRole {
            id: encased.to_owned(),
        });
    }
    let refused = |e, id: &str| match e {
        crate::glue::states::AliasRefusal::NoCreate => FamilyError::NoCreate,
        crate::glue::states::AliasRefusal::Already(_) => {
            FamilyError::ConflictingRole { id: id.to_owned() }
        }
    };
    crate::glue::states::add_alias_with_options(
        r,
        plain,
        Block::MetalGirder,
        None,
        crate::glue::states::AliasConfig::default(),
    )
    .map_err(|e| refused(e, plain))?;
    crate::glue::states::add_alias_with_options(
        r,
        encased,
        Block::MetalGirderEncasedShaft,
        Some(*shaft),
        crate::glue::states::AliasConfig::default(),
    )
    .map_err(|e| refused(e, encased))?;
    crate::glue::kinetics::attach_to_alias(r, shaft);
    crate::glue::decor::add_girder_family(r, plain, encased);
    Ok(())
}

/// Makes another mod's bracket block `bracket` (`mymod:weathered_bracket`, a `BracketBlock`
/// subclass whose item has the same id) a bracket as Create's metal and wooden ones are. Call it
/// at registration, on both sides, after declaring the block and its item.
///
/// The block needs Create's bracket properties (`facing`, `axis_along_first`, `type`). Its item
/// used on Create's shafts, cogwheels, large cogwheels and fluid pipes, and on blocks acting as
/// them, puts the bracket on as Create's do (`BracketBlockItem.useOn`): with the block's own
/// place sound, giving back a bracket that was there. It goes on no other block. The bracket
/// keeps `bracket`'s id while it is on: saved, carried on a moving structure, drawn by clients
/// as `bracket`'s own model, holding a girder beside it, taken off by the wrench and dropped
/// when its block goes, each time as `bracket`'s own item. A bracket saved by a mod that is gone
/// keeps its id and is drawn as nothing until the mod is back. The item paves no track
/// (`INVALID_FOR_TRACK_PAVING`).
///
/// ```ignore
/// create::api::blocks::register_bracket(r, "mymod:weathered_bracket")?;
/// ```
pub fn register_bracket(r: &mut dyn Registrar, bracket: &str) -> Result<(), FamilyError> {
    owned(bracket)?;
    if crate::glue::decor::is_registered_bracket(bracket) {
        return Err(FamilyError::Duplicate {
            id: bracket.to_owned(),
        });
    }
    if has_role(bracket) {
        return Err(FamilyError::ConflictingRole {
            id: bracket.to_owned(),
        });
    }
    crate::glue::decor::add_bracket(r, bracket).map_err(|crate::glue::decor::BracketTaken| {
        FamilyError::Duplicate {
            id: bracket.to_owned(),
        }
    })
}

/// Registers an addon encased piston extension pole (`mymod:brass_encased_pole`), a sleeve block
/// with six-way `facing` and boolean `empty` properties (`EncasedPistonExtensionPoleBlock`).
///
/// Call on both sides during mod registration (`Hooks::register`), after declaring `block`:
///
/// - When `empty=false` and `facing`'s axis matches a mechanical piston, Create treats the cell
///   as an extension pole in the piston's line, behind or in front of its base, during piston
///   assembly and leaves the sleeve behind with `empty=true` instead of replacing it with air.
/// - When a moving piston pole returns to a cell holding a registered encased pole with
///   `empty=true` on the same axis, Create refills the sleeve in place (`empty=false`) rather than
///   overwriting it. Only the piston's own poles pass an empty aligned sleeve: its head, what it
///   carries and what a gantry or pulley moves stop in front of it. A piston with a sleeve in
///   front goes back until its head meets the sleeve and rests there, `extended`; with the
///   sleeve right behind its head and fully extended it moves neither way.
/// - A structure that takes a piston, its head or a pole of its line takes an aligned sleeve next
///   to it along, empty or not, as it does an extension pole.
/// - Replacing the sleeve with another block while the piston is moving prevents refill without
///   overwriting the replacement block.
/// - Breaking a mechanical piston, its head or an extension pole follows Create's break rules and
///   recognizes registered encased poles as extension poles, empty sleeves included; a piston
///   removed while it moves breaks its line once its structure is back. The rules run from
///   `BlockPart::on_destroyed_by_player`, once the break is allowed, so a cancelled break leaves
///   the line standing.
/// - The block is checked when a world opens: it must declare every `facing` and `empty` state,
///   else it is off in that world (an ordinary block) and the game's log says why.
///
/// Casing the sleeve, refilling it by hand and its drops and model belong to the addon.
pub fn register_encased_pole(r: &mut dyn Registrar, block: &str) -> Result<(), FamilyError> {
    owned(block)?;
    if crate::glue::contraptions::poles::is_registered(block) {
        return Err(FamilyError::Duplicate {
            id: block.to_owned(),
        });
    }
    if has_role(block) {
        return Err(FamilyError::ConflictingRole {
            id: block.to_owned(),
        });
    }
    crate::glue::contraptions::poles::add(r, block).map_err(
        |crate::glue::contraptions::poles::PoleTaken| FamilyError::Duplicate {
            id: block.to_owned(),
        },
    )
}

/// The rope and magnet blocks a rope pulley of another mod hangs instead of Create's
/// `create:rope` and `create:pulley_magnet` (`ChainPulleyBlockEntity`): ids of that mod's
/// blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RopeParts {
    pub rope: &'static str,
    pub magnet: &'static str,
}

/// Makes `pulley` (`mymod:chain_pulley`), whose block entity type is `kind`, a rope pulley that
/// hangs `parts` where Create's hangs its rope and magnet, as a `PulleyBlock` subclass whose
/// `PulleyBlockEntity` subclass scans and puts back its own pair (Bits n' Bobs'
/// `ChainPulleyBlockEntity`). Call it at registration, on both sides, after declaring the three
/// blocks and `kind`; `kind` must list `pulley`.
///
/// The pulley acts as Create's `create:rope_pulley` ([`acts_as`]: it turns, takes stress, and
/// `kind` gets what Create gives its kinetic block entity type) at Create's speed and range. Its
/// rope is the run of `parts.rope` and `parts.magnet` under it, wet or dry; the first other
/// block ends it, Create's rope or another pulley's included, and is where the structure starts,
/// moved or refused by the movement rules as any block. Where it stops it puts back
/// `parts.magnet` at the end and `parts.rope` above it, waterlogged in water, breaking what is
/// there as Create's does. A running pulley's save names `pulley`, so the pair it puts back is
/// its own; where no registration names it any more (its mod is gone), it puts back no rope,
/// never Create's. While it runs, clients draw `parts`' block models down to the structure.
///
/// Registering also says that `parts` are Java's `PulleyBlock.RopeBlock` and `MagnetBlock` and
/// `pulley` a `PulleyBlock`: where the pulley or one block of the rope goes, the rest of the rope
/// breaks with its drops (`PulleyBlock.onRemove`, `RopeBlockBase.onRemove`). Your blocks need no
/// hook for it. As in Java it goes by the kind of block, not the pulley: a rope joined to another
/// pulley's breaks with it.
///
/// All three roles are claimed together or not at all. The three blocks are checked when a world
/// opens: `pulley` must have `axis` of `x` and `z`, as [`acts_as`] checks; `parts.rope` and
/// `parts.magnet` must be blocks of the game whose `waterlogged` takes `true` and `false`.
/// A pulley whose pair fails lifts nothing, and the game's log says why.
///
/// `kind` may not be Create's kinetic block entity type, a type already used by a block acting
/// as one of Create's (an [`acts_as`] block, a girder family's encased shaft or another rope
/// pulley family), a kinetic part's, or an addon Redstone Link's.
///
/// ```ignore
/// let kind = r.block_entity_type("mymod:chain_pulley").blocks(&["mymod:chain_pulley"]).build();
/// create::api::blocks::register_rope_pulley(r, "mymod:chain_pulley", &kind, RopeParts {
///     rope: "mymod:chain_rope",
///     magnet: "mymod:chain_pulley_magnet",
/// })?;
/// ```
pub fn register_rope_pulley(
    r: &mut dyn Registrar,
    pulley: &str,
    kind: &BlockEntityTypeKey,
    parts: RopeParts,
) -> Result<(), FamilyError> {
    use crate::glue::contraptions::ropes::{self, Refusal};
    for id in [pulley, parts.rope, parts.magnet] {
        owned(id)?;
    }
    let refused = |r: Refusal| match r {
        Refusal::Duplicate(id) => FamilyError::Duplicate { id },
        Refusal::Conflict(id) => FamilyError::ConflictingRole { id },
    };
    ropes::check(pulley, parts.rope, parts.magnet).map_err(refused)?;
    // No block of the family may already have another role.
    for id in [pulley, parts.rope, parts.magnet] {
        if has_role(id) {
            return Err(FamilyError::ConflictingRole { id: id.to_owned() });
        }
    }
    let Some(own) = crate::glue::kinetics::kind() else {
        return Err(FamilyError::NoCreate);
    };
    if *kind == own
        || crate::glue::kinetics::is_kind(Some(*kind))
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::trains::bogeys::has_type(kind)
        || crate::glue::trains::track_materials::has_type(kind)
        || crate::glue::interaction::addon_settings::has_type(kind)
        || crate::glue::interaction::addon_filters::has_type(kind)
    {
        return Err(FamilyError::ConflictingRole {
            id: pulley.to_owned(),
        });
    }
    crate::glue::states::add_alias_with_options(
        r,
        pulley,
        Block::RopePulley,
        Some(*kind),
        crate::glue::states::AliasConfig::default(),
    )
    .map_err(|e| match e {
        crate::glue::states::AliasRefusal::NoCreate => FamilyError::NoCreate,
        crate::glue::states::AliasRefusal::Already(_) => FamilyError::ConflictingRole {
            id: pulley.to_owned(),
        },
    })?;
    // Checked above, with nothing registered between: the family can't be refused now.
    ropes::add(pulley, *kind, parts.rope, parts.magnet).map_err(refused)?;
    crate::glue::kinetics::attach_to_alias(r, kind);
    Ok(())
}
