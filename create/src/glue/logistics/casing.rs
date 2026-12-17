//! Addons' belt casings (`create::api::blocks::register_belt_casing`), beside Create's andesite
//! and brass: what a segment's saved casing name is, the item that cases a belt, and the covers
//! the client loads. The rules are the engine's (`belt::saved_casing`, `belt::casing_draw_saved`).

use create_engine::belt::{self, CasingMaterial, SavedCasing};
use std::sync::{LazyLock, RwLock};

/// One registered casing, and whether this world's game has its block and item.
struct Entry {
    material: CasingMaterial,
    usable: bool,
}

static CASINGS: LazyLock<RwLock<Vec<Entry>>> = LazyLock::new(Default::default);

/// Why [`add`] refused a casing: the id another casing already has, as its block or its item.
pub(crate) struct Taken(pub(crate) String);

/// Adds the casing `block` of `item`, drawn with `sprite` and covered by `cover_x` and `cover_z`.
/// Refused where another casing has the block or the item already.
pub(crate) fn add(
    block: &str,
    item: &'static str,
    sprite: &'static str,
    covers: [&'static str; 2],
) -> Result<(), Taken> {
    let mut all = CASINGS.write().unwrap_or_else(|e| e.into_inner());
    if all.iter().any(|e| e.material.block == block) {
        return Err(Taken(block.to_owned()));
    }
    if all.iter().any(|e| e.material.item == item) {
        return Err(Taken(item.to_owned()));
    }
    // Once per casing at registration, the descriptor's ids are as long-lived as the game's.
    let block: &'static str = Box::leak(block.to_owned().into_boxed_str());
    all.push(Entry {
        material: CasingMaterial {
            block,
            item,
            sprite,
            cover_x: covers[0],
            cover_z: covers[1],
        },
        usable: true,
    });
    Ok(())
}

/// The registered casings this world's game has the block and item of.
pub(crate) fn usable() -> Vec<CasingMaterial> {
    let all = CASINGS.read().unwrap_or_else(|e| e.into_inner());
    all.iter()
        .filter(|e| e.usable)
        .map(|e| e.material)
        .collect()
}

/// The registered casing of block `id`, usable or not: a client draws what it was told.
fn registered(id: &str) -> Option<CasingMaterial> {
    let all = CASINGS.read().unwrap_or_else(|e| e.into_inner());
    all.iter()
        .find(|e| e.material.block == id)
        .map(|e| e.material)
}

/// The usable registered casing of block `id`.
fn usable_casing(id: &str) -> Option<CasingMaterial> {
    let all = CASINGS.read().unwrap_or_else(|e| e.into_inner());
    all.iter()
        .find(|e| e.usable && e.material.block == id)
        .map(|e| e.material)
}

/// What the saved casing name `saved` is on the server: an addon's whose block or item isn't in
/// the game is kept, unknown.
pub(crate) fn saved_on_server(saved: &str) -> SavedCasing<'_> {
    belt::saved_casing(saved, usable_casing)
}

/// What the saved casing name `saved` is to a client drawing it.
pub(crate) fn saved_on_client(saved: &str) -> SavedCasing<'_> {
    belt::saved_casing(saved, registered)
}

/// The cover models of every registered casing, which the client loads beside Create's.
pub(crate) fn cover_models() -> Vec<&'static str> {
    let all = CASINGS.read().unwrap_or_else(|e| e.into_inner());
    all.iter()
        .flat_map(|e| [e.material.cover_x, e.material.cover_z])
        .collect()
}

/// When a world opens: each registered casing whose block or item the game hasn't is not used
/// (a warning in the game's log says why), and its segments keep the name as an unknown casing.
pub(crate) fn world_opened(host: &dyn crate::platform::Host) {
    let mut all = CASINGS.write().unwrap_or_else(|e| e.into_inner());
    for e in all.iter_mut() {
        let block = host.block_state_id(e.material.block).is_some();
        let item = super::items::stack_of(host, e.material.item, 1).is_some();
        e.usable = block && item;
        if !block {
            log::warn!(
                "create: belt casing block `{}` isn't in this game: belts keep the casing but \
                 can't be cased in it",
                e.material.block
            );
        }
        if !item {
            log::warn!(
                "create: belt casing `{}` has no item `{}` in this game: belts keep the casing \
                 but can't be cased in it",
                e.material.block,
                e.material.item
            );
        }
    }
}
