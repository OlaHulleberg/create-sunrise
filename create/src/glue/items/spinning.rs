//! Wrench, potato cannon, worldshaper and symmetry wand item models. Their original jar parts draw
//! under the shell's display transform; the moving part takes Create's motion, and the glowing
//! ones their light.

use super::gadgets;
use crate::glue::pipelines::Pose;
use crate::platform::{
    ClientHost, Hand, Identifier, ItemDisplayContext, ItemStack, SpecialModelBakeContext,
    SpecialModelCollector, SpecialModelContext, SpecialModelFactory, SpecialModelGeometry,
    SpecialModelLighting, SpecialModelRenderer, SpecialModelRenderers, SpecialModelStack,
    SpecialModelSubmitOptions, SpecialModelTints,
};
use create_engine::equipment::ToolSpin;
use create_engine::gadget::{Gadget, Step};
use create_engine::tool_looks::{self, WrenchCog};
use std::cell::RefCell;

thread_local! {
    static COG: RefCell<WrenchCog> = RefCell::new(WrenchCog::default());
}

/// The cursor of a value board moved from a value to another: the wrench's gear turns with it.
pub(in crate::glue) fn scrolled(from: i32, to: i32) {
    COG.with_borrow_mut(|c| c.scrolled(from, to));
}

pub(super) fn tick() {
    COG.with_borrow_mut(WrenchCog::tick);
}

pub(super) fn reset() {
    COG.take();
}

/// The gear's extra turn after `ticks`.
#[cfg(test)]
pub(in crate::glue) fn gear_after(ticks: usize) -> f32 {
    (0..ticks).for_each(|_| tick());
    COG.with_borrow(|c| c.at(1.0))
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Wrench,
    PotatoCannon,
    Worldshaper,
    Wand,
}

/// How a part is lit: as the item is, always fully, or as the worldshaper's core.
#[derive(Clone, Copy)]
enum Lit {
    Item,
    Full,
    Core,
}

#[derive(Clone, Copy)]
struct Parts {
    tool: Tool,
    fixed: &'static [(&'static str, Lit)],
    moving: (&'static str, Lit),
}

struct Model {
    tool: Tool,
    /// The stack in the selected hotbar slot, drawn on the screen.
    selected: bool,
    fixed: Vec<(SpecialModelGeometry, Lit)>,
    moving: (SpecialModelGeometry, Lit),
}

const TOOLS: [(&str, Parts); 4] = [
    (
        "create:wrench",
        Parts {
            tool: Tool::Wrench,
            fixed: &[("create:item/wrench/item", Lit::Item)],
            moving: ("create:item/wrench/gear", Lit::Item),
        },
    ),
    (
        "create:potato_cannon",
        Parts {
            tool: Tool::PotatoCannon,
            fixed: &[("create:item/potato_cannon/item", Lit::Item)],
            moving: ("create:item/potato_cannon/cog", Lit::Item),
        },
    ),
    (
        "create:handheld_worldshaper",
        Parts {
            tool: Tool::Worldshaper,
            fixed: &[
                ("create:item/handheld_worldshaper/item", Lit::Item),
                ("create:item/handheld_worldshaper/core", Lit::Core),
                ("create:item/handheld_worldshaper/core_glow", Lit::Core),
            ],
            moving: ("create:item/handheld_worldshaper/accelerator", Lit::Item),
        },
    ),
    (
        "create:wand_of_symmetry",
        Parts {
            tool: Tool::Wand,
            fixed: &[
                ("create:item/wand_of_symmetry/item", Lit::Item),
                ("create:item/wand_of_symmetry/core", Lit::Full),
                ("create:item/wand_of_symmetry/core_glow", Lit::Full),
            ],
            moving: ("create:item/wand_of_symmetry/bits", Lit::Full),
        },
    ),
];

pub(super) fn register(renderers: &mut dyn SpecialModelRenderers) {
    for (id, parts) in TOOLS {
        let id = Identifier::parse(id).expect("valid identifier");
        let factory = SpecialModelFactory::new(
            |config| config.decode::<crate::platform::serde_json::Value>(),
            move |config, bake: &dyn SpecialModelBakeContext| {
                let part = |(m, lit): (&str, Lit)| Ok::<_, String>((bake.bake_model(m)?, lit));
                Ok(Model {
                    tool: parts.tool,
                    selected: config["selected"].as_bool().unwrap_or(false),
                    fixed: parts
                        .fixed
                        .iter()
                        .map(|p| part(*p))
                        .collect::<Result<_, _>>()?,
                    moving: part(parts.moving)?,
                })
            },
        );
        renderers.register(id, factory);
    }
}

/// What one draw of a tool shows.
struct Draw {
    /// Where the moving part is.
    moved: [f32; 12],
    core: u32,
    /// The block on a worldshaper's icon.
    block: Option<ItemStack>,
}

/// The physical hand of this client's player that the drawn stack is in, the right one or not
/// (`player.getMainHandItem() == stack`): `held` says the player holds it, `selected` that the
/// slot drawn is the main hand's.
fn own_hand(
    display: ItemDisplayContext,
    held: bool,
    selected: bool,
    right_handed: bool,
) -> Option<bool> {
    use ItemDisplayContext as D;
    match display {
        D::FirstPersonRightHand => Some(true),
        D::FirstPersonLeftHand => Some(false),
        D::Gui => selected.then_some(right_handed),
        D::ThirdPersonRightHand => held.then_some(true),
        D::ThirdPersonLeftHand => held.then_some(false),
        _ => None,
    }
}

/// Whether this client's player holds the drawn stack.
pub(super) fn held_by_player(host: &dyn ClientHost, context: &SpecialModelContext) -> bool {
    host.local_player()
        .is_some_and(|p| context.holder == Some(p.entity()))
}

/// `steps` about the item's centre.
pub(super) fn posed(steps: &[Step]) -> Pose {
    let axis = |i| std::array::from_fn(|k| f64::from(u8::from(k == i)));
    steps
        .iter()
        .fold(Pose::at([0.5; 3]), |pose, step| match *step {
            Step::Move(by) => pose.translate(by.map(f64::from)),
            Step::Turn(i, degrees) => pose.rotate(axis(i), degrees.into(), [0.0; 3]),
            Step::Scale(by) => pose.scale([by.into(); 3]),
        })
}

impl Lit {
    fn options(self, core: u32) -> SpecialModelSubmitOptions {
        let glowing = |light| {
            SpecialModelSubmitOptions::default()
                .with_packed_light(light)
                .with_lighting(SpecialModelLighting::LightmapOnly)
        };
        match self {
            Lit::Item => SpecialModelSubmitOptions::default(),
            Lit::Full => glowing(tool_looks::FULL_BRIGHT),
            Lit::Core => glowing(core),
        }
    }
}

impl SpecialModelRenderer for Model {
    type Argument = Draw;

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        stack: &SpecialModelStack<'_>,
        context: &SpecialModelContext,
    ) -> Draw {
        let seconds = host.millis() as f64 / 1000.0;
        let shot = |gadget| {
            let right_handed = gadgets::right_side(host, Hand::Main);
            own_hand(
                context.display,
                held_by_player(host, context),
                self.selected,
                right_handed,
            )
            .map(|right| gadgets::progress(gadget, right, context.partial_tick))
        };
        let (spin, extra) = match self.tool {
            Tool::Wrench => (
                ToolSpin::Wrench,
                COG.with_borrow(|c| c.at(context.partial_tick)),
            ),
            Tool::PotatoCannon => (
                ToolSpin::PotatoCannon,
                360.0 * shot(Gadget::PotatoCannon).unwrap_or(0.0),
            ),
            Tool::Worldshaper => {
                let shot = shot(Gadget::Worldshaper);
                let icon = context.display == ItemDisplayContext::Gui;
                return Draw {
                    moved: turned(ToolSpin::Worldshaper, seconds, 360.0 * shot.unwrap_or(0.0)),
                    core: tool_looks::core_light(shot, seconds),
                    block: icon
                        .then(|| super::worldshaper::shown(host, stack))
                        .flatten(),
                };
            }
            Tool::Wand => {
                let moved = posed(&tool_looks::wand_bits(seconds)).translate([-0.5; 3]);
                return Draw {
                    moved: moved.affine(),
                    core: 0,
                    block: None,
                };
            }
        };
        Draw {
            moved: turned(spin, seconds, extra),
            core: 0,
            block: None,
        }
    }

    fn submit(
        &self,
        draw: &Draw,
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        if let Some(block) = &draw.block {
            let at = posed(&tool_looks::BLOCK_ON_ICON);
            collector.with_pose(at.affine(), |c| {
                c.submit_stack(block, ItemDisplayContext::None)
            })?;
        }
        for (part, lit) in &self.fixed {
            collector.submit_model(part, SpecialModelTints::Untinted, lit.options(draw.core))?;
        }
        let (part, lit) = &self.moving;
        collector.with_pose(draw.moved, |c| {
            c.submit_model(part, SpecialModelTints::Untinted, lit.options(draw.core))
        })
    }
}

/// The moving part turned by the time, and `extra` degrees.
fn turned(spin: ToolSpin, seconds: f64, extra: f32) -> [f32; 12] {
    let (degrees, axis, pivot) = spin.pose(seconds);
    Pose::at([0.0; 3])
        .rotate(axis, degrees + f64::from(extra), pivot)
        .affine()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_shows_on_the_player_s_own_tool_alone() {
        use ItemDisplayContext as D;
        assert_eq!(
            own_hand(D::FirstPersonLeftHand, true, false, true),
            Some(false)
        );
        assert_eq!(
            own_hand(D::ThirdPersonRightHand, true, false, true),
            Some(true)
        );
        // Another player's, an unselected slot, a frame.
        assert_eq!(own_hand(D::ThirdPersonRightHand, false, false, true), None);
        assert_eq!(own_hand(D::Gui, false, false, true), None);
        assert_eq!(own_hand(D::Fixed, false, false, true), None);
        // The selected slot is the main hand, the left one for the left-handed.
        assert_eq!(own_hand(D::Gui, false, true, true), Some(true));
        assert_eq!(own_hand(D::Gui, false, true, false), Some(false));
    }

    #[test]
    fn steps_are_about_the_item_s_centre() {
        let near = |a: [f64; 3], b: [f64; 3]| {
            assert!((0..3).all(|i| (a[i] - b[i]).abs() < 1e-6), "{a:?} {b:?}");
        };
        near(posed(&[]).apply([0.0; 3]), [0.5; 3]);
        let block = posed(&tool_looks::BLOCK_ON_ICON);
        near(block.apply([0.0; 3]), [0.2, 0.05, 0.5]);
        near(block.apply([0.5; 3]), [0.325, 0.175, 0.625]);
        // Moved first, then turned about where it is.
        let turned = posed(&[Step::Move([0.5, 0.0, 0.0]), Step::Turn(1, 90.0)]);
        near(turned.apply([1.0, 0.0, 0.0]), [1.0, 0.5, -0.5]);
    }
}
