//! Mechanical arm interaction points (`ArmInteractionPointType`, `ArmInteractionPoint`).

use crate::glue::addon_calls::Role;
use crate::platform::{BlockState, ItemStack, LevelRef, ServerHost};
use std::sync::RwLock;

/// Server access for `extract` and `insert`. Only a commit may change the inventory.
pub enum Transfer<'a> {
    Simulate(&'a dyn ServerHost),
    Commit(&'a mut dyn ServerHost),
}

impl Transfer<'_> {
    /// Read the same server in either mode.
    pub fn host(&self) -> &dyn ServerHost {
        match self {
            Self::Simulate(host) => *host,
            Self::Commit(host) => &**host,
        }
    }
}

/// The point being visited by the arm (`ArmInteractionPoint.level`, `pos`).
#[derive(Clone, Copy)]
pub struct Point {
    pub level: LevelRef,
    pub pos: [i32; 3],
}

/// `getSlotCount` and `extract`: expose only the slots the arm may take from. Built with
/// [`Input::new`] and given to [`InteractionPoint::with_input`].
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct Input {
    pub slots: fn(&dyn ServerHost, Point) -> u16,
    /// Return at most `amount` items from the zero-based slot, or `None` for no transfer.
    pub extract: fn(Transfer<'_>, Point, u16, u8) -> Option<ItemStack>,
}

impl Input {
    /// An input of `slots` logical slots that `extract` takes from.
    pub const fn new(
        slots: fn(&dyn ServerHost, Point) -> u16,
        extract: fn(Transfer<'_>, Point, u16, u8) -> Option<ItemStack>,
    ) -> Self {
        Self { slots, extract }
    }
}

/// `ArmInteractionPointType` for one block. Callbacks run without a registry lock. Built with
/// [`InteractionPoint::new`] and the `with_` methods.
///
/// ```
/// use create::api::arms::{Input, InteractionPoint};
/// // An output-only point the claw approaches from the top face.
/// let point = InteractionPoint::new(|_, _| true, |_, _, stack| Some(stack)).with_top_face();
/// assert!(point.input.is_none() && point.top_face);
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct InteractionPoint {
    /// `canCreatePoint`, called on both sides. Use only the state and its properties.
    pub can_create: fn(BlockState, &[(&str, &str)]) -> bool,
    /// `None` for a `DepositOnlyArmInteractionPoint`.
    pub input: Option<Input>,
    /// `insert`: return the remainder, unchanged on refusal, `None` if all fit. On simulate,
    /// a remainder of the same item reports the unaccepted portion, and a different item
    /// counts as the whole stack accepted (`getDistributableAmount`). A commit may return a
    /// replacement stack (for example a container item), which replaces what the arm holds.
    pub insert: fn(Transfer<'_>, Point, ItemStack) -> Option<ItemStack>,
    /// Whether the claw approaches the block's top face (`TopFaceArmInteractionPoint`) rather
    /// than its centre (`ArmInteractionPoint.getInteractionPositionVector`). Off by default.
    pub top_face: bool,
}

impl InteractionPoint {
    /// An output-only point (`DepositOnlyArmInteractionPoint`) for the states `can_create`
    /// accepts, delivering through `insert`, with the claw aimed at the block's centre.
    pub const fn new(
        can_create: fn(BlockState, &[(&str, &str)]) -> bool,
        insert: fn(Transfer<'_>, Point, ItemStack) -> Option<ItemStack>,
    ) -> Self {
        Self {
            can_create,
            input: None,
            insert,
            top_face: false,
        }
    }

    /// Also an input, taking from `input`.
    pub const fn with_input(self, input: Input) -> Self {
        Self {
            input: Some(input),
            ..self
        }
    }

    /// With the claw aimed at the centre of the block's top face (`TopFaceArmInteractionPoint`).
    pub const fn with_top_face(self) -> Self {
        Self {
            top_face: true,
            ..self
        }
    }
}

static POINTS: RwLock<Vec<(&'static str, InteractionPoint)>> = RwLock::new(Vec::new());

/// Why [`register_point`] refused an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterPointError {
    InvalidId,
    ReservedNamespace,
}

impl std::fmt::Display for RegisterPointError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidId => "expected a namespaced block id",
            Self::ReservedNamespace => "cannot register a Create or Minecraft block",
        })
    }
}

impl std::error::Error for RegisterPointError {}

/// Register on both sides during mod registration (`ARM_INTERACTION_POINT_TYPE`). The
/// namespaced addon block id is also the saved type id. A later registration replaces it.
pub fn register_point(
    block: &'static str,
    point: InteractionPoint,
) -> Result<(), RegisterPointError> {
    super::kinetics::claimable(block).map_err(|error| match error {
        super::kinetics::RegisterPartError::ReservedNamespace { .. } => {
            RegisterPointError::ReservedNamespace
        }
        _ => RegisterPointError::InvalidId,
    })?;
    let mut points = POINTS.write().unwrap_or_else(|error| error.into_inner());
    points.retain(|(id, _)| *id != block);
    points.push((block, point));
    Role::ArmPoint.registered(block);
    Ok(())
}

pub(crate) fn reset() {
    POINTS
        .write()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
}

pub(crate) fn registered(block: &str) -> Option<(&'static str, InteractionPoint)> {
    POINTS
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .find(|(id, _)| *id == block)
        .copied()
}
