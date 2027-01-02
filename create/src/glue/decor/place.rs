//! Create's placement of its decorative blocks: `getStateForPlacement` where the placement
//! context is enough (desk bell, item hatch, cardboard, nozzle), and what follows a placement
//! from an item where the template's own placement runs first (placards and clipboards turned,
//! a clipboard keeping its pages, girders joining their neighbours, a large water wheel's room,
//! a peculiar bell looking under itself).

use super::super::persist;
use super::super::server::ServerLevel;
use super::super::states;
use super::{add, block_of, creative, dir, flag, girders, prop, with, with_props};
use crate::glue::faces::{self, Support};
use crate::platform::{
    BlockFace, BlockState, Hand, HostBlockStates, HostSide, InteractionResult, ItemPart, ItemStack,
    LevelHost, OnBlockPlacedByEvent, PlayerRef, Registrar, ServerHost, SoundSource,
    StateForPlacementEvent, Text, UseOnEvent,
};
use create_engine::Block;
use create_engine::decor;
use create_engine::kinetics::{Axis, Dir};

const STANDS: [(Block, Stands); 12] = [
    (Block::AnalogLever, Stands::Attached),
    (Block::PoweredLatch, Stands::Diode),
    (Block::PoweredToggleLatch, Stands::Diode),
    (Block::PulseExtender, Stands::Diode),
    (Block::PulseRepeater, Stands::Diode),
    (Block::PulseTimer, Stands::Diode),
    (Block::ControllerRail, Stands::Rail),
    (Block::CartAssembler, Stands::Rail),
    (Block::PeculiarBell, Stands::Bell),
    (Block::HauntedBell, Stands::Bell),
    (Block::MechanicalHarvester, Stands::Actor),
    (Block::MechanicalPlough, Stands::Actor),
];

pub(super) fn register(r: &mut dyn Registrar) {
    for block in [Block::FactoryGauge, Block::Placard] {
        states::block_part(r, block, LenientSupport);
    }
    states::block_part(r, Block::Clipboard, ClipboardSupport);
    for (block, stands) in STANDS {
        states::block_part(r, block, stands);
    }
    let roller = r.item_key("create:mechanical_roller");
    r.item_part(roller, RollerItem);
    for block in [
        Block::DeskBell,
        Block::ItemHatch,
        Block::CardboardBlock,
        Block::BoundCardboardBlock,
        Block::Nozzle,
    ] {
        states::block_part(r, block, Placement);
    }
    for block in [
        Block::Placard,
        Block::Clipboard,
        Block::MetalGirder,
        Block::LargeWaterWheel,
        Block::PeculiarBell,
    ] {
        let item = r.item_key(&format!("create:{}", block.name()));
        r.item_part(item, Placed);
    }
    register_nozzle_item(r);
}

/// Registers the nozzle item's server-side ask of the source behind its placement.
pub(crate) fn register_nozzle_item(r: &mut dyn Registrar) {
    let item = r.item_key("create:nozzle");
    r.item_part(item, NozzleItem);
}

/// A nozzle item used on a block: on the server, asks the addon source behind the placement
/// for its current before [`Placement`] decides, as its placement hook only has a `LevelHost`.
struct NozzleItem;

thread_local! {
    /// The player who last used a nozzle on a block, and the hand it was in: the notice of the
    /// placement that follows names only the player.
    static USED: std::cell::Cell<Option<(u128, Hand)>> = const { std::cell::Cell::new(None) };
}

#[crate::platform::sunrise_part]
impl ItemPart for NozzleItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        USED.set(Some((event.player, event.hand)));
        let player = crate::glue::player_of(&*host, event.player)?;
        let dimension = super::player_dimension(&*host, player)?;
        let lv = ServerLevel::new(host, &dimension)?;
        let face = event.face;
        let behind = [
            event.pos[0] - face[0],
            event.pos[1] - face[1],
            event.pos[2] - face[2],
        ];
        // Placing against the clicked block puts the nozzle's back on it; replacing the
        // clicked block puts the nozzle's back on the block before it.
        for pos in [event.pos, behind] {
            crate::glue::processing::ask_registered_air_source(&lv, pos);
        }
        None
    }

    /// The placer's client predicted a refusal on an addon source, so it has neither swung the
    /// hand nor played the place sound, and the game leaves the placer out of its own.
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let used = USED.take();
        let o = dir_of(event.face).offset();
        let behind = [0, 1, 2].map(|i| event.pos[i] - o[i]);
        let on_addon_source = event
            .level
            .block_state(&*host, behind)
            .and_then(|state| host.block_state_string(state))
            .is_some_and(|text| crate::api::fan::air_source_of(states::split(&text).0).is_some());
        let Some(player) = event.placer.filter(|_| on_addon_source) else {
            return;
        };
        if crate::glue::is_fake(&*host, player) {
            return;
        }
        if let Some((_, hand)) = used.filter(|(user, _)| *user == player.uuid())
            && let Some(living) = host.living(player.entity())
        {
            living.swing(host, hand, true);
        }
        if let Some(sound) = host.block_states().sound(event.state) {
            let _ = player.play_sound(
                host,
                sound.place.as_str(),
                SoundSource::Blocks,
                (sound.volume + 1.0) / 2.0,
                sound.pitch * 0.8,
            );
        }
    }
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

fn props_on(
    level: &dyn LevelHost,
    state: BlockState,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    props
        .iter()
        .try_fold(state, |s, (k, v)| level.state_with_property(s, k, v))
}

struct Placement;

impl Placement {
    /// The nozzle `state` placed on `clicked` face: only on the front of an air current source
    /// facing the same way. `dimension` and `p` locate the block behind. A client predicts
    /// refusal for an addon source (whose callback it cannot ask); the server decides and places
    /// it.
    fn nozzle(
        &self,
        level: &dyn LevelHost,
        server: bool,
        dimension: &str,
        p: [i32; 3],
        state: BlockState,
        clicked: Dir,
    ) -> Option<Option<BlockState>> {
        let behind_state = level.block_state(p);
        let fan = behind_state
            .and_then(|state| states::level_info(level, state))
            .filter(|(b, _)| *b == Block::EncasedFan)
            .and_then(|(_, i)| i.facing);
        let behind = if fan.is_some() {
            fan
        } else {
            let addon_source = behind_state
                .and_then(|state| level.state_block(state))
                .is_some_and(|block| crate::api::fan::air_source_of(block).is_some());
            if addon_source && !server {
                return Some(None);
            }
            if addon_source {
                crate::glue::world::known_level_index(dimension)
                    .and_then(|dim| crate::glue::processing::addon_source_facing(dim, p))
            } else {
                None
            }
        };
        if !create_engine::nozzle::survives(clicked, behind) {
            return Some(None);
        }
        props_on(
            level,
            state,
            &[("facing", super::super::kinetics::dir_name(clicked))],
        )
        .map(Some)
    }
}

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Placement {
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, server) = states::level_view(level);
        let block = states::level_block(level, event.state)?;
        let c = event.context;
        let clicked = dir(c.face);
        let state = event.state;
        let placed = match block {
            // `DeskBellBlock.getStateForPlacement`: facing the clicked face.
            Block::DeskBell => props_on(
                level,
                state,
                &[("facing", super::super::kinetics::dir_name(clicked))],
            ),
            // `ItemHatchBlock.getStateForPlacement`: only on a side, facing into it.
            Block::ItemHatch => {
                if clicked.axis() == Axis::Y {
                    return Some(None);
                }
                props_on(
                    level,
                    state,
                    &[
                        (
                            "facing",
                            super::super::kinetics::dir_name(clicked.opposite()),
                        ),
                        ("open", "false"),
                    ],
                )
            }
            // `CardboardBlock.getStateForPlacement`: the player's horizontal axis.
            Block::CardboardBlock | Block::BoundCardboardBlock => {
                let (yaw, _, _) = states::placement_view(c.source);
                let axis = decor::horizontal_facing(yaw).axis();
                props_on(level, state, &[("axis", axis_name(axis))])
            }
            // `NozzleBlock.getStateForPlacement`: facing the clicked face; `canSurvive`: only on
            // the front of an air current source facing the same way: an encased fan's state,
            // or another mod's registered source, whose facing the engine last asked its
            // callback for (`None` is no source there). A client cannot ask that callback, so
            // it predicts refusal and leaves the answer to the server.
            Block::Nozzle => {
                let o = clicked.offset();
                let p = [c.pos.x - o[0], c.pos.y - o[1], c.pos.z - o[2]];
                return self.nozzle(level, server, event.dimension.key().id(), p, state, clicked);
            }
            _ => return None,
        };
        placed.map(Some)
    }
}

fn dir_of(face: BlockFace) -> Dir {
    match face {
        BlockFace::Down => Dir::Down,
        BlockFace::Up => Dir::Up,
        BlockFace::North => Dir::North,
        BlockFace::South => Dir::South,
        BlockFace::West => Dir::West,
        _ => Dir::East,
    }
}

/// Another mod's girder item `id` (`create::api::blocks::register_girder`): its girder joins its
/// neighbours after the template's placement, as Create's (`GirderBlock.getStateForPlacement`).
pub(super) fn finish_placing(r: &mut dyn Registrar, id: &str) {
    let item = r.item_key(id);
    r.item_part(item, Placed);
}

/// The items of the blocks whose placement Create finishes after the template's.
struct Placed;

#[crate::platform::sunrise_part]
impl ItemPart for Placed {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(id) = states::id(event.state) else {
            return;
        };
        let Some((block, info)) = block_of(id) else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let pos = event.pos;
        let clicked = dir_of(event.face);
        match block {
            Block::MetalGirder => girders::place(&mut lv, pos, clicked),
            Block::Placard | Block::Clipboard => {
                let placard = block == Block::Placard;
                let Some(f) = info.facing else {
                    return;
                };
                let face = prop(&*lv.host, event.state, "face").unwrap_or_default();
                let facing = decor::placed_facing(placard, &face, f);
                let written = flag(event.stack.components().is_some());
                let mut props = vec![("facing", super::super::kinetics::dir_name(facing))];
                if !placard {
                    props.push(("written", written));
                    let mut one = event.stack.clone();
                    let _ = one.set_count(1);
                    with(lv.dim, |d| d.clipboards.insert(pos, one));
                    persist::mark_pos_unsaved(lv.dim, pos);
                }
                if let Some(next) = with_props(&*lv.host, event.state, &props)
                    && next != event.state
                {
                    lv.put(pos, next);
                }
            }
            // `LargeWaterWheelBlock.getStateForPlacement`: the eight blocks around it in its
            // plane must be free.
            Block::LargeWaterWheel => {
                let Some(axis) = info.axis else {
                    return;
                };
                let fits = |lv: &ServerLevel<'_>, at: [i32; 3]| {
                    let facts = lv.host.block_states();
                    let free = |p: [i32; 3]| {
                        lv.block_state(p)
                            .is_some_and(|s| facts.replaceable(s) == Some(true))
                    };
                    create_engine::waterwheel::plane(axis)
                        .into_iter()
                        .all(|o| free([at[0] + o[0], at[1] + o[1], at[2] + o[2]]))
                };
                if !fits(&lv, pos) {
                    // `LargeWaterWheelBlockItem.place`: refused against a face across its axis,
                    // it tries once more a block further out.
                    // (The first try leaves nothing behind.)
                    let further = add(pos, clicked);
                    if clicked.axis() != axis
                        && let Some(air) = lv.host.block_state_id("minecraft:air")
                        && lv.put(pos, air)
                        && lv
                            .block_state(further)
                            .is_some_and(|s| lv.host.block_states().replaceable(s) == Some(true))
                        && fits(&lv, further)
                    {
                        lv.put(further, event.state);
                        lv.place_sound(further);
                        return;
                    }
                    refuse(&mut lv, pos, event.placer, event.stack);
                    if let Some(p) = event.placer {
                        let line = Text::translate(
                            "create.large_water_wheel.not_enough_space",
                            Vec::new(),
                        );
                        let _ = p.action_bar(&mut *lv.host, line);
                    }
                }
            }
            Block::PeculiarBell => with(lv.dim, |d| d.bell_checks.push(pos)),
            _ => {}
        }
    }
}

/// `getStateForPlacement` answered null after the template placed the block: it goes and the
/// item comes back (the placement still uses one up).
fn refuse(lv: &mut ServerLevel<'_>, pos: [i32; 3], placer: Option<PlayerRef>, stack: &ItemStack) {
    if let Some(air) = lv.host.block_state_id("minecraft:air") {
        lv.put(pos, air);
    }
    let Some(player) = placer else {
        return;
    };
    if !creative(&*lv.host, player) {
        let mut one = stack.clone();
        let _ = one.set_count(1);
        crate::glue::items::give_back(&mut *lv.host, player, one);
    }
}

/// FactoryPanelBlock and PlacardBlock.canAttachLenient: any collision behind the face.
struct LenientSupport;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for LenientSupport {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        let (_, info) = states::level_info(level, event.state)?;
        let offset = create_engine::factory::connected_direction(info.face?, info.facing?)
            .opposite()
            .offset();
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        level
            .collision_shape([0, 1, 2].map(|i| pos[i] + offset[i]))
            .map(|boxes| !boxes.is_empty())
    }
}

/// What a block of Create's that is a vanilla block's subclass needs to stand, as that class
/// asks it.
#[derive(Clone, Copy)]
pub(super) enum Stands {
    /// `FaceAttachedHorizontalDirectionalBlock`: a sturdy face behind it.
    Attached,
    /// `DiodeBlock`: a rigid top below.
    Diode,
    /// `BaseRailBlock`: the same, and where it climbs to.
    Rail,
    /// `BellBlock`: a sturdy face, or a centre to hang from.
    Bell,
    /// `AttachedActorBlock`: a solid side behind it, asked as it is placed.
    Actor,
}

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Stands {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        self.stands(level, event.state, [event.pos.x, event.pos.y, event.pos.z])
    }
}

impl Stands {
    /// None where it can't be read: the template's rule then.
    fn stands(self, level: &dyn LevelHost, state: BlockState, pos: [i32; 3]) -> Option<bool> {
        let text = level.state_string(state)?;
        let (_, props) = states::split(&text);
        let get = |k: &str| props.iter().find(|(a, _)| *a == k).map(|(_, v)| *v);
        let facing = || get("facing").and_then(super::dir_named);
        let on = |d: Dir, support| faces::sturdy_in(level, add(pos, d), d.opposite(), support);
        match self {
            Stands::Attached => {
                let (_, info) = states::level_info(level, state)?;
                let away = create_engine::factory::connected_direction(info.face?, info.facing?);
                on(away.opposite(), Support::Full)
            }
            Stands::Diode => on(Dir::Down, Support::Rigid),
            Stands::Rail => {
                let climbs = get("shape")?
                    .strip_prefix("ascending_")
                    .and_then(super::dir_named);
                let below = on(Dir::Down, Support::Rigid)?;
                let up = match climbs {
                    Some(d) => faces::sturdy_in(level, add(pos, d), Dir::Up, Support::Rigid)?,
                    None => true,
                };
                Some(below && up)
            }
            Stands::Bell => match get("attachment")? {
                "floor" => on(Dir::Down, Support::Full),
                "ceiling" => on(Dir::Up, Support::Center),
                _ => on(facing()?, Support::Full),
            },
            Stands::Actor => {
                let facing = facing()?;
                faces::solid_side_in(level, add(pos, facing.opposite()), facing)
            }
        }
    }
}

/// `RollerBlockItem.place`: a roller clicked onto a full floor goes one block above it.
struct RollerItem;

#[crate::platform::sunrise_part]
impl ItemPart for RollerItem {
    fn placement_context(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::PlacementContextEvent<'_>,
    ) -> Option<Option<crate::platform::world::snapshots::PlacementContext>> {
        let (level, _) = states::level_view(level);
        let mut context = event.context.clone();
        let pos = [context.pos.x, context.pos.y, context.pos.z];
        let (hit, at) = off_the_floor(level, pos, dir(context.face))?;
        context.hit_pos = crate::platform::BlockPos::new(hit[0], hit[1], hit[2]);
        context.pos = crate::platform::BlockPos::new(at[0], at[1], at[2]);
        context.replace_clicked = hit == at;
        Some(Some(context))
    }
}

/// `BlockPlaceContext.at` the cell above `pos`, as if clicked on `face`: that cell and where the
/// block goes, which is past it where it is taken. None where no full floor is under `pos`.
fn off_the_floor(level: &dyn LevelHost, pos: [i32; 3], face: Dir) -> Option<([i32; 3], [i32; 3])> {
    if !faces::collision_full(level, add(pos, Dir::Down), Dir::Up)? {
        return None;
    }
    let above = add(pos, Dir::Up);
    let free = level
        .block_states()
        .replaceable(level.block_state(above)?)?;
    Some((above, if free { above } else { add(above, face) }))
}

/// `ClipboardBlock.canSurvive`, which its lever template is stricter than.
struct ClipboardSupport;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for ClipboardSupport {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        clipboard_survives(level, event.state, [event.pos.x, event.pos.y, event.pos.z])
    }
}

/// Whether the block the clipboard `state` at `pos` hangs on can't be replaced.
fn clipboard_survives(level: &dyn LevelHost, state: BlockState, pos: [i32; 3]) -> Option<bool> {
    let (_, info) = states::level_info(level, state)?;
    let on = create_engine::factory::connected_direction(info.face?, info.facing?).opposite();
    let behind = level.block_state(add(pos, on))?;
    level.block_states().replaceable(behind).map(|r| !r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::Direction;

    #[test]
    fn a_clipboard_hangs_on_anything_that_is_not_replaced() {
        isolated_assembly(
            "glue::decor::place::tests::a_clipboard_hangs_on_anything_that_is_not_replaced",
            || {
                const WALL: &str =
                    "create:clipboard[face=wall,facing=east,waterlogged=false,written=false]";
                const FLOOR: &str =
                    "create:clipboard[face=floor,facing=east,waterlogged=false,written=false]";
                const CHAIN: &str = "minecraft:iron_chain[axis=y,waterlogged=false]";
                let extra = [(WALL, 0), (FLOOR, 1), (CHAIN, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("minecraft:iron_chain");
                });
                with_test_world(world, || {
                    let at = [0, 64, 0];
                    for (state, on) in [(WALL, [-1, 64, 0]), (FLOOR, [0, 63, 0])] {
                        for (block, holds) in [(CHAIN, true), ("minecraft:air", false)] {
                            s.place(on, block);
                            let state = s.state(state);
                            let held = clipboard_survives(&s.level_view(), state, at);
                            assert_eq!(held, Some(holds), "{block}");
                        }
                        s.place(on, "minecraft:air");
                    }
                });
            },
        );
    }

    const DEPOT: &str = "create:depot";
    const CASING: &str = "create:brass_casing";

    /// What Create's blocks stand on is the block's own shape: a depot, which ends three pixels
    /// below the top, is declared from a full block.
    #[test]
    fn blocks_stand_on_the_sides_a_block_has() {
        isolated_assembly(
            "glue::decor::place::tests::blocks_stand_on_the_sides_a_block_has",
            || {
                const LEVER: &str = "create:analog_lever[face=floor,facing=east,powered=false]";
                const WALL_LEVER: &str = "create:analog_lever[face=wall,facing=east,powered=false]";
                const LATCH: &str = "create:powered_latch[facing=east]";
                const RAIL: &str = "create:controller_rail[shape=north_south]";
                const CLIMBS: &str = "create:controller_rail[shape=ascending_east]";
                const BELL: &str = "create:peculiar_bell[attachment=floor,facing=east]";
                const HUNG: &str = "create:peculiar_bell[attachment=ceiling,facing=east]";
                const PLOUGH: &str = "create:mechanical_plough[facing=east]";
                const ROLLER: &str = "create:mechanical_roller[facing=east]";
                let cases = [
                    (LEVER, 0, Stands::Attached, [0, 63, 0]),
                    (WALL_LEVER, 1, Stands::Attached, [-1, 64, 0]),
                    (LATCH, 0, Stands::Diode, [0, 63, 0]),
                    (RAIL, 0, Stands::Rail, [0, 63, 0]),
                    (BELL, 0, Stands::Bell, [0, 63, 0]),
                    (PLOUGH, 0, Stands::Actor, [-1, 64, 0]),
                ];
                let more = [(CLIMBS, 1), (HUNG, 1), (ROLLER, 0), (DEPOT, 0), (CASING, 0)];
                let extra: Vec<_> = cases.iter().map(|c| (c.0, c.1)).chain(more).collect();
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| ());
                let depot = s.state(DEPOT);
                s.outlines.insert(depot, [0.0, 0.0, 0.0, 1.0, 0.8125, 1.0]);
                with_test_world(world, || {
                    let at = [0, 64, 0];
                    let put = |s: &mut TestServer, text, stands: Stands| {
                        let state = s.state(text);
                        stands.stands(&s.level_view(), state, at)
                    };
                    for (text, _, stands, on) in cases {
                        for (block, holds) in [(CASING, true), (DEPOT, false)] {
                            s.place(on, block);
                            assert_eq!(put(&mut s, text, stands), Some(holds), "{text} {block}");
                        }
                        s.place(on, "minecraft:air");
                    }
                    s.place([0, 63, 0], CASING);
                    for (block, holds) in [(CASING, true), (DEPOT, false)] {
                        s.place([1, 64, 0], block);
                        assert_eq!(put(&mut s, CLIMBS, Stands::Rail), Some(holds), "{block}");
                    }
                    s.place([0, 65, 0], DEPOT);
                    assert_eq!(put(&mut s, HUNG, Stands::Bell), Some(true));

                    let north = |s: &TestServer| off_the_floor(&s.level_view(), at, Dir::North);
                    assert_eq!(north(&s), Some(([0, 65, 0], [0, 65, -1])));
                    s.place([0, 65, 0], "minecraft:air");
                    assert_eq!(north(&s), Some(([0, 65, 0], [0, 65, 0])));
                    s.place([0, 63, 0], DEPOT);
                    assert_eq!(north(&s), None);
                });
            },
        );
    }

    /// A nozzle on another mod's registered air source: placed on its facing front while the
    /// source is off (it keeps its place and facing), refused elsewhere, and left to the server
    /// on a client.
    #[test]
    fn a_nozzle_stands_on_an_addon_air_source_facing_its_way() {
        isolated_assembly(
            "glue::decor::place::tests::a_nozzle_stands_on_an_addon_air_source_facing_its_way",
            || {
                use crate::api::fan::{AirCurrentSource, register_air_source};
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.push(("mymod:electric_fan[powered=true]", 0));
                register_air_source("mymod:electric_fan", |_| {
                    Some(AirCurrentSource::new(Direction::East, 0.0))
                })
                .unwrap();
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("mymod:electric_fan");
                });
                const SOURCE: [i32; 3] = [0, 64, 0];
                server.place(SOURCE, "mymod:electric_fan[powered=true]");
                let nozzle = server.state("create:nozzle[facing=north]");
                let nozzle_east = server.state("create:nozzle[facing=east]");
                with_test_world(world, || {
                    with_world(|w| {
                        w.set_addon_air_source(0, SOURCE, Some((Dir::East, 0.0, None)));
                    });
                    let view = server.level_view();
                    let place = |facing: Dir, server_side: bool| {
                        Placement.nozzle(
                            &view,
                            server_side,
                            "minecraft:overworld",
                            SOURCE,
                            nozzle,
                            facing,
                        )
                    };
                    // On the source's front, even off.
                    assert_eq!(place(Dir::East, true), Some(Some(nozzle_east)));
                    // Anywhere else is refused.
                    assert_eq!(place(Dir::North, true), Some(None));
                    // On a client the callback cannot be asked: it predicts refusal and the
                    // server decides.
                    assert_eq!(place(Dir::East, false), Some(None));
                    // No source now: refused.
                    with_world(|w| w.set_addon_air_source(0, SOURCE, None));
                    assert_eq!(place(Dir::East, true), Some(None));
                });
            },
        );
    }

    /// The game leaves the placer out of the place sound, which their client plays itself, but
    /// not on an addon source, where it predicted a refusal: the server plays it to them.
    #[test]
    fn the_placer_hears_a_nozzle_placed_on_an_addon_source_and_swings() {
        isolated_assembly(
            "glue::decor::place::tests::the_placer_hears_a_nozzle_placed_on_an_addon_source_and_swings",
            || {
                use crate::api::fan::{AirCurrentSource, AirSourceQuery, register_air_source};
                use crate::glue::trains::test_server::TestServer;
                use crate::platform::__private::{OnBlockPlacedByCall, UseOnCall};
                use crate::platform::{
                    BlockHit, BlockSoundType, BlockSoundTypeIdentity, SoundEventKey,
                };
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    Some(AirCurrentSource::new(Direction::East, 64.0))
                }
                register_air_source("mymod:electric_fan", source).unwrap();
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.push(("mymod:electric_fan[powered=true]", 0));
                let fan = "create:encased_fan[facing=east]";
                extra.push((fan, 0));
                let (mut server, world) =
                    TestServer::with_extra_states_and_items(&extra, &["create:nozzle"], |r| {
                        r.block_key("mymod:electric_fan");
                        register_nozzle_item(r);
                    });
                const PLAYER: u128 = 1;
                const NOZZLE: [i32; 3] = [1, 64, 0];
                server.join(PLAYER);
                let event = |name| SoundEventKey::parse(&format!("mymod:{name}")).unwrap();
                server.block_sound = Some(BlockSoundType {
                    identity: BlockSoundTypeIdentity::Other,
                    volume: 1.0,
                    pitch: 1.0,
                    break_sound: event("break"),
                    step: event("step"),
                    place: event("place"),
                    hit: event("hit"),
                    fall: event("fall"),
                });
                let stack = server.stack("create:nozzle", 1);
                server.act(PLAYER, Some(&stack));
                let nozzle = "create:nozzle[facing=east]";
                let state = server.state(nozzle);
                server.place(NOZZLE, nozzle);
                let level = server.level().level;
                let placer = crate::glue::player_of(&server, PLAYER);
                with_test_world(world, || {
                    let source = "mymod:electric_fan[powered=true]";
                    for (behind, by, used, heard) in [
                        (source, placer, Some(Hand::Main), true),
                        (source, placer, Some(Hand::Off), true),
                        // Placed again with no use of it: nobody swings.
                        (source, placer, None, true),
                        (source, None, Some(Hand::Main), false),
                        (fan, placer, Some(Hand::Main), false),
                    ] {
                        server.place([0, 64, 0], behind);
                        server.player_sounds.clear();
                        server.swings.clear();
                        if let Some(hand) = used {
                            crate::platform::dispatch_use_on(
                                HostSide::Server(&mut server),
                                UseOnCall {
                                    stack: &stack,
                                    pos: [0, 64, 0],
                                    face: [1, 0, 0],
                                    hand,
                                    hit: BlockHit::new([1.0, 64.5, 0.5], [1, 0, 0], false),
                                    player: PLAYER,
                                    player_entity_id: 0,
                                    result: &mut None,
                                },
                            );
                        }
                        crate::platform::dispatch_on_block_placed_by(
                            &mut server,
                            OnBlockPlacedByCall {
                                stack: &stack,
                                placer: by,
                                level,
                                pos: NOZZLE,
                                state,
                                face: BlockFace::East,
                                click: [1.0, 64.5, 0.5],
                            },
                        );
                        let expected = heard.then(|| (PLAYER, "mymod:place".to_owned()));
                        let expected: Vec<_> = expected.into_iter().collect();
                        assert_eq!(server.player_sounds, expected, "{behind}");
                        let swung = used.filter(|_| heard).map(|hand| (hand, true));
                        assert_eq!(server.swings, Vec::from_iter(swung), "{behind}");
                    }
                });
            },
        );
    }

    /// A nozzle placed by hand on an addon source that has not been asked yet: the item's
    /// server-side use asks the source before the placement hook decides.
    #[test]
    fn a_nozzle_placed_by_hand_on_an_unasked_source_asks_it_first() {
        isolated_assembly(
            "glue::decor::place::tests::a_nozzle_placed_by_hand_on_an_unasked_source_asks_it_first",
            || {
                use crate::api::fan::{AirCurrentSource, AirSourceQuery, register_air_source};
                use crate::glue::trains::test_server::TestServer;
                use crate::platform::{BlockHit, Hand};
                use std::sync::atomic::{AtomicU32, Ordering};
                static ASKS: AtomicU32 = AtomicU32::new(0);
                fn source(_: &AirSourceQuery<'_>) -> Option<AirCurrentSource> {
                    ASKS.fetch_add(1, Ordering::Relaxed);
                    Some(AirCurrentSource::new(Direction::East, 64.0))
                }
                register_air_source("mymod:electric_fan", source).unwrap();
                let mut extra = states::tests::every_state(
                    "create:nozzle",
                    &[("facing", &["down", "up", "north", "south", "west", "east"])],
                    &[],
                );
                extra.push(("mymod:electric_fan[powered=true]", 0));
                let (mut server, world) =
                    TestServer::with_extra_states_and_items(&extra, &["create:nozzle"], |r| {
                        r.block_key("mymod:electric_fan");
                        register_nozzle_item(r);
                    });
                const PLAYER: u128 = 1;
                const SOURCE: [i32; 3] = [0, 64, 0];
                server.join(PLAYER);
                server.place(SOURCE, "mymod:electric_fan[powered=true]");
                let stack = server.stack("create:nozzle", 1);
                let nozzle = server.state("create:nozzle[facing=north]");
                let nozzle_east = server.state("create:nozzle[facing=east]");
                with_test_world(world, || {
                    let face = [1, 0, 0];
                    let mut result = None;
                    crate::platform::dispatch_use_on(
                        HostSide::Server(&mut server),
                        crate::platform::__private::UseOnCall {
                            stack: &stack,
                            pos: SOURCE,
                            face,
                            hand: Hand::Main,
                            hit: BlockHit::new([0.5, 64.5, 0.5], face, false),
                            player: PLAYER,
                            player_entity_id: 0,
                            result: &mut result,
                        },
                    );
                    assert_eq!(result, None);
                    assert_eq!(ASKS.load(Ordering::Relaxed), 1);
                    let view = server.level_view();
                    let place = |facing: Dir, server_side: bool| {
                        Placement.nozzle(
                            &view,
                            server_side,
                            "minecraft:overworld",
                            SOURCE,
                            nozzle,
                            facing,
                        )
                    };
                    assert_eq!(place(Dir::East, true), Some(Some(nozzle_east)));
                    assert_eq!(place(Dir::North, true), Some(None));
                    assert_eq!(place(Dir::East, false), Some(None));
                });
            },
        );
    }
}
