//! Chassis: what they hold on to, the ranges their clients are told, and the outline a player
//! holding the wrench sees of it (`ChassisRangeDisplay`).

use super::{axis_of, facts, flag, num, prop, sail_facing, state_name_props};
use crate::glue::outline::{Lines, cluster_faces};
use crate::glue::pipelines::Textured;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{
    BlockState, ClientHost, Compound, CrosshairTarget, Host, LevelRef, PrepareRenderBuffersEvent,
    SubmitCustomGeometryEvent, Tag,
};
use create_engine::chassis_display::{Display, Look, Selected, World};
use create_engine::contraption::{self, CHASSIS_RANGE, Chassis, Found, Joint};
use create_engine::kinetics::Dir;
use create_engine::movement_checks;
use std::cell::RefCell;
use std::collections::HashMap;

type Pos = [i32; 3];

/// A chassis' range in its block entity's data, for its clients (`range`, 8 without one).
pub(crate) const RANGE: &str = "create:chassis_range";

/// The chassis named `name` with `props`.
pub(super) fn chassis_of(
    name: &str,
    props: &[(String, String)],
    range: impl FnOnce() -> i32,
) -> Option<Chassis> {
    let joint = joint_of(name, props)?;
    let sides = || {
        Dir::ALL.into_iter().fold(0u8, |acc, d| {
            let side = contraption::radial_side(joint.axis, d);
            if side.is_some_and(|k| flag(props, k)) {
                acc | d.bit()
            } else {
                acc
            }
        })
    };
    Some(Chassis {
        secondary: joint.secondary,
        axis: joint.axis,
        sticky_top: !joint.radial && flag(props, "sticky_top"),
        sticky_bottom: !joint.radial && flag(props, "sticky_bottom"),
        range: range(),
        radial: joint.radial.then(sides),
    })
}

fn joint_of(name: &str, props: &[(String, String)]) -> Option<Joint> {
    let (radial, secondary) = match name {
        "create:linear_chassis" => (false, false),
        "create:secondary_linear_chassis" => (false, true),
        "create:radial_chassis" => (true, false),
        _ => return None,
    };
    Some(Joint {
        radial,
        secondary,
        axis: axis_of(prop(props, "axis")),
    })
}

fn joint_at(host: &dyn Host, level: LevelRef, pos: Pos) -> Option<Option<Joint>> {
    if !level.is_loaded(host, pos) {
        return None;
    }
    Some(level.block_state(host, pos).and_then(|s| joint(host, s)))
}

fn joint(host: &dyn Host, state: BlockState) -> Option<Joint> {
    let (name, props) = state_name_props(host, state)?;
    joint_of(&name, &props)
}

/// `ChassisBlockEntity.collectChassisGroup`, in a level of either side.
pub fn chassis_group(host: &dyn Host, level: LevelRef, pos: Pos) -> Vec<Pos> {
    // A group is thousands of cells of a few states: each state's text is read once.
    let read = RefCell::new(HashMap::new());
    contraption::chassis_group(pos, |p| {
        if !level.is_loaded(host, p) {
            return None;
        }
        Some(level.block_state(host, p).and_then(|s| {
            let mut read = read.borrow_mut();
            *read.entry(s).or_insert_with(|| joint(host, s))
        }))
    })
}

pub(crate) fn range_at(dim: usize, p: Pos) -> i32 {
    with_world(|w| w.dims[dim].chassis_range.get(&p).copied())
        .flatten()
        .unwrap_or(CHASSIS_RANGE)
}

/// `setValueSettings` on the chassis at `pos` (a board's pick or a clipboard's): the range it
/// gives, for the whole group with `ctrl`. The chassis' range after.
pub fn set_range(
    lv: &mut ServerLevel<'_>,
    pos: Pos,
    pick: create_engine::board::Settings,
    ctrl: bool,
) -> i32 {
    let dim = lv.dim;
    let now = range_at(dim, pos);
    let most = crate::glue::config::rules().max_chassis_range;
    let Some(range) = create_engine::board::chassis_value(pick, now, most, ctrl) else {
        return now;
    };
    let set = if ctrl {
        chassis_group(&*lv.host, lv.level, pos)
    } else {
        vec![pos]
    };
    with_world(|w| w.set_chassis_range(dim, &set, range));
    range
}

/// The chassis whose range was set, loaded or put down since the last tick tell their clients,
/// where that is not what their data says already.
pub(super) fn tell_clients(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let told = with_world(|w| std::mem::take(&mut w.dims[dim].chassis_told)).unwrap_or_default();
    for pos in told {
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            if joint_at(&*lv.host, lv.level, pos).flatten().is_some() {
                with_world(|w| w.dims[dim].chassis_told.push(pos));
            }
            continue;
        };
        let range = range_at(dim, pos);
        let data = entity.data(&*lv.host).unwrap_or_default();
        if range_of(&data) != range {
            let data = Compound::from([(RANGE.into(), Tag::Int(range))]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

fn range_of(data: &Compound) -> i32 {
    match data.get(&RANGE.into()) {
        Some(Tag::Int(r)) => *r,
        _ => CHASSIS_RANGE,
    }
}

// ---------------------------------------------------------------------------------------------
// The client

thread_local! {
    static DISPLAY: RefCell<Display> = RefCell::default();
    static SELECTED: RefCell<Selected> = RefCell::default();
    /// The chassis looked at, and the ranges its value boxes show (`boxes_of`), as of this tick.
    static BOXES: RefCell<Option<(Pos, HashMap<Pos, i32>)>> = const { RefCell::new(None) };
}

/// The chassis of the level this client shows.
struct Shown<'a> {
    host: &'a dyn ClientHost,
    level: LevelRef,
}

impl<'a> Shown<'a> {
    fn new(host: &'a dyn ClientHost) -> Option<Self> {
        let level = host.level(host.dimension())?;
        Some(Shown { host, level })
    }

    fn own_range(&self, pos: Pos) -> i32 {
        self.host
            .block_entity(self.level, pos)
            .and_then(|e| e.data(self.host))
            .map_or(CHASSIS_RANGE, |d| range_of(&d))
    }

    fn range(&self, pos: Pos) -> i32 {
        let own = self.own_range(pos);
        SELECTED.with_borrow(|s| s.shown(pos, own))
    }

    /// What `isMovementNecessary`, `isBrittle` and `isNotSupportive` say of the block at `pos`.
    fn found(&self, pos: Pos) -> Option<Found> {
        let host: &dyn Host = self.host;
        let state: BlockState = self.level.block_state(host, pos)?;
        let (name, props) = state_name_props(host, state)?;
        if super::is_passable_name(Some(&name)) {
            return None;
        }
        let facts = facts(host, self.level, pos, state, None);
        Some(Found {
            state: num(state),
            sail_facing: sail_facing(&name, &props),
            necessary: movement_checks::necessary(&name, &props, &facts),
            unsupportive: movement_checks::unsupportive(
                super::class_name(state, &name),
                &props,
                || facts.tags.brittle,
            ),
            ..Found::default()
        })
    }
}

impl World for Shown<'_> {
    fn present(&self, pos: Pos) -> bool {
        joint_at(self.host, self.level, pos).flatten().is_some()
    }

    fn group(&self, pos: Pos) -> Vec<Pos> {
        chassis_group(self.host, self.level, pos)
    }

    fn included(&self, pos: Pos) -> Vec<Pos> {
        let chassis = self
            .level
            .block_state(self.host, pos)
            .and_then(|s| state_name_props(self.host, s))
            .and_then(|(name, props)| chassis_of(&name, &props, || self.range(pos)));
        chassis.map_or_else(Vec::new, |c| {
            contraption::chassis_included(pos, c, None, &|p| self.found(p))
        })
    }
}

pub(super) fn client_tick(host: &dyn ClientHost) {
    let open = crate::glue::interaction::board_open();
    SELECTED.with_borrow_mut(|s| s.tick(open));
    let wrench = crate::glue::interaction::wrench_in_hand(host);
    BOXES.take();
    if !wrench && DISPLAY.with_borrow(Display::is_empty) {
        return;
    }
    let Some(world) = Shown::new(host) else {
        return;
    };
    let aimed = match host.crosshair_target() {
        Some(CrosshairTarget::Block { pos, .. }) => Some([pos.x, pos.y, pos.z]),
        _ => None,
    };
    let look = Look {
        wrench,
        ctrl: crate::glue::keys::ctrl(host),
        chassis: aimed.filter(|p| world.present(*p)),
    };
    DISPLAY.with_borrow_mut(|d| d.tick(&world, look));
    if let Some(pos) = look.chassis.filter(|_| wrench) {
        BOXES.set(Some((pos, boxes_of(&world, pos, look.ctrl))));
    }
}

pub(super) fn client_reset() {
    DISPLAY.take();
    SELECTED.take();
    BOXES.take();
}

/// `ChassisScrollValueBehaviour.newSettingHovered`: an open board's pick shows as the chassis'
/// range, or its whole group's with Ctrl held, and what it would hold is outlined.
pub(crate) fn setting_hovered(host: &dyn ClientHost, pos: Pos, value: i32) {
    let Some(world) = Shown::new(host) else {
        return;
    };
    let ctrl = crate::glue::keys::ctrl(host);
    let picked = if ctrl { world.group(pos) } else { vec![pos] };
    for p in picked {
        let own = world.own_range(p);
        SELECTED.with_borrow_mut(|s| s.pick(p, own, value.saturating_add(1)));
    }
    DISPLAY.with_borrow_mut(|d| d.display(&world, pos, ctrl));
}

/// `ScrollValueRenderer.tick` on a chassis with the wrench in hand: the chassis whose value boxes
/// show, the whole group with Ctrl held, and the range each shows.
fn boxes_of(world: &Shown<'_>, pos: Pos, ctrl: bool) -> HashMap<Pos, i32> {
    let shown = if ctrl { world.group(pos) } else { vec![pos] };
    shown.into_iter().map(|p| (p, world.range(p))).collect()
}

/// Draws with the value boxes on `side` of the chassis at `pos`, as the tick found them; not those
/// between two of the group.
pub(crate) fn with_boxes(pos: Pos, side: Dir, draw: impl FnMut((Pos, i32))) {
    BOXES.with_borrow(|b| {
        if let Some((_, shown)) = b.as_ref().filter(|(at, _)| *at == pos) {
            seen(shown, side).for_each(draw);
        }
    });
}

fn seen(shown: &HashMap<Pos, i32>, side: Dir) -> impl Iterator<Item = (Pos, i32)> {
    let o = side.offset();
    let covered = move |p: Pos| shown.contains_key(&[0, 1, 2].map(|i| p[i] + o[i]));
    let all = shown.iter().map(|(p, range)| (*p, *range));
    all.filter(move |(p, _)| !covered(*p))
}

/// `lineWidth(1 / 16f)`.
const LINE: f64 = 1.0 / 16.0;
const COLOR: u32 = 0xFF_FFFF;

pub(super) fn submit(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let partial = event.view.partial_tick;
    DISPLAY.with_borrow(|d| {
        for (c, alpha) in d.drawn(partial) {
            cluster_faces(host, event, c, Textured::HighlightCheckered, COLOR, alpha);
        }
    });
}

pub(super) fn prepare(event: &mut PrepareRenderBuffersEvent<'_>) {
    let mut lines = Lines::default();
    DISPLAY.with_borrow(|d| {
        for (c, alpha) in d.drawn(event.view.partial_tick) {
            lines.cluster(c, LINE, COLOR, alpha);
        }
    });
    lines.prepare(event);
}

#[cfg(test)]
mod tests {
    use super::super::{Contraptions, bearings};
    use super::*;
    use crate::glue::subsystem::Subsystem as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::Block;
    use create_engine::board::Settings;
    use create_engine::contraption::Transform;

    const CHASSIS: &str = "create:linear_chassis[axis=z,sticky_bottom=false,sticky_top=true]";
    const ROW: [Pos; 3] = [[0, 64, 0], [1, 64, 0], [2, 64, 0]];

    fn with_row(test: &str, run: impl FnOnce(&mut TestServer)) {
        isolated_assembly(
            &format!("glue::contraptions::chassis::tests::{test}"),
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(CHASSIS, 0)], |_| {});
                with_test_world(world, || {
                    for pos in ROW {
                        s.container(pos, CHASSIS, 0);
                        s.entity_data.insert(pos, Compound::new());
                    }
                    run(&mut s);
                });
            },
        );
    }

    fn told(s: &mut TestServer) -> [Option<i32>; 3] {
        tell_clients(&mut s.level());
        ROW.map(|p| match s.entity_data[&p].get(&RANGE.into()) {
            Some(Tag::Int(r)) => Some(*r),
            _ => None,
        })
    }

    #[test]
    fn numbers_between_two_chassis_are_not_drawn() {
        let group = HashMap::from(ROW.map(|p| (p, p[0])));
        let on = |side| {
            let mut v: Vec<_> = seen(&group, side).map(|(_, range)| range).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(on(Dir::East), [2]);
        assert_eq!(on(Dir::West), [0]);
        assert_eq!(on(Dir::Up), [0, 1, 2]);
    }

    #[test]
    fn a_pick_reaches_the_clients_of_one_chassis_or_of_its_group_with_ctrl() {
        with_row(
            "a_pick_reaches_the_clients_of_one_chassis_or_of_its_group_with_ctrl",
            |s| {
                assert_eq!(told(s), [None; 3]);
                let pick = |value| Settings { row: 0, value };
                assert_eq!(set_range(&mut s.level(), ROW[1], pick(10), false), 11);
                assert_eq!(told(s), [None, Some(11), None]);
                assert_eq!(set_range(&mut s.level(), ROW[0], pick(2), true), 3);
                assert_eq!(told(s), [Some(3); 3]);
                // Back on the default, the clients hear of it too.
                set_range(&mut s.level(), ROW[0], pick(CHASSIS_RANGE - 1), false);
                assert_eq!(told(s), [Some(CHASSIS_RANGE), Some(3), Some(3)]);
            },
        );
    }

    #[test]
    fn a_range_loaded_or_put_down_by_a_contraption_reaches_the_clients() {
        with_row(
            "a_range_loaded_or_put_down_by_a_contraption_reaches_the_clients",
            |s| {
                let saved = Tag::IntArray(vec![0, 64, 0, 5]);
                bearings::chunk_load(&mut s.level(), &Compound::from([("chassis".into(), saved)]));
                assert_eq!(told(s), [Some(5), None, None]);
                let carried = Compound::from([("ChassisRange".into(), Tag::Int(12))]);
                let block = Block::LinearChassis;
                let lv = &mut s.level();
                Contraptions.carry_in(lv, ROW[2], block, &carried, Transform::NONE);
                assert_eq!(told(s), [Some(5), None, Some(12)]);
                // A chassis whose block entity is not there yet is told once it is.
                let late = [3, 64, 0];
                s.place(late, CHASSIS);
                set_range(&mut s.level(), late, Settings { row: 0, value: 1 }, false);
                tell_clients(&mut s.level());
                s.container(late, CHASSIS, 0);
                s.entity_data.insert(late, Compound::new());
                tell_clients(&mut s.level());
                assert_eq!(range_of(&s.entity_data[&late]), 2);
            },
        );
    }

    /// `Contraption.addBlocksToWorld` loads the saved `ScrollValue` over the new block entity's.
    #[test]
    fn a_chassis_at_the_default_keeps_its_range_on_a_contraption() {
        with_row(
            "a_chassis_at_the_default_keeps_its_range_on_a_contraption",
            |s| {
                let mut carried = Compound::new();
                Contraptions.carry_out(&mut s.level(), ROW[0], Block::LinearChassis, &mut carried);
                for most in [40, 8] {
                    crate::glue::config::set_rules(create_engine::config::Server {
                        max_chassis_range: most,
                        ..Default::default()
                    });
                    // What `block_changed` gives the one put down.
                    with_world(|w| w.set_chassis_range(0, &[ROW[1]], most / 2));
                    let lv = &mut s.level();
                    Contraptions.carry_in(
                        lv,
                        ROW[1],
                        Block::LinearChassis,
                        &carried,
                        Transform::NONE,
                    );
                    assert_eq!(range_at(0, ROW[1]), CHASSIS_RANGE, "{most}");
                }
            },
        );
    }
}
