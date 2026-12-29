//! Another mod's railway edge points (`create::api::trains::points`): its blocks standing on the
//! track as track observers do (`TrackObserver`, `TrackTargetingBehaviour`), each making the route
//! searches that cross it pay the cost its callback gives.
//!
//! The callback is asked, on the server, when the block entity loads (its column, a placement, a
//! structure: Create's part on the block entity type), when the block is placed or its state
//! changes (`block_changed`), when a structure puts its data back, and on `refresh`; its answer
//! and the block entity's pick go into the railway, which binds the point when its graph is built
//! and saves it (`saved`). The block going takes the point off; its column unloading does not, as
//! Create's edge points stay on the graph. A route search reads only the cost kept in the graph.

use super::super::world::{
    known_level_index, level_index, level_index_for_key, level_of, try_with_world,
    try_with_world_mut,
};
use super::tracks::{data_target, data_turned};
use crate::api::trains::points::{PointFn, PointQuery, PointSpec, RefreshError, RegisterError};
use crate::glue::addon_calls::Role;
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityPartError, BlockEntityTypeKey, BlockPart,
    BlockState, BlockUpdateFlags, Compound, LevelHost, LevelRef, Registrar, ServerHost,
};
use create_engine::network::{Place, PointPenalty, Target};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

/// Each registered block (`mymod:penalty_anchor`) and its callback.
static POINTS: RwLock<Vec<(String, PointFn)>> = RwLock::new(Vec::new());
/// Whether any block is registered: the block changes of a game without one cost nothing.
static ANY: AtomicBool = AtomicBool::new(false);
/// The block entity types Create's part is attached to.
static ATTACHED: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());

/// `create::api::trains::points::register_point`.
pub(crate) fn register(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    point: PointFn,
) -> Result<(), RegisterError> {
    let id = || block.to_owned();
    if !crate::api::is_id(block) {
        return Err(RegisterError::InvalidId { id: id() });
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterError::ReservedNamespace { id: id() });
    }
    if point_fn(block).is_some() {
        return Err(RegisterError::Duplicate { id: id() });
    }
    if has_other_role(block, kind) {
        return Err(RegisterError::InvalidBlock { id: id() });
    }
    {
        // Blocks sharing one block entity type share Create's part on it: the registrar refuses
        // a part attached to a type twice.
        let mut attached = ATTACHED.lock().unwrap_or_else(|e| e.into_inner());
        if !attached.contains(kind) {
            match r.block_entity_part(kind, PointEntity) {
                Ok(()) => attached.push(*kind),
                Err(BlockEntityPartError::Duplicate { .. }) => {
                    return Err(RegisterError::Duplicate { id: id() });
                }
                Err(_) => return Err(RegisterError::InvalidBlock { id: id() }),
            }
        }
    }
    POINTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push((block.to_owned(), point));
    Role::EdgePoint.registered(block);
    ANY.store(true, Ordering::Release);
    Ok(())
}

/// Whether `block`, or its block entity type `kind`, acts as one of Create's blocks or has
/// another addon role already.
fn has_other_role(block: &str, kind: &BlockEntityTypeKey) -> bool {
    crate::glue::states::is_alias_name(block)
        || crate::glue::kinetics::is_kind(Some(*kind))
        || crate::glue::addon_parts::is_registered_id(block)
        || crate::glue::addon_parts::has_type(kind)
        || crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::hinge::has_type(kind)
        || crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::ropes::is_pulley_kind(kind)
        || crate::glue::contraptions::poles::is_registered(block)
        || crate::glue::decor::is_registered_bracket(block)
        || super::bogeys::is_registered_id(block)
        || super::bogeys::has_type(kind)
        || super::track_materials::is_registered_id(block)
        || super::track_materials::has_type(kind)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_settings::has_type(kind)
        || crate::glue::interaction::addon_filters::has_type(kind)
}

/// Whether block id `block` is registered as an edge point.
pub(crate) fn is_registered_id(block: &str) -> bool {
    point_fn(block).is_some()
}

/// Whether Create's edge point part is attached to block entity type `kind`.
pub(crate) fn has_type(kind: &BlockEntityTypeKey) -> bool {
    ATTACHED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(kind)
}

fn point_fn(block: &str) -> Option<PointFn> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    POINTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(b, _)| b == block)
        .map(|(_, f)| *f)
}

/// The callback of the block `state` is of, and the state as the server names it.
fn state_point(host: &dyn ServerHost, state: BlockState) -> Option<(String, PointFn)> {
    let text = host.block_state_string(state)?;
    let f = point_fn(crate::glue::states::split(&text).0)?;
    Some((text, f))
}

/// What `f` answers for the block `state` (named `text`) whose block entity holds `data`: no edge
/// point once `f` panicked.
fn ask(f: PointFn, state: BlockState, text: &str, data: &Compound) -> Option<PointSpec> {
    let (block, properties) = crate::glue::states::split(text);
    let query = PointQuery::new(state, &properties, data);
    Role::EdgePoint.call(block, "point", || f(&query))?
}

fn penalty(spec: PointSpec) -> PointPenalty {
    PointPenalty {
        penalty: spec.penalty,
        directional: spec.directional,
    }
}

/// The engine's index of `level`, without a host: as the glue has it open, or a vanilla level.
fn level_dim(level: LevelRef) -> Option<usize> {
    level_of(level)
        .or_else(|| level_index_for_key(level.dimension()))
        .or_else(|| {
            let key = level.dimension();
            if key == crate::platform::DimensionKey::OVERWORLD {
                Some(0)
            } else if key == crate::platform::DimensionKey::NETHER {
                Some(1)
            } else if key == crate::platform::DimensionKey::END {
                Some(2)
            } else {
                None
            }
        })
}

/// The edge point of block `block` at `place` as its callback answered (`spec`), with the pick
/// its block entity holds (`target`, and `turned`: the way a structure turned it to), into the
/// railway, which is saved again when that changed it. None when the world can't be written now.
fn apply(
    place: Place,
    block: &str,
    target: Option<Target>,
    turned: Option<create_engine::bezier::Vec3>,
    spec: Option<PointSpec>,
) -> Option<()> {
    let changed = try_with_world_mut(|w| match spec {
        Some(spec) => {
            let changed = w.railway.set_point(place, block, target, penalty(spec));
            w.railway.set_turned(place, target.and(turned));
            changed
        }
        None => w.railway.remove_point(place),
    })?;
    if changed {
        super::railway_data::mark_unsaved();
    }
    Some(())
}

/// [`PointEntity`]'s load, or its data put back by a structure: the registered block at `pos` of
/// `level`, whose block entity holds `data`, as its callback answers now. A point read from the
/// save takes its cost and pick from here.
pub(in crate::glue) fn loaded(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    data: &Compound,
) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let dim = level_dim(level).or_else(|| level.dimension().id(host).and_then(level_index));
    let Some(dim) = dim else {
        return;
    };
    let Some(state) = level.block_state(host, pos) else {
        return;
    };
    let Some((text, f)) = state_point(host, state) else {
        return;
    };
    let spec = ask(f, state, &text, data);
    let block = crate::glue::states::split(&text).0;
    let (target, turned) = (data_target(pos, data), data_turned(data));
    apply(Place { dim, pos }, block, target, turned, spec);
}

/// A block entity's data came back (a structure put the block back): the registered edge point
/// block at `pos`, if it is one, is asked again with it.
pub(in crate::glue) fn data_replaced(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let registered = level
        .block_state(host, pos)
        .and_then(|state| state_point(host, state))
        .is_some();
    if !registered {
        return;
    }
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    loaded(host, level, pos, &data);
}

/// Whether `state` is of a registered edge point block: a structure turns the pick in its block
/// entity's data.
pub(in crate::glue) fn is_point_state(host: &dyn ServerHost, state: BlockState) -> bool {
    ANY.load(Ordering::Acquire) && state_point(host, state).is_some()
}

/// Before Create's own subsystems hear a block change at `pos`: the edge point of a registered
/// block that went, or became another block, is taken off with its pick and cost. A change
/// between two states of one block is [`placed`]'s.
pub fn removed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
    _flags: BlockUpdateFlags,
) {
    if !ANY.load(Ordering::Acquire) || old == new {
        return;
    }
    let Some(was) = level.state_block(old) else {
        return;
    };
    if level.state_block(new) == Some(was) || point_fn(was).is_none() {
        return;
    }
    if try_with_world_mut(|w| w.railway.remove_point(Place { dim, pos })) == Some(true) {
        super::railway_data::mark_unsaved();
    }
}

/// After Create's own subsystems heard a block change at `pos`: the registered block there now,
/// placed or changed, as its callback answers for its state and its block entity's data (none
/// yet for a block just placed).
pub fn placed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    _old: BlockState,
    new: BlockState,
    _flags: BlockUpdateFlags,
) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let Some(block) = level.state_block(new) else {
        return;
    };
    let Some(f) = point_fn(block) else {
        return;
    };
    let Some(text) = level.state_string(new) else {
        return;
    };
    let data = level
        .block_entity(pos)
        .and_then(|e| level.block_entity_data(e))
        .unwrap_or_default();
    let spec = ask(f, new, &text, &data);
    let (target, turned) = (data_target(pos, &data), data_turned(&data));
    apply(Place { dim, pos }, block, target, turned, spec);
}

/// `create::api::trains::points::refresh`.
pub(crate) fn refresh(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Result<(), RefreshError> {
    if !super::railway_loaded() {
        return Err(RefreshError::Unavailable);
    }
    let dim = level_dim(level)
        .or_else(|| level.dimension().id(host).and_then(known_level_index))
        .ok_or(RefreshError::Unavailable)?;
    let state = level
        .block_state(host, pos)
        .ok_or(RefreshError::Unavailable)?;
    let text = host
        .block_state_string(state)
        .ok_or(RefreshError::Unavailable)?;
    let block = crate::glue::states::split(&text).0;
    let f = point_fn(block).ok_or(RefreshError::NotRegistered)?;
    // Asked only when its answer can be kept.
    try_with_world_mut(|_| ()).ok_or(RefreshError::Unavailable)?;
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let spec = ask(f, state, &text, &data);
    let dropped = Role::EdgePoint.dropped(block);
    let place = Place { dim, pos };
    let (target, turned) = (data_target(pos, &data), data_turned(&data));
    apply(place, block, target, turned, spec).ok_or(RefreshError::Unavailable)?;
    if dropped {
        return Err(RefreshError::NotRegistered);
    }
    if spec.is_none() {
        return Ok(());
    }
    // A new point or pick binds now; a bound point's new cost changed in place.
    let bound = try_with_world_mut(|w| {
        if !w.railway.point_bound(place) && w.ensure_railway() {
            super::railway_data::mark_unsaved();
        }
        w.railway.point_bound(place)
    })
    .ok_or(RefreshError::Unavailable)?;
    if bound {
        Ok(())
    } else {
        Err(RefreshError::InvalidTarget)
    }
}

/// `create::api::trains::points::bound`.
pub(crate) fn bound(level: LevelRef, pos: [i32; 3]) -> Option<bool> {
    if !super::railway_loaded() {
        return None;
    }
    let dim = level_dim(level)?;
    try_with_world(|w| w.railway.point_bound(Place { dim, pos }))
}

/// `create::api::trains::points::train_over`: the train's key.
pub(crate) fn train_over(level: LevelRef, pos: [i32; 3]) -> Option<u128> {
    if !super::railway_loaded() {
        return None;
    }
    let dim = level_dim(level)?;
    try_with_world(|w| w.railway.train_over(Place { dim, pos })).flatten()
}

/// Create's part on a registered edge point's block entity type.
struct PointEntity;

#[crate::platform::sunrise_part]
impl BlockPart for PointEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for PointEntity {
    /// The block entity loaded (its column, a placement, a structure, a reload): the block's
    /// edge point as its state and data make it now.
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        let Some((entity, host)) = super::super::loaded_entity(&mut event.subject) else {
            return;
        };
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        let data = entity.data(&*host).unwrap_or_default();
        loaded(&*host, level, pos, &data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::subsystem::Subsystem;
    use crate::glue::trains::test_server::{AIR, STONE, TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::Tag;
    use create_engine::track::TrackShape;
    use create_engine::trains::Railway;
    use std::sync::OnceLock;

    const ANCHOR_LOW: &str = "mymod:penalty_anchor[cost=low]";
    const ANCHOR_HIGH: &str = "mymod:penalty_anchor[cost=high]";
    const ANCHOR_OFF: &str = "mymod:penalty_anchor[cost=off]";
    const TOLL: &str = "mymod:toll";
    const SWITCH_ON: &str = "mymod:switch_point[enabled=true]";
    const SWITCH_OFF: &str = "mymod:switch_point[enabled=false]";
    const STATES: [(&str, u16); 6] = [
        (ANCHOR_LOW, 0),
        (ANCHOR_HIGH, 1),
        (ANCHOR_OFF, 2),
        (TOLL, 0),
        (SWITCH_ON, 0),
        (SWITCH_OFF, 1),
    ];

    /// The block entity type both edge point blocks share.
    static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
    /// What each registration of the setup answered.
    static REGISTERED: Mutex<Vec<(&str, Result<(), RegisterError>)>> = Mutex::new(Vec::new());
    /// What the anchor's callback was asked: its state's `cost` and the block entity's data.
    static ASKED: Mutex<Vec<(Option<String>, Compound)>> = Mutex::new(Vec::new());
    /// What the switch's callback read: its `enabled`, and a property it doesn't have.
    static SWITCHED: Mutex<Vec<(Option<String>, Option<String>)>> = Mutex::new(Vec::new());
    /// What the other mods' registrations answered for the edge point blocks.
    static OTHERS: Mutex<Vec<(&str, bool)>> = Mutex::new(Vec::new());

    /// `cost=low`: 100 both ways; `cost=high`: 5000; `cost=off`: no point. A `Penalty` in the
    /// block entity's data overrides the state's.
    fn anchor(q: &PointQuery<'_>) -> Option<PointSpec> {
        let cost = q.property("cost");
        ASKED
            .lock()
            .unwrap()
            .push((cost.map(str::to_owned), q.data.clone()));
        if let Some(Tag::Int(p)) = q.data.get(&"Penalty".into()) {
            return Some(PointSpec::new((*p).max(0) as u32, false));
        }
        match cost {
            Some("low") => Some(PointSpec::new(100, false)),
            Some("high") => Some(PointSpec::new(5000, false)),
            _ => None,
        }
    }

    /// 700, one way.
    fn toll(_: &PointQuery<'_>) -> Option<PointSpec> {
        Some(PointSpec::new(700, true))
    }

    /// `enabled=true`: 300 both ways; off: free, but kept on the track.
    fn switch(q: &PointQuery<'_>) -> Option<PointSpec> {
        let enabled = q.property("enabled");
        SWITCHED.lock().unwrap().push((
            enabled.map(str::to_owned),
            q.property("facing").map(str::to_owned),
        ));
        Some(PointSpec::new(
            if enabled == Some("true") { 300 } else { 0 },
            false,
        ))
    }

    fn asked() -> usize {
        ASKED.lock().unwrap().len()
    }

    fn setup(r: &mut dyn Registrar) {
        for block in [
            "mymod:penalty_anchor",
            "mymod:toll",
            "mymod:switch_point",
            "test:cross",
        ] {
            r.block_key(block);
        }
        let kind = r
            .block_entity_type("mymod:penalty_anchor")
            .blocks(&["mymod:penalty_anchor", "mymod:toll", "mymod:switch_point"])
            .build();
        let _ = KIND.set(kind);
        crate::glue::addon_parts::register_forwarder(r, "test:cross", |_| [true, false, false]);
        // Machines over a belt and spout targets are edge points too, registered in any order.
        let press = |id| {
            use crate::api::processing::{Process, register_belt_processing};
            register_belt_processing(id, |_| Process::Pass).unwrap();
        };
        press("mymod:press_point");
        let spout = |id| {
            use crate::api::spouting::{Behaviour, register_block};
            register_block(id, Behaviour::new(|_, _, _| 0)).unwrap();
        };
        spout("mymod:spout_point");
        let answers = [
            ("anchor", register(r, "mymod:penalty_anchor", &kind, anchor)),
            ("toll", register(r, "mymod:toll", &kind, toll)),
            ("switch", register(r, "mymod:switch_point", &kind, switch)),
            ("again", register(r, "mymod:penalty_anchor", &kind, toll)),
            ("unnamespaced", register(r, "penalty_anchor", &kind, anchor)),
            (
                "create",
                register(r, "create:track_observer", &kind, anchor),
            ),
            ("minecraft", register(r, "minecraft:rail", &kind, anchor)),
            ("forwarder", register(r, "test:cross", &kind, anchor)),
            ("processor", register(r, "mymod:press_point", &kind, anchor)),
            ("spout", register(r, "mymod:spout_point", &kind, anchor)),
        ];
        REGISTERED.lock().unwrap().extend(answers);
        press("mymod:toll");
        spout("mymod:toll");
        // Other roles refuse an edge point block, and its block entity type.
        let others = [
            (
                "forwarder",
                crate::api::kinetics::register_forwarder(r, "mymod:toll", |_| [false; 3]).is_err(),
            ),
            (
                "part",
                crate::api::kinetics::register_part(r, "mymod:part_on_points", &kind, |_| None)
                    .is_err(),
            ),
        ];
        OTHERS.lock().unwrap().extend(others);
    }

    fn server() -> (TestServer, create_engine::world::CreateWorld) {
        TestServer::with_extra_states(&[], &STATES, setup)
    }

    fn here(pos: [i32; 3]) -> Place {
        Place { dim: 0, pos }
    }

    /// The block `name` written at `pos`, as the level's write runs the hooks: a registered block
    /// stands with a block entity of the shared type holding `data`. The level view reads no
    /// block entity data, so `placed` asks with none (as for a block just placed).
    fn set(s: &mut TestServer, pos: [i32; 3], name: &str, data: Option<Compound>) {
        let old = s.blocks.get(&pos).copied().unwrap_or_else(|| s.state(AIR));
        let new = s.state(name);
        match data {
            Some(data) => s.with_entity(pos, name, *KIND.get().unwrap(), data),
            None => {
                s.remove_entity(pos);
                s.place(pos, name);
            }
        }
        let flags = crate::glue::server::update_all();
        let lv = s.level_view();
        removed(&lv, 0, pos, old, new, flags);
        placed(&lv, 0, pos, old, new, flags);
    }

    /// The anchor's block entity loading at `pos` with `data` (`PointEntity`'s load).
    fn load(s: &mut TestServer, pos: [i32; 3], name: &str, data: Compound) {
        s.with_entity(pos, name, *KIND.get().unwrap(), data.clone());
        let level = s.fake.level.level();
        loaded(&*s, level, pos, &data);
    }

    fn ready() {
        super::super::railway::railway_ready();
    }

    /// Track along x from -40 to 40 at z 0, a train at x -20 running east, driven from both
    /// ends, and stations by x -35 (behind it) and x 35 (ahead).
    fn line() -> [Place; 2] {
        crate::glue::trains::test_train(0.0);
        let stations = [here([-35, 64, 1]), here([35, 64, 1])];
        with_world(|w| {
            for s in stations {
                w.railway.add_station(s);
            }
            w.railway.trains[0].conductors = vec![[true, true]];
        });
        ready();
        stations
    }

    /// Whether the train goes to the station behind it rather than the one ahead: of two ways
    /// that cost the same, the way behind.
    fn behind(stations: [Place; 2]) -> bool {
        with_world(|w| {
            let r = &mut w.railway;
            let targets = stations.map(|s| r.station_index(s).unwrap());
            r.trains[0].train.nav = None;
            assert!(r.navigate(0, &targets));
            r.trains[0].train.nav.as_ref().unwrap().behind
        })
        .unwrap()
    }

    fn charged(pos: [i32; 3]) -> Option<u32> {
        with_world(|w| {
            w.railway
                .point_bound(here(pos))
                .then(|| w.railway.points[&here(pos)].cost.penalty)
        })
        .unwrap()
    }

    /// A pick in a block entity's data at `pos`: the x track at `track`, looking east.
    fn pick(pos: [i32; 3], track: [i32; 3]) -> Compound {
        Compound::from([
            (
                "TargetTrack".into(),
                Tag::IntArray(vec![
                    track[0] - pos[0],
                    track[1] - pos[1],
                    track[2] - pos[2],
                ]),
            ),
            ("TargetDirection".into(), Tag::Byte(0)),
        ])
    }

    #[test]
    fn registration_refuses_what_cannot_be_an_edge_point() {
        isolated_assembly(
            "glue::trains::points::tests::registration_refuses_what_cannot_be_an_edge_point",
            || {
                let (s, world) = server();
                let kind = *KIND.get().unwrap();
                let answers = REGISTERED.lock().unwrap().clone();
                let answer =
                    |name: &str| answers.iter().find(|(n, _)| *n == name).unwrap().1.clone();
                assert_eq!(answer("anchor"), Ok(()));
                // A second block of the type: the part is not attached again.
                assert_eq!(answer("toll"), Ok(()));
                assert_eq!([answer("processor"), answer("spout")], [Ok(()), Ok(())]);
                assert!(has_type(&kind));
                assert_eq!(
                    answer("again"),
                    Err(RegisterError::Duplicate {
                        id: "mymod:penalty_anchor".into()
                    })
                );
                assert_eq!(
                    answer("unnamespaced"),
                    Err(RegisterError::InvalidId {
                        id: "penalty_anchor".into()
                    })
                );
                for (name, id) in [
                    ("create", "create:track_observer"),
                    ("minecraft", "minecraft:rail"),
                ] {
                    assert_eq!(
                        answer(name),
                        Err(RegisterError::ReservedNamespace { id: id.into() })
                    );
                }
                assert_eq!(
                    answer("forwarder"),
                    Err(RegisterError::InvalidBlock {
                        id: "test:cross".into()
                    })
                );
                assert!(is_registered_id("mymod:penalty_anchor") && is_registered_id("mymod:toll"));
                for (name, refused) in OTHERS.lock().unwrap().iter() {
                    assert!(refused, "{name} took an edge point block or its type");
                }
                // The first callback stands.
                let state = s.state(ANCHOR_LOW);
                let f = point_fn("mymod:penalty_anchor").unwrap();
                let empty = Compound::new();
                let q = PointQuery::new(state, &[("cost", "low")], &empty);
                assert_eq!(f(&q), Some(PointSpec::new(100, false)));
                drop(world);
            },
        );
    }

    #[test]
    fn a_placed_point_binds_beside_its_track_and_steers_route_searches() {
        isolated_assembly(
            "glue::trains::points::tests::a_placed_point_binds_beside_its_track_and_steers_route_searches",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    let stations = line();
                    // No point: the two ways cost the same, so the way behind.
                    assert!(behind(stations));
                    // An anchor beside the track behind the train: off the graph until it is
                    // built again, then on it, and the way behind costs 100.
                    let p = [-30, 64, 1];
                    set(&mut s, p, ANCHOR_LOW, Some(Compound::new()));
                    assert_eq!(bound(level, p), Some(false));
                    ready();
                    assert_eq!(bound(level, p), Some(true));
                    assert_eq!(charged(p), Some(100));
                    assert!(!behind(stations));
                    // A directional toll south of the track ahead charges only the trains
                    // running east, which have it on their right: 700 ahead, 100 behind.
                    set(&mut s, [10, 64, 1], TOLL, Some(Compound::new()));
                    ready();
                    assert_eq!(bound(level, [10, 64, 1]), Some(true));
                    assert!(behind(stations), "700 ahead, 100 behind");
                    // One north of the track charges only westbound trains: the way ahead is
                    // free again, so the way ahead wins.
                    set(&mut s, [10, 64, 1], STONE, None);
                    set(&mut s, [12, 64, -1], TOLL, Some(Compound::new()));
                    ready();
                    assert_eq!(bound(level, [10, 64, 1]), Some(false));
                    assert_eq!(bound(level, [12, 64, -1]), Some(true));
                    assert!(!behind(stations), "700 ahead does not charge eastbound");
                    // Its state's new cost changes the bound point in place: no rebuild.
                    let before = asked();
                    set(&mut s, p, ANCHOR_HIGH, Some(Compound::new()));
                    assert_eq!(asked(), before + 1);
                    assert_eq!(charged(p), Some(5000));
                    assert_eq!(with_world(|w| w.ensure_railway()), Some(false));
                    assert!(!behind(stations), "5000 behind, ahead free");
                    // Route searches never ask the callback.
                    let before = asked();
                    for _ in 0..3 {
                        behind(stations);
                    }
                    let mut lv = s.level();
                    for _ in 0..5 {
                        super::super::railway::tick_trains(&mut lv);
                    }
                    assert_eq!(asked(), before);
                    // A block that is no edge point is never one.
                    assert_eq!(bound(level, [0, 64, 5]), Some(false));
                });
            },
        );
    }

    #[test]
    fn a_point_leaves_no_cost_behind() {
        isolated_assembly(
            "glue::trains::points::tests::a_point_leaves_no_cost_behind",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    let stations = line();
                    let p = [-30, 64, 1];
                    set(&mut s, p, ANCHOR_HIGH, Some(Compound::new()));
                    ready();
                    assert!(!behind(stations));
                    // Its state now answers `None`: off at once, no point kept.
                    set(&mut s, p, ANCHOR_OFF, Some(Compound::new()));
                    assert_eq!(bound(level, p), Some(false));
                    assert!(with_world(|w| !w.railway.points.contains_key(&here(p))).unwrap());
                    ready();
                    assert!(behind(stations));
                    // Back, then broken: no point, no cost, no pick kept.
                    set(&mut s, p, ANCHOR_HIGH, Some(Compound::new()));
                    ready();
                    assert_eq!(bound(level, p), Some(true));
                    set(&mut s, p, STONE, None);
                    assert_eq!(bound(level, p), Some(false));
                    assert!(
                        with_world(|w| !w.railway.points.contains_key(&here(p))
                            && !w.railway.targets.contains_key(&here(p)))
                        .unwrap()
                    );
                    ready();
                    assert!(behind(stations));
                    assert!(with_world(|w| w.railway.net.observers.is_empty()).unwrap());
                    // Replaced by the other edge point block: the anchor's cost goes, the toll's
                    // comes (one way: south of the track, the trains running east).
                    set(&mut s, p, ANCHOR_HIGH, Some(Compound::new()));
                    ready();
                    set(&mut s, p, TOLL, Some(Compound::new()));
                    ready();
                    assert_eq!(charged(p), Some(700));
                    assert!(
                        behind(stations),
                        "the anchor's cost is gone; the toll is one way"
                    );
                    // Its track gone: on no track, no cost. Back: bound again.
                    with_world(|w| w.railway.remove(here([-30, 64, 0])));
                    ready();
                    assert_eq!(bound(level, p), Some(false));
                    assert!(with_world(|w| w.railway.points.contains_key(&here(p))).unwrap());
                    with_world(|w| w.railway.set_track(here([-30, 64, 0]), TrackShape::Xo));
                    ready();
                    assert_eq!(bound(level, p), Some(true));
                    assert_eq!(charged(p), Some(700));
                });
            },
        );
    }

    /// The railway as saved, read back into a fresh one (a restart), with `rename` changing the
    /// saved name of each edge point block (an addon removed).
    fn restart(rename: impl Fn(&str) -> String) {
        let mut saved = with_world(|w| super::super::saved::structure_to_nbt(w)).unwrap();
        if let Some(Tag::List(names)) = saved.get_mut(&"PointBlocks".into()) {
            for n in names.iter_mut() {
                if let Tag::String(id) = n {
                    *n = Tag::String(rename(&id.to_string_lossy()).as_str().into());
                }
            }
        }
        let levels = super::super::saved::structure_levels(&saved);
        with_world(|w| {
            w.railway = Railway::default();
            super::super::saved::structure_from_nbt(w, &levels, &saved);
        });
    }

    #[test]
    fn an_unloaded_or_reloaded_point_keeps_its_place_and_cost() {
        isolated_assembly(
            "glue::trains::points::tests::an_unloaded_or_reloaded_point_keeps_its_place_and_cost",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    let stations = line();
                    // Picked on the track at x -30 from two blocks south of it (column -2, 0).
                    let p = [-30, 64, 3];
                    let data = pick(p, [-30, 64, 0]);
                    let target = data_target(p, &data).unwrap();
                    load(&mut s, p, ANCHOR_LOW, data.clone());
                    ready();
                    assert_eq!(bound(level, p), Some(true));
                    assert!(!behind(stations));
                    // Its column unloads: as Create's edge points, it stays on the graph with its
                    // pick and cost, through a graph built again too.
                    crate::glue::trains::Trains.chunk_unload(0, [-2, 0]);
                    with_world(|w| w.railway.remove(here([39, 64, 0])));
                    ready();
                    assert_eq!(bound(level, p), Some(true));
                    assert!(
                        with_world(|w| w.railway.net.bound.get(&here(p)) == Some(&target)).unwrap()
                    );
                    assert_eq!(charged(p), Some(100));
                    assert!(!behind(stations));
                    // A restart with its column still unloaded: read back from the save, bound on
                    // its pick with its cost, though no block entity loaded.
                    let before = asked();
                    restart(str::to_owned);
                    let stations = line();
                    assert_eq!(bound(level, p), Some(true));
                    assert_eq!(charged(p), Some(100));
                    assert!(
                        with_world(|w| w.railway.net.bound.get(&here(p)) == Some(&target)).unwrap()
                    );
                    assert!(!behind(stations));
                    assert_eq!(asked(), before, "the save, not the callback");
                    // Its block entity loads: what its data says now corrects the saved point.
                    let mut dearer = pick(p, [-31, 64, 0]);
                    dearer.insert("Penalty".into(), Tag::Int(900));
                    load(&mut s, p, ANCHOR_LOW, dearer.clone());
                    ready();
                    assert_eq!(charged(p), Some(900));
                    assert!(
                        with_world(|w| w.railway.net.bound.get(&here(p))
                            == data_target(p, &dearer).as_ref())
                        .unwrap()
                    );
                    // Read back by a server without the addon: the row is left out, so nothing
                    // binds or costs (its pick row comes back, unused).
                    restart(|_| "othermod:gone".into());
                    let stations = line();
                    assert!(with_world(|w| w.railway.points.is_empty()).unwrap());
                    assert!(with_world(|w| w.railway.targets.contains_key(&here(p))).unwrap());
                    assert_eq!(bound(level, p), Some(false));
                    assert!(with_world(|w| w.railway.net.observers.is_empty()).unwrap());
                    assert!(behind(stations));
                    // The addon back: its block entity loads, and the point binds on its pick
                    // with its cost.
                    load(&mut s, p, ANCHOR_LOW, data);
                    ready();
                    assert_eq!(bound(level, p), Some(true));
                    assert!(
                        with_world(|w| w.railway.net.bound.get(&here(p)) == Some(&target)).unwrap()
                    );
                    assert_eq!(charged(p), Some(100));
                    assert!(!behind(stations));
                });
            },
        );
    }

    #[test]
    fn points_are_saved_by_block_cost_and_place_and_mark_the_railway_unsaved() {
        isolated_assembly(
            "glue::trains::points::tests::points_are_saved_by_block_cost_and_place_and_mark_the_railway_unsaved",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    use super::super::railway_data::take_unsaved;
                    crate::glue::trains::mark_railway_loaded();
                    line();
                    take_unsaved();
                    // Placed, changed in place, the same again, then gone: each change is saved.
                    let (a, b) = ([-30, 64, 1], [10, 64, 1]);
                    set(&mut s, a, ANCHOR_LOW, Some(Compound::new()));
                    assert!(take_unsaved());
                    ready();
                    take_unsaved();
                    set(&mut s, a, ANCHOR_HIGH, Some(Compound::new()));
                    assert!(take_unsaved(), "a new cost");
                    set(&mut s, a, ANCHOR_HIGH, Some(Compound::new()));
                    assert!(!take_unsaved(), "the same answer");
                    load(&mut s, a, ANCHOR_HIGH, Compound::new());
                    assert!(!take_unsaved(), "loaded as saved");
                    s.entity_data
                        .insert(a, Compound::from([("Penalty".into(), Tag::Int(77))]));
                    assert_eq!(refresh(&s, s.fake.level.level(), a), Ok(()));
                    assert!(take_unsaved(), "refreshed");
                    set(&mut s, b, TOLL, Some(Compound::new()));
                    ready();
                    set(&mut s, b, STONE, None);
                    assert!(take_unsaved(), "removed");
                    set(&mut s, b, TOLL, Some(Compound::new()));
                    ready();
                    // One row each, its block named once.
                    let saved = with_world(|w| super::super::saved::structure_to_nbt(w)).unwrap();
                    let names = Tag::List(vec![
                        Tag::String("mymod:penalty_anchor".into()),
                        Tag::String("mymod:toll".into()),
                    ]);
                    assert_eq!(saved.get(&"PointBlocks".into()), Some(&names));
                    let Some(Tag::IntArray(rows)) = saved.get(&"Points".into()) else {
                        panic!("no points saved");
                    };
                    assert_eq!(
                        rows[..],
                        [0, -30, 64, 1, 0, 77, 0, 1, 0, 10, 64, 1, 1, 700, 1, 1]
                    );
                    // Read back: the same points, costs and blocks, and saved alike again.
                    take_unsaved();
                    restart(str::to_owned);
                    assert!(!take_unsaved(), "read as saved");
                    let back = with_world(|w| w.railway.points.clone()).unwrap();
                    assert_eq!(back.len(), 2);
                    assert_eq!(back[&here(a)].block, "mymod:penalty_anchor");
                    assert_eq!(
                        back[&here(b)].cost,
                        PointPenalty {
                            penalty: 700,
                            directional: true
                        }
                    );
                    let again = with_world(|w| super::super::saved::structure_to_nbt(w)).unwrap();
                    assert_eq!(again.get(&"Points".into()), saved.get(&"Points".into()));
                    // Only the toll's addon removed: the anchor's row stays.
                    restart(|id| {
                        if id == "mymod:toll" {
                            "othermod:toll".into()
                        } else {
                            id.into()
                        }
                    });
                    let back = with_world(|w| w.railway.points.clone()).unwrap();
                    assert_eq!(back.keys().copied().collect::<Vec<_>>(), [here(a)]);
                    // And is gone for good: its block may go before its addon is back.
                    assert!(take_unsaved(), "saved without the toll");
                    // A railway with no points saves none.
                    with_world(|w| w.railway = Railway::default());
                    let none = with_world(|w| super::super::saved::structure_to_nbt(w)).unwrap();
                    assert!(none.get(&"Points".into()).is_none());
                    assert!(none.get(&"PointBlocks".into()).is_none());
                });
            },
        );
    }

    #[test]
    fn a_point_bound_first_keeps_its_place_from_a_later_one_and_over_a_restart() {
        isolated_assembly(
            "glue::trains::points::tests::a_point_bound_first_keeps_its_place_from_a_later_one_and_over_a_restart",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    let stations = line();
                    // A beside the track at x -29; B, placed later two blocks south of x -31,
                    // picks the same place (and sorts first by place).
                    let (a, b) = ([-29, 64, 1], [-31, 64, 3]);
                    set(&mut s, a, ANCHOR_LOW, Some(Compound::new()));
                    ready();
                    assert_eq!(bound(level, a), Some(true));
                    load(&mut s, b, TOLL, pick(b, [-29, 64, 0]));
                    ready();
                    assert_eq!(bound(level, a), Some(true), "the first stays");
                    assert_eq!(bound(level, b), Some(false));
                    assert!(!behind(stations), "A's 100 behind");
                    // So it does over a restart, its block entity not loaded or loaded.
                    restart(str::to_owned);
                    line();
                    assert_eq!(bound(level, a), Some(true));
                    assert_eq!(bound(level, b), Some(false));
                    load(&mut s, b, TOLL, pick(b, [-29, 64, 0]));
                    load(&mut s, a, ANCHOR_LOW, Compound::new());
                    ready();
                    assert_eq!(bound(level, a), Some(true));
                    assert_eq!(bound(level, b), Some(false));
                    // A gone: B takes the place.
                    set(&mut s, a, STONE, None);
                    ready();
                    assert_eq!(bound(level, b), Some(true));
                });
            },
        );
    }

    #[test]
    fn the_train_over_a_point_is_named_and_known_at_once_after_a_restart() {
        isolated_assembly(
            "glue::trains::points::tests::the_train_over_a_point_is_named_and_known_at_once_after_a_restart",
            || {
                use super::super::railway_data;
                use crate::api::trains::{points::train_over, trains};
                let (mut s, world) = TestServer::with_extra_states(&[], &STATES, |r| {
                    setup(r);
                    railway_data::register(r);
                });
                with_test_world(world, || {
                    let level = s.fake.level.level();
                    // Under the train, and far from it.
                    let (under, away) = ([-20, 64, 1], [20, 64, 1]);
                    assert_eq!(train_over(level, under), None, "not read yet");
                    assert!(railway_data::open(&mut s.level()));
                    line();
                    for p in [under, away] {
                        set(&mut s, p, ANCHOR_LOW, Some(Compound::new()));
                    }
                    super::super::railway::tick_trains(&mut s.level());
                    let key = trains().map(|t| t[0].key);
                    assert!(key.is_some());
                    assert_eq!(train_over(level, under), key);
                    assert_eq!(train_over(level, away), None);
                    assert_eq!(train_over(level, [-20, 64, 0]), None, "the track itself");
                    railway_data::mark_unsaved();
                    assert!(railway_data::flush(&mut s.level()));
                    with_world(|w| w.railway = Railway::default());
                    railway_data::forget();
                    assert_eq!(train_over(level, under), None, "not read yet");
                    assert!(railway_data::open(&mut s.level()));
                    // Before the railway's first tick, and through it.
                    assert_eq!(train_over(level, under), key);
                    super::super::railway::tick_trains(&mut s.level());
                    assert_eq!(train_over(level, under), key);
                    assert_eq!(train_over(level, away), None);
                });
            },
        );
    }

    #[test]
    fn a_point_on_a_line_without_trains_or_signals_binds_at_the_next_railway_tick() {
        isolated_assembly(
            "glue::trains::points::tests::a_point_on_a_line_without_trains_or_signals_binds_at_the_next_railway_tick",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    with_world(|w| {
                        for x in -40..=40 {
                            w.railway.set_track(here([x, 64, 0]), TrackShape::Xo);
                        }
                    });
                    let mut lv = s.level();
                    super::super::railway::tick_trains(&mut lv);
                    super::super::railway::tick_trains(&mut lv);
                    assert_eq!(with_world(|w| w.railway_idle()), Some(true));
                    let p = [5, 64, 1];
                    set(&mut s, p, ANCHOR_LOW, Some(Compound::new()));
                    assert_eq!(bound(level, p), Some(false));
                    // No refresh: the railway's next tick builds the graph for it.
                    super::super::railway::tick_trains(&mut s.level());
                    assert_eq!(bound(level, p), Some(true));
                    assert_eq!(charged(p), Some(100));
                });
            },
        );
    }

    #[test]
    fn the_callback_reads_the_state_s_properties_by_name() {
        isolated_assembly(
            "glue::trains::points::tests::the_callback_reads_the_state_s_properties_by_name",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    line();
                    let p = [-30, 64, 1];
                    set(&mut s, p, SWITCH_ON, Some(Compound::new()));
                    ready();
                    assert_eq!(charged(p), Some(300));
                    // Off: free, but still on the track, changed in place.
                    set(&mut s, p, SWITCH_OFF, Some(Compound::new()));
                    assert_eq!(charged(p), Some(0));
                    assert_eq!(bound(level, p), Some(true));
                    assert_eq!(with_world(|w| w.ensure_railway()), Some(false));
                    let switched = SWITCHED.lock().unwrap().clone();
                    assert_eq!(
                        switched,
                        [(Some("true".into()), None), (Some("false".into()), None)]
                    );
                    // The query on its own: a boolean property as the state names it, none for
                    // a property the state lacks.
                    let data = Compound::new();
                    let props = [("enabled", "true"), ("cost", "low")];
                    let q = PointQuery::new(s.state(SWITCH_ON), &props, &data);
                    assert_eq!(q.property("enabled"), Some("true"));
                    assert_eq!(q.property("cost"), Some("low"));
                    assert_eq!(q.property("facing"), None);
                    assert_eq!(q.property(""), None);
                });
            },
        );
    }

    #[test]
    fn refresh_asks_again_and_says_why_it_could_not() {
        isolated_assembly(
            "glue::trains::points::tests::refresh_asks_again_and_says_why_it_could_not",
            || {
                let (mut s, world) = server();
                let level = s.fake.level.level();
                with_test_world(world, || {
                    let p = [-30, 64, 1];
                    // Before the railway is read.
                    assert_eq!(bound(level, p), None);
                    s.with_entity(p, ANCHOR_LOW, *KIND.get().unwrap(), Compound::new());
                    assert_eq!(refresh(&s, level, p), Err(RefreshError::Unavailable));
                    crate::glue::trains::mark_railway_loaded();
                    let stations = line();
                    // Not an edge point block.
                    s.place([0, 64, 5], STONE);
                    assert_eq!(
                        refresh(&s, level, [0, 64, 5]),
                        Err(RefreshError::NotRegistered)
                    );
                    // A new point binds before refresh returns.
                    assert_eq!(refresh(&s, level, p), Ok(()));
                    assert_eq!(bound(level, p), Some(true));
                    assert_eq!(charged(p), Some(100));
                    // A new cost in its data: asked with its state and data, changed in place;
                    // the train on its way keeps its path until it looks again.
                    assert!(!behind(stations));
                    let nav = with_world(|w| w.railway.trains[0].train.nav.clone()).unwrap();
                    s.entity_data
                        .insert(p, Compound::from([("Penalty".into(), Tag::Int(900))]));
                    assert_eq!(refresh(&s, level, p), Ok(()));
                    let (cost, data) = ASKED.lock().unwrap().last().cloned().unwrap();
                    assert_eq!(cost.as_deref(), Some("low"));
                    assert_eq!(data.get(&"Penalty".into()), Some(&Tag::Int(900)));
                    assert_eq!(charged(p), Some(900));
                    assert_eq!(
                        with_world(|w| w.railway.trains[0].train.nav.clone()).unwrap(),
                        nav
                    );
                    assert_eq!(with_world(|w| w.ensure_railway()), Some(false));
                    // A new pick binds there before refresh returns.
                    let picked = pick(p, [-31, 64, 0]);
                    s.entity_data.insert(p, picked.clone());
                    assert_eq!(refresh(&s, level, p), Ok(()));
                    assert!(
                        with_world(|w| w.railway.net.bound.get(&here(p))
                            == data_target(p, &picked).as_ref())
                        .unwrap()
                    );
                    // On no track: kept, but not bound.
                    let lost = [0, 64, 10];
                    s.with_entity(lost, ANCHOR_LOW, *KIND.get().unwrap(), Compound::new());
                    assert_eq!(refresh(&s, level, lost), Err(RefreshError::InvalidTarget));
                    assert_eq!(bound(level, lost), Some(false));
                    assert!(with_world(|w| w.railway.points.contains_key(&here(lost))).unwrap());
                    // Where a station stands (the same place on the track): refused.
                    let beside = [35, 64, -1];
                    s.with_entity(beside, ANCHOR_LOW, *KIND.get().unwrap(), Compound::new());
                    assert_eq!(refresh(&s, level, beside), Err(RefreshError::InvalidTarget));
                    // While Create holds the world: unavailable, and nothing asked.
                    let before = asked();
                    let held = with_world(|_| refresh(&s, level, p)).unwrap();
                    assert_eq!(held, Err(RefreshError::Unavailable));
                    assert_eq!(with_world(|_| bound(level, p)).unwrap(), None);
                    assert_eq!(asked(), before);
                    // Its state no point now: taken off.
                    s.place(p, ANCHOR_OFF);
                    assert_eq!(refresh(&s, level, p), Ok(()));
                    assert_eq!(bound(level, p), Some(false));
                    assert!(with_world(|w| !w.railway.points.contains_key(&here(p))).unwrap());
                });
                // No world open.
                assert_eq!(
                    refresh(&s, level, [-30, 64, 1]),
                    Err(RefreshError::Unavailable)
                );
                assert_eq!(bound(level, [-30, 64, 1]), None);
            },
        );
    }

    #[test]
    fn a_panicking_callback_takes_its_points_off_the_track() {
        isolated_assembly(
            "glue::trains::points::tests::a_panicking_callback_takes_its_points_off_the_track",
            || {
                fn bad(q: &PointQuery<'_>) -> Option<PointSpec> {
                    assert_eq!(q.property("cost"), Some("low"), "boom");
                    Some(PointSpec::new(100, false))
                }
                let (mut s, world) = TestServer::with_extra_states(&[], &STATES, |r| {
                    for block in ["mymod:penalty_anchor", "mymod:toll", "mymod:switch_point"] {
                        r.block_key(block);
                    }
                    let kind = r
                        .block_entity_type("mymod:penalty_anchor")
                        .blocks(&["mymod:penalty_anchor", "mymod:toll"])
                        .build();
                    let _ = KIND.set(kind);
                    register(r, "mymod:penalty_anchor", &kind, bad).unwrap();
                    register(r, "mymod:toll", &kind, toll).unwrap();
                });
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    let level = s.fake.level.level();
                    let stations = line();
                    let (p, other) = ([-30, 64, 1], [10, 64, 1]);
                    set(&mut s, p, ANCHOR_LOW, Some(Compound::new()));
                    set(&mut s, other, TOLL, Some(Compound::new()));
                    ready();
                    assert_eq!(charged(p), Some(100));
                    set(&mut s, p, ANCHOR_HIGH, Some(Compound::new()));
                    ready();
                    assert_eq!(bound(level, p), Some(false));
                    assert_eq!(bound(level, other), Some(true));
                    assert!(behind(stations), "only the toll ahead still costs");
                    // Not registered any more, also for a state it would have answered.
                    set(&mut s, p, ANCHOR_LOW, Some(Compound::new()));
                    assert_eq!(refresh(&s, level, p), Err(RefreshError::NotRegistered));
                    assert_eq!(bound(level, p), Some(false));
                });
            },
        );
    }

    #[test]
    fn a_dropped_points_block_still_takes_its_point_with_it() {
        isolated_assembly(
            "glue::trains::points::tests::a_dropped_points_block_still_takes_its_point_with_it",
            || {
                let (mut s, world) = server();
                with_test_world(world, || {
                    crate::glue::trains::mark_railway_loaded();
                    line();
                    let p = [-30, 64, 1];
                    set(&mut s, p, ANCHOR_LOW, Some(Compound::new()));
                    ready();
                    assert_eq!(charged(p), Some(100));
                    // Another block of its registration panics: this one's last answer stands.
                    Role::EdgePoint.call("mymod:penalty_anchor", "point", || panic!("boom"));
                    assert_eq!(charged(p), Some(100));
                    set(&mut s, p, STONE, None);
                    assert!(with_world(|w| w.railway.points.is_empty()).unwrap());
                });
            },
        );
    }
}
