//! Other mods' bogey blocks and styles (`create::api::trains::bogeys`): what is registered, how a
//! block resolves to a size and geometry, and what a placed one standing on a station's assembly
//! track selects (`AbstractBogeyBlock`, `BogeyStyle`, `AbstractBogeyBlockEntity.getStyle`).
//!
//! A block resolves once its default style is registered and names it under one size, no style
//! names it under another, and every block of its default style resolves that far too. A style is
//! valid when each of its blocks resolves under the size it names it. The style a placed bogey's
//! block entity names in `BogeyData` (`BogeyStyle`, else a top-level `BogeyStyle`, else its
//! default style) selects the block drawn for it; the placed block is what its carriage carries
//! and what lands. A style that isn't registered is kept as it is and draws the placed block,
//! where Create would fall back to the default style (`getStyle`). What can't resolve is no
//! bogey: the station refuses to assemble over it, saying it can't move the block, with one line
//! in the log for each reason.

use crate::api::trains::bogeys::{
    BOGEY_DATA_KEY, BOGEY_STYLE_KEY, BogeyRender, BogeyRenderFn, Geometry, MAX_SPACING,
    RegisterError, Size, Style, TrackTypes,
};
use crate::glue::addon_calls::{Id, Role};
use crate::platform::{
    BlockEntityDrawContext, BlockEntityTypeKey, BlockState, Compound, Host, ParticleOptions,
    Registrar, Tag, Text,
};
use create_engine::track::track_type;
use create_engine::trains::{
    AddonBogey, Bogey, BogeyLook, BogeySize, RunsOn, STANDARD_STYLE, next_style as style_after,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// A registered bogey block (`mymod:wide_bogey`), its block entity type and geometry.
struct Registered {
    block: String,
    kind: BlockEntityTypeKey,
    geometry: Geometry,
}

/// Each registered bogey, in order of registration.
static BOGEYS: RwLock<Vec<Registered>> = RwLock::new(Vec::new());
/// Each registered style and its id, in order of registration.
static STYLES: RwLock<Vec<(String, Style)>> = RwLock::new(Vec::new());
/// Each style's particles, by its id.
static PARTICLES: RwLock<Vec<(String, Arc<[ParticleOptions; 2]>)>> = RwLock::new(Vec::new());
/// What draws a style's bogeys of a size.
static RENDERERS: RwLock<Vec<(String, Size, BogeyRenderFn)>> = RwLock::new(Vec::new());
/// Whether any bogey is registered: a game without one reads no registry on assembly.
static ANY: AtomicBool = AtomicBool::new(false);
/// The diagnostics logged, each once.
static WARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Create's own bogey block entity type, which no addon bogey may take.
pub(super) static CREATE_KIND: Mutex<Option<BlockEntityTypeKey>> = Mutex::new(None);

/// Create's bogey block entity type was built (`bogey::register`).
pub(super) fn create_kind(kind: BlockEntityTypeKey) {
    *CREATE_KIND.lock().unwrap_or_else(|e| e.into_inner()) = Some(kind);
}

fn reserved(id: &str) -> bool {
    matches!(id.split_once(':'), Some(("create" | "minecraft", _)))
}

/// `create::api::trains::bogeys::register_bogey`.
pub(crate) fn register_bogey(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    geometry: Geometry,
) -> Result<(), RegisterError> {
    let id = || block.to_owned();
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId { id: id() });
    }
    if reserved(block) {
        return Err(RegisterError::ReservedNamespace { id: id() });
    }
    if !crate::api::is_id(&geometry.default_style) {
        return Err(RegisterError::InvalidId {
            id: geometry.default_style,
        });
    }
    if reserved(&geometry.default_style) {
        return Err(RegisterError::ReservedNamespace {
            id: geometry.default_style,
        });
    }
    valid_tracks(&geometry.tracks)?;
    for (style, tracks) in &geometry.style_tracks {
        if !crate::api::is_id(style) {
            return Err(RegisterError::InvalidId { id: style.clone() });
        }
        if reserved(style) {
            return Err(RegisterError::ReservedNamespace { id: style.clone() });
        }
        valid_tracks(tracks)?;
    }
    if is_registered_id(block) {
        return Err(RegisterError::Duplicate { id: id() });
    }
    let hangs = |v: &f64| v.is_finite() && v.abs() <= MAX_SPACING;
    if !create_engine::trains::valid_geometry(geometry.radius, geometry.spacing)
        || !geometry.coupling.iter().all(hangs)
    {
        return Err(RegisterError::InvalidGeometry);
    }
    if has_other_role(block, kind) {
        return Err(RegisterError::InvalidBlock { id: id() });
    }
    BOGEYS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(Registered {
            block: block.to_owned(),
            kind: *kind,
            geometry,
        });
    ANY.store(true, Ordering::Release);
    super::bogey_placed::attach(r, block);
    Ok(())
}

/// Whether each of `tracks` can be a track type.
fn valid_tracks(tracks: &TrackTypes) -> Result<(), RegisterError> {
    use crate::api::trains::track::RegisterError as Refused;
    for id in (std::iter::once(&tracks.on).chain(&tracks.also)).chain(&tracks.routes) {
        super::track_materials::valid_track_type(id).map_err(|why| match why {
            Refused::ReservedNamespace { id } => RegisterError::ReservedNamespace { id },
            _ => RegisterError::InvalidId { id: id.clone() },
        })?;
    }
    Ok(())
}

/// The track a bogey `block` in style `style` runs on (`getTrackType(getStyle())`): what the block
/// names for the style (its default one when no mod registered it), else the style's own, else the
/// block's; Create's for a block none did.
fn runs_on(block: &str, style: &str) -> RunsOn {
    let tracks = geometry_of(block).map_or_else(TrackTypes::default, |g| {
        let (id, style) = match style_of(style) {
            Some(known) => (style, Some(known)),
            None => (g.default_style.as_str(), style_of(&g.default_style)),
        };
        let own = g.style_tracks.iter().find(|(s, _)| s == id);
        own.map(|(_, tracks)| tracks.clone())
            .or_else(|| style?.tracks)
            .unwrap_or(g.tracks)
    });
    let types = |ids: &[String]| ids.iter().map(|id| track_type(id)).collect();
    RunsOn {
        track: track_type(&tracks.on),
        also: types(&tracks.also),
        routes: types(&tracks.routes),
    }
}

/// `create::api::trains::bogeys::register_style`.
pub(crate) fn register_style(
    r: &mut dyn Registrar,
    style_id: &str,
    style: Style,
) -> Result<(), RegisterError> {
    let id = |s: &str| s.to_owned();
    if !crate::api::is_id(style_id) {
        return Err(RegisterError::InvalidId { id: id(style_id) });
    }
    if reserved(style_id) {
        return Err(RegisterError::ReservedNamespace { id: id(style_id) });
    }
    if !crate::api::is_id(&style.cycle_group) {
        return Err(RegisterError::InvalidId {
            id: style.cycle_group,
        });
    }
    let [contact, smoke] = &style.particles;
    let named = [contact, smoke]
        .into_iter()
        .filter(|_| style.particle_options.is_none());
    if let Some(bad) = std::iter::once(&style.sound)
        .chain(named)
        .find(|id| !crate::api::is_id(id))
    {
        return Err(RegisterError::InvalidId { id: bad.clone() });
    }
    if let Some(tracks) = &style.tracks {
        valid_tracks(tracks)?;
    }
    if style_of(style_id).is_some() {
        return Err(RegisterError::Duplicate { id: id(style_id) });
    }
    let twice =
        style.blocks.iter().enumerate().any(|(i, (size, block))| {
            (style.blocks[..i].iter()).any(|(s, b)| s == size || b == block)
        });
    if style.blocks.is_empty() || twice {
        return Err(RegisterError::InvalidStyle { id: id(style_id) });
    }
    for (_, block) in &style.blocks {
        if !crate::api::is_id(block) {
            return Err(RegisterError::InvalidId { id: id(block) });
        }
        if reserved(block) {
            return Err(RegisterError::ReservedNamespace { id: id(block) });
        }
        if !is_registered_id(block) {
            return Err(RegisterError::UnknownBlock { id: id(block) });
        }
    }
    let particles = (style.particle_options.clone())
        .unwrap_or_else(|| [contact, smoke].map(|id| ParticleOptions::simple(r.particle_key(id))));
    PARTICLES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push((style_id.to_owned(), Arc::new(particles)));
    STYLES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push((style_id.to_owned(), style));
    Ok(())
}

fn size_name(size: Size) -> &'static str {
    match size {
        Size::Small => "small",
        Size::Large => "large",
    }
}

/// `create::api::trains::bogeys::register_renderer`.
pub(crate) fn register_renderer(
    style_id: &str,
    size: Size,
    render: BogeyRenderFn,
) -> Result<(), RegisterError> {
    let id = || style_id.to_owned();
    if style_of(style_id).is_none_or(|s| s.block(size).is_none()) {
        return Err(RegisterError::UnknownStyle { id: id() });
    }
    let mut renderers = RENDERERS.write().unwrap_or_else(|e| e.into_inner());
    if renderers
        .iter()
        .any(|(s, z, _)| s == style_id && *z == size)
    {
        return Err(RegisterError::Duplicate { id: id() });
    }
    renderers.push((id(), size, render));
    Role::BogeyRenderer.registered(Id::on(style_id, size_name(size)));
    Ok(())
}

/// Whether a carriage may stand on bogey `block` alone (`allowsSingleBogeyCarriage`).
pub(super) fn carries_alone(block: &str) -> bool {
    geometry_of(block).is_none_or(|g| g.single)
}

/// What a client shows and sounds another mod's bogey by, looked up once as its train's blocks come.
#[derive(Clone, Debug)]
pub(super) struct Look {
    /// The style drawn, sounding and throwing particles: the one its data names, else its block's
    /// default one (`AbstractBogeyBlockEntity.getStyle`).
    style: String,
    data: Compound,
    pub sound: String,
    /// `contactParticle` and `smokeParticle`, none for a style that isn't registered.
    pub particles: Option<Arc<[ParticleOptions; 2]>>,
    /// [`Geometry::coupling`].
    pub coupling: [f64; 2],
}

/// [`Look`] of a bogey as the server told it.
pub(super) fn look(told: &BogeyLook) -> Look {
    let geometry = geometry_of(&told.block);
    let style = match &geometry {
        Some(g) if style_of(&told.style).is_none() => g.default_style.clone(),
        _ => told.style.clone(),
    };
    let sound = style_of(&style).map(|s| s.sound);
    let particles = (PARTICLES.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|(id, _)| *id == style)
        .map(|(_, p)| p.clone());
    Look {
        style,
        data: super::saved::compound_from_bytes(&told.data),
        sound: sound.unwrap_or_else(|| STOCK_SOUND.to_owned()),
        particles,
        coupling: geometry.map_or(STOCK_COUPLING, |g| g.coupling),
    }
}

/// The rolling sound and the coupling's place of Create's bogeys (`BogeyStyle.Builder`,
/// `StandardBogeyBlock.getConnectorAnchorOffset`).
pub(super) const STOCK_SOUND: &str = create_engine::trains::LOOPS[1];
pub(super) const STOCK_COUPLING: [f64; 2] = [7.0 / 32.0, 1.0];

impl Look {
    /// Has the style's renderer for `size` draw the bogey, its wheels turned `wheel_angle`
    /// degrees, from its anchor along z. False when there is none, or it panicked.
    pub fn draw(
        &self,
        draw: &mut dyn BlockEntityDrawContext,
        size: BogeySize,
        wheel_angle: f32,
    ) -> bool {
        let bogey = BogeyRender {
            wheel_angle,
            in_contraption: true,
            data: &self.data,
        };
        render(draw, &self.style, size, &bogey)
    }

    /// Whether [`Look::draw`] has something to call.
    pub fn draws(&self, size: BogeySize) -> bool {
        (RENDERERS.read().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .any(|(s, z, _)| {
                *s == self.style
                    && engine_size(*z) == size
                    && !Role::BogeyRenderer.dropped(Id::on(s, size_name(*z)))
            })
    }
}

/// Has the renderer of style `style` for `size` draw `bogey`. False when there is none, or it
/// panicked.
pub(super) fn render(
    draw: &mut dyn BlockEntityDrawContext,
    style: &str,
    size: BogeySize,
    bogey: &BogeyRender<'_>,
) -> bool {
    let render = (RENDERERS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|(s, z, _)| s == style && engine_size(*z) == size)
        .map(|(_, z, f)| (*z, *f));
    let Some((size, render)) = render else {
        return false;
    };
    crate::glue::contraptions::draw::guarded(draw, |draw| {
        let id = Id::on(style, size_name(size));
        Role::BogeyRenderer.call(id, "render", || render(draw, bogey))
    })
}

/// Whether `block`, or its block entity type `kind`, acts as one of Create's blocks, is Create's
/// own kinetic or bogey type, or has another addon role already.
fn has_other_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    *CREATE_KIND.lock().unwrap_or_else(|e| e.into_inner()) == Some(*kind)
        || crate::glue::states::is_alias_name(block)
        || crate::glue::kinetics::is_kind(Some(*kind))
        || crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::hinge::has_type(kind)
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::processing::addon::process_fn(block).is_some()
        || crate::glue::fluids::spouting::is_registered_id(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::ropes::is_pulley_kind(kind)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::decor::is_registered_bracket(block)
        || super::points::is_registered_id(block)
        || super::points::has_type(kind)
        || super::track_materials::is_registered_id(block)
        || super::track_materials::has_type(kind)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_settings::has_type(kind)
        || crate::glue::interaction::addon_filters::has_type(kind)
}

/// Whether block id `block` is registered as a bogey.
pub(crate) fn is_registered_id(block: &str) -> bool {
    ANY.load(Ordering::Acquire)
        && (BOGEYS.read().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .any(|r| r.block == block)
}

/// Whether a registered bogey has block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ANY.load(Ordering::Acquire)
        && (BOGEYS.read().unwrap_or_else(|e| e.into_inner()))
            .iter()
            .any(|r| r.kind == *kind)
}

/// What a registered bogey named `name` with properties `props` is to a structure search
/// (`AbstractBogeyBlock.getStickySurfaces`, which `Contraption.moveBlock` follows): it holds the
/// blocks at its axle's two ends, along its `axis` (`x` or `z`). None for another block, or a
/// bogey without a horizontal `axis`.
pub(crate) fn part(
    name: &str,
    props: &[(String, String)],
) -> Option<create_engine::contraption::Part> {
    use create_engine::kinetics::Axis;
    if !is_registered_id(name) {
        return None;
    }
    let axis = match props.iter().find(|(k, _)| k == "axis")?.1.as_str() {
        "x" => Axis::X,
        "z" => Axis::Z,
        _ => return None,
    };
    Some(create_engine::contraption::Part::Bogey(axis))
}

/// `create::api::trains::bogeys::geometry_of`.
pub(crate) fn geometry_of(block: &str) -> Option<Geometry> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    (BOGEYS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|r| r.block == block)
        .map(|r| r.geometry.clone())
}

/// `create::api::trains::bogeys::style_of`.
pub(crate) fn style_of(style_id: &str) -> Option<Style> {
    (STYLES.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|(id, _)| id == style_id)
        .map(|(_, s)| s.clone())
}

/// The styles registered in `cycle_group`, in order of registration.
pub(super) fn group(cycle_group: &str) -> Vec<String> {
    (STYLES.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .filter(|(_, s)| s.cycle_group == cycle_group)
        .map(|(id, _)| id.clone())
        .collect()
}

/// `create::api::trains::bogeys::next_style`.
pub(crate) fn next_style(cycle_group: &str, current: &str) -> Option<String> {
    let group = group(cycle_group);
    let ids: Vec<&str> = group.iter().map(String::as_str).collect();
    style_after(&ids, current).map(str::to_owned)
}

/// Whether another mod registered a style (`BOGEY_STYLES.size() > 1`).
pub(super) fn styled() -> bool {
    ANY.load(Ordering::Acquire) && !(STYLES.read().unwrap_or_else(|e| e.into_inner())).is_empty()
}

/// [`style_of`], or Create's own (`AllBogeyStyles.STANDARD`), which no mod is told of.
pub(super) fn any_style(style_id: &str) -> Option<Style> {
    if style_id != STANDARD_STYLE {
        return style_of(style_id);
    }
    let blocks = vec![
        (Size::Small, "create:small_bogey".to_owned()),
        (Size::Large, "create:large_bogey".to_owned()),
    ];
    let name = Text::translate("create.bogey.style.standard", Vec::new());
    Some(Style::new(blocks, STANDARD_STYLE).with_name(name))
}

/// Whether a bogey can take the style: it is Create's own, or its blocks resolve.
pub(super) fn usable(style_id: &str) -> bool {
    style_id == STANDARD_STYLE
        || style_of(style_id).is_some_and(|s| style_valid(style_id, &s).is_ok())
}

/// The size and default style of the bogey block `block`, Create's or another mod's. None for
/// another block, or one whose default style doesn't name it (logged once).
pub(super) fn size_and_style(block: &str) -> Option<(BogeySize, String)> {
    match block {
        "create:small_bogey" => return Some((BogeySize::Small, STANDARD_STYLE.to_owned())),
        "create:large_bogey" => return Some((BogeySize::Large, STANDARD_STYLE.to_owned())),
        _ if !is_registered_id(block) => return None,
        _ => {}
    }
    match size_of(block) {
        Ok(r) => Some((engine_size(r.size), r.default_style)),
        Err(why) => {
            warn_once(&why);
            None
        }
    }
}

/// Create's own bogey `block`'s size and style.
pub(super) fn stock(block: &str) -> Option<(BogeySize, String)> {
    (block.starts_with("create:")).then(|| size_and_style(block))?
}

/// Half the distance between the wheels of bogey `block`.
pub(super) fn half_spacing(block: &str) -> f64 {
    geometry_of(block).map_or(create_engine::trains::WHEEL_SPACING, |g| g.spacing) / 2.0
}

/// The first registered bogey of block entity type `kind`.
pub(super) fn block_of_type(kind: &BlockEntityTypeKey) -> Option<String> {
    (BOGEYS.read().unwrap_or_else(|e| e.into_inner()))
        .iter()
        .find(|r| r.kind == *kind)
        .map(|r| r.block.clone())
}

/// `create::api::trains::bogeys::can_assemble`.
pub(crate) fn can_assemble(block: &str) -> bool {
    resolve(block).is_ok()
}

/// Why a block or style doesn't resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unresolved {
    NotRegistered(String),
    /// The block's default style isn't registered.
    NoDefault {
        block: String,
        style: String,
    },
    /// The block's default style doesn't name it.
    NotInDefault {
        block: String,
        style: String,
    },
    /// A style names the block under another size than its default style does.
    Conflicting {
        block: String,
        style: String,
    },
    /// A block of the style doesn't resolve under the size the style names it.
    InvalidStyle {
        style: String,
        block: String,
    },
    /// The selected style has no block for the bogey's size.
    NoSize {
        style: String,
        block: String,
    },
    /// The selected block has no state with the placed one's shared properties.
    NoState {
        block: String,
    },
}

impl std::fmt::Display for Unresolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRegistered(b) => write!(f, "`{b}` is not a registered bogey"),
            Self::NoDefault { block, style } => {
                write!(
                    f,
                    "bogey `{block}`'s default style `{style}` is not registered"
                )
            }
            Self::NotInDefault { block, style } => {
                write!(
                    f,
                    "bogey `{block}`'s default style `{style}` does not name it"
                )
            }
            Self::Conflicting { block, style } => write!(
                f,
                "style `{style}` names bogey `{block}` under another size than its default style"
            ),
            Self::InvalidStyle { style, block } => write!(
                f,
                "style `{style}` names `{block}`, which doesn't resolve under that size"
            ),
            Self::NoSize { style, block } => {
                write!(f, "style `{style}` has no block of bogey `{block}`'s size")
            }
            Self::NoState { block } => write!(f, "bogey `{block}` has no state to select"),
        }
    }
}

/// Logs `why` once, as the reason a bogey can't be assembled.
fn warn_once(why: &Unresolved) {
    let line = why.to_string();
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if !warned.contains(&line) {
        crate::create_log!("[create] an addon bogey can't be assembled: {line}");
        warned.push(line);
    }
}

/// The diagnostics logged so far, for tests.
#[cfg(test)]
pub(crate) fn warned() -> Vec<String> {
    WARNED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A resolved bogey block: its size and geometry.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resolved {
    pub size: Size,
    pub radius: f64,
    pub spacing: f64,
    pub default_style: String,
}

/// `block`'s size and geometry by its default style, and that no style names it otherwise; its
/// default style's other blocks aren't asked.
fn size_of(block: &str) -> Result<Resolved, Unresolved> {
    let geometry = geometry_of(block).ok_or_else(|| Unresolved::NotRegistered(block.to_owned()))?;
    let styles = STYLES.read().unwrap_or_else(|e| e.into_inner());
    let default = &geometry.default_style;
    let Some((_, style)) = styles.iter().find(|(id, _)| id == default) else {
        return Err(Unresolved::NoDefault {
            block: block.to_owned(),
            style: default.clone(),
        });
    };
    let Some(size) = (style.blocks.iter())
        .find(|(_, b)| b == block)
        .map(|(s, _)| *s)
    else {
        return Err(Unresolved::NotInDefault {
            block: block.to_owned(),
            style: default.clone(),
        });
    };
    if let Some((id, _)) = styles
        .iter()
        .find(|(_, s)| s.blocks.iter().any(|(sz, b)| b == block && *sz != size))
    {
        return Err(Unresolved::Conflicting {
            block: block.to_owned(),
            style: id.clone(),
        });
    }
    Ok(Resolved {
        size,
        radius: geometry.radius,
        spacing: geometry.spacing,
        default_style: default.clone(),
    })
}

/// Whether every block of style `id` resolves under the size it names it.
fn style_valid(id: &str, style: &Style) -> Result<(), Unresolved> {
    for (size, block) in &style.blocks {
        match size_of(block) {
            Ok(r) if r.size == *size => {}
            _ => {
                return Err(Unresolved::InvalidStyle {
                    style: id.to_owned(),
                    block: block.clone(),
                });
            }
        }
    }
    Ok(())
}

/// `block`'s size and geometry, once it and its default style resolve.
pub(crate) fn resolve(block: &str) -> Result<Resolved, Unresolved> {
    let r = size_of(block)?;
    let default = style_of(&r.default_style).ok_or_else(|| Unresolved::NoDefault {
        block: block.to_owned(),
        style: r.default_style.clone(),
    })?;
    style_valid(&r.default_style, &default)?;
    Ok(r)
}

fn engine_size(size: Size) -> BogeySize {
    match size {
        Size::Small => BogeySize::Small,
        Size::Large => BogeySize::Large,
    }
}

/// The `BogeyData` of a bogey's block entity data: its own compound, else one holding the
/// top-level `BogeyStyle` some older data has, else none.
pub(crate) fn bogey_data(data: &Compound) -> Option<Compound> {
    match data.get(&BOGEY_DATA_KEY.into()) {
        Some(Tag::Compound(c)) => Some(c.clone()),
        _ => match data.get(&BOGEY_STYLE_KEY.into()) {
            Some(Tag::String(s)) => Some(Compound::from([(
                BOGEY_STYLE_KEY.into(),
                Tag::String(s.clone()),
            )])),
            _ => None,
        },
    }
}

/// The style a `BogeyData` compound names.
pub(super) fn style_in(data: &Compound) -> Option<String> {
    match data.get(&BOGEY_STYLE_KEY.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

/// What a block standing on an assembly track is.
pub(crate) enum Placed {
    /// No registered bogey.
    No,
    /// A registered bogey that can't be assembled: its block or the style it names doesn't
    /// resolve (logged once; the station says it can't move the block).
    Invalid,
    /// A bogey: the placed block rides, its style's block for its size is drawn.
    Bogey(Bogey),
}

/// The state of `target` with the properties of `placed` (`axis=x`, `waterlogged=false`) it
/// shares, else its default state: the state and its text.
fn with_shared(
    host: &dyn Host,
    target: &str,
    placed: &[(&str, &str)],
) -> Option<(BlockState, String)> {
    let default = host.block_state_id(target)?;
    let text = host.block_state_string(default)?;
    let (name, props) = crate::glue::states::split(&text);
    let merged: Vec<String> = props
        .iter()
        .map(|(k, v)| {
            let v = (placed.iter().find(|(p, _)| p == k)).map_or(*v, |(_, pv)| *pv);
            format!("{k}={v}")
        })
        .collect();
    let joined = if merged.is_empty() {
        name.to_owned()
    } else {
        format!("{name}[{}]", merged.join(","))
    };
    match host.block_state_id(&joined) {
        Some(state) => Some((state, host.block_state_string(state).unwrap_or(joined))),
        None => Some((default, text.clone())),
    }
}

/// The state of block `target` with the properties it shares with `placed`.
pub(super) fn sharing(host: &dyn Host, target: &str, placed: BlockState) -> Option<BlockState> {
    let text = host.block_state_string(placed)?;
    with_shared(host, target, &crate::glue::states::split(&text).1).map(|(state, _)| state)
}

/// The block of state `state`, whose block entity holds `data`, as a station's assembly takes it:
/// [`Placed::Bogey`] with the placed block's geometry, the state drawn for it and what the train
/// keeps of it. The placed block is what rides and lands (`CarriageBogey.type`); its style only
/// picks what is drawn (`BogeyStyle.getBlockForSize`), as in Create, where only the wrench
/// swaps the block.
pub(crate) fn placed(
    host: &dyn Host,
    state: BlockState,
    data: impl FnOnce() -> Option<Compound>,
) -> Placed {
    if !ANY.load(Ordering::Acquire) {
        return Placed::No;
    }
    let Some(text) = host.block_state_string(state) else {
        return Placed::No;
    };
    let (block, props) = crate::glue::states::split(&text);
    if !is_registered_id(block) {
        return Placed::No;
    }
    match select(host, state, &text, block, &props, data().as_ref()) {
        Ok(p) => p,
        Err(why) => {
            warn_once(&why);
            Placed::Invalid
        }
    }
}

fn select(
    host: &dyn Host,
    state: BlockState,
    text: &str,
    block: &str,
    props: &[(&str, &str)],
    data: Option<&Compound>,
) -> Result<Placed, Unresolved> {
    let own = resolve(block)?;
    let found = data.and_then(bogey_data);
    let style = found
        .as_ref()
        .and_then(style_in)
        .unwrap_or_else(|| own.default_style.clone());
    // What is drawn: the style's block for the bogey's size, with the properties the two blocks
    // share as placed.
    let (model, shown) = match style_of(&style) {
        Some(s) => {
            style_valid(&style, &s)?;
            let target = s.block(own.size).ok_or_else(|| Unresolved::NoSize {
                style: style.clone(),
                block: block.to_owned(),
            })?;
            if target == block {
                (text.to_owned(), state)
            } else {
                let (st, t) =
                    with_shared(host, target, props).ok_or_else(|| Unresolved::NoState {
                        block: target.to_owned(),
                    })?;
                (t, st)
            }
        }
        // Kept as it is, drawn as the placed block (Create's `getStyle` would take the default
        // style).
        None => (text.to_owned(), state),
    };
    // `createBogeyData` and `setBogeyData`: a bogey without data takes its style and stands
    // upright; data without a style takes the one it was read with.
    let mut kept = found.unwrap_or_else(|| Compound::from([("UpsideDown".into(), Tag::Byte(0))]));
    if style_in(&kept).is_none() {
        kept.insert(BOGEY_STYLE_KEY.into(), Tag::String(style.as_str().into()));
    }
    let runs_on = runs_on(block, &style);
    let record = AddonBogey {
        block: block.to_owned(),
        style,
        state: text.to_owned(),
        carried: Some(super::car_id(state)),
        model,
        shown: Some(super::car_id(shown)),
        data: super::saved::compound_to_bytes(&kept),
        physical: true,
    };
    let bogey = Bogey::addon(engine_size(own.size), own.radius, own.spacing, record)
        .ok_or(Unresolved::NotRegistered(block.to_owned()))?;
    Ok(Placed::Bogey(bogey.running_on(runs_on)))
}

/// The bogey a saved train names, read again: `record` (as saved, its geometry `radius` and
/// `spacing` as it had then) with the geometry its block is registered with now, or, for a block
/// not registered (its mod is gone), the saved geometry and no physical geometry, so the train
/// stands. Its placed and drawn states are numbered again on this side: as saved, else their
/// blocks' default states while those are registered as bogeys.
pub(crate) fn loaded(
    host: &dyn Host,
    size: BogeySize,
    radius: f64,
    spacing: f64,
    mut record: AddonBogey,
) -> Bogey {
    let geometry = geometry_of(&record.block);
    let number = |text: &str| {
        super::car_of_text(host, text).or_else(|| {
            let block = crate::glue::states::split(text).0;
            is_registered_id(block)
                .then(|| super::car_of_text(host, block))
                .flatten()
        })
    };
    record.carried = number(&record.state);
    record.shown = number(&record.model);
    record.physical = geometry.is_some();
    let (radius, spacing) = geometry.map_or((radius, spacing), |g| (g.radius, g.spacing));
    let runs_on = runs_on(&record.block, &record.style);
    Bogey::addon(size, radius, spacing, record)
        .map_or(Bogey::stock(size), |b| b.running_on(runs_on))
}

/// A train put an addon bogey back at `pos`: the block entity there, when it is of the bogey's
/// block, takes the `BogeyData` the train kept, merged over its own (what the train carried of
/// its data came back first), so data of the addon's own stays.
pub(crate) fn landed(
    lv: &mut super::super::server::ServerLevel<'_>,
    pos: [i32; 3],
    record: &AddonBogey,
) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let Some(text) = lv.host.block_state_string(state) else {
        return;
    };
    if crate::glue::states::split(&text).0 != record.block {
        return;
    }
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let mut data = entity.data(&*lv.host).unwrap_or_default();
    let mut merged = match data.get(&BOGEY_DATA_KEY.into()) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    for (k, v) in super::saved::compound_from_bytes(&record.data).iter() {
        merged.insert(k.clone(), v.clone());
    }
    data.insert(BOGEY_DATA_KEY.into(), Tag::Compound(merged));
    let _ = entity.replace_data(&mut *lv.host, data);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::trains::bogeys as api;
    use crate::glue::trains::assembly::{Failure, assemble, disassemble, failure};
    use crate::glue::trains::saved::{trains_from_nbt, trains_to_nbt};
    use crate::glue::trains::test_server::{AIR, STONE, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use create_engine::glue::Glue;
    use create_engine::network::{Place, Target};
    use create_engine::track::TrackShape;
    use create_engine::world::CreateWorld;
    use std::sync::OnceLock;

    const WIDE: &str = "mymod:wide_bogey[axis=x,waterlogged=false]";
    const WIDE_WET: &str = "mymod:wide_bogey[axis=x,waterlogged=true]";
    const WIDE_Z: &str = "mymod:wide_bogey[axis=z,waterlogged=false]";
    const FANCY_Z: &str = "mymod:fancy_bogey[axis=z,waterlogged=false]";
    const FANCY: &str = "mymod:fancy_bogey[axis=x,waterlogged=false]";
    const FANCY_WET: &str = "mymod:fancy_bogey[axis=x,waterlogged=true]";
    const LITTLE: &str = "mymod:little_bogey[axis=x]";
    /// A bogey whose wheels are 1 apart, and one whose are 8 apart.
    const SHORT: &str = "mymod:short_bogey[axis=x]";
    /// Its wheels as close as they may be.
    const CLOSE: &str = "mymod:close_bogey[axis=x]";
    const LONG: &str = "mymod:long_bogey[axis=x]";
    const ORPHAN: &str = "mymod:orphan_bogey";
    const TORN: &str = "mymod:torn_bogey";
    const POINT: &str = "mymod:point";
    const SMALL_BOGEY: &str = "create:small_bogey[axis=x,waterlogged=false]";
    const TRAIN_CONTROLS: &str =
        "create:controls[facing=east,open=false,virtual=false,waterlogged=false]";
    const CONTROLS_WEST: &str =
        "create:controls[facing=west,open=false,virtual=false,waterlogged=false]";
    const STATES: [(&str, u16); 17] = [
        (WIDE, 0),
        (WIDE_WET, 1),
        (WIDE_Z, 2),
        (FANCY_Z, 0),
        (FANCY, 1),
        (FANCY_WET, 2),
        (LITTLE, 0),
        (SHORT, 0),
        (LONG, 0),
        (ORPHAN, 0),
        (TORN, 0),
        (POINT, 0),
        (SMALL_BOGEY, 0),
        (TRAIN_CONTROLS, 0),
        (CONTROLS_WEST, 1),
        ("mymod:other", 0),
        (CLOSE, 0),
    ];

    static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    /// The fancy bogey's own block entity type, which the wide bogey's data doesn't fit.
    static FANCY_KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    /// What each registration of the setup answered.
    static REGISTERED: Mutex<Vec<(&str, Result<(), RegisterError>)>> = Mutex::new(Vec::new());
    /// Whether other roles refused a bogey block and its type.
    static OTHERS: Mutex<Vec<(&str, bool)>> = Mutex::new(Vec::new());

    fn point(
        _: &crate::api::trains::points::PointQuery<'_>,
    ) -> Option<crate::api::trains::points::PointSpec> {
        None
    }

    fn setup(r: &mut dyn Registrar) {
        for block in [
            "mymod:wide_bogey",
            "mymod:fancy_bogey",
            "mymod:little_bogey",
            "mymod:short_bogey",
            "mymod:close_bogey",
            "mymod:long_bogey",
            ORPHAN,
            TORN,
            POINT,
            "mymod:other",
        ] {
            r.block_key(block);
        }
        let kind = r
            .block_entity_type("mymod:bogey")
            .blocks(&[
                "mymod:wide_bogey",
                "mymod:little_bogey",
                "mymod:short_bogey",
                "mymod:close_bogey",
                "mymod:long_bogey",
                ORPHAN,
                TORN,
            ])
            .build();
        let _ = KIND.set(kind);
        let fancy_kind = r
            .block_entity_type("mymod:fancy_bogey")
            .blocks(&["mymod:fancy_bogey"])
            .build();
        let _ = FANCY_KIND.set(fancy_kind);
        let points = r.block_entity_type("mymod:point").blocks(&[POINT]).build();
        let stock = r
            .block_entity_type("create:bogey")
            .blocks(&["create:small_bogey"])
            .build();
        create_kind(stock);
        let small = |b: &str| (Size::Small, b.to_owned());
        let large = |b: &str| (Size::Large, b.to_owned());
        let point_answer = crate::api::trains::points::register_point(r, POINT, &points, point);
        assert_eq!(point_answer, Ok(()));
        let close = api::Geometry::new(0.25, api::MIN_GEOMETRY, "mymod:close");
        api::register_bogey(r, "mymod:close_bogey", &kind, close).unwrap();
        let close = api::Style::new(vec![small("mymod:close_bogey")], "mymod:lengths");
        api::register_style(r, "mymod:close", close).unwrap();
        let narrow = TrackTypes::new("mymod:narrow")
            .with_routes(vec!["mymod:narrow".into(), "create:standard".into()]);
        let rack = TrackTypes::new("mymod:rack").with_also(vec!["mymod:narrow".into()]);
        let answers = [
            (
                "bad type",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide")
                        .with_tracks(TrackTypes::default().with_routes(vec!["narrow".into()])),
                ),
            ),
            (
                "bad further type",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide")
                        .with_tracks(TrackTypes::default().with_also(vec!["wide".into()])),
                ),
            ),
            (
                "bad style id",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide")
                        .with_style_tracks("fancy", TrackTypes::default()),
                ),
            ),
            (
                "create's style",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide")
                        .with_style_tracks("create:standard", TrackTypes::default()),
                ),
            ),
            (
                "bad type in a style",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide")
                        .with_style_tracks("mymod:fancy", TrackTypes::new("create:wide")),
                ),
            ),
            (
                "reserved type",
                api::register_style(
                    r,
                    "mymod:typed",
                    api::Style::new(vec![], "mymod:group")
                        .with_tracks(TrackTypes::new("create:wide")),
                ),
            ),
            // A style naming a bogey before it is registered.
            (
                "style first",
                api::register_style(
                    r,
                    "mymod:early",
                    api::Style::new(vec![large("mymod:wide_bogey")], "mymod:group"),
                ),
            ),
            (
                "wide",
                api::register_bogey(
                    r,
                    "mymod:wide_bogey",
                    &kind,
                    api::Geometry::new(0.5, 3.0, "mymod:wide")
                        .with_style_tracks("mymod:long", TrackTypes::new("mymod:lost"))
                        .with_style_tracks("mymod:long", rack.clone()),
                ),
            ),
            (
                "fancy",
                api::register_bogey(
                    r,
                    "mymod:fancy_bogey",
                    &fancy_kind,
                    api::Geometry::new(0.75, 2.5, "mymod:fancy"),
                ),
            ),
            (
                "little",
                api::register_bogey(
                    r,
                    "mymod:little_bogey",
                    &kind,
                    api::Geometry::new(0.25, 1.5, "mymod:wide")
                        .with_tracks(narrow.clone())
                        .with_style_tracks("mymod:wide", rack.clone())
                        .with_style_tracks("mymod:gone", narrow.clone()),
                ),
            ),
            (
                "one apart",
                api::register_bogey(
                    r,
                    "mymod:short_bogey",
                    &kind,
                    api::Geometry::new(0.25, 1.0, "mymod:short").with_tracks(narrow.clone()),
                ),
            ),
            (
                "eight apart",
                api::register_bogey(
                    r,
                    "mymod:long_bogey",
                    &kind,
                    api::Geometry::new(1.0, 8.0, "mymod:long"),
                ),
            ),
            (
                "one apart style",
                api::register_style(
                    r,
                    "mymod:short",
                    api::Style::new(vec![small("mymod:short_bogey")], "mymod:lengths"),
                ),
            ),
            (
                "eight apart style",
                api::register_style(
                    r,
                    "mymod:long",
                    api::Style::new(vec![large("mymod:long_bogey")], "mymod:lengths")
                        .with_tracks(narrow.clone()),
                ),
            ),
            (
                "orphan",
                api::register_bogey(r, ORPHAN, &kind, api::Geometry::new(0.5, 2.0, "mymod:gone")),
            ),
            (
                "torn",
                api::register_bogey(r, TORN, &kind, api::Geometry::new(0.5, 2.0, "mymod:torn_a")),
            ),
            (
                "wide style",
                api::register_style(
                    r,
                    "mymod:wide",
                    api::Style::new(
                        vec![large("mymod:wide_bogey"), small("mymod:little_bogey")],
                        "mymod:group",
                    ),
                ),
            ),
            (
                "fancy style",
                api::register_style(
                    r,
                    "mymod:fancy",
                    api::Style::new(vec![large("mymod:fancy_bogey")], "mymod:group"),
                ),
            ),
            // The torn bogey is small by its default style, large by another.
            (
                "torn a",
                api::register_style(
                    r,
                    "mymod:torn_a",
                    api::Style::new(vec![small(TORN)], "mymod:torn"),
                ),
            ),
            (
                "torn b",
                api::register_style(
                    r,
                    "mymod:torn_b",
                    api::Style::new(vec![large(TORN)], "mymod:torn"),
                ),
            ),
            (
                "again",
                api::register_bogey(
                    r,
                    "mymod:wide_bogey",
                    &kind,
                    api::Geometry::new(0.5, 3.0, "mymod:wide"),
                ),
            ),
            (
                "style again",
                api::register_style(
                    r,
                    "mymod:wide",
                    api::Style::new(vec![large("mymod:wide_bogey")], "mymod:group"),
                ),
            ),
            (
                "unnamespaced",
                api::register_bogey(
                    r,
                    "bogey",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide"),
                ),
            ),
            (
                "create",
                api::register_bogey(
                    r,
                    "create:small_bogey",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide"),
                ),
            ),
            (
                "bad default",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "no namespace"),
                ),
            ),
            (
                "reserved default",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "create:style"),
                ),
            ),
            (
                "nan",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(f64::NAN, 2.0, "mymod:wide"),
                ),
            ),
            (
                "flat",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 0.0, "mymod:wide"),
                ),
            ),
            (
                "long",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, api::MAX_SPACING * 2.0, "mymod:wide"),
                ),
            ),
            (
                "coupling nan",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide").with_coupling(0.2, f64::NAN),
                ),
            ),
            (
                "coupling far",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &kind,
                    api::Geometry::new(0.5, 2.0, "mymod:wide")
                        .with_coupling(api::MAX_SPACING * 2.0, 1.0),
                ),
            ),
            (
                "point",
                api::register_bogey(
                    r,
                    POINT,
                    &points,
                    api::Geometry::new(0.5, 2.0, "mymod:wide"),
                ),
            ),
            (
                "point type",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &points,
                    api::Geometry::new(0.5, 2.0, "mymod:wide"),
                ),
            ),
            (
                "create type",
                api::register_bogey(
                    r,
                    "mymod:other",
                    &stock,
                    api::Geometry::new(0.5, 2.0, "mymod:wide"),
                ),
            ),
            (
                "empty style",
                api::register_style(r, "mymod:empty", api::Style::new(vec![], "mymod:group")),
            ),
            (
                "size twice",
                api::register_style(
                    r,
                    "mymod:twice",
                    api::Style::new(
                        vec![large("mymod:wide_bogey"), large("mymod:fancy_bogey")],
                        "mymod:group",
                    ),
                ),
            ),
            (
                "block twice",
                api::register_style(
                    r,
                    "mymod:both",
                    api::Style::new(
                        vec![large("mymod:wide_bogey"), small("mymod:wide_bogey")],
                        "mymod:group",
                    ),
                ),
            ),
            (
                "unknown block",
                api::register_style(
                    r,
                    "mymod:nothing",
                    api::Style::new(vec![large("mymod:other")], "mymod:group"),
                ),
            ),
            (
                "create block",
                api::register_style(
                    r,
                    "mymod:stock",
                    api::Style::new(vec![large("create:large_bogey")], "mymod:group"),
                ),
            ),
            (
                "create style",
                api::register_style(
                    r,
                    "create:mine",
                    api::Style::new(vec![large("mymod:wide_bogey")], "mymod:group"),
                ),
            ),
            (
                "bad group",
                api::register_style(
                    r,
                    "mymod:grouped",
                    api::Style::new(vec![large("mymod:wide_bogey")], "Group"),
                ),
            ),
            (
                "bad sound",
                api::register_style(
                    r,
                    "mymod:grouped",
                    api::Style::new(vec![large("mymod:wide_bogey")], "mymod:group")
                        .with_sound("Hum"),
                ),
            ),
            (
                "bad smoke",
                api::register_style(
                    r,
                    "mymod:grouped",
                    api::Style::new(vec![large("mymod:wide_bogey")], "mymod:group")
                        .with_particles("mymod:dust", "Steam"),
                ),
            ),
        ];
        REGISTERED.lock().unwrap().extend(answers);
        let bracket = crate::api::blocks::register_bracket(r, "mymod:bracket").is_ok();
        let bogey_on_bracket = api::register_bogey(
            r,
            "mymod:bracket",
            &kind,
            api::Geometry::new(0.5, 2.0, "mymod:wide"),
        )
        .is_err();
        let others = [
            ("bracket", bracket && bogey_on_bracket),
            (
                "part",
                crate::api::kinetics::register_part(r, "mymod:wide_bogey", &kind, |_| None)
                    .is_err(),
            ),
            (
                "part on its type",
                crate::api::kinetics::register_part(r, "mymod:other", &kind, |_| None).is_err(),
            ),
            (
                "forwarder",
                crate::api::kinetics::register_forwarder(r, "mymod:fancy_bogey", |_| [false; 3])
                    .is_err(),
            ),
            (
                "edge point",
                crate::api::trains::points::register_point(r, "mymod:little_bogey", &kind, point)
                    .is_err(),
            ),
            (
                "encased pole",
                crate::api::blocks::register_encased_pole(r, "mymod:wide_bogey").is_err(),
            ),
        ];
        OTHERS.lock().unwrap().extend(others);
    }

    fn at(pos: [i32; 3]) -> Place {
        Place { dim: 0, pos }
    }

    const STATION: [i32; 3] = [14, 64, 1];

    /// Track along x from 10 to 40, a station at x 14 in assembly mode toward +x, and the bogey
    /// blocks' shared block entity type standing with each written bogey.
    fn rig() -> (TestServer, CreateWorld) {
        let (mut s, mut world) = TestServer::with_extra_states(&[], &STATES, setup);
        for x in 10..=40 {
            world.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        let station = at(STATION);
        world.railway.add_station(station);
        world.railway.set_target(
            station,
            Some(Target {
                track: [14, 64, 0],
                front: true,
                bezier: None,
            }),
        );
        world.ensure_railway();
        world.railway.assembling.insert(station, [1, 0, 0]);
        // A carriage is what is glued to its bogeys.
        world.dims[0]
            .glue
            .push(Glue::span([15, 65, 0], [19, 66, 0]));
        let kind = *KIND.get().unwrap();
        for state in [
            WIDE, WIDE_WET, WIDE_Z, LITTLE, SHORT, CLOSE, LONG, ORPHAN, TORN,
        ] {
            s.entity_block(state, kind);
        }
        for state in [FANCY, FANCY_WET, FANCY_Z] {
            s.entity_block(state, *FANCY_KIND.get().unwrap());
        }
        (s, world)
    }

    /// A bogey of state `state` at x along the track, its block entity holding `data`.
    fn bogey(s: &mut TestServer, x: i32, state: &str, data: Compound) {
        s.with_entity([x, 65, 0], state, *KIND.get().unwrap(), data);
    }

    fn style_data(style: &str, extra: &[(&str, Tag)]) -> Compound {
        let mut bogey = Compound::from([(BOGEY_STYLE_KEY.into(), Tag::String(style.into()))]);
        for (k, v) in extra {
            bogey.insert((*k).into(), v.clone());
        }
        Compound::from([(BOGEY_DATA_KEY.into(), Tag::Compound(bogey))])
    }

    fn state_at(s: &mut TestServer, p: [i32; 3]) -> Option<String> {
        let lv = s.level();
        lv.host.block_state_string(lv.block_state(p)?)
    }

    fn t_eq(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn train_bogeys() -> Vec<Bogey> {
        with_world(|w| w.railway.trains[0].train.bogeys.clone()).unwrap()
    }

    #[test]
    fn registration_refuses_what_can_t_be_a_bogey_or_a_style_and_answers_queries() {
        isolated_assembly(
            "glue::trains::bogeys::tests::registration_refuses_what_can_t_be_a_bogey_or_a_style_and_answers_queries",
            || {
                let _ = rig();
                let answers = REGISTERED.lock().unwrap().clone();
                let answer =
                    |name: &str| answers.iter().find(|(n, _)| *n == name).unwrap().1.clone();
                for ok in [
                    "wide",
                    "fancy",
                    "little",
                    "one apart",
                    "eight apart",
                    "one apart style",
                    "eight apart style",
                    "orphan",
                    "torn",
                    "wide style",
                    "fancy style",
                    "torn a",
                    "torn b",
                ] {
                    assert_eq!(answer(ok), Ok(()), "{ok}");
                }
                let id = |s: &str| s.to_owned();
                assert_eq!(
                    answer("style first"),
                    Err(RegisterError::UnknownBlock {
                        id: id("mymod:wide_bogey")
                    })
                );
                assert_eq!(
                    answer("bad type"),
                    Err(RegisterError::InvalidId { id: id("narrow") })
                );
                assert_eq!(
                    answer("bad further type"),
                    Err(RegisterError::InvalidId { id: id("wide") })
                );
                assert_eq!(
                    answer("bad style id"),
                    Err(RegisterError::InvalidId { id: id("fancy") })
                );
                let create_s = id("create:standard");
                assert_eq!(
                    answer("create's style"),
                    Err(RegisterError::ReservedNamespace { id: create_s })
                );
                assert_eq!(
                    answer("bad type in a style"),
                    Err(RegisterError::ReservedNamespace {
                        id: id("create:wide")
                    })
                );
                assert_eq!(
                    answer("reserved type"),
                    Err(RegisterError::ReservedNamespace {
                        id: id("create:wide")
                    })
                );
                assert_eq!(
                    answer("again"),
                    Err(RegisterError::Duplicate {
                        id: id("mymod:wide_bogey")
                    })
                );
                assert_eq!(
                    answer("style again"),
                    Err(RegisterError::Duplicate {
                        id: id("mymod:wide")
                    })
                );
                assert_eq!(
                    answer("unnamespaced"),
                    Err(RegisterError::InvalidId { id: id("bogey") })
                );
                assert_eq!(
                    answer("create"),
                    Err(RegisterError::ReservedNamespace {
                        id: id("create:small_bogey")
                    })
                );
                assert_eq!(
                    answer("bad default"),
                    Err(RegisterError::InvalidId {
                        id: id("no namespace")
                    })
                );
                assert_eq!(
                    answer("reserved default"),
                    Err(RegisterError::ReservedNamespace {
                        id: id("create:style")
                    })
                );
                for bad in ["nan", "flat", "long", "coupling nan", "coupling far"] {
                    assert_eq!(answer(bad), Err(RegisterError::InvalidGeometry), "{bad}");
                }
                assert_eq!(
                    answer("point"),
                    Err(RegisterError::InvalidBlock { id: id(POINT) })
                );
                for other in ["point type", "create type"] {
                    assert_eq!(
                        answer(other),
                        Err(RegisterError::InvalidBlock {
                            id: id("mymod:other")
                        }),
                        "{other}"
                    );
                }
                assert_eq!(
                    answer("empty style"),
                    Err(RegisterError::InvalidStyle {
                        id: id("mymod:empty")
                    })
                );
                assert_eq!(
                    answer("size twice"),
                    Err(RegisterError::InvalidStyle {
                        id: id("mymod:twice")
                    })
                );
                assert_eq!(
                    answer("block twice"),
                    Err(RegisterError::InvalidStyle {
                        id: id("mymod:both")
                    })
                );
                assert_eq!(
                    answer("unknown block"),
                    Err(RegisterError::UnknownBlock {
                        id: id("mymod:other")
                    })
                );
                assert_eq!(
                    answer("create block"),
                    Err(RegisterError::ReservedNamespace {
                        id: id("create:large_bogey")
                    })
                );
                assert_eq!(
                    answer("create style"),
                    Err(RegisterError::ReservedNamespace {
                        id: id("create:mine")
                    })
                );
                assert_eq!(
                    answer("bad group"),
                    Err(RegisterError::InvalidId { id: id("Group") })
                );
                for (bad, name) in [("bad sound", "Hum"), ("bad smoke", "Steam")] {
                    assert_eq!(answer(bad), Err(RegisterError::InvalidId { id: id(name) }));
                }
                assert!(!api::can_assemble("mymod:other"));
                for (role, refused) in OTHERS.lock().unwrap().iter() {
                    assert!(*refused, "{role} took a bogey block or its type");
                }
                assert!(
                    RegisterError::InvalidGeometry
                        .to_string()
                        .contains("finite")
                );

                // What another mod reads.
                let geometry = api::geometry_of("mymod:wide_bogey").unwrap();
                assert_eq!(geometry.style_tracks.len(), 1);
                let plain = api::Geometry::new(0.5, 3.0, "mymod:wide");
                let style_tracks = geometry.style_tracks.clone();
                let wide = api::Geometry {
                    style_tracks,
                    ..plain
                };
                assert_eq!(geometry, wide);
                assert_eq!(api::geometry_of("create:small_bogey"), None);
                assert_eq!(
                    api::block_for("mymod:wide", Size::Small).as_deref(),
                    Some("mymod:little_bogey")
                );
                assert_eq!(api::block_for("mymod:fancy", Size::Small), None);
                assert_eq!(
                    api::style_of("mymod:fancy").unwrap().cycle_group,
                    "mymod:group"
                );
                assert_eq!(
                    api::next_style("mymod:group", "mymod:wide").as_deref(),
                    Some("mymod:fancy")
                );
                assert_eq!(
                    api::next_style("mymod:group", "mymod:fancy").as_deref(),
                    Some("mymod:wide")
                );
                assert_eq!(
                    api::next_style("mymod:group", "mymod:elsewhere").as_deref(),
                    Some("mymod:wide")
                );
                assert_eq!(api::next_style("mymod:nobody", "mymod:wide"), None);
                // Resolution: a missing default style, and a block named under two sizes.
                for block in [
                    "mymod:wide_bogey",
                    "mymod:fancy_bogey",
                    "mymod:little_bogey",
                ] {
                    assert!(api::can_assemble(block), "{block}");
                }
                assert!(!api::can_assemble(ORPHAN));
                assert!(!api::can_assemble(TORN));
                assert!(!api::can_assemble("create:small_bogey"));
                assert_eq!(
                    resolve(TORN),
                    Err(Unresolved::Conflicting {
                        block: id(TORN),
                        style: id("mymod:torn_b")
                    })
                );
            },
        );
    }

    #[test]
    fn a_station_assembles_an_addon_bogey_beside_create_s_with_its_own_spacing() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_station_assembles_an_addon_bogey_beside_create_s_with_its_own_spacing",
            || {
                let (mut s, world) = rig();
                s.place([15, 65, 0], SMALL_BOGEY);
                s.place([15, 66, 0], TRAIN_CONTROLS);
                bogey(&mut s, 19, WIDE, Compound::new());
                s.place([19, 66, 0], STONE);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    for p in [[15, 65, 0], [19, 65, 0], [19, 66, 0]] {
                        assert_eq!(lv.block_name(p).as_deref(), Some(AIR), "{p:?}");
                    }
                    let bogeys = train_bogeys();
                    assert_eq!(bogeys[0], Bogey::SMALL);
                    let wide = &bogeys[1];
                    assert_eq!(
                        (wide.size, wide.radius, wide.spacing),
                        (BogeySize::Large, 0.5, 3.0)
                    );
                    let record = wide.addon.as_deref().unwrap();
                    assert_eq!(
                        (record.block.as_str(), record.style.as_str()),
                        ("mymod:wide_bogey", "mymod:wide")
                    );
                    assert_eq!(record.state, WIDE);
                    assert!(record.physical);
                    // Without data it keeps the style it was read with, upright (`createBogeyData`).
                    let data = super::super::saved::compound_from_bytes(&record.data);
                    assert_eq!(
                        data.get(&BOGEY_STYLE_KEY.into()),
                        Some(&Tag::String("mymod:wide".into()))
                    );
                    assert_eq!(data.get(&"UpsideDown".into()), Some(&Tag::Byte(0)));
                    // Its wheels 3 apart along the track, Create's 2, each pair about the middle
                    // of its block.
                    let (xs, anchors) = with_world(|w| {
                        let t = &w.railway.trains[0].train;
                        let g = &w.railway.net.graph;
                        let xs: Vec<f64> = t.points.iter().map(|p| p.at(g)[0]).collect();
                        (xs, [t.anchor(g, 0)[0], t.anchor(g, 1)[0]])
                    })
                    .unwrap();
                    assert!(t_eq((xs[0] - xs[1]).abs(), 2.0), "{xs:?}");
                    assert!(t_eq((xs[2] - xs[3]).abs(), 3.0), "{xs:?}");
                    assert!(t_eq((anchors[0] - anchors[1]).abs(), 4.0), "{anchors:?}");
                    assert!(disassemble(&mut lv, STATION, None));
                });
                // It lands with the bogey data it rode with, which its block entity never had.
                let landed = &s.entity_data[&[19, 65, 0]];
                let Some(Tag::Compound(bogey)) = landed.get(&BOGEY_DATA_KEY.into()) else {
                    panic!("{landed:?}");
                };
                assert_eq!(
                    bogey.get(&BOGEY_STYLE_KEY.into()),
                    Some(&Tag::String("mymod:wide".into()))
                );
            },
        );
    }

    #[test]
    fn the_placed_block_rides_and_lands_and_its_style_picks_what_is_drawn() {
        isolated_assembly(
            "glue::trains::bogeys::tests::the_placed_block_rides_and_lands_and_its_style_picks_what_is_drawn",
            || {
                let (mut s, world) = rig();
                let data = style_data("mymod:fancy", &[("Paint", Tag::Int(7))]);
                let mut whole = data.clone();
                whole.insert("OwnField".into(), Tag::String("kept".into()));
                bogey(&mut s, 15, WIDE_WET, whole);
                s.place([15, 66, 0], TRAIN_CONTROLS);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    let bogeys = train_bogeys();
                    let wide = &bogeys[0];
                    // The placed block's own geometry and size (`CarriageBogey.type`), not its
                    // style's block's.
                    assert_eq!(
                        (wide.size, wide.radius, wide.spacing),
                        (BogeySize::Large, 0.5, 3.0)
                    );
                    let record = wide.addon.as_deref().unwrap();
                    assert_eq!(record.block, "mymod:wide_bogey");
                    assert_eq!(record.style, "mymod:fancy");
                    assert_eq!(record.state, WIDE_WET);
                    // It rides as placed.
                    let carried = with_world(|w| w.railway.trains[0].cars[0].clone()).unwrap();
                    let wide_wet = super::super::car_id(lv.host.block_state_id(WIDE_WET).unwrap());
                    assert!(carried.contains(&([0, 0, 0], wide_wet)), "{carried:?}");
                    assert_eq!(record.carried, Some(wide_wet));
                    // Its style's block for its size is what is drawn, with the properties both
                    // blocks have, as placed (`BogeyStyle.getBlockForSize`).
                    assert_eq!(record.model, FANCY_WET);
                    let fancy_wet =
                        super::super::car_id(lv.host.block_state_id(FANCY_WET).unwrap());
                    assert_eq!(record.shown, Some(fancy_wet));
                    let told =
                        with_world(|w| w.railway.trains[0].motion(&w.railway.net, 0, true, 0))
                            .unwrap();
                    assert_eq!(told.kinds[0].block, Some(fancy_wet));
                    let look = told.kinds[0].look.as_deref();
                    let told = look.map(|l| (l.block.as_str(), l.style.as_str(), &l.data));
                    assert_eq!(
                        told,
                        Some(("mymod:wide_bogey", "mymod:fancy", &record.data))
                    );
                    let kept = super::super::saved::compound_from_bytes(&record.data);
                    assert_eq!(
                        Some(&kept),
                        match data.get(&BOGEY_DATA_KEY.into()) {
                            Some(Tag::Compound(c)) => Some(c),
                            _ => None,
                        }
                    );
                    // Saved and read back, it still rides as placed and draws its style's block.
                    let trains = with_world(|w| w.railway.trains.clone()).unwrap();
                    let list = trains_to_nbt(&*lv.host, &trains, &mut |_| Vec::new(), &|_| None);
                    let saved = Compound::from([("trains".into(), list)]);
                    let read = trains_from_nbt(&*lv.host, 0, &saved);
                    assert_eq!(read[0].0.train.bogeys, trains[0].train.bogeys);
                    assert!(disassemble(&mut lv, STATION, None));
                });
                // The player gets back the block they placed, waterlogged by what is where it
                // lands, not what it rode as (`addBlocksToWorld`).
                assert_eq!(state_at(&mut s, [15, 65, 0]).as_deref(), Some(WIDE));
                let landed = &s.entity_data[&[15, 65, 0]];
                assert_eq!(
                    landed.get(&BOGEY_DATA_KEY.into()),
                    data.get(&BOGEY_DATA_KEY.into())
                );
                assert_eq!(
                    landed.get(&"OwnField".into()),
                    Some(&Tag::String("kept".into()))
                );
            },
        );
    }

    /// The block a style draws is in no carriage, so its state is told by its own.
    #[test]
    fn clients_are_told_the_name_of_the_state_a_bogey_is_drawn_as() {
        use super::super::railway::{STATES_CHANNEL, TRAIN_CHANNEL, decode_state_names};
        isolated_assembly(
            "glue::trains::bogeys::tests::clients_are_told_the_name_of_the_state_a_bogey_is_drawn_as",
            || {
                let (mut s, world) = rig();
                bogey(&mut s, 15, WIDE_WET, style_data("mymod:fancy", &[]));
                s.place([15, 66, 0], TRAIN_CONTROLS);
                s.join(1);
                s.online = vec![1];
                with_test_world(world, || {
                    let fancy_wet = {
                        let mut lv = s.level();
                        assert!(assemble(&mut lv, STATION));
                        super::super::car_id(lv.host.block_state_id(FANCY_WET).unwrap())
                    };
                    let on = |channel: &str| s.sent.iter().position(|m| m.1 == channel);
                    let (names, train) = (on(STATES_CHANNEL), on(TRAIN_CHANNEL));
                    assert!(names.is_some() && names < train, "{names:?} {train:?}");
                    let names = decode_state_names(&s.sent[names.unwrap()].2);
                    assert!(names.contains(&(fancy_wet, FANCY_WET.into())), "{names:?}");
                });
            },
        );
    }

    #[test]
    fn each_bogey_of_a_carriage_lands_the_data_the_train_kept_of_it_and_rides_back_in_a_save() {
        isolated_assembly(
            "glue::trains::bogeys::tests::each_bogey_of_a_carriage_lands_the_data_the_train_kept_of_it_and_rides_back_in_a_save",
            || {
                let (mut s, world) = rig();
                // One carriage on two of another mod's bogeys, 4 apart, a roof joining them.
                bogey(
                    &mut s,
                    15,
                    WIDE,
                    style_data("mymod:wide", &[("Paint", Tag::Int(1))]),
                );
                s.place([15, 66, 0], TRAIN_CONTROLS);
                bogey(
                    &mut s,
                    19,
                    LITTLE,
                    style_data("mymod:wide", &[("Paint", Tag::Int(2))]),
                );
                for x in 16..=19 {
                    s.place([x, 66, 0], STONE);
                }
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    let id = |t: &str| super::super::car_id(lv.host.block_state_id(t).unwrap());
                    let (wide, little) = (id(WIDE), id(LITTLE));
                    let t = with_world(|w| w.railway.trains[0].clone()).unwrap();
                    assert_eq!(t.train.carriages.len(), 1);
                    assert!(t.train.carriages[0].two);

                    // A save made while their mod was gone kept no block for them: read again,
                    // each bogey's placed block is back in its cell.
                    let mut lost = t.clone();
                    lost.cars[0].retain(|(o, _)| *o != [0, 0, 0] && *o != [4, 0, 0]);
                    super::super::saved::restore_bogey_blocks(&mut lost);
                    for (cell, block) in [([0, 0, 0], wide), ([4, 0, 0], little)] {
                        assert!(lost.cars[0].contains(&(cell, block)), "{:?}", lost.cars[0]);
                    }
                    assert_eq!(lost.cars[0].len(), t.cars[0].len());
                    // As its save is read.
                    let mut unread = t.clone();
                    unread.cars[0].retain(|(o, _)| *o != [0, 0, 0] && *o != [4, 0, 0]);
                    let one = std::slice::from_ref(&unread);
                    let list = trains_to_nbt(&*lv.host, one, &mut |_| Vec::new(), &|_| None);
                    let saved = Compound::from([("trains".into(), list)]);
                    let read = trains_from_nbt(&*lv.host, 0, &saved);
                    for (cell, block) in [([0, 0, 0], wide), ([4, 0, 0], little)] {
                        assert!(read[0].0.cars[0].contains(&(cell, block)), "{cell:?}");
                    }
                    // Where the blocks are, nothing is added.
                    super::super::saved::restore_bogey_blocks(&mut lost);
                    assert_eq!(lost.cars[0].len(), t.cars[0].len());

                    // What the train keeps of each bogey changed while it ran.
                    with_world(|w| {
                        for (i, b) in w.railway.trains[0].train.bogeys.iter_mut().enumerate() {
                            let mut record = b.addon.as_deref().unwrap().clone();
                            let data = Compound::from([("Paint".into(), Tag::Int(10 + i as i32))]);
                            record.data = super::super::saved::compound_to_bytes(&data);
                            b.addon = Some(std::sync::Arc::new(record));
                        }
                    });
                    assert!(disassemble(&mut lv, STATION, None));
                });
                for (p, state, paint) in [([15, 65, 0], WIDE, 10), ([19, 65, 0], LITTLE, 11)] {
                    assert_eq!(state_at(&mut s, p).as_deref(), Some(state));
                    let Some(Tag::Compound(bogey)) = s.entity_data[&p].get(&BOGEY_DATA_KEY.into())
                    else {
                        panic!("{:?}", s.entity_data[&p]);
                    };
                    assert_eq!(bogey.get(&"Paint".into()), Some(&Tag::Int(paint)), "{p:?}");
                    assert_eq!(
                        bogey.get(&BOGEY_STYLE_KEY.into()),
                        Some(&Tag::String("mymod:wide".into()))
                    );
                }
            },
        );
    }

    #[test]
    fn an_addon_bogey_holds_the_blocks_at_its_axle_ends() {
        isolated_assembly(
            "glue::trains::bogeys::tests::an_addon_bogey_holds_the_blocks_at_its_axle_ends",
            || {
                let (mut s, mut world) = rig();
                // Only the bogey and its controls are glued.
                world.dims[0].glue.clear();
                world.dims[0]
                    .glue
                    .push(Glue::span([15, 65, 0], [15, 66, 0]));
                bogey(&mut s, 15, WIDE, Compound::new());
                s.place([15, 66, 0], TRAIN_CONTROLS);
                // At the end of its axle (`axis=x`), and beside it the other way.
                s.place([16, 65, 0], STONE);
                s.place([15, 65, 1], STONE);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    assert_eq!(lv.block_name([16, 65, 0]).as_deref(), Some(AIR));
                    assert_ne!(lv.block_name([15, 65, 1]).as_deref(), Some(AIR));
                    let car = with_world(|w| w.railway.trains[0].cars[0].clone()).unwrap();
                    assert!(car.iter().any(|(o, _)| *o == [1, 0, 0]), "{car:?}");
                    assert!(!car.iter().any(|(o, _)| *o == [0, 0, 1]), "{car:?}");
                });
            },
        );
    }

    #[test]
    fn a_train_on_bogeys_of_any_spacing_lands_where_it_was_assembled_after_stopping_at_the_station()
    {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_train_on_bogeys_of_any_spacing_lands_where_it_was_assembled_after_stopping_at_the_station",
            || {
                let (mut s, world) = rig();
                with_test_world(world, || {
                    // The one with its wheels closest may stop with both past the middle.
                    for (state, off) in [(SHORT, 3.0e-4), (LONG, 3.0e-4), (CLOSE, 0.06)] {
                        bogey(&mut s, 15, state, Compound::new());
                        s.place([15, 66, 0], TRAIN_CONTROLS);
                        for jitter in [-off, 0.0, off] {
                            {
                                let mut lv = s.level();
                                assert!(assemble(&mut lv, STATION), "{state} {jitter}");
                                // As a train that stopped at the station stands: its front wheel
                                // at the middle of the station's track, give or take a little.
                                let stop = f64::from(STATION[0]) + 0.5 + jitter;
                                with_world(|w| {
                                    let r = &mut w.railway;
                                    let g = &r.net.graph;
                                    let t = &mut r.trains[0].train;
                                    let front = t.carriage_ends(g, 0).0[0];
                                    let mut steer = create_engine::trains::Control::Steer(0);
                                    t.travel(g, front - stop, &mut steer, false);
                                    let now = t.carriage_ends(g, 0).0[0];
                                    assert!((now - stop).abs() < 1.0e-6, "{state} {now}");
                                });
                                assert!(disassemble(&mut lv, STATION, None), "{state} {jitter}");
                            }
                            assert_eq!(state_at(&mut s, [15, 65, 0]).as_deref(), Some(state));
                            assert_eq!(
                                state_at(&mut s, [15, 66, 0]).as_deref(),
                                Some(TRAIN_CONTROLS)
                            );
                        }
                        s.place([15, 65, 0], AIR);
                        s.place([15, 66, 0], AIR);
                    }
                });
            },
        );
    }

    /// Trains stop from either way at a station that picked none, as one a command placed: a train
    /// on wheels this close lands where it lies, not the way the port gives the station.
    #[test]
    fn a_train_on_close_wheels_lands_where_it_lies_at_a_station_without_a_way() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_train_on_close_wheels_lands_where_it_lies_at_a_station_without_a_way",
            || {
                let (mut s, mut world) = rig();
                world.railway.set_target(at(STATION), None);
                world.ensure_railway();
                let way = world.railway.net.bound[&at(STATION)].front;
                assert!(way, "along x, away from the train");
                world.railway.assembling.insert(at(STATION), [-1, 0, 0]);
                let glue = Glue::span([13, 65, 0], [13, 66, 0]);
                world.dims[0].glue.push(glue);
                bogey(&mut s, 13, CLOSE, Compound::new());
                s.place([13, 66, 0], CONTROLS_WEST);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    with_world(|w| {
                        let r = &mut w.railway;
                        let g = &r.net.graph;
                        let t = &mut r.trains[0].train;
                        // It stops just short of the middle.
                        let stop = f64::from(STATION[0]) + 0.48;
                        let mut steer = create_engine::trains::Control::Steer(0);
                        let front = t.carriage_ends(g, 0).0[0];
                        t.travel(g, stop - front, &mut steer, false);
                        let now = t.carriage_ends(g, 0).0[0];
                        assert!((now - stop).abs() < 1.0e-6, "{now}");
                    });
                    assert!(disassemble(&mut lv, STATION, None));
                });
                assert_eq!(state_at(&mut s, [13, 65, 0]).as_deref(), Some(CLOSE));
            },
        );
    }

    #[test]
    fn a_landed_bogey_merges_its_data_over_the_entity_s_own_on_its_own_type() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_landed_bogey_merges_its_data_over_the_entity_s_own_on_its_own_type",
            || {
                let (mut s, world) = rig();
                let existing = Compound::from([
                    (
                        BOGEY_DATA_KEY.into(),
                        Tag::Compound(Compound::from([
                            ("Own".into(), Tag::String("landed".into())),
                            ("Paint".into(), Tag::Int(1)),
                        ])),
                    ),
                    ("Keep".into(), Tag::String("yes".into())),
                ]);
                s.with_entity([15, 65, 0], FANCY, *FANCY_KIND.get().unwrap(), existing);
                let data = Compound::from([
                    (BOGEY_STYLE_KEY.into(), Tag::String("mymod:fancy".into())),
                    ("Paint".into(), Tag::Int(7)),
                    ("UpsideDown".into(), Tag::Byte(0)),
                ]);
                let record = AddonBogey {
                    block: "mymod:fancy_bogey".into(),
                    style: "mymod:fancy".into(),
                    state: FANCY.into(),
                    carried: None,
                    model: FANCY.into(),
                    shown: None,
                    data: super::super::saved::compound_to_bytes(&data),
                    physical: true,
                };
                with_test_world(world, || {
                    let mut lv = s.level();
                    landed(&mut lv, [15, 65, 0], &record);
                });
                let whole = &s.entity_data[&[15, 65, 0]];
                assert_eq!(whole.get(&"Keep".into()), Some(&Tag::String("yes".into())));
                let Some(Tag::Compound(bogey)) = whole.get(&BOGEY_DATA_KEY.into()) else {
                    panic!("{whole:?}");
                };
                assert_eq!(
                    bogey.get(&"Own".into()),
                    Some(&Tag::String("landed".into()))
                );
                assert_eq!(bogey.get(&"Paint".into()), Some(&Tag::Int(7)));
                assert_eq!(
                    bogey.get(&BOGEY_STYLE_KEY.into()),
                    Some(&Tag::String("mymod:fancy".into()))
                );
                assert_eq!(bogey.get(&"UpsideDown".into()), Some(&Tag::Byte(0)));
            },
        );
    }

    #[test]
    fn an_unknown_style_is_kept_through_assembly_save_and_landing_without_the_default() {
        isolated_assembly(
            "glue::trains::bogeys::tests::an_unknown_style_is_kept_through_assembly_save_and_landing_without_the_default",
            || {
                let (mut s, world) = rig();
                let data = style_data("othermod:gone", &[("Rust", Tag::Byte(1))]);
                bogey(&mut s, 15, WIDE, data.clone());
                s.place([15, 66, 0], TRAIN_CONTROLS);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    let record = train_bogeys()[0].addon.clone().unwrap();
                    assert_eq!(
                        (record.block.as_str(), record.style.as_str()),
                        ("mymod:wide_bogey", "othermod:gone")
                    );
                    assert_eq!(record.state, WIDE);
                    assert_eq!(train_bogeys()[0].spacing, 3.0);

                    // Saved and read back by the next run of the server: the same record.
                    let trains = with_world(|w| w.railway.trains.clone()).unwrap();
                    let list = trains_to_nbt(&*lv.host, &trains, &mut |_| Vec::new(), &|_| None);
                    let saved = Compound::from([("trains".into(), list.clone())]);
                    let read = trains_from_nbt(&*lv.host, 0, &saved);
                    assert_eq!(read[0].0.train.bogeys, trains[0].train.bogeys);
                    assert_eq!(read[0].0.cars, trains[0].cars);
                    let again = trains_to_nbt(
                        &*lv.host,
                        &[read[0].0.clone()],
                        &mut |_| Vec::new(),
                        &|_| None,
                    );
                    assert_eq!(again, list);
                    assert!(disassemble(&mut lv, STATION, None));
                });
                let landed = &s.entity_data[&[15, 65, 0]];
                assert_eq!(
                    landed.get(&BOGEY_DATA_KEY.into()),
                    data.get(&BOGEY_DATA_KEY.into())
                );
                assert_eq!(state_at(&mut s, [15, 65, 0]).as_deref(), Some(WIDE));
            },
        );
    }

    #[test]
    fn a_train_turned_a_quarter_lands_its_addon_bogey_turned() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_train_turned_a_quarter_lands_its_addon_bogey_turned",
            || {
                let (mut s, world) = rig();
                bogey(&mut s, 15, WIDE, style_data("mymod:wide", &[]));
                s.place([15, 66, 0], TRAIN_CONTROLS);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    // Its carriage now a quarter turn from the way it faced when assembled.
                    with_world(|w| w.railway.trains[0].heading = [0, 1]);
                    assert!(disassemble(&mut lv, STATION, None));
                });
                let landed: Vec<_> = (13..=17)
                    .flat_map(|x| (-2..=2).map(move |z| [x, 65, z]))
                    .filter_map(|p| Some((p, state_at(&mut s, p)?)))
                    .filter(|(_, t)| t.starts_with("mymod:wide_bogey"))
                    .collect();
                assert_eq!(landed.len(), 1, "{landed:?}");
                assert_eq!(landed[0].1, WIDE_Z);
                let data = &s.entity_data[&landed[0].0];
                assert_eq!(
                    data.get(&BOGEY_DATA_KEY.into()),
                    style_data("mymod:wide", &[]).get(&BOGEY_DATA_KEY.into())
                );
            },
        );
    }

    /// `allowsSingleBogeyCarriage`: the station takes nothing and says so.
    #[test]
    fn a_bogey_for_pairs_carries_no_carriage_alone() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_bogey_for_pairs_carries_no_carriage_alone",
            || {
                let (mut s, world) = rig();
                for r in BOGEYS.write().unwrap().iter_mut() {
                    r.geometry = r.geometry.clone().in_pairs();
                }
                s.place([15, 65, 0], SMALL_BOGEY);
                s.place([15, 66, 0], TRAIN_CONTROLS);
                bogey(&mut s, 19, WIDE, Compound::new());
                s.place([19, 66, 0], STONE);
                with_test_world(world, || {
                    assert!(!assemble(&mut s.level(), STATION));
                    let said = failure(0, STATION).map(|f| (f.key, f.carriage));
                    let why = "create.train_assembly.single_bogey_carriage";
                    assert_eq!(said, Some((why.to_owned(), 2)));
                    assert_eq!(state_at(&mut s, [19, 65, 0]).as_deref(), Some(WIDE));
                    // A block joins it to Create's bogey, on which the carriage may stand.
                    for x in 16..19 {
                        s.place([x, 66, 0], STONE);
                    }
                    assert!(assemble(&mut s.level(), STATION));
                    assert_eq!(train_bogeys().len(), 2);
                });
            },
        );
    }

    /// A style's renderer draws its bogeys in place of their block, told its data and the wheels'
    /// turn; its sound and particles are the style's, and an unregistered style's all the
    /// default's.
    #[test]
    fn a_styles_renderer_sound_and_particles_are_its_bogeys() {
        use crate::glue::contraptions::recorded::Recorder;
        use crate::platform::testing::FakeHost;
        fn render(draw: &mut dyn BlockEntityDrawContext, b: &BogeyRender<'_>) {
            assert!(b.in_contraption);
            assert_eq!(b.data.get(&"Paint".into()), Some(&Tag::Int(3)));
            draw.push();
            draw.rotate_about([1.0, 0.0, 0.0], b.wheel_angle, [0.0; 3]);
        }
        fn dust(r: &mut dyn Registrar) -> ParticleOptions {
            let key = r.particle_key("minecraft:dust");
            ParticleOptions::dust(key, [1.0, 0.0, 0.0], 2.0)
        }
        fn broken(_: &mut dyn BlockEntityDrawContext, _: &BogeyRender<'_>) {
            panic!("the addon's own mistake");
        }
        isolated_assembly(
            "glue::trains::bogeys::tests::a_styles_renderer_sound_and_particles_are_its_bogeys",
            || {
                let (_s, _world) = TestServer::with_extra_states(&[], &STATES, |r| {
                    setup(r);
                    let style = api::Style::new(
                        vec![(Size::Large, "mymod:wide_bogey".into())],
                        "mymod:group",
                    )
                    .with_sound("mymod:hum")
                    .with_particles("mymod:dust", "mymod:steam");
                    api::register_style(r, "mymod:loud", style).unwrap();
                    // The last of the two calls counts.
                    let blocks = || vec![(Size::Large, "mymod:wide_bogey".to_owned())];
                    let red = dust(r);
                    let options =
                        api::Style::new(blocks(), "mymod:group").with_particles("No id", "Neither");
                    let options = options.with_particle_options(red.clone(), red.clone());
                    api::register_style(r, "mymod:red", options.clone()).unwrap();
                    let plain = options.with_particles("mymod:dust", "mymod:steam");
                    api::register_style(r, "mymod:plain", plain).unwrap();
                    let renderer = |r: &mut dyn Registrar, style, size| {
                        api::register_renderer(r, style, size, render)
                    };
                    assert_eq!(renderer(r, "mymod:loud", Size::Large), Ok(()));
                    let id = || "mymod:loud".to_owned();
                    assert_eq!(
                        renderer(r, "mymod:loud", Size::Large),
                        Err(RegisterError::Duplicate { id: id() })
                    );
                    assert_eq!(
                        renderer(r, "mymod:loud", Size::Small),
                        Err(RegisterError::UnknownStyle { id: id() })
                    );
                    api::register_renderer(r, "mymod:fancy", Size::Large, broken).unwrap();
                    // The block's own default style, which a style not registered is drawn as.
                    api::register_renderer(r, "mymod:wide", Size::Large, render).unwrap();
                });
                let data = Compound::from([("Paint".into(), Tag::Int(3))]);
                let told = |style: &str| BogeyLook {
                    block: "mymod:wide_bogey".into(),
                    style: style.into(),
                    data: super::super::saved::compound_to_bytes(&data),
                };
                let loud = look(&told("mymod:loud"));
                assert_eq!(loud.sound, "mymod:hum");
                let red = look(&told("mymod:red")).particles.unwrap();
                assert!(red.iter().all(|p| p.scale == 2.0), "{red:?}");
                assert_eq!(look(&told("mymod:plain")).particles, loud.particles);
                let gone = look(&told("mymod:gone"));
                assert_eq!(gone.sound, STOCK_SOUND);
                assert!(gone.particles.is_some() && gone.particles != loud.particles);
                assert_eq!(gone.coupling, STOCK_COUPLING);

                let host = FakeHost::new();
                let drawn = |look: &Look| {
                    let mut out = Recorder::new(&host, 0, 0, 0.0);
                    let did = look.draw(&mut out, BogeySize::Large, -30.0);
                    (did, out.finish().lines())
                };
                let (did, lines) = drawn(&loud);
                assert!(did);
                // What it left pushed is popped, and it leaves nothing unlit.
                let turned = "rotate [1.0, 0.0, 0.0] -30 [0.0, 0.0, 0.0]";
                assert_eq!(lines, ["push", turned, "pop", "unlit false"]);
                assert!(!loud.draws(BogeySize::Small));
                assert!(look(&told("mymod:wide")).draws(BogeySize::Large));
                assert!(gone.draws(BogeySize::Large));
                assert_eq!(drawn(&gone), drawn(&loud));
                let short = look(&told("mymod:short"));
                assert_eq!(drawn(&short), (false, Vec::new()));

                // On a carriage it stands for the block's model, after the pose.
                let model = crate::platform::LevelHost::block_state(&host, [0, 0, 0]);
                let posed = |look: Look| {
                    let frame = create_engine::train_controls::Frame {
                        pivot: [0.0; 3],
                        yaw: 0.0,
                        pitch: 0.0,
                        heading: [0, 1],
                    };
                    let bogey = super::super::client::Bogey {
                        size: BogeySize::Large,
                        look: Some(std::sync::Arc::new(look)),
                        model,
                        frame,
                        wheel: -30.0,
                    };
                    let mut out = Recorder::new(&host, 0, 0, 0.0);
                    super::super::structure_renderer::draw_bogey(&mut out, [0.0; 3], &bogey);
                    out.finish().lines()
                };
                let drawn_so = posed(look(&told("mymod:loud")));
                assert!(drawn_so.contains(&turned.to_owned()));
                assert!(!drawn_so.contains(&"other".to_owned()));
                let own_block = posed(short);
                assert!(own_block.contains(&"other".to_owned()));

                let fancy = look(&told("mymod:fancy"));
                assert!(fancy.draws(BogeySize::Large));
                assert!(!drawn(&fancy).0);
                assert!(!fancy.draws(BogeySize::Large), "dropped");
            },
        );
    }

    #[test]
    fn a_bogey_that_does_not_resolve_assembles_nothing_and_says_why_once() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_bogey_that_does_not_resolve_assembles_nothing_and_says_why_once",
            || {
                let (mut s, world) = rig();
                s.place([15, 65, 0], SMALL_BOGEY);
                s.place([15, 66, 0], TRAIN_CONTROLS);
                with_test_world(world, || {
                    // A missing default style, a block named under two sizes, and a style
                    // without a block of the bogey's size.
                    for (state, data, why) in [
                        (
                            ORPHAN,
                            Compound::new(),
                            "default style `mymod:gone` is not registered",
                        ),
                        (
                            TORN,
                            Compound::new(),
                            "names bogey `mymod:torn_bogey` under another size",
                        ),
                        (
                            LITTLE,
                            style_data("mymod:fancy", &[]),
                            "style `mymod:fancy` has no block",
                        ),
                    ] {
                        bogey(&mut s, 19, state, data);
                        s.place([19, 66, 0], STONE);
                        let mut lv = s.level();
                        for _ in 0..2 {
                            assert!(!assemble(&mut lv, STATION), "{state}");
                        }
                        assert!(with_world(|w| w.railway.trains.is_empty()).unwrap());
                        for p in [[15, 65, 0], [19, 65, 0], [19, 66, 0]] {
                            assert_ne!(lv.block_name(p).as_deref(), Some(AIR), "{state} {p:?}");
                        }
                        let lines = warned();
                        assert_eq!(
                            lines.iter().filter(|l| l.contains(why)).count(),
                            1,
                            "{lines:?}"
                        );
                        // The station says which block it can't move.
                        let block = crate::glue::states::split(state).0.to_owned();
                        assert_eq!(
                            failure(0, STATION),
                            Some(Failure {
                                key: "create.gui.assembly.exception.unmovableBlock".into(),
                                args: vec!["19".into(), "65".into(), "0".into()],
                                block: Some(block),
                                carriage: -1,
                            }),
                            "{state}"
                        );
                    }
                });
            },
        );
    }

    #[test]
    fn a_train_whose_bogey_mod_is_gone_keeps_it_and_stands() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_train_whose_bogey_mod_is_gone_keeps_it_and_stands",
            || {
                let (mut s, world) = rig();
                bogey(
                    &mut s,
                    15,
                    WIDE,
                    style_data("mymod:wide", &[("Paint", Tag::Int(3))]),
                );
                s.place([15, 66, 0], TRAIN_CONTROLS);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    let trains = with_world(|w| w.railway.trains.clone()).unwrap();
                    let list = trains_to_nbt(&*lv.host, &trains, &mut |_| Vec::new(), &|_| None);
                    // The same save, with the bogey of a mod this game doesn't have.
                    let gone = rename(&list, "mymod:wide_bogey", "gonemod:bogey");
                    let saved = Compound::from([("trains".into(), gone.clone())]);
                    let read = trains_from_nbt(&*lv.host, 0, &saved);
                    let t = &read[0].0;
                    let b = &t.train.bogeys[0];
                    let record = b.addon.as_deref().unwrap();
                    assert!(!record.physical && record.shown.is_none() && record.carried.is_none());
                    assert_eq!(record.block, "gonemod:bogey");
                    assert_eq!(record.style, "mymod:wide");
                    assert_eq!(
                        record.data,
                        trains[0].train.bogeys[0].addon.as_ref().unwrap().data
                    );
                    // Its saved geometry, no stock size's.
                    assert_eq!((b.radius, b.spacing), (0.5, 3.0));
                    assert!(t.train.immobile());
                    // Saved again it is the same.
                    let again = trains_to_nbt(
                        &*lv.host,
                        std::slice::from_ref(t),
                        &mut |_| Vec::new(),
                        &|_| None,
                    );
                    assert_eq!(addon_records(&again), addon_records(&gone));
                });
            },
        );
    }

    #[test]
    fn a_save_from_before_addon_bogeys_reads_and_writes_create_s_bogeys_as_it_was() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_save_from_before_addon_bogeys_reads_and_writes_create_s_bogeys_as_it_was",
            || {
                let (mut s, world) = rig();
                s.place([15, 65, 0], SMALL_BOGEY);
                s.place([15, 66, 0], TRAIN_CONTROLS);
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, STATION));
                    let trains = with_world(|w| w.railway.trains.clone()).unwrap();
                    let list = trains_to_nbt(&*lv.host, &trains, &mut |_| Vec::new(), &|_| None);
                    assert!(addon_records(&list).is_empty());
                    let mut legacy = list.clone();
                    if let Tag::List(l) = &mut legacy
                        && let Some(Tag::Compound(c)) = l.first_mut()
                    {
                        c.insert("bogeys".into(), Tag::IntArray(vec![1]));
                    }
                    let read = trains_from_nbt(
                        &*lv.host,
                        0,
                        &Compound::from([("trains".into(), legacy.clone())]),
                    );
                    assert_eq!(read[0].0.train.bogeys, [Bogey::LARGE]);
                    let again = trains_to_nbt(
                        &*lv.host,
                        &[read[0].0.clone()],
                        &mut |_| Vec::new(),
                        &|_| None,
                    );
                    assert_eq!(again, legacy);
                });
            },
        );
    }

    /// `list` with every string `from` in its trains' addon bogey records made `to`.
    fn rename(list: &Tag, from: &str, to: &str) -> Tag {
        let mut list = list.clone();
        if let Tag::List(trains) = &mut list {
            for t in trains {
                let Tag::Compound(t) = t else { continue };
                let Some(Tag::List(records)) = t.get_mut(&"addon_bogeys".into()) else {
                    continue;
                };
                for r in records {
                    let Tag::Compound(r) = r else { continue };
                    for key in ["Block", "State", "Model"] {
                        if let Some(Tag::String(v)) = r.get(&key.into()) {
                            let v = v.to_string_lossy().replace(from, to);
                            r.insert(key.into(), Tag::String(v.as_str().into()));
                        }
                    }
                }
            }
        }
        list
    }

    fn addon_records(list: &Tag) -> Vec<Tag> {
        let Tag::List(trains) = list else {
            return Vec::new();
        };
        trains
            .iter()
            .filter_map(|t| match t {
                Tag::Compound(t) => match t.get(&"addon_bogeys".into()) {
                    Some(Tag::List(l)) => Some(l.clone()),
                    _ => None,
                },
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// A bogey runs on its style's track, else its block's, assembled and read back from a save.
    #[test]
    fn a_bogey_runs_on_the_track_its_style_or_its_block_names() {
        isolated_assembly(
            "glue::trains::bogeys::tests::a_bogey_runs_on_the_track_its_style_or_its_block_names",
            || {
                let (s, _world) = rig();
                let track = |t: &str| track_type(t);
                let narrow = RunsOn {
                    track: track("mymod:narrow"),
                    also: Vec::new(),
                    routes: vec![track("mymod:narrow"), track("create:standard")],
                };
                let of = |state: &str, data: Option<Compound>| {
                    let state = s.state(state);
                    let Placed::Bogey(bogey) = placed(&s, state, || data) else {
                        panic!("no bogey");
                    };
                    let record = (**bogey.addon.as_ref().unwrap()).clone();
                    let (size, radius, spacing) = (bogey.size, bogey.radius, bogey.spacing);
                    assert_eq!(loaded(&s, size, radius, spacing, record), bogey);
                    bogey.runs_on.as_deref().cloned()
                };
                // Its block's, its default style's, and Create's for one that names none.
                assert_eq!(of(SHORT, None), Some(narrow.clone()));
                assert_eq!(of(LONG, None), Some(narrow.clone()));
                assert_eq!(of(WIDE, None), None);
                // Another style's over its block's; the block's for one no mod registered.
                let long = style_data("mymod:long", &[]);
                assert_eq!(of(FANCY, Some(long.clone())), Some(narrow.clone()));
                let gone = style_data("mymod:gone", &[]);
                assert_eq!(of(SHORT, Some(gone.clone())), Some(narrow.clone()));
                // The default style's, where that is what names it.
                assert_eq!(of(LONG, Some(gone.clone())), Some(narrow));
                // A block's own for a style over the style's, the last one given.
                let rack = RunsOn {
                    track: track("mymod:rack"),
                    also: vec![track("mymod:narrow")],
                    routes: vec![track("mymod:rack")],
                };
                assert_eq!(of(WIDE, Some(long)), Some(rack.clone()));
                // Over its block's too, and a style no mod registered is the default one, whatever
                // the block says of it.
                assert_eq!(of(LITTLE, None), Some(rack.clone()));
                assert_eq!(of(LITTLE, Some(gone)), Some(rack));
                assert_eq!(Bogey::SMALL.runs_on, None);
            },
        );
    }
}
