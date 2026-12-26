//! Create's creative tab as it is built (`create_engine::creative`).

use crate::platform::{
    BuildCreativeModeTabContentsEvent, CreativeTabEditError, CreativeTabPlacement,
    CreativeTabVisibility, Host, HostSide, Identifier, ItemStack, TagMembers,
};
use create_engine::creative;

pub fn build(host: HostSide<'_>, event: &mut BuildCreativeModeTabContentsEvent<'_>) {
    if event.tab != creative::TAB {
        return;
    }
    let host: &dyn Host = match &host {
        HostSide::Server(host) => &**host,
        HostSide::Client(host) => &**host,
    };
    if let Err(e) = edit(host, event) {
        crate::create_log!("[create] the creative tab was not edited: {e:?}");
    }
}

fn edit(
    host: &dyn Host,
    event: &mut BuildCreativeModeTabContentsEvent<'_>,
) -> Result<(), CreativeTabEditError> {
    let out = &mut *event.output;
    let stack = |id: &str| {
        let key = host.item_key(&Identifier::parse(id).ok()?)?;
        Some(ItemStack::of(key))
    };
    for plain in creative::FULL_TANKS.into_iter().filter_map(stack) {
        out.insert(
            CreativeTabPlacement::After(plain.clone()),
            super::equipment::full_tank(&plain),
            CreativeTabVisibility::Both,
        )?;
        out.remove(&plain, CreativeTabVisibility::Both)?;
    }
    let has_items = |tag: &str| {
        let tags = host.tags();
        Identifier::parse(tag)
            .ok()
            .and_then(|id| tags.key(&id))
            .is_some_and(
                |key| matches!(tags.items(key.typed()), TagMembers::Members(m) if !m.is_empty()),
            )
    };
    let Some(mut last) = stack("create:crushed_raw_zinc") else {
        return Ok(());
    };
    for crushed in creative::crushed_ores(has_items)
        .iter()
        .filter_map(|id| stack(id))
    {
        let place = CreativeTabPlacement::After(last);
        out.insert(place, crushed.clone(), CreativeTabVisibility::Both)?;
        last = crushed;
    }
    Ok(())
}
