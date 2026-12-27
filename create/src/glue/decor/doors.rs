//! The sliding doors' block entity (`SlidingDoorBlockEntity`) as its clients draw it
//! (`SlidingDoorRenderer`): while a door is not `visible` its block draws nothing (its
//! blockstate has no hidden cases) and the lower half's block entity draws both halves slid
//! aside, or a folding door's two leaves folded, as far as its panel has got. The panel's
//! animation is each client's own (`LerpedFloat.linear`, 0.15 a tick); the server's (`blocks`)
//! only decides when the door shows its block again. A door riding a moving structure is drawn
//! this way always, closed too (`Contraption.capture` hides its block for the whole ride).

use super::super::states;
use crate::platform::{
    BlockEntityDrawContext, BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockKey,
    BlockPart, BlockState, ClientHost, HostBlockStates, LevelHost, Registrar,
    StateForPlacementEvent,
};
use create_engine::Block;
use create_engine::door::{
    Beside, FoldStep, clockwise, counter_clockwise, fold_pose, placed_hinge_right, slide_offset,
    survives,
};
use create_engine::kinetics::Dir;
use create_engine::place::horizontal_direction;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The sliding doors' block entity type.
pub const TYPE: &str = "create:sliding_door";

/// The doors, and the folding ones' leaves (`AllPartialModels.FOLDING_DOORS`: left, right).
const DOORS: [(&str, Option<[&str; 2]>); 5] = [
    (
        "create:andesite_door",
        Some([
            "create:part_andesite_door_fold_left",
            "create:part_andesite_door_fold_right",
        ]),
    ),
    ("create:brass_door", None),
    (
        "create:copper_door",
        Some([
            "create:part_copper_door_fold_left",
            "create:part_copper_door_fold_right",
        ]),
    ),
    ("create:train_door", None),
    ("create:framed_glass_door", None),
];

/// Each door's block key and its leaves' keys, once registered.
static KEYS: OnceLock<Vec<(BlockKey, Option<[BlockKey; 2]>)>> = OnceLock::new();

pub(super) fn register(r: &mut dyn Registrar) {
    let keys = DOORS
        .iter()
        .map(|(door, leaves)| {
            (
                r.block_key(door),
                leaves.map(|[l, rt]| [r.block_key(l), r.block_key(rt)]),
            )
        })
        .collect();
    for (door, _) in DOORS {
        if let Some(block) = door.strip_prefix("create:").and_then(Block::from_name) {
            states::block_part(r, block, DoorSupport);
        }
    }
    let _ = KEYS.set(keys);
    let blocks: Vec<&str> = DOORS.iter().map(|(d, _)| *d).collect();
    let kind = r.block_entity_type(TYPE).blocks(&blocks).build();
    super::super::entity_data::attach(r, &kind);
    if let Err(e) = r.block_entity_part(&kind, DoorEntity) {
        crate::create_log!("[create] the sliding door block entity's part was refused: {e:?}");
    }
}

/// A client's view of one door's panel: where it was at `since` (game time with the partial
/// tick) and where it is heading.
#[derive(Clone, Copy)]
struct Panel {
    from: f32,
    since: f64,
    target: f32,
    /// Whether it came to rest since.
    settled: bool,
}

impl Panel {
    /// `LerpedFloat.getValue` of a linear chase at 0.15 a tick.
    fn value(&self, now: f64) -> f32 {
        let moved = ((now - self.since).max(0.0) * 0.15) as f32;
        if self.target > self.from {
            (self.from + moved).min(self.target)
        } else {
            (self.from - moved).max(self.target)
        }
    }
}

std::thread_local! {
    static PANELS: RefCell<HashMap<[i32; 3], Panel>> = RefCell::new(HashMap::new());
}

/// `SlidingDoorBlock.canSurvive` (its template's lower half needs a sturdy top below) and
/// `getStateForPlacement`.
struct DoorSupport;

#[crate::platform::sunrise_part]
impl BlockPart for DoorSupport {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        door_survives(level, event.state, [event.pos.x, event.pos.y, event.pos.z])
    }

    /// The template places a door beside a signal open and powered; Create's stands closed and
    /// opens once it is there (`blocks::door_placed`). Any other is placed by the template.
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        let c = event.context;
        let (yaw, _, _) = states::placement_view(c.source);
        let pos = [c.pos.x, c.pos.y, c.pos.z];
        placed_closed(level, event.state, horizontal_direction(yaw), pos, c.hit).map(Some)
    }
}

/// The state of a door placed at `pos` beside a signal, closed; none without a signal or without
/// room for the upper half (the template refuses).
fn placed_closed(
    level: &dyn LevelHost,
    state: BlockState,
    facing: Dir,
    pos: [i32; 3],
    hit: [f64; 3],
) -> Option<BlockState> {
    let above = [pos[0], pos[1].checked_add(1)?, pos[2]];
    let signal = |p| level.has_neighbor_signal(p) == Some(true);
    if !signal(pos) && !signal(above) {
        return None;
    }
    let facts = level.block_states();
    if above[1] >= level.min_y() + level.height()
        || !upper_half_fits(level, level.block_state(above)?)
    {
        return None;
    }
    let beside = |side: Dir| {
        let o = side.offset();
        let at = |p: [i32; 3]| level.block_state([p[0] + o[0], p[1], p[2] + o[2]]);
        let whole = |s| facts.collision_is_full_block(s) == Some(true);
        let text = at(pos).and_then(|s| level.state_string(s));
        Beside {
            whole: [pos, above].map(|p| at(p).is_some_and(whole)),
            door: text.is_some_and(|s| {
                let (_, props) = states::split(&s);
                props.iter().any(|(k, _)| *k == "hinge") && props.contains(&("half", "lower"))
            }),
        }
    };
    let right = placed_hinge_right(
        facing,
        beside(counter_clockwise(facing)),
        beside(clockwise(facing)),
        [hit[0] - f64::from(pos[0]), hit[2] - f64::from(pos[2])],
    );
    let facing = super::super::kinetics::dir_name(facing);
    let state = level.state_with_property(state, "facing", facing)?;
    level.state_with_property(state, "hinge", if right { "right" } else { "left" })
}

/// Whether a door's upper half may take the place of `above`: anything replaceable, and of snow a
/// single layer (`SnowLayerBlock.canBeReplaced`).
fn upper_half_fits(level: &dyn LevelHost, above: BlockState) -> bool {
    if level.block_states().replaceable(above) != Some(true) {
        return false;
    }
    level.state_string(above).is_some_and(|text| {
        let (name, props) = states::split(&text);
        name != "minecraft:snow" || props.contains(&("layers", "1"))
    })
}

/// Whether the half of a sliding door `state` stands at `pos`.
fn door_survives(level: &dyn LevelHost, state: BlockState, pos: [i32; 3]) -> Option<bool> {
    let (_, info) = states::level_info(level, state)?;
    let below = level.block_state([pos[0], pos[1] - 1, pos[2]]);
    let same = below.is_some_and(|s| s.block() == state.block());
    Some(survives(info.upper, same))
}

struct DoorEntity;

#[crate::platform::sunrise_part]
impl BlockPart for DoorEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for DoorEntity {
    /// `createRenderBoundingBox().inflate(1)`: the panel reaches into the next block.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        *event.bounds = [-1.0, -1.0, -1.0, 2.0, 3.0, 2.0];
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        if draw_panel(host, event, false) {
            event.draw.keep();
        }
    }
}

/// Whether `state` is one of the doors whose panel is drawn here.
pub(crate) fn is_drawn(state: BlockState) -> bool {
    parts_of(state).is_some()
}

fn parts_of(state: BlockState) -> Option<(BlockKey, Option<[BlockKey; 2]>)> {
    let keys = KEYS.get()?;
    keys.iter().find(|(k, _)| *k == state.block()).copied()
}

/// A door riding a moving structure: its panel as far as it has slid, also once closed. Whether
/// it is still on its way.
pub(super) fn draw_carried(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) -> bool {
    !draw_panel(host, event, true)
}

/// `SlidingDoorRenderer.renderSafe` for a door's lower half, unless its block draws itself
/// (`shouldRenderSpecial`; never when `carried`). Whether its panel has come to rest.
fn draw_panel(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>, carried: bool) -> bool {
    let facts = host.block_states();
    let prop = |k: &str| {
        event
            .state
            .property(&facts, k)
            .ok()
            .flatten()
            .map(str::to_owned)
    };
    let draw = &mut *event.draw;
    if prop("half").as_deref() != Some("lower") {
        return true;
    }
    let open = prop("open").as_deref() == Some("true");
    let visible = !carried && prop("visible").as_deref() != Some("false");
    let now = draw.game_time() as f64 + f64::from(draw.partial());
    let target = if open { 1.0 } else { 0.0 };
    let mut shut = false;
    let value = PANELS.with_borrow_mut(|panels| {
        let panel = panels.entry(event.pos).or_insert(Panel {
            from: target,
            since: now,
            target,
            settled: true,
        });
        if panel.target != target {
            *panel = Panel {
                from: panel.value(now),
                since: now,
                target,
                settled: false,
            };
        }
        let value = panel.value(now);
        shut = !open && value == target && !panel.settled;
        panel.settled = value == target;
        value
    });
    let settled = value == target;
    // `SlidingDoorMovementBehaviour.tick`; a standing one's is the server's.
    if shut && let Some(at) = event.riding.and_then(|r| r.centre) {
        let sound = crate::platform::SoundPlay::at(
            "minecraft:block.iron_door.close",
            crate::platform::SoundSource::Blocks,
            at,
        )
        .with_volume(0.125);
        host.play_local_sound(&sound, 0);
    }
    if visible {
        return settled;
    }
    let Some((key, leaves)) = parts_of(event.state) else {
        return settled;
    };
    let facing = prop("facing")
        .as_deref()
        .and_then(super::dir_named)
        .unwrap_or(Dir::North);
    let hinge = prop("hinge").unwrap_or_else(|| "left".into());
    let hinge_right = hinge == "right";
    match leaves {
        Some(leaves) => {
            for left in [true, false] {
                let (model_left, steps) = fold_pose(facing, hinge_right, left, value);
                draw.push();
                for step in steps {
                    match step {
                        FoldStep::Translate(by) => draw.translate(by),
                        FoldStep::TurnY { degrees, pivot } => {
                            draw.rotate_about([0.0, 1.0, 0.0], degrees, pivot)
                        }
                    }
                }
                let leaf = if model_left { leaves[0] } else { leaves[1] };
                crate::glue::states::draw_block(&mut *draw, leaf, &[("facing", "north")]);
                draw.pop();
            }
        }
        None => {
            let offset = slide_offset(facing, hinge_right, value);
            let facing = super::super::kinetics::dir_name(facing);
            for (half, y) in [("lower", 0.0), ("upper", 1.0 - 1.0 / 512.0)] {
                draw.push();
                draw.translate([offset[0], offset[1] + y, offset[2]]);
                draw_closed(draw, key, facing, half, &hinge);
                draw.pop();
            }
        }
    }
    settled
}

/// The doors drawn at `positions` (a structure's carried blocks) are no longer drawn.
pub(super) fn forget_drawn(positions: &[[i32; 3]]) {
    PANELS.with_borrow_mut(|p| p.retain(|k, _| !positions.contains(k)));
}

/// The door's block, closed and shown (`setValue(OPEN, false)`), as one half.
fn draw_closed(
    draw: &mut dyn BlockEntityDrawContext,
    key: BlockKey,
    facing: &str,
    half: &str,
    hinge: &str,
) {
    crate::glue::states::draw_block(
        &mut *draw,
        key,
        &[
            ("facing", facing),
            ("half", half),
            ("hinge", hinge),
            ("open", "false"),
            ("powered", "false"),
            ("visible", "true"),
        ],
    );
}

/// Forgets the panels when the client leaves its level.
pub(super) fn forget() {
    PANELS.with_borrow_mut(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{AIR, STONE, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn every_sliding_door_stands_over_air_on_its_own_lower_half() {
        isolated_assembly(
            "glue::decor::doors::tests::every_sliding_door_stands_over_air_on_its_own_lower_half",
            || {
                let mut extra = Vec::new();
                for (door, _) in DOORS {
                    let halves: &[(&str, &[&str])] = &[("half", &["upper", "lower"])];
                    extra.extend(states::tests::every_state(door, halves, &[]));
                }
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, register);
                with_test_world(world, || {
                    for (door, _) in DOORS {
                        let block = Block::from_name(&door["create:".len()..]).unwrap();
                        assert_eq!(states::recorded::<DoorSupport>(block).len(), 1, "{door}");
                        let lower = format!("{door}[half=lower]");
                        for (half, below, stands) in [
                            ("lower", AIR, true),
                            ("upper", lower.as_str(), true),
                            ("upper", AIR, false),
                        ] {
                            s.place([0, 63, 0], below);
                            let state = s.state(&format!("{door}[half={half}]"));
                            let answer = door_survives(&s.level_view(), state, [0, 64, 0]);
                            assert_eq!(answer, Some(stands), "{door} {half} on {below}");
                        }
                    }
                });
            },
        );
    }

    /// The template would place it open and powered, its block drawn; Create's opens as it ticks.
    #[test]
    fn every_sliding_door_placed_beside_a_signal_stands_closed() {
        const AT: [i32; 3] = [4, 64, 4];
        const HIT: [f64; 3] = [4.2, 64.0, 4.5];
        isolated_assembly(
            "glue::decor::doors::tests::every_sliding_door_placed_beside_a_signal_stands_closed",
            || {
                let mut extra = vec![
                    ("minecraft:snow[layers=1]", 0),
                    ("minecraft:snow[layers=2]", 1),
                ];
                for (door, _) in DOORS {
                    let props: &[(&str, &[&str])] = &[
                        ("facing", &["north", "south", "west", "east"]),
                        ("half", &["lower", "upper"]),
                        ("hinge", &["left", "right"]),
                        ("open", &["false", "true"]),
                        ("powered", &["false", "true"]),
                    ];
                    extra.extend(states::tests::every_state(door, props, &[]));
                }
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    register(r);
                    r.block_key("minecraft:snow");
                });
                with_test_world(world, || {
                    for (door, _) in DOORS {
                        let name = |facing: &str, hinge: &str| {
                            format!(
                                "{door}[facing={facing},half=lower,hinge={hinge},open=false,powered=false]"
                            )
                        };
                        let default = s.state(&name("north", "left"));
                        let place = |s: &TestServer, facing| {
                            let state = placed_closed(&s.level_view(), default, facing, AT, HIT)?;
                            (s as &dyn crate::platform::Host).block_state_string(state)
                        };
                        assert_eq!(place(&s, Dir::North), None, "{door}: the template's");
                        for signal in [AT, [4, 65, 4]] {
                            s.signals = [signal].into();
                            assert_eq!(place(&s, Dir::North), Some(name("north", "left")));
                            assert_eq!(place(&s, Dir::South), Some(name("south", "right")));
                        }
                        s.place([4, 65, 4], STONE);
                        assert_eq!(place(&s, Dir::North), None, "{door}: no room");
                        for (above, fits) in [
                            ("minecraft:snow[layers=2]", false),
                            ("minecraft:snow[layers=1]", true),
                        ] {
                            s.place([4, 65, 4], above);
                            assert_eq!(place(&s, Dir::North).is_some(), fits, "{door}: {above}");
                        }
                        s.place([4, 65, 4], AIR);
                        let top = [4, 319, 4];
                        s.signals = [top].into();
                        let state = placed_closed(&s.level_view(), default, Dir::North, top, HIT);
                        assert_eq!(state, None, "{door}: over the top of the level");
                        s.signals.clear();
                    }
                });
            },
        );
    }
}
