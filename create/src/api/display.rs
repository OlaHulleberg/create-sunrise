//! Addon display link targets (`DisplayTarget`) and sources (`DisplaySource`).
//!
//! Call [`register_target`] and [`register_source`] during mod registration (`Hooks::register`) on
//! the server (or on both sides). A block may register several sources; each source's `id` names
//! it in saved link data, and the link screen shows its name in the player's language
//! (`<namespace>.display_source.<path>`), else its `label`.
//! Call [`notify_source_changed`] when an addon source block's displayed data changes so adjacent
//! Create display links refresh in the level's next tick.

use crate::glue::addon_calls::{Id, Role};
use crate::platform::{BlockState, ClientHost, LevelRef, ServerHost, Text};
use std::sync::RwLock;

/// Why [`register_target`] or [`register_source`] refused an id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisplayError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:station_board`.
    InvalidId { id: String },
    /// The id is in a namespace whose blocks or sources Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { id: String },
    /// The source's [`SourceModes`] have no options or more than [`MAX_MODES`], or a width of 0
    /// or more than [`MAX_MODES_WIDTH`].
    InvalidModes { id: String },
}

impl std::fmt::Display for DisplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { id } => write!(
                f,
                "`{id}` is in a namespace another mod can't register display targets or sources in"
            ),
            Self::InvalidModes { id } => write!(
                f,
                "`{id}` needs 1 to {MAX_MODES} modes in an input 1 to {MAX_MODES_WIDTH} wide"
            ),
        }
    }
}

impl std::error::Error for DisplayError {}

fn validate(id: &str) -> Result<(), DisplayError> {
    if !super::is_id(id) {
        return Err(DisplayError::InvalidId { id: id.to_owned() });
    }
    if id.starts_with("create:") || id.starts_with("minecraft:") {
        return Err(DisplayError::ReservedNamespace { id: id.to_owned() });
    }
    Ok(())
}

/// Largest row count an addon display target's stats are clamped to, and the most lines taken
/// from an addon source.
pub const MAX_ROWS: i32 = 256;
/// Largest column count an addon display target's stats are clamped to, and the most characters
/// taken from a line of an addon source.
pub const MAX_COLUMNS: i32 = 1024;

/// Dimensions of a display target (`DisplayTargetStats`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DisplayStats {
    /// Maximum number of rows the target accepts (clamped to `1..=MAX_ROWS`).
    pub rows: i32,
    /// Maximum characters per row (clamped to `1..=MAX_COLUMNS`).
    pub columns: i32,
}

impl DisplayStats {
    /// Creates a target size of `rows` lines by `columns` characters.
    pub const fn new(rows: i32, columns: i32) -> Self {
        Self { rows, columns }
    }
}

/// Context passed when Create queries an addon display target's stats (`DisplayTarget.provideStats`).
#[non_exhaustive]
pub struct TargetQuery<'a> {
    pub host: &'a dyn ServerHost,
    pub level: LevelRef,
    /// Position of the target block.
    pub pos: [i32; 3],
    /// Position of the display link asking for the target's size.
    pub link: [i32; 3],
    pub state: BlockState,
}

/// Context passed when Create writes lines to an addon display target
/// (`DisplayTarget.acceptText`).
#[non_exhaustive]
pub struct TargetText<'a> {
    /// The server, to store the lines on the target or its block entity.
    pub host: &'a mut dyn ServerHost,
    /// The level containing the target and link.
    pub level: LevelRef,
    /// Position of the target block.
    pub pos: [i32; 3],
    /// Position of the display link writing the lines.
    pub link: [i32; 3],
    /// First line being written (`0` unless configured otherwise). This can be negative or past
    /// the target's rows: check or clamp it before indexing rows.
    pub line: i32,
    /// Formatted plain-text lines starting at `line`.
    pub text: &'a [String],
}

impl TargetText<'_> {
    /// Keeps `line` of the block at `on` for this link (`DisplayTarget.reserve`): other links ask
    /// with [`is_reserved`](Self::is_reserved) and leave it alone while this one stands. Line 0 is
    /// never kept. `on` is the block that holds the lines: [`pos`](Self::pos), or the controller of
    /// a target of several blocks.
    pub fn reserve(&self, on: [i32; 3], line: i32) {
        crate::glue::display::reserve_addon_line(self.level, on, line, self.link);
    }

    /// Whether another link that still stands [keeps](Self::reserve) `line` of the block at `on`
    /// (`DisplayTarget.isReserved`). Create's own targets reserve the first line they write and
    /// stop at a later one that is reserved. As in Java, asking about a line this link keeps itself
    /// gives that line up, so don't ask about the one just reserved.
    pub fn is_reserved(&self, on: [i32; 3], line: i32) -> bool {
        crate::glue::display::line_reserved(&*self.host, self.level, on, line, self.link)
    }
}

/// The box a display link item outlines round a target (`AABB`), in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TargetBounds {
    /// Its lowest corner.
    pub min: [f64; 3],
    /// Its highest corner.
    pub max: [f64; 3],
}

impl TargetBounds {
    /// The box between two opposite corners, in any order.
    pub fn new(a: [f64; 3], b: [f64; 3]) -> Self {
        // `f64::min` would drop a NaN.
        let sorted = |i: usize| {
            if a[i] > b[i] {
                (b[i], a[i])
            } else {
                (a[i], b[i])
            }
        };
        Self {
            min: std::array::from_fn(|i| sorted(i).0),
            max: std::array::from_fn(|i| sorted(i).1),
        }
    }
}

/// The box to outline for the target at a place, none for that of the block's own shape
/// (`DisplayTarget.getMultiblockBounds`).
pub type TargetBoundsFn = fn(&dyn ClientHost, [i32; 3]) -> Option<TargetBounds>;

/// What the link's screen calls a line of the target, counted from 0
/// (`DisplayTarget.getLineOptionText`). Asked on the client, in whose language a
/// [`Text::translate`] is shown.
pub type LineNameFn = fn(i32) -> Text;

/// An addon display target (`DisplayTarget`).
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct DisplayTarget {
    /// Returns the target's row/column capacity (`DisplayTarget.provideStats`).
    pub stats: fn(&TargetQuery<'_>) -> DisplayStats,
    /// Receives formatted plain-text lines starting at `line` (`DisplayTarget.acceptText`).
    pub accept_text: fn(&mut TargetText<'_>),
    /// The box a client outlines for a link item that selected this block; without one, that of
    /// the block's own shape.
    pub bounds: Option<TargetBoundsFn>,
    /// The names of its lines in the link's screen; without one, "Line 1" and on.
    pub line_name: Option<LineNameFn>,
}

impl DisplayTarget {
    /// Builds a target from its `stats` query and `accept_text` writer.
    pub const fn new(
        stats: fn(&TargetQuery<'_>) -> DisplayStats,
        accept_text: fn(&mut TargetText<'_>),
    ) -> Self {
        Self {
            stats,
            accept_text,
            bounds: None,
            line_name: None,
        }
    }

    /// Gives the box a display link item outlines for the target at a position
    /// (`DisplayTarget.getMultiblockBounds`), for a target of several blocks. It runs on the client
    /// as the item in hand shows the target it selected, until it gives a box, so register the
    /// target there too. None is the block's own shape.
    #[must_use]
    pub const fn with_bounds(mut self, bounds: TargetBoundsFn) -> Self {
        self.bounds = Some(bounds);
        self
    }

    /// Names the target's lines in the link's screen (`DisplayTarget.getLineOptionText`), as Create
    /// names a lectern's "Page 1". It runs on the client, so register the target there too.
    #[must_use]
    pub const fn with_line_name(mut self, name: LineNameFn) -> Self {
        self.line_name = Some(name);
        self
    }
}

/// Context passed when Create reads an addon display source (`DisplaySource.provideText`).
#[non_exhaustive]
pub struct SourceQuery<'a> {
    pub host: &'a dyn ServerHost,
    pub level: LevelRef,
    /// Position of the source block.
    pub pos: [i32; 3],
    /// Position of the display link reading the source.
    pub link: [i32; 3],
    pub state: BlockState,
    /// Capacity of the display target receiving the lines.
    pub stats: DisplayStats,
    /// The option chosen in the link's screen, by its index in the source's [`SourceModes`]
    /// (`sourceConfig`'s `Mode`): 0 until one is, and without modes.
    pub mode: usize,
    /// The label typed in the link's screen, blank for a source without one
    /// ([`DisplaySource::with_label`]). Create writes it before the line.
    pub label: &'a str,
    pub(crate) target: create_engine::display::Target,
}

impl SourceQuery<'_> {
    /// `PercentOrProgressBarDisplaySource`'s bar, filled to `progress` (clamped to 0 to 1): as
    /// long as the target has columns beside the label, at most 128, and shorter on signs and
    /// display boards, whose bar characters are wider. Empty, as no line, without room for it.
    /// The source has it on boards' wide flaps while its [`DisplaySource::with_progress_bar`]
    /// says so.
    pub fn progress_bar(&self, progress: f32) -> Vec<String> {
        let stats = create_engine::display::Stats {
            rows: self.stats.rows,
            columns: self.stats.columns,
        };
        create_engine::display::progress_bar(self.label, progress, self.target, stats)
            .into_iter()
            .collect()
    }
}

/// Most options a source's [`SourceModes`] may have.
pub const MAX_MODES: usize = 64;
/// Widest input of a source's [`SourceModes`], which fills the screen's row.
pub const MAX_MODES_WIDTH: u8 = 137;

/// The input a link's screen shows on its second row for a source
/// (`initConfigurationWidgets`' `addSelectionScrollInput`), its choice kept as the link's `Mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceModes {
    /// The title of the input's tooltip (`titled`).
    pub title: &'static str,
    /// The options (`forOptions`), the first chosen until a player picks another.
    pub options: &'static [&'static str],
    /// The input's width, 120 unless set.
    pub width: u8,
}

impl SourceModes {
    /// An input titled `title` with `options`. Each is a translation key of the client's, or the
    /// text itself.
    pub const fn new(title: &'static str, options: &'static [&'static str]) -> Self {
        Self {
            title,
            options,
            width: 120,
        }
    }

    /// Sets the input's width, 1 to [`MAX_MODES_WIDTH`].
    #[must_use]
    pub const fn with_width(mut self, width: u8) -> Self {
        self.width = width;
        self
    }
}

/// What of `SingleLineDisplaySource` and its subclasses a source is.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SingleLine {
    pub labels: bool,
    pub number: bool,
    pub bar: Option<fn(&SourceQuery<'_>) -> bool>,
}

/// An addon display source (`DisplaySource`).
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct DisplaySource {
    /// Namespaced id of this source (outside `create:` and `minecraft:`).
    pub id: &'static str,
    /// The source's title in the display link screen for a player whose language has no
    /// `<namespace>.display_source.<path>` (`DisplaySource.getName`).
    pub label: &'static str,
    /// Produces the lines of text for the display target (`DisplaySource.provideText`): the first
    /// [`MAX_ROWS`] lines and [`MAX_COLUMNS`] characters of each are shown.
    pub provide_text: fn(&SourceQuery<'_>) -> Vec<String>,
    /// The options of the link screen's second row, if any.
    pub modes: Option<SourceModes>,
    /// None: a source of several lines.
    pub(crate) single: Option<SingleLine>,
}

impl DisplaySource {
    /// Builds a source with namespaced `id`, display `label`, and `provide_text` callback.
    pub const fn new(
        id: &'static str,
        label: &'static str,
        provide_text: fn(&SourceQuery<'_>) -> Vec<String>,
    ) -> Self {
        Self {
            id,
            label,
            provide_text,
            modes: None,
            single: None,
        }
    }

    /// Gives the source an input of modes in the link's screen, answered by
    /// [`SourceQuery::mode`].
    #[must_use]
    pub const fn with_modes(mut self, modes: SourceModes) -> Self {
        self.modes = Some(modes);
        self
    }

    /// Makes the source a `SingleLineDisplaySource`: the first line it gives is all it shows (none
    /// is an empty line), and a display board's lines below stay as they are instead of being
    /// cleared.
    #[must_use]
    pub const fn single_line(mut self) -> Self {
        self.single = Some(self.line());
        self
    }

    /// Makes the source a [single line](Self::single_line) with a text box for a label in the
    /// link's screen (`allowsLabeling`), which Create writes before the line and in a section of
    /// its own on a display board.
    #[must_use]
    pub const fn with_label(mut self) -> Self {
        let mut line = self.line();
        line.labels = true;
        self.single = Some(line);
        self
    }

    /// Makes the source a [single line](Self::single_line) whose flaps on a display board turn
    /// through digits (`NumericSingleLineDisplaySource`).
    #[must_use]
    pub const fn numeric(mut self) -> Self {
        let mut line = self.line();
        line.number = true;
        self.single = Some(line);
        self
    }

    /// Makes the source a [numeric](Self::numeric) line that is a progress bar while `active`
    /// says so (`PercentOrProgressBarDisplaySource.progressBarActive`): a display board shows it
    /// on wide flaps. Give the bar with [`SourceQuery::progress_bar`].
    #[must_use]
    pub const fn with_progress_bar(mut self, active: fn(&SourceQuery<'_>) -> bool) -> Self {
        let mut line = self.line();
        line.number = true;
        line.bar = Some(active);
        self.single = Some(line);
        self
    }

    const fn line(&self) -> SingleLine {
        match self.single {
            Some(line) => line,
            None => SingleLine {
                labels: false,
                number: false,
                bar: None,
            },
        }
    }

    /// `allowsLabeling`.
    pub(crate) fn labels(&self) -> bool {
        self.single.is_some_and(|line| line.labels)
    }
}

static TARGETS: RwLock<Vec<(String, DisplayTarget)>> = RwLock::new(Vec::new());
static SOURCES: RwLock<Vec<(String, DisplaySource)>> = RwLock::new(Vec::new());

/// Registers `block` (`mymod:station_board`) as a display link target (`DisplayTarget`).
///
/// Re-registering the same `block` replaces its target callbacks. Blocks in `create:` or
/// `minecraft:`, or malformed ids, are refused.
pub fn register_target(block: &str, target: DisplayTarget) -> Result<(), DisplayError> {
    validate(block)?;
    let mut list = TARGETS.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((block.to_owned(), target));
    Role::DisplayTarget.registered(block);
    Ok(())
}

/// Registers `source` as a display link source for `block` (`mymod:trading_depot`).
///
/// A block may have several sources, one for each distinct `source.id`, in registration order.
/// Re-registering the same `block` and `source.id` replaces that source. Block and source ids in
/// `create:` or `minecraft:`, malformed ids and [modes](SourceModes) without options are refused.
pub fn register_source(block: &str, source: DisplaySource) -> Result<(), DisplayError> {
    validate(block)?;
    validate(source.id)?;
    if source.modes.is_some_and(|m| {
        !(1..=MAX_MODES).contains(&m.options.len()) || !(1..=MAX_MODES_WIDTH).contains(&m.width)
    }) {
        return Err(DisplayError::InvalidModes {
            id: source.id.to_owned(),
        });
    }
    let mut list = SOURCES.write().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = list
        .iter_mut()
        .find(|(id, s)| id == block && s.id == source.id)
    {
        entry.1 = source;
    } else {
        list.push((block.to_owned(), source));
    }
    Role::DisplaySource.registered(Id::on(source.id, block));
    Ok(())
}

/// Notifies any Create display links attached to `pos` in `level` to refresh on the next tick
/// (`DisplayLinkBlock.notifyGatherers`). It may be called from any server hook, also one that runs
/// while Create changes a block.
pub fn notify_source_changed(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    crate::glue::display::notify_addon_source(host, level, pos);
}

pub(crate) fn target_of(block: &str) -> Option<DisplayTarget> {
    TARGETS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == block && !Role::DisplayTarget.dropped(block))
        .map(|(_, t)| *t)
}

/// Every source registered for `block` that is not dropped, in registration order.
pub(crate) fn sources_of(block: &str) -> Vec<DisplaySource> {
    SOURCES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(id, s)| id == block && !Role::DisplaySource.dropped(Id::on(s.id, block)))
        .map(|(_, s)| *s)
        .collect()
}

/// The source registered for `block` under `source_id`.
pub(crate) fn source_for(block: &str, source_id: &str) -> Option<DisplaySource> {
    SOURCES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, s)| id == block && s.id == source_id)
        .map(|(_, s)| *s)
}

/// Whether `source_id` is a registered addon source id on any block (for saved link data).
pub(crate) fn is_source_id(source_id: &str) -> bool {
    SOURCES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|(_, s)| s.id == source_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(_: &TargetQuery<'_>) -> DisplayStats {
        DisplayStats::new(4, 32)
    }

    fn accept(_: &mut TargetText<'_>) {}

    fn provide(_: &SourceQuery<'_>) -> Vec<String> {
        vec!["OK".into()]
    }

    #[test]
    fn registration_validates_ids_and_reserved_namespaces() {
        let target = DisplayTarget::new(stats, accept);
        let source = DisplaySource::new("mymod:status", "Status", provide);

        assert_eq!(
            register_target("bad", target),
            Err(DisplayError::InvalidId { id: "bad".into() })
        );
        assert_eq!(
            register_target("create:display_board", target),
            Err(DisplayError::ReservedNamespace {
                id: "create:display_board".into()
            })
        );
        assert_eq!(
            register_source("minecraft:sign", source),
            Err(DisplayError::ReservedNamespace {
                id: "minecraft:sign".into()
            })
        );
        assert_eq!(
            register_source(
                "mymod:meter",
                DisplaySource::new("create:bad", "Bad", provide)
            ),
            Err(DisplayError::ReservedNamespace {
                id: "create:bad".into()
            })
        );
        assert_eq!(
            register_source("mymod:meter", DisplaySource::new("Bad", "Bad", provide)),
            Err(DisplayError::InvalidId { id: "Bad".into() })
        );
        let refused = |modes| register_source("mymod:meter", source.with_modes(modes));
        let one = SourceModes::new("Mode", &["One"]);
        for bad in [
            SourceModes::new("Mode", &[]),
            SourceModes::new("Mode", &["One"; MAX_MODES + 1]),
            one.with_width(0),
            one.with_width(MAX_MODES_WIDTH + 1),
        ] {
            assert_eq!(
                refused(bad),
                Err(DisplayError::InvalidModes {
                    id: "mymod:status".into()
                })
            );
        }
        assert!(sources_of("mymod:meter").is_empty());
        assert_eq!(refused(one.with_width(MAX_MODES_WIDTH)), Ok(()));
        assert_eq!(register_target("mymod:board", target), Ok(()));
        assert_eq!(register_source("mymod:meter", source), Ok(()));
        assert!(target_of("mymod:board").is_some());
        assert_eq!(
            sources_of("mymod:meter")
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            ["mymod:status"]
        );
    }

    #[test]
    fn several_sources_share_a_block_and_an_id_replaces() {
        fn first(_: &SourceQuery<'_>) -> Vec<String> {
            vec!["first".into()]
        }
        fn second(_: &SourceQuery<'_>) -> Vec<String> {
            vec!["second".into()]
        }
        fn replaced(_: &SourceQuery<'_>) -> Vec<String> {
            vec!["replaced".into()]
        }

        let a = DisplaySource::new("mymod:first", "First", first);
        let b = DisplaySource::new("mymod:second", "Second", second);
        let c = DisplaySource::new("mymod:first", "First replaced", replaced);
        assert_eq!(register_source("mymod:depot", a), Ok(()));
        assert_eq!(register_source("mymod:depot", b), Ok(()));
        assert_eq!(
            sources_of("mymod:depot")
                .iter()
                .map(|s| (s.id, s.label))
                .collect::<Vec<_>>(),
            [("mymod:first", "First"), ("mymod:second", "Second")]
        );
        assert_eq!(register_source("mymod:depot", c), Ok(()));
        assert_eq!(
            sources_of("mymod:depot")
                .iter()
                .map(|s| (s.id, s.label))
                .collect::<Vec<_>>(),
            [
                ("mymod:first", "First replaced"),
                ("mymod:second", "Second")
            ]
        );
        assert_eq!(
            source_for("mymod:depot", "mymod:first").map(|s| s.label),
            Some("First replaced")
        );
        assert!(source_for("mymod:other", "mymod:first").is_none());
        assert!(is_source_id("mymod:second"));
        assert!(!is_source_id("mymod:missing"));
    }
}
