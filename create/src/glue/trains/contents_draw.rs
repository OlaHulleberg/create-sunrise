//! What the block entities on a carriage or a cart's contraption show that a block or item
//! display cannot (`BlockEntityRenderHelper.renderBlockEntities` through
//! `ContraptionEntityRenderer.render`): the fluid of tanks, basins, spouts and item drains
//! (`FluidTankRenderer`, `BasinRenderer`, `SpoutRenderer`, `ItemDrainRenderer`), a belt's dye and
//! casing (`BeltRenderer`, `BeltModel`) and a banner's own model (`BannerRenderer`).
//!
//! The server keeps one `create:train_contents` entity beside each group of displays, moved with
//! it (`visuals`), carrying the blocks' data as they rode off (`contraptions::actors::
//! shown_entities`) in a synced attachment. Its client renderer draws each block's renderer in
//! the carriage's own space: the same code a bearing's structure draws with
//! (`Subsystem::draw_carried`), from the data alone.

use super::super::contraptions::draw::{CARRIED_UP, draw_carried};
use super::super::contraptions::vanilla_draw;
use super::super::server::ServerLevel;
use super::super::states;
use crate::glue::EntityData;
use crate::glue::carried_reads::{CarriedReads, ItemReads};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, BlockEntityDrawContext,
    BlockState, Compound, EntityRenderState, EntityRenderer, EntitySpawn, GeneralEntityCategory,
    GeneralSavePolicy, Holder, Registrar, RemovalReason, SpawnBody, Tag,
};
use create_engine::Block;
use create_engine::parts::StateInfo;
use std::sync::{Arc, OnceLock, RwLock};

/// The entity type: one per carriage or cart contraption.
pub const KIND: &str = "create:train_contents";

const UP: [f32; 3] = [0.0, 1.0, 0.0];

/// The key of the contents an entity of the type draws, issued by `register`.
static CONTENTS: RwLock<Option<AttachmentKey<Option<Arc<Contents>>>>> = RwLock::new(None);

fn issued() -> Option<AttachmentKey<Option<Arc<Contents>>>> {
    CONTENTS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The blocks whose renderer draws something a display cannot.
pub fn renders(block: Block) -> bool {
    matches!(
        block,
        Block::FluidTank
            | Block::CreativeFluidTank
            | Block::Basin
            | Block::Spout
            | Block::ItemDrain
            | Block::Belt
    )
}

/// One block of a contraption and what its renderer draws.
struct Drawn {
    /// Where the block is in the contraption.
    at: [i32; 3],
    shape: Shape,
    /// Its block entity data as the structure took it.
    nbt: Compound,
}

enum Shape {
    Block {
        block: Block,
        info: StateInfo,
        props: Vec<(String, String)>,
        /// Its state, found when first drawn (the client's states are known once a world opens).
        state: OnceLock<BlockState>,
    },
    /// A banner: whether it hangs on a wall, its turn (degrees) and its base colour.
    Banner { wall: bool, angle: f32, colour: u32 },
}

/// What an entity of the type draws: saved and synced as `saved`, which holds the carriage's turn
/// and height and a row for each block (`row`).
pub struct Contents {
    saved: Compound,
    /// The turn about up of the contraption's blocks from the entity's (degrees).
    turn: f32,
    /// How far up from the entity the contraption's block origin stands.
    up: f32,
    blocks: Vec<Drawn>,
}

const CODEC: AttachmentCodec<Option<Arc<Contents>>> = AttachmentCodec {
    encode: |contents| {
        Ok(contents
            .as_ref()
            .ok_or(AttachmentError::Decode)?
            .saved
            .clone())
    },
    decode: |saved| Contents::decode(saved).map(|c| Some(Arc::new(c))),
};

impl Contents {
    /// The contents `saved` holds; the blocks a build does not draw are left out.
    fn decode(saved: &Compound) -> Result<Contents, AttachmentError> {
        let float = |key: &str| match saved.get(&key.into()) {
            Some(Tag::Float(bits)) => Ok(crate::glue::finite_f32(f32::from_bits(*bits))),
            _ => Err(AttachmentError::Decode),
        };
        let Some(Tag::List(rows)) = saved.get(&"Blocks".into()) else {
            return Err(AttachmentError::Decode);
        };
        Ok(Contents {
            turn: float("Turn")?,
            up: float("Up")?,
            blocks: rows
                .iter()
                .filter_map(|row| match row {
                    Tag::Compound(row) => Drawn::read(row),
                    _ => None,
                })
                .collect(),
            saved: saved.clone(),
        })
    }
}

impl Drawn {
    fn read(row: &Compound) -> Option<Drawn> {
        let (Some(Tag::String(id)), Some(Tag::Compound(props)), Some(Tag::Compound(nbt))) = (
            row.get(&"Id".into()),
            row.get(&"Props".into()),
            row.get(&"Entity".into()),
        ) else {
            return None;
        };
        let Some(Tag::IntArray(at)) = row.get(&"At".into()) else {
            return None;
        };
        let at: [i32; 3] = at.as_slice().try_into().ok()?;
        let id = id.to_string_lossy().to_string();
        let props: Vec<(String, String)> = props
            .iter()
            .filter_map(|(k, v)| match v {
                Tag::String(v) => Some((
                    k.to_string_lossy().to_string(),
                    v.to_string_lossy().to_string(),
                )),
                _ => None,
            })
            .collect();
        let shape = match id.strip_prefix("create:").and_then(Block::from_name) {
            Some(block) if renders(block) => {
                let mut info = StateInfo::read(props.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                if block != Block::Belt {
                    info.belt = None;
                }
                Shape::Block {
                    block,
                    info,
                    props,
                    state: OnceLock::new(),
                }
            }
            Some(_) => return None,
            None if id.starts_with("minecraft:") && id.ends_with("_banner") => {
                let props: Vec<(&str, &str)> = props
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let (wall, angle) = vanilla_draw::placement(&id, &props);
                Shape::Banner {
                    wall,
                    angle,
                    colour: vanilla_draw::banner_colour(&id),
                }
            }
            None => return None,
        };
        Some(Drawn {
            at,
            shape,
            nbt: nbt.clone(),
        })
    }
}

/// The row of the block `id` with `props` at `at` in the contraption, its block entity data
/// `entity`: what `Drawn::read` reads.
pub fn row(id: &str, props: &[(&str, &str)], at: [i32; 3], entity: &Compound) -> Compound {
    let props = props
        .iter()
        .map(|(k, v)| ((*k).into(), Tag::String((*v).into())))
        .collect();
    Compound::from([
        ("Id".into(), Tag::String(id.into())),
        ("Props".into(), Tag::Compound(props)),
        ("Entity".into(), Tag::Compound(entity.clone())),
        ("At".into(), Tag::IntArray(at.to_vec())),
    ])
}

/// Makes the entity of a contraption standing at `at`, facing `rotation` (yaw and pitch), its
/// blocks turned `turn` degrees about up and `up` blocks above it, drawing the blocks `rows`
/// (`row`); its id, none when there is nothing to draw.
pub fn spawn(
    lv: &mut ServerLevel<'_>,
    at: [f64; 3],
    rotation: [f32; 2],
    turn: f32,
    up: f32,
    rows: Vec<Compound>,
) -> Option<u32> {
    let key = issued()?;
    let saved = Compound::from([
        ("Turn".into(), Tag::Float(turn.to_bits())),
        ("Up".into(), Tag::Float(up.to_bits())),
        (
            "Blocks".into(),
            Tag::List(rows.into_iter().map(Tag::Compound).collect()),
        ),
    ]);
    let contents = Contents::decode(&saved).ok()?;
    if contents.blocks.is_empty() {
        return None;
    }
    let entity = lv.level.spawn_entity(
        &mut *lv.host,
        KIND,
        at,
        &EntitySpawn::new(SpawnBody::General),
    )?;
    if key
        .set(
            &mut *lv.host,
            Holder::Entity(entity.id()),
            Some(Arc::new(contents)),
        )
        .is_err()
    {
        entity.remove(&mut *lv.host, RemovalReason::Discarded);
        return None;
    }
    entity.teleport_to(&mut *lv.host, at, Some(rotation));
    Some(entity.id())
}

/// Declares the entity type and its synced contents.
pub fn register(r: &mut dyn Registrar) {
    if let Err(e) = r.declare_general_entity(
        "train_contents",
        GeneralEntityCategory::Misc,
        16.0,
        16.0,
        None,
        GeneralSavePolicy::NoSave,
        false,
        false,
        Some(crate::platform::PushReaction::IgnoreEntity),
        15,
        1,
        1,
        &[],
    ) {
        crate::create_log!("[create] train_contents type was refused: {e:?}");
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:train_contents", || None::<Arc<Contents>>)
            .serialize(CODEC)
            .sync(CODEC),
    ) {
        Ok(key) => *CONTENTS.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring train contents data: {e:?}"),
    }
}

pub fn renderers(renderers: &mut dyn crate::platform::EntityRenderers) {
    renderers.register(KIND.to_owned(), Arc::new(Renderer));
}

struct Renderer;

impl EntityRenderer for Renderer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(key) = issued() else {
            return Ok(());
        };
        let Some(contents) = entity
            .attachments
            .as_ref()
            .and_then(|a| a.get(&key).ok().flatten())
            .and_then(Option::as_ref)
        else {
            return Ok(());
        };
        draw.level_light();
        // The entity's pose as `visuals::place` turns a point: `Ry(-yaw) Rx(pitch) Ry(turn)`.
        draw.rotate_about(UP, -entity.yaw, [0.0; 3]);
        draw.rotate_about([1.0, 0.0, 0.0], entity.pitch, [0.0; 3]);
        draw.rotate_about(UP, contents.turn, [0.0; 3]);
        for b in &contents.blocks {
            // The block's corner: a block spans half a block either side of its centre.
            draw.push();
            draw.translate([
                b.at[0] as f32 - 0.5,
                b.at[1] as f32 + contents.up - 0.5,
                b.at[2] as f32 - 0.5,
            ]);
            match &b.shape {
                Shape::Banner {
                    wall,
                    angle,
                    colour,
                } => vanilla_draw::banner(draw, *wall, *angle, *colour, &b.nbt),
                Shape::Block {
                    block: Block::FluidTank | Block::CreativeFluidTank,
                    ..
                } => crate::glue::fluids::client::draw_riding_tank(draw, &b.nbt),
                Shape::Block {
                    block,
                    info,
                    props,
                    state,
                } => {
                    let resolved = state.get().copied().or_else(|| {
                        let props: Vec<(&str, &str)> = props
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect();
                        let found = states::resolve(states::key(*block), &props)?;
                        Some(*state.get_or_init(|| found))
                    });
                    if let Some(state) = resolved {
                        let reads = RowReads {
                            block: *block,
                            info: *info,
                            props,
                        };
                        draw_carried(
                            &reads,
                            draw,
                            [0, CARRIED_UP, 0],
                            state,
                            *block,
                            EntityData::new(&b.nbt),
                        );
                    }
                }
            }
            draw.pop();
        }
        Ok(())
    }
}

/// What a renderer knows of a block of the contents: the block and its state's facts, and no
/// world, items or camera, so the items and text its renderer would read are not drawn (the
/// carriage's displays show them).
struct RowReads<'a> {
    block: Block,
    info: StateInfo,
    props: &'a [(String, String)],
}

impl ItemReads for RowReads<'_> {
    fn item_stack(&self, _: &str, _: u32) -> Option<crate::platform::ItemStack> {
        None
    }

    fn plain_item_stack(&self, _: &str, _: u32) -> Option<crate::platform::ItemStack> {
        None
    }

    fn item_upright(&self, _: &str) -> bool {
        false
    }

    fn item_solid(&self, _: &str) -> bool {
        false
    }
}

impl CarriedReads for RowReads<'_> {
    fn item_from_nbt(&self, _: &Compound) -> Option<crate::platform::ItemStack> {
        None
    }

    fn item_uses_block_light(&self, _: &crate::platform::ItemStack) -> bool {
        false
    }

    fn item_is_block(&self, _: &crate::platform::ItemStack) -> bool {
        false
    }

    fn is_block_item(&self, _: &str) -> bool {
        false
    }

    fn block_state_id(&self, _: &str) -> Option<BlockState> {
        None
    }

    fn block_state_string(&self, _: BlockState) -> Option<String> {
        None
    }

    fn block_state_of(
        &self,
        _: crate::platform::BlockKey,
        _: &[(&str, &str)],
    ) -> Option<BlockState> {
        None
    }

    fn block_name(&self, _: crate::platform::BlockKey) -> String {
        String::new()
    }

    fn block_item_stack(&self, _: crate::platform::BlockKey) -> Option<crate::platform::ItemStack> {
        None
    }

    fn client_state(&self, _: BlockState) -> Option<(Block, StateInfo)> {
        Some((self.block, self.info))
    }

    fn state_property(&self, _: BlockState, name: &str) -> Option<String> {
        self.props
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    fn block_sound(&self, _: BlockState) -> Option<crate::platform::BlockSoundType> {
        None
    }

    fn block_state_at(&self, _: [i32; 3]) -> Option<BlockState> {
        None
    }

    fn block_data_at(&self, _: [i32; 3]) -> Option<Compound> {
        None
    }

    fn brightness(&self, _: crate::platform::LightLayer, _: [i32; 3]) -> Option<i32> {
        None
    }

    fn camera_position(&self) -> Option<[f64; 3]> {
        None
    }

    fn text_from_json(&self, _: &str) -> Option<crate::platform::Text> {
        None
    }

    fn display_options(&self) -> Vec<Vec<String>> {
        Vec::new()
    }

    fn material_quads(
        &self,
        _: BlockState,
        _: [i32; 3],
        _: &[create_engine::copycat::Box3],
        _: f32,
        _: &mut dyn FnMut(&str, [[f32; 3]; 4], [f32; 4], u32),
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows_saved(rows: Vec<Compound>) -> Compound {
        Compound::from([
            ("Turn".into(), Tag::Float(90f32.to_bits())),
            ("Up".into(), Tag::Float(1.5f32.to_bits())),
            (
                "Blocks".into(),
                Tag::List(rows.into_iter().map(Tag::Compound).collect()),
            ),
        ])
    }

    #[test]
    fn a_dyed_cased_belt_is_read_with_its_casing_and_segment() {
        let entity = Compound::from([("Dye".into(), Tag::String("red".into()))]);
        let props = [
            ("casing", "true"),
            ("facing", "east"),
            ("part", "middle"),
            ("slope", "horizontal"),
        ];
        let saved = rows_saved(vec![row("create:belt", &props, [1, 2, 3], &entity)]);
        let contents = Contents::decode(&saved).expect("decodes");
        assert_eq!((contents.turn, contents.up), (90.0, 1.5));
        let [drawn] = contents.blocks.as_slice() else {
            panic!("one block");
        };
        assert_eq!(drawn.at, [1, 2, 3]);
        assert_eq!(drawn.nbt, entity);
        let Shape::Block {
            block, info, props, ..
        } = &drawn.shape
        else {
            panic!("a block");
        };
        assert_eq!(*block, Block::Belt);
        assert!(props.contains(&("casing".to_owned(), "true".to_owned())));
        assert_eq!(
            info.belt.map(|s| s.facing),
            Some(create_engine::kinetics::Dir::East)
        );
    }

    #[test]
    fn only_a_belt_keeps_its_segment() {
        let props = [
            ("facing", "east"),
            ("part", "middle"),
            ("slope", "horizontal"),
        ];
        let saved = rows_saved(vec![row(
            "create:fluid_tank",
            &props,
            [0; 3],
            &Compound::new(),
        )]);
        let contents = Contents::decode(&saved).expect("decodes");
        let Shape::Block { info, .. } = &contents.blocks[0].shape else {
            panic!("a block");
        };
        assert!(info.belt.is_none());
    }

    #[test]
    fn banners_are_read_with_their_turn_and_base_colour() {
        let saved = rows_saved(vec![
            row(
                "minecraft:red_wall_banner",
                &[("facing", "west")],
                [0; 3],
                &Compound::new(),
            ),
            row(
                "minecraft:blue_banner",
                &[("rotation", "4")],
                [0, 1, 0],
                &Compound::new(),
            ),
        ]);
        let contents = Contents::decode(&saved).expect("decodes");
        let found: Vec<(bool, f32, u32)> = contents
            .blocks
            .iter()
            .map(|b| match b.shape {
                Shape::Banner {
                    wall,
                    angle,
                    colour,
                } => (wall, angle, colour),
                _ => panic!("a banner"),
            })
            .collect();
        assert_eq!(found, [(true, 90.0, 0xB02E26), (false, 90.0, 0x3C44AA)]);
    }

    #[test]
    fn blocks_this_draws_nothing_for_are_left_out() {
        let none = Compound::new();
        let saved = rows_saved(vec![
            row("create:shaft", &[("axis", "x")], [0; 3], &none),
            row("minecraft:stone", &[], [1, 0, 0], &none),
            row("create:basin", &[], [2, 0, 0], &none),
        ]);
        let contents = Contents::decode(&saved).expect("decodes");
        assert_eq!(contents.blocks.len(), 1);
        assert_eq!(contents.blocks[0].at, [2, 0, 0]);
    }

    #[test]
    fn contents_cross_the_wire_as_saved() {
        let saved = rows_saved(vec![row("create:spout", &[], [0; 3], &Compound::new())]);
        let sent = (CODEC.encode)(&Some(Arc::new(Contents::decode(&saved).expect("decodes"))));
        assert_eq!(sent.as_ref().ok(), Some(&saved));
        let back = (CODEC.decode)(&saved).expect("decodes");
        assert_eq!(back.as_ref().map(|c| c.blocks.len()), Some(1));
        assert!((CODEC.encode)(&None).is_err());
        assert!((CODEC.decode)(&Compound::new()).is_err());
    }
}
