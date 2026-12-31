//! Bogeys as blocks: the block entity of one placed on a track (`StandardBogeyBlockEntity`), drawn
//! with its wheels and frame (`BogeyBlockEntityRenderer`), and the parts a carriage's bogeys share.

use super::super::contraptions::actor_draw::{Drawing, Parts};
use crate::platform::{
    BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockEntitySubmitEvent, BlockPart,
    ClientHost, Registrar,
};
use create_engine::Block;
use create_engine::kinetics::Axis;
use create_engine::trains::BogeySize;

/// Create's block entity type of a bogey.
pub const TYPE: &str = "create:bogey";

pub(super) fn register(r: &mut dyn Registrar) {
    let kind = r
        .block_entity_type(TYPE)
        .blocks(&["create:small_bogey", "create:large_bogey"])
        .build();
    super::bogeys::create_kind(kind);
    super::super::entity_data::attach(r, &kind);
    for block in ["create:small_bogey", "create:large_bogey"] {
        super::bogey_placed::attach(r, block);
    }
    if let Err(e) = r.block_entity_part(&kind, Bogey) {
        crate::create_log!("[create] the bogey block entity's part was refused: {e:?}");
    }
}

pub(in crate::glue) fn is_bogey(block: Block) -> bool {
    size(block).is_some()
}

/// `AbstractBogeyBlock.getSize`.
pub(super) fn size(block: Block) -> Option<BogeySize> {
    match block {
        Block::SmallBogey => Some(BogeySize::Small),
        Block::LargeBogey => Some(BogeySize::Large),
        _ => None,
    }
}

/// `AbstractBogeyBlockEntity.createRenderBoundingBox`.
pub(super) const BOUNDS: [f32; 6] = [-2.0, -2.0, -2.0, 3.0, 3.0, 3.0];

struct Bogey;

#[crate::platform::sunrise_part]
impl BlockPart for Bogey {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Bogey {
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        *event.bounds = BOUNDS;
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            // `BogeyBlockEntityVisual.collectCrumblingInstances`.
            event.draw.crumbling(true);
            draw(host, &mut event);
        }
        event.draw.keep();
    }
}

/// `BogeyBlockEntityRenderer.renderSafe`, in the world or riding a moving structure.
pub(super) fn draw(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    let Some((block, info)) = crate::glue::client_state(host, event.state) else {
        return;
    };
    if let (Some(size), Some(axis)) = (size(block), info.axis) {
        placed(&mut Drawing(&mut *event.draw), size, axis);
    }
}

/// A placed bogey's parts from its block's corner (`BogeyBlockEntityRenderer.renderSafe`,
/// `BogeyStyle.render`): turned to its track, its anchor on the track below, its wheels at rest.
fn placed(p: &mut dyn Parts, size: BogeySize, axis: Axis) {
    p.push();
    to_anchor(p, axis);
    parts(p, size, 0.0);
    p.pop();
}

/// From a placed bogey's corner to its anchor on the track below, turned to its track.
pub(super) fn to_anchor(p: &mut dyn Parts, axis: Axis) {
    p.translate([0.5; 3]);
    if axis == Axis::X {
        p.rotate_about([0.0, 1.0, 0.0], 90.0, [0.0; 3]);
    }
    p.translate([0.0, -1.5 - 1.0 / 128.0, 0.0]);
}

/// How far along its scrolling sprite a large bogey's belt is with its wheels turned `angle`
/// degrees: half of it, over and over (`BELT_RADIUS_IN_UV_SPACE`).
fn belt_scroll(angle: f32) -> f32 {
    (5.0 / 16.0 * angle.to_radians()).rem_euclid(1.0) * 0.5
}

/// `StandardBogeyRenderer` (`Small`, `Large`): a bogey's parts with its wheels turned `angle`
/// degrees, posed from its anchor (Create's partials' origin): the two shafts along it, then a
/// small bogey's frame and wheels a block before and behind, or a large one's two shafts across,
/// drive, belt, pistons sliding with the wheels, wheels a block up and pins going round on
/// them.
pub(super) fn parts(p: &mut dyn Parts, size: BogeySize, angle: f32) {
    const INSET: f32 = 1.0 - 1.0 / 512.0;
    const X: [f32; 3] = [1.0, 0.0, 0.0];
    const Z: [f32; 3] = [0.0, 0.0, 1.0];
    for i in [0.0, 1.0] {
        p.push();
        p.translate([-0.5, 0.25, -i]);
        p.rotate_about(Z, angle, [0.5; 3]);
        p.part("part_shaft", "south");
        p.pop();
    }
    match size {
        BogeySize::Small => {
            p.push();
            p.scale(INSET);
            p.part("part_bogey_frame", "up");
            p.pop();
            for side in [1.0, -1.0] {
                p.push();
                p.translate([0.0, 12.0 / 16.0, side]);
                p.rotate_about(X, angle, [0.0; 3]);
                p.part("part_bogey_wheel", "up");
                p.pop();
            }
        }
        BogeySize::Large => {
            for z in [0.5, -1.5] {
                p.push();
                p.translate([-0.5, 0.25, z]);
                p.rotate_about(X, angle, [0.5; 3]);
                p.part("part_shaft", "east");
                p.pop();
            }
            p.push();
            p.scale(INSET);
            p.part("part_bogey_drive", "up");
            p.scrolled(
                "part_bogey_drive_belt",
                &crate::glue::scrolled::BOGEY_BELT,
                [0.0, belt_scroll(angle)],
            );
            p.pop();
            p.push();
            p.translate([0.0, 0.0, 0.25 * angle.to_radians().sin()]);
            p.part("part_bogey_piston", "up");
            p.pop();
            p.push();
            p.translate([0.0, 1.0, 0.0]);
            p.rotate_about(X, angle, [0.0; 3]);
            p.part("part_bogey_drive_wheel", "up");
            p.translate([0.0, 0.25, 0.0]);
            p.rotate_about(X, -angle, [0.0; 3]);
            p.part("part_bogey_pin", "up");
            p.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::actor_draw::{Poses, quat_apply};
    use crate::glue::scrolled;

    fn at(size: BogeySize, axis: Axis) -> Poses {
        let mut p = Poses::default();
        placed(&mut p, size, axis);
        p
    }

    #[test]
    fn a_placed_small_bogey_s_wheels_stand_before_and_behind_along_its_track() {
        for (axis, along) in [(Axis::X, 0), (Axis::Z, 2)] {
            let p = at(BogeySize::Small, axis);
            let mut wheels: Vec<[f64; 3]> = p
                .out
                .iter()
                .filter(|(name, _, _)| name == "part_bogey_wheel")
                .map(|(_, _, pose)| pose.t)
                .collect();
            wheels.sort_by(|a, b| a[along].total_cmp(&b[along]));
            assert_eq!(wheels.len(), 2);
            for (w, side) in wheels.iter().zip([-1.0, 1.0]) {
                let mut want = [0.5, 0.5 - 1.5 - 1.0 / 128.0 + 0.75, 0.5];
                want[along] += side;
                for i in 0..3 {
                    assert!((w[i] - want[i]).abs() < 1e-6, "{axis:?}: {w:?} {want:?}");
                }
            }
            assert!(p.out.iter().any(|(name, _, _)| name == "part_bogey_frame"));
        }
    }

    #[test]
    fn a_large_bogey_s_belt_runs_with_its_wheels() {
        struct Belt(Vec<[f32; 2]>);
        impl Parts for Belt {
            fn push(&mut self) {}
            fn pop(&mut self) {}
            fn translate(&mut self, _: [f32; 3]) {}
            fn rotate_about(&mut self, _: [f32; 3], _: f32, _: [f32; 3]) {}
            fn scale(&mut self, _: f32) {}
            fn part(&mut self, _: &str, _: &'static str) {}
            fn scrolled(&mut self, _: &str, _: &'static scrolled::Part, offset: [f32; 2]) {
                self.0.push(offset);
            }
        }
        let at = |angle| {
            let mut p = Belt(Vec::new());
            parts(&mut p, BogeySize::Large, angle);
            assert_eq!(p.0.len(), 1);
            assert_eq!(p.0[0][0], 0.0);
            p.0[0][1]
        };
        assert_eq!(at(0.0), 0.0);
        // One radian is five sixteenths of the belt's sprite, half the scrolling one.
        assert!((at(1.0f32.to_degrees()) - 5.0 / 32.0).abs() < 1e-5);
        // Backwards it runs the other way, and it never leaves the first half.
        assert!((at(-1.0f32.to_degrees()) - 11.0 / 32.0).abs() < 1e-5);
        assert!((at(4.0f32.to_degrees()) - 4.0 / 32.0).abs() < 1e-5);
    }

    #[test]
    fn a_placed_large_bogey_turns_to_its_track() {
        for (axis, along) in [(Axis::X, [1.0, 0.0, 0.0]), (Axis::Z, [0.0, 0.0, 1.0])] {
            let p = at(BogeySize::Large, axis);
            let (_, _, wheel) = p
                .out
                .iter()
                .find(|(name, _, _)| name == "part_bogey_drive_wheel")
                .unwrap();
            let z = quat_apply(wheel.q, [0.0, 0.0, 1.0]);
            for i in 0..3 {
                assert!((z[i] - along[i]).abs() < 1e-6, "{axis:?}: {z:?}");
            }
        }
    }
}
