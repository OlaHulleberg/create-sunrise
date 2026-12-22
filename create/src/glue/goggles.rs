//! Addon hooks for engineers' goggles (`create::api::goggles`): custom wearing predicates and
//! wearable items (`GogglesItem`), block-specific goggle and hovering tooltip lines
//! (`IHaveGoggleInformation.addToGoggleTooltip`, `IHaveHoveringInformation.addToTooltip`), and
//! custom overlay icons (`IHaveCustomOverlayIcon.getIcon`).

use super::addon_calls::Role;
use crate::api::goggles::{
    GoggleTooltipFn, OverlayIconFn, TooltipQuery, WearingPredicateFn, WearingQuery,
};
use crate::platform::{
    BlockState, ClientHost, EquipmentSlot, Host, ItemKey, LevelRef, PlayerRef, Text,
};
use std::cell::Cell;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static WEARING_ITEMS: RwLock<Vec<String>> = RwLock::new(Vec::new());
static ANY_WEARING_ITEM: AtomicBool = AtomicBool::new(false);

/// Each predicate and the number it is known by.
static WEARING_PREDICATES: RwLock<Vec<(String, WearingPredicateFn)>> = RwLock::new(Vec::new());
static ANY_WEARING_PREDICATE: AtomicBool = AtomicBool::new(false);

static TOOLTIPS: RwLock<Vec<(String, GoggleTooltipFn)>> = RwLock::new(Vec::new());
static ANY_TOOLTIP: AtomicBool = AtomicBool::new(false);

static HOVERING_TOOLTIPS: RwLock<Vec<(String, GoggleTooltipFn)>> = RwLock::new(Vec::new());
static ANY_HOVERING_TOOLTIP: AtomicBool = AtomicBool::new(false);

static OVERLAY_ICONS: RwLock<Vec<(String, OverlayIconFn)>> = RwLock::new(Vec::new());
static ANY_OVERLAY_ICON: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Guards against a wearing predicate calling `is_wearing_goggles` recursively.
    static CHECKING_WEARING: Cell<bool> = const { Cell::new(false) };
}

struct CheckingGuard;

impl Drop for CheckingGuard {
    fn drop(&mut self) {
        CHECKING_WEARING.set(false);
    }
}

/// Adds a predicate checked by [`is_wearing_goggles`]; duplicate function pointers are ignored.
pub(crate) fn add_wearing_predicate(predicate: WearingPredicateFn) {
    let mut list = WEARING_PREDICATES
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if !list
        .iter()
        .any(|(_, existing)| std::ptr::fn_addr_eq(*existing, predicate))
    {
        let id = format!("#{}", list.len() + 1);
        Role::WearingPredicate.registered(id.as_str());
        list.push((id, predicate));
        ANY_WEARING_PREDICATE.store(true, Ordering::Relaxed);
    }
}

/// Registers an item id that counts as goggles when worn in `EquipmentSlot::Head`.
pub(crate) fn add_wearing_item(item: &str) {
    let mut items = WEARING_ITEMS.write().unwrap_or_else(|e| e.into_inner());
    if !items.iter().any(|existing| existing == item) {
        items.push(item.to_owned());
        ANY_WEARING_ITEM.store(true, Ordering::Relaxed);
    }
}

/// Whether `player` counts as wearing engineers' goggles (`GogglesItem.isWearingGoggles`).
/// Re-entrant calls from inside a predicate return `false`.
pub(crate) fn is_wearing_goggles(host: &dyn Host, player: PlayerRef) -> bool {
    if CHECKING_WEARING.get() {
        return false;
    }
    CHECKING_WEARING.set(true);
    let _guard = CheckingGuard;

    let head = host.living(player.entity()).and_then(|l| {
        l.with_equipment(host, EquipmentSlot::Head, |s| s.project())
            .flatten()
    });
    if super::items::is(head.as_ref(), super::items::Item::Goggles) {
        return true;
    }
    if ANY_WEARING_ITEM.load(Ordering::Relaxed)
        && let Some(id) = head.as_ref().and_then(|s| s.item().id(host))
    {
        let matched = WEARING_ITEMS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|registered| registered == id);
        if matched {
            return true;
        }
    }
    if ANY_WEARING_PREDICATE.load(Ordering::Relaxed) {
        let query = WearingQuery::new(host, player);
        let predicates = WEARING_PREDICATES
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for (id, predicate) in predicates {
            if Role::WearingPredicate.call(id.as_str(), "predicate", || predicate(&query))
                == Some(true)
            {
                return true;
            }
        }
    }
    false
}

/// Registers a goggle tooltip callback for `block`; a second registration replaces the first.
pub(crate) fn register_tooltip(block: &str, tooltip: GoggleTooltipFn) {
    let mut tooltips = TOOLTIPS.write().unwrap_or_else(|e| e.into_inner());
    tooltips.retain(|(b, _)| b != block);
    tooltips.push((block.to_owned(), tooltip));
    Role::GoggleTooltip.registered(block);
    ANY_TOOLTIP.store(true, Ordering::Relaxed);
}

/// Registers an un-gated hovering tooltip callback for `block`; a second registration replaces the
/// first.
pub(crate) fn register_hovering_tooltip(block: &str, tooltip: GoggleTooltipFn) {
    let mut tooltips = HOVERING_TOOLTIPS.write().unwrap_or_else(|e| e.into_inner());
    tooltips.retain(|(b, _)| b != block);
    tooltips.push((block.to_owned(), tooltip));
    Role::HoveringTooltip.registered(block);
    ANY_HOVERING_TOOLTIP.store(true, Ordering::Relaxed);
}

/// Registers an overlay icon callback for `block`; a second registration replaces the first.
pub(crate) fn register_overlay_icon(block: &str, icon: OverlayIconFn) {
    let mut icons = OVERLAY_ICONS.write().unwrap_or_else(|e| e.into_inner());
    icons.retain(|(b, _)| b != block);
    icons.push((block.to_owned(), icon));
    Role::OverlayIcon.registered(block);
    ANY_OVERLAY_ICON.store(true, Ordering::Relaxed);
}

/// Whether `state`'s block has a registered addon goggle or hovering tooltip.
pub(crate) fn has_tooltip(host: &dyn Host, state: BlockState) -> bool {
    tooltip_of(host, state).is_some() || hovering_tooltip_of(host, state).is_some()
}

/// Returns the goggle tooltip callback registered for `state`'s block, if any.
pub(crate) fn tooltip_of(host: &dyn Host, state: BlockState) -> Option<GoggleTooltipFn> {
    if !ANY_TOOLTIP.load(Ordering::Relaxed) {
        return None;
    }
    let id = state.block().id(host)?;
    if Role::GoggleTooltip.dropped(id) {
        return None;
    }
    TOOLTIPS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(block, _)| block == id)
        .map(|(_, f)| *f)
}

/// Returns the hovering tooltip callback registered for `state`'s block, if any.
pub(crate) fn hovering_tooltip_of(host: &dyn Host, state: BlockState) -> Option<GoggleTooltipFn> {
    if !ANY_HOVERING_TOOLTIP.load(Ordering::Relaxed) {
        return None;
    }
    let id = state.block().id(host)?;
    if Role::HoveringTooltip.dropped(id) {
        return None;
    }
    HOVERING_TOOLTIPS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(block, _)| block == id)
        .map(|(_, f)| *f)
}

/// Returns the custom overlay icon callback registered for `state`'s block, if any.
pub(crate) fn overlay_icon_of(host: &dyn Host, state: BlockState) -> Option<OverlayIconFn> {
    if !ANY_OVERLAY_ICON.load(Ordering::Relaxed) {
        return None;
    }
    let id = state.block().id(host)?;
    if Role::OverlayIcon.dropped(id) {
        return None;
    }
    OVERLAY_ICONS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(block, _)| block == id)
        .map(|(_, f)| *f)
}

/// Evaluates `callback` for the block at `pos`, returning its lines or an empty vector when
/// `callback` returns `false`. No registry lock is held while `callback` runs.
pub(crate) fn addon_lines(
    host: &dyn ClientHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
    state: BlockState,
    callback: GoggleTooltipFn,
) -> Vec<Text> {
    addon_lines_for(
        host,
        player,
        level,
        pos,
        state,
        Role::GoggleTooltip,
        callback,
    )
}

/// Evaluates the registered hovering tooltip callback for the block at `pos`, if any; returning
/// `false` discards its lines. No registry lock is held while the callback runs.
pub(crate) fn addon_hovering_lines(
    host: &dyn ClientHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
    state: BlockState,
    callback: GoggleTooltipFn,
) -> Vec<Text> {
    addon_lines_for(
        host,
        player,
        level,
        pos,
        state,
        Role::HoveringTooltip,
        callback,
    )
}

fn addon_lines_for(
    host: &dyn ClientHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
    state: BlockState,
    role: Role,
    callback: GoggleTooltipFn,
) -> Vec<Text> {
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let state_text = host.block_state_string(state).unwrap_or_default();
    let (block, properties) = super::states::split(&state_text);
    let sneaking = super::items::sneaking(host, player);
    let query = TooltipQuery::new(host, level, pos, state, &properties, &data, sneaking);
    let mut lines = Vec::new();
    let shown = role.call(block, "tooltip", || callback(&query, &mut lines));
    if shown == Some(true) {
        lines
    } else {
        Vec::new()
    }
}

/// Evaluates the registered overlay icon callback for the block at `pos`, if any. No registry lock
/// is held while the callback runs.
pub(crate) fn addon_icon(
    host: &dyn ClientHost,
    player: PlayerRef,
    level: LevelRef,
    pos: [i32; 3],
    state: BlockState,
) -> Option<ItemKey> {
    let callback = overlay_icon_of(host, state)?;
    let block = state.block().id(host)?;
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let state_text = host.block_state_string(state).unwrap_or_default();
    let (_, properties) = super::states::split(&state_text);
    let sneaking = super::items::sneaking(host, player);
    let query = TooltipQuery::new(host, level, pos, state, &properties, &data, sneaking);
    Role::OverlayIcon
        .call(block, "icon", || callback(&query))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::goggles::{
        add_is_wearing_predicate, add_wearing_item, is_wearing_goggles as api_is_wearing_goggles,
        register_goggle_tooltip,
    };
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::platform::__private::game::BackendRefOf;
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{
        BackendRef, EntityRef, Hand, Identifier, ItemKey, ItemStack, ItemStackView, LivingRef,
    };

    struct GogglesHost {
        fake: FakeHost,
        player: PlayerRef,
        head: Option<ItemStack>,
        main_hand: Option<ItemStack>,
    }

    crate::platform::__mod_api_impl_host_areas!(GogglesHost, except(living));
    crate::platform::__mod_api_impl_backend_areas!(GogglesHost, except(keys, living));

    impl Host for GogglesHost {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl crate::platform::Backend for GogglesHost {}
    impl LivingHost for GogglesHost {
        fn living(&self, entity: EntityRef) -> Option<LivingRef> {
            (entity == self.player.entity()).then(|| LivingRef::new(entity))
        }
    }
    impl KeysBackend for GogglesHost {
        fn item_key_id(&self, key: ItemKey) -> Option<&str> {
            self.fake.item_key_id(key)
        }
    }
    impl LivingBackend for GogglesHost {
        fn living_equipment(
            &self,
            living: LivingRef,
            slot: EquipmentSlot,
            read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
        ) -> Option<()> {
            if living.entity() != self.player.entity() {
                return None;
            }
            if slot == EquipmentSlot::Head
                && let Some(stack) = &self.head
            {
                read(ItemStackView::from_stack(stack));
            }
            Some(())
        }

        fn living_hand_item(
            &self,
            living: LivingRef,
            hand: Hand,
            read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
        ) -> Option<()> {
            if living.entity() != self.player.entity() {
                return None;
            }
            if hand == Hand::Main
                && let Some(stack) = &self.main_hand
            {
                read(ItemStackView::from_stack(stack));
            }
            Some(())
        }
    }
    impl LivingClientBackend for GogglesHost {}

    fn always_wearing(_: &WearingQuery<'_>) -> bool {
        true
    }

    fn holding_compass(q: &WearingQuery<'_>) -> bool {
        q.host()
            .living(q.player().entity())
            .and_then(|l| {
                l.with_hand_item(q.host(), Hand::Main, |s| s.project())
                    .flatten()
            })
            .is_some_and(|s| s.item().id(q.host()) == Some("minecraft:compass"))
    }

    fn recursive_predicate(q: &WearingQuery<'_>) -> bool {
        // Must return false without infinite recursion, and must not deadlock any registry.
        assert!(!api_is_wearing_goggles(q.host(), q.player()));
        let _ = add_wearing_item("apitest:reentrant_item");
        false
    }

    #[test]
    fn custom_wearing_item_and_predicate_work_and_guard_recursion() {
        isolated_assembly(
            "glue::goggles::tests::custom_wearing_item_and_predicate_work_and_guard_recursion",
            || {
                add_wearing_item("mymod:brass_goggles").unwrap();
                add_wearing_item("create:goggles").unwrap();
                add_is_wearing_predicate(recursive_predicate);
                add_is_wearing_predicate(holding_compass);

                let mut fake = FakeHost::new();
                fake.registries
                    .resolve_items([
                        Identifier::parse("create:goggles").unwrap(),
                        Identifier::parse("mymod:brass_goggles").unwrap(),
                        Identifier::parse("minecraft:compass").unwrap(),
                        Identifier::parse("minecraft:iron_helmet").unwrap(),
                    ])
                    .unwrap();
                fake.join(1, 1);
                let player = fake.player(1).unwrap();
                let item = |h: &FakeHost, id: &str| {
                    ItemStack::of(h.item_key(&Identifier::parse(id).unwrap()).unwrap())
                };
                let helmet = item(&fake, "minecraft:iron_helmet");
                let create_goggles = item(&fake, "create:goggles");
                let brass_goggles = item(&fake, "mymod:brass_goggles");
                let compass = item(&fake, "minecraft:compass");

                let mut host = GogglesHost {
                    fake,
                    player,
                    head: None,
                    main_hand: None,
                };

                assert!(!api_is_wearing_goggles(&host, player));

                // Plain iron helmet does not count.
                host.head = Some(helmet);
                assert!(!api_is_wearing_goggles(&host, player));

                // Create's own goggles count.
                host.head = Some(create_goggles);
                assert!(api_is_wearing_goggles(&host, player));

                // Custom registered head item counts.
                host.head = Some(brass_goggles);
                assert!(api_is_wearing_goggles(&host, player));

                // Clear head slot, satisfy predicate via main hand item.
                host.head = None;
                assert!(!api_is_wearing_goggles(&host, player));
                host.main_hand = Some(compass);
                assert!(api_is_wearing_goggles(&host, player));

                // Duplicate predicate registration is ignored.
                host.main_hand = None;
                add_is_wearing_predicate(always_wearing);
                add_is_wearing_predicate(always_wearing);
                assert!(api_is_wearing_goggles(&host, player));
            },
        );
    }

    #[test]
    fn tooltip_replaces_on_re_registration_and_runs_without_holding_lock() {
        isolated_assembly(
            "glue::goggles::tests::tooltip_replaces_on_re_registration_and_runs_without_holding_lock",
            || {
                fn first_tip(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    lines.push(Text::literal("first"));
                    true
                }
                fn second_tip(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    // Re-registering inside a callback must not deadlock.
                    register_goggle_tooltip("apitest:other_widget", first_tip).unwrap();
                    lines.push(Text::literal("second"));
                    true
                }

                register_goggle_tooltip("mymod:widget", first_tip).unwrap();
                register_goggle_tooltip("mymod:widget", second_tip).unwrap();

                let (server, _) = TestServer::with_extra_states(&[], &[("mymod:widget", 0)], |r| {
                    r.block_key("mymod:widget");
                });
                let widget = server.state("mymod:widget");
                let tip = tooltip_of(&server, widget).unwrap();
                assert!(std::ptr::fn_addr_eq(tip, second_tip as GoggleTooltipFn));
            },
        );
    }

    #[test]
    fn hovering_tooltip_and_overlay_icon_replace_on_re_registration() {
        isolated_assembly(
            "glue::goggles::tests::hovering_tooltip_and_overlay_icon_replace_on_re_registration",
            || {
                fn first_tip(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    lines.push(Text::literal("first"));
                    true
                }
                fn second_tip(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    lines.push(Text::literal("second"));
                    true
                }
                fn first_icon(_: &TooltipQuery<'_>) -> Option<ItemKey> {
                    None
                }
                fn second_icon(_: &TooltipQuery<'_>) -> Option<ItemKey> {
                    None
                }

                register_hovering_tooltip("mymod:widget", first_tip);
                register_hovering_tooltip("mymod:widget", second_tip);
                register_overlay_icon("mymod:widget", first_icon);
                register_overlay_icon("mymod:widget", second_icon);

                let (server, _) = TestServer::with_extra_states(&[], &[("mymod:widget", 0)], |r| {
                    r.block_key("mymod:widget");
                });
                let widget = server.state("mymod:widget");
                assert!(std::ptr::fn_addr_eq(
                    hovering_tooltip_of(&server, widget).unwrap(),
                    second_tip as GoggleTooltipFn
                ));
                assert!(std::ptr::fn_addr_eq(
                    overlay_icon_of(&server, widget).unwrap(),
                    second_icon as OverlayIconFn
                ));
            },
        );
    }

    #[test]
    fn a_panicking_predicate_leaves_the_others_asked() {
        isolated_assembly(
            "glue::goggles::tests::a_panicking_predicate_leaves_the_others_asked",
            || {
                fn bad(_: &WearingQuery<'_>) -> bool {
                    panic!("boom")
                }
                let mut fake = FakeHost::new();
                fake.join(1, 1);
                let player = fake.player(1).unwrap();
                let host = GogglesHost {
                    fake,
                    player,
                    head: None,
                    main_hand: None,
                };
                add_is_wearing_predicate(bad);
                assert!(!api_is_wearing_goggles(&host, player));
                add_is_wearing_predicate(always_wearing);
                assert!(api_is_wearing_goggles(&host, player));
                assert!(Role::WearingPredicate.dropped("#1"));
                assert!(!Role::WearingPredicate.dropped("#2"));
            },
        );
    }
}
