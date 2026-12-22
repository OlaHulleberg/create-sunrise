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
};
use create_engine::Block;
use create_engine::door::{FoldStep, fold_pose, slide_offset, survives};
use create_engine::kinetics::Dir;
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

/// `SlidingDoorBlock.canSurvive` (its template's lower half needs a sturdy top below).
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
    let value = PANELS.with_borrow_mut(|panels| {
        let panel = panels.entry(event.pos).or_insert(Panel {
            from: target,
            since: now,
            target,
        });
        if panel.target != target {
            *panel = Panel {
                from: panel.value(now),
                since: now,
                target,
            };
        }
        panel.value(now)
    });
    let settled = value == target;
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
    use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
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
}
