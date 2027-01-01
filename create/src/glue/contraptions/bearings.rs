//! Bearings and windmills, pistons, chassis and gantries moving blocks as one, and their saved
//! data (`windmills`, `chassis`, as an older version kept them in the column).

use super::super::server::{ServerLevel, update_all};
use super::super::world::with_world;
use super::colliders::{self, Owner};
use super::{
    Names, actors, add, clicker, dir_name, dir_of, draw, flag, found, in_click_level, prop,
    put_back_blocks, put_back_over, state_of_text, state_with, take_blocks, turned_state,
};
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::processing::stacks::item_tagged;
use crate::platform::{
    BlockClick, BlockPart, BlockUpdateFlags, ClientHost, Compound, InteractionResult,
    OnDestroyedByPlayerEvent, Registrar, ServerHost, Tag, UseItemOnEvent,
};
use create_engine::Block;
use create_engine::actors::Carried;
use create_engine::bearing::{self, Turn};
use create_engine::block_use::{self, Answer};
use create_engine::collider::Pose;
use create_engine::contraption;
use create_engine::kinetics::{Axis, Dir};
use create_engine::piston::Held;
use create_engine::pos::saturating_sub;
use create_engine::world::{BearingKind, Structure};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// A turning structure's actors.
type Blocks = Vec<([i32; 3], u32)>;

/// `minecraft:item_slime`, for a slime ball pressed onto a piston's head.
static ITEM_SLIME: std::sync::OnceLock<crate::platform::ParticleKey> = std::sync::OnceLock::new();

thread_local! {
    /// The actors of bearings' turning structures (mechanical and windmill bearings), by
    /// dimension and bearing; only structures that have any. The structure's turn is the
    /// engine's (`Windmill.turn`).
    pub(super) static BEARING_CARRIED: RefCell<HashMap<(usize, [i32; 3]), Carried>> =
        RefCell::new(HashMap::new());
    /// The structures whose actors were looked for (once each: assembled or loaded).
    static BEARINGS_LOOKED: RefCell<HashSet<(usize, [i32; 3])>> = RefCell::new(HashSet::new());
}

pub(super) fn forget() {
    BEARING_CARRIED.with_borrow_mut(HashMap::clear);
    BEARINGS_LOOKED.with_borrow_mut(HashSet::clear);
}

pub(super) fn register(r: &mut dyn Registrar) {
    for b in [
        Block::LinearChassis,
        Block::SecondaryLinearChassis,
        Block::RadialChassis,
    ] {
        super::super::states::block_part(r, b, ChassisPart);
    }
    super::super::states::block_part(r, Block::WindmillBearing, WindmillPart);
    super::super::states::block_part(r, Block::MechanicalBearing, MechanicalBearingPart);
    super::super::states::block_part(r, Block::GantryCarriage, CarriagePart);
    for b in [
        Block::MechanicalPiston,
        Block::StickyMechanicalPiston,
        Block::MechanicalPistonHead,
        Block::PistonExtensionPole,
    ] {
        super::super::states::block_part(r, b, PistonPart);
    }
    let _ = ITEM_SLIME.set(r.particle_key("minecraft:item_slime"));
}

// ---------------------------------------------------------------------------------------------
// Chassis

struct ChassisPart;

#[crate::platform::sunrise_part]
impl BlockPart for ChassisPart {
    /// `AbstractChassisBlock.useItemOn`: a slime ball on a glueable side glues it (on a glued
    /// side: every side that may be glued); sneaking with an empty hand unglues it. A linear
    /// chassis' end against a chassis of its kind on its axis can't be glued
    /// (`glueAllowedOnSide`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => return predict_chassis(host, event),
        };
        let c = clicker(&*host, event.click);
        let pos = event.click.pos;
        let face = event.click.hit.face;
        in_click_level(host, event.click, |lv| use_chassis(lv, pos, face, &c))?
    }
}

fn held_kind(host: &dyn crate::platform::Host, held: Option<&str>) -> Held {
    match held {
        None => Held::Nothing,
        Some(id) if item_tagged(host, id, "c:slimeballs") => Held::Slime,
        Some(_) => Held::Other,
    }
}

fn chassis_held(host: &dyn crate::platform::Host, held: Option<&str>) -> Held {
    match held {
        Some("create:super_glue") => Held::Slime,
        _ => held_kind(host, held),
    }
}

/// A speck of slime where a slime ball was pressed on (`addParticle(ITEM_SLIME, ..)`).
fn slime(host: &mut dyn ClientHost, click: &BlockClick<'_>) {
    if let Some(&key) = ITEM_SLIME.get() {
        let options = crate::platform::ParticleOptions::simple(key);
        host.add_particle(&options, click.hit.point, [0.0; 3]);
    }
}

/// `AbstractChassisBlock.useItemOn` on the client: the click is taken where the server would
/// change the chassis.
fn predict_chassis(
    host: &mut dyn ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let click = event.click;
    let player = host.player(click.player)?;
    let (name, props) = super::state_name_props(&*host, event.state)?;
    let level = host.level(host.dimension())?;
    let held = click.stack.map(|s| s.item().name(&*host));
    let glued = glued_props(
        player.may_build(&*host) == Some(true),
        &name,
        props,
        click.hit.face,
        (
            chassis_held(&*host, held.as_deref()),
            crate::glue::items::sneaking(&*host, player),
        ),
        |f| {
            let state = level.block_state(&*host, add(click.pos, f))?;
            super::state_name_props(&*host, state)
        },
    );
    glued.map(|_| {
        slime(host, click);
        InteractionResult::Success
    })
}

fn use_chassis(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    face: [i32; 3],
    c: &super::Clicker,
) -> Option<InteractionResult> {
    let (name, props) = lv.name_props(pos)?;
    let may_build = c
        .player
        .is_some_and(|p| p.may_build(&*lv.host) == Some(true));
    let (props, glued) = glued_props(
        may_build,
        &name,
        props,
        face,
        (chassis_held(&*lv.host, c.held.as_deref()), c.sneaking),
        |f| lv.name_props(add(pos, f)),
    )?;
    let p: Vec<(&str, &str)> = props
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let new = state_with(&*lv.host, &name, &p)?;
    // A refused write is no glue change: the click falls through as unused.
    if Some(new) != lv.state_num(pos) && !lv.set_num(pos, new, update_all()) {
        return None;
    }
    // `AllSoundEvents.SLIME_ADDED.playOnServer(level, pos, .5f, 1)` once for each side the
    // click glued or unglued.
    for _ in 0..glued {
        lv.level.play_sound(
            &mut *lv.host,
            "create:slime_added",
            pos.map(|v| f64::from(v) + 0.5),
            crate::platform::SoundSource::Blocks,
            0.5,
            1.0,
            None,
        );
    }
    Some(InteractionResult::Success)
}

/// `AbstractChassisBlock.useItemOn`: the properties of the chassis `name` after a click on its
/// `face`, with `(held, sneaking)`, or None where the click passes, and how many sides it glued
/// or unglued. `beside` reads the block next to the chassis at an offset.
fn glued_props(
    may_build: bool,
    name: &str,
    mut props: Vec<(String, String)>,
    face: [i32; 3],
    (held, sneaking): (Held, bool),
    beside: impl Fn([i32; 3]) -> Option<(String, Vec<(String, String)>)>,
) -> Option<(Vec<(String, String)>, u32)> {
    if !may_build {
        return None;
    }
    let slime = held == Held::Slime;
    let axis = prop(&props, "axis").unwrap_or_default().to_owned();
    let radial = name == "create:radial_chassis";
    // getGlueableSide: a linear chassis' end on its axis, sticky_top toward the positive end;
    // a radial chassis' side across it (`RadialChassisBlock.getGlueableSide`).
    let side_of = |f: [i32; 3]| -> Option<&'static str> {
        let i = ["x", "y", "z"].iter().position(|a| *a == axis)?;
        if radial {
            let a = [Axis::X, Axis::Y, Axis::Z][i];
            return contraption::radial_side(a, Dir::from_offset(f)?);
        }
        match f[i] {
            1 => Some("sticky_top"),
            -1 => Some("sticky_bottom"),
            _ => None,
        }
    };
    let side = side_of(face)?;
    // `glueAllowedOnSide`: a radial chassis may be glued on any side.
    let allowed = |f: [i32; 3]| {
        radial
            || beside(f).is_none_or(|(n, p)| n != name || prop(&p, "axis") != Some(axis.as_str()))
    };
    let glued = flag(&props, side);
    let set = |props: &mut Vec<(String, String)>, k: &str, v: &str| match props
        .iter_mut()
        .find(|(key, _)| key == k)
    {
        Some(e) => e.1 = v.to_owned(),
        None => props.push((k.to_owned(), v.to_owned())),
    };
    if slime && glued {
        let mut changed = 0;
        for d in Dir::ALL {
            let f = d.offset();
            if let Some(other) = side_of(f)
                && allowed(f)
            {
                if !flag(&props, other) {
                    changed += 1;
                }
                set(&mut props, other, "true");
            }
        }
        Some((props, changed))
    } else if (slime || (sneaking && held == Held::Nothing)) && glued != slime && allowed(face) {
        set(&mut props, side, if slime { "true" } else { "false" });
        Some((props, 1))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Mechanical pistons

/// `MechanicalPistonBlock.useItemOn`: an empty hand assembles the piston at its next turn
/// (`assembleNextTick`), and a slime ball on the front of a retracted piston makes it sticky,
/// with the slime's sound and one ball used outside creative. A deployer's click is the same.
///
/// Also attached to Create's piston heads and extension poles and to other mods' registered
/// encased poles for their `playerWillDestroy` break rules, run through
/// `BlockPart::on_destroyed_by_player` once the break is allowed.
pub(super) struct PistonPart;

#[crate::platform::sunrise_part]
impl BlockPart for PistonPart {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let click = event.click;
        match host {
            crate::platform::HostSide::Client(host) => predict_piston(host, event),
            crate::platform::HostSide::Server(host) => {
                let c = clicker(&*host, click);
                in_click_level(host, click, |lv| use_piston(lv, &c, click))?
            }
        }
    }

    /// `MechanicalPistonBlock.playerWillDestroy`, `MechanicalPistonHeadBlock.playerWillDestroy`
    /// and `PistonExtensionPoleBlock.playerWillDestroy`: a broken piston, head or extension pole
    /// takes the rest of its piston line with it and retracts the base left standing.
    fn on_destroyed_by_player(
        &self,
        host: &mut dyn ServerHost,
        event: &mut OnDestroyedByPlayerEvent<'_>,
    ) -> Option<bool> {
        broken(host, event.player, event.pos);
        None
    }
}

/// The piston at `pos`: `create:mechanical_piston` or `create:sticky_mechanical_piston`,
/// whether it is sticky, its facing, whether it is retracted and its `axis_along_first`.
fn piston_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(bool, Dir, bool, bool)> {
    let (name, props) = lv.name_props(pos)?;
    let sticky = match name.as_str() {
        "create:mechanical_piston" => false,
        "create:sticky_mechanical_piston" => true,
        _ => return None,
    };
    Some((
        sticky,
        dir_of(prop(&props, "facing")?)?,
        prop(&props, "state") == Some("retracted"),
        prop(&props, "axis_along_first") == Some("true"),
    ))
}

fn use_piston(
    lv: &mut ServerLevel<'_>,
    c: &super::Clicker,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let pos = click.pos;
    let (sticky, facing, retracted, along) = piston_at(lv, pos)?;
    let may_build = c
        .player
        .is_some_and(|p| p.may_build(&*lv.host) == Some(true));
    let on_front = Dir::from_offset(click.hit.face) == Some(facing);
    match create_engine::piston::click(
        may_build,
        c.sneaking,
        held_kind(&*lv.host, c.held.as_deref()),
        retracted,
        on_front,
        sticky,
    ) {
        create_engine::piston::Click::Pass => None,
        create_engine::piston::Click::Assemble => {
            let block = lv.create_block(pos)?;
            let dim = lv.dim;
            with_world(|w| w.dims[dim].request_assembly(block, pos));
            Some(InteractionResult::Success)
        }
        create_engine::piston::Click::MakeSticky => {
            // `AllSoundEvents.SLIME_ADDED.playOnServer(level, pos, .5f, 1)`.
            lv.level.play_sound(
                &mut *lv.host,
                "create:slime_added",
                pos.map(|v| f64::from(v) + 0.5),
                crate::platform::SoundSource::Blocks,
                0.5,
                1.0,
                None,
            );
            if let Some(player) = c.player
                && !crate::glue::items::creative(&*lv.host, player)
            {
                let _ = crate::glue::items::shrink_held(&mut *lv.host, player, click.hand, 1);
            }
            let next = state_with(
                &*lv.host,
                "create:sticky_mechanical_piston",
                &[
                    ("facing", dir_name(facing)),
                    ("axis_along_first", if along { "true" } else { "false" }),
                ],
            )?;
            lv.set_num(pos, next, update_all());
            Some(InteractionResult::Success)
        }
    }
}

/// The piston's `useItemOn` on the client: the click is taken where the server would act.
fn predict_piston(
    host: &mut dyn ClientHost,
    event: &UseItemOnEvent<'_>,
) -> Option<InteractionResult> {
    let click = event.click;
    let player = host.player(click.player)?;
    let (name, props) = super::state_name_props(&*host, event.state)?;
    if name != "create:mechanical_piston" && name != "create:sticky_mechanical_piston" {
        return None;
    }
    let facing = dir_of(prop(&props, "facing")?)?;
    let sticky = name == "create:sticky_mechanical_piston";
    let held = click.stack.map(|s| s.item().name(&*host));
    let answer = create_engine::piston::click(
        player.may_build(&*host) == Some(true),
        crate::glue::items::sneaking(&*host, player),
        held_kind(&*host, held.as_deref()),
        prop(&props, "state") == Some("retracted"),
        Dir::from_offset(click.hit.face) == Some(facing),
        sticky,
    );
    if answer == create_engine::piston::Click::Pass {
        return None;
    }
    if answer == create_engine::piston::Click::MakeSticky {
        slime(host, click);
    }
    Some(InteractionResult::Success)
}

// ---------------------------------------------------------------------------------------------
// Windmills and mechanical bearings

/// `WindmillBearingBlock`, `MechanicalBearingBlock`, `ClockworkBearingBlock` and
/// `ElevatorPulleyBlock.useItemOn` on the client.
pub(super) fn predict_actuator(
    host: &mut dyn ClientHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = host.player(click.player)?;
    block_use::actuator(
        player.may_build(&*host) == Some(true),
        crate::glue::items::sneaking(&*host, player),
        click.stack.is_none(),
    )
    .map(crate::glue::click_result)
}

/// What a click does on a bearing or pulley of the server: `answer` is the block's
/// (`block_use::actuator`); the empty hand's work is left to the caller.
pub(super) fn actuator_answer(
    host: &dyn crate::platform::Host,
    c: &super::Clicker,
) -> Result<(), Option<InteractionResult>> {
    let may_build = c.player.is_some_and(|p| p.may_build(host) == Some(true));
    match block_use::actuator(may_build, c.sneaking, c.held.is_none()) {
        Some(Answer::Success) => Ok(()),
        other => Err(other.map(crate::glue::click_result)),
    }
}

struct WindmillPart;

#[crate::platform::sunrise_part]
impl BlockPart for WindmillPart {
    /// `WindmillBearingBlock.useItemOn` with an empty hand, not sneaking: assembled sails come
    /// apart now; otherwise they assemble on the next tick (`assembleNextTick`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                return predict_actuator(host, event.click);
            }
        };
        use_windmill(host, event.click)
    }
}

/// `WindmillBearingBlock.useItemOn` on the server.
pub(in crate::glue) fn use_windmill(
    host: &mut dyn crate::platform::ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let c = clicker(&*host, click);
    if let Err(answer) = actuator_answer(&*host, &c) {
        return answer;
    }
    let pos = click.pos;
    in_click_level(host, click, |lv| {
        let dim = lv.dim;
        let facing = facing_of(lv, pos, Block::WindmillBearing)?;
        if !take_apart(lv, pos, facing) {
            with_world(|w| {
                if !w.dims[dim].windmill_assemble.contains(&pos) {
                    w.dims[dim].windmill_assemble.push(pos);
                }
            })?;
        }
        Some(InteractionResult::Success)
    })?
}

struct MechanicalBearingPart;

#[crate::platform::sunrise_part]
impl BlockPart for MechanicalBearingPart {
    /// `MechanicalBearingBlock.useItemOn` with an empty hand, not sneaking, for a player who
    /// may build: a turning structure comes apart now (`disassemble`, turned to the nearest
    /// quarter), otherwise it assembles on the next tick when the bearing turns
    /// (`assembleNextTick`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                return predict_actuator(host, event.click);
            }
        };
        use_bearing(host, event.click)
    }
}

/// `MechanicalBearingBlock.useItemOn` on the server.
pub(in crate::glue) fn use_bearing(
    host: &mut dyn crate::platform::ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let c = clicker(&*host, click);
    if let Err(answer) = actuator_answer(&*host, &c) {
        return answer;
    }
    let pos = click.pos;
    in_click_level(host, click, |lv| {
        let dim = lv.dim;
        let facing = facing_of(lv, pos, Block::MechanicalBearing)?;
        if !take_apart(lv, pos, facing) {
            with_world(|w| w.dims[dim].bearing_checks.push(pos))?;
        }
        Some(InteractionResult::Success)
    })?
}

/// A turning structure's actors stop and are forgotten (`stopMoving`): the entry in
/// `BEARING_CARRIED` goes with the structure, so none outlives it.
fn cancel_bearing_actors(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    if let Some(mut c) = BEARING_CARRIED.with_borrow_mut(|c| c.remove(&(dim, pos))) {
        actors::stop(lv, pos, &mut c);
    }
}

/// The first steps of `ControlledContraptionEntity.disassemble` for the bearing at `pos`: its
/// actors stop and are forgotten, then the engine lets go of the structure (None where there
/// was none).
fn disassemble_bearing(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<create_engine::world::Windmill> {
    cancel_bearing_actors(lv, pos);
    let (dim, state) = (lv.dim, lv.block(pos));
    with_world(|w| w.windmill_disassembled(dim, pos, state)).flatten()
}

/// `MechanicalBearingBlockEntity.disassemble`: what the bearing at `pos`, which faced `facing` as
/// it assembled, turns goes back, a windmill's at angle 0. False where it turns nothing.
pub(super) fn take_apart(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> bool {
    let Some(w) = disassemble_bearing(lv, pos) else {
        return false;
    };
    land(lv, pos, Some(facing), w, &HashSet::new());
    true
}

/// `WindmillBearingBlockEntity.disassembleForMovement`: the sails of the running windmill at `pos`
/// go back, and it assembles at its next turn (`queuedReassembly`).
/// Whether it came apart.
pub(super) fn disassemble_for_movement(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let facing = super::anchor_facing(lv, pos);
    let apart = facing.is_some_and(|facing| take_apart(lv, pos, facing));
    if apart {
        with_world(|w| w.dims[lv.dim].request_assembly(Block::WindmillBearing, pos));
    }
    apart
}

/// `MechanicalBearingBlockEntity.remove` of a bearing that went while it turned.
pub(super) fn land_removed(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    facing: Option<Dir>,
    mut w: create_engine::world::Windmill,
    written: &HashSet<[i32; 3]>,
) {
    // Its actors stop first, and go with it.
    let carried = BEARING_CARRIED.with_borrow_mut(|c| c.remove(&(lv.dim, pos)));
    if let Some(mut c) = carried {
        actors::stop_with(lv, pos, &mut w.blocks, &mut c);
    }
    land(lv, pos, facing, w, written);
    draw::hide(lv, pos);
}

/// What the bearing at `pos` turned goes back, its cells `written` since the bearing went left as
/// they are. A mechanical bearing leaves its structure where it had turned to (the entity keeps
/// its angle, as its bearing's last tick left it). A windmill zeroes its angle first
/// (`disassemble`'s `applyRotation`), so its sails go back where they were taken from.
fn land(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    facing: Option<Dir>,
    w: create_engine::world::Windmill,
    written: &HashSet<[i32; 3]>,
) {
    // An addon hinge lands by the facing it kept: its block has no Create state to read.
    let facing = w.hinge.map(|h| h.facing).or(facing);
    match (w.kind, facing) {
        (BearingKind::Mechanical | BearingKind::Hinge, Some(facing)) => {
            let quarter = contraption::quarter(w.turn.angle);
            put_back_turned(lv, pos, facing, quarter, w, written);
        }
        _ => put_back(lv, pos, w, written),
    }
}

/// `BearingBlock.onWrenched` and `ClockworkBearingBlock.onWrenched` after the turn, which may
/// have left the state as it was: the bearing at `pos`, which faced `facing` before it, comes
/// apart.
pub(crate) fn bearing_wrenched(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, facing: Dir) {
    match block {
        Block::MechanicalBearing | Block::WindmillBearing => {
            take_apart(lv, pos, facing);
        }
        Block::ClockworkBearing => super::lifts::disassemble_clock(lv, pos),
        _ => {}
    }
}

/// `ControlledContraptionEntity.disassemble` at angle 0 (a windmill turns back first): each
/// block where it was, or dropped where something else took its place.
fn put_back(
    lv: &mut ServerLevel<'_>,
    bearing: [i32; 3],
    mut w: create_engine::world::Windmill,
    written: &HashSet<[i32; 3]>,
) {
    super::contraption_sound(lv, bearing, false);
    let blocks: Vec<([i32; 3], u32)> = w
        .blocks
        .iter()
        .map(|(o, s)| (add(bearing, *o), *s))
        .collect();
    let place = |o| add(bearing, o);
    let planned: HashSet<[i32; 3]> = blocks.iter().map(|(p, _)| *p).collect();
    actors::expect_back(lv, bearing, place, |p| planned.contains(&p));
    super::log::touch(lv.dim, [bearing]);
    let landed = put_back_over(lv, &blocks, written);
    let placed = Pose::translated(bearing.map(f64::from));
    colliders::lift_riders(lv, Owner::Anchor(bearing, 0), placed);
    actors::release_storage(lv, bearing, |o| add(bearing, o), |p| landed.contains(&p));
    actors::release_extras(lv, &mut w.extras, place, |p| landed.contains(&p));
}

/// The facing of the Create block `block` at `pos`.
fn facing_of(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block) -> Option<Dir> {
    super::create_info(lv.block(pos))
        .filter(|(b, _)| *b == block)
        .and_then(|(_, i)| i.facing)
}

/// `KineticBlockEntity.getSpeed` of the kinetic block at `pos`: 0 while its network is
/// overstressed.
fn speed(dim: usize, pos: [i32; 3]) -> f32 {
    with_world(|w| w.speed(dim, pos)).flatten().unwrap_or(0.0)
}

/// `KineticBlockEntity.getTheoreticalSpeed` of the kinetic block at `pos`: its `speed` field,
/// which overstress leaves ([`speed`] is `getSpeed`).
fn theoretical(dim: usize, pos: [i32; 3]) -> f32 {
    with_world(|w| w.theoretical(dim, pos))
        .flatten()
        .unwrap_or(0.0)
}

/// The key of a bearing's or piston's last assembly's failure in its block entity's data
/// (`AssemblyException.write`'s `LastException`), for its clients' overlay
/// (`IDisplayAssemblyExceptions`): the message's key, its arguments and, for an unmovable block,
/// the block's id.
pub const LAST_EXCEPTION: &str = "LastException";

/// An `AssemblyException`: its message's key (`create.gui.assembly.exception.<key>`) and
/// arguments, the last of them the name of `block` when it has one, and its position.
pub(crate) struct Exception {
    pub key: &'static str,
    pub args: Vec<String>,
    pub block: Option<String>,
    pub position: Option<[i32; 3]>,
}

/// What `refused` tells the player, none for a structure that wasn't there to assemble
/// (`assemble` returning false).
pub(crate) fn exception(lv: &ServerLevel<'_>, refused: &contraption::Refused) -> Option<Exception> {
    use contraption::Refused;
    let rules = config::rules();
    let coords = |p: &[i32; 3]| p.iter().map(i32::to_string).collect::<Vec<_>>();
    let (key, args, position) = match refused {
        Refused::Unmovable(p) => ("unmovableBlock", coords(p), Some(*p)),
        Refused::Unloaded(p) => ("chunkNotLoaded", coords(p), Some(*p)),
        Refused::TooLarge => (
            "structureTooLarge",
            vec![rules.max_blocks_moved.to_string()],
            None,
        ),
        Refused::NotEnoughSails(n) => (
            "not_enough_sails",
            vec![n.to_string(), rules.minimum_windmill_sails.to_string()],
            None,
        ),
        Refused::Empty | Refused::PistonMoving => return None,
        Refused::NoPistonPoles => ("noPistonPoles", Vec::new(), None),
        Refused::TooManyPistonPoles => (
            "tooManyPistonPoles",
            vec![rules.max_piston_poles.to_string()],
            None,
        ),
        Refused::NoContacts => ("no_contacts", Vec::new(), None),
        Refused::TooManyContacts => ("too_many_contacts", Vec::new(), None),
        Refused::ColumnConflict => ("column_conflict", Vec::new(), None),
    };
    let block = match refused {
        Refused::Unmovable(p) => lv.name_props(*p).map(|(n, _)| n),
        _ => None,
    };
    Some(Exception {
        key,
        args,
        block,
        position,
    })
}

/// `lastException`: what the last assembly of the bearing, piston or cart assembler at `pos`
/// refused, or none for one that worked; nothing changes for a structure that wasn't there to
/// assemble.
pub(crate) fn set_exception(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    refused: Option<&contraption::Refused>,
) {
    let c = match refused.map(|r| exception(lv, r)) {
        Some(None) => return,
        Some(Some(e)) => {
            let mut c = Compound::new();
            c.insert("Key".into(), Tag::String(e.key.into()));
            c.insert(
                "Args".into(),
                Tag::List(
                    e.args
                        .into_iter()
                        .map(|a| Tag::String(a.as_str().into()))
                        .collect(),
                ),
            );
            if let Some(b) = e.block {
                c.insert("Block".into(), Tag::String(b.as_str().into()));
            }
            if let Some(p) = e.position {
                // `AssemblyException.write`'s `Position` (`BlockPos.asLong`), for `/create
                // highlight`.
                c.insert("Position".into(), Tag::Long(pos_long(p)));
            }
            Some(c)
        }
        None => None,
    };
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let Some(mut data) = entity.data(&*lv.host) else {
        return;
    };
    let changed = match c {
        Some(c) => {
            let tag = Tag::Compound(c);
            data.insert(LAST_EXCEPTION.into(), tag.clone()) != Some(tag)
        }
        None => data.remove(&LAST_EXCEPTION.into()).is_some(),
    };
    if changed {
        let _ = entity.replace_data(&mut *lv.host, data);
    }
}

/// `getLastAssemblyException` of the block at `pos`, by its position if it has one.
pub(in crate::glue) fn last_exception(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Option<[i32; 3]>> {
    let data = lv.host.block_entity(lv.level, pos)?.data(&*lv.host)?;
    let Some(Tag::Compound(e)) = data.get(&LAST_EXCEPTION.into()) else {
        return None;
    };
    Some(match e.get(&"Position".into()) {
        Some(Tag::Long(p)) => Some([
            (*p >> 38) as i32,
            ((*p << 52) >> 52) as i32,
            ((*p << 26) >> 38) as i32,
        ]),
        _ => None,
    })
}

/// `BlockPos.asLong`: x and z in 26 bits, y in 12.
fn pos_long(p: [i32; 3]) -> i64 {
    ((i64::from(p[0]) & 0x3FF_FFFF) << 38)
        | ((i64::from(p[2]) & 0x3FF_FFFF) << 12)
        | (i64::from(p[1]) & 0xFFF)
}

/// `sequenceContext.getEffectiveValue` of the turn (`distance`: by metres, else by degrees) a
/// sequenced gearshift or valve handle hands the block at `pos`, as its speed changes.
fn sequence_limit(dim: usize, pos: [i32; 3], distance: bool) -> Option<f32> {
    with_world(|w| w.dims[dim].kinetics.sequence_limit(pos, distance)).flatten()
}

/// The bearings whose structure changed (assembled, turning anew, stopped, taken apart), to
/// their clients and saved: `MechanicalBearingBlockEntity.write` saves its angle.
pub(super) fn show_windmill_changes(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changed = with_world(|w| {
        let mut v = std::mem::take(&mut w.dims[dim].windmill_changes);
        v.sort();
        v.dedup();
        v
    })
    .unwrap_or_default();
    for pos in changed {
        super::super::persist::mark_pos_unsaved(dim, pos);
        show_windmill(lv, pos);
    }
}

/// Where `blocks`, offsets from `origin`, are.
pub(crate) fn cells_of(origin: [i32; 3], blocks: &[([i32; 3], u32)]) -> Vec<[i32; 3]> {
    blocks.iter().map(|(o, _)| add(origin, *o)).collect()
}

/// `WindmillBearingBlockEntity.tick` with `assembleNextTick` set by a click, at the bearing's
/// turn: its sails leave the world and turn at the speed they generate (`assemble`).
pub(super) fn windmill_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let now = lv.game_time();
    let state = lv.block(pos);
    let Some(facing) = facing_of(lv, pos, Block::WindmillBearing) else {
        return;
    };
    let gather = |lv: &ServerLevel<'_>| {
        contraption::gather_windmill_loaded(
            &config::rules(),
            pos,
            facing,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    let cells = |(blocks, _): &contraption::Gathered| cells_of(pos, blocks);
    let gathered = super::gather_with_windmills(lv, gather, cells);
    let (mut blocks, mut sails) = match gathered {
        Ok(g) => g,
        Err(r) => {
            set_exception(lv, pos, Some(&r));
            return;
        }
    };
    set_exception(lv, pos, None);
    let Some(air) = super::preflight_cells(lv, blocks.iter().map(|(o, _)| add(pos, *o))) else {
        return;
    };
    let (taken_parts, failed_storage) = actors::carry_storage(lv, pos, pos, &blocks);
    let (mut extras, original_glue) = actors::carry_extras(lv, pos, &blocks, |p| p == pos);
    actors::board_seats(lv, pos, pos, &blocks);
    let refused = take_blocks(lv, pos, &blocks, air, &failed_storage);
    super::drop_refused_for(
        lv,
        pos,
        pos,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut extras,
    );
    if blocks.is_empty() {
        actors::release_storage(lv, pos, |o| add(pos, o), |_| false);
        actors::return_original_glue(lv, &mut extras, original_glue);
        return;
    }
    super::contraption_sound(lv, pos, true);
    sails = sails.saturating_sub(super::sails_standing(lv, &refused));
    crate::glue::advancements::windmill_assembled(lv, pos, &blocks, sails);
    // `RotationDirection` on its value box: clockwise unless set otherwise.
    let clockwise = super::option_at(dim, pos) == 0;
    // `assemble`: the angle starts at 0, turning at the speed its sails generate
    // (`getGeneratedSpeed`), from this tick on.
    let w = create_engine::world::Windmill {
        turn: Turn {
            angle: 0.0,
            since: now - 1,
            rpm: contraption::windmill_speed(
                sails,
                config::rules().windmill_sails_per_rpm,
                clockwise,
            ),
            limit: None,
        },
        stalled: false,
        blocks,
        sails,
        clockwise,
        kind: BearingKind::Windmill,
        extras,
        hinge: None,
    };
    with_world(|world| {
        world.windmill_assembled(dim, pos, state, w);
        world.bearing_ticked(dim, pos, now);
    });
    let steadies = contraption::Steadies::Bearing {
        facing,
        anchor: add(pos, facing.offset()),
    };
    super::cabins::ride(lv, Owner::Anchor(pos, 0), pos, steadies);
    super::log::touch(dim, [pos]);
    show_windmill_changes(lv);
}

/// A bearing's structure to its block entity, for its clients: its blocks turning about the
/// bearing's axis from its angle now (`angle`), at the speed it turns; none while an actor
/// stalls it. None when it came apart.
fn show_windmill(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let w = with_world(|w| w.dims[dim].windmills.get(&pos).cloned()).flatten();
    let Some(w) = w else {
        draw::hide(lv, pos);
        return;
    };
    let facing = super::anchor_facing(lv, pos).unwrap_or(Dir::Up);
    draw::show_turn(lv, pos, &w.blocks, facing.axis(), w.turn);
}

/// `tickActors` for turning bearings and windmills with actors: each works where the structure
/// has turned to; while one stalls the structure holds its angle, and turns on at its speed
/// after (`isStalled`). A structure's actors are found once, the first tick it turns (also after
/// a load). Nothing runs without a turning structure.
pub(super) fn tick_bearing_actors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let structures = with_world(|w| w.dims[dim].windmills.len()).unwrap_or(0);
    if structures > 0 || BEARINGS_LOOKED.with_borrow(|l| !l.is_empty()) {
        let fresh: Vec<([i32; 3], Blocks, Carried)> = with_world(|w| {
            let mut fresh = Vec::new();
            BEARINGS_LOOKED.with_borrow_mut(|l| {
                let d = &w.dims[dim];
                // One taken apart is looked at again when it is put together again.
                l.retain(|k| k.0 != dim || d.windmills.contains_key(&k.1));
                for (p, m) in &d.windmills {
                    if l.insert((dim, *p)) {
                        fresh.push((*p, m.blocks.clone(), m.extras.clone()));
                    }
                }
            });
            fresh
        })
        .unwrap_or_default();
        let now = lv.game_time();
        for (pos, blocks, extras) in fresh {
            let rpm = speed(dim, pos);
            let mut carried =
                actors::with_extras(actors::bearing_actors(&*lv.host, &blocks), &extras);
            carried.stalled = carried.actors.iter().any(|a| a.stall);
            with_world(|w| {
                let per_rpm = w.config().windmill_sails_per_rpm;
                let d = &mut w.dims[dim];
                if let Some(m) = d.windmills.get_mut(&pos) {
                    m.stalled = carried.stalled;
                    if m.goes_on(now, rpm, per_rpm) {
                        d.windmill_changes.push(pos);
                    }
                }
            });
            if carried.actors.is_empty() && carried.controls.is_empty() {
                continue;
            }
            BEARING_CARRIED.with_borrow_mut(|c| c.insert((dim, pos), carried));
            with_world(|w| {
                let d = &mut w.dims[dim];
                if let Some(m) = d.windmills.get_mut(&pos) {
                    m.extras.contexts.clear();
                }
                d.windmill_changes.push(pos);
            });
        }
    }
    let keys: Vec<[i32; 3]> =
        BEARING_CARRIED.with_borrow(|c| c.keys().filter(|k| k.0 == dim).map(|k| k.1).collect());
    let now = lv.game_time();
    for pos in keys {
        let Some(mut carried) = BEARING_CARRIED.with_borrow_mut(|c| c.remove(&(dim, pos))) else {
            continue;
        };
        // The structure's turn, which the engine keeps for every kind (`angle`).
        let held = with_world(|w| {
            let m = w.dims[dim].windmills.get(&pos)?;
            Some((m.kind == BearingKind::Hinge, m.turn))
        })
        .flatten();
        let (Some(facing), Some((hinge, turn))) = (super::anchor_facing(lv, pos), held) else {
            actors::stop(lv, pos, &mut carried);
            continue;
        };
        let rpm = speed(dim, pos);
        // A Create bearing's turn steps each tick at its block entity's turn; a hinge's is
        // only set again when it is asked to turn or stalls, so it stands where it turned to.
        let deg = if hinge {
            f64::from(turn.angle_at(now))
        } else {
            f64::from(turn.angle)
        };
        let delta = carried.angle.map_or(0.0, |before| deg - before);
        carried.angle = Some(deg);
        for a in &mut carried.actors {
            a.axle = Some((facing, delta));
        }
        let was = carried.stalled;
        let stalled = actors::tick_turning_actors(lv, pos, &mut carried, pos, facing.axis(), deg);
        carried.stalled = stalled;
        super::actor_draw::show_actors(lv, pos, &carried);
        if stalled != was {
            // Held while an actor stalls it, and turning on at its speed after (`isStalled`).
            with_world(|w| {
                let per_rpm = w.config().windmill_sails_per_rpm;
                if let Some(m) = w.dims[dim].windmills.get_mut(&pos) {
                    m.stalled = stalled;
                    let turning = if stalled {
                        0.0
                    } else {
                        m.angular_speed(rpm, per_rpm)
                    };
                    if m.kind == BearingKind::Hinge {
                        // Held where it stands, and on from there with what is left of its turn.
                        m.turn.rebase(now, turning);
                    } else {
                        m.turn.rpm = turning;
                    }
                }
                w.dims[dim].windmill_changes.push(pos);
            });
        }
        BEARING_CARRIED.with_borrow_mut(|c| c.insert((dim, pos), carried));
        if stalled {
            super::moved_on(lv, pos);
        }
    }
    let turning = with_world(|w| {
        let d = &mut w.dims[dim];
        let mut turning = Vec::new();
        for (p, m) in &mut d.windmills {
            if m.left(now) {
                d.windmill_changes.push(*p);
            } else if m.turn.rpm != 0.0
                && (m.kind != BearingKind::Hinge
                    || m.turn.angle_at(now) != m.turn.angle_at((now - 1).max(m.turn.since)))
            {
                turning.push(*p);
            }
        }
        turning
    });
    for pos in turning.unwrap_or_default() {
        super::moved_on(lv, pos);
    }
}

/// What the turning structure of the bearing or windmill at `pos` carries (its actors, controls,
/// the kinds turned off), for a click on its contraption controls, and where each of its blocks
/// is in the world now (`toGlobalVector` of its centre); None for no turning structure.
pub(super) fn take_turning(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<(Carried, actors::Place)> {
    let dim = lv.dim;
    let now = lv.game_time();
    let w = with_world(|w| w.dims[dim].windmills.get(&pos).cloned()).flatten()?;
    let facing = super::anchor_facing(lv, pos)?;
    let carried = BEARING_CARRIED
        .with_borrow(|c| c.get(&(dim, pos)).cloned())
        .unwrap_or_else(|| {
            actors::with_extras(actors::bearing_actors(&*lv.host, &w.blocks), &w.extras)
        });
    let angle = f64::from(w.turn.angle_at(now));
    let axis = facing.axis();
    let place = move |o: [i32; 3]| {
        let v = create_engine::actors::turn_vec(o.map(f64::from), axis, angle);
        [0, 1, 2].map(|i| (f64::from(pos[i]) + 0.5 + v[i]).floor() as i32)
    };
    Some((carried, Box::new(place)))
}

/// What [`take_turning`] took, changed by its controls, goes back: to its actors while it
/// turns, and to the structure, which saves it and puts it back with its blocks.
pub(super) fn put_turning(lv: &mut ServerLevel<'_>, pos: [i32; 3], carried: Carried) {
    let dim = lv.dim;
    let kept = with_world(|w| {
        let m = w.dims[dim].windmills.get_mut(&pos)?;
        m.extras.controls.clone_from(&carried.controls);
        m.extras.disabled.clone_from(&carried.disabled);
        Some(())
    })
    .flatten()
    .is_some();
    if kept {
        super::super::persist::mark_pos_unsaved(dim, pos);
    }
    BEARING_CARRIED.with_borrow_mut(|c| {
        if let Some(e) = c.get_mut(&(dim, pos)) {
            *e = carried;
        }
    });
}

/// `MechanicalBearingBlockEntity.tick` with `assembleNextTick` set, at the bearing's turn,
/// decided by its `speed` field (`getTheoreticalSpeed`): a mechanical bearing not running turns
/// what is in front of it (`assemble`); a running one at field 0 puts its structure back where
/// its movement mode says so (`disassemble`, `ROTATE_PLACE`); otherwise it runs on, at the speed
/// `onSpeedChanged` gave its turn as the speed changed (the engine's, `flush_kinetic_callbacks`),
/// which is `getSpeed`. Overstress zeroes that one and not the field: an overstressed bearing
/// keeps its structure, standing still. A windmill neither assembles nor
/// comes apart from a speed change (its `onSpeedChanged` keeps its assembly). Unless it came
/// apart, the tick goes on to the angle's step, the one that assembled it included.
pub(super) fn bearing_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let (dim, now) = (lv.dim, lv.game_time());
    let Some(facing) = super::create_info(lv.block(pos))
        .filter(|(b, _)| *b == Block::MechanicalBearing)
        .and_then(|(_, i)| i.facing)
    else {
        return;
    };
    let rpm = speed(dim, pos);
    let running = with_world(|w| w.dims[dim].windmills.get(&pos).map(|m| m.turn)).flatten();
    let angle = running.map_or(0.0, |t| t.angle);
    let mode = bearing::RotationMode::from_index(super::option_at(dim, pos) as u8);
    match bearing::assemble_next_tick(running.is_some(), theoretical(dim, pos), mode, angle) {
        bearing::Assembly::Disassemble => {
            take_apart(lv, pos, facing);
        }
        bearing::Assembly::Assemble => assemble_bearing(lv, pos, facing, rpm, now),
        bearing::Assembly::Keep => {}
    }
    with_world(|w| w.bearing_ticked(dim, pos, now));
    show_windmill_changes(lv);
}

/// `MechanicalBearingBlockEntity.assemble` for a bearing turning at `rpm`: what is in front of
/// it leaves the world and turns with it from angle 0 (`write`'s `Angle`).
fn assemble_bearing(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir, rpm: f32, now: i64) {
    let dim = lv.dim;
    let gather = |lv: &ServerLevel<'_>| {
        contraption::gather_bearing_loaded(
            &config::rules(),
            pos,
            facing,
            0,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    let cells = |(blocks, _): &contraption::Gathered| cells_of(pos, blocks);
    let gathered = super::gather_with_windmills(lv, gather, cells);
    let (mut blocks, mut sails) = match gathered {
        Ok(g) => g,
        Err(r) => {
            set_exception(lv, pos, Some(&r));
            return;
        }
    };
    set_exception(lv, pos, None);
    let Some(air) = super::preflight_cells(lv, blocks.iter().map(|(o, _)| add(pos, *o))) else {
        return;
    };
    let (taken_parts, failed_storage) = actors::carry_storage(lv, pos, pos, &blocks);
    let (mut extras, original_glue) = actors::carry_extras(lv, pos, &blocks, |p| p == pos);
    actors::board_seats(lv, pos, pos, &blocks);
    let refused = take_blocks(lv, pos, &blocks, air, &failed_storage);
    super::drop_refused_for(
        lv,
        pos,
        pos,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut extras,
    );
    if blocks.is_empty() {
        actors::release_storage(lv, pos, |o| add(pos, o), |_| false);
        actors::return_original_glue(lv, &mut extras, original_glue);
        return;
    }
    super::contraption_sound(lv, pos, true);
    sails = sails.saturating_sub(super::sails_standing(lv, &refused));
    crate::glue::advancements::assembled(lv, pos, &blocks);
    let w = create_engine::world::Windmill {
        extras,
        blocks,
        sails,
        clockwise: true,
        kind: BearingKind::Mechanical,
        turn: Turn {
            angle: 0.0,
            since: now - 1,
            rpm,
            limit: sequence_limit(dim, pos, false),
        },
        stalled: false,
        hinge: None,
    };
    with_world(|world| world.bearing_assembled(dim, pos, w));
    let steadies = contraption::Steadies::Bearing {
        facing,
        anchor: add(pos, facing.offset()),
    };
    super::cabins::ride(lv, Owner::Anchor(pos, 0), pos, steadies);
    super::log::touch(dim, [pos]);
}

/// `ControlledContraptionEntity.disassemble` with its `StructureTransform`: each block turned
/// `quarter`° about the bearing's axis through the block in front of it ([`turned_state`]). A
/// block whose place is taken drops.
fn put_back_turned(
    lv: &mut ServerLevel<'_>,
    bearing: [i32; 3],
    facing: Dir,
    quarter: i32,
    mut w: create_engine::world::Windmill,
    written: &HashSet<[i32; 3]>,
) {
    super::contraption_sound(lv, bearing, false);
    let axis = facing.axis();
    let f = facing.offset();
    let anchor = add(bearing, f);
    let turn = |o: [i32; 3]| {
        add(
            anchor,
            contraption::rotate(saturating_sub(o, f), quarter, axis),
        )
    };
    let turned: Vec<([i32; 3], u32)> = w
        .blocks
        .iter()
        .map(|(o, state)| (turn(*o), turned_state(&*lv.host, *state, quarter, axis)))
        .collect();
    let planned: HashSet<[i32; 3]> = turned.iter().map(|(p, _)| *p).collect();
    actors::expect_back(lv, bearing, turn, |p| planned.contains(&p));
    super::log::touch(lv.dim, [bearing]);
    let landed = put_back_over(lv, &turned, written);
    if axis != Axis::Y && contraption::clockwise_turns(quarter) != 0 {
        super::ropes::tipped(lv, &turned);
    }
    let placed = Pose::turned(bearing, axis, f64::from(quarter));
    colliders::lift_riders(lv, Owner::Anchor(bearing, 0), placed);
    actors::release_storage(lv, bearing, turn, |p| landed.contains(&p));
    actors::release_extras(lv, &mut w.extras, turn, |p| landed.contains(&p));
}

// ---------------------------------------------------------------------------------------------
// Gantries

/// A gantry shaft's facing, part and power; None for any other block.
fn gantry_shaft(
    lv: &ServerLevel<'_>,
    p: [i32; 3],
) -> Option<(Dir, create_engine::gantry::Part, bool)> {
    let (name, props) = lv.name_props(p)?;
    if name != "create:gantry_shaft" {
        return None;
    }
    let facing = prop(&props, "facing").and_then(dir_of)?;
    let part = create_engine::gantry::Part::read(prop(&props, "part")?)?;
    Some((facing, part, flag(&props, "powered")))
}

struct CarriagePart;

#[crate::platform::sunrise_part]
impl BlockPart for CarriagePart {
    /// `GantryCarriageBlock.useItemOn`: an empty hand's click, not sneaking, of a player who may
    /// build has the carriage look for its shaft and try to start again (`checkValidGantryShaft`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => {
                let player = host.player(event.click.player)?;
                return block_use::gantry_carriage(
                    player.may_build(&*host) == Some(true),
                    crate::glue::items::sneaking(&*host, player),
                    event.click.stack.is_none(),
                )
                .map(crate::glue::click_result);
            }
        };
        use_gantry_carriage(host, event.click)
    }

    /// `GantryCarriageBlock.canSurvive`.
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = super::super::states::level_view(level);
        let facing = super::super::states::level_info(level, event.state)?
            .1
            .facing?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let shaft =
            super::super::states::level_info_at(level, add(pos, facing.opposite().offset()))
                .filter(|(b, _)| *b == Block::GantryShaft)
                .and_then(|(_, i)| i.facing);
        Some(create_engine::gantry::carriage_survives(facing, shaft))
    }
}

/// `GantryCarriageBlockEntity.checkValidGantryShaft`: a carriage on a shaft it may start from
/// tries to start on its next turn (`queueAssembly`), where a speed change would have it try.
fn check_gantry_shaft(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(facing) = facing_of(lv, pos, Block::GantryCarriage) else {
        return;
    };
    let shaft = add(pos, facing.opposite().offset());
    let Some((_, part, powered)) = gantry_shaft(lv, shaft) else {
        return;
    };
    let v = create_engine::gantry::pinion_speed(speed(lv.dim, shaft));
    if !create_engine::gantry::can_assemble_on(part, powered, v) {
        return;
    }
    with_world(|w| w.dims[lv.dim].request_assembly(Block::GantryCarriage, pos));
}

/// `GantryCarriageBlock.useItemOn` on the server.
pub(in crate::glue) fn use_gantry_carriage(
    host: &mut dyn crate::platform::ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let c = clicker(&*host, click);
    let may_build = c.player.is_some_and(|p| p.may_build(&*host) == Some(true));
    block_use::gantry_carriage(may_build, c.sneaking, c.held.is_none())?;
    let pos = click.pos;
    in_click_level(host, click, |lv| {
        check_gantry_shaft(lv, pos);
        Some(InteractionResult::Success)
    })?
}

/// `GantryCarriageBlock.neighborChanged` and `GantryCarriageBlockEntity.initialize`: a carriage
/// without its shaft breaks with its drops. One whose shaft's column is not loaded is left.
pub(super) fn gantry_carriages_survive(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut checks =
        with_world(|w| std::mem::take(&mut w.dims[dim].gantry_survive)).unwrap_or_default();
    checks.sort();
    checks.dedup();
    for pos in checks {
        let Some(facing) = facing_of(lv, pos, Block::GantryCarriage) else {
            continue;
        };
        let behind = add(pos, facing.opposite().offset());
        let loaded = lv
            .level
            .chunk_ref(&*lv.host, [behind[0] >> 4, behind[2] >> 4])
            .is_some_and(|c| c.loaded(&*lv.host));
        let shaft = facing_of(lv, behind, Block::GantryShaft);
        if loaded && !create_engine::gantry::carriage_survives(facing, shaft) {
            lv.destroy_block(pos, true);
        }
    }
}

/// `checkAttachedCarriageBlocks`: carriages beside the shaft facing away from it, off its axis,
/// try to start on the next tick.
pub(super) fn gantry_carriages_on(lv: &ServerLevel<'_>, shaft: [i32; 3]) {
    let Some((facing, ..)) = gantry_shaft(lv, shaft) else {
        return;
    };
    for d in Dir::ALL {
        if d.axis() == facing.axis() {
            continue;
        }
        let c = add(shaft, d.offset());
        let carriage = lv.name_props(c).is_some_and(|(n, p)| {
            n == "create:gantry_carriage" && prop(&p, "facing") == Some(dir_name(d))
        });
        if carriage {
            with_world(|w| w.dims[lv.dim].gantry_assemble.push(c));
        }
    }
}

/// Gantries: shafts take their place in their line (`updateShape`); moving ones run along the
/// shafts at their speed (`checkPinionShaft`) and go back into the world, at the nearest whole
/// block, where they stop. Nothing runs without one of them. Queued carriages assemble at their
/// own turns ([`gantry_turn`]).
pub(super) fn tick_gantries(lv: &mut ServerLevel<'_>) {
    use create_engine::gantry::{self, Shaft, Step};
    let dim = lv.dim;
    let Some((mut checks, moving)) = with_world(|w| {
        let d = &mut w.dims[dim];
        (std::mem::take(&mut d.gantry_checks), !d.gantries.is_empty())
    }) else {
        return;
    };
    if checks.is_empty() && !moving {
        return;
    }
    // Their line may end elsewhere now.
    let anew = !checks.is_empty();
    // Those across a column's border: they may have been told as this column wasn't loaded.
    for pos in checks.clone() {
        if let Some((facing, ..)) = gantry_shaft(lv, pos) {
            let next = [facing, facing.opposite()].map(|d| add(pos, d.offset()));
            checks.extend(
                next.into_iter()
                    .filter(|n| [n[0] >> 4, n[2] >> 4] != [pos[0] >> 4, pos[2] >> 4]),
            );
        }
    }
    checks.sort();
    checks.dedup();
    for pos in checks {
        let Some((facing, part, _)) = gantry_shaft(lv, pos) else {
            continue;
        };
        // A side in a column that isn't loaded stays as it was: nothing changed there.
        let along = |d: Dir, was: bool| {
            let next = add(pos, d.offset());
            if lv.is_loaded(next) {
                gantry_shaft(lv, next).is_some_and(|(f, ..)| f == facing)
            } else {
                was
            }
        };
        let (ahead, behind) = part.sides();
        let now = gantry::Part::of(along(facing, ahead), along(facing.opposite(), behind));
        if now != part && !lv.set_property(pos, "part", now.name(), update_all()) {
            // The shaft keeps its old part until a neighbour update asks again.
            crate::create_log!("[create] gantry shaft {pos:?}: the write of its part was refused");
        }
    }
    let list = with_world(|w| w.dims[dim].take_gantries()).unwrap_or_default();
    let mut keep = Vec::new();
    for mut g in list {
        // An entity doesn't tick in a column that isn't loaded.
        if !lv.is_loaded(g.carriage()) {
            keep.push(g);
            continue;
        }
        if g.per_tick.is_none() {
            g.per_tick = Some(0.0);
            show_gantry(lv, &g);
        }
        let key = g.key();
        let sp = g.shaft_pos();
        // Loaded moving, it goes on once its shaft has a speed.
        let unsolved = super::unsolved(dim, sp);
        let shaft = gantry_shaft(lv, sp).map(|(facing, part, powered)| Shaft {
            facing,
            part,
            powered,
            speed: speed(dim, sp),
        });
        // `checkPinionShaft`, then its actors, which don't work on once it comes apart.
        let step = g.step(shaft);
        let gone = !unsolved && step == Step::Stop;
        if !gone && !g.carried.actors.is_empty() {
            let o = g.shaft_facing.offset();
            let at =
                [0, 1, 2].map(|a| f64::from(g.start[a]) + f64::from(o[a]) * f64::from(g.offset));
            let (stalled, changed) =
                actors::with_blocks_lent(dim, key, &mut g.blocks, &mut g.carried, |carried| {
                    actors::tick_actors(lv, key, carried, at)
                });
            gantry_changed(lv, &g, changed);
            g.carried.stalled = stalled;
            super::actor_draw::show_actors(lv, gantry_anchor(&g), &g.carried);
        }
        // Nor does it come apart at a column that isn't loaded: it waits for it.
        let waits = unsolved
            || matches!(step, Step::Move(v) if gantry_enters(&g, v).1.iter().any(|&(p, _)| !lv.is_loaded(p)));
        if waits {
            if g.per_tick != Some(0.0) {
                g.per_tick = Some(0.0);
                show_gantry(lv, &g);
            }
            keep.push(g);
            continue;
        }
        // `ContraptionCollider.collideBlocks`: run into the world, it comes apart.
        let step = match step {
            Step::Move(v) if gantry_collides(lv, &g, v) => Step::Stop,
            step => step,
        };
        match step {
            Step::Move(v) => {
                let turned = g.driven(v);
                // While one of its actors stalls it, it holds (`isStalled`).
                let v = if g.carried.stalled { 0.0 } else { v };
                if g.per_tick != Some(v) || anew {
                    g.per_tick = Some(v);
                    show_gantry(lv, &g);
                }
                g.moved(v);
                // Saved with the column it started from as it starts, as it moves or its actors
                // work ([`gantries_written`]), and as it stops.
                let shaft = g.start_shaft();
                let near = [0, 2].iter().all(|&a| shaft[a] >> 4 == g.start[a] >> 4);
                let first = v != 0.0 && g.offset == v;
                let on = (v != 0.0 || g.carried.stalled)
                    && !(near && super::super::entity_data::went_on(lv, shaft))
                    && lv.game_time() % 10 == 0;
                if first || on {
                    super::super::persist::mark_pos_unsaved(dim, g.start);
                }
                if turned {
                    let changed = actors::stop_with(lv, key, &mut g.blocks, &mut g.carried);
                    gantry_changed(lv, &g, changed);
                }
                keep.push(g);
            }
            Step::Stop => {
                // Its start's column, gone since, still holds it as saved: read now, not once it
                // has landed.
                load_start(lv, g.start);
                // `disassemble` at `BlockPos.containing(anchor + .5)`.
                let at = g.carriage();
                super::contraption_sound(lv, at, false);
                actors::stop_with(lv, key, &mut g.blocks, &mut g.carried);
                let shift = saturating_sub(at, g.start);
                let blocks: Vec<([i32; 3], u32)> = g
                    .blocks
                    .iter()
                    .map(|(o, id)| (add(add(g.start, *o), shift), *id))
                    .collect();
                let place = |o| add(at, o);
                let planned: HashSet<[i32; 3]> = blocks.iter().map(|(p, _)| *p).collect();
                actors::expect_back(lv, key, place, |p| planned.contains(&p));
                let written = put_back_over(lv, &blocks, &HashSet::new());
                let placed = Pose::translated(at.map(f64::from));
                colliders::lift_riders(lv, Owner::Gantry(key), placed);
                actors::release(lv, key, at, &mut g.carried, |p| written.contains(&p));
                draw::hide(lv, gantry_anchor(&g));
                super::super::persist::mark_pos_unsaved(dim, g.start);
                super::log::touch(dim, [g.start]);
            }
        }
    }
    with_world(|w| w.dims[dim].return_gantries(keep));
}

/// The blocks its addons' actors `changed` on the gantry `g`, to its clients and its save.
fn gantry_changed(
    lv: &mut ServerLevel<'_>,
    g: &create_engine::gantry::Moving,
    changed: Vec<([i32; 3], u32)>,
) {
    if changed.is_empty() {
        return;
    }
    super::super::persist::mark_pos_unsaved(lv.dim, g.start);
    for (o, state) in changed {
        let text = super::unnum(state).and_then(|s| lv.host.block_state_string(s));
        if let Some(text) = text {
            super::draw::restate(lv, gantry_anchor(g), o, &text);
        }
    }
}

/// The column a gantry started from, which keeps it, loaded and read.
fn load_start(lv: &mut ServerLevel<'_>, start: [i32; 3]) {
    if !lv.is_loaded(start) {
        super::load_columns(lv, &[(start, 0)]);
        // Refused once the server stops: what isn't there isn't read as empty.
        if lv.is_loaded(start) {
            crate::glue::ensure_column_in(lv, [start[0] >> 4, start[2] >> 4]);
        }
    }
}

/// Has the moving gantries written as they are now, with the columns they started from.
pub(super) fn keep_gantries(lv: &mut ServerLevel<'_>) {
    let starts = with_world(|w| {
        let all = w.dims[lv.dim].gantries.iter();
        all.map(|g| g.start).collect::<Vec<_>>()
    });
    for start in starts.unwrap_or_default() {
        load_start(lv, start);
        super::super::persist::mark_pos_unsaved(lv.dim, start);
    }
}

/// `GantryCarriageBlockEntity.tick` with `assembleNextTick` set, at the carriage's turn: on a
/// shaft it may start from, its structure leaves the world (`tryAssemble`).
pub(super) fn gantry_turn(lv: &mut ServerLevel<'_>, c: [i32; 3]) {
    use create_engine::gantry::{self, Moving};
    let dim = lv.dim;
    let Some(cf) = lv
        .name_props(c)
        .filter(|(n, _)| n == "create:gantry_carriage")
        .and_then(|(_, p)| prop(&p, "facing").and_then(dir_of))
    else {
        return;
    };
    let shaft = add(c, cf.opposite().offset());
    let Some((sf, part, powered)) = gantry_shaft(lv, shaft) else {
        return;
    };
    let v = gantry::pinion_speed(speed(dim, shaft));
    if !gantry::can_assemble_on(part, powered, v) {
        return;
    }
    let moving_dir = if v > 0.0 { sf } else { sf.opposite() };
    // `GantryCarriageBlockEntity.tryAssemble` forgets the last failure before it tries.
    set_exception(lv, c, None);
    let gather = |lv: &ServerLevel<'_>| {
        contraption::gather_gantry_loaded(
            &config::rules(),
            c,
            cf,
            moving_dir,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    let gathered = super::gather_with_windmills(lv, gather, |blocks| cells_of(c, blocks));
    let mut blocks = match gathered {
        Ok(b) => b,
        Err(r) => {
            set_exception(lv, c, Some(&r));
            return;
        }
    };
    // `tryAssemble`: a structure that would run into the world a block on doesn't start, and
    // so doesn't stop again on its first tick.
    if super::collides_at_start(lv, c, moving_dir, &blocks) {
        return;
    }
    let Some(air) = super::preflight_cells(lv, blocks.iter().map(|(o, _)| add(c, *o))) else {
        return;
    };
    let nth = with_world(|w| w.dims[dim].next_gantry(c)).unwrap_or(1);
    let key = gantry::key(c, nth);
    // The carriage is one of its own blocks: `carry` takes its owner with it.
    let placer = crate::glue::advancements::owner(dim, c);
    let (
        mut carried,
        actors::AssemblyRollback {
            taken_parts,
            failed_storage,
            original_glue,
        },
    ) = actors::carry(lv, key, c, &blocks, |p| p == shaft);
    let refused = take_blocks(lv, c, &blocks, air, &failed_storage);
    super::drop_refused_for(
        lv,
        key,
        c,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut carried,
    );
    if blocks.is_empty() {
        actors::release_storage(lv, key, |o| add(c, o), |_| false);
        actors::return_original_glue(lv, &mut carried, original_glue);
        return;
    }
    super::contraption_sound(lv, c, true);
    crate::glue::advancements::assembled_for(lv, placer, &blocks);
    let limit = sequence_limit(dim, shaft, true);
    let g = Moving {
        start: c,
        nth,
        carriage_facing: cf,
        shaft_facing: sf,
        offset: 0.0,
        per_tick: Some(0.0),
        axis_motion: 0.0,
        blocks,
        carried,
        limit,
    };
    show_gantry(lv, &g);
    super::super::persist::mark_pos_unsaved(dim, c);
    with_world(|w| w.dims[dim].gantries.push(g));
    let steadies = contraption::Steadies::sliding(&config::rules());
    super::cabins::ride(lv, Owner::Gantry(key), c, steadies);
    super::log::touch(dim, [c]);
}

/// A cell of the world and the block of a structure, as its offset, that enters it.
type Entered = ([i32; 3], [i32; 3]);

/// The way gantry `g` goes moving `v` a tick along its shaft, and the cells its leading blocks enter.
fn gantry_enters(g: &create_engine::gantry::Moving, v: f32) -> (Dir, Vec<Entered>) {
    use create_engine::piston::{colliders, entered_cells};
    let dir = if v > 0.0 {
        g.shaft_facing
    } else {
        g.shaft_facing.opposite()
    };
    let leading = colliders(&g.blocks, dir);
    let cells = entered_cells(g.start, g.shaft_facing, g.offset, dir, &leading);
    (dir, cells)
}

/// Whether gantry `g`, moving `v` a tick along its shaft, meets the world where it is
/// (`isCollidingWithWorld`, as a piston's structure does).
pub(super) fn gantry_collides(
    lv: &ServerLevel<'_>,
    g: &create_engine::gantry::Moving,
    v: f32,
) -> bool {
    let (dir, cells) = gantry_enters(g, v);
    cells.into_iter().any(|(cell, local)| {
        let breaks = || actors::breaker_clears(lv, g.key(), &g.carried, local, cell);
        create_engine::piston::stopped(lv, (cell, local), dir, breaks)
    })
}

/// What tells clients of a moving gantry: the shaft its carriage started on.
fn gantry_anchor(g: &create_engine::gantry::Moving) -> draw::Anchor {
    draw::Anchor {
        at: g.start_shaft(),
        key: g.key(),
    }
}

/// The moving gantries that started on the shaft at `pos`, whose column came back, to their
/// clients as they are now.
pub(super) fn show_gantries_on(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let on = with_world(|w| {
        let all = w.dims[lv.dim].gantries.iter();
        all.filter(|g| g.start_shaft() == pos)
            .cloned()
            .collect::<Vec<_>>()
    });
    for g in on.unwrap_or_default() {
        show_gantry(lv, &g);
    }
}

/// The pistons' and gantries' stand-ins tell of their structures to those who don't have their
/// anchors in view.
pub(super) fn tell_away(lv: &mut ServerLevel<'_>) {
    use super::stand_in;
    let dim = lv.dim;
    let Some((pistons, gantries)) = with_world(|w| {
        let d = &w.dims[dim];
        let gantries = d.gantries.iter().map(gantry_anchor);
        (
            d.pistons.keys().copied().collect::<Vec<_>>(),
            gantries.collect::<Vec<_>>(),
        )
    }) else {
        return;
    };
    for pos in pistons {
        if let Some(entity) = colliders::carrier(dim, Owner::Anchor(pos, 0)) {
            stand_in::sync(lv, pos.into(), entity, |lv| show_piston(lv, pos));
        }
    }
    for anchor in gantries {
        if let Some(entity) = colliders::carrier(dim, Owner::Gantry(anchor.key)) {
            stand_in::sync(lv, anchor, entity, |lv| {
                let g = with_world(|w| {
                    let mut all = w.dims[lv.dim].gantries.iter();
                    all.find(|g| g.key() == anchor.key).cloned()
                });
                if let Some(g) = g.flatten() {
                    show_gantry(lv, &g);
                }
            });
        }
    }
}

/// A moving gantry to its clients, gliding along the shaft line from its offset at its speed.
fn show_gantry(lv: &mut ServerLevel<'_>, g: &create_engine::gantry::Moving) {
    let reach = g.reach(
        |p| gantry_shaft(lv, p).map(|(facing, part, _)| (facing, part)),
        |p| lv.is_loaded(p),
    );
    let origin = g.carriage_facing.offset();
    draw::show_glide(
        lv,
        gantry_anchor(g),
        draw::Glide {
            origin,
            blocks: &g.blocks,
            dir: g.shaft_facing.offset(),
            offset: g.offset,
            per_tick: g.per_tick.unwrap_or(0.0),
            clamp: Some(reach),
            rope: false,
        },
    );
}

// ---------------------------------------------------------------------------------------------
// Mechanical pistons

/// `facing` taken `n` blocks, held at the ends of `i32`.
fn slide(facing: Dir, n: i32) -> [i32; 3] {
    facing.offset().map(|v| v.saturating_mul(n))
}

/// A block's world position on a piston's structure at `offset` blocks out.
pub(super) fn piston_world(
    anchor: [i32; 3],
    local: [i32; 3],
    facing: Dir,
    offset: i32,
) -> [i32; 3] {
    add(add(anchor, local), slide(facing, offset))
}

/// `MechanicalPistonBlock.playerWillDestroy`, `MechanicalPistonHeadBlock.playerWillDestroy` and
/// `PistonExtensionPoleBlock.playerWillDestroy` for the block at `pos` when `player` breaks it
/// ([`create_engine::piston::breaks`]).
pub(super) fn broken(host: &mut dyn ServerHost, player: u128, pos: [i32; 3]) {
    // A deployer's fake player is only known as the one acting.
    let acting = || host.players().acting_player();
    let Some(player) = host.player(player).or_else(acting) else {
        return;
    };
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let drops = !crate::glue::items::creative(&*host, player);
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let lv = &mut lv;
    let most = config::rules().max_piston_poles;
    let broken = create_engine::piston::breaks(most, pos, |p| super::poles::pole_cell(lv, p));
    for p in broken.cells {
        lv.destroy_block(p, drops);
    }
    let Some(base) = broken.retracts else {
        return;
    };
    lv.set_property(base, "state", "retracted", update_all());
    let moved = broken.resets
        && with_world(|w| {
            let m = w.dims[lv.dim].pistons.get_mut(&base);
            m.map(|m| m.offset = 0.0).is_some()
        }) == Some(true);
    if moved {
        show_piston(lv, base);
    }
}

/// `LinearActuatorBlockEntity.remove` of a piston that went while it moved: the structure goes
/// back and the piston's line breaks, always with drops
/// (`MechanicalPistonBlockEntity.disassemble`).
pub(super) fn land_removed_piston(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    moving: create_engine::world::Moving,
    written: &HashSet<[i32; 3]>,
) {
    use create_engine::piston::PoleCell;
    let Some(facing) = moving.facing else {
        return;
    };
    let structure = piston_cells(pos, &moving, facing);
    let landed = put_back_piston(lv, pos, moving, Some(written));
    let most = config::rules().max_piston_poles;
    let line = create_engine::piston::piston_breaks(most, pos, facing, |p| {
        if landed.contains(&p) || !written.contains(&p) {
            return super::poles::pole_cell(lv, p);
        }
        // Written over: what it was written over still counts.
        let under = structure.iter().find(|(q, _)| *q == p);
        under.map_or(PoleCell::Other, |(_, s)| super::poles::line_cell(*s))
    });
    for p in line {
        if landed.contains(&p) || !written.contains(&p) {
            lv.destroy_block(p, true);
        }
    }
}

/// The blocks of piston `pos`'s structure and the cells they go back to, but for the one in the
/// piston's own.
fn piston_cells(
    pos: [i32; 3],
    m: &create_engine::world::Moving,
    facing: Dir,
) -> Vec<([i32; 3], u32)> {
    let grid = m.offset.round() as i32;
    m.blocks
        .iter()
        .map(|(l, s)| (piston_world(m.anchor, *l, facing, grid), *s))
        .filter(|(p, _)| *p != pos)
        .collect()
}

/// The moving pistons' actors tick, as the contraption entity does before the piston's block
/// entity. The piston moves, and answers a speed change, at its own turn ([`piston_turn`]).
pub(super) fn tick_pistons(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let clears = with_world(|w| std::mem::take(&mut w.dims[dim].piston_exception_clears))
        .unwrap_or_default();
    for pos in clears {
        set_exception(lv, pos, None);
    }
    let moving: Vec<[i32; 3]> =
        with_world(|w| w.dims[dim].pistons.keys().copied().collect()).unwrap_or_default();
    for pos in moving {
        if let Some(facing) = super::create_info(lv.block(pos)).and_then(|(_, i)| i.facing) {
            tick_piston_actors(lv, pos, facing);
        }
    }
}

/// `LinearActuatorBlockEntity.tick` at the piston's turn. With `assembleNextTick` set
/// (`flagged`) a still piston turning assembles (`assemble`), a moving one stopped comes apart or
/// waits (`tryDisassemble`), and one moving on is shown at its new speed (`sendData`), none of
/// them moving this tick; else a running one moves.
pub(super) fn piston_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3], flagged: bool) {
    let dim = lv.dim;
    let changed = with_world(|w| {
        let changes = &mut w.dims[dim].piston_changes;
        let before = changes.len();
        changes.retain(|p| *p != pos);
        changes.len() != before
    }) == Some(true);
    let rpm = speed(dim, pos);
    let waiting = with_world(|w| w.dims[dim].pistons.get(&pos).map(|m| m.waiting)).flatten();
    match (waiting, flagged) {
        (None, true) if rpm != 0.0 => assemble_piston(lv, pos, rpm),
        (Some(false), true) if rpm == 0.0 => try_disassemble_piston(lv, pos),
        (Some(false), true) => {}
        (Some(false), false) => move_piston(lv, pos, rpm),
        _ => {}
    }
    if changed || (flagged && waiting.is_some()) {
        show_piston(lv, pos);
    }
}

/// The rest of `LinearActuatorBlockEntity.tick` for a running piston: it slides
/// `getMovementSpeed` and is put back at its end, or where it meets the world
/// (`tryDisassemble`). Clients glide the structure.
fn move_piston(lv: &mut ServerLevel<'_>, pos: [i32; 3], rpm: f32) {
    let dim = lv.dim;
    let Some(facing) = super::create_info(lv.block(pos)).and_then(|(_, i)| i.facing) else {
        return;
    };
    let stalled = with_world(|w| w.dims[dim].pistons.get(&pos).map(|m| m.carried.stalled))
        .flatten()
        .unwrap_or(false);
    // `moveAndCollideContraption`: moved into the world, it stops at the whole offset it
    // came from (`collided`).
    if !stalled && piston_collides(lv, pos, facing, rpm) {
        let extends = with_world(|w| {
            use create_engine::piston::{grid_offset, movement};
            let m = w.dims[dim].pistons.get_mut(&pos)?;
            let v = m.step(rpm, facing);
            m.offset = grid_offset(grid_offset(m.offset, m.range) - v, m.range);
            Some(movement(rpm, facing, m.offset, m.range) > 0.0)
        });
        try_disassemble_piston(lv, pos);
        // `MechanicalPistonBlockEntity.collided`: taken apart while it extends, it starts again with
        // what it met.
        if extends.flatten() == Some(true) {
            with_world(|w| {
                let d = &mut w.dims[dim];
                if !d.pistons.contains_key(&pos) {
                    d.request_assembly(Block::MechanicalPiston, pos);
                }
            });
        }
        return;
    }
    let mut locked = false;
    let end = with_world(|w| {
        let m = w.dims[dim].pistons.get_mut(&pos)?;
        let v = m.step(rpm, facing);
        // `LinearActuatorBlockEntity.tick`: a sequenced limit is used up as it moves; at
        // its end the structure is set where it is (`forceMove`).
        if let Some(l) = m.limit.filter(|l| *l > 0.0) {
            let left = (l - v.abs()).max(0.0);
            m.limit = Some(left);
            locked = left == 0.0;
        }
        if !stalled {
            m.offset += v;
        }
        let end = m.offset <= 0.0 || m.offset >= m.range as f32;
        if end {
            m.offset = m.offset.clamp(0.0, m.range as f32);
        }
        Some(end)
    })
    .flatten();
    if locked {
        show_piston(lv, pos);
    }
    if end == Some(true) {
        try_disassemble_piston(lv, pos);
    } else {
        super::moved_on(lv, pos);
    }
}

/// Whether piston `pos`'s structure, moved on a tick at `rpm`, meets the world
/// (`ContraptionCollider.isCollidingWithWorld`): a cell its leading blocks enter holds a block
/// with a collision shape that can't be replaced, and that no breaker there can break.
pub(super) fn piston_collides(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir, rpm: f32) -> bool {
    use create_engine::piston::{Line, entered_cells, stopped};
    let dim = lv.dim;
    let Some(m) = with_world(|w| w.dims[dim].pistons.get(&pos).cloned()).flatten() else {
        return false;
    };
    let v = m.step(rpm, facing);
    if v == 0.0 {
        return false;
    }
    let dir = if v > 0.0 { facing } else { facing.opposite() };
    let to = m.offset + v;
    let line = Line {
        facing,
        range: m.range,
        initial: m.initial,
    };
    let leading = line.colliders(&m.blocks, dir);
    entered_cells(m.anchor, facing, to, dir, &leading)
        .into_iter()
        .any(|(cell, local)| {
            let breaks = || actors::breaker_clears(lv, pos, &m.carried, local, cell);
            let blocked = || stopped(lv, (cell, local), dir, breaks);
            line.stops(dir, local, || super::poles::pole_cell(lv, cell), blocked)
        })
}

/// `LinearActuatorBlockEntity.tryDisassemble`: by its movement mode, a stopped piston puts its
/// structure back (`MOVE_PLACE`, or `MOVE_PLACE_RETURNED` at its starting offset) or keeps it
/// together, still, until its speed changes (`waitingForSpeedChange`).
fn try_disassemble_piston(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let mode = super::option_at(dim, pos);
    let keep = with_world(|w| {
        let m = w.dims[dim].pistons.get_mut(&pos)?;
        let keep = mode == 2 || (mode == 1 && m.offset.round() as i32 != m.initial);
        m.waiting = keep;
        Some(keep)
    })
    .flatten();
    match keep {
        Some(true) => show_piston(lv, pos),
        Some(false) => disassemble_piston(lv, pos),
        None => {}
    }
    super::super::persist::mark_pos_unsaved(dim, pos);
}

/// A moving piston's actors at its offset now; clients hear when it stalls or moves on, after its
/// turn. Only
/// pistons carrying actors do anything.
fn tick_piston_actors(lv: &mut ServerLevel<'_>, pos: [i32; 3], facing: Dir) {
    let dim = lv.dim;
    let Some((mut carried, anchor, offset)) = with_world(|w| {
        let m = w.dims[dim].pistons.get_mut(&pos)?;
        if m.carried.actors.is_empty() {
            return None;
        }
        Some((std::mem::take(&mut m.carried), m.anchor, m.offset))
    })
    .flatten() else {
        return;
    };
    let o = facing.offset();
    let at = [0, 1, 2].map(|a| f64::from(anchor[a]) + f64::from(o[a]) * f64::from(offset));
    let stalled = actors::tick_actors(lv, pos, &mut carried, at);
    let changed = stalled != carried.stalled;
    carried.stalled = stalled;
    super::actor_draw::show_actors(lv, pos, &carried);
    put_piston_carried(lv, pos, carried);
    if changed {
        with_world(|w| w.dims[dim].piston_changes.push(pos));
    }
}

/// What the piston at `pos` carries goes back to its structure, which waits to land where one of
/// its own actors broke the piston.
pub(super) fn put_piston_carried(lv: &ServerLevel<'_>, pos: [i32; 3], carried: Carried) {
    with_world(|w| {
        let d = &mut w.dims[lv.dim];
        let mut removed = d.removed_anchors.iter_mut().rev();
        let gone = removed.find_map(|r| match &mut r.structure {
            Structure::Piston(m) if r.pos == pos => Some(m),
            _ => None,
        });
        if let Some(m) = d.pistons.get_mut(&pos).or(gone) {
            m.carried = carried;
        }
    });
}

/// `PistonContraption.customBlockRemoval`'s `66 | 16` for the piston's `moving` state: no
/// neighbour hears of it.
fn piston_moving() -> BlockUpdateFlags {
    BlockUpdateFlags::MOVE_BY_PISTON | BlockUpdateFlags::CLIENTS | BlockUpdateFlags::KNOWN_SHAPE
}

/// `3 | 16`, the piston's stop (`MechanicalPistonBlockEntity.disassemble`,
/// `PistonContraption.customBlockPlacement`): neighbours hear of it, their shapes don't.
fn piston_stopped() -> BlockUpdateFlags {
    update_all() | BlockUpdateFlags::KNOWN_SHAPE
}

/// `MechanicalPistonBlockEntity.assemble`: the head, poles and structure leave the world.
fn assemble_piston(lv: &mut ServerLevel<'_>, pos: [i32; 3], rpm: f32) {
    use create_engine::piston;
    let dim = lv.dim;
    let Some((block, Some(facing))) = super::create_info(lv.block(pos)).map(|(b, i)| (b, i.facing))
    else {
        return;
    };
    let extended = lv
        .name_props(pos)
        .is_some_and(|(_, p)| prop(&p, "state") == Some("extended"));
    let cell = |p: [i32; 3]| super::poles::pole_cell(lv, p);
    let c = match piston::collect(
        config::rules().max_piston_poles,
        pos,
        facing,
        extended,
        cell,
    ) {
        Ok(c) => c,
        Err(r) => {
            set_exception(lv, pos, Some(&r));
            return;
        }
    };
    // `LinearActuatorBlockEntity.tick`: a normal return from `assemble` forgets the last
    // failure, even one that didn't start for its length.
    set_exception(lv, pos, None);
    let m = piston::movement(rpm, facing, c.progress as f32, c.range);
    let result = c.progress as f32 + m.signum() * 0.5;
    if m == 0.0 || result <= 0.0 || result >= c.range as f32 {
        return;
    }
    // The poles' and head's own states, then the structure in front (searched from the anchor,
    // pushed the way it moves).
    let sticky = block == Block::StickyMechanicalPiston;
    let head = state_with(
        &*lv.host,
        "create:mechanical_piston_head",
        &[
            ("facing", dir_name(facing)),
            ("type", if sticky { "sticky" } else { "normal" }),
        ],
    );
    let pole = state_with(
        &*lv.host,
        "create:piston_extension_pole",
        &[("facing", dir_name(facing))],
    );
    let (Some(head), Some(pole)) = (head, pole) else {
        return;
    };
    let pole_worlds: Vec<[i32; 3]> = c
        .poles
        .iter()
        .map(|(l, _)| piston_world(c.anchor, *l, facing, c.progress))
        .collect();
    let mut exclude = pole_worlds;
    exclude.push(pos);
    let gather = |lv: &ServerLevel<'_>| {
        piston::gather_piston_loaded(
            &config::rules(),
            c.anchor,
            facing,
            m < 0.0,
            sticky,
            &exclude,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    let cells = |blocks: &Vec<([i32; 3], u32)>| cells_of(c.anchor, blocks);
    let gathered = super::gather_with_windmills(lv, gather, cells);
    let structure = match gathered {
        Ok(s) => s,
        Err(r) => {
            set_exception(lv, pos, Some(&r));
            return;
        }
    };
    let back = slide(facing, c.progress);
    let mut blocks: Vec<([i32; 3], u32)> = c
        .poles
        .iter()
        .map(|(l, is_head)| (*l, if *is_head { head } else { pole }))
        .chain(
            structure
                .iter()
                .map(|(off, s)| (saturating_sub(*off, back), *s)),
        )
        .collect();
    // What rides with it (actors, storage, glue; offsets as the blocks', from the anchor at
    // offset 0), then off the world: everything but the piston.
    let origin = piston_world(c.anchor, [0; 3], facing, c.progress);
    // `assemble`: a structure that would run into the world a block on doesn't start.
    let dir = if m > 0.0 { facing } else { facing.opposite() };
    let line = piston::Line {
        facing,
        range: c.range,
        initial: c.progress,
    };
    let leading = line.colliders(&blocks, dir);
    let collides = piston::start_cells(origin, dir, &leading)
        .into_iter()
        .any(|(cell, local)| {
            let blocked = || super::blocked_at_start(lv, origin, &blocks, (cell, local), dir);
            line.stops(dir, local, || super::poles::pole_cell(lv, cell), blocked)
        });
    if collides {
        return;
    }
    let (local, cells): (Vec<_>, Vec<_>) = blocks
        .iter()
        .filter_map(|(l, s)| {
            let p = add(origin, *l);
            (p != pos).then_some(((*l, *s), (p, *s)))
        })
        .unzip();
    let Some(air) = super::preflight_cells(lv, cells.iter().map(|(p, _)| *p)) else {
        return;
    };
    let (
        mut carried,
        actors::AssemblyRollback {
            taken_parts,
            failed_storage,
            original_glue,
        },
    ) = actors::carry(lv, pos, origin, &local, |p| p == pos);
    // An encased pole's sleeve stays where its pole leaves it.
    let refused = super::remove_cells_leaving(lv, &cells, &failed_storage, |lv, p, state| {
        super::poles::is_stock_pole_aligned(state, facing.axis())
            .then(|| super::poles::empty_sleeve_state(lv, p, facing.axis()))
            .flatten()
            .unwrap_or_else(|| super::emptied_at(lv, p, air))
    });
    super::drop_refused_for(
        lv,
        pos,
        origin,
        &refused,
        &taken_parts,
        &mut blocks,
        &mut carried,
    );
    if refused.len() == cells.len() {
        actors::release_storage(lv, pos, |o| add(origin, o), |_| false);
        actors::return_original_glue(lv, &mut carried, original_glue);
        return;
    }
    super::contraption_sound(lv, pos, true);
    crate::glue::advancements::assembled(lv, pos, &blocks);
    // Its structure is out of the world whether or not the piston's own state changes (it may
    // already read moving), so it moves either way.
    if !lv.set_property(pos, "state", "moving", piston_moving()) {
        crate::create_log!("[create] piston {pos:?}: its state did not change to moving");
    }
    super::super::persist::mark_pos_unsaved(dim, pos);
    let moving = create_engine::world::Moving {
        anchor: c.anchor,
        blocks,
        offset: c.progress as f32,
        range: c.range,
        carried,
        initial: c.progress,
        facing: Some(facing),
        waiting: false,
        limit: sequence_limit(dim, pos, true),
    };
    show_moving_piston(lv, pos, &moving, facing);
    with_world(|w| w.dims[dim].pistons.insert(pos, moving));
    let steadies = contraption::Steadies::sliding(&config::rules());
    super::cabins::ride(lv, Owner::Anchor(pos, 0), origin, steadies);
    super::log::touch(dim, [pos]);
}

/// `tryDisassemble`: the structure goes back into the world at the nearest whole offset; the
/// piston is extended unless all the way in.
fn disassemble_piston(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(m) = with_world(|w| w.dims[dim].pistons.remove(&pos)).flatten() else {
        return;
    };
    put_back_piston(lv, pos, m, None);
}

/// The structure of piston `pos` back in the world at its nearest whole offset, and the piston
/// extended or retracted; or, with the piston gone, the cells `written` since: a block that would
/// land on what was written there drops. The cells its blocks went back to.
fn put_back_piston(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    mut m: create_engine::world::Moving,
    written: Option<&HashSet<[i32; 3]>>,
) -> HashSet<[i32; 3]> {
    super::contraption_sound(lv, pos, false);
    actors::stop_with(lv, pos, &mut m.blocks, &mut m.carried);
    let Some(facing) = m.facing else {
        return HashSet::new();
    };
    let own = written.is_none();
    let grid = m.offset.round() as i32;
    let cells = piston_cells(pos, &m, facing);
    super::load_columns(lv, &cells);
    super::log::touch(lv.dim, cells.iter().map(|c| c.0).chain([pos]));
    let origin = piston_world(m.anchor, [0; 3], facing, grid);
    let place = |l| add(origin, l);
    let planned: HashSet<[i32; 3]> = cells.iter().map(|(p, _)| *p).collect();
    actors::expect_back(lv, pos, place, |p| planned.contains(&p));
    // `MechanicalPistonBlockEntity.disassemble`: extended before the structure lands; the head
    // landing in the piston's own cell retracts it instead (`customBlockPlacement`).
    let stopped = own && lv.set_property(pos, "state", "extended", piston_stopped());
    let mut rest = Vec::with_capacity(cells.len());
    let mut refilled = HashSet::new();
    let refill_flags = super::super::server::update_all() | BlockUpdateFlags::MOVE_BY_PISTON;
    let cells = match written {
        Some(written) => super::not_written_over(lv, &cells, written),
        None => cells,
    };
    for &(p, state) in &cells {
        if super::poles::is_stock_pole_aligned(state, facing.axis())
            && let Some(filled) = super::poles::refill_sleeve_state(lv, p, facing.axis())
            && lv.set_state(p, filled, refill_flags)
        {
            refilled.insert(p);
        } else {
            rest.push((p, state));
        }
    }
    let mut landed = put_back_blocks(lv, &rest);
    landed.extend(refilled);
    let placed = Pose::translated(origin.map(f64::from));
    colliders::lift_riders(lv, Owner::Anchor(pos, 0), placed);
    if own {
        let retracted = grid <= 0 && lv.set_property(pos, "state", "retracted", piston_stopped());
        // Only a written state sends the block updates of its stop, which don't start it
        // again.
        if !stopped && !retracted {
            crate::create_log!("[create] piston {pos:?}: its state did not change as it stopped");
        }
    }
    actors::release(lv, pos, origin, &mut m.carried, |p| landed.contains(&p));
    draw::hide(lv, pos);
    super::super::persist::mark_pos_unsaved(lv.dim, pos);
    landed
}

/// A moving piston to its clients: its blocks (offset from the anchor at offset 0) gliding
/// along its facing from its offset now at the blocks a tick it moves (none while stalled,
/// `ContraptionStallPacket`).
fn show_piston(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(m) = with_world(|w| w.dims[dim].pistons.get(&pos).cloned()).flatten() else {
        return;
    };
    let facing = super::create_info(lv.block(pos)).and_then(|(_, i)| i.facing);
    let Some(facing) = facing.or(m.facing) else {
        return;
    };
    show_moving_piston(lv, pos, &m, facing);
}

/// [`show_piston`] for the moving piston `m` of the piston at `pos`, facing `facing`.
fn show_moving_piston(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    m: &create_engine::world::Moving,
    facing: Dir,
) {
    // Nothing moves it without its column.
    let per_tick = if m.carried.stalled || m.waiting || !lv.is_loaded(pos) {
        0.0
    } else {
        m.step(speed(lv.dim, pos), facing)
    };
    let origin = saturating_sub(m.anchor, pos);
    draw::show_glide(
        lv,
        pos,
        draw::Glide {
            origin,
            blocks: &m.blocks,
            dir: facing.offset(),
            offset: m.offset,
            per_tick,
            clamp: Some(m.reach()),
            rope: false,
        },
    );
}

// ---------------------------------------------------------------------------------------------
// Saved with the block entities, in the column format an older version kept

/// Windmills and mechanical bearings (`windmills`), chassis ranges (`chassis`) and the options
/// picked on value boxes (`modes`): an older version's column data, or one block entity's
/// (`Contraptions::load_entity`).
pub(super) fn chunk_load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let dim = lv.dim;
    let windmills = windmills_from_nbt(lv, data);
    let most = config::rules().max_chassis_range;
    let ranges: Vec<([i32; 3], i32)> = quads(data, "chassis")
        .iter()
        .map(|c| ([c[0], c[1], c[2]], c[3].clamp(1, most)))
        .collect();
    let modes: Vec<([i32; 3], u8)> = quads(data, "modes")
        .iter()
        .map(|c| ([c[0], c[1], c[2]], c[3].clamp(0, 2) as u8))
        .collect();
    let pistons = pistons_from_nbt(lv, data);
    let gantries = gantries_from_nbt(lv, data);
    with_world(|w| {
        for (p, m) in windmills {
            w.read_windmill(dim, p, m);
        }
        let d = &mut w.dims[dim];
        d.chassis_told.extend(ranges.iter().map(|r| r.0));
        d.chassis_range.extend(ranges);
        d.scroll_options.extend(modes);
        for g in gantries {
            if !d.gantry_moves(g.key()) {
                d.gantries.push(g);
            }
        }
        for (p, m) in pistons {
            d.pistons.insert(p, m);
            d.piston_changes.push(p);
        }
    });
}

/// The position-and-number records (`chassis`, `modes`) under `key`; none for a missing,
/// mistyped or ragged array.
fn quads<'a>(data: &'a Compound, key: &str) -> &'a [[i32; 4]] {
    match data.get(&key.into()) {
        Some(Tag::IntArray(v)) => crate::glue::records(v).unwrap_or_default(),
        _ => &[],
    }
}

pub(super) fn chunk_save(lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
    let dim = lv.dim;
    let in_chunk = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (chunk[0], chunk[1]);
    let Some((windmills, ranges, modes, pistons)) = with_world(|w| {
        let d = &w.dims[dim];
        let mut ranges: Vec<([i32; 3], i32)> = d
            .chassis_range
            .iter()
            .filter(|(p, _)| in_chunk(p))
            .map(|(p, r)| (*p, *r))
            .collect();
        ranges.sort();
        let mut modes: Vec<([i32; 3], i32)> = d
            .scroll_options
            .iter()
            .filter(|(p, _)| in_chunk(p))
            .map(|(p, m)| (*p, i32::from(*m)))
            .collect();
        modes.sort();
        let mut pistons: Vec<([i32; 3], create_engine::world::Moving)> = d
            .pistons
            .iter()
            .filter(|(p, _)| in_chunk(p))
            .map(|(p, m)| (*p, m.clone()))
            .collect();
        pistons.sort_by_key(|(p, _)| *p);
        (
            w.column_windmills(dim, chunk[0], chunk[1]),
            ranges,
            modes,
            pistons,
        )
    }) else {
        return;
    };
    let rows_tag = |rows: Vec<([i32; 3], i32)>| {
        (!rows.is_empty()).then(|| {
            Tag::IntArray(
                rows.iter()
                    .flat_map(|(p, v)| [p[0], p[1], p[2], *v])
                    .collect(),
            )
        })
    };
    crate::glue::put_or_remove(
        data,
        "pistons",
        (!pistons.is_empty()).then(|| pistons_to_nbt(lv, &pistons)),
    );
    crate::glue::put_or_remove(data, "modes", rows_tag(modes));
    crate::glue::put_or_remove(data, "chassis", rows_tag(ranges));
    crate::glue::put_or_remove(
        data,
        "windmills",
        (!windmills.is_empty()).then(|| windmills_to_nbt(lv, &windmills)),
    );
}

/// The moving gantries that started in column `chunk`, under `gantries` in its attachment: the
/// carriage they started from is no block while they move, so no block entity can keep them
/// (`GantryContraptionEntity` is an entity of its own).
pub(super) fn gantries_save(lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
    let gantries: Vec<create_engine::gantry::Moving> = with_world(|w| {
        w.dims[lv.dim]
            .gantries
            .iter()
            .filter(|g| (g.start[0] >> 4, g.start[2] >> 4) == (chunk[0], chunk[1]))
            .cloned()
            .collect()
    })
    .unwrap_or_default();
    if !gantries.is_empty() {
        data.insert("gantries".into(), gantries_to_nbt(lv, &gantries));
    }
}

/// An addon hinge's own (`hinge`): the facing it kept and the signed speed it turns at.
fn hinge_to_nbt(h: &bearing::Hinge) -> Compound {
    Compound::from([
        ("facing".into(), Tag::Int(h.facing.index())),
        ("rpm".into(), Tag::Float(h.rpm.to_bits())),
    ])
}

/// [`hinge_to_nbt`] read back: None for a damaged one.
fn hinge_from_nbt(c: &Compound) -> Option<bearing::Hinge> {
    let Some(Tag::Compound(h)) = c.get(&"hinge".into()) else {
        return None;
    };
    let facing = match h.get(&"facing".into()) {
        Some(Tag::Int(i)) => Dir::from_index(*i)?,
        _ => return None,
    };
    let rpm = match h.get(&"rpm".into()) {
        Some(Tag::Float(bits)) => Some(f32::from_bits(*bits)).filter(|v| v.is_finite())?,
        _ => return None,
    };
    Some(bearing::Hinge { facing, rpm })
}

/// What the actors of the structure turning at `pos` are doing now, once they are found.
fn turning_actors(c: &mut Compound, dim: usize, pos: [i32; 3]) {
    BEARING_CARRIED.with_borrow(|m| {
        if let Some(carried) = m.get(&(dim, pos)) {
            super::actor_state::save(c, carried);
        }
    });
}

pub(super) fn windmills_to_nbt(
    lv: &dyn Names,
    all: &[([i32; 3], create_engine::world::Windmill)],
) -> Tag {
    Tag::List(
        all.iter()
            .map(|(p, w)| {
                let mut c = Compound::new();
                c.insert("pos".into(), Tag::IntArray(p.to_vec()));
                if let Some(t) = actors::storage_to_nbt(lv, *p) {
                    c.insert("storage".into(), t);
                }
                super::cabins::save(lv, *p, &mut c);
                actors::extras_to_nbt(&mut c, &w.extras);
                turning_actors(&mut c, lv.dim(), *p);
                structure_to_nbt(lv, &mut c, &w.blocks);
                // Its angle as of its last tick, with that game time, its speed and what is left
                // of its sequenced limit (`SequencedAngleLimit`): a load goes on from there. A
                // windmill's as much as a mechanical bearing's (`write` saves `Angle` for
                // either). The game time is two words, low then high.
                turn_numbers(&mut c, w.turn);
                // Its kind of bearing: 0 windmill, 1 mechanical bearing, 2 addon hinge
                // (`sails[3]`, an older save's `isWindmill` bool).
                let kind = match w.kind {
                    BearingKind::Windmill => 0,
                    BearingKind::Mechanical => 1,
                    BearingKind::Hinge => 2,
                };
                c.insert(
                    "sails".into(),
                    Tag::IntArray(vec![w.sails as i32, i32::from(w.clockwise), 0, kind]),
                );
                if let Some(h) = &w.hinge {
                    c.insert("hinge".into(), Tag::Compound(hinge_to_nbt(h)));
                }
                Tag::Compound(c)
            })
            .collect(),
    )
}

fn turn_numbers(c: &mut Compound, t: Turn) {
    c.insert(
        "turn".into(),
        Tag::IntArray(vec![
            t.angle.to_bits() as i32,
            t.since as i32,
            (t.since >> 32) as i32,
            t.rpm.to_bits() as i32,
        ]),
    );
    super::limit_to_nbt(c, t.limit);
    c.insert(STANDS.into(), Tag::Byte(1));
}

/// Saved with a turn whose angle is the one the structure had as it was saved, and which goes on
/// from there. 0.2.12 and older saved a turn as it was last set, without this.
const STANDS: &str = "Stands";

/// The turn of the bearing at `pos` as it is now, into its saved structure.
pub(super) fn live_turn(dim: usize, pos: [i32; 3], c: &mut Compound) {
    with_world(|w| {
        if let Some(w) = w.dims[dim].windmills.get(&pos) {
            turn_numbers(c, w.turn);
        }
    });
    turning_actors(c, dim, pos);
}

/// Blocks (offsets and states) as a save keeps them: `blocks` offsets, `states` texts.
pub(super) fn structure_to_nbt(lv: &dyn Names, c: &mut Compound, blocks: &[([i32; 3], u32)]) {
    c.insert(
        "blocks".into(),
        Tag::IntArray(blocks.iter().flat_map(|(o, _)| *o).collect()),
    );
    let states = blocks
        .iter()
        .map(|(_, s)| Tag::String(lv.state_text(*s).unwrap_or_default().as_str().into()))
        .collect();
    c.insert("states".into(), Tag::List(states));
}

/// What [`structure_to_nbt`] wrote. None for offsets that are not whole positions, for a state
/// per block that is not there for each of them, or for a state that is no text; a state this
/// game no longer has leaves only its block out.
pub(super) fn structure_from_nbt(
    lv: &ServerLevel<'_>,
    c: &Compound,
) -> Option<Vec<([i32; 3], u32)>> {
    let Some(Tag::IntArray(offsets)) = c.get(&"blocks".into()) else {
        return None;
    };
    let Some(Tag::List(states)) = c.get(&"states".into()) else {
        return None;
    };
    let offsets = crate::glue::records::<3, _>(offsets)?;
    if offsets.len() != states.len() {
        return None;
    }
    let mut blocks = Vec::with_capacity(offsets.len());
    for (o, s) in offsets.iter().zip(states) {
        let Tag::String(s) = s else { return None };
        if let Some(id) = state_of_text(&*lv.host, &s.to_string_lossy()) {
            blocks.push((*o, id));
        }
    }
    Some(blocks)
}

/// Moving and waiting pistons (`pistons`), as `LinearActuatorBlockEntity` and its contraption
/// entity save them: anchor, offset, range, starting offset, waiting, facing, and the blocks.
/// Their actors are found again from the blocks; their storage, controls, the kinds turned off
/// and glue are saved with them.
pub(super) fn pistons_to_nbt(
    lv: &dyn Names,
    all: &[([i32; 3], create_engine::world::Moving)],
) -> Tag {
    Tag::List(
        all.iter()
            .filter_map(|(p, m)| {
                let facing = m.facing?.index();
                let mut c = Compound::new();
                c.insert("pos".into(), Tag::IntArray(p.to_vec()));
                if let Some(t) = actors::storage_to_nbt(lv, *p) {
                    c.insert("storage".into(), t);
                }
                super::cabins::save(lv, *p, &mut c);
                structure_to_nbt(lv, &mut c, &m.blocks);
                actors::extras_to_nbt(&mut c, &m.carried);
                piston_numbers(&mut c, m, facing);
                Some(Tag::Compound(c))
            })
            .collect(),
    )
}

/// `LinearActuatorBlockEntity.write`'s numbers of a moving piston, into its saved structure's
/// compound: where it is, whether it waits, its sequenced limit.
fn piston_numbers(c: &mut Compound, m: &create_engine::world::Moving, facing: i32) {
    super::limit_to_nbt(c, m.limit);
    c.insert(
        "piston".into(),
        Tag::IntArray(vec![
            m.anchor[0],
            m.anchor[1],
            m.anchor[2],
            m.offset.to_bits() as i32,
            m.range,
            m.initial,
            i32::from(m.waiting),
            facing,
        ]),
    );
}

/// The numbers of the moving piston at `pos` as they are now, into its saved structure.
pub(super) fn live_piston(dim: usize, pos: [i32; 3], c: &mut Compound) {
    with_world(|w| {
        if let Some(m) = w.dims[dim].pistons.get(&pos)
            && let Some(facing) = m.facing
        {
            piston_numbers(c, m, facing.index());
            super::actor_state::save(c, &m.carried);
        }
    });
}

pub(super) fn pistons_from_nbt(
    lv: &ServerLevel<'_>,
    data: &Compound,
) -> Vec<([i32; 3], create_engine::world::Moving)> {
    let Some(Tag::List(list)) = data.get(&"pistons".into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|c| {
            let Tag::Compound(c) = c else { return None };
            let Some(Tag::IntArray(p)) = c.get(&"pos".into()) else {
                return None;
            };
            let Some(Tag::IntArray(v)) = c.get(&"piston".into()) else {
                return None;
            };
            let [x, y, z] = p[..] else { return None };
            let [ax, ay, az, offset, range, initial, waiting, facing] = v[..] else {
                return None;
            };
            // Everything is checked before anything is published (storage, loaded limit).
            let facing = Dir::from_index(facing)?;
            if !(1..=create_engine::sane::MAX_OFFSET as i32).contains(&range) {
                return None;
            }
            let blocks = structure_from_nbt(lv, c)?;
            let pos = [x, y, z];
            if super::anchor_moves(lv.dim, pos) {
                return None;
            }
            let carried = actors::with_extras(
                actors::bearing_actors(&*lv.host, &blocks),
                &actors::extras_from_nbt(&*lv.host, c),
            );
            actors::storage_from_nbt(lv, pos, c.get(&"storage".into()));
            super::cabins::load(lv, pos, c);
            let limit = super::saved_limit(c);
            Some((
                pos,
                create_engine::world::Moving {
                    anchor: [ax, ay, az],
                    blocks,
                    offset: crate::glue::f32_from_int_bits(offset).clamp(0.0, range as f32),
                    range,
                    carried,
                    initial: initial.clamp(0, range),
                    facing: Some(facing),
                    waiting: waiting == 1,
                    limit,
                },
            ))
        })
        .collect()
}

/// Moving gantries (`gantries`, in the column their carriage started from), as
/// `GantryContraptionEntity` saves itself: where it started, its carriage's and shaft line's
/// facings, how far it went, what is left of its sequenced limit, and the blocks. What they
/// carry is saved and found again as a piston's is. `nth` tells those from one block apart; one
/// saved without it (up to 0.2.4) is as many as were saved from there before it, and of those
/// only the last has what is under `storage`: they kept it in one place.
fn gantries_to_nbt(lv: &ServerLevel<'_>, all: &[create_engine::gantry::Moving]) -> Tag {
    Tag::List(
        all.iter()
            .map(|g| {
                let mut c = Compound::new();
                c.insert("pos".into(), Tag::IntArray(g.start.to_vec()));
                c.insert("nth".into(), Tag::Int(g.nth));
                if let Some(t) = actors::storage_to_nbt(lv, g.key()) {
                    c.insert("storage".into(), t);
                }
                super::cabins::save(lv, g.key(), &mut c);
                structure_to_nbt(lv, &mut c, &g.blocks);
                actors::extras_to_nbt(&mut c, &g.carried);
                gantry_numbers(&mut c, g);
                Tag::Compound(c)
            })
            .collect(),
    )
}

/// How the gantry is on its way, into its saved compound.
fn gantry_numbers(c: &mut Compound, g: &create_engine::gantry::Moving) {
    super::limit_to_nbt(c, g.limit);
    c.insert(
        "gantry".into(),
        Tag::IntArray(vec![
            g.carriage_facing.index(),
            g.shaft_facing.index(),
            g.offset.to_bits() as i32,
        ]),
    );
}

/// Column `chunk` of level `dim` is written now: the gantries that started there as they are,
/// moved since their column's data was set. None when there are none.
pub(crate) fn gantries_written(dim: usize, chunk: [i32; 2]) -> Option<impl FnOnce(&mut Compound)> {
    let all = with_world(|w| {
        let all = w.dims[dim].gantries.iter();
        all.filter(|g| [g.start[0] >> 4, g.start[2] >> 4] == chunk)
            .cloned()
            .collect::<Vec<_>>()
    })
    .filter(|all| !all.is_empty())?;
    Some(move |data: &mut Compound| {
        let Some(Tag::List(list)) = data.get_mut(&"gantries".into()) else {
            return;
        };
        for c in list {
            let Tag::Compound(c) = c else { continue };
            let named = |g: &&create_engine::gantry::Moving| {
                matches!(c.get(&"pos".into()), Some(Tag::IntArray(p)) if p[..] == g.start)
                    && matches!(c.get(&"nth".into()), Some(Tag::Int(n)) if *n == g.nth)
            };
            if let Some(g) = all.iter().find(named) {
                gantry_numbers(c, g);
                super::actor_state::save(c, &g.carried);
            }
        }
    })
}

fn gantries_from_nbt(lv: &ServerLevel<'_>, data: &Compound) -> Vec<create_engine::gantry::Moving> {
    let Some(Tag::List(list)) = data.get(&"gantries".into()) else {
        return Vec::new();
    };
    let unnumbered: Vec<Option<&Tag>> = list
        .iter()
        .map(|c| match c {
            Tag::Compound(c) if !c.contains_key(&"nth".into()) => c.get(&"pos".into()),
            _ => None,
        })
        .collect();
    list.iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let Tag::Compound(c) = c else { return None };
            let Some(Tag::IntArray(p)) = c.get(&"pos".into()) else {
                return None;
            };
            let Some(Tag::IntArray(v)) = c.get(&"gantry".into()) else {
                return None;
            };
            let [x, y, z] = p[..] else { return None };
            let [carriage, shaft, offset] = v[..] else {
                return None;
            };
            // Everything is checked before anything is published (storage).
            let carriage_facing = Dir::from_index(carriage)?;
            let shaft_facing = Dir::from_index(shaft)?;
            let blocks = structure_from_nbt(lv, c)?;
            let start = [x, y, z];
            let same = |o: &&Option<&Tag>| **o == unnumbered[i];
            let (nth, storage) = match c.get(&"nth".into()) {
                Some(Tag::Int(nth @ 1..)) => (*nth, true),
                Some(_) => return None,
                None => (
                    unnumbered[..=i].iter().filter(same).count() as i32,
                    unnumbered[i + 1..].iter().find(same).is_none(),
                ),
            };
            let key = create_engine::gantry::key(start, nth);
            // A column loaded again while its gantry still runs brings nothing of it.
            if with_world(|w| w.dims[lv.dim].gantry_moves(key)) == Some(true) {
                return None;
            }
            let storage = c.get(&"storage".into()).filter(|_| storage);
            actors::storage_from_nbt(lv, key, storage);
            super::cabins::load(lv, key, c);
            Some(create_engine::gantry::Moving {
                start,
                nth,
                carriage_facing,
                shaft_facing,
                offset: crate::glue::f32_from_int_bits(offset),
                per_tick: None,
                axis_motion: 0.0,
                carried: actors::with_extras(
                    actors::bearing_actors(&*lv.host, &blocks),
                    &actors::extras_from_nbt(&*lv.host, c),
                ),
                // Its limit is set as it starts only (`limitMovement`), so no speed check resets it.
                limit: super::saved_limit(c),
                blocks,
            })
        })
        .collect()
}

pub(super) fn windmills_from_nbt(
    lv: &ServerLevel<'_>,
    data: &Compound,
) -> Vec<([i32; 3], create_engine::world::Windmill)> {
    let Some(Tag::List(list)) = data.get(&"windmills".into()) else {
        return Vec::new();
    };
    let now = lv.game_time();
    list.iter()
        .filter_map(|c| {
            let Tag::Compound(c) = c else { return None };
            let Some(Tag::IntArray(p)) = c.get(&"pos".into()) else {
                return None;
            };
            let Some(Tag::IntArray(sails)) = c.get(&"sails".into()) else {
                return None;
            };
            let [x, y, z] = p[..] else { return None };
            let [count, clockwise, angle, mechanical] = sails[..] else {
                return None;
            };
            // `read`'s `Angle` (the `turn` tag, falling back to the angle a save before turns
            // wrote): four words, or no turn tag at all.
            let saved_turn = match c.get(&"turn".into()) {
                Some(Tag::IntArray(t)) => Some(<[i32; 4]>::try_from(t.as_slice()).ok()?),
                Some(_) => return None,
                None => None,
            };
            // Everything is checked before anything is published (storage, loaded limit).
            let blocks = structure_from_nbt(lv, c)?;
            let pos = [x, y, z];
            // One that turns takes only its turn (`read_windmill`).
            if !super::anchor_moves(lv.dim, pos) {
                actors::storage_from_nbt(lv, pos, c.get(&"storage".into()));
                super::cabins::load(lv, pos, c);
            }
            let limit = super::saved_limit(c);
            // Which bearing it turns on (`isWindmill`), or an addon hinge (2) with the facing
            // and speed it kept, which it needs. It turns on at the speed it was saved turning
            // at: a windmill's sails' (`getGeneratedSpeed`), a mechanical bearing's the `Speed`
            // its block entity loads (`KineticBlockEntity.read`; `getAngularSpeed` reads
            // `getSpeed`), until an `onSpeedChanged`; a hinge's until it is asked again.
            let (kind, hinge) = match mechanical {
                1 => (BearingKind::Mechanical, None),
                2 => (BearingKind::Hinge, Some(hinge_from_nbt(c)?)),
                _ => (BearingKind::Windmill, None),
            };
            let turn = match saved_turn {
                Some([angle, lo, hi, rpm]) => {
                    let since = (i64::from(hi) << 32) | i64::from(lo as u32);
                    // An older version's turn may be long out of date: it is brought to where
                    // that version would show it.
                    let stands = c.contains_key(&STANDS.into());
                    let mut turn = Turn {
                        angle: crate::glue::f32_from_int_bits(angle),
                        since: if stands { now } else { since.min(now) },
                        rpm: crate::glue::f32_from_int_bits(rpm),
                        limit,
                    };
                    turn.settle(now);
                    turn
                }
                None => Turn {
                    angle: crate::glue::f32_from_int_bits(angle),
                    since: now,
                    rpm: 0.0,
                    limit,
                },
            };
            let extras = actors::extras_from_nbt(&*lv.host, c);
            Some((
                pos,
                create_engine::world::Windmill {
                    blocks,
                    sails: count.max(0) as u32,
                    clockwise: clockwise != 0,
                    kind,
                    turn,
                    // `AbstractContraptionEntity.readAdditional`'s `Stalled`.
                    stalled: extras.contexts.iter().any(|(_, c)| c.stall),
                    extras,
                    hinge,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod gantry_tests {
    use super::gantry_carriages_on;
    use crate::glue::advancements::{self, Owners};
    use crate::glue::contraptions::{Contraptions, num};
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{
        GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START, MOTOR, ROLLER, TestServer,
        isolated_assembly,
    };
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::{Compound, Tag};
    use create_engine::Block;
    use create_engine::kinetics::Dir;

    /// A gantry carriage is one of the blocks it carries, so `actors::carry` takes its owner
    /// (`Subsystem::carry_out`) as its turn assembles it: its placer, read before that,
    /// still earns `contraption_actors` for the roller on it. Reading the owner after the
    /// carry (`advancements::assembled`) finds none and awards nothing.
    #[test]
    fn tick_gantries_awards_contraption_actors_to_the_carriages_placer() {
        isolated_assembly(
            "glue::contraptions::bearings::gantry_tests::tick_gantries_awards_contraption_actors_to_the_carriages_placer",
            || {
                const PLAYER: u128 = 0xfeed;
                let (carriage, roller, shaft) = ([11, 65, 20], [11, 66, 20], [11, 64, 20]);
                // A motor turning a line of three gantry shafts along +x, a carriage on the
                // middle one facing up, and a roller on the carriage.
                let cells = [
                    ([9, 64, 20], MOTOR),
                    ([10, 64, 20], GANTRY_START),
                    (shaft, GANTRY_MIDDLE),
                    ([12, 64, 20], GANTRY_END),
                    (carriage, GANTRY_CARRIAGE),
                    (roller, ROLLER),
                ];
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.join(PLAYER);
                for (pos, name) in cells {
                    s.place(pos, name);
                }
                let placed = cells.map(|(pos, name)| (pos, num(s.state(name))));
                with_test_world(world, || {
                    with_world(|w| {
                        for (pos, id) in placed {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let rpm = with_world(|w| w.speed(0, shaft)).flatten().unwrap_or(0.0);
                    assert_ne!(rpm, 0.0, "the motor turns the gantry shaft");

                    // The placer, as a saved block entity's `Owner` gives them back.
                    let owner = Compound::from([(
                        "Owner".into(),
                        Tag::IntArray(vec![0, 0, 0, PLAYER as i32]),
                    )]);
                    Owners.load_entity(&mut s.level(), carriage, Block::GantryCarriage, &owner);
                    assert_eq!(advancements::owner(0, carriage), Some(PLAYER));

                    let mut lv = s.level();
                    gantry_carriages_on(&lv, shaft);
                    crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                    super::tick_gantries(&mut lv);
                    assert!(
                        lv.is_air(carriage) && lv.is_air(roller),
                        "the structure left"
                    );
                    assert_eq!(
                        with_world(|w| w.dims[0]
                            .gantries
                            .iter()
                            .map(|g| g.start)
                            .collect::<Vec<_>>()),
                        Some(vec![carriage]),
                    );
                    assert_eq!(advancements::owner(0, carriage), None, "carried off");
                    assert_eq!(
                        s.criteria,
                        [(PLAYER, "create:contraption_actors_builtin".to_owned())],
                    );
                });
            },
        );
    }

    /// A shaft at a column's border keeps its place in the line while the next column is away, and
    /// one that an older save has wrong there is right once that column is back.
    #[test]
    fn a_shaft_keeps_its_part_beside_a_column_that_is_away() {
        isolated_assembly(
            "glue::contraptions::bearings::gantry_tests::a_shaft_keeps_its_part_beside_a_column_that_is_away",
            || {
                let (last, first) = ([15, 64, 20], [16, 64, 20]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    s.place([14, 64, 20], GANTRY_START);
                    s.place([17, 64, 20], GANTRY_END);
                    let checked = |s: &mut TestServer, pos| {
                        with_world(|w| w.dims[0].gantry_checks.push(pos));
                        super::tick_gantries(&mut s.level());
                        let part =
                            |s: &mut TestServer, p| super::gantry_shaft(&s.level(), p).map(|g| g.1);
                        (part(s, last), part(s, first))
                    };
                    let middle = Some(create_engine::gantry::Part::Middle);
                    s.place(last, GANTRY_MIDDLE);
                    s.place(first, GANTRY_MIDDLE);
                    s.unloaded.insert([1, 1]);
                    assert_eq!(checked(&mut s, last).0, middle);
                    s.unloaded.clear();
                    s.place(last, GANTRY_END);
                    assert_eq!(checked(&mut s, first), (middle, middle));
                    s.place(first, crate::glue::trains::test_server::AIR);
                    let end = Some(create_engine::gantry::Part::End);
                    assert_eq!(checked(&mut s, last), (end, None));
                });
            },
        );
    }

    /// A gantry waits in front of a column that isn't loaded, and goes on once it is.
    #[test]
    fn a_gantry_waits_for_the_column_ahead() {
        isolated_assembly(
            "glue::contraptions::bearings::gantry_tests::a_gantry_waits_for_the_column_ahead",
            || {
                let (carriage, shaft) = ([8, 65, 20], [8, 64, 20]);
                let mut cells = vec![([-9, 64, 20], MOTOR), ([-8, 64, 20], GANTRY_START)];
                cells.extend((-7..24).map(|x| ([x, 64, 20], GANTRY_MIDDLE)));
                cells.extend([([24, 64, 20], GANTRY_END), (carriage, GANTRY_CARRIAGE)]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                for &(pos, name) in &cells {
                    s.place(pos, name);
                }
                let placed: Vec<_> = cells
                    .iter()
                    .map(|&(pos, name)| (pos, num(s.state(name))))
                    .collect();
                with_test_world(world, || {
                    with_world(|w| {
                        for (pos, id) in placed {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let mut lv = s.level();
                    gantry_carriages_on(&lv, shaft);
                    crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                    // Whichever way the motor turns it, the next column is away.
                    s.unloaded.extend([[-1, 1], [1, 1]]);
                    let run = |s: &mut TestServer| {
                        for _ in 0..400 {
                            super::tick_gantries(&mut s.level());
                        }
                        with_world(|w| w.dims[0].gantries.first().map(|g| (g.offset, g.per_tick)))
                            .flatten()
                    };
                    let (offset, per_tick) = run(&mut s).expect("it still moves");
                    assert!((7.0..9.0).contains(&offset.abs()), "{offset}");
                    assert_eq!(per_tick, Some(0.0));
                    s.unloaded.clear();
                    assert_eq!(run(&mut s), None, "it went on to the end of its line");
                    let mut there =
                        |x| s.level().block_state([x, 65, 20]) == Some(s.state(GANTRY_CARRIAGE));
                    assert!(!there(0) && !there(15));
                    assert!(there(-8) || there(24));
                });
            },
        );
    }

    /// `GantryContraptionEntity` is saved with its own data, not a cell's: its carriage is air
    /// while it moves, so its column's attachment keeps it, and it loads back from there.
    #[test]
    fn a_moving_gantry_is_saved_with_its_column_and_loads_back() {
        isolated_assembly(
            "glue::contraptions::bearings::gantry_tests::a_moving_gantry_is_saved_with_its_column_and_loads_back",
            || {
                let (carriage, roller, shaft) = ([11, 65, 20], [11, 66, 20], [11, 64, 20]);
                let cells = [
                    ([9, 64, 20], MOTOR),
                    ([10, 64, 20], GANTRY_START),
                    (shaft, GANTRY_MIDDLE),
                    ([12, 64, 20], GANTRY_END),
                    (carriage, GANTRY_CARRIAGE),
                    (roller, ROLLER),
                ];
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                for (pos, name) in cells {
                    s.place(pos, name);
                }
                let placed = cells.map(|(pos, name)| (pos, num(s.state(name))));
                with_test_world(world, || {
                    with_world(|w| {
                        for (pos, id) in placed {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let mut lv = s.level();
                    gantry_carriages_on(&lv, shaft);
                    crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                    super::tick_gantries(&mut lv);
                    assert!(lv.is_air(carriage), "the structure left");

                    let column = [carriage[0] >> 4, carriage[2] >> 4];
                    let mut saved = Compound::new();
                    Contraptions.chunk_data_save(&lv, column, &mut saved);
                    with_world(|w| w.dims[0].gantries.clear());
                    Contraptions.chunk_load(&mut lv, column, &saved);

                    let loaded = with_world(|w| w.dims[0].gantries.clone()).unwrap_or_default();
                    assert_eq!(loaded.len(), 1);
                    assert_eq!(loaded[0].start, carriage);
                    assert_eq!(loaded[0].carriage_facing, Dir::Up);
                    assert_eq!(loaded[0].shaft_facing, Dir::East);
                    let mut offsets: Vec<[i32; 3]> = loaded[0].blocks.iter().map(|b| b.0).collect();
                    offsets.sort();
                    assert_eq!(offsets, [[0, 0, 0], [0, 1, 0]]);
                });
            },
        );
    }
}

#[cfg(test)]
mod click_tests {
    use super::*;
    use crate::glue::trains::test_server::{PISTON_EAST, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::prelude::PlayersHost as _;
    use crate::platform::{BlockHit, Hand, ItemStack, LevelDimension, LogicalSide};

    /// The player clicking, not sneaking, with what their hand shows.
    fn clicker_with(
        player: crate::platform::PlayerRef,
        held: Option<&str>,
    ) -> super::super::Clicker {
        super::super::Clicker {
            player: Some(player),
            fake: false,
            sneaking: false,
            held: held.map(str::to_owned),
        }
    }

    const PLAYER: u128 = 0xA11CE;
    const AT: [i32; 3] = [0, 64, 0];
    /// The state `state_with` builds for the sticky piston (`state` left at its default).
    const STICKY_PISTON_EAST: &str =
        "create:sticky_mechanical_piston[facing=east,axis_along_first=true]";

    fn click_at(pos: [i32; 3], stack: Option<&ItemStack>, face: Dir) -> BlockClick<'_> {
        crate::platform::__private::parts_installation::block_click(
            LogicalSide::Server,
            LevelDimension::Overworld,
            pos,
            BlockHit::new(
                [
                    f64::from(pos[0]) + 0.5,
                    f64::from(pos[1]) + 0.5,
                    f64::from(pos[2]) + 0.5,
                ],
                face.offset(),
                false,
            ),
            Hand::Main,
            stack,
            (PLAYER, 0),
        )
    }

    /// `MechanicalPistonBlock.useItemOn`: an empty hand queues the piston's assembly, and a slime
    /// ball on its front makes a retracted one sticky, using one ball.
    #[test]
    fn a_pistons_empty_hand_assembles_and_a_slime_ball_makes_it_sticky() {
        isolated_assembly(
            "glue::contraptions::bearings::click_tests::a_pistons_empty_hand_assembles_and_a_slime_ball_makes_it_sticky",
            || {
                let extra = [(STICKY_PISTON_EAST, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    s.join(PLAYER);
                    s.standing = vec![(PLAYER, [0.5, 64.0, 0.5])];
                    s.place(AT, PISTON_EAST);
                    s.tag_item("c:slimeballs", "minecraft:slime_ball");
                    let player = s.player(PLAYER).unwrap();

                    let empty = click_at(AT, None, Dir::East);
                    let c = clicker_with(player, None);
                    assert_eq!(
                        use_piston(&mut s.level(), &c, &empty),
                        Some(InteractionResult::Success)
                    );
                    assert_eq!(
                        with_world(|w| w.dims[0].piston_checks.contains(&AT)),
                        Some(true),
                        "the piston assembles at its next turn"
                    );

                    let ball = s.stack_of("minecraft:slime_ball", 2);
                    assert!(crate::glue::items::set_held(
                        &mut s,
                        player,
                        Hand::Main,
                        Some(ball.clone())
                    ));
                    let slime = click_at(AT, Some(&ball), Dir::East);
                    let c = clicker_with(player, Some("minecraft:slime_ball"));
                    assert_eq!(
                        use_piston(&mut s.level(), &c, &slime),
                        Some(InteractionResult::Success)
                    );
                    let (name, _) = s.level().name_props(AT).unwrap();
                    assert_eq!(name, "create:sticky_mechanical_piston");
                    assert_eq!(
                        s.sounds
                            .iter()
                            .filter(|s| *s == "create:slime_added")
                            .count(),
                        1,
                        "the slime ball sounds once"
                    );
                    assert_eq!(
                        crate::glue::items::held(&s, player, Hand::Main).map(|s| s.count()),
                        Some(1),
                        "one ball is used"
                    );

                    // Off the front of a retracted piston, the ball is no click it takes.
                    s.place(AT, PISTON_EAST);
                    let top = click_at(AT, Some(&ball), Dir::Up);
                    let c = clicker_with(player, Some("minecraft:slime_ball"));
                    assert_eq!(use_piston(&mut s.level(), &c, &top), None);
                    let (name, _) = s.level().name_props(AT).unwrap();
                    assert_eq!(name, "create:mechanical_piston");

                    // Another mod's ball, by the tag.
                    let c = clicker_with(player, Some("minecraft:stone"));
                    assert_eq!(use_piston(&mut s.level(), &c, &slime), None);
                    s.tag_item("c:slimeballs", "minecraft:stone");
                    let made = use_piston(&mut s.level(), &c, &slime);
                    assert_eq!(made, Some(InteractionResult::Success));
                    let (name, _) = s.level().name_props(AT).unwrap();
                    assert_eq!(name, "create:sticky_mechanical_piston");
                });
            },
        );
    }

    /// A slime ball glues a chassis' sides, and sneaking with an empty hand unglues one, each
    /// with `SLIME_ADDED` at `.5` volume and pitch 1: once for each side it changed.
    #[test]
    fn a_chassis_glued_or_unglued_sounds_like_slime_once_per_side() {
        use crate::glue::trains::test_server::LINEAR_CHASSIS_X;
        const TOP: &str = "create:linear_chassis[axis=x,sticky_bottom=false,sticky_top=true]";
        const BOTTOM: &str = "create:linear_chassis[axis=x,sticky_bottom=true,sticky_top=false]";
        const BOTH: &str = "create:linear_chassis[axis=x,sticky_bottom=true,sticky_top=true]";

        isolated_assembly(
            "glue::contraptions::bearings::click_tests::a_chassis_glued_or_unglued_sounds_like_slime_once_per_side",
            || {
                let extra = [(TOP, 1), (BOTTOM, 2), (BOTH, 3)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    s.join(PLAYER);
                    s.standing = vec![(PLAYER, [0.5, 64.0, 0.5])];
                    s.place(AT, LINEAR_CHASSIS_X);
                    s.tag_item("c:slimeballs", "minecraft:slime_ball");
                    let player = s.player(PLAYER).unwrap();
                    let slime = |s: &TestServer| {
                        s.sounds
                            .iter()
                            .filter(|s| *s == "create:slime_added")
                            .count()
                    };

                    let c = clicker_with(player, Some("minecraft:slime_ball"));
                    assert_eq!(
                        use_chassis(&mut s.level(), AT, [1, 0, 0], &c),
                        Some(InteractionResult::Success)
                    );
                    assert_eq!(slime(&s), 1, "one side glued, one sound");
                    let (_, p) = s.level().name_props(AT).unwrap();
                    assert_eq!(super::prop(&p, "sticky_top"), Some("true"));

                    // The clicked side is glued: every other side it may takes the slime too.
                    assert_eq!(
                        use_chassis(&mut s.level(), AT, [1, 0, 0], &c),
                        Some(InteractionResult::Success)
                    );
                    assert_eq!(slime(&s), 2);
                    let (_, p) = s.level().name_props(AT).unwrap();
                    assert_eq!(super::prop(&p, "sticky_bottom"), Some("true"));

                    let c = super::super::Clicker {
                        player: Some(player),
                        fake: false,
                        sneaking: true,
                        held: None,
                    };
                    assert_eq!(
                        use_chassis(&mut s.level(), AT, [1, 0, 0], &c),
                        Some(InteractionResult::Success),
                        "an empty sneaking hand unglues"
                    );
                    assert_eq!(slime(&s), 3);
                    let (_, p) = s.level().name_props(AT).unwrap();
                    assert_eq!(super::prop(&p, "sticky_top"), Some("false"));
                });
            },
        );
    }
}

#[cfg(test)]
mod nbt_tests {
    use super::*;
    use crate::glue::contraptions::num;
    use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::world::{BearingKind, Windmill};

    /// One storage block with nothing in it, as a saved structure's `storage` tag.
    fn storage_tag() -> Tag {
        Tag::List(vec![Tag::Compound(Compound::from([
            ("pos".into(), Tag::IntArray(vec![0, 0, 0])),
            ("items".into(), Tag::List(Vec::new())),
        ]))])
    }

    fn stones(n: usize) -> Tag {
        Tag::List(vec![Tag::String(STONE.into()); n])
    }

    /// A piston's saved entry at `[1, 2, 3]` with a storage block.
    fn piston(blocks: Vec<i32>, states: usize, range: i32, facing: i32) -> Compound {
        Compound::from([
            ("pos".into(), Tag::IntArray(vec![1, 2, 3])),
            (
                "piston".into(),
                Tag::IntArray(vec![0, 0, 0, 0, range, 0, 0, facing]),
            ),
            ("blocks".into(), Tag::IntArray(blocks)),
            ("states".into(), stones(states)),
            ("storage".into(), storage_tag()),
        ])
    }

    fn pistons(entry: Compound) -> Compound {
        Compound::from([("pistons".into(), Tag::List(vec![Tag::Compound(entry)]))])
    }

    #[test]
    fn a_piston_entry_is_checked_whole_before_its_storage_is_published() {
        isolated_assembly(
            "glue::contraptions::bearings::nbt_tests::a_piston_entry_is_checked_whole_before_its_storage_is_published",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let lv = s.level();
                let key = [1, 2, 3];
                let bad = [
                    // A facing outside the six, either way.
                    piston(vec![0, 0, 0], 1, 3, 6),
                    piston(vec![0, 0, 0], 1, 3, -1),
                    // A range no piston has.
                    piston(vec![0, 0, 0], 1, 0, 2),
                    piston(
                        vec![0, 0, 0],
                        1,
                        create_engine::sane::MAX_OFFSET as i32 + 1,
                        2,
                    ),
                    // A ragged offsets array.
                    piston(vec![0, 0, 0, 1], 1, 3, 2),
                    // A state missing for a block, or one too many.
                    piston(vec![0, 0, 0, 0, 1, 0], 1, 3, 2),
                    piston(vec![0, 0, 0], 2, 3, 2),
                ];
                for entry in bad {
                    assert!(pistons_from_nbt(&lv, &pistons(entry)).is_empty());
                    assert!(
                        actors::storage_to_nbt(&lv, key).is_none(),
                        "a refused entry published its storage"
                    );
                }
                let loaded = pistons_from_nbt(&lv, &pistons(piston(vec![0, 0, 0], 1, 3, 2)));
                assert_eq!(loaded.len(), 1);
                assert_eq!(loaded[0].0, key);
                assert_eq!(loaded[0].1.facing, Some(Dir::ALL[2]));
                assert_eq!(loaded[0].1.blocks.len(), 1);
                assert!(actors::storage_to_nbt(&lv, key).is_some());
            },
        );
    }

    #[test]
    fn chunk_save_drops_the_keys_of_what_is_gone() {
        isolated_assembly(
            "glue::contraptions::bearings::nbt_tests::chunk_save_drops_the_keys_of_what_is_gone",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mut data = Compound::new();
                    for key in ["pistons", "modes", "chassis", "windmills", "kept"] {
                        data.insert(key.into(), Tag::Int(1));
                    }
                    chunk_save(&lv, [0, 0], &mut data);
                    for key in ["pistons", "modes", "chassis", "windmills"] {
                        assert!(data.get(&key.into()).is_none(), "{key} stayed");
                    }
                    assert!(data.get(&"kept".into()).is_some());

                    with_world(|w| {
                        w.dims[0].chassis_range.insert([1, 64, 1], 3);
                        w.dims[0].scroll_options.insert([2, 64, 2], 1);
                    });
                    chunk_save(&lv, [0, 0], &mut data);
                    assert!(data.get(&"chassis".into()) == Some(&Tag::IntArray(vec![1, 64, 1, 3])));
                    assert!(data.get(&"modes".into()) == Some(&Tag::IntArray(vec![2, 64, 2, 1])));

                    // The same compound reused for another column holds nothing of the first's.
                    chunk_save(&lv, [1, 0], &mut data);
                    assert!(data.get(&"chassis".into()).is_none());
                    assert!(data.get(&"modes".into()).is_none());
                });
            },
        );
    }

    #[test]
    fn a_windmill_round_trips_through_the_shared_structure_helpers() {
        isolated_assembly(
            "glue::contraptions::bearings::nbt_tests::a_windmill_round_trips_through_the_shared_structure_helpers",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let stone = num(s.state(STONE));
                let lv = s.level();
                let key = [4, 5, 6];
                let mut saved = Windmill {
                    blocks: vec![([0, 1, 0], stone), ([0, 2, 0], stone)],
                    sails: 9,
                    clockwise: false,
                    kind: BearingKind::Mechanical,
                    // A game time past 32 bits, negative, to tell the words apart.
                    turn: Turn {
                        angle: 45.5,
                        since: -(1 << 33) - 7,
                        rpm: 16.0,
                        limit: Some(30.0),
                    },
                    stalled: false,
                    extras: Default::default(),
                    hinge: None,
                };
                let tag = windmills_to_nbt(&lv, &[(key, saved.clone())]);
                let Tag::List(list) = &tag else {
                    panic!("windmills are a list");
                };
                let Tag::Compound(entry) = &list[0] else {
                    panic!("a windmill is a compound");
                };
                let mut shared = Compound::new();
                structure_to_nbt(&lv, &mut shared, &saved.blocks);
                for k in ["blocks", "states"] {
                    assert!(entry.get(&k.into()) == shared.get(&k.into()));
                }

                // A partial sails array, a ragged or mismatched structure, and a turn of the
                // wrong size are refused, without publishing the entry's storage.
                let bad = |key: &str, tag: Tag| {
                    let mut c = entry.clone();
                    c.insert(key.into(), tag);
                    c.insert("storage".into(), storage_tag());
                    Compound::from([("windmills".into(), Tag::List(vec![Tag::Compound(c)]))])
                };
                let ragged = Tag::IntArray(vec![0, 1, 0, 0]);
                for data in [
                    bad("sails", Tag::IntArray(vec![9, 0, 0])),
                    bad("blocks", ragged),
                    bad("states", stones(1)),
                    bad("turn", Tag::IntArray(vec![0, 0, 0])),
                ] {
                    assert!(windmills_from_nbt(&lv, &data).is_empty());
                    assert!(
                        actors::storage_to_nbt(&lv, key).is_none(),
                        "a refused entry published its storage"
                    );
                }

                let data = Compound::from([("windmills".into(), tag.clone())]);
                let mut again = saved.clone();
                again.turn.since = lv.game_time();
                assert_eq!(windmills_from_nbt(&lv, &data), vec![(key, again.clone())]);

                // 0.2.12's says when it was set: it goes on from where 0.2.12 would show it.
                let old = |c: &Compound| {
                    let list = Tag::List(vec![Tag::Compound(c.clone())]);
                    Compound::from([("windmills".into(), list)])
                };
                let mut c = entry.clone();
                c.remove(&STANDS.into());
                let mut shown = saved.clone();
                shown.turn.settle(lv.game_time());
                assert_ne!(shown.turn.angle, saved.turn.angle);
                assert_eq!(windmills_from_nbt(&lv, &old(&c)), vec![(key, shown)]);
                c.remove(&crate::glue::contraptions::SEQUENCED_LIMIT.into());
                saved.turn.limit = None;
                saved.turn.settle(lv.game_time());
                assert_eq!(windmills_from_nbt(&lv, &old(&c)), vec![(key, saved)]);
            },
        );
    }
}

#[cfg(test)]
mod stop_tests {
    use super::{chunk_load, chunk_save};
    use crate::glue::contraptions::num;
    use crate::glue::contraptions::put_back_removed;
    use crate::glue::server::ServerLevel;
    use crate::glue::trains::test_server::{
        AIR, BEARING_UP, COG_Y, MOTOR_UP, SLIME, STONE, TestServer, isolated_assembly,
    };
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::Compound;
    use create_engine::bearing::Turn;

    const MOTOR: [i32; 3] = [10, 64, 20];
    const BEARING: [i32; 3] = [10, 65, 20];
    const BLOCK: [i32; 3] = [10, 66, 20];
    /// The column the three are in.
    const CHUNK: [i32; 2] = [MOTOR[0] >> 4, MOTOR[2] >> 4];

    /// The bearings' tick, then the bearing's own turn in the block-entity walk.
    fn tick_bearings(lv: &mut ServerLevel<'_>) {
        let now = lv.game_time();
        let flagged = with_world(|w| {
            let block = create_engine::Block::MechanicalBearing;
            let flagged = w.dims[0].assembles_next_tick(block, BEARING);
            if !flagged {
                w.bearing_ticked(0, BEARING, now);
            }
            flagged
        });
        if flagged == Some(true) {
            crate::glue::contraptions::anchor_turn(lv, BEARING);
        }
    }

    /// A motor under the bearing and a stone above it, placed a tick ago: the motor turns the
    /// bearing, which told it (`onSpeedChanged`). The engine ids of the motor and the bearing.
    fn placed(s: &mut TestServer) -> [u32; 2] {
        for (pos, name) in [(MOTOR, MOTOR_UP), (BEARING, BEARING_UP), (BLOCK, STONE)] {
            s.place(pos, name);
        }
        let ids = [MOTOR_UP, BEARING_UP, STONE].map(|n| num(s.state(n)));
        with_world(|w| {
            for (pos, id) in [MOTOR, BEARING, BLOCK].into_iter().zip(ids) {
                w.apply_block_change(0, pos, 0, id, false);
            }
            w.tick(0, &mut Vec::new());
        });
        [ids[0], ids[1]]
    }

    /// The motor broken between two ticks (#644), then the bearings' tick of the next one,
    /// which the level tells of the speed change first (`flush_kinetic_callbacks`).
    fn motor_removed(s: &mut TestServer, motor: u32) {
        let air = num(s.state(AIR));
        with_world(|w| w.apply_block_change(0, MOTOR, motor, air, false));
        with_world(|w| w.flush_kinetic_callbacks(0));
        tick_bearings(&mut s.level());
    }

    /// The structure's angle and rpm.
    fn turn() -> Turn {
        with_world(|w| w.dims[0].windmills[&BEARING].turn).unwrap()
    }

    /// A motor one lower, with a small cogwheel between it and the bearing, so that a second
    /// cog can join the network beside it.
    const MOTOR_LOW: [i32; 3] = [10, 63, 20];
    const COG: [i32; 3] = [10, 64, 20];
    /// Beside the cog, where a small cogwheel meshes with another.
    const HEAVY: [i32; 3] = [10, 64, 21];

    /// The motor under a cogwheel under the bearing, a stone above it, the bearing in movement
    /// mode `mode`: the motor turns the network at 16 rpm, and the bearing's flag from its
    /// placement is set. The engine ids of the motor, the cog and air.
    fn cogged(s: &mut TestServer, mode: u8) -> (u32, u32, u32) {
        for (pos, name) in [
            (MOTOR_LOW, MOTOR_UP),
            (COG, COG_Y),
            (BEARING, BEARING_UP),
            (BLOCK, STONE),
        ] {
            s.place(pos, name);
        }
        let [motor, cog, bearing, stone] =
            [MOTOR_UP, COG_Y, BEARING_UP, STONE].map(|n| num(s.state(n)));
        let air = num(s.state(AIR));
        with_world(|w| {
            for (pos, id) in [MOTOR_LOW, COG, BEARING, BLOCK]
                .into_iter()
                .zip([motor, cog, bearing, stone])
            {
                w.apply_block_change(0, pos, 0, id, false);
            }
            w.dims[0].scroll_options.insert(BEARING, mode);
            w.tick(0, &mut Vec::new());
        });
        (motor, cog, air)
    }

    /// A second cog beside the first, with twice the impact the motor has capacity (as a line
    /// of machines would): the solve overstresses the network, and the level tells the bearing
    /// of its speed change (`flush_kinetic_callbacks`).
    fn overstress(s: &mut TestServer, cog: u32) {
        s.place(HEAVY, COG_Y);
        with_world(|w| {
            w.apply_block_change(0, HEAVY, 0, cog, false);
            w.dims[0].kinetics.set(
                HEAVY,
                create_engine::kinetics::Part {
                    impact: 2.0 * create_engine::Block::CreativeMotor.capacity(),
                    ..create_engine::kinetics::Part::cog(create_engine::kinetics::Axis::Y, false)
                },
            );
            w.tick(0, &mut Vec::new());
            w.flush_kinetic_callbacks(0);
        });
        assert_eq!(
            (super::speed(0, BEARING), super::theoretical(0, BEARING)),
            (0.0, 16.0),
            "overstressed: `getSpeed` 0, the `speed` field 16"
        );
    }

    /// The overstressing cog gone: the next solve clears the stress, told the same way.
    fn relieve(s: &mut TestServer, cog: u32, air: u32) {
        s.place(HEAVY, AIR);
        with_world(|w| {
            w.apply_block_change(0, HEAVY, cog, air, false);
            w.tick(0, &mut Vec::new());
            w.flush_kinetic_callbacks(0);
        });
        assert_eq!(
            (super::speed(0, BEARING), super::theoretical(0, BEARING)),
            (16.0, 16.0)
        );
    }

    /// The low motor broken between two ticks, then the bearings' tick of the next one.
    fn motor_gone(s: &mut TestServer, motor: u32, air: u32) {
        s.place(MOTOR_LOW, AIR);
        with_world(|w| w.apply_block_change(0, MOTOR_LOW, motor, air, false));
        with_world(|w| w.flush_kinetic_callbacks(0));
        tick_bearings(&mut s.level());
    }

    /// #661: `MechanicalBearingBlockEntity.tick` decides by the `speed` field, which overstress
    /// leaves; the structure turns at `getSpeed`, which it zeroes.
    #[test]
    fn an_overstressed_bearing_keeps_its_structure_still_until_the_stress_clears() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::an_overstressed_bearing_keeps_its_structure_still_until_the_stress_clears",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (motor, cog, air) = cogged(&mut s, 0);
                    tick_bearings(&mut s.level());
                    assert!(s.level().is_air(BLOCK), "assembled");
                    with_world(|w| {
                        w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.angle = 43.199_997;
                    });
                    // Overstressed: `onSpeedChanged(16)` rounds the angle and stops the turn;
                    // `tick` finds the field at 16 and keeps the structure.
                    overstress(&mut s, cog);
                    tick_bearings(&mut s.level());
                    assert!(s.level().is_air(BLOCK), "the stone stays with the bearing");
                    assert_eq!((turn().angle, turn().rpm), (43.0, 0.0));
                    tick_bearings(&mut s.level());
                    assert_eq!((turn().angle, turn().rpm), (43.0, 0.0), "standing still");
                    // The stress gone: `onSpeedChanged(0)` turns it on from where it stands.
                    relieve(&mut s, cog, air);
                    tick_bearings(&mut s.level());
                    assert!(s.level().is_air(BLOCK));
                    assert_eq!((turn().angle, turn().rpm), (43.0, 16.0));
                    // Its motor gone while overstressed: `removeSource` zeroes the field, and
                    // `tick` puts the structure back where it stands.
                    overstress(&mut s, cog);
                    motor_gone(&mut s, motor, air);
                    let stone = s.state(STONE);
                    assert_eq!(
                        s.level().block_state(BLOCK),
                        Some(stone),
                        "the stone is back"
                    );
                    assert!(
                        with_world(|w| w.dims[0].windmills.contains_key(&BEARING)) == Some(false),
                        "nothing runs"
                    );
                });
            },
        );
    }

    /// Overstressed, a `ROTATE_PLACE_RETURNED` bearing away from its start keeps its structure
    /// as it does stopped; with its motor gone the field is 0, and the mode decides as ever.
    #[test]
    fn an_overstressed_returned_bearing_away_from_its_start_keeps_its_structure() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::an_overstressed_returned_bearing_away_from_its_start_keeps_its_structure",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (motor, cog, air) = cogged(&mut s, 1);
                    tick_bearings(&mut s.level());
                    with_world(|w| {
                        w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.angle = 90.0;
                    });
                    overstress(&mut s, cog);
                    tick_bearings(&mut s.level());
                    assert!(s.level().is_air(BLOCK), "the stone stays with the bearing");
                    assert_eq!((turn().angle, turn().rpm), (90.0, 0.0));
                    motor_gone(&mut s, motor, air);
                    // `canDisassemble` is false at 90°: it keeps its structure, stopped.
                    assert!(s.level().is_air(BLOCK));
                    assert_eq!((turn().angle, turn().rpm), (90.0, 0.0));
                });
            },
        );
    }

    /// A powered bearing standing apart (as one loaded with its speed is) takes the structure in
    /// front of it when its network turns overstressed: that `onSpeedChanged` sets its flag, and
    /// the `speed` field isn't 0.
    #[test]
    fn a_bearing_standing_apart_takes_its_structure_when_its_network_turns_overstressed() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_bearing_standing_apart_takes_its_structure_when_its_network_turns_overstressed",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (_motor, cog, _air) = cogged(&mut s, 0);
                    with_world(|w| w.dims[0].bearing_checks.clear());
                    let stone = s.state(STONE);
                    assert_eq!(s.level().block_state(BLOCK), Some(stone));
                    overstress(&mut s, cog);
                    tick_bearings(&mut s.level());
                    assert!(s.level().is_air(BLOCK), "assembled by the overstress");
                    assert_eq!((turn().angle, turn().rpm), (0.0, 0.0));
                });
            },
        );
    }

    #[test]
    fn a_running_bearing_whose_motor_left_comes_apart_at_its_next_tick() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_running_bearing_whose_motor_left_comes_apart_at_its_next_tick",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let [motor, _] = placed(&mut s);
                    tick_bearings(&mut s.level());
                    assert!(
                        s.level().is_air(BLOCK),
                        "assembled: the stone left the world"
                    );
                    assert_eq!(turn().rpm, 16.0);
                    motor_removed(&mut s, motor);
                    // `ROTATE_PLACE`, the mode a bearing has unless its value box says
                    // otherwise: `tick` with the flag finds speed 0 and `disassemble`s.
                    let stone = s.state(STONE);
                    assert_eq!(
                        s.level().block_state(BLOCK),
                        Some(stone),
                        "the stone is back"
                    );
                    assert!(
                        with_world(|w| w.dims[0].windmills.contains_key(&BEARING)) == Some(false),
                        "nothing runs"
                    );
                    with_world(|w| w.tick(0, &mut Vec::new()));
                    tick_bearings(&mut s.level());
                    assert_eq!(s.level().block_state(BLOCK), Some(stone));
                });
            },
        );
    }

    #[test]
    fn a_returned_bearing_away_from_its_start_stays_and_stops_turning() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_returned_bearing_away_from_its_start_stays_and_stops_turning",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let [motor, _] = placed(&mut s);
                    tick_bearings(&mut s.level());
                    with_world(|w| {
                        // `ROTATE_PLACE_RETURNED`, turned 90° from where it started.
                        w.dims[0].scroll_options.insert(BEARING, 1);
                        w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.angle = 90.0;
                    });
                    motor_removed(&mut s, motor);
                    // `canDisassemble` is false: it keeps its structure, at the speed it has.
                    assert!(s.level().is_air(BLOCK), "the stone stays with the bearing");
                    assert_eq!(
                        turn(),
                        Turn {
                            angle: 90.0,
                            since: 0,
                            rpm: 0.0,
                            limit: None
                        }
                    );
                });
            },
        );
    }

    #[test]
    fn a_reversed_motor_rounds_the_angle_and_turns_the_structure_the_other_way() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_reversed_motor_rounds_the_angle_and_turns_the_structure_the_other_way",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    placed(&mut s);
                    tick_bearings(&mut s.level());
                    with_world(|w| {
                        w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.angle = 273.6;
                        // The motor's value box set to -16 rpm.
                        w.read_motor_setting(0, MOTOR, -16);
                        w.flush_kinetic_callbacks(0);
                    });
                    // `onSpeedChanged` rounded the angle as the change was told, before any tick,
                    // and its tick leaves it there: the structure turns on the other way.
                    let reversed = Turn {
                        angle: 274.0,
                        since: 0,
                        rpm: -16.0,
                        limit: None,
                    };
                    assert_eq!(turn(), reversed);
                    tick_bearings(&mut s.level());
                    assert!(s.level().is_air(BLOCK));
                    assert_eq!(turn(), reversed);
                });
            },
        );
    }

    /// A stone east of the bearing's axis, held by the slime block above the bearing: where it
    /// lands tells the quarter turn the structure was set down at.
    const ARM: [i32; 3] = [11, 66, 20];
    /// `ARM` after 90° about the bearing's axis (east taken north, as a quarter turn clockwise
    /// seen from above).
    const ARM_NORTH: [i32; 3] = [10, 66, 19];

    /// A motor under the bearing, a slime block above it with `ARM` beside that, the motor
    /// turning the bearing, whose structure is assembled: the engine ids of the motor, the
    /// bearing and the air. The bearing has the movement mode `mode`.
    fn arm_assembled(s: &mut TestServer, mode: u8) -> (u32, u32, u32) {
        for (pos, name) in [
            (MOTOR, MOTOR_UP),
            (BEARING, BEARING_UP),
            (BLOCK, SLIME),
            (ARM, STONE),
        ] {
            s.place(pos, name);
        }
        let [motor, bearing, slime, stone] =
            [MOTOR_UP, BEARING_UP, SLIME, STONE].map(|n| num(s.state(n)));
        let air = num(s.state(AIR));
        with_world(|w| {
            for (pos, id) in [MOTOR, BEARING, BLOCK, ARM]
                .into_iter()
                .zip([motor, bearing, slime, stone])
            {
                w.apply_block_change(0, pos, 0, id, false);
            }
            w.dims[0].scroll_options.insert(BEARING, mode);
            w.tick(0, &mut Vec::new());
        });
        tick_bearings(&mut s.level());
        assert!(s.level().is_air(BLOCK) && s.level().is_air(ARM));
        (motor, bearing, air)
    }

    /// The structure assembled again: the motor set back turns the bearing, which takes it two
    /// ticks later.
    fn assembled_again(s: &mut TestServer, motor: u32, air: u32) {
        s.place(MOTOR, MOTOR_UP);
        with_world(|w| w.apply_block_change(0, MOTOR, air, motor, false));
        for _ in 0..2 {
            with_world(|w| w.flush_kinetic_callbacks(0));
            tick_bearings(&mut s.level());
            with_world(|w| w.tick(0, &mut Vec::new()));
        }
        assert!(
            s.level().is_air(BLOCK) && s.level().is_air(ARM),
            "assembled again"
        );
    }

    /// #652: `onSpeedChanged` rounds the angle as the bearing's last tick left it, 4.8° behind
    /// what its next tick would reach. A structure whose motor is removed at 43.2° (nine ticks
    /// at 16 rpm) comes back at 0°; one removed at 48.0° (ten ticks) at 90°.
    #[test]
    fn a_structure_comes_back_at_the_quarter_of_the_angle_its_bearing_last_ticked_to() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_structure_comes_back_at_the_quarter_of_the_angle_its_bearing_last_ticked_to",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (motor, _bearing, air) = arm_assembled(&mut s, 0);
                    let mut again = false;
                    for (angle, since, lands, empty) in [
                        // Told of the removal after its tick at -1, before the one at 0.
                        (43.199_997, -1, ARM, ARM_NORTH),
                        // Told after its tick at 0.
                        (47.999_996, 0, ARM_NORTH, ARM),
                    ] {
                        if again {
                            assembled_again(&mut s, motor, air);
                        }
                        again = true;
                        with_world(|w| {
                            w.dims[0].windmills.get_mut(&BEARING).unwrap().turn = Turn {
                                angle,
                                since,
                                rpm: 16.0,
                                limit: None,
                            };
                        });
                        motor_removed(&mut s, motor);
                        let (slime, stone, air) = (s.state(SLIME), s.state(STONE), s.state(AIR));
                        assert_eq!(
                            (
                                s.level().block_state(BLOCK),
                                s.level().block_state(lands),
                                s.level().block_state(empty)
                            ),
                            (Some(slime), Some(stone), Some(air)),
                            "set down at the quarter of {angle}"
                        );
                        assert!(
                            with_world(|w| w.dims[0].windmills.contains_key(&BEARING))
                                == Some(false),
                            "nothing runs"
                        );
                    }
                });
            },
        );
    }

    /// A bearing that keeps its stopped structure reads the angle rounded as its last tick left
    /// it: 43.0 at nine ticks, 48.0 at ten.
    #[test]
    fn a_stopped_bearing_reads_the_angle_its_last_tick_left_rounded() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_stopped_bearing_reads_the_angle_its_last_tick_left_rounded",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (motor, _bearing, air) = arm_assembled(&mut s, 1);
                    let mut again = false;
                    for (angle, since, reads) in [
                        // Told of the removal after its tick at -1, before the one at 0.
                        (43.199_997, -1, 43.0),
                        // Told after its tick at 0.
                        (47.999_996, 0, 48.0),
                    ] {
                        if again {
                            assembled_again(&mut s, motor, air);
                        }
                        again = true;
                        with_world(|w| {
                            w.dims[0].windmills.get_mut(&BEARING).unwrap().turn = Turn {
                                angle,
                                since,
                                rpm: 16.0,
                                limit: None,
                            };
                        });
                        motor_removed(&mut s, motor);
                        // `canDisassemble` is false: it keeps its structure, at the rounded angle.
                        assert!(s.level().is_air(BLOCK) && s.level().is_air(ARM));
                        assert_eq!(
                            turn(),
                            Turn {
                                angle: reads,
                                since: 0,
                                rpm: 0.0,
                                limit: None
                            }
                        );
                    }
                });
            },
        );
    }

    /// A bearing broken mid-turn leaves its structure where its last tick left it (`remove` →
    /// `disassemble` keeps the angle): broken at 43.2°, it comes back at 0°.
    #[test]
    fn a_broken_bearing_s_structure_lands_where_its_last_tick_left_it() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_broken_bearing_s_structure_lands_where_its_last_tick_left_it",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (_motor, bearing, air) = arm_assembled(&mut s, 0);
                    s.place(BEARING, AIR);
                    with_world(|w| {
                        w.dims[0].windmills.get_mut(&BEARING).unwrap().turn = Turn {
                            angle: 43.199_997,
                            since: -1,
                            rpm: 16.0,
                            limit: None,
                        };
                        w.apply_block_change(0, BEARING, bearing, air, false);
                    });
                    put_back_removed(&mut s.level());
                    let (slime, stone, air) = (s.state(SLIME), s.state(STONE), s.state(AIR));
                    assert_eq!(
                        (
                            s.level().block_state(BLOCK),
                            s.level().block_state(ARM),
                            s.level().block_state(ARM_NORTH)
                        ),
                        (Some(slime), Some(stone), Some(air)),
                        "set down at the quarter of 43.2"
                    );
                });
            },
        );
    }

    /// #1403: `MechanicalBearingBlockEntity.tick` turns a structure only while it ticks.
    #[test]
    fn a_structure_stands_while_its_bearing_is_away_or_does_not_tick() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_structure_stands_while_its_bearing_is_away_or_does_not_tick",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let ids = placed(&mut s);
                    let tick = |s: &mut TestServer| {
                        s.game_time += 1;
                        super::tick_bearing_actors(&mut s.level());
                        tick_bearings(&mut s.level());
                    };
                    for _ in 0..5 {
                        tick(&mut s);
                    }
                    let angle = |s: &mut TestServer| turn().angle_at(s.level().game_time());
                    let step = create_engine::kinetics::convert_to_angular(16.0);
                    let was = angle(&mut s);
                    assert!((was - 5.0 * step).abs() < 1e-3, "{was}");

                    // Loaded, and not ticking: it stands, for its clients too.
                    for _ in 0..50 {
                        s.game_time += 1;
                        super::tick_bearing_actors(&mut s.level());
                    }
                    assert_eq!((angle(&mut s), turn().rpm), (was, 0.0));
                    tick(&mut s);
                    assert_eq!((angle(&mut s), turn().rpm), (was + step, 16.0));

                    // Away.
                    let was = angle(&mut s);
                    let mut data = Compound::new();
                    chunk_save(&s.level(), CHUNK, &mut data);
                    with_world(|w| w.column_unloaded(0, CHUNK[0], CHUNK[1]));
                    super::tick_bearing_actors(&mut s.level());
                    s.game_time += 1000;
                    chunk_load(&mut s.level(), &data);
                    with_world(|w| {
                        w.block_loaded(0, BEARING, ids[1]);
                        w.apply_block_change(0, MOTOR, 0, ids[0], false);
                        w.tick(0, &mut Vec::new());
                    });
                    assert_eq!(angle(&mut s), was);
                    tick(&mut s);
                    assert_eq!((angle(&mut s), turn().rpm), (was + step, 16.0));
                });
            },
        );
    }

    /// #1289: `isStalled` as the world is saved is no speed to go on at.
    #[test]
    fn a_bearing_saved_as_an_actor_held_it_turns_on_after_a_reload() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_bearing_saved_as_an_actor_held_it_turns_on_after_a_reload",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let ids = placed(&mut s);
                    tick_bearings(&mut s.level());
                    super::tick_bearing_actors(&mut s.level());
                    for runs in [true, false] {
                        with_world(|w| {
                            let m = w.dims[0].windmills.get_mut(&BEARING).unwrap();
                            m.turn.angle = 90.0;
                            m.turn.rpm = 0.0;
                            m.stalled = true;
                        });
                        let mut data = Compound::new();
                        chunk_save(&s.level(), CHUNK, &mut data);
                        with_world(|w| w.column_unloaded(0, CHUNK[0], CHUNK[1]));
                        super::tick_bearing_actors(&mut s.level());
                        chunk_load(&mut s.level(), &data);
                        with_world(|w| {
                            w.block_loaded(0, BEARING, ids[1]);
                            if runs {
                                w.apply_block_change(0, MOTOR, 0, ids[0], false);
                            }
                            w.tick(0, &mut Vec::new());
                        });
                        // Told of the speed by nothing.
                        with_world(|w| {
                            w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.rpm = 0.0
                        });
                        super::tick_bearing_actors(&mut s.level());
                        let rpm = if runs { 16.0 } else { 0.0 };
                        assert_eq!((turn().angle, turn().rpm), (90.0, rpm));
                    }
                });
            },
        );
    }

    #[test]
    fn a_stopped_bearing_keeps_its_structure_and_angle_across_a_reload() {
        isolated_assembly(
            "glue::contraptions::bearings::stop_tests::a_stopped_bearing_keeps_its_structure_and_angle_across_a_reload",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let [motor, bearing] = placed(&mut s);
                    let air = num(s.state(AIR));
                    tick_bearings(&mut s.level());
                    with_world(|w| {
                        w.dims[0].scroll_options.insert(BEARING, 1);
                        w.dims[0].windmills.get_mut(&BEARING).unwrap().turn.angle = 90.0;
                    });
                    motor_removed(&mut s, motor);
                    let stopped = Turn {
                        angle: 90.0,
                        since: 0,
                        rpm: 0.0,
                        limit: None,
                    };
                    assert_eq!(turn(), stopped);
                    let mut data = Compound::new();
                    chunk_save(&s.level(), CHUNK, &mut data);
                    with_world(|w| w.column_unloaded(0, CHUNK[0], CHUNK[1]));
                    assert_eq!(with_world(|w| w.dims[0].windmills.is_empty()), Some(true));
                    // `read`: it goes on as saved, stopped, and nothing tells it otherwise.
                    chunk_load(&mut s.level(), &data);
                    with_world(|w| w.block_loaded(0, BEARING, bearing));
                    with_world(|w| w.tick(0, &mut Vec::new()));
                    tick_bearings(&mut s.level());
                    assert_eq!(turn(), stopped);
                    // A motor set again turns it on from where it stands.
                    s.place(MOTOR, MOTOR_UP);
                    with_world(|w| w.apply_block_change(0, MOTOR, air, motor, false));
                    for _ in 0..2 {
                        with_world(|w| w.flush_kinetic_callbacks(0));
                        tick_bearings(&mut s.level());
                        with_world(|w| w.tick(0, &mut Vec::new()));
                    }
                    assert_eq!(
                        turn(),
                        Turn {
                            rpm: 16.0,
                            ..stopped
                        }
                    );
                });
            },
        );
    }
}

#[cfg(test)]
mod assembly_order_tests {
    use crate::glue::contraptions::num;
    use crate::glue::server::update_all;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{
        AIR, BEARING_UP, BELT, GRASS, HEAD_EAST, LINEAR_CHASSIS_X, MAGNET, MOTOR as MOTOR_EAST,
        MOTOR_UP, PISTON_EAST, PISTON_EAST_EXTENDED, PISTON_EAST_MOVING, POLE_EAST, ROPE,
        ROPE_PULLEY_X, STONE, TestServer, isolated_assembly,
    };
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::{BlockUpdateFlags, Compound, Tag};
    use create_engine::Block;

    #[test]
    fn a_failed_assembly_tells_the_block_that_stopped_it_wherever_it_is() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_failed_assembly_tells_the_block_that_stopped_it_wherever_it_is",
            || {
                let (mut s, world) = TestServer::with_create(&[(BEARING_UP, 0)], &[]);
                let at = [1, 64, 1];
                with_test_world(world, || {
                    place(&mut s, at, BEARING_UP);
                    s.stand_entity(at);
                    s.set_entity_data(at, Compound::new());
                    assert_eq!(super::last_exception(&mut s.level(), at), None);
                    for p in [[3, 70, 5], [-3, -64, -5], [-29_999_999, 319, 29_999_999]] {
                        let refused = create_engine::contraption::Refused::Unmovable(p);
                        super::set_exception(&mut s.level(), at, Some(&refused));
                        assert_eq!(super::last_exception(&mut s.level(), at), Some(Some(p)));
                    }
                    let refused = create_engine::contraption::Refused::TooLarge;
                    super::set_exception(&mut s.level(), at, Some(&refused));
                    assert_eq!(super::last_exception(&mut s.level(), at), Some(None));
                });
            },
        );
    }

    const POLE: [i32; 3] = [0, 64, 0];
    const PISTON: [i32; 3] = [1, 64, 0];
    const MOTOR: [i32; 3] = [1, 63, 0];
    const SEGMENT: [i32; 3] = [2, 64, 0];

    fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
        let state = s.state(name);
        assert!(s.level().set_state(pos, state, update_all()));
    }

    /// The `LastException` of the block entity at `pos`: its message key, arguments and
    /// position (`AssemblyException.write`).
    fn exception(s: &TestServer, pos: [i32; 3]) -> Option<(String, Vec<String>, Option<i64>)> {
        let Tag::Compound(c) = s
            .entity_data
            .get(&pos)?
            .get(&super::LAST_EXCEPTION.into())?
        else {
            return None;
        };
        let text = |k: &str| match c.get(&k.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        };
        let args = match c.get(&"Args".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| match t {
                    Tag::String(s) => Some(s.to_string_lossy()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let position = match c.get(&"Position".into()) {
            Some(Tag::Long(p)) => Some(*p),
            _ => None,
        };
        Some((text("Key")?, args, position))
    }

    /// `BlockPos.asLong` of `p`.
    fn as_long([x, y, z]: [i32; 3]) -> i64 {
        ((i64::from(x) & 0x3FF_FFFF) << 38)
            | ((i64::from(z) & 0x3FF_FFFF) << 12)
            | (i64::from(y) & 0xFFF)
    }

    /// A piston at `pos` with a block entity, and a motor below it turning it at -16 rpm
    /// (extending an east-facing piston).
    fn piston_with_motor(s: &mut TestServer, pos: [i32; 3], motor: [i32; 3]) {
        s.place(pos, PISTON_EAST);
        s.fake.level.block_entity(pos);
        s.entity_data.insert(pos, Compound::new());
        let id = num(s.state(PISTON_EAST));
        with_world(|w| w.apply_block_change(0, pos, 0, id, false));
        place(s, motor, MOTOR_UP);
        with_world(|w| {
            w.read_motor_setting(0, motor, -16);
            w.tick(0, &mut Vec::new());
        });
    }

    /// The sounds of `sound` played in the test level.
    fn sounds(s: &TestServer, sound: &str) -> usize {
        s.sounds.iter().filter(|s| *s == sound).count()
    }

    /// A piston with no poles behind it has `noPistonPoles` as its assembly exception, which a
    /// pole and a successful start clear.
    #[test]
    fn a_piston_without_poles_says_so_and_forgets_it_once_it_has_one() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_piston_without_poles_says_so_and_forgets_it_once_it_has_one",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    piston_with_motor(&mut s, PISTON, MOTOR);
                    assert_eq!(
                        with_world(|w| w.dims[0].piston_checks.clone()),
                        Some(vec![PISTON]),
                        "the piston's `assembleNextTick`"
                    );
                    crate::glue::contraptions::anchor_turn(&mut s.level(), PISTON);
                    let (key, args, position) = exception(&s, PISTON).expect("a reason");
                    assert_eq!(key, "noPistonPoles");
                    assert!(args.is_empty(), "{args:?}");
                    assert_eq!(position, None);
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.contains_key(&PISTON)),
                        Some(false)
                    );

                    place(&mut s, POLE, POLE_EAST);
                    super::tick_pistons(&mut s.level());
                    assert_eq!(
                        exception(&s, PISTON),
                        None,
                        "a pole behind it clears the failure before it starts again"
                    );
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.contains_key(&PISTON)),
                        Some(false)
                    );
                    with_world(|w| w.dims[0].request_assembly(Block::MechanicalPiston, PISTON));
                    crate::glue::contraptions::anchor_turn(&mut s.level(), PISTON);
                    assert_eq!(exception(&s, PISTON), None, "a successful start clears it");
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.contains_key(&PISTON)),
                        Some(true),
                        "the piston runs"
                    );
                });
            },
        );
    }

    /// More extension poles than the limit refuse the start with `tooManyPistonPoles` and the
    /// limit as its argument.
    #[test]
    fn a_piston_with_too_many_poles_says_so() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_piston_with_too_many_poles_says_so",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for x in -64..=0 {
                        place(&mut s, [x, 64, 0], POLE_EAST);
                    }
                    piston_with_motor(&mut s, PISTON, MOTOR);
                    crate::glue::contraptions::anchor_turn(&mut s.level(), PISTON);
                    let (key, args, _) = exception(&s, PISTON).expect("a reason");
                    assert_eq!(key, "tooManyPistonPoles");
                    assert_eq!(args, vec![64.to_string()]);
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.contains_key(&PISTON)),
                        Some(false)
                    );
                });
            },
        );
    }

    /// A structure reaching into a chunk that isn't loaded refuses the start with
    /// `chunkNotLoaded`, the cell and its position (`/create highlight`'s).
    #[test]
    fn a_structure_reaching_into_an_unloaded_chunk_says_so_with_its_position() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_structure_reaching_into_an_unloaded_chunk_says_so_with_its_position",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let piston = [15, 64, 0];
                    let motor = [15, 63, 0];
                    place(&mut s, [14, 64, 0], POLE_EAST);
                    piston_with_motor(&mut s, piston, motor);
                    s.unloaded.insert([1, 0]);
                    crate::glue::contraptions::anchor_turn(&mut s.level(), piston);
                    let (key, args, position) = exception(&s, piston).expect("a reason");
                    assert_eq!(key, "chunkNotLoaded");
                    assert_eq!(args, ["16", "64", "0"].map(str::to_owned).to_vec());
                    assert_eq!(position, Some(as_long([16, 64, 0])));
                });
            },
        );
    }

    /// A bearing at the top of the world turns what is glued beside its block: the cells above the
    /// world are passed over (`isOutsideBuildHeight`), not read as a chunk that isn't loaded.
    #[test]
    fn a_structure_at_the_top_of_the_world_is_not_in_an_unloaded_chunk() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_structure_at_the_top_of_the_world_is_not_in_an_unloaded_chunk",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let top = crate::glue::trains::test_server::TOP_Y;
                    let bearing = [10, top, 20];
                    place(&mut s, [10, top - 1, 20], MOTOR_UP);
                    place(&mut s, bearing, BEARING_UP);
                    s.fake.level.block_entity(bearing);
                    s.entity_data.insert(bearing, Compound::new());
                    for _ in 0..5 {
                        game_tick(&mut s);
                    }
                    assert_eq!(exception(&s, bearing), None);
                });
            },
        );
    }

    /// A rope pulley's bare rope has no contraption, so it stops without a sound
    /// (`PulleyBlockEntity.disassemble`).
    #[test]
    fn a_bare_rope_stops_silently() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_bare_rope_stops_silently",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    place(&mut s, PULLEY_MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, PULLEY_MOTOR, 16));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| !w.dims[0].lifts.pulleys.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(with_world(|w| w.dims[0].lifts.pulleys.len()), Some(1));
                    let air = s.state(AIR);
                    assert!(s.level().set_state(PULLEY_MOTOR, air, update_all()));
                    for _ in 0..10 {
                        game_tick(&mut s);
                    }
                    assert_eq!(with_world(|w| w.dims[0].lifts.pulleys.len()), Some(0));
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 0);
                });
            },
        );
    }

    /// A piston sounds once as it starts and once as it stops, for whoever is near.
    #[test]
    fn a_piston_sounds_once_as_it_starts_and_stops() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_piston_sounds_once_as_it_starts_and_stops",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    place(&mut s, POLE, POLE_EAST);
                    place(&mut s, MOTOR, MOTOR_UP);
                    place(&mut s, PISTON, PISTON_EAST);
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| w.dims[0].pistons.contains_key(&PISTON)) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.contains_key(&PISTON)),
                        Some(true),
                        "the piston runs"
                    );
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 1);

                    let air = s.state(AIR);
                    assert!(s.level().set_state(MOTOR, air, update_all()));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| w.dims[0].pistons.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.is_empty()),
                        Some(true),
                        "the piston stops"
                    );
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 1);
                });
            },
        );
    }

    /// A mechanical bearing sounds once as it starts and once as it stops.
    #[test]
    fn a_bearing_sounds_once_as_it_starts_and_stops() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_bearing_sounds_once_as_it_starts_and_stops",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let (motor, bearing, stone) = ([10, 64, 20], [10, 65, 20], [10, 66, 20]);
                    place(&mut s, motor, MOTOR_UP);
                    place(&mut s, bearing, BEARING_UP);
                    place(&mut s, stone, STONE);
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| w.dims[0].windmills.contains_key(&bearing)) == Some(true)
                        {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].windmills.contains_key(&bearing)),
                        Some(true),
                        "the structure turns"
                    );
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 1);

                    let air = s.state(AIR);
                    assert!(s.level().set_state(motor, air, update_all()));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| w.dims[0].windmills.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].windmills.is_empty()),
                        Some(true),
                        "the structure comes apart"
                    );
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 1);
                });
            },
        );
    }

    /// Issue #997: `GantryCarriageBlock.useItemOn` — an empty hand's click has a carriage that
    /// could not start look for its shaft and try again on its next turn; a held item and a
    /// sneaking click pass.
    #[test]
    fn a_click_has_a_blocked_gantry_carriage_try_to_start_again() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_click_has_a_blocked_gantry_carriage_try_to_start_again",
            || {
                use crate::glue::trains::test_server::{
                    GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START,
                };
                let (mut s, world) = TestServer::with_create(&[], &[]);
                with_test_world(world, || {
                    let cells = [
                        ([9, 64, 20], MOTOR_EAST),
                        ([10, 64, 20], GANTRY_START),
                        ([11, 64, 20], GANTRY_MIDDLE),
                        ([12, 64, 20], GANTRY_END),
                        ([11, 65, 20], GANTRY_CARRIAGE),
                        ([11, 66, 20], STONE),
                        // The blocks the structure would run into, either way.
                        ([12, 65, 20], STONE),
                        ([12, 66, 20], STONE),
                        ([10, 65, 20], STONE),
                        ([10, 66, 20], STONE),
                    ];
                    for (pos, name) in cells {
                        place(&mut s, pos, name);
                    }
                    let ids = cells.map(|(pos, name)| (pos, num(s.state(name))));
                    with_world(|w| {
                        for (pos, id) in ids {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let carriage = [11, 65, 20];
                    // Its turn comes; it cannot start with the block in the way.
                    {
                        let mut lv = s.level();
                        crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                    }
                    assert!(
                        with_world(|w| w.dims[0].gantry_assemble.is_empty()).unwrap(),
                        "it could not start, so nothing is queued"
                    );
                    assert!(
                        with_world(|w| w.dims[0].gantries.is_empty()).unwrap(),
                        "still a block in the world"
                    );
                    // The click's work (`checkValidGantryShaft`): the carriage looks for its
                    // shaft again, and tries to start on its next turn.
                    {
                        let mut lv = s.level();
                        super::check_gantry_shaft(&mut lv, carriage);
                    }
                    assert!(
                        with_world(|w| w.dims[0].gantry_assemble.contains(&carriage)).unwrap(),
                        "the click queued the start"
                    );
                    // A shaft with no speed has none to start at: the click queues nothing.
                    let air = s.state(AIR);
                    assert!(s.level().set_state([9, 64, 20], air, update_all()));
                    with_world(|w| {
                        w.flush_kinetic_callbacks(0);
                        w.tick(0, &mut Vec::new());
                        w.dims[0].gantry_assemble.clear();
                    });
                    {
                        let mut lv = s.level();
                        super::check_gantry_shaft(&mut lv, carriage);
                    }
                    assert!(
                        with_world(|w| w.dims[0].gantry_assemble.is_empty()).unwrap(),
                        "no speed, nothing to try"
                    );
                });
            },
        );
    }

    /// A gantry carriage sounds once as its structure starts and once as it stops.
    #[test]
    fn a_gantry_sounds_once_as_it_starts_and_stops() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_gantry_sounds_once_as_it_starts_and_stops",
            || {
                use crate::glue::trains::test_server::{
                    GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START,
                };
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let cells = [
                        ([9, 64, 20], MOTOR_EAST),
                        ([10, 64, 20], GANTRY_START),
                        ([11, 64, 20], GANTRY_MIDDLE),
                        ([12, 64, 20], GANTRY_END),
                        ([11, 65, 20], GANTRY_CARRIAGE),
                        ([11, 66, 20], STONE),
                    ];
                    for (pos, name) in cells {
                        s.place(pos, name);
                    }
                    let ids = cells.map(|(pos, name)| (pos, num(s.state(name))));
                    with_world(|w| {
                        for (pos, id) in ids {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let carriage = [11, 65, 20];
                    let shaft = [11, 64, 20];
                    {
                        let mut lv = s.level();
                        super::gantry_carriages_on(&lv, shaft);
                        crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                        super::tick_gantries(&mut lv);
                        assert_eq!(
                            with_world(|w| w.dims[0].gantries.len()),
                            Some(1),
                            "the structure moves"
                        );
                    }
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 1);

                    let air = s.state(AIR);
                    assert!(s.level().set_state([9, 64, 20], air, update_all()));
                    with_world(|w| {
                        w.flush_kinetic_callbacks(0);
                        w.tick(0, &mut Vec::new());
                    });
                    for _ in 0..5 {
                        super::tick_gantries(&mut s.level());
                        if with_world(|w| w.dims[0].gantries.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].gantries.is_empty()),
                        Some(true),
                        "the structure comes apart"
                    );
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 1);
                });
            },
        );
    }

    /// A gantry that runs to the end of its shaft sounds its stop where it stops
    /// (`AbstractContraptionEntity.disassemble` at `blockPosition()`), not where it started.
    #[test]
    fn a_gantry_sounds_its_stop_where_it_stops() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_gantry_sounds_its_stop_where_it_stops",
            || {
                use crate::glue::trains::test_server::{
                    GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START,
                };
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let cells = [
                        ([9, 64, 20], MOTOR_EAST),
                        ([10, 64, 20], GANTRY_START),
                        ([11, 64, 20], GANTRY_MIDDLE),
                        ([12, 64, 20], GANTRY_MIDDLE),
                        ([13, 64, 20], GANTRY_END),
                        ([11, 65, 20], GANTRY_CARRIAGE),
                    ];
                    for (pos, name) in cells {
                        s.place(pos, name);
                    }
                    let ids = cells.map(|(pos, name)| (pos, num(s.state(name))));
                    with_world(|w| {
                        for (pos, id) in ids {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let start = [11, 65, 20];
                    {
                        let mut lv = s.level();
                        super::gantry_carriages_on(&lv, [11, 64, 20]);
                        crate::glue::contraptions::anchor_turn(&mut lv, start);
                    }
                    for _ in 0..400 {
                        super::tick_gantries(&mut s.level());
                        if with_world(|w| w.dims[0].gantries.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(with_world(|w| w.dims[0].gantries.is_empty()), Some(true));
                    let carriage = s.state(GANTRY_CARRIAGE);
                    let end = (10..=13)
                        .map(|x| [x, 65, 20])
                        .find(|p| s.level().block_state(*p) == Some(carriage))
                        .expect("the carriage is back in the world");
                    assert_ne!(end, start, "the carriage moved");
                    let stops: Vec<[f64; 3]> = s
                        .sounds
                        .iter()
                        .zip(&s.sounds_at)
                        .filter(|(n, _)| *n == "create:contraption_disassemble")
                        .map(|(_, at)| *at)
                        .collect();
                    assert_eq!(stops, vec![end.map(|v| f64::from(v) + 0.5)]);
                });
            },
        );
    }

    /// A gantry carriage whose structure would run into a block a step on doesn't start
    /// (`tryAssemble`'s `isCollidingWithWorld`), so it neither moves nor sounds, however often
    /// it is asked; once the way is free it starts.
    #[test]
    fn a_blocked_gantry_stays_still_and_silent_until_the_way_is_free() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_blocked_gantry_stays_still_and_silent_until_the_way_is_free",
            || {
                use crate::glue::trains::test_server::{
                    GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START,
                };
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let cells = [
                        ([9, 64, 20], MOTOR_EAST),
                        ([10, 64, 20], GANTRY_START),
                        ([11, 64, 20], GANTRY_MIDDLE),
                        ([12, 64, 20], GANTRY_MIDDLE),
                        ([13, 64, 20], GANTRY_END),
                        ([12, 65, 20], GANTRY_CARRIAGE),
                        ([12, 66, 20], STONE),
                        ([11, 66, 20], STONE),
                        ([13, 66, 20], STONE),
                    ];
                    for (pos, name) in cells {
                        s.place(pos, name);
                    }
                    let ids = cells.map(|(pos, name)| (pos, num(s.state(name))));
                    with_world(|w| {
                        for (pos, id) in ids {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let carriage = [12, 65, 20];
                    let shaft = [12, 64, 20];
                    let round = |s: &mut TestServer| {
                        let mut lv = s.level();
                        super::gantry_carriages_on(&lv, shaft);
                        crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                        super::tick_gantries(&mut lv);
                    };
                    for _ in 0..20 {
                        round(&mut s);
                    }
                    assert_eq!(with_world(|w| w.dims[0].gantries.len()), Some(0));
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 0);
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 0);
                    assert_eq!(exception(&s, carriage), None);

                    let air = s.state(AIR);
                    for p in [[11, 66, 20], [13, 66, 20]] {
                        assert!(s.level().set_state(p, air, update_all()));
                    }
                    round(&mut s);
                    assert_eq!(
                        with_world(|w| w.dims[0].gantries.len()),
                        Some(1),
                        "the freed structure moves"
                    );
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 1);
                });
            },
        );
    }

    #[test]
    fn cocoa_ahead_of_a_gantry_does_not_stop_it_starting() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::cocoa_ahead_of_a_gantry_does_not_stop_it_starting",
            || {
                use crate::glue::trains::test_server::{
                    GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START,
                };
                const COCOA: &str = "minecraft:cocoa[age=0,facing=north]";
                let (mut s, world) = TestServer::with_extra_states(&[], &[(COCOA, 0)], |r| {
                    r.block_key("minecraft:cocoa");
                });
                with_test_world(world, || {
                    let cells = [
                        ([9, 64, 20], MOTOR_EAST),
                        ([10, 64, 20], GANTRY_START),
                        ([11, 64, 20], GANTRY_MIDDLE),
                        ([12, 64, 20], GANTRY_MIDDLE),
                        ([13, 64, 20], GANTRY_END),
                        ([12, 65, 20], GANTRY_CARRIAGE),
                        ([12, 66, 20], STONE),
                        ([11, 66, 20], COCOA),
                        ([13, 66, 20], COCOA),
                    ];
                    for (pos, name) in cells {
                        s.place(pos, name);
                    }
                    let ids = cells.map(|(pos, name)| (pos, num(s.state(name))));
                    with_world(|w| {
                        for (pos, id) in ids {
                            w.apply_block_change(0, pos, 0, id, false);
                        }
                        w.tick(0, &mut Vec::new());
                    });
                    let (carriage, shaft) = ([12, 65, 20], [12, 64, 20]);
                    {
                        let mut lv = s.level();
                        super::gantry_carriages_on(&lv, shaft);
                        crate::glue::contraptions::anchor_turn(&mut lv, carriage);
                        super::tick_gantries(&mut lv);
                    }
                    assert_eq!(with_world(|w| w.dims[0].gantries.len()), Some(1));
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 1);
                });
            },
        );
    }

    /// A piston whose structure would run into a block a step on doesn't start
    /// (`MechanicalPistonBlockEntity.assemble`'s `isCollidingWithWorld`): an extended piston with
    /// a block behind it, where its poles would go, stays out and silent until that block goes.
    #[test]
    fn a_blocked_piston_stays_still_and_silent_until_the_way_is_free() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_blocked_piston_stays_still_and_silent_until_the_way_is_free",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    place(&mut s, POLE, STONE);
                    place(&mut s, MOTOR, MOTOR_UP);
                    place(&mut s, PISTON, PISTON_EAST_EXTENDED);
                    place(&mut s, SEGMENT, HEAD_EAST);
                    with_world(|w| w.read_motor_setting(0, MOTOR, 16));
                    for _ in 0..40 {
                        game_tick(&mut s);
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.is_empty()),
                        Some(true),
                        "the blocked piston stays"
                    );
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 0);
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 0);

                    let air = s.state(AIR);
                    assert!(s.level().set_state(POLE, air, update_all()));
                    with_world(|w| w.read_motor_setting(0, MOTOR, 32));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| w.dims[0].pistons.contains_key(&PISTON)) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].pistons.contains_key(&PISTON)),
                        Some(true),
                        "the freed piston pulls back"
                    );
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 1);
                });
            },
        );
    }

    /// A rope pulley starts without a sound in Create (only its contraption entity sounds as it
    /// comes apart), which stops it once.
    #[test]
    fn a_pulley_sounds_once_as_it_stops() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_pulley_sounds_once_as_it_stops",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    place(&mut s, HUNG, STONE);
                    place(&mut s, PULLEY_MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, PULLEY_MOTOR, 16));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| !w.dims[0].lifts.pulleys.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys.len()),
                        Some(1),
                        "the pulley runs"
                    );
                    assert_eq!(sounds(&s, "create:contraption_assemble"), 0);

                    let air = s.state(AIR);
                    assert!(s.level().set_state(PULLEY_MOTOR, air, update_all()));
                    for _ in 0..10 {
                        game_tick(&mut s);
                        if with_world(|w| w.dims[0].lifts.pulleys.is_empty()) == Some(true) {
                            break;
                        }
                    }
                    assert_eq!(
                        with_world(|w| w.dims[0].lifts.pulleys.is_empty()),
                        Some(true),
                        "the pulley stops"
                    );
                    assert_eq!(sounds(&s, "create:contraption_disassemble"), 1);
                });
            },
        );
    }

    /// A piston pushed out by a motor below it, with a lone belt segment in front placed before or
    /// after it, after the solve that told the piston of its speed (`onSpeedChanged`); then
    /// the contraptions' level tick and one block-entity walk.
    fn walk_with_segment(s: &mut TestServer, segment_first: bool) {
        if segment_first {
            place(s, SEGMENT, BELT);
        }
        for (pos, name) in [(MOTOR, MOTOR_UP), (POLE, POLE_EAST), (PISTON, PISTON_EAST)] {
            place(s, pos, name);
        }
        if !segment_first {
            place(s, SEGMENT, BELT);
        }
        // -16 rpm extends a piston facing east (`getMovementSpeed`).
        with_world(|w| {
            w.read_motor_setting(0, MOTOR, -16);
            w.tick(0, &mut Vec::new());
        });
        assert_eq!(
            with_world(|w| w.dims[0].piston_checks.clone()),
            Some(vec![PISTON]),
            "the piston's `assembleNextTick`"
        );
        crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
        crate::glue::logistics::Logistics.level_tick(&mut s.level());
    }

    /// A piston saved between its `onSpeedChanged` and its next turn still answers after the
    /// load, once: the key is not saved again when it has.
    #[test]
    fn a_piston_saved_before_it_answers_assembles_after_the_load() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_piston_saved_before_it_answers_assembles_after_the_load",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for (pos, name) in [(MOTOR, MOTOR_UP), (POLE, POLE_EAST), (PISTON, PISTON_EAST)]
                    {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| {
                        w.read_motor_setting(0, MOTOR, -16);
                        w.tick(0, &mut Vec::new());
                    });
                    let c = crate::glue::contraptions::Contraptions;
                    let block = create_engine::Block::MechanicalPiston;
                    let checks = || with_world(|w| w.dims[0].piston_checks.clone()).unwrap();
                    let save = || {
                        let mut saved = crate::platform::Compound::new();
                        c.live_fields(0, 0, PISTON, block, &mut saved);
                        saved
                    };
                    assert_eq!(checks(), [PISTON]);
                    let saved = save();
                    with_world(|w| w.dims[0].piston_checks.clear());
                    assert!(save().is_empty());
                    for key in saved.keys() {
                        assert!(c.saved_keys(block).iter().any(|k| *key == (*k).into()));
                    }
                    c.load_entity(&mut s.level(), PISTON, block, &saved);
                    assert_eq!(checks(), [PISTON]);
                    c.level_tick(&mut s.level());
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    assert_eq!(
                        s.level().block_state(PISTON),
                        Some(s.state(PISTON_EAST_MOVING))
                    );
                    let mut stale = saved.clone();
                    c.live_fields(0, 0, PISTON, block, &mut stale);
                    assert!(stale.is_empty(), "answered, the loaded key goes");
                });
            },
        );
    }

    /// `LinearActuatorBlockEntity.tick` assembles at the piston's turn: a segment whose
    /// ticker comes after it is taken before its `initBelt` could break it.
    #[test]
    fn a_piston_ticking_first_takes_a_lone_segment_placed_after_it() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_piston_ticking_first_takes_a_lone_segment_placed_after_it",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    walk_with_segment(&mut s, false);
                    assert!(s.destroyed.is_empty(), "nothing broke: {:?}", s.destroyed);
                    assert!(s.level().is_air(SEGMENT), "the segment left the world");
                    let belt = num(s.state(BELT));
                    let carried = with_world(|w| {
                        w.dims[0].pistons[&PISTON]
                            .blocks
                            .iter()
                            .any(|(_, b)| *b == belt)
                    });
                    assert_eq!(carried, Some(true), "the piston carries the segment");
                    assert_eq!(
                        s.level().block_state(PISTON),
                        Some(s.state(PISTON_EAST_MOVING))
                    );
                });
            },
        );
    }

    /// A segment whose ticker comes before the piston's runs its `initBelt` first, which breaks
    /// a lone segment with its drops; the piston then moves out with its head alone.
    #[test]
    fn a_lone_segment_ticking_first_breaks_before_the_piston_assembles() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_lone_segment_ticking_first_breaks_before_the_piston_assembles",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    walk_with_segment(&mut s, true);
                    assert_eq!(s.destroyed, [(SEGMENT, true)]);
                    let belt = num(s.state(BELT));
                    let carried = with_world(|w| {
                        w.dims[0].pistons[&PISTON]
                            .blocks
                            .iter()
                            .any(|(_, b)| *b == belt)
                    });
                    assert_eq!(carried, Some(false), "the piston carries its head alone");
                });
            },
        );
    }

    const BEARING_MOTOR: [i32; 3] = [10, 64, 20];
    const BEARING: [i32; 3] = [10, 65, 20];
    const ABOVE: [i32; 3] = [10, 66, 20];

    /// A bearing turned by a motor below it and a lone segment above it, placed before or
    /// after the bearing; after the solve that flagged the bearing, its level tick and a walk.
    fn bearing_walk(s: &mut TestServer, segment_first: bool) {
        if segment_first {
            place(s, ABOVE, BELT);
        }
        place(s, BEARING_MOTOR, MOTOR_UP);
        place(s, BEARING, BEARING_UP);
        if !segment_first {
            place(s, ABOVE, BELT);
        }
        with_world(|w| w.tick(0, &mut Vec::new()));
        assert_eq!(
            with_world(
                |w| w.dims[0].assembles_next_tick(create_engine::Block::MechanicalBearing, BEARING)
            ),
            Some(true)
        );
        crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
        crate::glue::logistics::Logistics.level_tick(&mut s.level());
    }

    /// `MechanicalBearingBlockEntity.tick` assembles at the bearing's turn, before a segment
    /// whose ticker comes after it; a segment ticking first breaks in its `initBelt`.
    #[test]
    fn a_bearing_assembles_at_its_turn_in_ticker_order() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_bearing_assembles_at_its_turn_in_ticker_order",
            || {
                for segment_first in [false, true] {
                    let (mut s, world) = TestServer::with_carts(&[], |_| {});
                    with_test_world(world, || {
                        bearing_walk(&mut s, segment_first);
                        let belt = num(s.state(BELT));
                        let carried = with_world(|w| {
                            w.dims[0]
                                .windmills
                                .get(&BEARING)
                                .is_some_and(|m| m.blocks.iter().any(|(_, b)| *b == belt))
                        });
                        if segment_first {
                            assert_eq!(s.destroyed, [(ABOVE, true)]);
                            assert_eq!(carried, Some(false));
                        } else {
                            assert!(s.destroyed.is_empty(), "{:?}", s.destroyed);
                            assert_eq!(carried, Some(true), "the bearing carries the segment");
                        }
                    });
                }
            },
        );
    }

    /// One level tick as the game runs it: the anchors' level tick, the walk, the solve; the
    /// notices of the mod's own writes after it.
    fn game_tick(s: &mut TestServer) {
        s.game_time += 1;
        s.held_notices = Some(Vec::new());
        crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
        crate::glue::logistics::Logistics.level_tick(&mut s.level());
        crate::glue::kinetics::Solve.level_tick(&mut s.level());
        s.release_notices();
    }

    /// `PistonContraption.customBlockRemoval`'s `66 | 16` keeps the piston's kinetic information
    /// (`KineticBlock.updateIndirectNeighbourShapes` does not run), so no `onSpeedChanged`
    /// follows its assembly: it moves on at its speed every tick and lands after 32.
    #[test]
    fn an_extending_piston_moves_on_through_the_solves_after_its_assembly() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::an_extending_piston_moves_on_through_the_solves_after_its_assembly",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for (pos, name) in [(MOTOR, MOTOR_UP), (POLE, POLE_EAST), (PISTON, PISTON_EAST)]
                    {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    game_tick(&mut s);
                    let mut ticks = 0;
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(true) {
                        assert!(ticks < 5, "the piston assembles");
                        game_tick(&mut s);
                        ticks += 1;
                    }
                    assert_eq!(
                        s.level().block_state(PISTON),
                        Some(s.state(PISTON_EAST_MOVING))
                    );
                    let mut moved = Vec::new();
                    for _ in 0..40 {
                        game_tick(&mut s);
                        assert_eq!(
                            with_world(|w| w.dims[0].piston_checks.clone()),
                            Some(vec![]),
                            "no `assembleNextTick` after the assembly"
                        );
                        match with_world(|w| w.dims[0].pistons.get(&PISTON).map(|m| m.offset))
                            .flatten()
                        {
                            Some(offset) => moved.push(offset),
                            None => break,
                        }
                    }
                    assert_eq!(moved.len(), 31, "{moved:?}");
                    assert!(
                        moved.windows(2).all(|w| w[1] - w[0] == 0.03125),
                        "{moved:?}"
                    );
                    assert_eq!(
                        s.level().block_state(PISTON),
                        Some(s.state(PISTON_EAST_EXTENDED))
                    );
                    assert_eq!(s.level().block_state(SEGMENT), Some(s.state(HEAD_EAST)));
                });
            },
        );
    }

    /// The offsets of the structure `of` reads after each of up to `ticks` game ticks, until it
    /// is set down; `change` runs before tick `at`.
    fn offsets(
        s: &mut TestServer,
        ticks: usize,
        of: impl Fn(&create_engine::world::CreateWorld) -> Option<f32>,
        at: usize,
        change: impl Fn(&mut TestServer),
    ) -> Vec<f32> {
        let mut out = Vec::new();
        for tick in 0..ticks {
            if tick == at {
                change(s);
            }
            game_tick(s);
            match with_world(|w| of(w)).flatten() {
                Some(offset) => out.push(offset),
                None => break,
            }
        }
        out
    }

    /// `LinearActuatorBlockEntity.onSpeedChanged` on a moving piston: `assembleNextTick`, which
    /// its next tick answers with `sendData` (no move); then it goes on at its new speed.
    #[test]
    fn a_moving_piston_whose_speed_changes_goes_on_at_its_new_speed() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_moving_piston_whose_speed_changes_goes_on_at_its_new_speed",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for (pos, name) in [(MOTOR, MOTOR_UP), (POLE, POLE_EAST), (PISTON, PISTON_EAST)]
                    {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    game_tick(&mut s);
                    game_tick(&mut s);
                    let moved = offsets(
                        &mut s,
                        60,
                        |w| w.dims[0].pistons.get(&PISTON).map(|m| m.offset),
                        8,
                        |_| {
                            with_world(|w| w.scroll_motor(0, MOTOR, -16));
                        },
                    );
                    let steps: Vec<f32> = moved.windows(2).map(|w| w[1] - w[0]).collect();
                    assert!(steps.contains(&0.0625), "{moved:?}");
                    assert_eq!(
                        s.level().block_state(PISTON),
                        Some(s.state(PISTON_EAST_EXTENDED))
                    );
                    assert_eq!(s.level().block_state(SEGMENT), Some(s.state(HEAD_EAST)));
                });
            },
        );
    }

    const BEDROCK: &str = "minecraft:bedrock";

    /// A piston that meets what it can't move halfway stops there (`tryDisassemble`) with its speed
    /// unchanged: it looks once more (`collided`), then stays put.
    #[test]
    fn a_piston_stopped_by_the_world_stays_stopped_at_its_speed() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_piston_stopped_by_the_world_stays_stopped_at_its_speed",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(BEDROCK, 0)], |r| {
                    r.block_key(BEDROCK);
                });
                with_test_world(world, || {
                    let wall = [3, 64, 0];
                    let bedrock = s.state(BEDROCK);
                    s.destroy_speeds.insert(bedrock, -1.0);
                    for (pos, name) in [
                        (wall, BEDROCK),
                        (MOTOR, MOTOR_UP),
                        ([-1, 64, 0], POLE_EAST),
                        (POLE, POLE_EAST),
                        (PISTON, PISTON_EAST),
                    ] {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    let mut ticks = 0;
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(true) {
                        assert!(ticks < 5, "the piston assembles");
                        game_tick(&mut s);
                        ticks += 1;
                    }
                    while with_world(|w| w.dims[0].pistons.is_empty()) == Some(false) {
                        assert!(ticks < 80, "the piston stops");
                        game_tick(&mut s);
                        ticks += 1;
                    }
                    assert_eq!(s.level().block_state(SEGMENT), Some(s.state(HEAD_EAST)));
                    assert_eq!(s.level().block_state(wall), Some(s.state(BEDROCK)));
                    game_tick(&mut s);
                    s.writes.clear();
                    for _ in 0..20 {
                        game_tick(&mut s);
                        assert_eq!(with_world(|w| w.dims[0].pistons.is_empty()), Some(true));
                    }
                    assert!(s.writes.is_empty(), "{:?}", s.writes);
                    assert_eq!(
                        s.level().block_state(PISTON),
                        Some(s.state(PISTON_EAST_EXTENDED))
                    );
                });
            },
        );
    }

    /// `MechanicalPistonBlockEntity.collided`: a piston that meets a block on its way out takes it
    /// along and goes on; one that meets one on its way in stops.
    #[test]
    fn an_extending_piston_pushes_a_block_it_meets() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::an_extending_piston_pushes_a_block_it_meets",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for (pos, name) in [
                        ([3, 64, 0], STONE),
                        (MOTOR, MOTOR_UP),
                        ([-1, 64, 0], POLE_EAST),
                        (POLE, POLE_EAST),
                        (PISTON, PISTON_EAST),
                    ] {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    for _ in 0..90 {
                        game_tick(&mut s);
                    }
                    assert_eq!(with_world(|w| w.dims[0].pistons.is_empty()), Some(true));
                    let at: Vec<_> = (2..5).map(|x| s.blocks.get(&[x, 64, 0]).copied()).collect();
                    assert_eq!(at[1..], [Some(s.state(HEAD_EAST)), Some(s.state(STONE))]);
                });
            },
        );
    }

    const CLOCK_UP: &str = "create:clockwork_bearing[facing=up]";

    /// #663, #665: the anchor answers its motor's first tick inside that tick when it ticks after
    /// the motor, in the next one when it ticks before it. A piston or pulley that assembles does
    /// not move that tick, a clock's hands stand, and a bearing's angle takes its first step.
    #[test]
    fn anchors_assemble_in_the_tick_their_motor_starts() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::anchors_assemble_in_the_tick_their_motor_starts",
            || {
                for motor_first in [true, false] {
                    let (mut s, world) =
                        TestServer::with_extra_states(&[], &[(CLOCK_UP, 0)], |_| {});
                    with_test_world(world, || {
                        let up = |x: i32, y: i32| [x, 64 + y, 40];
                        for (pos, name) in [
                            (POLE, POLE_EAST),
                            (HUNG, STONE),
                            (up(10, 2), STONE),
                            (up(20, 2), STONE),
                        ] {
                            place(&mut s, pos, name);
                        }
                        with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                        let mut order = [
                            [(MOTOR, MOTOR_UP), (PISTON, PISTON_EAST)],
                            [(PULLEY_MOTOR, MOTOR_EAST), (PULLEY, ROPE_PULLEY_X)],
                            [(up(10, 0), MOTOR_UP), (up(10, 1), BEARING_UP)],
                            [(up(20, 0), MOTOR_UP), (up(20, 1), CLOCK_UP)],
                        ];
                        for pair in &mut order {
                            if !motor_first {
                                pair.reverse();
                            }
                            for (pos, name) in *pair {
                                place(&mut s, pos, name);
                            }
                        }
                        let read = || {
                            with_world(|w| {
                                let d = &w.dims[0];
                                (
                                    d.pistons.get(&PISTON).map(|m| m.offset),
                                    d.lifts.pulleys.get(&PULLEY).map(|p| p.offset),
                                    d.windmills.get(&up(10, 1)).map(|m| m.turn.angle),
                                    d.lifts.clocks.get(&up(20, 1)).map(|c| c.clock.hour),
                                )
                            })
                            .unwrap()
                        };
                        if !motor_first {
                            game_tick(&mut s);
                            assert_eq!(read(), (None, None, None, None));
                        }
                        game_tick(&mut s);
                        assert_eq!(read(), (Some(0.0), Some(0.0), Some(4.8), Some(0.0)));
                        game_tick(&mut s);
                        let (piston, pulley, bearing, clock) = read();
                        assert_eq!((piston, pulley), (Some(0.03125), Some(0.03125)));
                        assert_eq!(bearing, Some(9.6));
                        assert!(clock.is_some_and(|h| h != 0.0), "{clock:?}");
                    });
                }
            },
        );
    }

    /// `LinearActuatorBlockEntity.tick` and `ClockworkBearingBlockEntity.tick` return on the tick
    /// that answers `assembleNextTick`, so a change of speed holds the structure for a tick, in
    /// the same tick when the motor ticks first; a reversed piston or pulley first drops to the
    /// whole block below. A bearing turns on at its new speed.
    #[test]
    fn a_speed_change_holds_all_but_bearings_for_the_tick_that_answers_it() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_speed_change_holds_all_but_bearings_for_the_tick_that_answers_it",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(CLOCK_UP, 0)], |_| {});
                with_test_world(world, || {
                    let up = |x: i32, y: i32| [x, 64 + y, 40];
                    for x in -4..0 {
                        place(&mut s, [x, 64, 0], POLE_EAST);
                    }
                    for (pos, name) in [
                        (POLE, POLE_EAST),
                        (HUNG, STONE),
                        (up(10, 2), STONE),
                        (up(20, 2), STONE),
                        (MOTOR, MOTOR_UP),
                        (PISTON, PISTON_EAST),
                        (PULLEY_MOTOR, MOTOR_EAST),
                        (PULLEY, ROPE_PULLEY_X),
                        (up(10, 0), MOTOR_UP),
                        (up(10, 1), BEARING_UP),
                        (up(20, 0), MOTOR_UP),
                        (up(20, 1), CLOCK_UP),
                    ] {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    with_world(|w| w.read_motor_setting(0, PULLEY_MOTOR, 16));
                    let read = || {
                        with_world(|w| {
                            let d = &w.dims[0];
                            (
                                d.pistons[&PISTON].offset,
                                d.lifts.pulleys[&PULLEY].offset,
                                d.windmills[&up(10, 1)].turn.angle,
                                d.lifts.clocks[&up(20, 1)].clock.hour,
                            )
                        })
                        .unwrap()
                    };
                    for _ in 0..53 {
                        game_tick(&mut s);
                    }
                    let before = read();
                    assert_eq!((before.0, before.1), (1.625, 1.625));
                    for motor in [MOTOR, PULLEY_MOTOR, up(10, 0), up(20, 0)] {
                        let to: i32 = if motor == MOTOR { 16 } else { -16 };
                        with_world(|w| w.scroll_motor(0, motor, to.signum() * 31));
                        assert_eq!(with_world(|w| w.speed(0, motor)), Some(Some(to as f32)));
                    }
                    game_tick(&mut s);
                    let held = read();
                    assert_eq!((held.0, held.1), (1.0, 1.0));
                    assert_eq!(held.3, before.3);
                    let turned = before.2.round() - 4.8;
                    assert!((held.2 - turned).abs() < 1e-3, "{before:?} {held:?}");
                    game_tick(&mut s);
                    let on = read();
                    assert_eq!((on.0, on.1), (0.96875, 0.96875));
                });
            },
        );
    }

    /// `ChassisBlockEntity.collectChassisGroup` walks the loaded group to its end.
    #[test]
    fn a_chassis_group_of_over_256_blocks_is_collected_whole() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_chassis_group_of_over_256_blocks_is_collected_whole",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for x in 0..300 {
                        place(&mut s, [x, 64, 0], LINEAR_CHASSIS_X);
                    }
                    let group = {
                        let lv = s.level();
                        super::super::chassis::chassis_group(&*lv.host, lv.level, [0, 64, 0])
                    };
                    assert_eq!(group.len(), 300);
                });
            },
        );
    }

    const PULLEY_MOTOR: [i32; 3] = [20, 70, 0];
    const PULLEY: [i32; 3] = [21, 70, 0];
    const HUNG: [i32; 3] = [21, 69, 0];

    /// `PulleyBlockEntity`: a pulley lowering a stone has its speed changed and then loses its
    /// motor; its turns answer each change, and it stops with the rope and magnet above the
    /// stone.
    #[test]
    fn a_moving_pulley_answers_its_speed_changes_at_its_turns() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_moving_pulley_answers_its_speed_changes_at_its_turns",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    place(&mut s, HUNG, STONE);
                    place(&mut s, PULLEY_MOTOR, MOTOR_EAST);
                    place(&mut s, PULLEY, ROPE_PULLEY_X);
                    with_world(|w| w.read_motor_setting(0, PULLEY_MOTOR, 16));
                    let of = |w: &create_engine::world::CreateWorld| {
                        w.dims[0].lifts.pulleys.get(&PULLEY).map(|p| p.offset)
                    };
                    let mut ticks = 0;
                    while with_world(|w| of(w)).flatten().is_none() {
                        assert!(ticks < 5, "the pulley assembles");
                        game_tick(&mut s);
                        ticks += 1;
                    }
                    let faster = offsets(&mut s, 31, of, 4, |_| {
                        with_world(|w| w.scroll_motor(0, PULLEY_MOTOR, 16));
                    });
                    assert_eq!(faster.len(), 31, "{faster:?}");
                    let steps: Vec<f32> = faster.windows(2).map(|w| w[1] - w[0]).collect();
                    assert!(steps.contains(&0.0625), "{faster:?}");
                    let stopped = offsets(&mut s, 5, of, 0, |s| {
                        let air = s.state(AIR);
                        assert!(s.level().set_state(PULLEY_MOTOR, air, update_all()));
                    });
                    assert!(stopped.len() < 5, "it stops: {stopped:?}");
                    let rope = s.state(ROPE);
                    // `onSpeedChanged` drops a stopped structure to the whole block below.
                    let last = *faster.last().unwrap();
                    assert!(last.fract() > 0.5, "{faster:?}");
                    let grid = last as i32;
                    for y in 1..grid {
                        assert_eq!(s.level().block_state([21, 70 - y, 0]), Some(rope));
                    }
                    assert_eq!(
                        s.level().block_state([21, 70 - grid, 0]),
                        Some(s.state(MAGNET))
                    );
                    assert_eq!(
                        s.level().block_state([21, 69 - grid, 0]),
                        Some(s.state(STONE))
                    );
                });
            },
        );
    }

    /// #653: the piston reads `moving` without telling its neighbours
    /// (`PistonContraption.customBlockRemoval`, `66 | 16`), so tall grass in front of it stays
    /// while the head moves through it, and breaks with its drops where the head lands
    /// (`Contraption.addBlocksToWorld`'s `destroyBlock`). The stop is `3 | 16`
    /// (`MechanicalPistonBlockEntity.disassemble`).
    #[test]
    fn grass_in_front_of_an_extending_piston_stays_until_the_head_lands() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::grass_in_front_of_an_extending_piston_stays_until_the_head_lands",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let grass = s.state(GRASS);
                s.hollow.insert(grass);
                with_test_world(world, || {
                    place(&mut s, SEGMENT, GRASS);
                    for (pos, name) in [(MOTOR, MOTOR_UP), (POLE, POLE_EAST), (PISTON, PISTON_EAST)]
                    {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| {
                        w.read_motor_setting(0, MOTOR, -16);
                        w.tick(0, &mut Vec::new());
                    });
                    s.writes.clear();
                    crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    let moving = s.state(PISTON_EAST_MOVING);
                    let piston_writes: Vec<_> =
                        s.writes.iter().filter(|(p, ..)| *p == PISTON).collect();
                    assert_eq!(
                        piston_writes,
                        [&(
                            PISTON,
                            moving,
                            BlockUpdateFlags::MOVE_BY_PISTON
                                | BlockUpdateFlags::CLIENTS
                                | BlockUpdateFlags::KNOWN_SHAPE
                        )]
                    );
                    assert_eq!(
                        s.level().block_state(SEGMENT),
                        Some(grass),
                        "the grass stays"
                    );
                    assert!(s.writes.iter().all(|(p, ..)| *p != SEGMENT));
                    for _ in 0..200 {
                        if with_world(|w| w.dims[0].pistons.is_empty()) == Some(true) {
                            break;
                        }
                        assert_eq!(s.level().block_state(SEGMENT), Some(grass));
                        crate::glue::contraptions::Contraptions.level_tick(&mut s.level());
                        crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    }
                    assert_eq!(with_world(|w| w.dims[0].pistons.is_empty()), Some(true));
                    assert_eq!(
                        s.destroyed,
                        [(SEGMENT, true)],
                        "broken where the head lands"
                    );
                    assert_eq!(s.level().block_state(SEGMENT), Some(s.state(HEAD_EAST)));
                    let extended = s.state(PISTON_EAST_EXTENDED);
                    let stop = BlockUpdateFlags::NEIGHBORS
                        | BlockUpdateFlags::CLIENTS
                        | BlockUpdateFlags::KNOWN_SHAPE;
                    assert!(s.writes.contains(&(PISTON, extended, stop)));
                    assert_eq!(s.level().block_state(PISTON), Some(extended));
                });
            },
        );
    }

    const DRILL_EAST: &str = "create:mechanical_drill[facing=east]";
    const DRILL_DOWN: &str = "create:mechanical_drill[facing=down]";

    /// The game ticks until `done`, at most `most`.
    fn ticks_until(
        s: &mut TestServer,
        most: usize,
        done: impl Fn(&mut TestServer) -> bool,
    ) -> usize {
        for tick in 0..most {
            if done(s) {
                return tick;
            }
            game_tick(s);
        }
        panic!("not within {most} ticks");
    }

    /// A piston, a rope pulley and a bearing on "never place", each with a drill, pressing
    /// against stones; run until all three stall.
    fn stalled_drills(s: &mut TestServer) -> [[i32; 3]; 4] {
        let stones = [[4, 64, 0], [21, 67, 0], [10, 66, 19], [10, 66, 21]];
        for (pos, name) in stones.map(|p| (p, STONE)).into_iter().chain([
            (SEGMENT, DRILL_EAST),
            (HUNG, DRILL_DOWN),
            (ABOVE, DRILL_EAST),
            (POLE, POLE_EAST),
            (MOTOR, MOTOR_UP),
            (PISTON, PISTON_EAST),
            (PULLEY_MOTOR, MOTOR_EAST),
            (PULLEY, ROPE_PULLEY_X),
            (BEARING_MOTOR, MOTOR_UP),
            (BEARING, BEARING_UP),
        ]) {
            place(s, pos, name);
        }
        with_world(|w| {
            w.read_motor_setting(0, MOTOR, -16);
            for anchor in [PISTON, PULLEY, BEARING] {
                w.dims[0].scroll_options.insert(anchor, 2);
            }
        });
        ticks_until(s, 60, |_| {
            with_world(|w| {
                let d = &w.dims[0];
                d.pistons.get(&PISTON).is_some_and(|m| m.carried.stalled)
                    && d.lifts.pulleys.get(&PULLEY).is_some_and(|p| p.stalled)
                    && d.windmills.get(&BEARING).is_some_and(|m| m.stalled)
            }) == Some(true)
        });
        stones
    }

    /// `LinearActuatorBlockEntity.onSpeedChanged` and `MechanicalBearingBlockEntity.onSpeedChanged`
    /// stop the structure (`Contraption.stop`): drills stalled on a stone leave it when their
    /// motors go, though "never place" keeps the structures together and their actors tick on.
    #[test]
    fn a_stopped_structures_drills_leave_the_blocks_they_were_breaking() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_stopped_structures_drills_leave_the_blocks_they_were_breaking",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(DRILL_EAST, 0), (DRILL_DOWN, 1)], |_| {});
                with_test_world(world, || {
                    let stones = stalled_drills(&mut s);
                    ticks_until(&mut s, 20, |s| s.cracks.len() == 3);
                    let held = with_world(|w| {
                        let d = &w.dims[0];
                        (d.pistons[&PISTON].offset, d.lifts.pulleys[&PULLEY].offset)
                    })
                    .unwrap();
                    assert!(held.0.fract() > 0.0 && held.1.fract() > 0.0, "{held:?}");
                    for motor in [MOTOR, PULLEY_MOTOR, BEARING_MOTOR] {
                        place(&mut s, motor, AIR);
                    }
                    for _ in 0..300 {
                        game_tick(&mut s);
                    }
                    assert!(s.cracks.is_empty(), "{:?}", s.cracks);
                    let stone = Some(s.state(STONE));
                    for at in stones {
                        assert_eq!(s.level().block_state(at), stone, "{at:?}");
                    }
                    with_world(|w| {
                        let d = &w.dims[0];
                        let m = &d.pistons[&PISTON];
                        assert!(m.waiting && !m.carried.stalled, "{m:?}");
                        let p = &d.lifts.pulleys[&PULLEY];
                        assert!(p.waiting && !p.stalled, "{p:?}");
                        // Stalled when it stopped: no whole offset for either.
                        assert_eq!((m.offset, p.offset), held);
                        assert!(!d.windmills[&BEARING].stalled);
                    });
                });
            },
        );
    }

    /// The same stop on a reversal: a stalled structure turned round leaves its stone and moves
    /// off at once.
    #[test]
    fn a_stalled_structure_turned_round_moves_off_at_once() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_stalled_structure_turned_round_moves_off_at_once",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(DRILL_EAST, 0), (DRILL_DOWN, 1)], |_| {});
                with_test_world(world, || {
                    let stones = stalled_drills(&mut s);
                    let read = || {
                        with_world(|w| {
                            let d = &w.dims[0];
                            (
                                d.pistons[&PISTON].offset,
                                d.lifts.pulleys[&PULLEY].offset,
                                d.windmills[&BEARING].turn.angle,
                            )
                        })
                        .unwrap()
                    };
                    let before = read();
                    for (motor, to) in [(MOTOR, 1), (PULLEY_MOTOR, -1), (BEARING_MOTOR, -1)] {
                        with_world(|w| w.scroll_motor(0, motor, to * 31));
                    }
                    for _ in 0..4 {
                        game_tick(&mut s);
                    }
                    let after = read();
                    assert!(
                        after.0 < before.0 && after.1 < before.1,
                        "{before:?} {after:?}"
                    );
                    assert!(after.2 < before.2, "{before:?} {after:?}");
                    let stone = Some(s.state(STONE));
                    for at in stones {
                        assert_eq!(s.level().block_state(at), stone, "{at:?}");
                    }
                });
            },
        );
    }

    /// `LinearActuatorBlockEntity.write` as the chunk is saved: the offset and the sequenced
    /// limit as they are then, not as they were last published.
    #[test]
    fn a_moving_piston_and_pulley_are_saved_where_they_are() {
        isolated_assembly(
            "glue::contraptions::bearings::assembly_order_tests::a_moving_piston_and_pulley_are_saved_where_they_are",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    for (pos, name) in [
                        (HUNG, STONE),
                        (POLE, POLE_EAST),
                        (MOTOR, MOTOR_UP),
                        (PISTON, PISTON_EAST),
                        (PULLEY_MOTOR, MOTOR_EAST),
                        (PULLEY, ROPE_PULLEY_X),
                    ] {
                        place(&mut s, pos, name);
                    }
                    with_world(|w| w.read_motor_setting(0, MOTOR, -16));
                    ticks_until(&mut s, 5, |_| {
                        with_world(|w| {
                            let d = &w.dims[0];
                            !d.pistons.is_empty() && !d.lifts.pulleys.is_empty()
                        }) == Some(true)
                    });
                    with_world(|w| {
                        let d = &mut w.dims[0];
                        d.pistons.get_mut(&PISTON).unwrap().limit = Some(0.75);
                        d.lifts.pulleys.get_mut(&PULLEY).unwrap().limit = Some(0.75);
                    });
                    let contraptions = crate::glue::contraptions::Contraptions;
                    let mut published = crate::glue::entity_data::Entities::new();
                    for chunk in [PISTON, PULLEY].map(|p| [p[0] >> 4, p[2] >> 4]) {
                        contraptions.save_entities(&s.level(), chunk, &mut published);
                    }
                    for _ in 0..7 {
                        game_tick(&mut s);
                    }
                    let now = with_world(|w| {
                        let d = &w.dims[0];
                        let (m, p) = (&d.pistons[&PISTON], &d.lifts.pulleys[&PULLEY]);
                        [(m.offset, m.limit), (p.offset, p.limit)]
                    })
                    .unwrap();
                    assert!(now[0].0 > 0.2 && now[1].0 > 0.2, "{now:?}");
                    for pos in [PISTON, PULLEY] {
                        let block = s.level().create_block(pos).unwrap();
                        let fields = published.get_mut(&pos).unwrap();
                        contraptions.live_fields(0, s.game_time, pos, block, fields);
                    }
                    with_world(|w| {
                        w.dims[0].pistons.clear();
                        w.dims[0].lifts.pulleys.clear();
                    });
                    for pos in [PISTON, PULLEY] {
                        let block = s.level().create_block(pos).unwrap();
                        contraptions.load_entity(&mut s.level(), pos, block, &published[&pos]);
                        let state = s.level().block(pos);
                        with_world(|w| w.block_loaded(0, pos, state));
                    }
                    let loaded = with_world(|w| {
                        let d = &w.dims[0];
                        let (m, p) = (&d.pistons[&PISTON], &d.lifts.pulleys[&PULLEY]);
                        [(m.offset, m.limit), (p.offset, p.limit)]
                    });
                    assert_eq!(loaded, Some(now));
                });
            },
        );
    }
}
