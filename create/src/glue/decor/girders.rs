//! Metal girders and girder encased shafts (`GirderBlock`, `GirderEncasedShaftBlock`): what they
//! read of the blocks beside them, their shape after a neighbour changed, their placement, and a
//! shaft used on a girder.
//!
//! Other mods' girder families (`create::api::blocks::register_girder`, as Bits n' Bobs'
//! weathered girder subclasses both classes) act as Create's two blocks, so the rules here are
//! theirs too; girders of every family join each other. What makes one block another stays in
//! its family: a shaft makes a girder its own family's encased shaft and the wrench gives that
//! girder back, the placement helper places the held family's girder, and the wrench pairs a
//! girder's bracket only with the girder of its own family beyond.

use super::super::server::ServerLevel;
use super::super::states;
use super::{add, block_of, flag, prop, with, with_props};
use crate::glue::faces::{self, Support};
use crate::glue::outline::Lines;
use crate::platform::{
    BlockKey, BlockPart, BlockShapeKind, BlockState, ClientHost, CrosshairTarget, Host, LevelHost,
    LevelRef, LevelTicksHost, PrepareRenderBuffersEvent, Registrar, UpdateShapeEvent,
};
use create_engine::Block;
use create_engine::decor::{self, GirderFamily, GirderPiece, STOCK_GIRDERS, Side};
use create_engine::kinetics::{Axis, Dir};
use create_engine::outline::{Corners, Outliner};
use create_engine::parts::StateInfo;
use std::cell::RefCell;
use std::sync::RwLock;

/// Another mod's girder family: its girder and girder encased shaft blocks, and the girder's
/// item id. Family `n` is `FAMILIES[n - 1]`; Create's own is [`STOCK_GIRDERS`]. `active` is
/// whether both blocks read as Create's girder blocks at world open ([`check`]).
struct Family {
    plain: BlockKey,
    encased: BlockKey,
    item: String,
    active: bool,
}

static FAMILIES: RwLock<Vec<Family>> = RwLock::new(Vec::new());

/// Forgets the families of an earlier registration (a second game in the process).
pub(super) fn forget_families() {
    FAMILIES.write().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Records another mod's girder family: the girder `plain` (its item with the same id) and its
/// encased shaft `encased`, which already act as Create's. Registration only.
pub(crate) fn add_family(r: &mut dyn Registrar, plain: &str, encased: &str) {
    let family = Family {
        plain: r.block_key(plain),
        encased: r.block_key(encased),
        item: plain.to_owned(),
        active: true,
    };
    FAMILIES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(family);
    super::place::finish_placing(r, plain);
}

/// Checks each registered family when a world opens: both halves must have read as Create's girder
/// and girder encased shaft. A family with either half failed is off: it is no family in this
/// world (no shaft, placement helper or wrench pairing through it), and the log says why.
pub(super) fn check() {
    for family in FAMILIES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .iter_mut()
    {
        let plain = states::aliased_key(family.plain) == Some(Block::MetalGirder);
        let encased = states::aliased_key(family.encased) == Some(Block::MetalGirderEncasedShaft);
        family.active = plain && encased;
        if !family.active {
            log::warn!(
                "create: girder family {} is off: its girder and encased shaft don't both act as Create's",
                family.item
            );
        }
    }
}

/// The family of a girder or girder encased shaft block `key`; None for any other block or an
/// inactive family.
fn family_of(key: BlockKey) -> Option<GirderFamily> {
    if key == states::key(Block::MetalGirder) || key == states::key(Block::MetalGirderEncasedShaft)
    {
        return Some(STOCK_GIRDERS);
    }
    let families = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    let i = families
        .iter()
        .position(|f| f.active && (f.plain == key || f.encased == key))?;
    GirderFamily::try_from(i + 1).ok()
}

/// The girder (`encased` false) or girder encased shaft block of `family`.
fn family_block(family: GirderFamily, encased: bool) -> Option<BlockKey> {
    if family == STOCK_GIRDERS {
        return Some(states::key(if encased {
            Block::MetalGirderEncasedShaft
        } else {
            Block::MetalGirder
        }));
    }
    let families = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    let f = families.get(usize::from(family).checked_sub(1)?)?;
    f.active
        .then_some(if encased { f.encased } else { f.plain })
}

/// The family whose girder item is `item`; None for an item that is no girder.
fn item_family(item: &str) -> Option<GirderFamily> {
    if item == "create:metal_girder" {
        return Some(STOCK_GIRDERS);
    }
    let families = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    let i = families.iter().position(|f| f.active && f.item == item)?;
    GirderFamily::try_from(i + 1).ok()
}

/// The state of block `key` with `props` (`BlockHelper.copyProperties` onto its default).
fn state_of(
    host: &dyn crate::platform::Host,
    key: BlockKey,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    let base = host.block_state_default(key)?;
    super::with_props(host, base, props)
}

/// What a girder at `pos` reads of the block on side `d` (`GirderBlock.updateState`,
/// `updateVerticalProperty`, `isConnected`).
pub(super) fn side(lv: &ServerLevel<'_>, pos: [i32; 3], d: Dir) -> Side {
    let p = add(pos, d);
    let bracket = with(lv.dim, |x| x.brackets.get(&p).copied()).is_some_and(|b| b.facing == d);
    side_in(&*lv.host, lv.level, pos, d, bracket)
}

/// Whether `GirderBlock.updateShape` finds no support shape on side `d`.
fn support_empty(lv: &ServerLevel<'_>, pos: [i32; 3], d: Dir) -> bool {
    !faces::collides(lv.level, &*lv.host, add(pos, d))
}

/// [`side`] on either side of the game; `bracket`: a bracket on the block there faces `d`.
pub(super) fn side_in(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    d: Dir,
    bracket: bool,
) -> Side {
    let p = add(pos, d);
    let Some(state) = level.block_state(host, p) else {
        return Side::default();
    };
    beside(host, level, state, p, d, bracket)
}

/// The girders and girder encased shafts of every family.
pub(super) fn blocks() -> Vec<BlockKey> {
    let stock = [Block::MetalGirder, Block::MetalGirderEncasedShaft];
    let mut blocks: Vec<BlockKey> = stock.into_iter().filter_map(states::key_of).collect();
    let families = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    blocks.extend(families.iter().flat_map(|f| [f.plain, f.encased]));
    blocks
}

/// [`side_in`] for a block of a structure, `state` being the block beside the girder on side `d`.
/// A shape that asks its level finds nothing around it.
pub(super) fn side_riding(
    host: &dyn Host,
    level: LevelRef,
    state: BlockState,
    d: Dir,
    bracket: bool,
) -> Side {
    const NOWHERE: [i32; 3] = [0, i32::MIN / 2, 0];
    beside(host, level, state, NOWHERE, d, bracket)
}

/// The block `state` at `at` beside a girder on side `d`
/// (`isFaceFull(blockState.getShape(..)) && blockState.isSolid()`).
fn beside(
    host: &dyn Host,
    level: LevelRef,
    state: BlockState,
    at: [i32; 3],
    d: Dir,
    bracket: bool,
) -> Side {
    let text = super::state_text(host, state);
    let shape = crate::glue::block_shape(level, host, state, at, BlockShapeKind::Outline)
        .unwrap_or_default();
    let full_face = create_engine::shapes::face_full(&shape, d.opposite())
        && crate::platform::HostBlockStates::block_states(host).is_solid(state) == Some(true);
    side_of(d, state, &text, shape.is_empty(), bracket, full_face)
}

/// The sides `GirderBlock.isConnected` asks of the girder or encased shaft `state`: a girder's
/// `x` and `z`, an encased shaft's across its shaft. None for any other block.
pub(super) fn sides_held(host: &dyn Host, state: BlockState) -> Option<decor::Girder> {
    let is = |k: &str, v: &str| prop(host, state, k).as_deref() == Some(v);
    let (x, z) = match crate::glue::client_state(host, state)?.0 {
        Block::MetalGirder => (is("x", "true"), is("z", "true")),
        Block::MetalGirderEncasedShaft => (!is("axis", "x"), !is("axis", "z")),
        _ => return None,
    };
    Some(decor::Girder {
        axis: Axis::Y,
        x,
        z,
        top: false,
        bottom: false,
    })
}

/// A girder side from the neighbour's state text and what the level says of it: `empty` (its
/// shape has no box), `bracket` (a bracket on it facing `d`) and `full_face` (a full face
/// toward `pos`).
fn side_of(
    d: Dir,
    state: BlockState,
    text: &str,
    empty: bool,
    bracket: bool,
    full_face: bool,
) -> Side {
    let (name, props) = states::split(text);
    let get = |k: &str| props.iter().find(|(a, _)| *a == k).map(|(_, v)| *v);
    // `instanceof GirderBlock` / `GirderEncasedShaftBlock`: Create's or another family's.
    let role = name
        .strip_prefix("create:")
        .and_then(Block::from_name)
        .or_else(|| states::aliased(state));
    let piece = match role {
        Some(Block::MetalGirder) => Some(GirderPiece::Beam {
            x: get("x") == Some("true"),
            z: get("z") == Some("true"),
        }),
        Some(Block::MetalGirderEncasedShaft) => {
            Some(GirderPiece::Encased(if get("axis") == Some("x") {
                Axis::X
            } else {
                Axis::Z
            }))
        }
        _ => None,
    };
    let placard_toward = name == "create:placard"
        && get("facing")
            .and_then(super::dir_named)
            .map(|f| decor::connected_direction(get("face").unwrap_or(""), f))
            == Some(d);
    // `NixieTubeBlock.getFacing`.
    let nixie_toward = role.is_some_and(create_engine::display::is_nixie)
        && match get("face") {
            Some("ceiling") => Some(Dir::Down),
            Some("floor") => Some(Dir::Up),
            _ => get("facing").and_then(super::dir_named),
        } == Some(d);
    let holds = d.axis() == Axis::Y
        && (get("up") == Some("true")
            || states::acts_as(state, Block::DisplayBoard)
            || (name.ends_with("lantern")
                && get("hanging").is_some_and(|h| (h == "true") == (d == Dir::Down)))
            || (name.ends_with("chain") && get("axis") == Some("y"))
            || (get("face") == Some("ceiling") && d == Dir::Down)
            || (get("face") == Some("floor") && d == Dir::Up));
    Side {
        air: crate::glue::is_air(name),
        toward: bracket || placard_toward || nixie_toward,
        holds,
        full_face,
        empty,
        chute_down: (name == "create:chute" && get("facing") == Some("down"))
            || name == "create:smart_chute",
        ..Side::default()
    }
    .with_piece(piece)
}

/// [`side`] from a shape update's level view, which tells collision shapes alone, so `empty` is
/// that one's. None when the view cannot read it: the state is then left as it was.
fn side_at(level: &dyn LevelHost, dim: usize, pos: [i32; 3], d: Dir) -> Option<Side> {
    let p = add(pos, d);
    let state = level.block_state(p)?;
    let text = level.state_string(state).unwrap_or_default();
    let empty = level.collision_shape(p)?.is_empty();
    let outline_only = |n: &str| n.ends_with("_leaves") || n == "minecraft:honey_block";
    let full_face = (faces::sturdy_in(level, p, d.opposite(), Support::Full)?
        || outline_only(states::split(&text).0))
        && level.block_states().is_solid(state) == Some(true);
    let bracket = with(dim, |x| x.brackets.get(&p).copied()).is_some_and(|b| b.facing == d);
    Some(side_of(d, state, &text, empty, bracket, full_face))
}

/// A girdable track (Create's own or an active addon material's) above beside `pos` across `d`'s
/// axis, running along it (`TrackShape.XO` / `ZO`), as `read` answers each cell there.
fn track_across(
    pos: [i32; 3],
    d: Dir,
    read: impl Fn([i32; 3]) -> Option<(bool, Option<String>)>,
) -> bool {
    let axis = d.axis();
    if axis == Axis::Y {
        return false;
    }
    let across = if axis == Axis::X { Axis::Z } else { Axis::X };
    let want = if axis == Axis::X { "xo" } else { "zo" };
    [true, false].into_iter().any(|positive| {
        let p = add(
            [pos[0], pos[1] + 1, pos[2]],
            Dir::from_axis(across, positive),
        );
        read(p).is_some_and(|(track, shape)| track && shape.as_deref() == Some(want))
    })
}

/// [`track_across`] from the world.
pub(super) fn track_beside(lv: &ServerLevel<'_>, pos: [i32; 3], d: Dir) -> bool {
    track_across(pos, d, |p| {
        let state = lv.block_state(p)?;
        let host = &*lv.host;
        Some((
            crate::glue::trains::tracks::is_track_state(host, state),
            prop(host, state, "shape"),
        ))
    })
}

/// [`track_across`] from a shape update's level view.
fn track_beside_at(level: &dyn LevelHost, pos: [i32; 3], d: Dir) -> bool {
    track_across(pos, d, |p| {
        let state = level.block_state(p)?;
        let shape = level.state_string(state).and_then(|text| {
            let (_, props) = states::split(&text);
            props
                .iter()
                .find(|(k, _)| *k == "shape")
                .map(|(_, v)| (*v).to_owned())
        });
        Some((
            states::level_block(level, state) == Some(create_engine::Block::Track),
            shape,
        ))
    })
}

fn girder_of(info: &StateInfo, props: &dyn Fn(&str) -> bool) -> decor::Girder {
    decor::Girder {
        axis: info.axis.unwrap_or(Axis::Y),
        x: props("x"),
        z: props("z"),
        top: props("top"),
        bottom: props("bottom"),
    }
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

/// The girder at `pos` takes `g`'s properties.
pub(super) fn set_girder(lv: &mut ServerLevel<'_>, pos: [i32; 3], g: decor::Girder) {
    set_girder_with(lv, pos, g, super::super::server::update_all());
}

/// The girder at `pos` takes `g`'s properties, set with `flags`.
fn set_girder_with(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    g: decor::Girder,
    flags: crate::platform::BlockUpdateFlags,
) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let next = with_props(
        &*lv.host,
        state,
        &[
            ("axis", axis_name(g.axis)),
            ("x", flag(g.x)),
            ("z", flag(g.z)),
            ("top", flag(g.top)),
            ("bottom", flag(g.bottom)),
        ],
    );
    if let Some(next) = next
        && next != state
    {
        lv.set_state(pos, next, flags);
    }
}

/// `GirderBlock.getStateForPlacement`, after the girder is placed: its axis from the clicked
/// face, then every side.
pub(super) fn place(lv: &mut ServerLevel<'_>, pos: [i32; 3], clicked: Dir) {
    let g = decor::placement(clicked, |d| side(lv, pos, d), |d| track_beside(lv, pos, d));
    set_girder(lv, pos, g);
}

/// A girder or encased shaft shapes itself again after its neighbours changed: every side, as
/// `updateFromNeighbourShapes` does for a placement or a lost bracket.
pub(super) fn reshape(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let Some((block, info)) = block_of(lv.block(pos)) else {
        return;
    };
    let host = &*lv.host;
    let text = super::state_text(host, state);
    let (_, own) = states::split(&text);
    let props = |k: &str| own.iter().any(|(a, v)| *a == k && *v == "true");
    let support_empty = |d: Dir| support_empty(lv, pos, d);
    match block {
        Block::MetalGirder => {
            let mut g = girder_of(&info, &props);
            for d in Dir::ALL {
                g = decor::update_shape(
                    g,
                    d,
                    |d| side(lv, pos, d),
                    support_empty,
                    |d| track_beside(lv, pos, d),
                );
            }
            set_girder(lv, pos, g);
        }
        Block::MetalGirderEncasedShaft => {
            let was = (props("top"), props("bottom"));
            let mut tb = was;
            for d in [Dir::Up, Dir::Down] {
                tb = decor::encased_vertical(tb, d, &side(lv, pos, d), support_empty(d));
            }
            if tb != was
                && let Some(next) =
                    with_props(host, state, &[("top", flag(tb.0)), ("bottom", flag(tb.1))])
            {
                lv.put(pos, next);
            }
        }
        _ => {}
    }
}

/// A girder's or encased shaft's shape after the neighbour on one side changed
/// (`GirderBlock.updateShape`, `GirderEncasedShaftBlock.updateShape`).
pub(super) struct GirderPart;

#[crate::platform::sunrise_part]
impl BlockPart for GirderPart {
    fn update_shape(
        &self,
        level: &mut dyn LevelTicksHost,
        event: &mut UpdateShapeEvent,
    ) -> Option<BlockState> {
        let view: &dyn LevelHost = level;
        let (block, info) = states::level_info(view, event.state)?;
        let dim = super::super::world::level_index(event.dimension.key().id())?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let changed = Dir::ALL[event.direction as usize];
        let text = view.state_string(event.state).unwrap_or_default();
        let (_, own) = states::split(&text);
        let props = |k: &str| own.iter().any(|(a, v)| *a == k && *v == "true");
        let set = |props: &[(&str, &str)]| {
            props
                .iter()
                .try_fold(event.state, |s, (k, v)| view.state_with_property(s, k, v))
        };
        let next = (|| -> Option<BlockState> {
            match block {
                Block::MetalGirder => {
                    let [a, b] = [true, false].map(|p| Dir::from_axis(changed.axis(), p));
                    let [sa, sb] = [side_at(view, dim, pos, a)?, side_at(view, dim, pos, b)?];
                    let side = |d: Dir| if d == a { sa } else { sb };
                    let g = decor::update_shape(
                        girder_of(&info, &props),
                        changed,
                        side,
                        |d| side(d).air || side(d).empty,
                        |d| track_beside_at(view, pos, d),
                    );
                    set(&[
                        ("axis", axis_name(g.axis)),
                        ("x", flag(g.x)),
                        ("z", flag(g.z)),
                        ("top", flag(g.top)),
                        ("bottom", flag(g.bottom)),
                    ])
                }
                Block::MetalGirderEncasedShaft if changed.axis() == Axis::Y => {
                    let held = side_at(view, dim, pos, changed)?;
                    let (top, bottom) = decor::encased_vertical(
                        (props("top"), props("bottom")),
                        changed,
                        &held,
                        held.air || held.empty,
                    );
                    set(&[("top", flag(top)), ("bottom", flag(bottom))])
                }
                Block::MetalGirderEncasedShaft => Some(event.state),
                _ => None,
            }
        })();
        // Answering skips the block's own `updateShape`, so its water tick is scheduled here
        // (`Fluids.WATER.getTickDelay`: 5), even when a neighbour cannot be read.
        if props("waterlogged") {
            level.schedule_fluid_tick(pos, "minecraft:water", 5);
        }
        next
    }
}

/// The girders and encased shafts beside `pos` shape themselves again (a bracket came or went:
/// `updateNeighbourShapes`).
pub(super) fn around(dim: usize, pos: [i32; 3]) {
    with(dim, |d| {
        for side in Dir::ALL {
            d.girder_checks.push(add(pos, side));
        }
    });
}

/// `GirderBlock.useItemOn` with a shaft: the encased shaft state `state` becomes (its axis from
/// the click, its top, bottom and water kept), or None when the girder's family is off or the
/// encased block can't take Create's properties.
pub(super) fn encased_state(
    lv: &ServerLevel<'_>,
    state: BlockState,
    clicked: Dir,
) -> Option<BlockState> {
    let host = &*lv.host;
    let get = |k: &str| prop(host, state, k).unwrap_or_else(|| "false".into());
    let axis = decor::encased_axis(get("x") == "true", clicked);
    let encased = family_of(state.block()).and_then(|f| family_block(f, true))?;
    state_of(
        host,
        encased,
        &[
            ("axis", axis_name(axis)),
            ("top", &get("top")),
            ("bottom", &get("bottom")),
            ("waterlogged", &get("waterlogged")),
        ],
    )
}

/// Writes `next` (from [`encased_state`]) at `pos` with the netherite block's hit sound.
pub(super) fn encase(lv: &mut ServerLevel<'_>, pos: [i32; 3], next: BlockState) {
    if crate::glue::items::wrench::switch_state(lv, pos, next) {
        lv.block_sound("minecraft:block.netherite_block.hit", pos, 0.5, 1.25);
    }
}

/// `GirderWrenchBehavior.getDirectionAndAction`: the girder at `pos`, which of its ends up or
/// down a wrench on it at `point` changes, and whether the end of the girder beyond, one of its
/// own family (`AllBlocks.METAL_GIRDER.has(other)`), changes too.
fn wrenched(
    host: &dyn Host,
    state_at: &dyn Fn([i32; 3]) -> Option<BlockState>,
    pos: [i32; 3],
    point: [f64; 3],
) -> Option<(decor::Girder, Dir, bool)> {
    let girder = |p| {
        let state = state_at(p)?;
        let family = family_of(state.block())?;
        let set = |k: &str| prop(host, state, k).as_deref() == Some("true");
        let axis = match prop(host, state, "axis").as_deref() {
            Some("x") => Axis::X,
            Some("z") => Axis::Z,
            _ => Axis::Y,
        };
        (family_block(family, false) == Some(state.block())).then(|| {
            let girder = decor::Girder {
                axis,
                x: set("x"),
                z: set("z"),
                top: set("top"),
                bottom: set("bottom"),
            };
            (family, girder)
        })
    };
    let (family, g) = girder(pos)?;
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    let other = |d: Dir| {
        let (f, o) = girder(add(pos, d))?;
        decor::wrench_pairs(family, f).then_some((o.x, o.z))
    };
    let (side, pair) = decor::girder_wrench(&g, hit, other)?;
    Some((g, side, pair))
}

thread_local! {
    static OUTLINE: RefCell<Outliner<(), Corners>> = RefCell::default();
}

pub(super) fn client_forget() {
    OUTLINE.take();
}

/// `GirderWrenchBehavior.tick`: with the wrench in the main hand, the end of the girder looked at
/// that it would change is outlined, unless the player sneaks.
pub(super) fn client_tick(host: &dyn ClientHost) {
    let aimed = || {
        let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
            return None;
        };
        let player = host.local_player()?;
        if !crate::glue::interaction::wrench_in_hand(host)
            || crate::glue::items::sneaking(host, player)
        {
            return None;
        }
        let level = host.level(host.dimension())?;
        let pos = [pos.x, pos.y, pos.z];
        let state_at = |p| level.block_state(host, p);
        let (_, side, pair) = wrenched(host, &state_at, pos, hit.point)?;
        Some(decor::girder_wrench_box(pos, side, pair))
    };
    let shown = aimed();
    OUTLINE.with_borrow_mut(|o| {
        if let Some(bb) = shown {
            o.show((), bb, 1);
        }
        o.tick();
    });
}

pub(super) fn prepare_render_buffers(event: &mut PrepareRenderBuffersEvent<'_>) {
    let mut lines = Lines::default();
    OUTLINE.with_borrow(|o| lines.outliner(o, event, 1.0 / 32.0, 0x7F_7F7F));
    lines.prepare(event);
}

/// `GirderWrenchBehavior.handleClick`: the wrench toggles the girder's top or bottom bracket on
/// the side nearest the hit, and the girder beyond's opposite one when they pair
/// (`setBlock(.., 2 | 16)`: no neighbour updates).
pub(super) fn wrench(lv: &mut ServerLevel<'_>, pos: [i32; 3], point: [f64; 3]) {
    let state_at = |p| lv.block_state(p);
    let Some((g, d, pair)) = wrenched(&*lv.host, &state_at, pos, point) else {
        return;
    };
    let mut g = g;
    if d == Dir::Up {
        g.top = !g.top;
    } else {
        g.bottom = !g.bottom;
    }
    // `setBlock(.., 2 | 16)`: its clients told, no neighbour updated.
    let flags =
        crate::platform::BlockUpdateFlags::CLIENTS | crate::platform::BlockUpdateFlags::KNOWN_SHAPE;
    set_girder_with(lv, pos, decor::girder_post_process(g), flags);
    let beyond = add(pos, d);
    if pair && let Some((Block::MetalGirder, info)) = block_of(lv.block(beyond)) {
        let Some(state) = lv.block_state(beyond) else {
            return;
        };
        let text = super::state_text(&*lv.host, state);
        let (_, own) = states::split(&text);
        let props = |k: &str| own.iter().any(|(a, v)| *a == k && *v == "true");
        let mut o = girder_of(&info, &props);
        if d == Dir::Up {
            o.bottom = !o.bottom;
        } else {
            o.top = !o.top;
        }
        set_girder_with(lv, beyond, decor::girder_post_process(o), flags);
    }
}

/// `GirderEncasedShaftBlock.onWrenched`: its family's girder (`getRotatedBlockState`: beams
/// across the shaft, its top, bottom and water kept), the turning sound, and the shaft back to a
/// player outside creative.
pub(super) fn unencase(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let host = &*lv.host;
    let get = |k: &str| prop(host, state, k).unwrap_or_else(|| "false".into());
    let shaft = if get("axis") == "x" { Axis::X } else { Axis::Z };
    let g = decor::unencased(shaft, get("top") == "true", get("bottom") == "true");
    let Some(plain) = family_of(state.block()).and_then(|f| family_block(f, false)) else {
        return;
    };
    let Some(next) = state_of(
        host,
        plain,
        &[
            ("x", flag(g.x)),
            ("z", flag(g.z)),
            ("axis", axis_name(g.axis)),
            ("top", flag(g.top)),
            ("bottom", flag(g.bottom)),
            ("waterlogged", &get("waterlogged")),
        ],
    ) else {
        return;
    };
    lv.put(pos, next);
    crate::glue::items::wrench::rotate_sound(lv, pos);
    if !super::creative(&*lv.host, player)
        && let Some(shaft) = super::stack_of(&*lv.host, "create:shaft", 1)
    {
        crate::glue::items::give_back(lv.host, player, shaft);
    }
}

/// `GirderPlacementHelper.canExtendToward` ([`decor::extends_toward`]) of the block at `pos`:
/// false for one that is no girder of any family.
fn can_extend_toward(lv: &ServerLevel<'_>, pos: [i32; 3], side: Dir) -> bool {
    let Some((block, info)) = block_of(lv.block(pos)) else {
        return false;
    };
    let piece = match block {
        Block::MetalGirder => {
            let Some(state) = lv.block_state(pos) else {
                return false;
            };
            let host = &*lv.host;
            GirderPiece::Beam {
                x: prop(host, state, "x").as_deref() == Some("true"),
                z: prop(host, state, "z").as_deref() == Some("true"),
            }
        }
        Block::MetalGirderEncasedShaft => GirderPiece::Encased(info.axis.unwrap_or(Axis::Y)),
        _ => return false,
    };
    decor::extends_toward(piece, side)
}

/// Whether `item` on the girder `state` extends its line (`GirderPlacementHelper`'s item and
/// state predicates, [`decor::helper_applies`]).
pub(super) fn helps(item: &str, state: BlockState) -> bool {
    family_of(state.block()).is_some_and(|f| decor::helper_applies(item_family(item), f))
}

/// `GirderPlacementHelper.getOffset` and `PlacementOffset.placeInWorld`: a girder item on a
/// girder goes past the girders in line with it on the side nearest the hit (within
/// `placementAssistRange`, 4 more with an extendo grip), along that way, shaped by its
/// neighbours (`updateFromNeighbourShapes`). None: no place (the click goes on as usual).
pub(super) fn helper(
    lv: &mut ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    click: &crate::platform::BlockClick<'_>,
) -> Option<crate::platform::InteractionResult> {
    let (at, d) = target(lv, player, click.pos, click.hit.point)?;
    let family = lv
        .block_state(click.pos)
        .and_then(|s| family_of(s.block()))?;
    let plain = family_block(family, false)?;
    let axis = d.axis();
    let state = state_of(
        &*lv.host,
        plain,
        &[
            ("axis", axis_name(axis)),
            ("x", flag(axis == Axis::X)),
            ("z", flag(axis == Axis::Z)),
        ],
    )?;
    let placed = crate::glue::interaction::helpers::place_in_world(lv, player, click, at, state);
    if placed == crate::platform::InteractionResult::Success {
        reshape(lv, at);
    }
    Some(placed)
}

/// `GirderPlacementHelper.getOffset`: where a girder item clicked at `point` on the girder at
/// `pos` goes, and the way it extends.
fn target(
    lv: &ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    point: [f64; 3],
) -> Option<([i32; 3], Dir)> {
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    let range = crate::glue::interaction::helpers::assist_range(lv, player);
    let dirs = create_engine::place::ordered_by_distance(hit, |d| can_extend_toward(lv, pos, d));
    for d in dirs {
        let mut poles = 0;
        let mut at = add(pos, d);
        while can_extend_toward(lv, at, d) {
            poles += 1;
            at = add(at, d);
        }
        if poles >= range || !lv.free(at) {
            continue;
        }
        return Some((at, d));
    }
    None
}

/// The girder helper's target for the indicator: a girder item on a girder, and the state it
/// takes there (`withAxis`, then `updateFromNeighbourShapes`), for its ghost.
pub(crate) fn helper_target(
    lv: &ServerLevel<'_>,
    player: crate::platform::PlayerRef,
    pos: [i32; 3],
    point: [f64; 3],
    item: &str,
) -> Option<crate::glue::interaction::HelperTarget> {
    let state = lv.block_state(pos)?;
    if block_of(lv.block(pos)).map(|b| b.0) != Some(Block::MetalGirder) || !helps(item, state) {
        return None;
    }
    let (at, d) = target(lv, player, pos, point)?;
    let axis = d.axis();
    let mut g = decor::Girder {
        axis,
        x: axis == Axis::X,
        z: axis == Axis::Z,
        top: false,
        bottom: false,
    };
    for d in Dir::ALL {
        g = decor::update_shape(
            g,
            d,
            |d| side(lv, at, d),
            |d| {
                let x = side(lv, at, d);
                x.air || x.empty
            },
            |d| track_beside(lv, at, d),
        );
    }
    let props = [
        ("axis", axis_name(g.axis)),
        ("x", flag(g.x)),
        ("z", flag(g.z)),
        ("top", flag(g.top)),
        ("bottom", flag(g.bottom)),
    ];
    Some((at, props.map(|(k, v)| (k, v.to_owned())).to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::prelude::PlayersHost as _;

    /// A beam along x, a cross, and a beam along z, of each family: the same properties.
    const STOCK: [&str; 3] = [
        "create:metal_girder[axis=x,bottom=false,top=false,waterlogged=false,x=true,z=false]",
        "create:metal_girder[axis=z,bottom=false,top=false,waterlogged=false,x=true,z=true]",
        "create:metal_girder[axis=z,bottom=false,top=false,waterlogged=false,x=false,z=true]",
    ];
    const ADDON: [&str; 3] = [
        "addon:girder[axis=x,bottom=false,top=false,waterlogged=false,x=true,z=false]",
        "addon:girder[axis=z,bottom=false,top=false,waterlogged=false,x=true,z=true]",
        "addon:girder[axis=z,bottom=false,top=false,waterlogged=false,x=false,z=true]",
    ];
    const STOCK_SHAFT: &str =
        "create:metal_girder_encased_shaft[axis=z,bottom=false,top=false,waterlogged=false]";
    const ADDON_SHAFT: &str = "addon:girder_shaft[axis=z,bottom=false,top=false,waterlogged=false]";
    const PLAYER: u128 = 0x51;

    /// Registers the addon family `addon:girder`/`addon:girder_shaft` with its shaft type.
    fn register_addon_family(r: &mut dyn Registrar) {
        crate::glue::kinetics::register_kinetics(r);
        let kind = r
            .block_entity_type("addon:girder_shaft")
            .blocks(&["addon:girder_shaft"])
            .build();
        crate::api::blocks::register_girder(r, "addon:girder", "addon:girder_shaft", &kind)
            .unwrap();
    }

    /// Create's girders beside an addon's family registered with
    /// `create::api::blocks::register_girder`, its refusals checked on the way.
    fn family_rig() -> (TestServer, create_engine::world::CreateWorld) {
        let extra: Vec<(&'static str, u16)> = [STOCK, ADDON]
            .into_iter()
            .flat_map(|set| set.into_iter().enumerate().map(|(i, t)| (t, i as u16)))
            .chain([(STOCK_SHAFT, 0), (ADDON_SHAFT, 0)])
            .collect();
        let (server, world) = TestServer::with_extra_states(&[], &extra, |r| {
            use crate::api::blocks::{FamilyError, register_girder};
            crate::glue::kinetics::register_kinetics(r);
            let kind = r
                .block_entity_type("addon:girder_shaft")
                .blocks(&["addon:girder_shaft"])
                .build();
            let own = crate::glue::kinetics::kind().unwrap();
            assert_eq!(
                register_girder(r, "addon:girder", "addon:girder_shaft", &own),
                Err(FamilyError::ConflictingRole {
                    id: "addon:girder_shaft".into()
                })
            );
            assert_eq!(
                register_girder(r, "addon:girder", "addon:girder", &kind),
                Err(FamilyError::Duplicate {
                    id: "addon:girder".into()
                })
            );
            assert_eq!(
                register_girder(r, "create:girder", "addon:girder_shaft", &kind),
                Err(FamilyError::ReservedNamespace {
                    id: "create:girder".into()
                })
            );
            register_girder(r, "addon:girder", "addon:girder_shaft", &kind).unwrap();
            assert_eq!(
                register_girder(r, "addon:girder", "addon:other_shaft", &kind),
                Err(FamilyError::ConflictingRole {
                    id: "addon:girder".into()
                })
            );
        });
        check();
        (server, world)
    }

    /// `NixieTubeBlock.getFacing`: a girder holds on to a tube standing off it.
    #[test]
    fn a_nixie_tube_facing_away_holds_a_girder() {
        isolated_assembly(
            "glue::decor::girders::tests::a_nixie_tube_facing_away_holds_a_girder",
            nixies,
        );
    }

    fn nixies() {
        let (s, _) = family_rig();
        let state = s.state(STOCK[0]);
        for (face, facing, toward) in [
            ("wall", "east", Dir::East),
            ("wall_reversed", "north", Dir::North),
            ("floor", "east", Dir::Up),
            ("ceiling", "east", Dir::Down),
        ] {
            let text = format!("create:red_nixie_tube[face={face},facing={facing}]");
            for d in Dir::ALL {
                let side = side_of(d, state, &text, false, false, false);
                assert_eq!(side.toward, d == toward, "{text} {d:?}");
            }
        }
    }

    /// `GirderBlock.updateShape` across families: a cross of one family keeps its beam while a
    /// beam of the other joins it, loses it when that beam goes, and stays its own block.
    #[test]
    fn girders_of_both_families_join_and_lose_support() {
        isolated_assembly(
            "glue::decor::girders::tests::girders_of_both_families_join_and_lose_support",
            || {
                let (mut s, world) = family_rig();
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    let east = add(pos, Dir::East);
                    for (cross, beam, lone) in [
                        (ADDON[1], STOCK[0], ADDON[2]),
                        (STOCK[1], ADDON[0], STOCK[2]),
                    ] {
                        s.place(pos, cross);
                        s.place(east, beam);
                        assert_eq!(side(&s.level(), pos, Dir::East).girder, Some((true, false)));
                        assert_eq!(side(&s.level(), east, Dir::West).girder, Some((true, true)));
                        reshape(&mut s.level(), pos);
                        assert_eq!(s.level().block_state(pos), Some(s.state(cross)), "{cross}");
                        s.place(east, "minecraft:air");
                        reshape(&mut s.level(), pos);
                        assert_eq!(s.level().block_state(pos), Some(s.state(lone)), "{cross}");
                    }
                    // An encased shaft of either family reads as one beside a girder.
                    for shaft in [ADDON_SHAFT, STOCK_SHAFT] {
                        s.place(east, shaft);
                        assert_eq!(side(&s.level(), pos, Dir::East).encased, Some(Axis::Z));
                    }
                });
            },
        );
    }

    /// `GirderBlock.useItemOn` with a shaft and `GirderEncasedShaftBlock.onWrenched`: each family
    /// becomes its own encased shaft and back, the shaft given back each time.
    #[test]
    fn a_shaft_goes_in_and_out_of_its_own_family() {
        isolated_assembly(
            "glue::decor::girders::tests::a_shaft_goes_in_and_out_of_its_own_family",
            || {
                let (mut s, world) = family_rig();
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    let pos = [0, 64, 0];
                    for (beam, shaft) in [(ADDON[0], ADDON_SHAFT), (STOCK[0], STOCK_SHAFT)] {
                        s.place(pos, beam);
                        let state = s.state(beam);
                        let next = encased_state(&s.level(), state, Dir::Up).unwrap();
                        encase(&mut s.level(), pos, next);
                        assert_eq!(s.level().block_state(pos), Some(s.state(shaft)), "{beam}");
                        unencase(&mut s.level(), player, pos);
                        assert_eq!(s.level().block_state(pos), Some(s.state(beam)), "{beam}");
                    }
                    assert_eq!(s.carried(PLAYER), [("create:shaft".to_owned(), 2)]);
                });
            },
        );
    }

    /// A family whose girder reads as Create's but whose encased shaft fails at world open is
    /// off: a survival shaft click on its girder takes no shaft and writes nothing, and the
    /// placement helper doesn't extend it.
    #[test]
    fn a_half_failed_family_takes_no_shaft() {
        const BAD_SHAFT: &str = "addon:girder_shaft[axis=z,top=false,waterlogged=false]";
        isolated_assembly(
            "glue::decor::girders::tests::a_half_failed_family_takes_no_shaft",
            || {
                let extra: Vec<(&'static str, u16)> = [STOCK, ADDON]
                    .into_iter()
                    .flat_map(|set| set.into_iter().enumerate().map(|(i, t)| (t, i as u16)))
                    .chain([(STOCK_SHAFT, 0), (BAD_SHAFT, 0)])
                    .collect();
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, register_addon_family);
                check();
                crate::glue::world::with_test_world(world, || {
                    let plain = s.state(ADDON[0]);
                    let shaft = s.state(BAD_SHAFT);
                    assert_eq!(states::aliased_key(plain.block()), Some(Block::MetalGirder));
                    assert_eq!(states::aliased_key(shaft.block()), None);
                    assert_eq!(family_of(plain.block()), None);
                    assert_eq!(family_of(shaft.block()), None);
                    assert!(!helps("addon:girder", plain));
                    assert_eq!(encased_state(&s.level(), plain, Dir::Up), None);

                    s.join(PLAYER);
                    let pos = [0, 64, 0];
                    s.place(pos, ADDON[0]);
                    let stack = s.stack("create:shaft", 2);
                    let uses: &[crate::glue::trains::test_server::BlockUse] =
                        &[crate::glue::decor::clicks::use_item];
                    let result =
                        s.click(PLAYER, Some(&stack), (pos, Dir::Up, [0.5, 65.0, 0.5]), uses);
                    assert_eq!(result, crate::platform::InteractionResult::Success);
                    assert_eq!(s.level().block_state(pos), Some(plain));
                    assert_eq!(s.carried(PLAYER), [("create:shaft".to_owned(), 2)]);
                });
            },
        );
    }

    /// A family whose encased shaft reads as Create's but whose girder fails at world open is off:
    /// wrenching the encased shaft writes nothing and gives no shaft back.
    #[test]
    fn a_half_failed_family_leaves_its_encased_shaft_unwrenched() {
        const BAD_PLAIN: &str = "addon:girder[axis=x,x=true,z=false]";
        isolated_assembly(
            "glue::decor::girders::tests::a_half_failed_family_leaves_its_encased_shaft_unwrenched",
            || {
                let extra: Vec<(&'static str, u16)> = STOCK
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| (t, i as u16))
                    .chain([(BAD_PLAIN, 0), (STOCK_SHAFT, 0), (ADDON_SHAFT, 0)])
                    .collect();
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &extra, register_addon_family);
                check();
                crate::glue::world::with_test_world(world, || {
                    let encased = s.state(ADDON_SHAFT);
                    assert_eq!(
                        states::aliased_key(encased.block()),
                        Some(Block::MetalGirderEncasedShaft)
                    );
                    assert_eq!(states::aliased_key(s.state(BAD_PLAIN).block()), None);
                    assert_eq!(family_of(encased.block()), None);
                    assert_eq!(encased_state(&s.level(), encased, Dir::Up), None);

                    s.join(PLAYER);
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    let pos = [0, 64, 0];
                    s.place(pos, ADDON_SHAFT);
                    unencase(&mut s.level(), player, pos);
                    assert_eq!(s.level().block_state(pos), Some(encased));
                    assert!(s.carried(PLAYER).is_empty());
                });
            },
        );
    }

    /// `GirderPlacementHelper`'s predicates: each family's item extends its own girders only.
    #[test]
    fn the_placement_helper_keeps_to_its_family() {
        isolated_assembly(
            "glue::decor::girders::tests::the_placement_helper_keeps_to_its_family",
            || {
                let (s, world) = family_rig();
                crate::glue::world::with_test_world(world, || {
                    let (stock, addon) = (s.state(STOCK[0]), s.state(ADDON[0]));
                    assert!(helps("create:metal_girder", stock));
                    assert!(helps("addon:girder", addon));
                    assert!(!helps("create:metal_girder", addon));
                    assert!(!helps("addon:girder", stock));
                    assert!(!helps("create:shaft", stock));
                    assert_eq!(family_block(1, true), Some(s.state(ADDON_SHAFT).block()));
                    assert_eq!(family_of(s.state(ADDON_SHAFT).block()), Some(1));
                });
            },
        );
    }

    fn family_refusals_without_create(r: &mut dyn Registrar) {
        use crate::api::blocks::{FamilyError, register_girder};
        let kind = r
            .block_entity_type("addon:girder_shaft")
            .blocks(&["addon:girder_shaft"])
            .build();
        assert_eq!(
            register_girder(r, "addon:girder", "addon:girder_shaft", &kind),
            Err(FamilyError::NoCreate)
        );
    }

    #[test]
    fn girder_family_registration_without_create_is_refused() {
        isolated_assembly(
            "glue::decor::girders::tests::girder_family_registration_without_create_is_refused",
            || {
                let _ = TestServer::with_carts(&[], family_refusals_without_create);
            },
        );
    }

    fn family_refusals(r: &mut dyn Registrar) {
        use crate::api::blocks::{FamilyError, acts_as, register_bracket, register_girder};
        use crate::api::kinetics::register_part;
        use crate::api::processing::{Process, ProcessingQuery, register_belt_processing};
        crate::glue::kinetics::register_kinetics(r);
        let kind = r
            .block_entity_type("addon:girder_shaft")
            .blocks(&["addon:girder_shaft"])
            .build();
        let invalid = |id: &str| FamilyError::InvalidId { id: id.into() };
        let reserved = |id: &str| FamilyError::ReservedNamespace { id: id.into() };
        let conflict = |id: &str| FamilyError::ConflictingRole { id: id.into() };
        assert_eq!(
            register_girder(r, "Bad Girder", "addon:girder_shaft", &kind),
            Err(invalid("Bad Girder"))
        );
        assert_eq!(
            register_girder(r, "addon:girder", "Bad Shaft", &kind),
            Err(invalid("Bad Shaft"))
        );
        assert_eq!(
            register_girder(r, "minecraft:girder", "addon:girder_shaft", &kind),
            Err(reserved("minecraft:girder"))
        );
        assert_eq!(
            register_girder(r, "addon:girder", "create:girder_shaft", &kind),
            Err(reserved("create:girder_shaft"))
        );
        assert_eq!(
            register_bracket(r, "Bad Bracket"),
            Err(invalid("Bad Bracket"))
        );
        assert_eq!(
            register_bracket(r, "create:bracket"),
            Err(reserved("create:bracket"))
        );

        // A kinetic part or belt machine has a role already.
        let part_kind = r
            .block_entity_type("addon:part_kind")
            .blocks(&["addon:part"])
            .build();
        assert_eq!(register_part(r, "addon:part", &part_kind, |_| None), Ok(()));
        assert_eq!(
            register_girder(r, "addon:part", "addon:girder_shaft", &kind),
            Err(conflict("addon:part"))
        );
        assert_eq!(
            register_girder(r, "addon:girder", "addon:part", &kind),
            Err(conflict("addon:part"))
        );
        assert_eq!(
            register_bracket(r, "addon:part"),
            Err(conflict("addon:part"))
        );
        fn pass(_: &mut ProcessingQuery<'_>) -> Process {
            Process::Pass
        }
        assert_eq!(register_belt_processing("addon:press", pass), Ok(()));
        assert_eq!(
            register_girder(r, "addon:press", "addon:girder_shaft", &kind),
            Err(conflict("addon:press"))
        );
        assert_eq!(
            register_bracket(r, "addon:press"),
            Err(conflict("addon:press"))
        );

        // A block acting as one of Create's is not another family's.
        let alias_kind = r
            .block_entity_type("addon:alias_kind")
            .blocks(&["addon:alias"])
            .build();
        assert_eq!(
            acts_as(r, "addon:alias", &alias_kind, "create:shaft"),
            Ok(())
        );
        assert_eq!(
            register_girder(r, "addon:alias", "addon:girder_shaft", &kind),
            Err(conflict("addon:alias"))
        );
        assert_eq!(
            register_bracket(r, "addon:alias"),
            Err(conflict("addon:alias"))
        );

        // One call naming one block twice, and a bracket registered twice.
        assert_eq!(
            register_girder(r, "addon:both", "addon:both", &kind),
            Err(FamilyError::Duplicate {
                id: "addon:both".into()
            })
        );
        assert_eq!(register_bracket(r, "addon:bracket"), Ok(()));
        assert_eq!(
            register_bracket(r, "addon:bracket"),
            Err(FamilyError::Duplicate {
                id: "addon:bracket".into()
            })
        );
        // A bracket block is no girder family's block either.
        assert_eq!(
            register_girder(r, "addon:bracket", "addon:girder_shaft", &kind),
            Err(conflict("addon:bracket"))
        );
        assert_eq!(
            register_girder(r, "addon:girder_b", "addon:bracket", &kind),
            Err(conflict("addon:bracket"))
        );

        // An addon redstone link or spout target has a role too, and a link's block entity type
        // is no shaft type.
        let link_kind = r
            .block_entity_type("addon:link_kind")
            .blocks(&["addon:link"])
            .build();
        assert_eq!(
            crate::api::links::register_link(r, "addon:link", &link_kind, |_| None),
            Ok(())
        );
        assert_eq!(
            register_girder(r, "addon:link", "addon:girder_shaft", &kind),
            Err(conflict("addon:link"))
        );
        assert_eq!(
            register_bracket(r, "addon:link"),
            Err(conflict("addon:link"))
        );
        assert_eq!(
            register_girder(
                r,
                "addon:link_girder",
                "addon:link_girder_shaft",
                &link_kind
            ),
            Err(conflict("addon:link_girder_shaft"))
        );
        let spout = crate::api::spouting::Behaviour::new(|_, _, _| 0);
        assert_eq!(
            crate::api::spouting::register_block("addon:mould", spout),
            Ok(())
        );
        assert_eq!(
            register_girder(r, "addon:mould", "addon:girder_shaft", &kind),
            Err(conflict("addon:mould"))
        );
        assert_eq!(
            register_bracket(r, "addon:mould"),
            Err(conflict("addon:mould"))
        );

        // The shaft type must not be Create's or a kinetic part's.
        let own = crate::glue::kinetics::kind().unwrap();
        assert_eq!(
            register_girder(r, "addon:g2", "addon:g2_shaft", &own),
            Err(conflict("addon:g2_shaft"))
        );
        assert_eq!(
            register_girder(r, "addon:g2", "addon:g2_shaft", &part_kind),
            Err(conflict("addon:g2_shaft"))
        );

        // A registered family keeps its blocks.
        let good = r
            .block_entity_type("addon:good_shaft")
            .blocks(&["addon:good_shaft"])
            .build();
        assert_eq!(
            register_girder(r, "addon:good_girder", "addon:good_shaft", &good),
            Ok(())
        );
        assert_eq!(
            register_girder(r, "addon:good_girder", "addon:other_shaft", &good),
            Err(conflict("addon:good_girder"))
        );
        assert_eq!(
            register_girder(r, "addon:other_girder", "addon:good_shaft", &good),
            Err(conflict("addon:good_shaft"))
        );
        assert_eq!(
            register_bracket(r, "addon:good_girder"),
            Err(conflict("addon:good_girder"))
        );
    }

    #[test]
    fn family_registrations_refuse_bad_ids_duplicates_and_conflicting_roles() {
        isolated_assembly(
            "glue::decor::girders::tests::family_registrations_refuse_bad_ids_duplicates_and_conflicting_roles",
            || {
                let _ = TestServer::with_carts(&[], family_refusals);
            },
        );
    }

    #[test]
    fn a_girder_holds_an_addon_display_board_above_and_below() {
        isolated_assembly(
            "glue::decor::girders::tests::a_girder_holds_an_addon_display_board_above_and_below",
            || {
                let extra = [
                    (
                        "create:display_board[down=false,facing=north,up=false,waterlogged=false]",
                        0,
                    ),
                    (
                        "addon:display_board[down=false,facing=north,up=false,waterlogged=false,finish=bare]",
                        0,
                    ),
                    (
                        "addon:other[down=false,facing=north,up=false,waterlogged=false]",
                        0,
                    ),
                ];
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    let _ = registrar.block_key("addon:other");
                    states::add_alias(registrar, "addon:display_board", Block::DisplayBoard)
                        .unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    let pos = [0, 64, 0];
                    for (board, expected) in
                        [(extra[0].0, true), (extra[1].0, true), (extra[2].0, false)]
                    {
                        for d in [Dir::Up, Dir::Down] {
                            server.place(add(pos, d), board);
                            assert_eq!(side(&server.level(), pos, d).holds, expected);
                        }
                        server.place(add(pos, Dir::North), board);
                        assert!(!side(&server.level(), pos, Dir::North).holds);
                    }
                });
            },
        );
    }

    /// `GirderWrenchBehavior.tick`: only with the wrench in the main hand, and not sneaking.
    #[test]
    fn the_wrench_outlines_the_end_it_would_change() {
        isolated_assembly(
            "glue::decor::girders::tests::the_wrench_outlines_the_end_it_would_change",
            || {
                const POS: [i32; 3] = [0, 64, 0];
                let (mut s, world) = TestServer::with_create(&[(STOCK[0], 0)], &["create:wrench"]);
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    crate::glue::deployer_clicks::place(&mut s, POS, STOCK[0]);
                    let target = CrosshairTarget::Block {
                        pos: crate::platform::BlockPos::new(0, 64, 0),
                        state: s.state(STOCK[0]),
                        hit: crate::platform::BlockHit::new([0.5, 64.9, 0.2], [0, 0, -1], false),
                    };
                    let player = s.player(PLAYER).unwrap();
                    let wrench = s.stack("create:wrench", 1);
                    let mut client = crate::glue::interaction::TestClient {
                        server: s,
                        player,
                        head: None,
                        main_hand: None,
                        target: Some(target),
                    };
                    let shown = |c: &crate::glue::interaction::TestClient| {
                        client_forget();
                        client_tick(c);
                        OUTLINE.with_borrow(|o| o.drawn(0.0).map(|(bb, _)| *bb).next())
                    };
                    assert_eq!(shown(&client), None);
                    client.main_hand = Some(wrench);
                    let end = decor::girder_wrench_box(POS, Dir::Up, false);
                    assert_eq!(shown(&client), Some(end));
                    client.server.sneaking = true;
                    assert_eq!(shown(&client), None);
                });
            },
        );
    }
}
