//! The block sprites a schematic's ghost draws faces of, each as a texture of the mod's own: a
//! draw of the mod's vertices binds the whole block atlas, and nothing tells where in it a sprite
//! lies (`API_GAPS.md`). An animated sprite shows its first frame. A sheet of joined textures is
//! bound as the file it is: the atlas a mod can read has its first tile at most. Of one that a
//! resource pack animates, the file holds every frame: [`sheet_frame`].

use crate::glue::contraptions::joined::is_sheet;
use crate::platform::serde_json::{Value, from_reader};
use crate::platform::{ClientHost, DynamicTextureError, Identifier, PackType, TextureSource};
use create_engine::joined::Frame;
use std::collections::{HashMap, HashSet};
use std::io::Read;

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

/// Where in its file the first frame of `sprite` is, if it is a sheet of joined textures that a
/// resource pack animates (its `.mcmeta`).
pub(super) fn sheet_frame(host: &dyn ClientHost, sprite: &str) -> Option<Frame> {
    if !is_sheet(host, sprite) {
        return None;
    }
    let (space, path) = sprite.split_once(':')?;
    let open = |end: &str| {
        let file = Identifier::parse(&format!("{space}:textures/{path}.png{end}")).ok()?;
        let found = host.open_resource(PackType::ClientResources, &file);
        found.ok().flatten()
    };
    let meta: Value = from_reader(open(".mcmeta")?).ok()?;
    let animation = meta.get("animation")?;
    let number = |v: &Value| u32::try_from(v.as_u64()?).ok();
    let size = ["width", "height"].map(|k| animation.get(k).and_then(number));
    let first = animation.get("frames").and_then(|f| f.get(0));
    let first = first.and_then(|f| number(f.get("index").unwrap_or(f)));
    let mut head = [0; 24];
    open("")?.read_exact(&mut head).ok()?;
    Frame::of(Frame::png_size(&head)?, size, first.unwrap_or(0))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    /// Issue #1658: of a sheet that a resource pack animates, a ghost shows one frame.
    #[test]
    fn a_ghost_shows_the_first_frame_of_an_animated_sheet() {
        isolated_assembly(
            "glue::schematics::sheets::tests::a_ghost_shows_the_first_frame_of_an_animated_sheet",
            || {
                let sheet = "create:block/andesite_casing_connected";
                let (mut s, _world) = TestServer::with_create(&[], &[]);
                s.ship_joined(&[sheet]);
                let image = format!("create:textures/{}.png", &sheet["create:".len()..]);
                let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
                png.extend([128u32, 512].map(u32::to_be_bytes).concat());
                s.client_files.insert(image.clone(), png);
                assert!(is_sheet(&s, sheet) && !is_sheet(&s, "create:block/brass_block"));
                assert_eq!(sheet_frame(&s, sheet), None, "it stands still");

                let mut with = |meta: &str| {
                    let meta = meta.as_bytes().to_vec();
                    s.client_files.insert(format!("{image}.mcmeta"), meta);
                    sheet_frame(&s, sheet).map(|f| [f.at([0.0; 2]), f.at([1.0; 2])])
                };
                let first = Some([[0.0, 0.0], [1.0, 0.25]]);
                let third = Some([[0.0, 0.5], [1.0, 0.75]]);
                assert_eq!(with(r#"{"animation":{}}"#), first);
                assert_eq!(with(r#"{"animation":{"frames":[2,0]}}"#), third);
                assert_eq!(with(r#"{"animation":{"frames":[{"index":2}]}}"#), third);
                let half = Some([[0.0, 0.0], [1.0, 0.5]]);
                assert_eq!(with(r#"{"animation":{"height":256}}"#), half);
                assert_eq!(with(r#"{"animation":{"frames":[9]}}"#), None);
                assert_eq!(with(r#"{"texture":{"blur":true}}"#), None);
            },
        );
    }
}
