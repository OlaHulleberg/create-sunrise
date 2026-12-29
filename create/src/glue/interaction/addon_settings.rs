//! Scroll-value settings widgets of addon blocks (`ScrollValueBehaviour`,
//! `ValueBoxTransform`, `ValueBox`, `ValueSettingsBoard`).
//!
//! A block registered with [`register_scroll_value`] carries a single integer value stored in its
//! block entity's data under [`DATA_KEY`] (`"ScrollValue"`), clamped and snapped to its step. Its
//! value box is drawn, hit-tested and edited through Create's value-box interaction: hovering
//! shows its label and the hold-to-edit tip, holding use opens a one-row board of columns, and a
//! pick or a short click runs the registered callbacks. The value box is a centred side box like
//! `CenteredSideValueBoxTransform`, with a configurable south offset, scale and side predicate.

use super::super::addon_calls::Role;
use super::super::items;
use super::super::server::ServerLevel;
use super::super::states;
use crate::platform::{
    BlockClick, BlockEntityTypeKey, BlockState, ClientHost, Compound, Direction, Hand, Host,
    HostSide, InteractionResult, LevelRef, PlayerRef, Registrar, ServerHost, Tag,
};
use create_engine::board::{Board, Label, Settings};
use create_engine::kinetics::Dir;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// Key stored in the addon block entity's compound data by [`set_value`].
pub const DATA_KEY: &str = "ScrollValue";

/// The most columns a board can have (`(max - min) / step`), as Create's widest board (the
/// creative motor's 256). One row is drawn with at most this many columns; a wider range is
/// refused at registration.
pub const MAX_BOARD_COLUMNS: i32 = 256;

/// Why [`register_scroll_value`] or [`set_value`] refused an operation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettingsError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in
    /// its path), as `mymod:vendor`.
    InvalidId { id: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { id: String },
    /// The block acts as one of Create's (`create::api::blocks::acts_as`), or its block entity
    /// type is Create's kinetic type or the type of a block acting as one of Create's. A pump that
    /// turns by itself (`AliasOptions::with_own_speed`) may have a setting.
    ActsAsCreate { id: String },
    /// The block, or its block entity type, already has another addon role (a kinetic forwarder,
    /// a hinge, a belt processing machine, a Redstone Link, a spouting target, a railway edge
    /// point, a track material, a bogey, a rope pulley part, a pole, a bracket or a girder).
    ConflictingRole { id: String },
    /// `min` is greater than `max`.
    InvalidRange,
    /// `step` is zero or negative.
    InvalidStep,
    /// `default` is outside `min..=max` or not on the step grid from `min`.
    InvalidDefault,
    /// `milestone` is zero or negative.
    InvalidMilestone,
    /// The value box placement's offset has a non-finite coordinate, or its scale is non-finite
    /// or not positive.
    InvalidPlacement,
    /// The range has more than [`MAX_BOARD_COLUMNS`] steps.
    BoardTooLarge,
    /// An option's icon is outside Create's sheet of 16 by 16 icons, or the range isn't one
    /// value for each option.
    InvalidOptions,
    /// The block has no registered scroll value setting.
    NotRegistered,
    /// The block or its block entity is unavailable.
    Unavailable,
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced block id"),
            Self::ReservedNamespace { id } => {
                write!(f, "`{id}` is in a namespace Create or the game decides")
            }
            Self::ActsAsCreate { id } => write!(
                f,
                "`{id}` or its block entity type acts as one of Create's blocks"
            ),
            Self::ConflictingRole { id } => write!(
                f,
                "`{id}` or its block entity type already has another addon role"
            ),
            Self::InvalidRange => write!(f, "scroll value min must be less than or equal to max"),
            Self::InvalidStep => write!(f, "scroll value step must be positive"),
            Self::InvalidDefault => write!(
                f,
                "scroll value default must lie within min..=max on the step grid from min"
            ),
            Self::InvalidMilestone => write!(f, "scroll value milestone must be positive"),
            Self::InvalidPlacement => write!(
                f,
                "scroll value box placement must have finite offsets and a finite positive scale"
            ),
            Self::BoardTooLarge => write!(
                f,
                "scroll value board has more than {MAX_BOARD_COLUMNS} columns"
            ),
            Self::InvalidOptions => write!(
                f,
                "a setting's options need an icon on Create's sheet and one value each"
            ),
            Self::NotRegistered => write!(f, "block has no registered scroll value setting"),
            Self::Unavailable => write!(f, "block entity is unavailable"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// What a scroll value's value box is asked from on either side: its block state, properties,
/// block entity data and clamped value (`ValueSettingsBehaviour.onlyActiveWhen`,
/// `ValueBoxTransform.Sided.isSideActive`).
///
/// On the server `data` is the block entity's saved data and `value` is read from it. A client
/// has only what it was sent: `value` is the value Create last sent it for the block (asked for
/// while the block is looked at or its box is held, whether or not the box is active), else the
/// one in its copy of the data, else the spec's default; `data` is the client's copy, holding only
/// what the block entity's update tag carries. Any other data an [`ActiveFn`] or [`SideFn`] reads
/// must be synced by the addon (`BlockEntityPart::block_entity_update_tag`).
#[non_exhaustive]
pub struct ValueQuery<'a> {
    pub state: BlockState,
    /// The state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's data, empty when unavailable; on a client, its synced copy.
    pub data: &'a Compound,
    /// The current clamped value (the spec's default when none is known).
    pub value: i32,
}

impl<'a> ValueQuery<'a> {
    pub(crate) fn new(
        state: BlockState,
        properties: &'a [(&'a str, &'a str)],
        data: &'a Compound,
        value: i32,
    ) -> Self {
        Self {
            state,
            properties,
            data,
            value,
        }
    }

    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// Whether a registered setting's value box is active (`ValueSettingsBehaviour.isActive`,
/// `onlyActiveWhen`). Answered on both sides from the block state, block entity data and value,
/// as each side knows them ([`ValueQuery`]); the server refuses picks, short clicks and pastes
/// on an inactive box.
pub type ActiveFn = fn(&ValueQuery<'_>) -> bool;

/// Which sides show the value box (`ValueBoxTransform.Sided.isSideActive`).
pub type SideFn = fn(Direction, &ValueQuery<'_>) -> bool;

/// Formatter for the board and the value box text (`ValueSettingsBehaviour.formatValue`). The
/// default is Create's grouped number (`1,000`).
pub type FormatFn = fn(i32) -> String;

/// Context passed to an addon's value-change callback when its value changes
/// (`ScrollValueBehaviour.setValue`'s `whenScrollValueChanged`).
#[non_exhaustive]
pub struct ValueChange<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    old_value: i32,
    new_value: i32,
}

impl<'a> ValueChange<'a> {
    /// The server, read-only.
    pub fn host(&self) -> &dyn ServerHost {
        self.host
    }

    /// The server, to update neighbours, block state or block entity data.
    pub fn host_mut(&mut self) -> &mut dyn ServerHost {
        self.host
    }

    /// The level containing the value's block.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The value before the change.
    pub fn old_value(&self) -> i32 {
        self.old_value
    }

    /// The clamped value written.
    pub fn new_value(&self) -> i32 {
        self.new_value
    }
}

/// How far a side's box lies from where [`ValueBoxPlacement::south_offset`] puts it, in blocks
/// along the world's axes (`ValueBoxTransform.getLocalOffset` overridden, as the creative motor's
/// box, a pixel back from the side it faces).
pub type ShiftFn = fn(Direction, &ValueQuery<'_>) -> [f64; 3];

/// Changes when the registered value changes (`whenScrollValueChanged`). Runs once after the new
/// value is stored, before the block entity is synced.
pub type ChangeFn = fn(&mut ValueChange<'_>);

/// Context passed to an addon's short-interaction callback (`ScrollValueBehaviour.onShortInteract`).
#[non_exhaustive]
pub struct ShortInteract<'a> {
    host: &'a mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    player: PlayerRef,
    value: i32,
    wrench: bool,
}

impl<'a> ShortInteract<'a> {
    /// The server, read-only.
    pub fn host(&self) -> &dyn ServerHost {
        self.host
    }

    /// The server, to update neighbours, block state or block entity data.
    pub fn host_mut(&mut self) -> &mut dyn ServerHost {
        self.host
    }

    /// The level containing the value's block.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The player who clicked the value box.
    pub fn player(&self) -> PlayerRef {
        self.player
    }

    /// The current clamped value.
    pub fn value(&self) -> i32 {
        self.value
    }

    /// Whether the player's main hand holds Create's wrench (or a registered wrench), as the
    /// server sees it.
    pub fn holding_wrench(&self) -> bool {
        self.wrench
    }
}

/// Handles a short click on an addon value box (`onShortInteract`); without one, a fake player's
/// click runs the block's own use (`useItemOn`/`useWithoutItem`) and a real short click does
/// nothing.
pub type ShortFn = fn(&mut ShortInteract<'_>);

/// Where a block's value box sits and which sides show it (`CenteredSideValueBoxTransform` with
/// `ValueBoxTransform.Sided`).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct ValueBoxPlacement {
    /// Centre of the value box for the block's south side, in block coordinates `0.0..=1.0`
    /// (`ValueBoxTransform.Sided`'s south offset). Default `[0.5, 0.5, 15.5 / 16.0]`.
    pub south_offset: [f64; 3],
    /// Value box scale (`ValueBoxTransform.getScale`); hit tests match within `scale / 2`.
    /// Default `0.5`.
    pub scale: f32,
    /// Which sides show the box (`ValueBoxTransform.Sided.isSideActive`); `None` shows it on
    /// every side.
    pub side_active: Option<SideFn>,
    /// Moves a side's box (`ValueBoxTransform.getLocalOffset`); `None` leaves it in place. A
    /// shift that isn't finite counts as none.
    pub shift: Option<ShiftFn>,
}

impl Default for ValueBoxPlacement {
    fn default() -> Self {
        Self::centred()
    }
}

impl PartialEq for ValueBoxPlacement {
    fn eq(&self, other: &Self) -> bool {
        self.south_offset == other.south_offset
            && self.scale == other.scale
            && match (self.side_active, other.side_active) {
                (None, None) => true,
                (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
                _ => false,
            }
            && match (self.shift, other.shift) {
                (None, None) => true,
                (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
                _ => false,
            }
    }
}

impl ValueBoxPlacement {
    /// Create's `CenteredSideValueBoxTransform`: `[0.5, 0.5, 15.5 / 16.0]` south, scale `0.5`,
    /// all sides active.
    pub const fn centred() -> Self {
        Self {
            south_offset: [0.5, 0.5, 15.5 / 16.0],
            scale: 0.5,
            side_active: None,
            shift: None,
        }
    }

    /// Sets the centre on the south side, in block coordinates.
    pub fn with_south_offset(mut self, south_offset: [f64; 3]) -> Self {
        self.south_offset = south_offset;
        self
    }

    /// Sets the box scale (`ValueBoxTransform.getScale`).
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Restricts the sides that show the box (`ValueBoxTransform.Sided.isSideActive`).
    pub fn with_side_active(mut self, side_active: SideFn) -> Self {
        self.side_active = Some(side_active);
        self
    }

    /// Moves a side's box from where the south offset puts it
    /// (`ValueBoxTransform.getLocalOffset`).
    pub fn with_shift(mut self, shift: ShiftFn) -> Self {
        self.shift = Some(shift);
        self
    }

    pub(super) fn placement(&self) -> Result<(), SettingsError> {
        if self.south_offset.iter().any(|v| !v.is_finite())
            || !self.scale.is_finite()
            || self.scale <= 0.0
        {
            return Err(SettingsError::InvalidPlacement);
        }
        Ok(())
    }

    pub(super) fn slot(&self, side: Dir, query: &ValueQuery<'_>) -> [f64; 3] {
        let slot = create_engine::board::sided_offset(self.south_offset, side);
        match self
            .shift
            .map(|f| f(Direction::ALL[side as usize], query))
            .filter(|by| by.iter().all(|v| v.is_finite()))
        {
            Some(by) => std::array::from_fn(|i| slot[i] + by[i]),
            None => slot,
        }
    }

    pub(super) fn side_ok(&self, side: Dir, query: &ValueQuery<'_>) -> bool {
        self.side_active
            .is_none_or(|f| f(Direction::ALL[side as usize], query))
    }
}

/// One of the options of a setting made by [`ScrollValueSpec::options`] (`INamedIconOptions`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettingOption {
    /// The name the board shows (`getTranslationKey`): a translation key of the client's, or the
    /// text itself.
    pub name: String,
    /// Column and row of its icon on Create's icon sheet (`getIcon`, `AllIcons`), each below 16.
    /// Not public, so that an option may take its icon from elsewhere one day.
    pub(crate) icon: [u8; 2],
}

impl SettingOption {
    /// An option called `name` with the icon in `column` and `row` of Create's `AllIcons`
    /// (`I_REFRESH` is column 3 of row 1).
    pub fn new(name: impl Into<String>, column: u8, row: u8) -> Self {
        Self {
            name: name.into(),
            icon: [column, row],
        }
    }
}

/// Bounds, step, default, label and interactions of a block's scroll value setting
/// (`ScrollValueBehaviour`).
#[non_exhaustive]
pub struct ScrollValueSpec {
    /// Label shown in the hover tip and as the board title: a translation key of the client's, or
    /// the text itself.
    pub label: String,
    pub min: i32,
    pub max: i32,
    /// The value before one is stored; must lie on the step grid within `min..=max`.
    pub default: i32,
    pub step: i32,
    /// Whether the value is a speed picked as a direction and a magnitude
    /// (`KineticScrollValueBehaviour`), as [`Self::kinetic`] makes it.
    pub kinetic: bool,
    /// Columns between milestones on the board (`ValueSettingsBoard`); default `10`, `32` on a
    /// kinetic board.
    pub milestone: i32,
    /// Whether the box is shown and usable only with a wrench in the main hand
    /// (`onlyVisibleWithWrench`).
    pub requires_wrench: bool,
    pub placement: ValueBoxPlacement,
    /// Text formatter; `None` uses Create's grouped whole numbers.
    pub formatter: Option<FormatFn>,
    /// Activity predicate (`onlyActiveWhen`); `None` is always active.
    pub active: Option<ActiveFn>,
    /// Called when the value changes (`whenScrollValueChanged`).
    pub on_change: Option<ChangeFn>,
    /// Handles a short click (`onShortInteract`).
    pub on_short_interact: Option<ShortFn>,
    /// Key the value is copied under by a clipboard (`getClipboardKey`); default `"Settings"`.
    pub clipboard_key: String,
    /// The options the value picks from, as [`Self::options`] sets them; empty for a number.
    pub options: Vec<SettingOption>,
}

impl std::fmt::Debug for ScrollValueSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollValueSpec")
            .field("label", &self.label)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("default", &self.default)
            .field("step", &self.step)
            .field("kinetic", &self.kinetic)
            .field("milestone", &self.milestone)
            .field("requires_wrench", &self.requires_wrench)
            .field("placement", &self.placement)
            .field("formatter", &self.formatter.map(|f| f as usize))
            .field("active", &self.active.map(|f| f as usize))
            .field("on_change", &self.on_change.map(|f| f as usize))
            .field(
                "on_short_interact",
                &self.on_short_interact.map(|f| f as usize),
            )
            .field("clipboard_key", &self.clipboard_key)
            .field("options", &self.options)
            .finish()
    }
}

impl Clone for ScrollValueSpec {
    fn clone(&self) -> Self {
        Self {
            label: self.label.clone(),
            min: self.min,
            max: self.max,
            default: self.default,
            step: self.step,
            kinetic: self.kinetic,
            milestone: self.milestone,
            requires_wrench: self.requires_wrench,
            placement: self.placement,
            formatter: self.formatter,
            active: self.active,
            on_change: self.on_change,
            on_short_interact: self.on_short_interact,
            clipboard_key: self.clipboard_key.clone(),
            options: self.options.clone(),
        }
    }
}

impl PartialEq for ScrollValueSpec {
    fn eq(&self, other: &Self) -> bool {
        macro_rules! same {
            ($a:expr, $b:expr) => {
                match ($a, $b) {
                    (None, None) => true,
                    (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
                    _ => false,
                }
            };
        }
        self.label == other.label
            && self.min == other.min
            && self.max == other.max
            && self.default == other.default
            && self.step == other.step
            && self.kinetic == other.kinetic
            && self.milestone == other.milestone
            && self.requires_wrench == other.requires_wrench
            && self.placement == other.placement
            && same!(self.formatter, other.formatter)
            && same!(self.active, other.active)
            && same!(self.on_change, other.on_change)
            && same!(self.on_short_interact, other.on_short_interact)
            && self.clipboard_key == other.clipboard_key
            && self.options == other.options
    }
}

impl ScrollValueSpec {
    /// Builds a scroll value specification with inclusive `min..=max`, `default`, and `step`.
    pub fn new(label: impl Into<String>, min: i32, max: i32, default: i32, step: i32) -> Self {
        Self {
            label: label.into(),
            min,
            max,
            default,
            step,
            kinetic: false,
            milestone: 10,
            requires_wrench: false,
            placement: ValueBoxPlacement::default(),
            formatter: None,
            active: None,
            on_change: None,
            on_short_interact: None,
            clipboard_key: "Settings".to_owned(),
            options: Vec::new(),
        }
    }

    /// Builds a speed setting (`KineticScrollValueBehaviour`), as the creative motor's: a signed
    /// value within `min..=max` (`between`) on Create's board of a clockwise row (negative
    /// values) and a counter-clockwise one, 256 columns wide whatever the range, with a milestone
    /// every 32. A pick is never 0, a pick past the range is set to its end, the value box shows
    /// the magnitude and the clipboard key is `"Speed"`, so clipboards copy between it and
    /// Create's own motor.
    pub fn kinetic(label: impl Into<String>, min: i32, max: i32, default: i32) -> Self {
        Self {
            kinetic: true,
            milestone: 32,
            clipboard_key: "Speed".to_owned(),
            ..Self::new(label, min, max, default, 1)
        }
    }

    /// Builds a setting picked from a list (`ScrollOptionBehaviour`), as a mechanical bearing's
    /// movement mode: the value is the option's index, 0 until one is picked (set
    /// [`Self::default`](Self#structfield.default) for another). The board shows the options'
    /// icons and names, and the value box the icon of the one picked.
    ///
    /// `clipboard_key` is what a clipboard copies it under: in Java, the simple name of the
    /// options' enum (`"RotationMode"`), so only settings with the same options share it.
    pub fn options(
        label: impl Into<String>,
        clipboard_key: impl Into<String>,
        options: Vec<SettingOption>,
    ) -> Self {
        let last = i32::try_from(options.len()).unwrap_or(i32::MAX) - 1;
        Self {
            milestone: 1,
            clipboard_key: clipboard_key.into(),
            options,
            ..Self::new(label, 0, last, 0, 1)
        }
    }

    /// Sets the milestone interval (`ValueSettingsBoard`).
    pub fn with_milestone(mut self, milestone: i32) -> Self {
        self.milestone = milestone;
        self
    }

    /// Shows and uses the box only with the wrench in hand (`onlyVisibleWithWrench`,
    /// `requiresWrench`).
    pub fn with_requires_wrench(mut self, requires_wrench: bool) -> Self {
        self.requires_wrench = requires_wrench;
        self
    }

    /// Sets the value box's offset, scale and sides (`ValueBoxTransform`).
    pub fn with_placement(mut self, placement: ValueBoxPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Sets the board and value-box formatter (`formatValue`).
    pub fn with_formatter(mut self, formatter: FormatFn) -> Self {
        self.formatter = Some(formatter);
        self
    }

    /// Sets the activity predicate (`onlyActiveWhen`).
    pub fn with_active(mut self, active: ActiveFn) -> Self {
        self.active = Some(active);
        self
    }

    /// Sets the value-change callback (`whenScrollValueChanged`).
    pub fn with_on_change(mut self, on_change: ChangeFn) -> Self {
        self.on_change = Some(on_change);
        self
    }

    /// Sets the short-click callback (`onShortInteract`).
    pub fn with_on_short_interact(mut self, on_short_interact: ShortFn) -> Self {
        self.on_short_interact = Some(on_short_interact);
        self
    }

    /// Sets the clipboard key (`getClipboardKey`).
    pub fn with_clipboard_key(mut self, key: impl Into<String>) -> Self {
        self.clipboard_key = key.into();
        self
    }

    /// Validates range, step, default bounds, milestone and placement.
    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.min > self.max {
            return Err(SettingsError::InvalidRange);
        }
        if self.step <= 0 {
            return Err(SettingsError::InvalidStep);
        }
        let min = i64::from(self.min);
        let max = i64::from(self.max);
        let step = i64::from(self.step);
        let default = i64::from(self.default);
        if default < min || default > max || (default - min) % step != 0 {
            return Err(SettingsError::InvalidDefault);
        }
        if self.milestone <= 0 {
            return Err(SettingsError::InvalidMilestone);
        }
        self.placement.placement()?;
        if !self.options.is_empty()
            && (self.kinetic
                || (self.min, self.step) != (0, 1)
                || usize::try_from(max + 1) != Ok(self.options.len())
                || self.options.iter().any(|o| o.icon.iter().any(|c| *c >= 16)))
        {
            return Err(SettingsError::InvalidOptions);
        }
        let wide = if self.kinetic {
            if step != 1 {
                return Err(SettingsError::InvalidStep);
            }
            min.abs().max(max.abs())
        } else {
            (max - min) / step
        };
        if wide > i64::from(MAX_BOARD_COLUMNS) {
            return Err(SettingsError::BoardTooLarge);
        }
        Ok(())
    }

    /// The number of board columns (`(max - min) / step`, always 256 on a kinetic board).
    pub fn columns(&self) -> i32 {
        if self.kinetic {
            return MAX_BOARD_COLUMNS;
        }
        let span = i64::from(self.max) - i64::from(self.min);
        (span / i64::from(self.step.max(1))).min(i64::from(MAX_BOARD_COLUMNS)) as i32
    }

    /// Clamps `value` into `min..=max` and snaps downward to the nearest `step` from `min`.
    pub fn clamp(&self, value: i32) -> i32 {
        let min = i64::from(self.min);
        let max = i64::from(self.max);
        let step = i64::from(self.step.max(1));
        let v = i64::from(value).clamp(min, max);
        let snapped = min + ((v - min) / step) * step;
        snapped.clamp(min, max) as i32
    }

    /// Steps `current` by `delta` steps (saturating) and clamps to `min..=max`.
    pub fn step_by(&self, current: i32, delta: i32) -> i32 {
        let min = i64::from(self.min);
        let max = i64::from(self.max);
        let step = i64::from(self.step.max(1));
        let moved = i64::from(current).saturating_add(i64::from(delta).saturating_mul(step));
        let v = moved.clamp(min, max);
        let snapped = min + ((v - min) / step) * step;
        snapped.clamp(min, max) as i32
    }

    /// The board column showing `value` (`getValueSettings`); a kinetic board's is its magnitude.
    pub fn column_of(&self, value: i32) -> i32 {
        if self.kinetic {
            return self.clamp(value).abs();
        }
        let clamped = self.clamp(value);
        ((i64::from(clamped) - i64::from(self.min)) / i64::from(self.step.max(1))) as i32
    }

    /// The value of board column `column`, clamped to the board; on a kinetic board, that of its
    /// counter-clockwise (positive) row.
    pub fn value_at_column(&self, column: i32) -> i32 {
        if self.kinetic {
            return self.picked(Settings {
                row: 1,
                value: column,
            });
        }
        let column = i64::from(column).clamp(0, i64::from(self.columns()));
        let value = i64::from(self.min) + column * i64::from(self.step);
        let clamped = value.clamp(i64::from(self.min), i64::from(self.max)) as i32;
        self.clamp(clamped)
    }

    /// The row and column showing `value` (`getValueSettings`).
    fn settings_of(&self, value: i32) -> Settings {
        if self.kinetic {
            create_engine::board::kinetic_settings(self.clamp(value))
        } else {
            Settings {
                row: 0,
                value: self.column_of(value),
            }
        }
    }

    /// The value a pick sets (`setValueSettings`).
    fn picked(&self, pick: Settings) -> i32 {
        if self.kinetic {
            self.clamp(create_engine::board::kinetic_value(pick, MAX_BOARD_COLUMNS))
        } else {
            self.value_at_column(pick.value)
        }
    }

    /// The value of this setting in a block entity's `data`: the spec's default before one is
    /// stored, and 0, clamped, for one that isn't a number. What a kinetic part's `PartFn` reads
    /// its speed or impact with ([`PartQuery::data`](crate::api::kinetics::PartQuery::data)).
    pub fn value_in(&self, data: &Compound) -> i32 {
        stored_value(data, self)
    }

    /// The formatted text for `value` (`formatValue`); an option's name, whatever the formatter
    /// (`ScrollOptionSettingsFormatter`).
    pub fn format_value(&self, value: i32) -> String {
        if let Some(option) = self.option(value) {
            return option.name.clone();
        }
        match self.formatter {
            Some(f) => f(value),
            None if self.kinetic => value.unsigned_abs().to_string(),
            None => create_engine::board::number(value),
        }
    }

    /// The option `value` picks (`ScrollOptionBehaviour.get`), None for a number.
    pub fn option(&self, value: i32) -> Option<&SettingOption> {
        self.options.get(usize::try_from(self.clamp(value)).ok()?)
    }

    /// Whether the setting is active on this side (`isActive`).
    pub fn is_active(&self, query: &ValueQuery<'_>) -> bool {
        self.active.is_none_or(|f| f(query))
    }
}

/// A registered scroll value setting, shared between lookups.
pub(crate) struct Registered {
    block: String,
    pub(crate) spec: ScrollValueSpec,
    /// The block entity type the block was registered with.
    pub(crate) kind: BlockEntityTypeKey,
    pub(crate) columns: i32,
}

impl Registered {
    /// The board's geometry (`ScrollValueBehaviour.createBoard`). Its title is left empty: the
    /// board draws [`Self::title`], the spec's label, owned here (an engine `Board`'s title is a
    /// `&'static str`, and a label leaked for it would leak again on each re-registration).
    pub(crate) fn board(&self) -> Board {
        if self.spec.kinetic {
            return Board {
                milestone: self.spec.milestone,
                ..create_engine::board::kinetic(Label::Literal(""))
            };
        }
        if !self.spec.options.is_empty() {
            return create_engine::board::options(Label::Literal(""), self.columns + 1);
        }
        create_engine::board::scroll_value_with(
            Label::Literal(""),
            self.columns,
            self.spec.milestone,
        )
    }

    /// The icon of the option `value` picks (`getIconForSelected`): its top left in
    /// `create:gui/icons`.
    pub(crate) fn icon(&self, value: i32) -> Option<[f32; 2]> {
        let option = self.spec.option(value)?;
        Some(option.icon.map(|c| f32::from(c) * 16.0))
    }

    /// The board's title and the hover tip's first line: the spec's label, translated when it is
    /// a key of the client's language.
    pub(crate) fn title(&self, host: &dyn ClientHost) -> String {
        translated(host, self.spec.label.clone())
    }

    /// [`Self::text`], an option's name translated as the title is.
    pub(crate) fn shown(&self, host: &dyn ClientHost, settings: Settings) -> String {
        let text = self.text(settings);
        if self.spec.options.is_empty() {
            return text;
        }
        translated(host, text)
    }

    pub(crate) fn pick(&self, value: i32) -> Settings {
        self.spec.settings_of(value)
    }

    /// The board's text for `settings`: a kinetic board's own (`formatSettings`), whatever the
    /// value box's formatter.
    pub(crate) fn text(&self, settings: Settings) -> String {
        if self.spec.kinetic {
            return create_engine::board::kinetic_text(settings);
        }
        self.format(self.spec.value_at_column(settings.value))
    }

    /// Calls one of the spec's callbacks. The setting is one registration: a panic in any of them
    /// drops it whole.
    fn call<R>(&self, name: &str, callback: impl FnOnce() -> R) -> Option<R> {
        Role::ScrollValue.call(&*self.block, name, callback)
    }

    /// [`ScrollValueSpec::format_value`], Create's own number once the setting is dropped.
    pub(crate) fn format(&self, value: i32) -> String {
        self.call("formatter", || self.spec.format_value(value))
            .unwrap_or_else(|| create_engine::board::number(value))
    }

    fn is_active(&self, query: &ValueQuery<'_>) -> bool {
        self.call("active", || self.spec.is_active(query)) == Some(true)
    }

    fn slot(&self, side: Dir, query: &ValueQuery<'_>) -> Option<[f64; 3]> {
        self.call("shift", || self.spec.placement.slot(side, query))
    }

    fn side_ok(&self, side: Dir, query: &ValueQuery<'_>) -> bool {
        self.call("side_active", || self.spec.placement.side_ok(side, query)) == Some(true)
    }
}

/// What `text` reads in the client's language, or itself when it is no translation key
/// (`Component.translatable`).
fn translated(host: &dyn ClientHost, text: String) -> String {
    host.translate(&text).unwrap_or(text)
}

static SETTINGS: RwLock<Vec<(String, Arc<Registered>)>> = RwLock::new(Vec::new());
static ANY: AtomicBool = AtomicBool::new(false);

fn entry_of(block: &str) -> Option<Arc<Registered>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    SETTINGS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == block)
        .map(|(_, entry)| Arc::clone(entry))
}

/// Whether `block` is registered with a scroll value setting.
pub(crate) fn is_registered_id(block: &str) -> bool {
    entry_of(block).is_some()
}

/// Whether a block registered with a scroll value setting has block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ANY.load(Ordering::Acquire)
        && SETTINGS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|(_, entry)| entry.kind == *kind)
}

fn has_other_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    crate::glue::addon_parts::is_forwarder(block)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::fluids::spouting::is_registered_id(block)
        || has_shared_role(block, kind)
}

/// Whether `block` or its type `kind` has an addon role that needs the block entity to itself, or
/// that takes the block's clicks.
pub(super) fn has_entity_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || has_shared_role(block, kind)
}

fn has_shared_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::hinge::has_type(kind)
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::ropes::is_pulley_kind(kind)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::points::has_type(kind)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::bogeys::has_type(kind)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::trains::track_materials::has_type(kind)
        || crate::glue::decor::is_registered_bracket(block)
}

/// Registers a scroll-value setting widget for `block`, whose block entity type is `kind`
/// (`ScrollValueBehaviour`). Call it from `Hooks::register` on both sides, after declaring the
/// block and `kind`.
///
/// `kind` must list `block` (`r.block_entity_type(..).blocks(&[block])`): the registrar can't
/// check this here. The value lives in the block entity, so a block placed without one, or with
/// a block entity of another type, shows no value box and [`get_value`] and [`set_value`] find
/// nothing there. Several blocks may share one `kind`.
///
/// The block may be a kinetic part too, registered before or after
/// ([`register_part`](crate::api::kinetics::register_part)), as a `KineticBlockEntity` with a
/// scroll value: its part reads the value with [`ScrollValueSpec::value_in`], and its change
/// callback calls [`refresh`](crate::api::kinetics::refresh) (`updateGeneratedRotation`).
///
/// Re-registering `block` replaces its spec and type. Ids in `create:` or `minecraft:`, malformed
/// ids, blocks acting as one of Create's or whose type is Create's kinetic type, and blocks or
/// types with another addon role are refused. A pump that turns by itself
/// ([`with_own_speed`](crate::api::blocks::AliasOptions::with_own_speed)) may have a setting.
pub fn register_scroll_value(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    spec: ScrollValueSpec,
) -> Result<(), SettingsError> {
    // Nothing is attached to `kind`: taking the registrar keeps the call to registration, where
    // the block and its type are declared.
    let _ = r;
    if !crate::api::is_id(block) {
        return Err(SettingsError::InvalidId {
            id: block.to_owned(),
        });
    }
    if block.starts_with("create:") || block.starts_with("minecraft:") {
        return Err(SettingsError::ReservedNamespace {
            id: block.to_owned(),
        });
    }
    spec.validate()?;
    // Create's own pump has no setting that one turning by itself could clash with.
    if !crate::glue::own_speed::is_registered_id(block)
        && (crate::glue::states::is_alias_name(block)
            || crate::glue::kinetics::is_kind(Some(*kind)))
    {
        return Err(SettingsError::ActsAsCreate {
            id: block.to_owned(),
        });
    }
    if has_other_role(block, kind)
        || super::addon_filters::is_registered_id(block)
        || super::addon_filters::has_type(kind)
    {
        return Err(SettingsError::ConflictingRole {
            id: block.to_owned(),
        });
    }
    let entry = Arc::new(Registered {
        block: block.to_owned(),
        columns: spec.columns(),
        spec,
        kind: *kind,
    });
    let mut list = SETTINGS.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((block.to_owned(), entry));
    Role::ScrollValue.registered(block);
    ANY.store(true, Ordering::Release);
    Ok(())
}

/// Returns the registered [`ScrollValueSpec`] for `block`, if any.
pub fn spec_of(block: &str) -> Option<ScrollValueSpec> {
    entry_of(block).map(|entry| entry.spec.clone())
}

pub(in crate::glue) fn numeric_int(tag: &Tag) -> Option<i32> {
    Some(match tag {
        Tag::Byte(n) => i32::from(*n),
        Tag::Short(n) => i32::from(*n),
        Tag::Int(n) => *n,
        Tag::Long(n) => *n as i32,
        Tag::Float(bits) => f32::from_bits(*bits) as i32,
        Tag::Double(bits) => f64::from_bits(*bits) as i32,
        _ => return None,
    })
}

fn stored_value(data: &Compound, spec: &ScrollValueSpec) -> i32 {
    // A client told of a value the block entity here no longer has is told it is gone.
    match crate::glue::kinetics::synced(data, DATA_KEY) {
        Some(tag) => spec.clamp(numeric_int(tag).unwrap_or(0)),
        None => spec.default,
    }
}

fn entry_for_state(host: &dyn Host, state: BlockState) -> Option<(Arc<Registered>, String)> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let text = host.block_state_string(state)?;
    let block = states::split(&text).0;
    let entry = entry_of(block).filter(|_| !Role::ScrollValue.dropped(block))?;
    Some((entry, text))
}

/// The block entity at `pos` that keeps `entry`'s value: one of the type it was registered with.
fn entity_of(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    entry: &Registered,
) -> Option<crate::platform::BlockEntityRef> {
    let entity = host.block_entity(level, pos)?;
    (entity.kind(host) == Some(entry.kind)).then_some(entity)
}

/// Whether the block state `state` is of a block registered with a scroll value setting.
pub(crate) fn is_registered_state(host: &dyn Host, state: BlockState) -> bool {
    entry_for_state(host, state).is_some()
}

/// Reads the clamped integer value for the registered block at `pos` in `level`
/// (returning the spec's `default` when no value has been saved yet). Requires the block entity
/// to exist.
pub fn get_value(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<i32> {
    let state = level.block_state(host, pos)?;
    let (entry, _) = entry_for_state(host, state)?;
    let entity = entity_of(host, level, pos, &entry)?;
    let data = entity.data(host).unwrap_or_default();
    Some(stored_value(&data, &entry.spec))
}

fn write_value(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    entry: &Registered,
    old: i32,
    new: i32,
) -> Result<i32, SettingsError> {
    let new = entry.spec.clamp(new);
    if new == old {
        return Ok(new);
    }
    let entity = entity_of(&*host, level, pos, entry).ok_or(SettingsError::Unavailable)?;
    let mut data = Compound::new();
    data.insert(DATA_KEY.into(), Tag::Int(new));
    entity
        .merge_data_quiet(host, data)
        .map_err(|_| SettingsError::Unavailable)?;
    if let Some(callback) = entry.spec.on_change {
        let mut change = ValueChange {
            host,
            level,
            pos,
            old_value: old,
            new_value: new,
        };
        entry.call("on_change", || callback(&mut change));
    }
    let _ = entity.sync(host);
    Ok(new)
}

/// Writes `value` (clamped and snapped to `step`) into the registered block entity at `pos`
/// and returns the stored value. Runs the change callback when the value differs.
pub fn set_value(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    value: i32,
) -> Result<i32, SettingsError> {
    let state = level
        .block_state(&*host, pos)
        .ok_or(SettingsError::Unavailable)?;
    let (entry, _) = entry_for_state(&*host, state).ok_or(SettingsError::NotRegistered)?;
    let entity = entity_of(&*host, level, pos, &entry).ok_or(SettingsError::Unavailable)?;
    let data = entity.data(&*host).unwrap_or_default();
    let old = stored_value(&data, &entry.spec);
    write_value(host, level, pos, &entry, old, value)
}

/// Whether the hit `local` (None for a fake player's click) lands on the active addon value box
/// on `side` of the block at `pos`.
pub(crate) fn server_box_hit(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    side: Dir,
    wrench: bool,
    local: Option<[f64; 3]>,
) -> bool {
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    let Some((entry, text)) = entry_for_state(host, state) else {
        return false;
    };
    let Some(entity) = entity_of(host, level, pos, &entry) else {
        return false;
    };
    let data = entity.data(host).unwrap_or_default();
    let value = stored_value(&data, &entry.spec);
    let (_, properties) = states::split(&text);
    let query = ValueQuery::new(state, &properties, &data, value);
    if !entry.is_active(&query) {
        return false;
    }
    if entry.spec.requires_wrench && !wrench {
        return false;
    }
    if !entry.side_ok(side, &query) {
        return false;
    }
    let Some(slot) = entry.slot(side, &query) else {
        return false;
    };
    local.is_none_or(|local| {
        create_engine::board::hits_box_scaled(slot, local, entry.spec.placement.scale)
    })
}

/// A value box on the client: its setting, face, slot and scale.
pub(crate) struct ClientBox {
    pub(crate) entry: Arc<Registered>,
    pub(crate) side: Dir,
    pub(crate) slot: [f64; 3],
    pub(crate) scale: f32,
}

fn client_box(host: &dyn ClientHost, pos: [i32; 3], side: Dir, wrench: bool) -> Option<ClientBox> {
    let level = host.level(host.dimension())?;
    let state = level.block_state(host, pos)?;
    let (entry, text) = entry_for_state(host, state)?;
    let entity = entity_of(host, level, pos, &entry)?;
    let data = entity.data(host).unwrap_or_default();
    let value = known_value(host, pos, &data, &entry.spec);
    let (_, properties) = states::split(&text);
    let query = ValueQuery::new(state, &properties, &data, value);
    if !entry.is_active(&query) {
        return None;
    }
    if entry.spec.requires_wrench && !wrench {
        return None;
    }
    if !entry.side_ok(side, &query) {
        return None;
    }
    Some(ClientBox {
        slot: entry.slot(side, &query)?,
        scale: entry.spec.placement.scale,
        entry,
        side,
    })
}

/// The active addon value box under a client's hit on `face` at `point`, if any.
pub(crate) fn client_box_under(
    host: &dyn ClientHost,
    pos: [i32; 3],
    face: [i32; 3],
    point: [f64; 3],
    wrench: bool,
) -> Option<ClientBox> {
    let side = Dir::from_offset(face)?;
    let box_ = client_box(host, pos, side, wrench)?;
    let local = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]));
    create_engine::board::hits_box_scaled(box_.slot, local, box_.scale).then_some(box_)
}

/// The active addon value box on `side` of the block at `pos`, whether or not the crosshair hits
/// it (for drawing its value text).
pub(crate) fn client_box_on_side(
    host: &dyn ClientHost,
    pos: [i32; 3],
    side: Dir,
    wrench: bool,
) -> Option<ClientBox> {
    client_box(host, pos, side, wrench)
}

/// Whether the block at `pos` is a registered addon block with a block entity (for asking the
/// server for its value and for clipboard actions).
pub(crate) fn is_client_value_block(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    entry_for_state(host, state)
        .is_some_and(|(entry, _)| entity_of(host, level, pos, &entry).is_some())
}

/// Whether the block at `pos` on a server has a registered scroll value setting and a block
/// entity.
pub(crate) fn is_server_value_block(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(state) = level.block_state(host, pos) else {
        return false;
    };
    entry_for_state(host, state)
        .is_some_and(|(entry, _)| entity_of(host, level, pos, &entry).is_some())
}

/// `ValueSettingsBehaviour` handling of the addon block at `pos` (`setValueSettings` for `pick`,
/// `onShortInteract` for a `short` click, otherwise the current value `getValueSettings`). None,
/// with nothing written and no callback run, when the block has no setting here or its box is
/// inactive (`ValueSettingsPacket` asks `acceptsValueSettings`). A short click's wrench is the
/// player's main hand as the server sees it, never the client's word.
pub(crate) fn settings_at(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    pick: Option<Settings>,
    short: bool,
) -> Option<i32> {
    let state = lv.block_state(pos)?;
    let (entry, text) = entry_for_state(&*lv.host, state)?;
    let entity = entity_of(&*lv.host, lv.level, pos, &entry)?;
    let data = entity.data(&*lv.host).unwrap_or_default();
    let current = stored_value(&data, &entry.spec);
    let (_, properties) = states::split(&text);
    let query = ValueQuery::new(state, &properties, &data, current);
    if !entry.is_active(&query) {
        return None;
    }
    if let Some(pick) = pick {
        let target = entry.spec.picked(pick);
        // `KineticScrollValueBehaviour` answers any other pick than the one shown.
        let heard = entry.spec.kinetic && pick != entry.pick(current);
        let new = write_value(&mut *lv.host, lv.level, pos, &entry, current, target).ok()?;
        if new != current || heard {
            crate::glue::logistics::amount::feedback_sound(lv, pos);
        }
        return Some(new);
    }
    if short {
        if let Some(callback) = entry.spec.on_short_interact {
            let wrench = items::is_wrench_stack(
                &*lv.host,
                items::held(&*lv.host, player, Hand::Main).as_ref(),
            );
            let mut click = ShortInteract {
                host: &mut *lv.host,
                level: lv.level,
                pos,
                player,
                value: current,
                wrench,
            };
            entry.call("on_short_interact", || callback(&mut click));
            let updated = lv
                .host
                .block_entity(lv.level, pos)
                .and_then(|e| e.data(&*lv.host))
                .map_or(current, |d| stored_value(&d, &entry.spec));
            return Some(updated);
        }
        return Some(current);
    }
    Some(current)
}

/// A fake player's short click on an addon value box (`ScrollValueBehaviour.onShortInteract`): the
/// registered callback when there is one, otherwise the block's own use (`useItemOn`, falling
/// back to `useWithoutItem`).
pub(crate) fn fake_short_interact(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    state: BlockState,
    wrench: bool,
    click: &BlockClick<'_>,
) {
    fake_short_interact_with(lv, player, pos, state, wrench, &mut |host, state| {
        let mut answer = None;
        crate::platform::dispatch_use_item_on(HostSide::Server(host), state, click, &mut answer);
        if (answer.is_none() && click.stack.is_none())
            || answer == Some(InteractionResult::TryWithEmptyHand)
        {
            let mut without = None;
            crate::platform::dispatch_use_without_item(
                HostSide::Server(host),
                state,
                click,
                &mut without,
            );
        }
    });
}

fn fake_short_interact_with(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    state: BlockState,
    wrench: bool,
    block_use: &mut dyn FnMut(&mut dyn ServerHost, BlockState),
) {
    let Some((entry, _)) = entry_for_state(&*lv.host, state) else {
        return;
    };
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let data = entity.data(&*lv.host).unwrap_or_default();
    let current = stored_value(&data, &entry.spec);
    if let Some(callback) = entry.spec.on_short_interact {
        let mut event = ShortInteract {
            host: &mut *lv.host,
            level: lv.level,
            pos,
            player,
            value: current,
            wrench,
        };
        entry.call("on_short_interact", || callback(&mut event));
        return;
    }
    block_use(&mut *lv.host, state);
}

/// The setting and board of the registered addon block at `pos` on the client, when its block
/// entity is there.
pub(crate) fn board_entry(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Arc<Registered>> {
    if !is_client_value_block(host, pos) {
        return None;
    }
    let level = host.level(host.dimension())?;
    let state = level.block_state(host, pos)?;
    entry_for_state(host, state).map(|(entry, _)| entry)
}

/// The value a client knows for the addon block at `pos` whose synced data is `data`: the value
/// Create last sent it for the block (`board::seen`), else the one in its data, else the spec's
/// default. The server sends the value in answer to the client's question whether or not the box
/// is active, so a predicate on [`ValueQuery::value`] sees the stored value once it arrives.
fn known_value(
    host: &dyn ClientHost,
    pos: [i32; 3],
    data: &Compound,
    spec: &ScrollValueSpec,
) -> i32 {
    value_of(super::board::seen(host, pos), data, spec)
}

fn value_of(told: Option<i32>, data: &Compound, spec: &ScrollValueSpec) -> i32 {
    told.map_or_else(|| stored_value(data, spec), |v| spec.clamp(v))
}

/// The value the client has for the registered addon block at `pos` ([`known_value`]).
pub(crate) fn client_value(host: &dyn ClientHost, pos: [i32; 3], entry: &Registered) -> i32 {
    let data = host
        .level(host.dimension())
        .and_then(|l| host.block_entity(l, pos))
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    known_value(host, pos, &data, &entry.spec)
}

/// What the clipboard copies from the registered addon block at `pos`, under its key
/// (`ScrollValueBehaviour.writeToClipboard`): `{Value: <the value>, Row: 0}`. The value itself,
/// not its board column, so it pastes onto any block reading `Value` under the same key (a
/// weighted ejector's stack size under `"Settings"`). A speed is copied as Create's motor copies
/// its own: its magnitude and its direction's row.
pub(crate) fn clipboard_write(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<Compound> {
    let state = lv.block_state(pos)?;
    let (entry, _) = entry_for_state(&*lv.host, state)?;
    let entity = entity_of(&*lv.host, lv.level, pos, &entry)?;
    let data = entity.data(&*lv.host).unwrap_or_default();
    let value = stored_value(&data, &entry.spec);
    let Settings { row, value } = if entry.spec.kinetic {
        entry.pick(value)
    } else {
        Settings { row: 0, value }
    };
    let mut tag = Compound::new();
    tag.insert(
        entry.spec.clipboard_key.as_str().into(),
        Tag::Compound(Compound::from([
            ("Value".into(), Tag::Int(value)),
            ("Row".into(), Tag::Int(row)),
        ])),
    );
    Some(tag)
}

fn int(c: &Compound, key: &str) -> Option<i32> {
    match c.get(&key.into()) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

/// Reads the clipboard's saved setting onto the registered addon block at `pos`
/// (`ScrollValueBehaviour.readFromClipboard`): `Value` is a value, clamped into the spec's range
/// and snapped to its step, set as a pick is (callbacks, sync and feedback sound). Refused on an
/// inactive box.
pub(crate) fn clipboard_read(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    tag: &Compound,
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    let Some((entry, _)) = entry_for_state(&*lv.host, state) else {
        return false;
    };
    let Some(Tag::Compound(saved)) = tag.get(&entry.spec.clipboard_key.as_str().into()) else {
        return false;
    };
    let (Some(value), Some(row)) = (int(saved, "Value"), int(saved, "Row")) else {
        return false;
    };
    let pick = if entry.spec.kinetic {
        Settings { row, value }
    } else {
        entry.pick(entry.spec.clamp(value))
    };
    settings_at(lv, player, pos, Some(pick), false).is_some()
}

/// Whether the clipboard `tag` holds a setting for the registered addon block at `pos` that its
/// server takes ([`clipboard_read`]): none on an inactive box. `told` is the value the server last
/// told the client.
pub(crate) fn clipboard_pastes_at(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    told: Option<i32>,
    tag: &Compound,
) -> bool {
    let entry = level
        .block_state(host, pos)
        .and_then(|state| Some((state, entry_for_state(host, state)?)));
    let Some((state, (entry, text))) = entry else {
        return false;
    };
    let holds = tag
        .get(&entry.spec.clipboard_key.as_str().into())
        .is_some_and(|tag| {
            matches!(tag, Tag::Compound(c) if int(c, "Value").is_some() && int(c, "Row").is_some())
        });
    let Some(entity) = entity_of(host, level, pos, &entry).filter(|_| holds) else {
        return false;
    };
    let data = entity.data(host).unwrap_or_default();
    let (_, properties) = states::split(&text);
    let value = value_of(told, &data, &entry.spec);
    entry.is_active(&ValueQuery::new(state, &properties, &data, value))
}

#[cfg(test)]
mod tests;
