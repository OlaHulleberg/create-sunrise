//! What Create's armour looks like on its wearer: its own textures (`BaseArmorItem
//! .getArmorTexture`), which lie where the game doesn't look for an armour's, and the backtank on
//! the back (`BacktankArmorLayer`).

use super::owned::OwnedEquipment as _;
use super::pipelines::Pose;
use crate::platform::{
    ArmorLayerSlot, ArmorModelRef, ArmorTextureRef, BlockEntityDrawContext, ClientHost,
    ClientItemExtensions, ClientItemExtensionsRegistrar, Compound, CubeDeformation,
    CubeListBuilder, EntityLayers, EntityRenderLayer, EntityRenderState, EquipmentLayer,
    EquipmentLayerType, EquipmentSlot, Flow, FrameModel, Identifier, ItemDisplayContext, ItemKey,
    ItemStack, ItemStackView, LayerDefinition, LayerTarget, MeshDefinition, ModelPart, PartPose,
    SpecialModelBakeContext, SpecialModelCollector, SpecialModelContext, SpecialModelFactory,
    SpecialModelGeometry, SpecialModelRenderer, SpecialModelRenderers, SpecialModelStack,
    SpecialModelSubmitOptions, SpecialModelTints, StockLayer, StockLayerDraw, Tag, serde_json,
};
use std::sync::{Arc, OnceLock};

/// The diving gear's item keys, requested at registration: Create's name and look of each.
static DIVING: OnceLock<[(ItemKey, &str); 5]> = OnceLock::new();
/// `NETHERITE_BACKTANK`, drawn in two layers (`LayeredArmorItem`).
static NETHERITE_TANK: OnceLock<ItemKey> = OnceLock::new();

pub(super) fn request(item: &mut dyn FnMut(&str) -> ItemKey) {
    let (copper, netherite) = ("copper_diving_layer_1", "netherite_diving_layer_1");
    let _ = DIVING.set([
        (item("create:copper_diving_helmet"), copper),
        (item("create:copper_backtank"), copper),
        (item("create:copper_diving_boots"), copper),
        (item("create:netherite_diving_helmet"), netherite),
        (item("create:netherite_diving_boots"), netherite),
    ]);
    let _ = NETHERITE_TANK.set(item("create:netherite_backtank"));
}

/// The equipment texture that stands for the inner layer (`create-data`'s `worn_looks`).
const INNER: &str = "minecraft:entity/equipment/humanoid/iron";

struct Worn {
    texture: ArmorTextureRef,
    /// `LayeredArmorItem`: the layer closer to the body.
    inner: Option<(ArmorTextureRef, ArmorModelRef)>,
}

impl ClientItemExtensions for Worn {
    fn armor_layer_model(
        &self,
        _host: &dyn ClientHost,
        _stack: &ItemStackView<'_>,
        layer_type: EquipmentLayerType,
        layer: &EquipmentLayer<'_>,
        _index: u32,
    ) -> ArmorModelRef {
        match self.inner {
            Some((_, model)) if layer_type != EquipmentLayerType::HumanoidBaby => {
                if layer.texture == INNER {
                    return model;
                }
                ArmorModelRef::VANILLA
            }
            _ => ArmorModelRef::VANILLA,
        }
    }

    fn armor_texture(
        &self,
        _host: &dyn ClientHost,
        _stack: &ItemStackView<'_>,
        layer_type: EquipmentLayerType,
        layer: &EquipmentLayer<'_>,
        _default_texture: &str,
    ) -> ArmorTextureRef {
        match self.inner {
            // Create's textures are laid out for the grown model only.
            _ if layer_type == EquipmentLayerType::HumanoidBaby => ArmorTextureRef::DEFAULT,
            Some((texture, _)) if layer.texture == INNER => texture,
            _ => self.texture,
        }
    }
}

/// `HumanoidArmorLayer.innerModel`'s chest: the body and arms half a texel out, half as far as
/// the game draws a chestplate.
fn inner_chest() -> ModelPart {
    let grown = CubeDeformation::NONE.extend(0.5);
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let mut part = |name: &str, x: f32, y: f32, cubes: CubeListBuilder| {
        let at = PartPose::offset_and_rotation(x, y, 0.0, 0.0, 0.0, 0.0);
        mesh.add_or_replace_child(root, name, cubes, at);
    };
    let body = CubeListBuilder::create().tex_offs(16, 16);
    let arm = CubeListBuilder::create().tex_offs(40, 16);
    let long = [4.0, 12.0, 4.0];
    part(
        "body",
        0.0,
        0.0,
        body.add_box_with([-4.0, 0.0, -2.0], [8.0, 12.0, 4.0], grown),
    );
    part(
        "right_arm",
        -5.0,
        2.0,
        arm.clone().add_box_with([-3.0, -2.0, -2.0], long, grown),
    );
    part(
        "left_arm",
        5.0,
        2.0,
        arm.mirror().add_box_with([-1.0, -2.0, -2.0], long, grown),
    );
    LayerDefinition::create(mesh, 64, 32).bake_root()
}

pub(crate) fn register(extensions: &mut dyn ClientItemExtensionsRegistrar) {
    let cardboard = super::cardboard::PIECES.get().into_iter().flatten().zip([
        "cardboard_layer_1",
        "cardboard_layer_1",
        "cardboard_layer_2",
        "cardboard_layer_1",
    ]);
    let diving = DIVING.get().into_iter().flatten().map(|(i, t)| (i, *t));
    let texture = |e: &mut dyn ClientItemExtensionsRegistrar, name: &str| {
        e.register_texture(&format!("create:models/armor/{name}"))
    };
    let mut failed = Vec::new();
    for (&item, name) in cardboard.chain(diving) {
        let done = texture(extensions, name).and_then(|texture| {
            let worn = Worn {
                texture,
                inner: None,
            };
            extensions.client_item_extensions(item, Arc::new(worn))
        });
        failed.extend(done.err());
    }
    if let Some(&item) = NETHERITE_TANK.get() {
        let done = (|| {
            let inner = (
                texture(extensions, "netherite_diving_layer_2")?,
                extensions.register_model("create:inner_chest", &inner_chest())?,
            );
            let worn = Worn {
                texture: texture(extensions, "netherite_diving_layer_1")?,
                inner: Some(inner),
            };
            extensions.client_item_extensions(item, Arc::new(worn))
        })();
        failed.extend(done.err());
    }
    for why in failed {
        log::warn!("[create] armour is drawn without Create's texture: {why}");
    }
}

/// The items the worn backtanks are drawn as (`create-data`'s `WORN_TANKS`).
const TANKS: [(&str, &str); 2] = [
    ("create:copper_backtank", "create:worn_copper_backtank"),
    (
        "create:netherite_backtank",
        "create:worn_netherite_backtank",
    ),
];

/// Has a layer's `draw` go on in the space of part `at` of `model`: from the wearer's feet, up and
/// forward, to down from the neck and backward, then by the part and those over it. Their names,
/// the root's first.
pub(super) fn onto_part<'m>(
    draw: &mut dyn BlockEntityDrawContext,
    scale: f32,
    model: &'m dyn FrameModel,
    at: usize,
) -> Vec<&'m str> {
    let mut path = Vec::new();
    let mut part = model.part_at(at);
    while let Some(p) = part {
        path.push((p.name, *p.local_pose));
        part = p.parent.and_then(|i| model.part_at(i));
    }
    path.reverse();
    draw.scale([scale; 3]);
    draw.translate([0.0, 1.501, 0.0]);
    draw.rotate_about([1.0, 0.0, 0.0], 180.0, [0.0; 3]);
    for (_, [x, y, z, x_rot, y_rot, z_rot, sx, sy, sz]) in &path {
        draw.translate([x / 16.0, y / 16.0, z / 16.0]);
        for (axis, by) in [
            ([0.0, 0.0, 1.0], z_rot),
            ([0.0, 1.0, 0.0], y_rot),
            ([1.0, 0.0, 0.0], x_rot),
        ] {
            draw.rotate_about(axis, by.to_degrees(), [0.0; 3]);
        }
        draw.scale([*sx, *sy, *sz]);
    }
    path.into_iter().map(|p| p.0).collect()
}

/// `BacktankArmorLayer`: the backtank on its wearer's back, enchanted as it is.
struct Backtank;

impl EntityRenderLayer for Backtank {
    fn submit(
        &self,
        entity: &EntityRenderState,
        model: Option<&dyn FrameModel>,
        draw: &mut dyn BlockEntityDrawContext,
        _stock: &mut dyn StockLayerDraw,
    ) -> Result<(), String> {
        let Some(worn) = entity.chest_equipment() else {
            return Ok(());
        };
        let copper = DIVING.get().map(|d| d[1].0);
        let shown = match worn.item() {
            i if Some(i) == copper => TANKS[0].1,
            i if Some(&i) == NETHERITE_TANK.get() => TANKS[1].1,
            _ => return Ok(()),
        };
        let Some(living) = (entity.living).filter(|l| l.pose != crate::platform::Pose::Sleeping)
        else {
            return Ok(());
        };
        let Some(model) = model else {
            return Ok(());
        };
        let Some(mut stack) = worn_as(worn, shown) else {
            return Ok(());
        };
        let _ = stack.set_count(1);
        let body = model.part("body").map_or(0, |p| p.index);
        onto_part(draw, living.scale, model, body);
        // Create draws a baby's as large as a grown one's, off its back.
        if living.is_baby {
            draw.scale([0.5; 3]);
        }
        draw.translate([-0.5, 10.0 / 16.0, 1.0]);
        draw.rotate_about([1.0, 0.0, 0.0], 180.0, [0.0; 3]);
        draw.translate([0.5; 3]);
        draw.item(&stack, ItemDisplayContext::None, None, entity.id as i32);
        Ok(())
    }
}

/// `worn` drawn by the definition `shown`.
fn worn_as(worn: &ItemStack, shown: &str) -> Option<ItemStack> {
    let mut stack = worn.clone();
    let model = Compound::from([("minecraft:item_model".into(), Tag::String(shown.into()))]);
    stack.apply_components(&model).ok()?;
    Some(stack)
}

/// `BacktankArmorLayer.registerOnAll`: whoever is drawn in a chestplate.
pub(crate) fn layers(layers: &mut dyn EntityLayers) {
    let mut targets: Vec<LayerTarget> = (layers.player_models().iter())
        .map(|m| LayerTarget::Player(*m))
        .collect();
    for kind in layers.entity_types() {
        let target = LayerTarget::Entity(kind.clone());
        let chest = |l: &StockLayer| matches!(l, StockLayer::Armor(ArmorLayerSlot::Chest, _));
        if layers.is_living(kind) && layers.stock_layers(&target).iter().any(chest) {
            targets.push(target);
        }
    }
    let layer: Arc<dyn EntityRenderLayer> = Arc::new(Backtank);
    for target in targets {
        // The game logs a refusal itself.
        let _ = layers.add(target, layer.clone());
    }
}

/// `NetheriteBacktankFirstPersonRenderer`: the netherite backtank's sleeve in place of the bare
/// arm, drawn from the arm model's origin.
pub(crate) fn render_arm(
    host: &dyn ClientHost,
    left: bool,
    draw: &mut dyn BlockEntityDrawContext,
) -> Flow {
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    let chest = host
        .living(player.entity())
        .and_then(|l| l.equipment(host, EquipmentSlot::Chest));
    if chest.is_none_or(|c| Some(&c.item()) != NETHERITE_TANK.get()) {
        return Flow::Continue;
    }
    let slim = host
        .client_session()
        .client_player_skins()
        .is_some_and(|skins| (skins.entries.iter()).any(|s| s.uuid == player.uuid() && s.slim));
    static SLEEVES: OnceLock<[ModelPart; 4]> = OnceLock::new();
    let sleeves = SLEEVES.get_or_init(|| {
        [(false, false), (false, true), (true, false), (true, true)]
            .map(|(left, slim)| sleeve(left, slim))
    });
    let light = draw.light();
    draw.set_light(0xF0_00F0);
    let part = &sleeves[usize::from(left) * 2 + usize::from(slim)];
    draw.model_part(part, "create:models/armor/netherite_diving_arm", 0xFF_FFFF);
    draw.set_light(light);
    Flow::Cancel
}

/// A player model's sleeve at rest (`PlayerModel.createMesh`).
fn sleeve(left: bool, slim: bool) -> ModelPart {
    let mut mesh = MeshDefinition::new();
    let root = mesh.root();
    let (side, at) = if left {
        (1.0, [48, 48])
    } else {
        (-1.0, [40, 32])
    };
    let width = if slim { 3.0 } else { 4.0 };
    let from = if left { -1.0 } else { 1.0 - width };
    let cubes = CubeListBuilder::create()
        .tex_offs(at[0], at[1])
        .add_box_with(
            [from, -2.0, -2.0],
            [width, 12.0, 4.0],
            CubeDeformation::NONE.extend(0.25),
        );
    let pose = PartPose::offset_and_rotation(side * 5.0, 2.0, 0.0, 0.0, 0.0, side * -0.1);
    mesh.add_or_replace_child(root, "sleeve", cubes, pose);
    LayerDefinition::create(mesh, 64, 64).bake_root()
}

/// The parts of a worn backtank (`BacktankRenderer.getCogsModel`, `getShaftModel`).
struct TankModel {
    block: SpecialModelGeometry,
    shaft: SpecialModelGeometry,
    cogs: SpecialModelGeometry,
}

pub(super) fn special_models(renderers: &mut dyn SpecialModelRenderers) {
    let id = Identifier::parse("create:worn_backtank").expect("valid identifier");
    let factory = SpecialModelFactory::new(
        |config| config.decode::<serde_json::Value>(),
        |config, bake: &dyn SpecialModelBakeContext| {
            let tank = config["tank"].as_str().unwrap_or("copper_backtank");
            let part = |name: &str| bake.bake_model(&format!("create:block/{tank}/{name}"));
            Ok(TankModel {
                block: part("block")?,
                shaft: part("block_shaft_input")?,
                cogs: part("block_cogs")?,
            })
        },
    );
    renderers.register(id, factory);
}

impl SpecialModelRenderer for TankModel {
    type Argument = f64;

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        _stack: &SpecialModelStack<'_>,
        _context: &SpecialModelContext,
    ) -> f64 {
        host.millis() as f64 / 50.0
    }

    /// The block facing south, and its cogs turning two degrees a tick.
    fn submit(
        &self,
        ticks: &f64,
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        let south = Pose::at([0.0; 3]).rotate([0.0, 1.0, 0.0], 180.0, [0.5; 3]);
        let axle = [0.0, 6.5 / 16.0, 11.0 / 16.0];
        let turned = south.rotate([1.0, 0.0, 0.0], 2.0 * ticks % 360.0, axle);
        let sunk = Pose::at([0.0, -3.0 / 16.0, 0.0]);
        for (part, pose) in [
            (&self.block, south),
            (&self.shaft, sunk),
            (&self.cogs, turned),
        ] {
            collector.with_pose(pose.affine(), |c| {
                c.submit_model(
                    part,
                    SpecialModelTints::Untinted,
                    SpecialModelSubmitOptions::default(),
                )
            })?;
        }
        Ok(())
    }
}
