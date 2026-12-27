//! Wrench, potato cannon and worldshaper item models. Their original jar parts draw under the
//! shell's display transform; only the moving part takes Create's rotation about its pivot.

use crate::glue::pipelines::Pose;
use crate::platform::{
    ClientHost, Identifier, ItemDisplayContext, SpecialModelBakeContext, SpecialModelCollector,
    SpecialModelContext, SpecialModelFactory, SpecialModelGeometry, SpecialModelRenderer,
    SpecialModelRenderers, SpecialModelStack, SpecialModelSubmitOptions, SpecialModelTints,
};
use create_engine::equipment::ToolSpin;
use create_engine::gadget::Gadget;

#[derive(Clone, Copy)]
struct Spinner {
    spin: ToolSpin,
    fixed: &'static [&'static str],
    moving: &'static str,
}

struct Spinning {
    spin: ToolSpin,
    fixed: Vec<SpecialModelGeometry>,
    moving: SpecialModelGeometry,
}

pub(super) fn register(renderers: &mut dyn SpecialModelRenderers) {
    for (id, renderer) in [
        (
            "create:wrench",
            Spinner {
                spin: ToolSpin::Wrench,
                fixed: &["create:item/wrench/item"],
                moving: "create:item/wrench/gear",
            },
        ),
        (
            "create:potato_cannon",
            Spinner {
                spin: ToolSpin::PotatoCannon,
                fixed: &["create:item/potato_cannon/item"],
                moving: "create:item/potato_cannon/cog",
            },
        ),
        (
            "create:handheld_worldshaper",
            Spinner {
                spin: ToolSpin::Worldshaper,
                fixed: &[
                    "create:item/handheld_worldshaper/item",
                    "create:item/handheld_worldshaper/core",
                    "create:item/handheld_worldshaper/core_glow",
                ],
                moving: "create:item/handheld_worldshaper/accelerator",
            },
        ),
    ] {
        let id = Identifier::parse(id).expect("valid identifier");
        let factory = SpecialModelFactory::new(
            |_| Ok(()),
            move |(), bake: &dyn SpecialModelBakeContext| {
                Ok(Spinning {
                    spin: renderer.spin,
                    fixed: renderer
                        .fixed
                        .iter()
                        .map(|m| bake.bake_model(m))
                        .collect::<Result<_, _>>()?,
                    moving: bake.bake_model(renderer.moving)?,
                })
            },
        );
        renderers.register(id, factory);
    }
}

impl SpecialModelRenderer for Spinning {
    /// The time in seconds, and how far a shot has the moving part turned.
    type Argument = (f64, f32);

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        _stack: &SpecialModelStack<'_>,
        context: &SpecialModelContext,
    ) -> (f64, f32) {
        let gadget = match self.spin {
            ToolSpin::Wrench => None,
            ToolSpin::PotatoCannon => Some(Gadget::PotatoCannon),
            ToolSpin::Worldshaper => Some(Gadget::Worldshaper),
        };
        let right = match context.display {
            ItemDisplayContext::FirstPersonRightHand => Some(true),
            ItemDisplayContext::FirstPersonLeftHand => Some(false),
            _ => None,
        };
        let shot = gadget.zip(right).map_or(0.0, |(gadget, right)| {
            super::gadgets::progress(gadget, right, context.partial_tick)
        });
        (host.millis() as f64 / 1000.0, shot)
    }

    fn submit(
        &self,
        &(seconds, shot): &(f64, f32),
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        for part in &self.fixed {
            collector.submit_model(
                part,
                SpecialModelTints::Untinted,
                SpecialModelSubmitOptions::default(),
            )?;
        }
        let (degrees, axis, pivot) = self.spin.pose(seconds);
        let turned = degrees + 360.0 * f64::from(shot);
        let pose = Pose::at([0.0; 3]).rotate(axis, turned, pivot);
        collector.with_pose(pose.affine(), |c| {
            c.submit_model(
                &self.moving,
                SpecialModelTints::Untinted,
                SpecialModelSubmitOptions::default(),
            )
        })
    }
}
