//! What the block entity renderers drawing a moving structure's blocks read of the game
//! (`Subsystem::draw_carried` and the renderers it shares with the block entities in the world).
//!
//! They read through [`CarriedReads`] so one body draws a carried block entity wherever the
//! structure is drawn: a client part passes [`ClientReads`], which asks its `ClientHost`.

use crate::glue::names::Named as _;
use crate::platform::{
    BlockSoundType, BlockState, ClientHost, Compound, Direction, HostBlockStates as _, ItemStack,
    LightLayer, StateConstraint, Text,
};
use create_engine::Block;
use create_engine::copycat::Box3;
use create_engine::parts::StateInfo;

/// The item facts a riding block entity's items are drawn from; server item displays read them
/// too (`trains::contents`), without a client.
pub trait ItemReads {
    /// `logistics::items::stack_of`: `count` of item `id` (or of a stack named by `key_of`).
    fn item_stack(&self, id: &str, count: u32) -> Option<ItemStack>;
    /// `processing::stacks::stack`: a plain stack of `count` of item `id`.
    fn plain_item_stack(&self, id: &str, count: u32) -> Option<ItemStack>;
    /// `logistics::items::upright`: whether item `id` stands upright on belts.
    fn item_upright(&self, id: &str) -> bool;
    /// Whether item `id` is drawn as a block (`isGui3d`, a package): lays out as one.
    fn item_solid(&self, id: &str) -> bool;
}

/// Everything the carried draw reads of the game.
pub trait CarriedReads: ItemReads {
    /// `ItemStack.parse` of a stack's compound.
    fn item_from_nbt(&self, nbt: &Compound) -> Option<ItemStack>;
    /// Whether the item's model is lit as a block (`ClientHost::item_uses_block_light`, `FIXED`).
    fn item_uses_block_light(&self, stack: &ItemStack) -> bool;
    /// Whether the stack's item is a `BlockItem`.
    fn item_is_block(&self, stack: &ItemStack) -> bool;
    /// `logistics::items::is_block_item`: whether item `id` is a `BlockItem`.
    fn is_block_item(&self, id: &str) -> bool;

    /// The state `text` (`create:belt[casing=true]`) names.
    fn block_state_id(&self, text: &str) -> Option<BlockState>;
    /// The text of `state`.
    fn block_state_string(&self, state: BlockState) -> Option<String>;
    /// The state of `key` with `props` set.
    fn block_state_of(
        &self,
        key: crate::platform::BlockKey,
        props: &[(&str, &str)],
    ) -> Option<BlockState>;
    /// The id of block `key`, empty when the game names none.
    fn block_name(&self, key: crate::platform::BlockKey) -> String;
    /// One of the item of block `key`.
    fn block_item_stack(&self, key: crate::platform::BlockKey) -> Option<ItemStack>;
    /// The Create block and facts of `state` (`glue::client_state`).
    fn client_state(&self, state: BlockState) -> Option<(Block, StateInfo)>;
    /// The value of property `name` of `state`.
    fn state_property(&self, state: BlockState, name: &str) -> Option<String>;
    /// The sound type of `state`.
    fn block_sound(&self, state: BlockState) -> Option<BlockSoundType>;

    /// The block at `pos` of the client's level.
    fn block_state_at(&self, pos: [i32; 3]) -> Option<BlockState>;
    /// The data of the block entity at `pos` of the local player's level.
    fn block_data_at(&self, pos: [i32; 3]) -> Option<Compound>;
    /// The light of `layer` at `pos` of the client's level; none where it holds no chunk.
    fn brightness(&self, layer: LightLayer, pos: [i32; 3]) -> Option<i32>;
    /// Where the camera is.
    fn camera_position(&self) -> Option<[f64; 3]>;

    /// The text `json` shows (`Component.Serializer`).
    fn text_from_json(&self, json: &str) -> Option<Text>;
    /// Each cycle's flap options of display boards, in the client's language.
    fn display_options(&self) -> Vec<Vec<String>>;

    /// The quads of `material`'s model within each of `boxes` (`over` out of them), as
    /// `emit(texture, corners, uv, tint)`, for the block at `pos` (`BlockColors.getColor`).
    fn material_quads(
        &self,
        material: BlockState,
        pos: [i32; 3],
        boxes: &[Box3],
        over: f32,
        emit: &mut dyn FnMut(&str, [[f32; 3]; 4], [f32; 4], u32),
    );
}

/// [`CarriedReads`] by asking the client.
pub struct ClientReads<'a>(pub &'a dyn ClientHost);

impl ItemReads for ClientReads<'_> {
    fn item_stack(&self, id: &str, count: u32) -> Option<ItemStack> {
        crate::glue::logistics::items::stack_of(self.0, id, count)
    }

    fn plain_item_stack(&self, id: &str, count: u32) -> Option<ItemStack> {
        crate::glue::processing::stacks::stack(self.0, id, count)
    }

    fn item_upright(&self, id: &str) -> bool {
        crate::glue::logistics::items::upright(self.0, id)
    }

    fn item_solid(&self, id: &str) -> bool {
        self.item_stack(id, 1)
            .is_some_and(|stack| self.item_uses_block_light(&stack))
    }
}

impl CarriedReads for ClientReads<'_> {
    fn item_from_nbt(&self, nbt: &Compound) -> Option<ItemStack> {
        ItemStack::from_nbt(self.0, nbt)
    }

    fn item_uses_block_light(&self, stack: &ItemStack) -> bool {
        self.0
            .item_uses_block_light(stack, crate::platform::ItemDisplayContext::Fixed)
    }

    fn item_is_block(&self, stack: &ItemStack) -> bool {
        self.0.item_block(stack.item()).is_some()
    }

    fn is_block_item(&self, id: &str) -> bool {
        crate::glue::logistics::items::is_block_item(self.0, id)
    }

    fn block_state_id(&self, text: &str) -> Option<BlockState> {
        self.0.block_state_id(text)
    }

    fn block_state_string(&self, state: BlockState) -> Option<String> {
        self.0.block_state_string(state)
    }

    fn block_state_of(
        &self,
        key: crate::platform::BlockKey,
        props: &[(&str, &str)],
    ) -> Option<BlockState> {
        let constraints: Vec<StateConstraint> = props
            .iter()
            .map(|(k, v)| StateConstraint::new(*k, *v))
            .collect();
        BlockState::of(&self.0.block_states(), key, &constraints).ok()
    }

    fn block_name(&self, key: crate::platform::BlockKey) -> String {
        key.name(self.0)
    }

    fn block_item_stack(&self, key: crate::platform::BlockKey) -> Option<ItemStack> {
        self.0
            .block_item(key)
            .and_then(|item| ItemStack::new(item, 1))
    }

    fn client_state(&self, state: BlockState) -> Option<(Block, StateInfo)> {
        crate::glue::client_state(self.0, state)
    }

    fn state_property(&self, state: BlockState, name: &str) -> Option<String> {
        state
            .property(&self.0.block_states(), name)
            .ok()
            .flatten()
            .map(str::to_owned)
    }

    fn block_sound(&self, state: BlockState) -> Option<BlockSoundType> {
        self.0.block_states().sound(state)
    }

    fn block_state_at(&self, pos: [i32; 3]) -> Option<BlockState> {
        self.0.level(self.0.dimension())?.block_state(self.0, pos)
    }

    fn block_data_at(&self, pos: [i32; 3]) -> Option<Compound> {
        self.0
            .local_player()
            .and_then(|p| p.level(self.0))
            .and_then(|l| self.0.block_entity(l, pos))
            .and_then(|e| e.data(self.0))
    }

    fn brightness(&self, layer: LightLayer, pos: [i32; 3]) -> Option<i32> {
        self.0
            .level(self.0.dimension())
            .and_then(|l| l.brightness(self.0, layer, pos))
    }

    fn camera_position(&self) -> Option<[f64; 3]> {
        self.0.camera().map(|c| c.position)
    }

    fn text_from_json(&self, json: &str) -> Option<Text> {
        self.0.text_from_json(json).ok().flatten()
    }

    fn display_options(&self) -> Vec<Vec<String>> {
        crate::glue::display::client::options(self.0)
    }

    fn material_quads(
        &self,
        material: BlockState,
        pos: [i32; 3],
        boxes: &[Box3],
        over: f32,
        emit: &mut dyn FnMut(&str, [[f32; 3]; 4], [f32; 4], u32),
    ) {
        let Some(Some(sprites)) = self.0.block_sprites(&[material]).pop() else {
            return;
        };
        for [lo, hi] in boxes {
            let from = lo.map(|v| v - over);
            let to = hi.map(|v| v + over);
            for side in Direction::ALL {
                for face in &sprites.sides[side as usize] {
                    // Faces inside the material's block are not on its sides.
                    if face.inset != 0.0 {
                        continue;
                    }
                    let Some((corners, uv)) = face.quad_on(side, from, to) else {
                        continue;
                    };
                    let tint = if face.tint_index >= 0 {
                        self.0
                            .block_tint_color(material, face.tint_index, pos)
                            .unwrap_or(0xFF_FFFF)
                    } else {
                        0xFF_FFFF
                    };
                    emit(&face.texture, corners, uv, tint & 0xFF_FFFF);
                }
            }
        }
    }
}
