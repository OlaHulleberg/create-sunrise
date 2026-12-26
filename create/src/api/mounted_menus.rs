//! Custom mounted menus for addon container blocks on moving structures
//! (`MountedItemStorage.createMenuProvider`, `getMenuName`, `playOpeningSound`,
//! `playClosingSound`).
//!
//! A block registered with [`crate::api::contraptions::register_simple_storage`] carries its
//! unsided `ITEMS` handler's slots on a moving structure. Clicking it opens Create's generic
//! chest menu for 1 to 6 full rows of 9 slots. Register a custom menu for any slot count or custom screen
//! with [`register_mounted_menu`]: the menu is a content menu type declared in
//! `data/<namespace>/sunrise/menu/<name>.json` (`Registrar::register_menu_screen` supplies its
//! client screen). Create opens it, backs its first container slots with the clicked block's
//! carried stacks, keeps it valid while the structure exists and the player stays within 8
//! blocks, and resyncs it when those stacks change. Any slots after the block's storage stay
//! the addon's own for its `MenuPart` hooks.

use crate::platform::{Registrar, Text};
use std::sync::RwLock;

/// Why [`register_mounted_menu`] refused a block id, menu type or sound.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MountedMenuError {
    /// The block id is not a namespaced id (`mymod:crate`).
    InvalidId { block: String },
    /// The block is in the `create:` or `minecraft:` namespace Create or the game owns.
    ReservedNamespace { block: String },
    /// The menu type id is not a namespaced id (`mymod:crate_menu`).
    InvalidMenu { menu: String },
    /// A menu sound id is not a namespaced sound event id.
    InvalidSound { sound: String },
}

impl std::fmt::Display for MountedMenuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => {
                write!(
                    f,
                    "`{block}` is in a namespace another mod can't register blocks in"
                )
            }
            Self::InvalidMenu { menu } => write!(f, "`{menu}` is not a namespaced menu type id"),
            Self::InvalidSound { sound } => {
                write!(f, "`{sound}` is not a namespaced sound event id")
            }
        }
    }
}

impl std::error::Error for MountedMenuError {}

/// A sound a custom mounted menu plays (`MountedItemStorage.playOpeningSound` /
/// `playClosingSound`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct MenuSound {
    /// Sound event id, such as `minecraft:block.barrel.open`.
    pub id: String,
    /// Volume multiplier (`0.75` in Create's mounted storages).
    pub volume: f32,
    /// Pitch multiplier (`1.0` in Create's mounted storages).
    pub pitch: f32,
}

impl MenuSound {
    /// A sound event played at `volume` and `pitch`.
    pub fn new(id: impl Into<String>, volume: f32, pitch: f32) -> Self {
        Self {
            id: id.into(),
            volume,
            pitch,
        }
    }
}

/// The menu an addon storage block opens when clicked on a moving structure.
///
/// Register it with [`register_mounted_menu`]. The menu type's first container slots show and
/// change the block's carried storage slots; a menu type with fewer container slots than the
/// block has storage, or one that declares `owned_slots`, closes again without staying open. Extra
/// slots are not backed by Create: the addon handles clicks on them through a `MenuPart`
/// registered for the menu type.
#[derive(Clone)]
#[non_exhaustive]
pub struct MenuSpec {
    /// Content menu type id (`mymod:crate`), declared in
    /// `data/<namespace>/sunrise/menu/<name>.json`.
    pub menu: String,
    /// Title sent to the client; `None` uses Create's `create.contraptions.moving_container`
    /// translation with the block's name, as `MountedItemStorage.getMenuName` does by default.
    pub title: Option<Text>,
    /// Opening bytes available to the screen factory (`MenuScreenOpen::extra`).
    pub extra: Vec<u8>,
    /// Initial values for the menu type's declared live data slots (`ModMenuOpen::data`).
    pub data: Vec<i32>,
    /// Sound played when the menu opens, or `None` for silence. Defaults to
    /// `minecraft:block.barrel.open` at volume `0.75` and pitch `1.0` (`SimpleMountedStorage`
    /// inherits `MountedItemStorage`'s opening sound).
    pub opening_sound: Option<MenuSound>,
    /// Sound played when the menu closes, or `None` for silence. Defaults to `None`
    /// (`MountedItemStorage.playClosingSound` is empty; a chest overrides it).
    pub closing_sound: Option<MenuSound>,
}

impl MenuSpec {
    /// A menu opening `menu` with `SimpleMountedStorage`'s default title and opening sound and
    /// no closing sound.
    pub fn new(menu: impl Into<String>) -> Self {
        Self {
            menu: menu.into(),
            title: None,
            extra: Vec::new(),
            data: Vec::new(),
            opening_sound: Some(MenuSound::new("minecraft:block.barrel.open", 0.75, 1.0)),
            closing_sound: None,
        }
    }

    /// Sets the title, replacing the default `Moving <block>` translation.
    pub fn with_title(mut self, title: Text) -> Self {
        self.title = Some(title);
        self
    }
}

static MENUS: RwLock<Vec<(String, MenuSpec)>> = RwLock::new(Vec::new());

/// Registers `spec` as the mounted menu of addon storage block `block`
/// (`MountedItemStorage.createMenuProvider` and `getMenuName`).
///
/// Call it from `Hooks::register` on both sides, beside
/// [`crate::api::contraptions::register_simple_storage`] for the same block. Registration only
/// records the menu; the block's carried storage path opens it when clicked on a moving
/// structure. A block with a custom menu uses it instead of Create's generic chest or dispenser
/// menu, whatever its slot count. Registering the same block again replaces its menu. `r` is
/// asked nothing; it marks the call as registration's.
///
/// The menu type must be one the client supports (declared by a content mod in
/// `data/<namespace>/sunrise/menu/` and shown by a registered screen factory). Opening does
/// nothing when the menu type does not resolve or its declared live data slot count does not
/// match `spec.data`; a menu type that declares `owned_slots`, or fewer container slots than the
/// block's storage, opens and is closed again without staying open. Create logs a warning with the
/// reason, once each, the first time a player clicks such a block. See
/// `docs/addon-mounted-menus.md` for the full contract.
pub fn register_mounted_menu(
    r: &mut dyn Registrar,
    block: &str,
    spec: MenuSpec,
) -> Result<(), MountedMenuError> {
    let _ = r;
    validate(block, &spec)?;
    let mut list = MENUS.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((block.to_owned(), spec));
    Ok(())
}

fn validate(block: &str, spec: &MenuSpec) -> Result<(), MountedMenuError> {
    if !crate::api::is_id(block) {
        return Err(MountedMenuError::InvalidId {
            block: block.to_owned(),
        });
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(MountedMenuError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    if !crate::api::is_id(&spec.menu) {
        return Err(MountedMenuError::InvalidMenu {
            menu: spec.menu.clone(),
        });
    }
    for sound in [spec.opening_sound.as_ref(), spec.closing_sound.as_ref()]
        .into_iter()
        .flatten()
    {
        if !crate::api::is_id(&sound.id) {
            return Err(MountedMenuError::InvalidSound {
                sound: sound.id.clone(),
            });
        }
    }
    Ok(())
}

/// The custom mounted menu registered for `block`, if any.
pub(crate) fn menu_of(block: &str) -> Option<MenuSpec> {
    MENUS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _)| id == block)
        .map(|(_, spec)| spec.clone())
}

/// The mistakes logged since registration.
static MISTAKES: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// The line that says why the menu registered for `block` can't open, the first time it is asked.
pub(crate) fn mistake(block: &str, menu: &str, why: &str) -> Option<String> {
    let line = format!("create: the mounted menu `{menu}` of `{block}` can't open: {why}");
    let mut told = MISTAKES.write().unwrap_or_else(|e| e.into_inner());
    (!told.contains(&line)).then(|| {
        told.push(line.clone());
        line
    })
}

#[cfg(test)]
pub(crate) fn mistakes() -> Vec<String> {
    MISTAKES.read().unwrap().clone()
}

/// Forget the addon menu registrations, as a fresh game registration does.
pub(crate) fn reset() {
    MISTAKES.write().unwrap_or_else(|e| e.into_inner()).clear();
    MENUS.write().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(menu: &str) -> MenuSpec {
        MenuSpec::new(menu)
    }

    #[test]
    fn validation_rejects_bad_and_reserved_ids_and_malformed_parts() {
        for bad in ["box", ":box", "mymod:", "MyMod:box", "a b:box"] {
            assert_eq!(
                validate(bad, &spec("mymod:crate")),
                Err(MountedMenuError::InvalidId { block: bad.into() }),
                "{bad}"
            );
        }
        for reserved in ["create:vault", "minecraft:chest"] {
            assert_eq!(
                validate(reserved, &spec("mymod:crate")),
                Err(MountedMenuError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
        }
        for bad in ["crate", ":crate", "mymod:", "MyMod:crate"] {
            assert_eq!(
                validate("mymod:box", &spec(bad)),
                Err(MountedMenuError::InvalidMenu { menu: bad.into() }),
                "{bad}"
            );
        }
        let mut bad_sound = spec("mymod:menu");
        bad_sound.opening_sound = Some(MenuSound::new("bad sound", 1.0, 1.0));
        assert_eq!(
            validate("mymod:box", &bad_sound),
            Err(MountedMenuError::InvalidSound {
                sound: "bad sound".into()
            })
        );
        assert_eq!(validate("mymod:box", &spec("mymod:menu")), Ok(()));
    }

    #[test]
    fn new_menu_uses_create_simple_mounted_storage_defaults() {
        let menu = MenuSpec::new("mymod:crate_menu");
        assert_eq!(menu.menu, "mymod:crate_menu");
        assert!(menu.title.is_none());
        assert!(menu.extra.is_empty());
        assert!(menu.data.is_empty());
        assert_eq!(
            menu.opening_sound,
            Some(MenuSound::new("minecraft:block.barrel.open", 0.75, 1.0))
        );
        assert!(menu.closing_sound.is_none());

        let mut menu = MenuSpec::new("mymod:crate_menu").with_title(Text::literal("Crate"));
        menu.opening_sound = None;
        menu.closing_sound = Some(MenuSound::new("minecraft:block.chest.close", 0.5, 1.2));
        assert_eq!(menu.title, Some(Text::literal("Crate")));
        assert!(menu.opening_sound.is_none());
        assert_eq!(
            menu.closing_sound,
            Some(MenuSound::new("minecraft:block.chest.close", 0.5, 1.2))
        );
    }
}
