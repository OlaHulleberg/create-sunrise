//! What Create's armour looks like on its wearer (`BaseArmorItem.getArmorTexture`): its textures
//! lie where the game doesn't look for an armour's, so each piece picks its own here.

use crate::platform::{
    ArmorTextureRef, ClientHost, ClientItemExtensions, ClientItemExtensionsRegistrar,
    EquipmentLayer, EquipmentLayerType, ItemStackView,
};
use std::sync::Arc;

struct Worn(ArmorTextureRef);

impl ClientItemExtensions for Worn {
    fn armor_texture(
        &self,
        _host: &dyn ClientHost,
        _stack: &ItemStackView<'_>,
        layer_type: EquipmentLayerType,
        _layer: &EquipmentLayer<'_>,
        _default_texture: &str,
    ) -> ArmorTextureRef {
        // Create's textures are laid out for the grown model only.
        match layer_type {
            EquipmentLayerType::HumanoidBaby => ArmorTextureRef::DEFAULT,
            _ => self.0,
        }
    }
}

pub(crate) fn register(extensions: &mut dyn ClientItemExtensionsRegistrar) {
    let cardboard = super::cardboard::PIECES.get().into_iter().flatten().zip([
        "cardboard_layer_1",
        "cardboard_layer_1",
        "cardboard_layer_2",
        "cardboard_layer_1",
    ]);
    for (&item, texture) in cardboard {
        let bound = extensions.register_texture(&format!("create:models/armor/{texture}"));
        if let Err(why) =
            bound.and_then(|t| extensions.client_item_extensions(item, Arc::new(Worn(t))))
        {
            log::warn!("[create] armour is drawn without {texture}: {why}");
        }
    }
}
