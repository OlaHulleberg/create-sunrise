//! The block sprites a schematic's ghost draws faces of, each as a texture of the mod's own: a
//! draw of the mod's vertices binds the whole block atlas, and nothing tells where in it a sprite
//! lies (`API_GAPS.md`). An animated sprite shows its first frame. A sheet of joined textures is
//! bound as the file it is: the atlas a mod can read has its first tile at most.

use crate::glue::contraptions::joined::is_sheet;
use crate::platform::{ClientHost, DynamicTextureError, Identifier, TextureSource};
use std::collections::{HashMap, HashSet};

enum Sheet {
    Made(Identifier),
    File(Identifier),
}

#[derive(Default)]
pub(super) struct Sheets {
    made: HashMap<String, Sheet>,
    /// The resources were loaded again: the sprites may look otherwise.
    stale: bool,
}

impl Sheets {
    /// What a face of `sprite` is drawn with, none before the tick that makes it.
    pub(super) fn of(&self, sprite: &str) -> Option<TextureSource<'_>> {
        Some(match self.made.get(sprite)? {
            Sheet::Made(id) => TextureSource::DynamicTexture(id),
            Sheet::File(id) => TextureSource::StandaloneTexture(id),
        })
    }

    pub(super) fn forget(&mut self) {
        self.stale = true;
    }

    /// Makes the textures of the sprites in `wanted` that have none, and gives back the others'.
    pub(super) fn keep(&mut self, host: &mut dyn ClientHost, wanted: &HashSet<&str>) {
        let stale = std::mem::take(&mut self.stale);
        self.made.retain(|sprite, texture| {
            let stays = !stale && wanted.contains(sprite.as_str());
            if let (false, Sheet::Made(texture)) = (stays, texture) {
                release(host, texture);
            }
            stays
        });
        for sprite in wanted {
            if self.made.contains_key(*sprite) {
                continue;
            }
            let made = if is_sheet(host, sprite) {
                None
            } else {
                upload(host, sprite).map(Sheet::Made)
            };
            let file = || Identifier::parse(sprite).ok().map(Sheet::File);
            if let Some(sheet) = made.or_else(file) {
                self.made.insert((*sprite).to_owned(), sheet);
            }
        }
    }
}

fn release(host: &mut dyn ClientHost, texture: &Identifier) {
    if let Err(e) = host.release_dynamic_texture(texture) {
        crate::create_log!("[create] {texture} wasn't given back: {e:?}");
    }
}

fn texture_id(sprite: &str) -> Option<Identifier> {
    let path = sprite.replace(':', "/");
    Identifier::parse(&format!("create:ghost/{path}")).ok()
}

fn upload(host: &mut dyn ClientHost, sprite: &str) -> Option<Identifier> {
    let texture = texture_id(sprite)?;
    let at = host.texture_sprites(&[sprite]);
    let pixels = host
        .render_assets()
        .atlas_sprite_pixels((*at.first()?)?)
        .ok()?;
    let (w, h) = (pixels.width, pixels.height);
    let made = match host.create_dynamic_texture(&texture, w, h, 1, &pixels.rgba) {
        Err(DynamicTextureError::NameTaken) => {
            host.update_dynamic_texture(&texture, w, h, &pixels.rgba)
        }
        made => made,
    };
    match made {
        Ok(()) => Some(texture),
        Err(e) => {
            crate::create_log!("[create] the ghost has no {sprite}: {e:?}");
            None
        }
    }
}
